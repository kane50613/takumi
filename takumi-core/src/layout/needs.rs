//! What a render tree needs from outside before it renders, read from the styled tree.

use std::{collections::BTreeSet, iter::from_fn, ops::Range, rc::Rc, sync::Arc};

use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
  context::RenderContext,
  font_style::SizedFontStyle,
  fonts::{
    font::Font,
    font_description::FontDescription,
    font_face::PendingSource,
    font_face_cache::fold_family_name,
    font_fallback_list::{FontFallbackList, ReachedFace},
    font_fallback_priority::FontFallbackPriority,
    symbols_iterator::SymbolsIterator,
  },
  layout::{
    inline::{
      image_glyph::grapheme_clusters, inline_item::InlineItemType, inline_node::InlineNode,
    },
    node::{ImageSourceInput, NodeKind, is_image_reference, resolve_image},
    tree::RenderNode,
  },
  resources::{
    font::Fonts,
    image::{ImageSource, is_svg_like},
  },
  style::{BackgroundImage, Display, Float, FontVariantCaps, IgnoredDeclaration, find_keyframes},
  text::character::{treat_as_space, treat_as_zero_width_space},
};

/// The images a render tree looks up by URL and the pending fonts its text loads.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RenderNeeds {
  /// The image URLs the tree looks up, except `data:` URIs and inline SVG.
  pub images: BTreeSet<String>,
  /// The ids of the [pending faces](crate::Fonts::register_pending) font fallback would load.
  pub faces: BTreeSet<usize>,
  /// The `@font-face` `src` URLs font fallback would load, to hand to
  /// [`Fonts::load_font_file`](crate::Fonts::load_font_file).
  pub font_files: BTreeSet<String>,
  /// The URLs of the loaded `@font-face` files font fallback draws from, which a host keeps loaded
  /// until the render runs.
  pub loaded_font_files: BTreeSet<String>,
  /// The characters no face font fallback reaches draws, the last resort included, each once in document order.
  pub missing_characters: Vec<char>,
  /// The grapheme clusters of inline text that hold a missing character, each once in document
  /// order, which a host can map to images with [`glyph_images`](crate::context::RenderContextInit).
  pub missing_clusters: Vec<String>,
  /// The families the text's `font-family` stacks or the render's fallback name that no face provides.
  pub unresolved_families: Vec<String>,
  /// The declarations and at-rules the style parser dropped from the stylesheet and the boxes' styles, each once.
  pub ignored_declarations: Vec<IgnoredDeclaration>,
}

impl Extend<RenderNeeds> for RenderNeeds {
  fn extend<I: IntoIterator<Item = RenderNeeds>>(&mut self, reads: I) {
    for read in reads {
      self.images.extend(read.images);
      self.faces.extend(read.faces);
      self.font_files.extend(read.font_files);
      self.loaded_font_files.extend(read.loaded_font_files);

      for character in read.missing_characters {
        if !self.missing_characters.contains(&character) {
          self.missing_characters.push(character);
        }
      }

      for cluster in read.missing_clusters {
        if !self.missing_clusters.contains(&cluster) {
          self.missing_clusters.push(cluster);
        }
      }

      for declaration in read.ignored_declarations {
        if !self.ignored_declarations.contains(&declaration) {
          self.ignored_declarations.push(declaration);
        }
      }

      for family in read.unresolved_families {
        let folded = fold_family_name(&family);

        if !self
          .unresolved_families
          .iter()
          .any(|known| fold_family_name(known) == folded)
        {
          self.unresolved_families.push(family);
        }
      }
    }
  }
}

impl FromIterator<RenderNeeds> for RenderNeeds {
  fn from_iter<I: IntoIterator<Item = RenderNeeds>>(reads: I) -> Self {
    let mut needs = Self::default();

    needs.extend(reads);

    needs
  }
}

