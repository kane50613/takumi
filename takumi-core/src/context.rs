#[cfg(all(feature = "animation", feature = "timeline"))]
use std::num::NonZeroU32;
use std::{cell::RefCell, collections::HashMap, ops::Deref, rc::Rc, sync::Arc};

use typed_builder::TypedBuilder;

#[cfg(test)]
use crate::{resources::font::Fonts, viewport::Viewport};

#[doc(hidden)]
pub use crate::timeline::LocalTimeKey;
#[cfg(feature = "timeline")]
use crate::timeline::TimedWindowValue;
use crate::{
  budget::{Budget, STYLE_LIST_BYTES, SVG_PAINTED},
  diagnostics::{WarningKind, Warnings},
  fonts::{
    font::Font,
    font_description::{FontDescription, FontFallbackKey},
    font_fallback_list::{FontFallbackList, FontFallbackMap},
    simple_font_data::SimpleFontData,
  },
  form_control::Control,
  geometry::Size,
  layout::inline::{GraphemeImages, InlineLayoutCache, RunMetrics, TextFace},
  resources::{cache::Cache, font::FontsSnapshot, image::ImageSource},
  style::{
    AbsoluteColor, AnimationSpan, AppliedTextDecorations, ComputedStyle, MotionPaths,
    SizingContext, Style, StyleSheet, resolved_animation_spans,
  },
  timeline::{TimedCull, TimedWindow},
};

/// Fonts, images, caches, warnings and the clock shared by a document.
#[derive(TypedBuilder)]
pub struct RenderResources {
  #[builder(default)]
  warnings: Warnings,
  #[builder(default = Budget::new(SVG_PAINTED), setter(skip))]
  commands: Budget,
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
  progress: RefCell<RenderProgress>,
  #[builder(default, setter(skip))]
  motion_paths: MotionPaths,
  /// What the styles of the boxes may still copy of their lists.
  #[builder(default = Budget::new(STYLE_LIST_BYTES), setter(skip))]
  style_lists: Budget,
  #[builder(default)]
  time_ms: u64,
  /// Whether inactive timed subtrees (`data-start` / `data-duration`) are culled.
  #[builder(default, setter(skip))]
  pub(crate) cull_timed: TimedCull,
  /// The resources of the box an inline SVG draws in, whose time it reads.
  #[builder(default, setter(skip))]
  host: Option<Rc<RenderResources>>,
  #[builder(default)]
  draw_debug_border: bool,
  #[builder(default)]
  dither_gradients: bool,
}

/// What a render has worked out so far, for the boxes after it and for its caller.
struct RenderProgress {
  font_fallback_map: FontFallbackMap,
  inline_cache: InlineLayoutCache,
  /// What [`RenderResources::valid_until_ms`] returns.
  valid_until_ms: u64,
  #[cfg(feature = "timeline")]
  timed_windows: Vec<TimedWindowValue>,
}

impl Default for RenderProgress {
  fn default() -> Self {
    Self {
      font_fallback_map: FontFallbackMap::default(),
      inline_cache: InlineLayoutCache::default(),
      valid_until_ms: u64::MAX,
      #[cfg(feature = "timeline")]
      timed_windows: Vec::new(),
    }
  }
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
  /// What the cascade measured this style's lengths by, which its children inherit.
  sizing: SizingContext,
  /// Its font, which most boxes share with their parent. A root's is `None` until a box asks.
  font: Option<Rc<Font>>,
  /// Local `[start_ms, end_ms]` span of active `@starting-style` transitions on this box.
  #[cfg(all(feature = "animation", feature = "timeline"))]
  transition_span: Option<(u32, NonZeroU32)>,
}

impl ResolvedStyle {
  /// A child of `parent` with `style`, whose lengths `sizing` finished, and `current_color` as its
  /// computed `color`.
  pub(crate) fn new(
    parent: &Self,
    mut style: ComputedStyle,
    sizing: SizingContext,
    current_color: AbsoluteColor,
  ) -> Self {
    style.set_current_color(current_color);

    let description =
      FontDescription::new(&style, sizing.font_size, sizing.viewport.effective_dpr());
    let font = parent
      .font
      .as_ref()
      .filter(|font| font.is_described_by(&description))
      .cloned()
      .unwrap_or_else(|| Rc::new(parent.resources.font(description)));

    Self {
      resources: Rc::clone(&parent.resources),
      style,
      sizing,
      font: Some(font),
      #[cfg(all(feature = "animation", feature = "timeline"))]
      transition_span: None,
    }
  }

