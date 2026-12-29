//! Blink's [`StyleResolver`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/css/resolver/style_resolver.h):
//! the style an element computes under its parent.

use std::{borrow::Cow, rc::Rc, sync::Arc};

use smallvec::SmallVec;

use crate::{
  context::{BoxStyle, ResolvedStyle},
  fonts::{font_description::FontFallbackKey, font_fallback_list::FontFallbackList},
  layout::{
    node::{HtmlTag, Node, NodeStyleLayers},
    table::TABLE_CELL_TAGS,
  },
  matching::{MatchedDeclarationsView, NodeMatchedDeclarations},
  resources::font::PrimaryFontMetrics,
  style::{
    AbsoluteColor, AnimationOrigin, CascadeOrigin, CascadeSource, ColorInput, ComputedStyle,
    ComputedValue, ElementAnimations, FontUnits, LangAttribute, Length, LineHeight, LonghandId,
    MatchedStyleCache, MatchedStyleKey, PropertyMask, Registrations, SizingContext,
    Style as NodeStyle, StyleDeclaration, StyleDeclarationBlock, UnicodeBidi,
  },
  viewport::ColorScheme,
};
#[cfg(feature = "fragmentation")]
use crate::{
  layout::node::NodeKind,
  matching::{MatchRoot, match_stylesheets_in_containers},
  style::{Display, rules::page_rule::PageContext},
};

/// Where each of an element's declarations cascades from, in cascade order.
type CascadeSources = SmallVec<[CascadeSource; 16]>;

pub(super) fn registered_custom_property_parent_style<'a>(
  parent_style: &'a ComputedStyle,
  registrations: &Registrations,
) -> Cow<'a, ComputedStyle> {
  // Every element below the first to take the registrations carries them already, and
  // `inherited` hands a child each one's value from there.
  if registrations.is_empty() || parent_style.custom_properties.registers(registrations) {
    return Cow::Borrowed(parent_style);
  }

  let mut adjusted_parent = parent_style.clone();

  adjusted_parent
    .custom_properties
    .register_in_scope(registrations);
  Cow::Owned(adjusted_parent)
}

impl BoxStyle {
  /// The fallback list of `style`'s font at `font_size`, shared across the render.
  pub(crate) fn fallback_list(
    &self,
    style: &ComputedStyle,
    font_size: f32,
  ) -> Rc<FontFallbackList> {
    let sizing = SizingContext {
      font_size,
      ..self.sizing.clone()
    };

    self.resources.font_fallback_list(&FontFallbackKey {
      family: self
        .resources
        .expand_font_family(&style.inherited_data.font_family),
      selection: style.font_selection_description(&sizing),
      computed_size: font_size,
      specified_size: font_size,
    })
  }

  /// Blink's `ComputedStyle::GetFontHeight` source: the metrics of `style`'s primary font at
  /// `font_size`.
  pub(crate) fn primary_font_metrics(
    &self,
    style: &ComputedStyle,
    font_size: f32,
  ) -> Option<PrimaryFontMetrics> {
    self
      .fallback_list(style, font_size)
      .primary_simple_font_data()?
      .font_metrics()
  }

