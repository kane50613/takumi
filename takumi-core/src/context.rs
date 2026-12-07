use std::{
  cell::{Cell, RefCell},
  collections::HashMap,
  rc::Rc,
  sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
  },
};

use rustc_hash::FxHashMap;
use skrifa::FontRef;
use typed_builder::TypedBuilder;

#[cfg(test)]
use crate::{resources::font::Fonts, viewport::Viewport};

use crate::{
  font_style::ExpandedFamilies,
  fonts::{
    font::Font,
    font_description::{FontDescription, FontFallbackKey},
    font_fallback_list::FontFallbackList,
    font_fallback_map::FontFallbackMap,
  },
  geometry::{ComputedLayout, Point},
  layout::inline::InlineLayoutCache,
  resources::{
    cache::Cache,
    font::{FontsSnapshot, RunFace},
    glyph::{ResolvedGlyph, ResolvedGlyphs},
    image::ImageSource,
  },
  style::{
    Affine, AppliedTextDecorations, Color, ComputedStyle, MatchedStyleCache, SizingContext,
    StyleSheet,
  },
};
#[cfg(feature = "svg")]
use crate::{
  geometry::Size,
  resources::cache::{HostReadsKey, host_reads_key},
  svg::HostReads,
};

#[cfg(feature = "svg-raster")]
use crate::resources::cache::Kind;
#[cfg(feature = "svg-raster")]
use crate::resources::{cache::SizedKey, image::ImageError, image_buffer::ImageBuffer};

/// Hard per-render cap on bytes retained in the sized-image L1 map (also clamped to `cache.max_bytes`).
#[cfg(feature = "svg-raster")]
const SIZED_IMAGES_L1_MAX_BYTES: u64 = 16 << 20;

#[cfg(feature = "svg-raster")]
#[derive(Default)]
struct SizedImagesL1 {
  #[allow(clippy::redundant_allocation)]
  entries: FxHashMap<(u64, SizedKey), Rc<Arc<ImageBuffer>>>,
  bytes: u64,
}

/// What every context of one render shares.
struct RenderShared {
  fonts: FontsSnapshot,
  images: Rc<HashMap<Arc<str>, ImageSource>>,
  cache: Cache,
  stylesheet: Arc<StyleSheet>,
  font_families: ExpandedFamilies,
  font_fallback_map: FontFallbackMap,
  inline_cache: InlineLayoutCache,
  matched_styles: MatchedStyleCache,
  #[cfg(feature = "svg")]
  host_reads_l1: RefCell<FxHashMap<HostReadsKey, HostReads>>,
  #[cfg(feature = "svg-raster")]
  sized_images_l1: RefCell<SizedImagesL1>,
  #[cfg(feature = "svg-raster")]
  sized_image_hits: Cell<u64>,
  resolved_glyphs_l1: RefCell<FxHashMap<u64, Option<Arc<ResolvedGlyph>>>>,
  time_ms: u64,
  draw_debug_border: bool,
  dither_gradients: bool,
}

#[cfg(feature = "svg-raster")]
impl Drop for RenderShared {
  fn drop(&mut self) {
    self
      .cache
      .record_hits(Kind::Images, self.sized_image_hits.get());
  }
}

/// The values a render starts from, collected by [`RenderContext::builder`].
#[derive(TypedBuilder)]
#[builder(
  builder_type(name = RenderContextBuilder),
  build_method(into = RenderContext)
)]
pub struct RenderContextInit {
  fonts: FontsSnapshot,
  sizing: SizingContext,
  #[builder(default = Affine::IDENTITY)]
  transform: Affine,
  #[builder(default = Color::black())]
  current_color: Color,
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
  /// What the render keeps for the renders after it, [`Cache::shared`] unless it has its own.
  #[builder(default = Cache::shared())]
  cache: Cache,
  #[builder(default)]
  stylesheet: Arc<StyleSheet>,
}

