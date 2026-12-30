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
#[derive(TypedBuilder)]
pub struct RenderResources {
  #[builder(default)]
  warnings: Warnings,
  fonts: FontsSnapshot,
  #[builder(default)]
  images: Arc<HashMap<Arc<str>, ImageSource>>,
  #[builder(default)]
  grapheme_images: GraphemeImages,
  /// What the render keeps for the renders after it, [`Cache::shared`] unless it has its own.
  #[builder(default = Cache::shared())]
  cache: Cache,
  #[builder(default)]
  stylesheet: Arc<StyleSheet>,
  #[builder(default, setter(skip))]
  font_families: ExpandedFamilies,
  #[builder(default, setter(skip))]
  font_fallback_map: FontFallbackMap,
  #[builder(default, setter(skip))]
  inline_cache: InlineLayoutCache,

  #[builder(default)]
  time_ms: u64,
  /// What [`RenderResources::valid_until_ms`] returns.
  #[builder(default = Rc::new(Cell::new(u64::MAX)), setter(skip))]
  valid_until_ms: Rc<Cell<u64>>,
  #[builder(default)]
  draw_debug_border: bool,
  #[builder(default)]
  dither_gradients: bool,
}

/// `images` with each key also under the URL it names, which has no ASCII whitespace around it.
fn keyed_by_url(
  mut images: Arc<HashMap<Arc<str>, ImageSource>>,
) -> Arc<HashMap<Arc<str>, ImageSource>> {
  let padded: Vec<_> = images
    .iter()
    .filter(|(src, _)| src.trim_ascii().len() != src.len())
    .map(|(src, image)| (Arc::from(src.trim_ascii()), image.clone()))
    .collect();

  if !padded.is_empty() {
    let images = Arc::make_mut(&mut images);

    for (url, image) in padded {
      images.entry(url).or_insert(image);
    }
  }

  images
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

impl BoxStyle {
  /// The root style of a tree that reads `resources`, with the initial value of every property.
  pub fn root(mut resources: RenderResources, sizing: SizingContext) -> Self {
    resources.images = keyed_by_url(resources.images);
    #[cfg(feature = "font-face")]
    {
      resources.fonts = resources.fonts.with_font_faces(
        &resources.stylesheet,
        sizing.viewport,
        resources.cache.font_faces(),
      );
    }

    Self {
      resolved: Rc::new(ResolvedStyle {
        resources: Rc::new(resources),
        sizing,
        current_color: AbsoluteColor::BLACK,
        style: ComputedStyle::default(),
      }),
      text_decorations: AppliedTextDecorations::default(),
      collapsed_borders: false,
      table_cell_style: None,
      is_rule: false,
      control: None,
      image_density: 1.0,
      #[cfg(feature = "svg")]
      svg_element: false,
    }
  }

  /// This root with `style` for its properties.
  pub fn with_style(mut self, style: ComputedStyle) -> Self {
    Rc::make_mut(&mut self.resolved).style = style;
    self
  }

  /// This root with `color` as its `currentColor`.
  pub fn with_color(mut self, color: AbsoluteColor) -> Self {
    Rc::make_mut(&mut self.resolved).current_color = color;
    self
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
    let list = self.font_fallback_map.get(&self.fonts, key);
    let monospace = (list.missing_monospace && !key.family.is_preset).then_some("monospace");

    for family in list.missing_family.as_deref().into_iter().chain(monospace) {
      self
        .warnings
        .push_once(("family", family), || WarningKind::UnresolvedFontFamily {
          family: family.into(),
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
  /// A root styled with `css` and no registered fonts.
  pub(crate) fn styled(css: &str) -> Self {
    Self::root(
      RenderResources::builder()
        .fonts(Fonts::default().snapshot())
        .stylesheet(Arc::new(StyleSheet::parse(css).expect("stylesheet parses")))
        .build(),
      SizingContext::builder()
        .viewport(Viewport::default())
        .build(),
    )
  }

  /// A context with no registered fonts whose `color` is `current_color`.
  pub(crate) fn with_current_color(current_color: AbsoluteColor) -> Self {
    Self::root(
      RenderResources::builder()
        .fonts(Fonts::default().snapshot())
        .build(),
      SizingContext::builder()
        .viewport(Viewport::new((800, 600)))
        .build(),
    )
    .with_color(current_color)
  }
}