  /// A child's cascaded style and its element-owned important declarations.
  fn cascade(
    &self,
    node_layers: NodeStyleLayers,
    matched_declarations: &MatchedDeclarationsView<'_>,
  ) -> (NodeStyle, CascadeSources) {
    let mut style = NodeStyle::default();
    let mut sources = CascadeSources::new();
    let mut source = |style: &NodeStyle, origin: CascadeOrigin, layer: usize, rule: usize| {
      sources.resize(
        style.declarations.declarations.len(),
        CascadeSource {
          origin,
          layer,
          rule,
        },
      );
    };
    // A matched rule keeps one identity across its normal and important blocks, after the
    // identities of the blocks that are no stylesheet's rule.
    const STYLE_ATTRIBUTE: usize = 4;

    let direction = node_layers.direction;

    // html.css's bidi rules, around the preset so `bdo`'s override wins.
    // <https://html.spec.whatwg.org/multipage/rendering.html#bidi-rendering>
    if direction.isolate {
      style.push(StyleDeclaration::unicode_bidi(UnicodeBidi::Isolate), false);
      source(&style, CascadeOrigin::UserAgent, 0, 0);
    }

    if let Some(preset) = node_layers.preset {
      match Arc::try_unwrap(preset) {
        Ok(preset) if !direction.isolate => style = preset,
        Ok(preset) => style.append_block(preset.declarations),
        Err(preset) => style.declarations.append_shared(&preset.declarations),
      }
      for declaration in &mut style.declarations.declarations {
        if let StyleDeclaration::FontFamily(family) = declaration {
          family.mark_preset();
        }
      }
      source(&style, CascadeOrigin::UserAgent, 0, 1);
    }

    if direction.plaintext {
      style.push(
        StyleDeclaration::unicode_bidi(UnicodeBidi::Plaintext),
        false,
      );
      source(&style, CascadeOrigin::UserAgent, 0, 2);
    }

    // Blink's `StyleResolver::MatchPresentationalHints`, `dir` among them.
    if let Some(unicode_bidi) = direction.auto_unicode_bidi {
      style.push(StyleDeclaration::unicode_bidi(unicode_bidi), false);
    }

    if let Some(presentation) = node_layers.presentation {
      style.append_block(presentation.declarations);
    }

    if let Some(dir) = direction.direction {
      style.push(StyleDeclaration::direction(dir), false);
    }

    source(&style, CascadeOrigin::PresentationalHint, 0, 3);

    for declarations in matched_declarations.normal() {
      style.merge_matched_block(declarations);
      source(
        &style,
        CascadeOrigin::Author,
        declarations.layer,
        STYLE_ATTRIBUTE + 1 + declarations.position,
      );
    }

    // An element's own declarations outrank selector-based ones at the same
    // importance.
    let (inline_normal, inline_important) = node_layers
      .inline
      .map(|inline| StyleDeclarationBlock::from(*inline).split_importance())
      .unzip();

    if let Some(inline_normal) = inline_normal {
      style.append_block(inline_normal);
      source(&style, CascadeOrigin::Author, usize::MAX, STYLE_ATTRIBUTE);
    }

    for declarations in matched_declarations.important() {
      style.merge_matched_block(declarations);
      source(
        &style,
        CascadeOrigin::AuthorImportant,
        declarations.layer,
        STYLE_ATTRIBUTE + 1 + declarations.position,
      );
    }

    if let Some(inline_important) = inline_important {
      style.append_block(inline_important);
      source(
        &style,
        CascadeOrigin::AuthorImportant,
        usize::MAX,
        STYLE_ATTRIBUTE,
      );
    }

    (style, sources)
  }

  /// This style as a child inherits it, with the stylesheet's registered custom properties.
  fn inherited_style(&self) -> Cow<'_, ComputedStyle> {
    if self.resources.stylesheet().property_rules().is_empty() {
      return Cow::Borrowed(&self.style);
    }

    // Registrations come only from this render's stylesheet, so a style that carries any carries
    // them all, and its descendants take them through `inherited`.
    let mut style = if self.style.custom_properties.has_registrations() {
      Cow::Borrowed(&self.style)
    } else {
      self.registered_inherited_style()
    };

