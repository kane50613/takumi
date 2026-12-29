use std::{
  cell::Cell,
  collections::HashMap,
  rc::Rc,
  sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
  },
};

use typed_builder::TypedBuilder;

#[cfg(test)]
use crate::{resources::font::Fonts, viewport::Viewport};

use crate::{
  diagnostics::Warnings,
  font_style::ExpandedFamilies,
  fonts::{
    font::Font,
    font_description::{FontDescription, FontFallbackKey},
    font_fallback_list::FontFallbackList,
    font_fallback_map::FontFallbackMap,
  },
  form_control::Control,
  geometry::{ComputedLayout, Point},
  layout::inline::{GraphemeImages, InlineLayoutCache},
  resources::{cache::Cache, font::FontsSnapshot, image::ImageSource},
  style::{
    AbsoluteColor, Affine, AppliedTextDecorations, ComputedStyle, MatchedStyleCache, SizingContext,
    Style, StyleSheet,
  },
};

/// What every context of one render shares.
struct RenderShared {
  warnings: Warnings,
  fonts: FontsSnapshot,
  images: Rc<HashMap<Arc<str>, ImageSource>>,
  grapheme_images: GraphemeImages,
  cache: Cache,
  stylesheet: Arc<StyleSheet>,
  font_families: ExpandedFamilies,
  font_fallback_map: FontFallbackMap,
  inline_cache: InlineLayoutCache,
  matched_styles: MatchedStyleCache,
  time_ms: u64,
  /// What [`RenderContext::valid_until_ms`] returns.
  valid_until_ms: Rc<Cell<u64>>,
  draw_debug_border: bool,
  dither_gradients: bool,
}