  /// Blink's `ComputedStyle::GetFont`.
  pub(crate) fn inline_font(&self) -> Rc<Font> {
    self.font.clone().unwrap_or_else(|| {
      Rc::new(self.resources.font(FontDescription::new(
        &self.style,
        self.font_size(),
        self.zoom(),
      )))
    })
  }

  /// What the cascade resolves the lengths of this style's children and generated boxes by, and
  /// SVG those of its attributes. Layout and paint read computed lengths and [`Self::zoom`].
  pub(crate) fn cascade_sizing(&self) -> &SizingContext {
    &self.sizing
  }

  /// Timeline spans of the CSS animations on this style whose `@keyframes` rules resolve against
  /// the document stylesheet (and theme keyframes) for this box's viewport.
  #[cfg(all(feature = "animation", feature = "timeline"))]
  pub(crate) fn with_transition_span(mut self, span: Option<(u32, NonZeroU32)>) -> Self {
    self.transition_span = span;
    self
  }

  /// Timeline spans of the CSS animations and entry transitions on this style.
  #[cfg(all(feature = "animation", feature = "timeline"))]
  pub fn animation_spans(&self) -> impl Iterator<Item = AnimationSpan> + '_ {
    let keyframes = resolved_animation_spans(&self.style, &self.resources.stylesheet, &self.sizing);
    let transition = self
      .transition_span
      .map(|(start_ms, end_ms)| AnimationSpan::Finite {
        start_ms: u64::from(start_ms),
        end_ms: u64::from(end_ms.get()),
      })
      .into_iter();
    keyframes.chain(transition)
  }

  /// Timeline spans of the CSS animations on this style whose `@keyframes` rules resolve against
  /// the document stylesheet (and theme keyframes) for this box's viewport.
  #[cfg(not(all(feature = "animation", feature = "timeline")))]
  pub fn animation_spans(&self) -> impl Iterator<Item = AnimationSpan> + '_ {
    resolved_animation_spans(&self.style, &self.resources.stylesheet, &self.sizing)
  }

  /// Device pixels per CSS px, Blink's `EffectiveZoom`.
  #[inline]
  pub fn zoom(&self) -> f32 {
    self.sizing.viewport.effective_dpr()
  }

  /// The computed font size in device pixels.
  #[inline]
  pub fn font_size(&self) -> f32 {
    self.sizing.font_size
  }

  /// CSS px in device pixels.
  #[inline]
  pub(crate) fn to_device(&self, css_px: f32) -> f32 {
    css_px * self.zoom()
  }

  /// The computed `color`, which `currentColor` stands for.
  #[inline]
  pub fn current_color(&self) -> AbsoluteColor {
    self
      .style
      .inherited_data
      .color
      .resolve(AbsoluteColor::BLACK)
  }

  /// The box `offset-path` resolves against, for a box of `size`. Approximate: the query container
  /// or the viewport stands for Blink's `GetReferenceBox`.
  pub(crate) fn offset_path_box(&self, size: Size<f32>) -> Size<f32> {
    let container = self.sizing.container_size;
    let viewport = self.sizing.viewport.size;
    let side = |container: Option<f32>, viewport: Option<u32>, side| {
      container
        .filter(|length| *length > 0.0)
        .or(viewport.map(|length| length as f32))
        .unwrap_or(side)
    };

    Size {
      width: side(container.width, viewport.width, size.width),
      height: side(container.height, viewport.height, size.height),
    }
  }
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
  /// Nearest enclosing timed window.
  pub(crate) timed_window: TimedWindow,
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
      resources.fonts = resources
        .fonts
        .with_font_faces(&resources.stylesheet, sizing.viewport);
    }

    Self {
      resolved: Rc::new(ResolvedStyle {
        resources: Rc::new(resources),
        sizing,
        style: ComputedStyle::default(),
        font: None,
        #[cfg(all(feature = "animation", feature = "timeline"))]
        transition_span: None,
      }),
      text_decorations: AppliedTextDecorations::default(),
      collapsed_borders: false,
      table_cell_style: None,
      is_rule: false,
      control: None,
      image_density: 1.0,
      timed_window: TimedWindow::default(),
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
    self.style_mut().set_current_color(color);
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
    self.timed_window = host.timed_window.clone();
    if let Some(shared) = Rc::get_mut(&mut Rc::make_mut(&mut self.resolved).resources) {
      shared.host = Some(Rc::clone(&host.resources));
    }
  }

  /// Disables timed-subtree culling so every timed element stays in the tree for inspection.
  #[doc(hidden)]
  #[inline(always)]
  pub fn disable_timed_culling(&mut self) {
    TimedCull::disable_on(&mut self.resolved);
  }

  /// Returns this style with timed-subtree culling disabled.
  #[doc(hidden)]
  #[inline(always)]
  pub fn without_timed_culling(mut self) -> Self {
    TimedCull::disable_on(&mut self.resolved);
    self
  }

  /// `(start_ms, end_ms)` of the nearest enclosing timed element (`(0, None)` when untimed).
  #[doc(hidden)]
  #[inline]
  pub fn timed_window(&self) -> (u64, Option<u64>) {
    self.timed_window.bounds(&self.resources)
  }

  /// Active local animation time in milliseconds for this box's subtree clock.
  #[inline(always)]
  pub fn time_ms(&self) -> u64 {
    self.timed_window.local_time_ms(&self.resources)
  }

  /// Local animation time in milliseconds for this box's subtree clock.
  #[inline(always)]
  pub(crate) fn local_time_ms(&self) -> u64 {
    self.time_ms()
  }

  /// Cache key for an animated image's local sample time (`()` when `timeline` is off).
  #[doc(hidden)]
  #[inline(always)]
  pub fn local_time_key(&self, animated: bool) -> LocalTimeKey {
    LocalTimeKey::for_box(self, animated)
  }

  /// Samples this box's local clock, holding the render until the sample says it changes.
  #[cfg(any(feature = "png", feature = "gif", feature = "webp"))]
  #[inline(always)]
  pub(crate) fn sample_time<T>(&self, sample: impl FnOnce(u64) -> (T, u64)) -> T {
    self.timed_window.sample_time(&self.resources, sample)
  }
}