/// The needs a walk collects, with the characters each fallback list has looked up.
#[derive(Default)]
struct NeedsCollector {
  needs: RenderNeeds,
  /// Each fallback list by address, held so the address stays unique, with what it has looked up.
  /// Identity is the question: two lists of one key built over different fonts reach different
  /// faces.
  walked: FxHashMap<*const FontFallbackList, WalkedCharacters>,
  /// The URLs of the loaded `@font-face` files, by the id of their data.
  loaded_font_files: FxHashMap<u64, Vec<Arc<str>>>,
  /// The characters `needs.missing_characters` holds.
  missing: FxHashSet<char>,
  /// The clusters `needs.missing_clusters` holds.
  missing_clusters: FxHashSet<String>,
  /// The families `needs.unresolved_families` holds, folded as family matching folds them.
  unresolved: FxHashSet<String>,
}

/// A fallback list and the characters it has walked, each at a fallback priority.
type WalkedCharacters = (
  Rc<FontFallbackList>,
  FxHashSet<(char, FontFallbackPriority)>,
);

impl RenderNode {
  /// Whether an inline walk passes this box without reading its content, which lays out on its own.
  fn lays_out_apart(&self) -> bool {
    self.is_out_of_flow()
      || self.context.style.base_data.float != Float::None
      || self.is_atomic_inline()
      || self.is_block_in_inline
  }

  /// The declarations and at-rules the style parser dropped from the stylesheet and the boxes' styles, each once.
  pub fn ignored_declarations(&self) -> Vec<IgnoredDeclaration> {
    let mut stack = vec![self];
    let nodes = from_fn(|| {
      let node = stack.pop()?;

      stack.extend(
        node
          .children
          .iter()
          .flat_map(|children| children.iter())
          .rev(),
      );
      Some(node)
    });

    IgnoredDeclaration::unique(
      self
        .context
        .stylesheet()
        .ignored_declarations()
        .iter()
        .chain(
          nodes
            .filter_map(|node| node.node.as_ref())
            .flat_map(|node| node.metadata.ignored.iter()),
        ),
    )
  }

  /// What this render tree needs before it renders.
  pub fn needs(&self) -> RenderNeeds {
    let mut needs = NeedsCollector {
      needs: RenderNeeds {
        ignored_declarations: self.ignored_declarations(),
        ..RenderNeeds::default()
      },
      #[cfg(feature = "font-face")]
      loaded_font_files: self.context.fonts().loaded_font_files(),
      ..NeedsCollector::default()
    };

    // The tree builder drops hidden children but keeps a hidden root.
    if self.context.style.base_data.display == Display::None {
      return needs.needs;
    }

    let mut stack = vec![(self, false)];

    // `walked`: an ancestor's inline walk already read this node's text.
    while let Some((node, walked)) = stack.pop() {
      needs.add_style(&node.context);
      needs.add_primary_face(&node.context);
      needs.add_keyframes(&node.context);

      if let Some(NodeKind::Image(image)) = node.node.as_ref().map(|node| &node.kind) {
        if let Some(url) = image.url() {
          needs.needs.images.insert(url.to_owned());
        }

        needs.add_svg_text(|| svg_image(&image.src, &node.context), &node.context);
      }

      let creates_inline_context = node.should_create_inline_layout();

      // A text laid out on its own, such as a flex item or a float, collects its own content.
      if !walked && (creates_inline_context || node.own_text().is_some()) {
        needs.add_inline_text(node);
      }

      let walks_children = walked || creates_inline_context;

      // Reversed, so the stack pops the children in document order.
      stack.extend(
        node
          .children
          .iter()
          .flat_map(|children| children.iter())
          .rev()
          .map(|child| (child, walks_children && !child.lays_out_apart())),
      );
    }

    needs.needs
  }
}

impl NeedsCollector {
  fn add_style(&mut self, context: &RenderContext) {
    let style = &context.style;
    let images = [
      style.background_data.background_image.as_ref(),
      style.misc2_data.mask_image.as_ref(),
    ]
    .into_iter()
    .flatten()
    .flat_map(|images| images.iter())
    .chain(
      (style.base_data.display == Display::ListItem)
        .then(|| style.misc_inherited1_data.list_style_image.image())
        .flatten(),
    );

    for image in images {
      if let BackgroundImage::Url(url) = image {
        if is_image_reference(url) {
          self.needs.images.insert(url.to_string());
        }

        self.add_svg_text(|| svg_url(url, context), context);
      }
    }
  }