impl From<RenderContextInit> for RenderContext {
  fn from(init: RenderContextInit) -> Self {
    Self {
      shared: Rc::new(RenderShared {
        #[cfg(feature = "font-face")]
        fonts: init.fonts.with_font_faces(
          &init.stylesheet,
          init.sizing.viewport,
          init.cache.font_faces(),
        ),
        #[cfg(not(feature = "font-face"))]
        fonts: init.fonts,
        images: init.images,
        cache: init.cache,
        stylesheet: init.stylesheet,
        font_families: ExpandedFamilies::default(),
        font_fallback_map: FontFallbackMap::default(),
        inline_cache: InlineLayoutCache::default(),
        matched_styles: MatchedStyleCache::default(),
        #[cfg(feature = "svg")]
        host_reads_l1: RefCell::new(FxHashMap::default()),
        #[cfg(feature = "svg-raster")]
        sized_images_l1: RefCell::new(SizedImagesL1::default()),
        #[cfg(feature = "svg-raster")]
        sized_image_hits: Cell::new(0),
        resolved_glyphs_l1: RefCell::new(FxHashMap::default()),
        time_ms: init.time_ms,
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
    const BATCH: u64 = 4096;
    static NEXT: AtomicU64 = AtomicU64::new(0);
    thread_local! {
      static RANGE: Cell<(u64, u64)> = const { Cell::new((0, 0)) };
    }

    let id = RANGE.with(|range| {
      let (mut next, mut end) = range.get();
      if next == end {
        next = NEXT.fetch_add(BATCH, Ordering::Relaxed);
        end = next + BATCH;
      }
      range.set((next + 1, end));
      next
    });

    Self(BoxId(id))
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
  pub current_color: Color,
  /// The style after inheritance.
  pub style: Rc<ComputedStyle>,
  /// The decorations the box's text paints, from it and the boxes around it.
  pub(crate) text_decorations: AppliedTextDecorations,
  /// Whether this box is a table that collapses its borders, or one of its cells.
  pub(crate) collapsed_borders: bool,
  /// Whether an SVG drawn in this context is an `svg` element's content, which inherits the box's
  /// `color` as an inline `svg` does.
  #[cfg(feature = "svg")]
  pub(crate) svg_element: bool,
  identity: BoxIdentity,
}

/// A [`RenderContextBuilder`] with nothing set yet.
type UnsetRenderContextBuilder =
  RenderContextBuilder<((), (), (), (), (), (), (), (), (), (), (), ())>;

impl RenderContext {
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

  /// Resolves glyphs through this render's L1 cache backed by the shared glyph pool.
  pub(crate) fn resolve_glyphs_into(
    &self,
    resolved: &mut ResolvedGlyphs,
    face: RunFace<'_>,
    font_ref: FontRef<'_>,
    glyph_ids: impl Iterator<Item = u32>,
  ) {
    self.shared.cache.glyphs().resolve_into_with_l1(
      &mut self.shared.resolved_glyphs_l1.borrow_mut(),
      resolved,
      face,
      font_ref,
      glyph_ids,
    );
  }

  /// Render-local L1 lookup backed by [`Cache::host_reads`], avoiding shared cache lock contention
  /// when the same SVG draws many times in one render.
  #[cfg(feature = "svg")]
  pub(crate) fn cached_host_reads(
    &self,
    source: u64,
    viewport: Size<f32>,
    svg_element: bool,
  ) -> Option<HostReads> {
    let key = host_reads_key(source, viewport, svg_element);
    if let Some(&reads) = self.shared.host_reads_l1.borrow().get(&key) {
      return Some(reads);
    }

    let reads = self
      .shared
      .cache
      .host_reads(source, viewport, svg_element)?;
    self.shared.host_reads_l1.borrow_mut().insert(key, reads);
    Some(reads)
  }

  /// Records `reads` in both the shared cache and this render's L1 cache.
  #[cfg(feature = "svg")]
  pub(crate) fn keep_cached_host_reads(
    &self,
    source: u64,
    viewport: Size<f32>,
    svg_element: bool,
    reads: HostReads,
  ) {
    self
      .shared
      .cache
      .keep_host_reads(source, viewport, svg_element, reads);
    self
      .shared
      .host_reads_l1
      .borrow_mut()
      .insert(host_reads_key(source, viewport, svg_element), reads);
  }

  /// Render-local L1 lookup backed by [`Cache::sized`], returning an `Rc<Arc<ImageBuffer>>` so
  /// repeated draws in one render avoid both shared cache locks and cross-thread `Arc` refcount
  /// bouncing.
  #[cfg(feature = "svg-raster")]
  #[allow(clippy::redundant_allocation)]
  pub(crate) fn cached_sized_rc(
    &self,
    source: Option<u64>,
    sized: SizedKey,
    compute: impl FnOnce() -> Result<Arc<ImageBuffer>, ImageError>,
  ) -> Result<Rc<Arc<ImageBuffer>>, ImageError> {
    let Some(source_key) = source else {
      return compute().map(Rc::new);
    };
    if !self.shared.cache.keeps(Kind::Images) {
      return compute().map(Rc::new);
    }

    let budget = self.shared.cache.max_bytes().min(SIZED_IMAGES_L1_MAX_BYTES);
    if budget == 0 {
      return self
        .shared
        .cache
        .sized(Some(source_key), sized, compute)
        .map(Rc::new);
    }

    let key = (source_key, sized);
    if let Some(buffer) = self.shared.sized_images_l1.borrow().entries.get(&key) {
      self
        .shared
        .sized_image_hits
        .set(self.shared.sized_image_hits.get() + 1);
      return Ok(Rc::clone(buffer));
    }

    let buffer = Rc::new(self.shared.cache.sized(Some(source_key), sized, compute)?);
    let entry_bytes = (buffer.data().len() as u64).max(1);
    let mut l1 = self.shared.sized_images_l1.borrow_mut();
    if l1.bytes.saturating_add(entry_bytes) <= budget
      && l1.entries.insert(key, Rc::clone(&buffer)).is_none()
    {
      l1.bytes += entry_bytes;
    }
    Ok(buffer)
  }

  /// The active time for animation sampling.
  pub fn time_ms(&self) -> u64 {
    self.shared.time_ms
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
    self.shared.font_fallback_map.get(&self.shared.fonts, key)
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
      #[cfg(feature = "svg")]
      svg_element: false,
      identity: BoxIdentity::new(),
    }
  }

  pub(crate) fn from_parent(
    parent: &Self,
    style: impl Into<Rc<ComputedStyle>>,
    sizing: SizingContext,
    current_color: Color,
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
  pub(crate) fn with_current_color(current_color: Color) -> Self {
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