    if let Some(custom_properties) = style.custom_properties.with_computed_values(&self.sizing) {
      style.to_mut().custom_properties = custom_properties;
    }
    style
  }

  /// [`Self::inherited_style`] for a style the stylesheet's `@property` rules have not reached yet,
  /// out of line so the common path stays small.
  #[inline(never)]
  fn registered_inherited_style(&self) -> Cow<'_, ComputedStyle> {
    let registrations = self
      .resources
      .stylesheet()
      .active_registrations(self.sizing.viewport);

    registered_custom_property_parent_style(&self.style, &registrations)
  }

  /// The context of a box of the page context that `declarations` style under this one, as
  /// Blink's `StyleForPage` and `StyleForPageMargins` cascade them.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn for_page_box(&self, declarations: StyleDeclarationBlock) -> Self {
    let layers = NodeStyleLayers {
      inline: Some(Box::new(NodeStyle::from(declarations))),
      ..NodeStyleLayers::default()
    };
    let (style, sizing, current_color) =
      self.resolve_uncached_child_style(layers, &MatchedDeclarationsView::default(), false);

    Self::from_parent(self, style, sizing, current_color)
  }

  /// Resolves a generated box's style and sizing from its matched declarations.
  pub(in crate::layout) fn resolve_pseudo_style(
    &self,
    pseudo_matched: &MatchedDeclarationsView<'_>,
  ) -> (ComputedStyle, SizingContext, AbsoluteColor) {
    self.resolve_uncached_child_style(NodeStyleLayers::default(), pseudo_matched, false)
  }

  /// Resolves a child's style and sizing from its matched declarations, sharing the style a box
  /// with the same preset resolved to from the same declarations under an equal parent.
  pub(crate) fn resolve_child_style(
    &self,
    node: &mut Node,
    source_order: usize,
    matched_declarations: &[NodeMatchedDeclarations<'_>],
    cache: Option<&mut MatchedStyleCache>,
  ) -> Rc<ResolvedStyle> {
    let default_matched = MatchedDeclarationsView::default();
    let matched = matched_declarations
      .get(source_order)
      .map(NodeMatchedDeclarations::element)
      .unwrap_or(&default_matched);
    // `rem` resolves against the viewport in a tree built in code, and the `<html>` element in a
    // parsed document.
    let is_document_root = source_order == 0 && node.is_element(HtmlTag::Html);
    let mut layers = node.take_style_layers();

    if let Some(cell_style) = &self.table_cell_style
      && node
        .html_tag()
        .is_some_and(|tag| TABLE_CELL_TAGS.contains(&tag))
    {
      layers
        .presentation
        .get_or_insert_default()
        .append_block(cell_style.declarations.clone());
    }

    // A context noting reads of the parent's colour resolves every style itself, so that a shared
    // style cannot skip the note.
    let key = (cache.is_some()
      && layers.is_preset_only()
      && !is_document_root
      && self.sizing.current_color_read.is_none())
    .then(|| {
      MatchedStyleKey::new(
        matched,
        layers.direction.isolate,
        &self.sizing,
        self.current_color,
      )
    });

    if let (Some(cache), Some(key)) = (cache.as_deref(), &key)
      && let Some(resolved) = cache.get(key, self, layers.preset.as_deref())
    {
      return resolved;
    }

    let preset = key.as_ref().and(layers.preset.clone());
    let (style, sizing, current_color) =
      self.resolve_uncached_child_style(layers, matched, is_document_root);
    let resolved = Rc::new(ResolvedStyle {
      resources: Rc::clone(&self.resources),
      style,
      sizing,
      current_color,
    });

    // A style an animation or a query container decided holds for this box alone.
    if let (Some(cache), Some(key)) = (cache, key)
      && resolved.style.misc1_data.animation_name.is_empty()
      && !resolved.sizing.container_read.get()
    {
      let inherits_explicitly = matched.inherits_explicitly()
        || preset
          .as_ref()
          .is_some_and(|preset| preset.declarations.inherits_explicitly());

      cache.insert(
        key,
        Rc::clone(&self.resolved),
        preset,
        inherits_explicitly,
        Rc::clone(&resolved),
      );
    }

    resolved
  }

  /// Resolves a child's style and sizing from its style layers and matched declarations.
  fn resolve_uncached_child_style(
    &self,
    layers: NodeStyleLayers,
    matched: &MatchedDeclarationsView<'_>,
    is_document_root: bool,
  ) -> (ComputedStyle, SizingContext, AbsoluteColor) {
    let lang = layers.lang.clone();
    // What reads the container through the parent's sizing while the child resolves is the
    // child's read.
    let parent_read = self.sizing.container_read.take();

    let (declarations, sources) = self.cascade(layers, matched);
    let inherited_parent = self.inherited_style();
    let animating = declarations.may_animate().then(|| declarations.clone());
    let mut base = declarations.inherit_element(
      &inherited_parent,
      lang.as_ref(),
      is_document_root,
      &sources,
      None,
    );
    let animations = animating.and_then(|declarations| {
      let base_sizing = self.child_sizing(&base, &self.sizing, is_document_root);
      // Blink computes an animation's times against the element's base style, and the animated
      // style keeps them, whatever font size it animates to.
      let times = base.misc1_data_mut();

      times.animation_duration.make_computed(&base_sizing);
      times.animation_delay.make_computed(&base_sizing);
      ElementAnimations::new(
        &base,
        self.resources.stylesheet(),
        self.resources.time_ms(),
        &base_sizing,
      )
      .map(|animations| (declarations, animations))
    });
    let mut style = match animations {
      Some((declarations, animations)) => self.animated_style(
        declarations,
        &sources,
        base,
        &animations,
        &inherited_parent,
        (lang.as_ref(), is_document_root),
      ),
      None => base,
    };
    let sizing = self.child_sizing(&style, &self.sizing, is_document_root);

    // `sizing` makes the element's own line height the `lh` basis, against which its specified
    // line height would resolve again.
    if let LineHeight::Length(length) = &style.inherited_data.line_height
      && !matches!(length, Length::Px(_))
    {
      style.inherited_data_mut().line_height =
        LineHeight::Length(Length::Px(sizing.to_css(sizing.line_height)));
    }
    style.make_computed(&sizing);
    if self.sizing.container_read.replace(parent_read) {
      sizing.container_read.set(true);
    }
    let current_color = style.inherited_data.color.resolve(self.current_color);

    // Blink's `Color::ApplyValue`: `currentColor` in a colour function of `color` is the parent's
    // colour, so the function resolves when `color` computes.
    if style.inherited_data.color.is_unresolved_color_function() {
      self.sizing.note_current_color_read();
      style.inherited_data_mut().color = ColorInput::Value(current_color);
    }
    (style, sizing, current_color)
  }

  /// The style `declarations` cascade to with `animations`, as Blink's `ApplyAnimatedStyle`
  /// cascades an element again with its animations once `base`, its style without them, decided
  /// them. The animation longhands keep their values in `base`, as Blink's `kNotAnimation` filter
  /// keeps them.
  fn animated_style(
    &self,
    declarations: NodeStyle,
    sources: &[CascadeSource],
    base: ComputedStyle,
    animations: &ElementAnimations<'_>,
    inherited_parent: &ComputedStyle,
    (lang, is_document_root): (Option<&LangAttribute>, bool),
  ) -> ComputedStyle {
    // The cascade decides which animated longhands an important declaration hides; the preview
    // that samples the custom properties leaves out the ones any does.
    let longhands = animations.longhands();
    let mut previewed = longhands;

    previewed.difference(&declarations.important_longhands(sources));

    let preview = self.previewed_style(&base, animations, &previewed);
    let cascade = |declarations: NodeStyle, custom_properties| {
      let origin = AnimatedStyle {
        context: self,
        animations,
        longhands,
        custom_properties,
      };

      declarations.inherit_element(
        inherited_parent,
        lang,
        is_document_root,
        sources,
        Some(&origin),
      )
    };
    let sampled = self.sampled_custom_properties(&preview, animations);
    let mut style = if sampled.is_empty() {
      cascade(declarations, sampled)
    } else {
      let style = cascade(declarations.clone(), sampled.clone());
      // A registered value reads the font size, colour scheme, and colour the cascade ends with,
      // which a longhand reading an animated custom property through `var()` still changes, as
      // Blink applies the custom properties an element's other longhands read after them. It
      // interpolates from the custom properties before the animations, as the preview holds them.
      let mut reference = style.clone();

      reference.custom_properties = preview.custom_properties.clone();

      let resampled = self.sampled_custom_properties(&reference, animations);

      if resampled == sampled {
        style
      } else {
        cascade(declarations, resampled)
      }
    };

    style.copy_longhands(&LonghandId::animation(), &base);
    style
  }

  /// `base` once its high-priority `longhands` animate, so a keyframed `light-dark()` resolves in
  /// the animated colour scheme.
  fn previewed_style(
    &self,
    base: &ComputedStyle,
    animations: &ElementAnimations<'_>,
    longhands: &PropertyMask,
  ) -> ComputedStyle {
    let mut style = base.clone();

    for (phase, mut group) in LonghandId::high_priority().into_iter().enumerate() {
      group.intersect(longhands);
      self.apply_animations(animations, &mut style, &group, phase);
    }
    style
  }

  /// The custom properties `animations` set, sampled against the font and colour of `style`.
  fn sampled_custom_properties(
    &self,
    style: &ComputedStyle,
    animations: &ElementAnimations<'_>,
  ) -> Vec<(String, String)> {
    let sizing = self.child_sizing(style, &self.sizing, false);

    animations.custom_properties(style, &sizing, self.child_current_color(style, &sizing))
  }

  /// Applies the animations of `longhands` to `style` in `phase` of the cascade: `color-scheme`
  /// against the parent, `color` and the fonts against the parent in the scheme the element uses,
  /// the rest against the element's own font and colour.
  fn apply_animations(
    &self,
    animations: &ElementAnimations<'_>,
    style: &mut ComputedStyle,
    longhands: &PropertyMask,
    phase: usize,
  ) {
    match phase {
      0 => animations.apply(style, longhands, &self.sizing, self.current_color),
      1 => {
        let sizing = self
          .sizing
          .clone()
          .with_color_scheme(self.used_color_scheme(style));

        animations.apply(style, longhands, &sizing, self.current_color);
      }
      _ => {
        let sizing = self.child_sizing(style, &self.sizing, false);
        let current_color = self.child_current_color(style, &sizing);

        animations.apply(style, longhands, &sizing, current_color);
        if sizing.container_read.get() {
          self.sizing.container_read.set(true);
        }
      }
    }
  }

  /// The colour scheme a child with `style` uses.
  fn used_color_scheme(&self, style: &ComputedStyle) -> ColorScheme {
    style
      .inherited_data
      .color_scheme
      .used(self.sizing.viewport.color_scheme)
  }

  /// The `currentColor` of a child with `style` resolving against `sizing`.
  fn child_current_color(&self, style: &ComputedStyle, sizing: &SizingContext) -> AbsoluteColor {
    style
      .inherited_data
      .color
      .resolve_color_value(sizing.color_scheme)
      .resolve(self.current_color)
  }

  /// The sizing a child with `style` resolves against. Its font size resolves in
  /// `font_size_basis`, and a document root sets the root font metrics itself.
  fn child_sizing(
    &self,
    style: &ComputedStyle,
    font_size_basis: &SizingContext,
    is_document_root: bool,
  ) -> SizingContext {
    // Only the initial context has no root cap height yet. It has read no font, so the top node's
    // `cap` and `rcap` read the initial font here, before any length resolves.
    let initial_cap = self.sizing.root_cap.is_none().then(|| self.initial_cap());
    let initial_basis = initial_cap.map(|cap| SizingContext {
      cap,
      root_cap: Some(cap),
      ..font_size_basis.clone()
    });
    let basis = initial_basis.as_ref().unwrap_or(font_size_basis);
    let font_size = style
      .inherited_data
      .font_size
      .to_px(basis, font_size_basis.font_size);
    if basis.container_read.get() {
      font_size_basis.container_read.set(true);
    }
    let fallback_list = self.fallback_list(style, font_size);
    let metrics = fallback_list
      .primary_simple_font_data()
      .and_then(|font| font.font_metrics());
    // Blink's `ComputedStyleUtils::ZeroInlineSize`: `ch` reads `PrimaryFontWithDigitZero`.
    let ch = fallback_list
      .primary_simple_font_data_with_digit_zero()
      .and_then(|font| font.font_metrics())
      .map_or(0.0, |metrics| metrics.zero_width);
    // Blink's `FontSizes::Ex`: the x-height of the primary font, or half an em when it has none.
    let ex = metrics
      .and_then(|metrics| metrics.x_height)
      .unwrap_or(font_size / 2.0);
    // Blink's `FontSizes::Cap`: the cap height of the primary font, or zero without one.
    let cap = metrics.map_or(0.0, |metrics| metrics.cap_height);
    let normal_basis = match style.inherited_data.line_height {
      LineHeight::Normal => metrics.map_or(font_size, PrimaryFontMetrics::line_spacing),
      _ => 0.0,
    };
    let mut sizing = self.sizing.with_font_metrics(
      font_size,
      self
        .sizing
        .root_font_size
        .or_else(|| is_document_root.then_some(font_size)),
      self.sizing.line_height,
      self.sizing.root_line_height,
      FontUnits { ch, ex, cap },
    );
    // A tree built in code has no `<html>` root, so `rcap` reads the initial font at the
    // viewport's font size, as `rem` reads the viewport's font size.
    sizing.root_cap = sizing.root_cap.or(if is_document_root {
      Some(cap)
    } else {
      initial_cap
    });
    // Blink's `CSSToLengthConversionData::LineHeightSize`: `lh` reads the element's own line
    // height, which resolves against its own font size.
    let line_height = style
      .inherited_data
      .line_height
      .to_px(&sizing, normal_basis);

    sizing.line_height = line_height;
    sizing.root_line_height = sizing
      .root_line_height
      .or_else(|| is_document_root.then_some(line_height));
    sizing.with_color_scheme(self.used_color_scheme(style))
  }

  /// The cap height of the font the initial style selects at the viewport's font size.
  fn initial_cap(&self) -> f32 {
    let font_size = self.sizing.to_device(self.sizing.viewport.font_size);

    self
      .fallback_list(&ComputedStyle::default(), font_size)
      .primary_simple_font_data()
      .and_then(|font| font.font_metrics())
      .map_or(0.0, |metrics| metrics.cap_height)
  }
}