  /// Adds the loaded `@font-face` file whose metrics size the box's font-relative lengths and lines,
  /// whether or not the box has text.
  fn add_primary_face(&mut self, context: &RenderContext) {
    if self.loaded_font_files.is_empty() {
      return;
    }

    let font = context.font(FontDescription::new(&SizedFontStyle::from_style(
      &context.style,
      context,
    )));

    if let Some(id) = font.fallback_list.primary_face() {
      insert_loaded(&mut self.needs, &self.loaded_font_files, id);
    }
  }

  /// Adds the images the box's `@keyframes` switch to.
  fn add_keyframes(&mut self, context: &RenderContext) {
    for name in context.style.misc1_data.animation_name.iter().flatten() {
      let Some(rule) = find_keyframes(context.stylesheet(), name, context.sizing.viewport) else {
        continue;
      };

      for url in rule
        .keyframes
        .iter()
        .flat_map(|keyframe| keyframe.declarations.image_urls())
      {
        if is_image_reference(url) {
          self.needs.images.insert(url.to_owned());
        }

        self.add_svg_text(|| svg_url(url, context), context);
      }
    }
  }

  /// Adds the text an SVG image's `text` elements draw.
  fn add_svg_text(&mut self, image: impl FnOnce() -> Option<ImageSource>, context: &RenderContext) {
    #[cfg(feature = "svg")]
    if let Some(ImageSource::Svg(svg)) = image() {
      for (context, text) in svg.text_runs(context) {
        let font = context.font(FontDescription::new(&SizedFontStyle::from_style(
          &context.style,
          &context,
        )));

        self.add_text(context.fonts(), &font, text);
      }
    }
    #[cfg(not(feature = "svg"))]
    let _ = (image, context);
  }

  /// Adds the text of the inline formatting context `root` establishes, collected as layout collects it.
  fn add_inline_text(&mut self, root: &RenderNode) {
    let data = InlineNode::new(root).collect_inlines();
    let context = &root.context;
    let text = &data.text_content;
    let items: Vec<_> = data
      .items
      .iter()
      .filter(|item| item.item_type == InlineItemType::Text)
      .filter_map(|item| {
        Some((
          item.start_offset()..item.end_offset(),
          item.layout_object?,
          item.is_normal_text(),
        ))
      })
      .collect();
    // Layout segments the whole text and maps only a cluster one normal text item holds, so a
    // cluster split across items reaches the fonts. Both lists run in text order, so one walk
    // pairs each cluster with the item holding it.
    let held = |items: &[(Range<usize>, _, bool)]| {
      let mut index = 0;

      grapheme_clusters(text)
        .map(|cluster| {
          while items
            .get(index)
            .is_some_and(|(range, ..)| range.end <= cluster.start)
          {
            index += 1;
          }

          let holder = items
            .get(index)
            .filter(|(range, _, normal)| {
              *normal && range.start <= cluster.start && cluster.end <= range.end
            })
            .map(|_| index);

          (cluster, holder)
        })
        .collect::<Vec<_>>()
    };
    let mut clusters = context.has_glyph_images().then(|| held(&items));
    let mut next = 0;

    for (index, (range, object, _)) in items.iter().enumerate() {
      let font = data.fonts.get(object.context());
      let mut drawn = range.start;

      while let Some((cluster, holder)) = clusters
        .as_ref()
        .and_then(|clusters| clusters.get(next))
        .filter(|(cluster, _)| cluster.start < range.end)
      {
        next += 1;

        if *holder != Some(index) {
          continue;
        }

        let Some(src) = context.glyph_image_src(&text[cluster.clone()]) else {
          continue;
        };

        self.add_text(context.fonts(), &font, &text[drawn..cluster.start]);
        if is_image_reference(src) {
          self.needs.images.insert(src.to_string());
        }
        self.add_svg_text(|| svg_url(src, context), context);
        drawn = cluster.end;
      }
      self.add_text(context.fonts(), &font, &text[drawn..range.end]);
    }

    if !text
      .chars()
      .any(|character| self.missing.contains(&character))
    {
      return;
    }

    for (cluster, holder) in clusters.get_or_insert_with(|| held(&items)) {
      let cluster = &text[cluster.clone()];

      if holder.is_some()
        && context.glyph_image_src(cluster).is_none()
        && cluster
          .chars()
          .any(|character| self.missing.contains(&character))
        && self.missing_clusters.insert(cluster.to_owned())
      {
        self.needs.missing_clusters.push(cluster.to_owned());
      }
    }
  }