#[cfg(feature = "timeline")]
impl RenderResources {
  fn clock_owner(&self) -> &Self {
    self.host.as_deref().map_or(self, Self::clock_owner)
  }

  /// Document animation time without invalidating [`Self::valid_until_ms`].
  pub(crate) fn raw_time_ms(&self) -> u64 {
    self.clock_owner().time_ms
  }

  /// Clamps [`Self::valid_until_ms`] so the frame does not hold past `until`.
  pub(crate) fn hold_until(&self, until: u64) {
    let mut progress = self.clock_owner().progress.borrow_mut();
    progress.valid_until_ms = progress.valid_until_ms.min(until);
  }

  /// Restores [`Self::valid_until_ms`] after an internal probe pass.
  pub(crate) fn restore_valid_until(&self, until: u64) {
    self.clock_owner().progress.borrow_mut().valid_until_ms = until;
  }

  /// Registers resolved timed windows for boxes under this document and returns their base index.
  pub(crate) fn register_timed_windows(
    &self,
    windows: impl IntoIterator<Item = TimedWindowValue>,
  ) -> u32 {
    let mut progress = self.clock_owner().progress.borrow_mut();
    let base = progress.timed_windows.len() as u32;
    progress.timed_windows.extend(windows);
    base
  }

  /// Looks up a previously registered 1-based timed window index.
  #[inline]
  pub(crate) fn timed_window_value(&self, idx: u32) -> TimedWindowValue {
    self.clock_owner().progress.borrow().timed_windows[idx as usize - 1]
  }
}

impl RenderResources {
  /// A picture or a run spends its commands each time it paints, even on a cache hit.
  #[doc(hidden)]
  pub fn paint(&self, commands: u64) -> bool {
    if let Err(limit) = self.commands.spend(commands) {
      limit.warn(&self.warnings, "paint commands in a document");
      return false;
    }
    true
  }

  /// The warnings of this call, shared by every box.
  pub fn warnings(&self) -> &Warnings {
    &self.warnings
  }

  /// The font snapshot this render draws with.
  pub fn fonts(&self) -> &FontsSnapshot {
    &self.fonts
  }

  /// Document animation time; only `timeline` reads this directly so boxes always use local time.
  pub(crate) fn document_time_ms(&self) -> u64 {
    self.sample_document_time(|time_ms| (time_ms, 0))
  }