/// An element's animations as the animation origin of its cascade.
struct AnimatedStyle<'a> {
  context: &'a BoxStyle,
  animations: &'a ElementAnimations<'a>,
  /// The longhands they set.
  longhands: PropertyMask,
  custom_properties: Vec<(String, String)>,
}

impl AnimationOrigin for AnimatedStyle<'_> {
  fn longhands(&self) -> PropertyMask {
    self.longhands
  }

  fn custom_properties(&self) -> &[(String, String)] {
    &self.custom_properties
  }

  fn apply(&self, style: &mut ComputedStyle, longhands: &PropertyMask, phase: usize) {
    self
      .context
      .apply_animations(self.animations, style, longhands, phase);
  }
}

#[cfg(feature = "fragmentation")]
impl PageContext {
  /// The page context `root` gives as the root element under `parent_context`, as Blink's
  /// `StyleForPage` inherits the root's style. Without an `@page` rule to read it, the root is
  /// not styled and the context is the initial one.
  pub fn from_root(parent_context: &BoxStyle, root: &Node) -> Self {
    let Some(matched) = Self::matched(parent_context, root, MatchRoot::Element) else {
      return Self::default();
    };

    Self::of_root(parent_context, root, 0, &matched)
  }

  /// [`Self::from_root`] for the first root element `initial_containing_block` holds, or the
  /// initial page context when it holds none.
  pub fn from_initial_containing_block(
    parent_context: &BoxStyle,
    initial_containing_block: &Node,
  ) -> Self {
    let Some(matched) = Self::matched(
      parent_context,
      initial_containing_block,
      MatchRoot::InitialContainingBlock,
    ) else {
      return Self::default();
    };
    let resolved = parent_context.resolve_child_style(
      &mut initial_containing_block.without_children_keeping_direction(),
      0,
      &matched,
      None,
    );
    let context = BoxStyle::from_resolved(parent_context, resolved);
    let mut source_order = 1;

    for root in initial_containing_block.children().unwrap_or_default() {
      if !matches!(root.kind, NodeKind::Text(_)) {
        return Self::of_root(&context, root, source_order, &matched);
      }

      source_order += root.subtree_len();
    }

    Self::default()
  }