  /// Adds the pending faces `font` would load to draw `text`, the loaded `@font-face` files it draws
  /// with, and the characters it has no face for, at Blink's `SymbolsIterator` priorities.
  fn add_text(&mut self, fonts: &Fonts, font: &Font, text: &str) {
    let list = &font.fallback_list;

    if !self.walked.contains_key(&Rc::as_ptr(list)) {
      let key = &font.description.fallback;

      for family in fonts
        .missing_families(key)
        .chain(fonts.missing_fallback_families(&key.selection))
      {
        if self.unresolved.insert(fold_family_name(family)) {
          self.needs.unresolved_families.push(family.to_owned());
        }
      }
    }

    let (_, walked) = self
      .walked
      .entry(Rc::as_ptr(list))
      .or_insert_with(|| (Rc::clone(list), FxHashSet::default()));
    let mut symbols = SymbolsIterator::new(text);
    let mut start = 0;
    let synthesizes_caps = font.description.variant_caps != FontVariantCaps::Normal;

    if let Some(id) = list.primary_face() {
      insert_loaded(&mut self.needs, &self.loaded_font_files, id);
    }

    while let Some((end, priority)) = symbols.consume() {
      let mut characters = text[start..end].chars().peekable();

      while let Some(character) = characters.next() {
        if !self.loaded_font_files.is_empty()
          && characters
            .peek()
            .copied()
            .is_some_and(is_variation_selector)
        {
          for id in list.loaded_faces_for_sequence(character, priority) {
            insert_loaded(&mut self.needs, &self.loaded_font_files, id);
          }
        }

        reach(
          &mut self.needs,
          &self.loaded_font_files,
          &mut self.missing,
          walked,
          list,
          character,
          priority,
        );

        // Synthesized caps shape the other case, which can fall back to another face, so request both.
        if synthesizes_caps {
          for mapped in character.to_uppercase().chain(character.to_lowercase()) {
            reach(
              &mut self.needs,
              &self.loaded_font_files,
              &mut self.missing,
              walked,
              list,
              mapped,
              priority,
            );
          }
        }
      }

      start = end;
    }
  }
}

/// Adds the face `list` reaches for `character` at `priority` to `needs`, or the character to
/// `needs.missing_characters` and `missing` when it reaches none, once per `walked` pair.
fn reach(
  needs: &mut RenderNeeds,
  loaded_font_files: &FxHashMap<u64, Vec<Arc<str>>>,
  missing: &mut FxHashSet<char>,
  walked: &mut FxHashSet<(char, FontFallbackPriority)>,
  list: &FontFallbackList,
  character: char,
  priority: FontFallbackPriority,
) {
  if !walked.insert((character, priority)) {
    return;
  }

  match list.face_for_character(character, priority) {
    Some(ReachedFace::Pending(PendingSource::Listed(id))) => {
      needs.faces.insert(id);
    }
    #[cfg(feature = "font-face")]
    Some(ReachedFace::Pending(PendingSource::Url(url))) => {
      needs.font_files.insert(url.to_string());
    }
    Some(ReachedFace::Loaded(id)) => {
      insert_loaded(needs, loaded_font_files, id);
    }
    None if !is_invisible(character) && missing.insert(character) => {
      needs.missing_characters.push(character);
    }
    None => {}
  }
}

/// Adds the loaded `@font-face` files whose data `id` names to what `needs` keeps loaded.
fn insert_loaded(needs: &mut RenderNeeds, files: &FxHashMap<u64, Vec<Arc<str>>>, id: u64) {
  for url in files.get(&id).into_iter().flatten() {
    needs.loaded_font_files.insert(url.to_string());
  }
}

/// Whether shaping draws `character` as a space or as nothing, whatever font it reaches.
/// Approximate: shaping also falls back to a decomposition the font covers, which this does not try.
fn is_invisible(character: char) -> bool {
  character.is_whitespace() || treat_as_space(character) || treat_as_zero_width_space(character)
}