  /// Samples the document clock, holding the render until the time the sample says it changes.
  pub(crate) fn sample_document_time<T>(&self, sample: impl FnOnce(u64) -> (T, u64)) -> T {
    if let Some(host) = &self.host {
      return host.sample_document_time(sample);
    }

    let (value, until) = sample(self.time_ms);
    let mut progress = self.progress.borrow_mut();

    progress.valid_until_ms = progress.valid_until_ms.min(until);
    value
  }

  /// The first later time the render can paint differently: `u64::MAX` for never, 0 once anything
  /// read [`BoxStyle::time_ms`], which holds for that time alone.
  #[doc(hidden)]
  pub fn valid_until_ms(&self) -> u64 {
    self.progress.borrow().valid_until_ms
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

  /// The paths its boxes move along.
  pub(crate) fn motion_paths(&self) -> &MotionPaths {
    &self.motion_paths
  }

  /// Charges the lists `style` does not share with `parent`, with a warning once those of a render
  /// take too much.
  pub(crate) fn charge_style_lists(&self, style: &ComputedStyle, parent: &ComputedStyle) {
    let bytes = style.copied_list_bytes(parent);

    if bytes > 0 && self.style_lists.spend(bytes as u64).is_err() {
      self
        .warnings
        .push_once("style lists", || WarningKind::DroppedValue {
          message: format!(
            "left out the styles of the elements after the first {} MiB of lists, such as \
             `box-shadow` or `background-image`, since each element whose style differs copies \
             them.",
            STYLE_LIST_BYTES >> 20
          ),
        });
    }
  }

  /// Whether [`Self::charge_style_lists`] found too much, which leaves every later element without
  /// a style of its own.
  pub(crate) fn style_lists_spent(&self) -> bool {
    self.style_lists.exhausted()
  }

  /// What the render keeps for the renders after it.
  pub fn cache(&self) -> &Cache {
    &self.cache
  }

  /// The stylesheets to apply before layout/rendering.
  pub(crate) fn stylesheet(&self) -> &Arc<StyleSheet> {
    &self.stylesheet
  }

  /// The face runs of `font` with `metrics` draw in, shared with recent ones.
  pub(crate) fn share_face(&self, font: &SimpleFontData, metrics: RunMetrics) -> Rc<TextFace> {
    self
      .progress
      .borrow_mut()
      .inline_cache
      .share_face(font, metrics)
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
    let list = self
      .progress
      .borrow_mut()
      .font_fallback_map
      .get(&self.fonts, key);
    let monospace = (list.missing_monospace && !key.family.is_preset()).then_some("monospace");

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
        style: ComputedStyle::for_anonymous(&parent.style, &parent.sizing),
        font: parent.font.clone(),
        #[cfg(all(feature = "animation", feature = "timeline"))]
        transition_span: None,
      }),
      text_decorations: parent.text_decorations.clone(),
      collapsed_borders: parent.collapsed_borders,
      table_cell_style: parent.table_cell_style.clone(),
      is_rule: false,
      control: None,
      image_density: 1.0,
      timed_window: parent.timed_window.clone(),
      #[cfg(feature = "svg")]
      svg_element: false,
    }
  }

  pub(crate) fn from_resolved(parent: &Self, resolved: Rc<ResolvedStyle>) -> Self {
    Self {
      text_decorations: parent.text_decorations.for_child(&parent.style, &resolved),
      resolved,
      collapsed_borders: false,
      table_cell_style: parent.table_cell_style.clone(),
      is_rule: false,
      control: None,
      image_density: 1.0,
      timed_window: parent.timed_window.clone(),
      #[cfg(feature = "svg")]
      svg_element: false,
    }
  }

  /// Measures the container units of its children by `size`.
  pub(crate) fn set_container_size(&mut self, size: Size<Option<f32>>) {
    Rc::make_mut(&mut self.resolved).sizing.container_size = size;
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
        .resolve(self.current_color())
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

#[cfg(test)]
mod tests {
  use std::sync::Arc;

  use crate::{
    context::{BoxStyle, RenderResources},
    diagnostics::Warnings,
    layout::{node::Node, tree::Boxes},
    resources::font::Fonts,
    style::{SizingContext, StyleSheet},
    viewport::Viewport,
  };

  const SHADOWS: &str = "i { box-shadow: 0 0 red, 0 0 red } .wide { flex-grow: 1 }";

  fn context(warnings: Warnings) -> BoxStyle {
    context_of(SHADOWS, warnings)
  }

  fn context_of(css: &str, warnings: Warnings) -> BoxStyle {
    BoxStyle::root(
      RenderResources::builder()
        .warnings(warnings)
        .fonts(Fonts::default().snapshot())
        .stylesheet(Arc::new(StyleSheet::parse(css).expect("parses")))
        .build(),
      SizingContext::builder()
        .viewport(Viewport::default())
        .build(),
    )
  }

  fn elements() -> Node {
    Node::container([
      Node::container([]).with_tag_name("i"),
      Node::container([]).with_tag_name("i"),
    ])
  }

  #[test]
  fn elements_that_share_a_style_are_charged_for_its_lists_once() {
    let context = context(Warnings::empty());
    let before = context.resources.style_lists.remaining().unwrap();
    let tree = Boxes::from_node(&context, elements());
    let shadows = &tree
      .root()
      .children()
      .next()
      .unwrap()
      .context
      .style
      .misc1_data
      .box_shadow;
    let bytes = size_of_val(shadows.as_deref().unwrap()) as u64;

    assert_eq!(
      before - context.resources.style_lists.remaining().unwrap(),
      bytes
    );
  }

  #[test]
  fn a_value_of_a_variable_is_charged_and_one_of_the_sheet_is_not() {
    let long = "x".repeat(4096);
    let charged = |css: &str| {
      let context = context_of(css, Warnings::empty());
      let before = context.resources.style_lists.remaining().unwrap();
      let tree = Boxes::from_node(&context, elements());
      let spent = before - context.resources.style_lists.remaining().unwrap();

      drop(tree);
      spent as usize
    };

    for (property, value) in [
      ("hyphenate-character", format!("'{long}'")),
      ("list-style-type", format!("'{long}'")),
      ("page", long.clone()),
      ("background-image", format!("url('{long}')")),
      ("filter", format!("url('#{long}')")),
      ("fill", format!("url('#{long}')")),
      ("font-feature-settings", vec!["'liga' 1"; 600].join(", ")),
      ("font-family", format!("'{long}'")),
      ("marker", format!("url('#{long}')")),
      ("content", format!("'{long}'")),
      ("content", format!("attr(title, '{long}')")),
      ("content", format!("counters(item, '{long}')")),
      ("content", format!("counter({long})")),
      ("counter-increment", long.clone()),
      ("counter-reset", long.clone()),
      ("counter-set", long.clone()),
    ] {
      let written = charged(&format!("i {{ {property}: {value} }}"));
      let substituted = charged(&format!("i {{ --v: {value}; {property}: var(--v) }}"));

      assert!(
        substituted > written + 3000,
        "{property}: {written} {substituted}"
      );
    }

    // The sheet holds its own list of counters, however long.
    let names = |count: usize| {
      let names: String = (0..count).map(|index| format!(" c{index}")).collect();

      charged(&format!("i {{ counter-reset:{names} }}"))
    };

    assert_eq!(names(300), names(1));

    // A shorthand's longhands hold one value between them, which is charged once.
    let value = format!("url('#{long}')");
    let [shorthand, longhand] = ["marker", "marker-start"]
      .map(|property| charged(&format!("i {{ --v: {value}; {property}: var(--v) }}")));

    assert_eq!(shorthand, longhand);
  }

  #[test]
  fn elements_past_the_allowance_for_lists_have_no_style_of_their_own() {
    let (shadowed, warnings) = Warnings::collect(|warnings| {
      let context = context(warnings.clone());

      // Leaves less than the first element needs, which keeps its style.
      let left = context.resources.style_lists.remaining().unwrap();
      context.resources.style_lists.spend(left - 1).unwrap();

      // The second shares the first one's style, and the third matches a rule more.
      let root = Node::container(["", "", "wide"].map(|class_name| {
        Node::container([])
          .with_tag_name("i")
          .with_class_name(class_name)
      }));
      let tree = Boxes::from_node(&context, root);

      tree
        .root()
        .children()
        .map(|child| child.context.style.misc1_data.box_shadow.is_some())
        .collect::<Vec<_>>()
    });

    assert_eq!(shadowed, [true, true, false]);
    assert_eq!(warnings.len(), 1);
  }
}