  /// The declarations the stylesheet of `parent_context` matches in `tree`, or `None` when it has
  /// no `@page` rule to read a page context.
  fn matched<'s>(
    parent_context: &'s BoxStyle,
    tree: &Node,
    root_kind: MatchRoot,
  ) -> Option<Vec<NodeMatchedDeclarations<'s>>> {
    let stylesheet = parent_context.resources.stylesheet();

    (!stylesheet.page_rules.is_empty()).then(|| {
      match_stylesheets_in_containers(
        (tree, root_kind),
        &[stylesheet],
        parent_context.sizing.viewport,
        parent_context.resources.cache().tailwind(),
        None,
        parent_context.style.inherited_language(),
        parent_context.resources.warnings(),
      )
    })
  }

  /// The page context of `root`, the node at `source_order` in `matched`. A `display: none` root
  /// gives the initial one, as Blink's `StyleForPage` does.
  fn of_root(
    context: &BoxStyle,
    root: &Node,
    source_order: usize,
    matched: &[NodeMatchedDeclarations<'_>],
  ) -> Self {
    let resolved = context.resolve_child_style(
      &mut root.without_children_keeping_direction(),
      source_order,
      matched,
      None,
    );

    if resolved.style.base_data.display == Display::None {
      return Self::of_hidden_root();
    }

    Self::of_root_context(BoxStyle::from_resolved(context, resolved))
  }
}