/// Whether `character` picks a glyph variant of the one before it.
fn is_variation_selector(character: char) -> bool {
  matches!(character, '\u{FE00}'..='\u{FE0F}' | '\u{E0100}'..='\u{E01EF}')
}

/// The SVG `src` names when the render can read it without fetching.
fn svg_url(src: &str, context: &RenderContext) -> Option<ImageSource> {
  if is_image_reference(src) {
    return context.images().get(src).cloned();
  }

  let svg_data_uri = src
    .get(..DATA_SVG_PREFIX.len())
    .is_some_and(|prefix| prefix.eq_ignore_ascii_case(DATA_SVG_PREFIX));

  (is_svg_like(src) || svg_data_uri)
    .then(|| resolve_image(src, context).ok())
    .flatten()
}

const DATA_SVG_PREFIX: &str = "data:image/svg+xml";

/// [`svg_url`] for an image element's source, which bytes or a loaded image can also give.
fn svg_image(src: &ImageSourceInput, context: &RenderContext) -> Option<ImageSource> {
  match src {
    ImageSourceInput::Url(url) => svg_url(url, context),
    other => other.resolve(context).ok(),
  }
}

#[cfg(test)]
mod tests {
  use std::{
    collections::{BTreeSet, HashMap},
    rc::Rc,
    sync::Arc,
  };

  use super::RenderNeeds;
  use crate::{
    context::RenderContext,
    fonts::shaping::testing::{GEIST_MONO, register},
    layout::{
      inline::testing::{render_tree, render_with_fonts, span},
      node::Node,
      tree::RenderNode,
    },
    resources::{
      font::{Fonts, PendingFontFace},
      unicode_range::{UnicodeRange, UnicodeRangeSet},
    },
    style::{SizingContext, StyleSheet},
    viewport::Viewport,
  };

  const POPPINS_REGULAR: &str =
    "../assets/fonts/poppins/poppins-v24-devanagari_latin-regular.woff2";
  const LATIN: UnicodeRange = UnicodeRange::new(0x0, 0xFF);
  const CYRILLIC: UnicodeRange = UnicodeRange::new(0x400, 0x4FF);
  const CJK: UnicodeRange = UnicodeRange::new(0x4E00, 0x9FFF);

  /// A pending face of `family` at `weight` serving `range`.
  fn pending(id: usize, family: &str, weight: f32, range: UnicodeRange) -> PendingFontFace {
    PendingFontFace::new(id, family)
      .weight(weight, weight)
      .unicode_range(UnicodeRangeSet::from_iter([range]))
  }

  /// The pending faces `children` request under `css`, with Geist Mono registered first.
  fn requested(
    faces: impl IntoIterator<Item = PendingFontFace>,
    children: impl Into<Vec<Node>>,
    css: &str,
  ) -> Vec<usize> {
    let mut fonts = Fonts::default();

    register(&mut fonts, GEIST_MONO, "Geist Mono");
    requested_with(fonts, faces, children, css)
  }

  /// [`requested`] with `fonts` registered ahead of `faces`.
  fn requested_with(
    mut fonts: Fonts,
    faces: impl IntoIterator<Item = PendingFontFace>,
    children: impl Into<Vec<Node>>,
    css: &str,
  ) -> Vec<usize> {
    for face in faces {
      fonts.register_pending(face);
    }

    render_with_fonts(
      &fonts,
      Node::container(children).with_class_name("container"),
      css,
    )
    .needs()
    .faces
    .into_iter()
    .collect()
  }

  /// The characters of `probe` whose one-character pending face `children` request under `css`.
  fn shaped(probe: &str, children: impl Into<Vec<Node>>, css: &str) -> String {
    let probe: Vec<char> = probe.chars().collect();
    let faces = probe.iter().enumerate().map(|(id, &character)| {
      pending(
        id,
        "Probe",
        400.0,
        UnicodeRange::new(character as u32, character as u32),
      )
    });
    let css = format!(".container {{ font-family: Probe }} {css}");
    let mut shaped: Vec<char> = requested_with(Fonts::default(), faces, children, &css)
      .into_iter()
      .map(|id| probe[id])
      .collect();

    shaped.sort_unstable();
    shaped.into_iter().collect()
  }

