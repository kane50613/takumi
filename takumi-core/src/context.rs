use std::{cell::Cell, collections::HashMap, ops::Deref, rc::Rc, sync::Arc};

use typed_builder::TypedBuilder;

#[cfg(test)]
use crate::{resources::font::Fonts, viewport::Viewport};

use crate::{
  diagnostics::{WarningKind, Warnings},
  font_style::ExpandedFamilies,
  fonts::{
    font::Font,
    font_description::{FontDescription, FontFallbackKey},
    font_fallback_list::FontFallbackList,
    font_fallback_map::FontFallbackMap,
  },
  form_control::Control,
  layout::inline::{GraphemeImages, InlineLayoutCache},
  resources::{cache::Cache, font::FontsSnapshot, image::ImageSource},
  style::{AbsoluteColor, AppliedTextDecorations, ComputedStyle, SizingContext, Style, StyleSheet},
};

/// Fonts, images, caches, warnings and the clock shared by a document.
pub struct RenderResources {
  warnings: Warnings,
  fonts: FontsSnapshot,
  images: Rc<HashMap<Arc<str>, ImageSource>>,
  grapheme_images: GraphemeImages,
  cache: Cache,
  stylesheet: Arc<StyleSheet>,
  font_families: ExpandedFamilies,
  font_fallback_map: FontFallbackMap,
  inline_cache: InlineLayoutCache,

  time_ms: u64,
  /// What [`RenderResources::valid_until_ms`] returns.
  valid_until_ms: Rc<Cell<u64>>,
  draw_debug_border: bool,
  dither_gradients: bool,
}

/// The root style and document resources collected by [`BoxStyle::builder`].
#[derive(TypedBuilder)]
#[builder(
  builder_type(name = BoxStyleBuilder),
  build_method(into = BoxStyle)
)]
pub struct BoxStyleInit {
  #[builder(default = Warnings::empty())]
  warnings: Warnings,
  fonts: FontsSnapshot,
  sizing: SizingContext,
  #[builder(default = AbsoluteColor::BLACK)]
  current_color: AbsoluteColor,
  #[builder(default, setter(into))]
  style: Rc<ComputedStyle>,
  #[builder(default = 0)]
  time_ms: u64,
  #[builder(default = false)]
  draw_debug_border: bool,
  #[builder(default = false)]
  dither_gradients: bool,
  #[builder(default = false)]
  collapsed_borders: bool,
  #[builder(default)]
  images: Rc<HashMap<Arc<str>, ImageSource>>,
  /// The image `src` each grapheme cluster draws as.
  #[builder(default)]
  grapheme_images: GraphemeImages,
  /// What the render keeps for the renders after it, [`Cache::shared`] unless it has its own.
  #[builder(default = Cache::shared())]
  cache: Cache,
  #[builder(default)]
  stylesheet: Arc<StyleSheet>,
}

/// `images` with each key also under the URL it names, which has no ASCII whitespace around it.
fn keyed_by_url(
  mut images: Rc<HashMap<Arc<str>, ImageSource>>,
) -> Rc<HashMap<Arc<str>, ImageSource>> {
  let padded: Vec<_> = images
    .iter()
    .filter(|(src, _)| src.trim_ascii().len() != src.len())
    .map(|(src, image)| (Arc::from(src.trim_ascii()), image.clone()))
    .collect();

  if !padded.is_empty() {
    let images = Rc::make_mut(&mut images);

    for (url, image) in padded {
      images.entry(url).or_insert(image);
    }
  }

  images
}

impl From<BoxStyleInit> for BoxStyle {
  fn from(init: BoxStyleInit) -> Self {
    Self {
      resolved: Rc::new(ResolvedStyle {
        resources: Rc::new(RenderResources {
          warnings: init.warnings,
          #[cfg(feature = "font-face")]
          fonts: init.fonts.with_font_faces(
            &init.stylesheet,
            init.sizing.viewport,
            init.cache.font_faces(),
          ),
          #[cfg(not(feature = "font-face"))]
          fonts: init.fonts,
          images: keyed_by_url(init.images),
          grapheme_images: init.grapheme_images,
          cache: init.cache,
          stylesheet: init.stylesheet,
          font_families: ExpandedFamilies::default(),
          font_fallback_map: FontFallbackMap::default(),
          inline_cache: InlineLayoutCache::default(),
          time_ms: init.time_ms,
          valid_until_ms: Rc::new(Cell::new(u64::MAX)),
          draw_debug_border: init.draw_debug_border,
          dither_gradients: init.dither_gradients,
        }),
        sizing: init.sizing,
        current_color: init.current_color,
        style: Rc::unwrap_or_clone(init.style),
      }),
      text_decorations: AppliedTextDecorations::default(),
      collapsed_borders: init.collapsed_borders,
      table_cell_style: None,
      is_rule: false,
      control: None,
      image_density: 1.0,
      #[cfg(feature = "svg")]
      svg_element: false,
    }
  }
}