/// The values a render starts from, collected by [`RenderContext::builder`].
#[derive(TypedBuilder)]
#[builder(
  builder_type(name = RenderContextBuilder),
  build_method(into = RenderContext)
)]
pub struct RenderContextInit {
  #[builder(default)]
  warnings: Warnings,
  fonts: FontsSnapshot,
  sizing: SizingContext,
  #[builder(default = Affine::IDENTITY)]
  transform: Affine,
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

impl From<RenderContextInit> for RenderContext {
  fn from(init: RenderContextInit) -> Self {
    Self {
      shared: Rc::new(RenderShared {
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
        matched_styles: MatchedStyleCache::default(),
        time_ms: init.time_ms,
        valid_until_ms: Rc::new(Cell::new(u64::MAX)),
        draw_debug_border: init.draw_debug_border,
        dither_gradients: init.dither_gradients,
      }),
      sizing: init.sizing,
      transform: init.transform,
      paint_offset: Cell::new(Point::ZERO),
      fragment_index: Cell::new(0),
      current_color: init.current_color,
      style: init.style,
      text_decorations: AppliedTextDecorations::default(),
      collapsed_borders: init.collapsed_borders,
      table_cell_style: None,
      is_rule: false,
      control: None,
      image_density: 1.0,
      #[cfg(feature = "svg")]
      svg_element: false,
      identity: BoxIdentity::new(),
    }
  }
}

/// Which box a context belongs to, compared where Blink compares `LayoutObject` or
/// `ComputedStyle` pointers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BoxId(u64);

/// The [`BoxId`] a context holds. A clone is another box's context, so it takes a new id, as a
/// copy at another address would compare unequal by pointer.
struct BoxIdentity(BoxId);

impl BoxIdentity {
  fn new() -> Self {
    static NEXT: AtomicU64 = AtomicU64::new(0);

    Self(BoxId(NEXT.fetch_add(1, Ordering::Relaxed)))
  }
}

impl Clone for BoxIdentity {
  fn clone(&self) -> Self {
    Self::new()
  }
}

/// The context for the internal rendering.
#[derive(Clone)]
#[non_exhaustive]
pub struct RenderContext {
  shared: Rc<RenderShared>,
  /// The sizing context.
  pub sizing: SizingContext,
  /// The scale factor for the image renderer.
  pub transform: Affine,
  /// Blink's paint offset of the space the box's layout location is measured in.
  paint_offset: Cell<Point<f32>>,
  /// Which of the box's fragments the painter entered, as [`Self::paint_offset`] is.
  fragment_index: Cell<usize>,
  /// What the `currentColor` value is resolved to.
  pub current_color: AbsoluteColor,
  /// The style after inheritance.
  pub style: Rc<ComputedStyle>,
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
  identity: BoxIdentity,
}

/// A [`RenderContextBuilder`] with nothing set yet.
type UnsetRenderContextBuilder =
  RenderContextBuilder<((), (), (), (), (), (), (), (), (), (), (), (), (), ())>;

impl RenderContext {
  /// The diagnostics of this call, shared with its child boxes.
  pub fn warnings(&self) -> &Warnings {
    &self.shared.warnings
  }
  /// Starts a root context; `fonts` and `sizing` are required.
  pub fn builder() -> UnsetRenderContextBuilder {
    RenderContextInit::builder()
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

  /// The box this context belongs to.
  pub fn box_id(&self) -> BoxId {
    self.identity.0
  }

  /// Blink's paint offset of the space the box's layout location is measured in.
  pub fn paint_offset(&self) -> Point<f32> {
    self.paint_offset.get()
  }

  /// Which of the box's fragments the painter entered.
  pub fn fragment_index(&self) -> usize {
    self.fragment_index.get()
  }

  /// Sets the box to paint its fragment `fragment_index`, its layout location measured from
  /// `paint_offset`.
  pub(crate) fn enter_fragment(&self, paint_offset: Point<f32>, fragment_index: usize) {
    self.paint_offset.set(paint_offset);
    self.fragment_index.set(fragment_index);
  }

  /// Blink's paint offset of the border box at `layout`, the box this context styles.
  pub fn box_paint_offset(&self, layout: ComputedLayout) -> Point<f32> {
    self.paint_offset() + layout.location
  }

  /// The font snapshot this render draws with.
  pub fn fonts(&self) -> &FontsSnapshot {
    &self.shared.fonts
  }

  /// The active time for animation sampling.
  pub fn time_ms(&self) -> u64 {
    self.sample_time(|time_ms| (time_ms, 0))
  }

  /// Samples the time, which holds the render until the time the sample says it changes.
  pub(crate) fn sample_time<T>(&self, sample: impl FnOnce(u64) -> (T, u64)) -> T {
    let (value, until) = sample(self.shared.time_ms);
    let valid_until = &self.shared.valid_until_ms;

    valid_until.set(valid_until.get().min(until));
    value
  }

  /// The first later time the render can paint differently: `u64::MAX` for never, 0 once anything
  /// read [`Self::time_ms`], which holds for that time alone.
  #[doc(hidden)]
  pub fn valid_until_ms(&self) -> u64 {
    self.shared.valid_until_ms.get()
  }

  /// Takes the time of `host`, so what reads it here ends the host's hold too.
  #[cfg(feature = "svg")]
  pub(crate) fn share_clock(&mut self, host: &Self) {
    if let Some(shared) = Rc::get_mut(&mut self.shared) {
      shared.time_ms = host.shared.time_ms;
      shared.valid_until_ms = Rc::clone(&host.shared.valid_until_ms);
    }
  }

  /// Whether to draw debug borders.
  pub fn draw_debug_border(&self) -> bool {
    self.shared.draw_debug_border
  }

  /// Whether gradient fills dither before quantizing, set from the render's `dithering` option.
  pub fn dither_gradients(&self) -> bool {
    self.shared.dither_gradients
  }

  /// The resources fetched externally.
  pub(crate) fn images(&self) -> &HashMap<Arc<str>, ImageSource> {
    &self.shared.images
  }

  pub(crate) fn grapheme_images(&self) -> &GraphemeImages {
    &self.shared.grapheme_images
  }

  /// What the render keeps for the renders after it.
  pub fn cache(&self) -> &Cache {
    &self.shared.cache
  }

  /// The stylesheets to apply before layout/rendering.
  pub(crate) fn stylesheet(&self) -> &Arc<StyleSheet> {
    &self.shared.stylesheet
  }

  pub(crate) fn inline_cache(&self) -> &InlineLayoutCache {
    &self.shared.inline_cache
  }

  pub(crate) fn font_families(&self) -> &ExpandedFamilies {
    &self.shared.font_families
  }

  /// Per-render cache of the styles boxes resolved from the declarations they matched.
  pub(crate) fn matched_styles(&self) -> &MatchedStyleCache {
    &self.shared.matched_styles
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
    self
      .shared
      .font_fallback_map
      .get(&self.shared.fonts, key, self.warnings())
  }

  /// Blink's `CreateAnonymousStyleWithDisplay`, keeping the parent's applied text decorations.
  /// https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/css/resolver/style_resolver.cc
  pub(crate) fn for_anonymous(parent: &Self) -> Self {
    Self {
      shared: parent.shared.clone(),
      sizing: parent.sizing.clone(),
      transform: parent.transform,
      paint_offset: parent.paint_offset.clone(),
      fragment_index: parent.fragment_index.clone(),
      current_color: parent.current_color,
      style: Rc::new(ComputedStyle::for_anonymous(&parent.style, &parent.sizing)),
      text_decorations: parent.text_decorations.clone(),
      collapsed_borders: parent.collapsed_borders,
      table_cell_style: parent.table_cell_style.clone(),
      is_rule: false,
      control: None,
      image_density: 1.0,
      #[cfg(feature = "svg")]
      svg_element: false,
      identity: BoxIdentity::new(),
    }
  }

  pub(crate) fn from_parent(
    parent: &Self,
    style: impl Into<Rc<ComputedStyle>>,
    sizing: SizingContext,
    current_color: AbsoluteColor,
  ) -> Self {
    let style = style.into();

    Self {
      shared: parent.shared.clone(),
      text_decorations: parent.text_decorations.for_child(
        &parent.style,
        &style,
        &sizing,
        current_color,
      ),
      sizing,
      transform: parent.transform,
      paint_offset: parent.paint_offset.clone(),
      fragment_index: parent.fragment_index.clone(),
      current_color,
      style,
      collapsed_borders: false,
      table_cell_style: parent.table_cell_style.clone(),
      is_rule: false,
      control: None,
      image_density: 1.0,
      #[cfg(feature = "svg")]
      svg_element: false,
      identity: BoxIdentity::new(),
    }
  }

  /// The style to change in place, copied first when another box shares it.
  pub(crate) fn style_mut(&mut self) -> &mut ComputedStyle {
    Rc::make_mut(&mut self.style)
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
impl RenderContext {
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