  #[test]
  fn synthesized_caps_request_the_faces_of_the_other_case() {
    let css = ".container { font-variant-caps: small-caps }";

    assert_eq!(shaped("aA", [Node::text("a")], css), "Aa");
    assert_eq!(shaped("aA", [Node::text("a")], ""), "a");
  }

  #[test]
  fn requests_only_the_first_family_covering_a_character() {
    let faces = requested(
      [pending(0, "A", 400.0, LATIN), pending(1, "B", 400.0, LATIN)],
      [Node::text("Hello")],
      ".container { font-family: A, B }",
    );

    assert_eq!(faces, [0]);
  }

  #[test]
  fn requests_a_later_family_for_a_character_only_it_covers() {
    let faces = requested(
      [
        pending(0, "A", 400.0, LATIN),
        pending(1, "B", 400.0, CYRILLIC),
      ],
      [Node::text("HiЖ")],
      ".container { font-family: A, B }",
    );

    assert_eq!(faces, [0, 1]);
  }

  #[test]
  fn requests_the_weight_the_text_matches() {
    let faces = [pending(0, "A", 400.0, LATIN), pending(1, "A", 700.0, LATIN)];

    assert_eq!(
      requested(
        faces.clone(),
        [Node::text("a")],
        ".container { font-family: A }"
      ),
      [0]
    );
    assert_eq!(
      requested(
        faces,
        [Node::text("a"), Node::text("b").with_class_name("bold")],
        ".container { font-family: A } .bold { font-weight: 700 }",
      ),
      [0, 1]
    );
  }

  #[test]
  fn a_pending_weight_competes_with_a_registered_one() {
    let mut fonts = Fonts::default();

    register(&mut fonts, POPPINS_REGULAR, "A");

    assert_eq!(
      requested_with(
        fonts,
        [pending(0, "A", 700.0, LATIN)],
        [Node::text("a"), Node::text("b").with_class_name("bold")],
        ".container { font-family: A } .bold { font-weight: 700 }",
      ),
      [0]
    );
  }

  #[test]
  fn requests_nothing_a_loaded_font_earlier_in_the_stack_draws() {
    let faces = requested(
      [pending(0, "A", 400.0, LATIN)],
      [Node::text("Hello")],
      ".container { font-family: 'Geist Mono', A }",
    );

    assert!(faces.is_empty());
  }

  #[test]
  fn requests_the_unicode_range_subsets_the_text_falls_in() {
    let faces = || {
      [
        pending(0, "A", 400.0, LATIN),
        pending(1, "A", 400.0, CYRILLIC),
      ]
    };
    let css = ".container { font-family: A }";

    assert_eq!(requested(faces(), [Node::text("Ж")], css), [1]);
    assert_eq!(requested(faces(), [Node::text("Hi Ж")], css), [0, 1]);
  }

  #[test]
  fn requests_a_fallback_family_s_face_after_the_stack() {
    let faces = requested(
      [pending(0, "A", 400.0, CJK)],
      [Node::text("a中")],
      ".container { font-family: 'Geist Mono' }",
    );

    assert_eq!(faces, [0]);
  }

  #[test]
  fn requests_the_face_of_an_svg_image_s_text_font() {
    let faces = requested(
      [
        pending(0, "A", 400.0, CYRILLIC),
        pending(1, "B", 400.0, CYRILLIC),
      ],
      [Node::image(
        "<svg xmlns='http://www.w3.org/2000/svg'><text font-family='B'>Ж</text></svg>",
      )],
      ".container { font-family: A }",
    );

    assert_eq!(faces, [1]);
  }

  #[test]
  fn reports_each_character_no_face_draws_once_in_document_order() {
    let needs = render_tree(
      [
        Node::container([Node::text("a 中\u{200B}b")]).with_class_name("block"),
        Node::container([Node::text("日中\tz")]).with_class_name("block"),
      ],
      ".block { display: block }",
    )
    .needs();

    assert_eq!(needs.missing_characters, ['中', '日']);
  }