/// The result of resolving declarations under a parent, shared across cache hits.
#[derive(Clone)]
pub struct ResolvedStyle {
  /// Fonts, images and other resources used to resolve and paint this style.
  pub resources: Rc<RenderResources>,
  /// The inherited and cascaded properties.
  pub style: ComputedStyle,
  /// The bases for resolving lengths in this style.
  pub sizing: SizingContext,
  /// The computed value of currentColor.
  pub current_color: AbsoluteColor,
}

impl Deref for BoxStyle {
  type Target = ResolvedStyle;
  fn deref(&self) -> &ResolvedStyle {
    &self.resolved
  }
}

/// A box's resolved style with the decorations and HTML attributes that apply to this box.
#[derive(Clone)]
#[non_exhaustive]
pub struct BoxStyle {
  pub(crate) resolved: Rc<ResolvedStyle>,
  /// The decorations the box's text paints, from it and the boxes around it.
  pub(crate) text_decorations: AppliedTextDecorations,
  /// Whether this box is a table that collapses its borders, or one of its cells.
  pub(crate) collapsed_borders: bool,
  /// What the nearest enclosing `<table>`'s attributes give its cells.
  pub(crate) table_cell_style: Option<Rc<Style>>,
  /// Whether this box is an `<hr>` with its preset.
  pub(crate) is_rule: bool,
  /// The control this box is, which the painter fills.
  pub(crate) control: Option<Control>,
  /// The pixel density of the image the box draws, which divides its natural size.
  pub(crate) image_density: f32,
  /// Whether an SVG drawn in this context is an `svg` element's content, which inherits the box's
  /// `color` as an inline `svg` does.
  #[cfg(feature = "svg")]
  pub(crate) svg_element: bool,
}

/// A [`BoxStyleBuilder`] with nothing set yet.
type UnsetBoxStyleBuilder = BoxStyleBuilder<((), (), (), (), (), (), (), (), (), (), (), (), ())>;

impl BoxStyle {
  /// Starts a root style; `fonts` and `sizing` are required.
  pub fn builder() -> UnsetBoxStyleBuilder {
    BoxStyleInit::builder()
  }

  /// This context for drawing the content of an `svg` element, whose SVG inherits the box's `color`
  /// where an image's is isolated from it.
  #[cfg(feature = "svg")]
  pub fn for_svg_element(&self) -> Self {
    Self {
      svg_element: true,
      ..self.clone()
    }
  }

  /// Whether an SVG drawn in this context is an `svg` element's content, which takes the box's
  /// `color`.
  #[cfg(feature = "svg")]
  pub fn is_svg_element(&self) -> bool {
    self.svg_element
  }

  /// Takes the time of `host`, so what reads it here ends the host's hold too.
  #[cfg(feature = "svg")]
  pub(crate) fn share_clock(&mut self, host: &Self) {
    if let Some(shared) = Rc::get_mut(&mut Rc::make_mut(&mut self.resolved).resources) {
      shared.time_ms = host.resources.time_ms;
      shared.valid_until_ms = Rc::clone(&host.resources.valid_until_ms);
    }
  }
}

impl RenderResources {
  /// The warnings of this call, shared by every box.
  pub fn warnings(&self) -> &Warnings {
    &self.warnings
  }

  /// The font snapshot this render draws with.
  pub fn fonts(&self) -> &FontsSnapshot {
    &self.fonts
  }

  /// The active time for animation sampling.
  pub fn time_ms(&self) -> u64 {
    self.sample_time(|time_ms| (time_ms, 0))
  }

  /// Samples the time, which holds the render until the time the sample says it changes.
  pub(crate) fn sample_time<T>(&self, sample: impl FnOnce(u64) -> (T, u64)) -> T {
    let (value, until) = sample(self.time_ms);
    let valid_until = &self.valid_until_ms;

    valid_until.set(valid_until.get().min(until));
    value
  }

  /// The first later time the render can paint differently: `u64::MAX` for never, 0 once anything
  /// read [`Self::time_ms`], which holds for that time alone.
  #[doc(hidden)]
  pub fn valid_until_ms(&self) -> u64 {
    self.valid_until_ms.get()
  }

  /// Whether to draw debug borders.
  pub fn draw_debug_border(&self) -> bool {
    self.draw_debug_border
  }