  #[test]
  fn reads_a_glyph_image_s_src_in_place_of_its_cluster_s_characters() {
    let mut fonts = Fonts::default();

    register(&mut fonts, GEIST_MONO, "Geist Mono");
    fonts.register_pending(pending(0, "B", 400.0, CYRILLIC));

    let context = RenderContext::builder()
      .fonts(fonts.snapshot())
      .sizing(
        SizingContext::builder()
          .viewport(Viewport::default())
          .build(),
      )
      .stylesheet(Arc::new(
        StyleSheet::parse(".container { display: block; font-family: 'Geist Mono' }")
          .expect("stylesheet parses"),
      ))
      .glyph_images(Rc::new(HashMap::from([
        (Arc::from("😀"), Arc::from("https://example.com/smile.svg")),
        (Arc::from("🙂"), Arc::from("data:image/svg+xml,<svg/>")),
        (Arc::from("👍"), Arc::from("https://example.com/thumb.svg")),
        (
          Arc::from("★"),
          Arc::from("<svg xmlns='http://www.w3.org/2000/svg'><text font-family='B'>Ж</text></svg>"),
        ),
      ])))
      .build();
    let needs_of = |children| {
      RenderNode::from_node(
        &context,
        Node::container(children).with_class_name("container"),
      )
      .needs()
    };
    let needs = needs_of(vec![Node::text("a😀🙂 👍🏽 中 👍🏽")]);
    // Split across two text nodes, the cluster is no one item's, so it draws from the fonts.
    let split = needs_of(vec![Node::text("x👍"), Node::text("🏽")]);

    assert!(split.images.is_empty());
    // An SVG glyph image's text reaches its own fonts, as an `<img>`'s does.
    #[cfg(feature = "svg")]
    assert_eq!(needs_of(vec![Node::text("★")]).faces, BTreeSet::from([0]));
    assert_eq!(split.missing_characters, ['👍', '🏽']);

    assert_eq!(
      needs.images,
      BTreeSet::from(["https://example.com/smile.svg".to_owned()])
    );
    assert_eq!(needs.missing_characters, ['👍', '🏽', '中']);
    assert_eq!(needs.missing_clusters, ["👍🏽", "中"]);
  }

  #[test]
  fn reports_no_character_a_pending_face_covers() {
    let mut fonts = Fonts::default();

    register(&mut fonts, GEIST_MONO, "Geist Mono");
    fonts.register_pending(pending(0, "Later", 400.0, CJK));

    let needs = render_with_fonts(
      &fonts,
      Node::container([Node::text("a中")]).with_class_name("container"),
      ".container { font-family: 'Geist Mono', Later }",
    )
    .needs();

    assert!(needs.missing_characters.is_empty());
    assert!(needs.unresolved_families.is_empty());
  }

  #[test]
  fn reports_each_family_no_face_provides_but_no_generic_keyword() {
    let needs = render_tree(
      [Node::text("a")],
      ".container { font-family: Missing, 'Geist Mono', missing, sans-serif, Absent }",
    )
    .needs();

    assert_eq!(needs.unresolved_families, ["Missing", "Absent"]);
  }

  #[test]
  fn requests_nothing_without_pending_faces() {
    let needs = render_tree([Node::text("Hello Ж")], "").needs();

    assert!(needs.faces.is_empty());
  }

  const CSS: &str = "
    .hidden { display: none; background-image: url(https://example.com/hidden.png) }
    .bg { background-image: url(https://example.com/bg.png), url(data:image/png;base64,AA) }
    .bg::before { content: 'x' url(https://example.com/before.png) }
    .mask { mask-image: url('https://example.com/mask.png') }
    .upper { text-transform: uppercase }
    .item { display: list-item; list-style: decimal inside }
  ";

  #[test]
  fn reads_nothing_under_a_hidden_root() {
    let needs = render_tree([Node::text("a")], ".container { display: none }").needs();

    assert_eq!(needs, RenderNeeds::default());
  }

  #[test]
  fn reads_a_marker_image_only_for_a_list_item() {
    let needs = render_tree(
      [Node::container([Node::text("a")]).with_class_name("plain")],
      ".container { list-style-image: url(https://example.com/marker.png) }",
    )
    .needs();

    assert!(needs.images.is_empty());
  }

  #[test]
  fn reads_images_an_animation_switches_to() {
    let needs = render_tree(
      [Node::container([]).with_class_name("spin")],
      "@keyframes swap { to { background-image: url(https://example.com/later.png) } }
       @keyframes unused { to { background-image: url(https://example.com/unused.png) } }
       .spin { animation: swap 1s }",
    )
    .needs();

    assert_eq!(
      needs.images.into_iter().collect::<Vec<_>>(),
      ["https://example.com/later.png"]
    );
  }

  #[test]
  fn capitalizes_only_where_a_word_starts() {
    let shaped = shaped(
      " abcdefABCDEF",
      [span("ab"), span("cd"), span(" ef")],
      ".span { text-transform: capitalize }",
    );

    assert_eq!(shaped, " AEbcdf");
  }

  #[test]
  fn reads_a_nested_inline_with_the_context_around_it() {
    let shaped = shaped(
      "abcdABCD",
      [
        span("ab"),
        Node::container([Node::text("cd")]).with_class_name("span"),
      ],
      ".span { text-transform: capitalize }",
    );

    assert_eq!(shaped, "Abcd");
  }

  #[test]
  fn reads_a_floated_text_in_an_inline_context() {
    let shaped = shaped(
      "aq",
      [span("a"), Node::text("q").with_class_name("float")],
      ".float { float: left }",
    );

    assert_eq!(shaped, "aq");
  }

  #[test]
  fn reads_full_width_transforms() {
    let shaped = shaped(
      "AＡ",
      [Node::text("A").with_class_name("wide")],
      ".wide { text-transform: full-width }",
    );

    assert_eq!(shaped, "Ａ");
  }

  #[test]
  fn reads_what_the_cascade_leaves() {
    let needs = render_tree(
      [
        Node::text("ab").with_class_name("upper"),
        Node::container([Node::text("z")]).with_class_name("hidden"),
        Node::container([]).with_class_name("bg"),
        Node::container([]).with_class_name("mask"),
        Node::container([Node::text("c")]).with_class_name("item"),
        Node::image("https://example.com/img.png"),
        Node::image("data:image/png;base64,AA"),
        Node::image("HTTPS://example.com/upper.png"),
        Node::image("/local.png"),
        Node::image("<svg xmlns='http://www.w3.org/2000/svg'/>"),
      ],
      CSS,
    )
    .needs();

    assert_eq!(
      needs.images.into_iter().collect::<Vec<_>>(),
      [
        "/local.png",
        "HTTPS://example.com/upper.png",
        "https://example.com/before.png",
        "https://example.com/bg.png",
        "https://example.com/img.png",
        "https://example.com/mask.png",
      ]
    );
  }

  #[test]
  fn shapes_what_the_cascade_leaves() {
    let shaped = shaped(
      " .1ABabcxz",
      [
        Node::text("ab").with_class_name("upper"),
        Node::container([Node::text("z")]).with_class_name("hidden"),
        Node::container([]).with_class_name("bg"),
        Node::container([Node::text("c")]).with_class_name("item"),
      ],
      CSS,
    );

    assert_eq!(shaped, " .1ABcx");
  }

  #[test]
  fn reads_the_text_an_inline_svg_draws() {
    let shaped = shaped(
      "QΩЖ",
      [Node::image(
        "<svg xmlns='http://www.w3.org/2000/svg'><title>Q</title><text>Ж<tspan>Ω</tspan></text></svg>",
      )],
      "",
    );

    assert_eq!(shaped, "ΩЖ");
  }

  #[test]
  fn skips_the_text_a_hidden_svg_element_holds() {
    let shaped = shaped(
      "ЖΩZ",
      [Node::image(
        "<svg xmlns='http://www.w3.org/2000/svg'><text>Ж<tspan display='none'>Ω</tspan></text><g style='display: none'><text>Z</text></g></svg>",
      )],
      "",
    );

    assert_eq!(shaped, "Ж");
  }

  #[test]
  fn reads_the_text_an_svg_data_uri_draws() {
    let chart = || [Node::container([]).with_class_name("chart")];
    let css = ".chart { width: 10px; height: 10px; background-image: url(\"data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg'><text>Ж</text></svg>\") }";

    assert_eq!(shaped("Ж", chart(), css), "Ж");
    assert!(render_tree(chart(), css).needs().images.is_empty());
  }
}