  /// Whether gradient fills dither before quantizing, set from the render's `dithering` option.
  pub fn dither_gradients(&self) -> bool {
    self.dither_gradients
  }

  /// The resources fetched externally.
  pub(crate) fn images(&self) -> &HashMap<Arc<str>, ImageSource> {
    &self.images
  }

  pub(crate) fn grapheme_images(&self) -> &GraphemeImages {
    &self.grapheme_images
  }

  /// What the render keeps for the renders after it.
  pub fn cache(&self) -> &Cache {
    &self.cache
  }

  /// The stylesheets to apply before layout/rendering.
  pub(crate) fn stylesheet(&self) -> &Arc<StyleSheet> {
    &self.stylesheet
  }

  pub(crate) fn inline_cache(&self) -> &InlineLayoutCache {
    &self.inline_cache
  }

  pub(crate) fn font_families(&self) -> &ExpandedFamilies {
    &self.font_families
  }

  /// The font `description` names, its fallback list shared across the render.
  pub(crate) fn font(&self, description: FontDescription) -> Font {
    Font {
      fallback_list: self.font_fallback_list(&description.fallback),
      description,
    }
  }

  /// Blink's `FontFallbackMap::Get`: the fallback list `key` names, shared across the render.
  pub(crate) fn font_fallback_list(&self, key: &FontFallbackKey) -> Rc<FontFallbackList> {
    let list = self.font_fallback_map.get(&self.fonts, key, &self.warnings);
    if list.missing_monospace && !key.family.is_preset {
      self.warnings.push_once(("family", "monospace"), || {
        WarningKind::UnresolvedFontFamily {
          family: "monospace".into(),
        }
      });
    }
    list
  }
}

impl BoxStyle {
  /// Blink's `CreateAnonymousStyleWithDisplay`, keeping the parent's applied text decorations.
  /// https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/css/resolver/style_resolver.cc
  pub(crate) fn for_anonymous(parent: &Self) -> Self {
    Self {
      resolved: Rc::new(ResolvedStyle {
        resources: Rc::clone(&parent.resources),
        sizing: parent.sizing.clone(),
        current_color: parent.current_color,
        style: ComputedStyle::for_anonymous(&parent.style, &parent.sizing),
      }),
      text_decorations: parent.text_decorations.clone(),
      collapsed_borders: parent.collapsed_borders,
      table_cell_style: parent.table_cell_style.clone(),
      is_rule: false,
      control: None,
      image_density: 1.0,
      #[cfg(feature = "svg")]
      svg_element: false,
    }
  }

  pub(crate) fn from_parent(
    parent: &Self,
    style: ComputedStyle,
    sizing: SizingContext,
    current_color: AbsoluteColor,
  ) -> Self {
    Self::from_resolved(
      parent,
      Rc::new(ResolvedStyle {
        resources: Rc::clone(&parent.resources),
        style,
        sizing,
        current_color,
      }),
    )
  }

  pub(crate) fn from_resolved(parent: &Self, resolved: Rc<ResolvedStyle>) -> Self {
    Self {
      text_decorations: parent.text_decorations.for_child(
        &parent.style,
        &resolved.style,
        &resolved.sizing,
        resolved.current_color,
      ),
      resolved,
      collapsed_borders: false,
      table_cell_style: parent.table_cell_style.clone(),
      is_rule: false,
      control: None,
      image_density: 1.0,
      #[cfg(feature = "svg")]
      svg_element: false,
    }
  }

  /// The style to change in place, copied first when another box shares it.
  pub(crate) fn style_mut(&mut self) -> &mut ComputedStyle {
    &mut Rc::make_mut(&mut self.resolved).style
  }

  /// Blink's `ComputedStyle::HasBackground`.
  pub(crate) fn has_background(&self) -> bool {
    self.style.has_background_image()
      || !self
        .style
        .background_data
        .background_color
        .resolve(self.current_color)
        .is_fully_transparent()
  }

  /// Blockifies `display`, leaving a shared style shared when it is already block-level.
  pub(crate) fn blockify(&mut self) {
    let display = self.style.base_data.display.as_blockified();

    if display != self.style.base_data.display {
      self.style_mut().base_data_mut().display = display;
    }
  }
}

#[cfg(test)]
impl BoxStyle {
  /// A context with no registered fonts whose `color` is `current_color`.
  pub(crate) fn with_current_color(current_color: AbsoluteColor) -> Self {
    Self::builder()
      .fonts(Fonts::default().snapshot())
      .sizing(
        SizingContext::builder()
          .viewport(Viewport::new((800, 600)))
          .build(),
      )
      .current_color(current_color)
      .build()
  }
}
