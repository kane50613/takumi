//! Canvas operations and image blending.

mod blit;
mod composite;
mod gradient;
mod mask;
mod paint_source;

use std::{
  cell::Cell,
  collections::HashMap,
  hash::{BuildHasherDefault, Hasher},
  io,
  mem::{replace, take},
  sync::Arc,
};

use crate::pixmap::{Pixmap, PixmapMut, PixmapRef};
#[cfg(feature = "svg")]
pub(crate) use blit::blend_row_masked;
pub(crate) use blit::{
  blit_paint_source_translation, overlay_image, overlay_sampled_paint_source, placement_overlap,
};
use blit::{blit_paint_source_translation_inner, blit_translucent_translation};
use gradient::gradient_covers_canvas_opaquely;
pub(crate) use gradient::try_overlay_gradient_tile;
use mask::MaskStackEntry;
pub(crate) use mask::{
  CanvasViewport, MaskView, NodeMasks, PlacedMask, alpha_mask, attenuate_alpha_by_mask,
  cull_bounds, intersect_alpha_masks, render_aliased_mask, render_cached_mask, render_mask,
  render_rect_mask, union_alpha_masks,
};
pub(crate) use paint_source::{
  BilinearAxis, BilinearColumns, BoxAxis, PaintSource, RowScratch, RowSource, SamplingFootprint,
  interpolate_with_footprint,
};
use takumi_core::{
  Cache,
  geometry::{CoverageMask, Point, Size},
  resources::glyph_cache::GlyphCache,
};

use crate::{
  BackgroundTile, Bitmap, BorderProperties, Placement, Result,
  blend::*,
  error::Error,
  simd::{self, Simd},
  style::{Affine, BlendMode, Color, ImageScalingAlgorithm},
};
#[cfg(feature = "rayon")]
use rayon::prelude::*;

/// The largest pixel buffer allocated, 1 GiB, which fits wasm's 32-bit `usize`.
const MAX_BUFFER_PIXELS: u64 = 1 << 28;

/// The byte length of a `width * height` buffer, `None` when empty or past [`MAX_BUFFER_PIXELS`].
#[inline]
pub(crate) fn checked_area(width: u32, height: u32, bytes_per_pixel: u32) -> Option<usize> {
  let pixels = u64::from(width).saturating_mul(u64::from(height));

  (pixels > 0 && pixels <= MAX_BUFFER_PIXELS)
    .then(|| (pixels * u64::from(bytes_per_pixel)) as usize)
}

/// Root and offscreen canvases above this pixel count are refused: 8192 × 8192,
/// or 256 MiB at 4 bytes per pixel.
const MAX_PIXMAP_PIXELS: u64 = 64 << 20;

pub(crate) fn within_pixmap_pixel_budget(size: Size<u32>) -> bool {
  u64::from(size.width) * u64::from(size.height) <= MAX_PIXMAP_PIXELS
}

#[derive(Clone, Copy)]
pub(crate) struct SamplingOptions {
  pub logical_to_source: Affine,
  pub algorithm: ImageScalingAlgorithm,
}

#[derive(Clone, Copy)]
pub(crate) struct MaskSamplingOptions {
  pub canvas_to_source: Affine,
  pub sample_bias: Point<f32>,
  pub algorithm: ImageScalingAlgorithm,
}

#[derive(Clone, Copy)]
pub(crate) struct OverlayOptions {
  pub border: BorderProperties,
  pub transform: Affine,
  pub algorithm: ImageScalingAlgorithm,
  pub mode: BlendMode,
}

impl OverlayOptions {
  /// The offset of an unbordered overlay that lands on whole pixels.
  fn whole_pixel_translation(&self) -> Option<Point<f32>> {
    if !self.border.is_zero() {
      return None;
    }

    whole_pixel_translation(self.transform)
  }
}

/// The offset of a transform that only moves by whole pixels.
fn whole_pixel_translation(transform: Affine) -> Option<Point<f32>> {
  (transform.only_translation() && transform.x.fract() == 0.0 && transform.y.fract() == 0.0)
    .then_some(Point {
      x: transform.x,
      y: transform.y,
    })
}

/// The active pixmap with the canvas's combined constraint mask.
pub(crate) struct DrawTarget<'a, 'p> {
  pub pixmap: &'a mut PixmapMut<'p>,
  pub combined_mask: Option<MaskView<'a>>,
  /// The cache masks drawn here are kept in.
  pub glyphs: &'a GlyphCache,
  /// Render-local byte-bounded mask cache shared across draws and clips on the same canvas.
  pub mask_l1: Option<&'a mut MaskL1>,
  /// True when every pixel of `pixmap` is currently `[0, 0, 0, 0]`.
  pub clear_dst: bool,
  /// Set to true when the draw fills every pixel of `pixmap` with alpha 255.
  pub became_opaque: bool,
}

impl<'a> DrawTarget<'a, '_> {
  pub(crate) fn size(&self) -> Size<u32> {
    Size {
      width: self.pixmap.width(),
      height: self.pixmap.height(),
    }
  }

  /// Blit-level coordinates are already localized, so the cull rect is the
  /// pixmap itself.
  pub(crate) fn viewport(&self) -> CanvasViewport {
    CanvasViewport::local(self.size())
  }
}

/// Identity hasher for pre-hashed `u64` xxh3 mask keys in the per-render L1 cache.
#[derive(Default)]
struct IdentityHasher(u64);

impl Hasher for IdentityHasher {
  fn finish(&self) -> u64 {
    self.0
  }

  fn write(&mut self, bytes: &[u8]) {
    for &byte in bytes {
      self.0 = self.0.wrapping_mul(0x100).wrapping_add(u64::from(byte));
    }
  }

  fn write_u64(&mut self, value: u64) {
    self.0 = value;
  }
}

/// Hard per-render cap on bytes retained in `Canvas::mask_l1` (also clamped to `cache.max_bytes`).
const MASK_L1_MAX_BYTES: u64 = 8 << 20;
const MASK_L1_ENTRY_OVERHEAD: u64 = 64;

/// Byte-bounded render-local mask cache avoiding shared pool locks, `Arc` refcount traffic, and
/// duplicate rasterization of large shape/clip masks.
#[derive(Default)]
pub(crate) struct MaskL1 {
  entries: HashMap<u64, CoverageMask<Arc<Vec<u8>>>, BuildHasherDefault<IdentityHasher>>,
  bytes: u64,
  hits: Cell<u64>,
}

impl MaskL1 {
  #[inline]
  fn budget(glyphs: &GlyphCache) -> u64 {
    if glyphs.keeps() {
      glyphs.max_bytes().min(MASK_L1_MAX_BYTES)
    } else {
      0
    }
  }

  #[inline]
  pub(crate) fn get(
    &self,
    glyphs: &GlyphCache,
    key: u64,
    record_shared_hit: bool,
  ) -> Option<CoverageMask<Arc<Vec<u8>>>> {
    if Self::budget(glyphs) == 0 {
      return None;
    }
    let entry = self.entries.get(&key)?;
    if record_shared_hit {
      self.hits.set(self.hits.get() + 1);
    }
    Some(entry.clone())
  }

  #[inline]
  pub(crate) fn insert(&mut self, glyphs: &GlyphCache, key: u64, mask: CoverageMask<Arc<Vec<u8>>>) {
    let budget = Self::budget(glyphs);
    if budget == 0 || self.entries.contains_key(&key) {
      return;
    }
    let entry_bytes = (mask.alpha.capacity() as u64).saturating_add(MASK_L1_ENTRY_OVERHEAD);
    if self.bytes.saturating_add(entry_bytes) <= budget {
      self.bytes += entry_bytes;
      self.entries.insert(key, mask);
    }
  }
}

/// Pairs the canvas's shared cache with its render-local `MaskL1` so batched L1 hits flush
/// automatically on drop without preventing `Canvas::into_inner` from moving `self.image`.
struct CanvasCache {
  cache: Cache,
  mask_l1: MaskL1,
}

impl Drop for CanvasCache {
  fn drop(&mut self) {
    self.cache.glyphs().record_hits(self.mask_l1.hits.get());
  }
}

/// A canvas that can be used to draw images onto.
pub(crate) struct Canvas {
  image: Pixmap,
  origin: Point<i32>,
  /// True while every pixel of `image` is `[0, 0, 0, 0]`.
  is_clear: bool,
  /// True once every pixel of `image` is guaranteed to have alpha `255` (normal source-over
  /// preserves `a == 255`, allowing `into_inner` to skip demultiplication completely).
  is_opaque: bool,
  constraint_mask_stack: Vec<MaskStackEntry>,
  /// Reusable offscreen pixmaps so consecutive layers avoid OS mmap/munmap page faults.
  offscreen_pool: Vec<Pixmap>,
  /// Shared cache and byte-bounded per-render L1 mask cache.
  caches: CanvasCache,
}

pub(crate) struct CanvasSubcanvas {
  image: Pixmap,
  origin: Option<Point<i32>>,
  is_clear: bool,
  is_opaque: bool,
  constraint_mask_stack: Option<Vec<MaskStackEntry>>,
  offset: Point<i32>,
}

enum SubcanvasClips {
  Inherit,
  Output,
}

impl Canvas {
  /// A canvas of `size` keeping its masks in `cache`, or `None` when the pixmap cannot be
  /// allocated.
  pub(crate) fn try_new(size: Size<u32>, cache: Cache) -> Option<Self> {
    if !within_pixmap_pixel_budget(size) {
      return None;
    }

    let image = Pixmap::new(size)?;
    Some(Self {
      image,
      origin: Point { x: 0, y: 0 },
      is_clear: true,
      is_opaque: false,
      constraint_mask_stack: Vec::new(),
      offscreen_pool: Vec::new(),
      caches: CanvasCache {
        cache,
        mask_l1: MaskL1::default(),
      },
    })
  }

  /// The glyphs and masks the canvas draws through.
  pub(crate) fn glyphs(&self) -> &GlyphCache {
    self.caches.cache.glyphs()
  }

  /// Rasterizes a clip node into a [`PlacedMask`], reusing `mask_l1` across clips and fills.
  pub(crate) fn clip_mask(
    &mut self,
    clip: &takumi_core::paint_property::ClipNode,
  ) -> Option<PlacedMask> {
    let viewport = self.viewport();
    PlacedMask::of_clip(
      clip,
      viewport,
      self.caches.cache.glyphs(),
      &mut self.caches.mask_l1,
    )
  }

  /// The canvas painting the area of a scene that starts at `origin`.
  #[cfg(feature = "pages")]
  pub(crate) fn with_origin(self, origin: Point<i32>) -> Self {
    Self { origin, ..self }
  }

  /// Test-only infallible constructor, falling back to 1x1 when `size` cannot be
  /// allocated. Production code uses [`Canvas::try_new`] and surfaces the error.
  #[cfg(test)]
  pub(crate) fn new(size: Size<u32>) -> Self {
    Self::try_new(size, Cache::default()).unwrap_or_else(|| {
      Self::try_new(
        Size {
          width: 1,
          height: 1,
        },
        Cache::default(),
      )
      .expect("1x1 pixmap always allocates")
    })
  }

  fn acquire_offscreen(&mut self, size: Size<u32>) -> Result<Pixmap> {
    if !within_pixmap_pixel_budget(size) {
      return Err(Error::InvalidViewport);
    }

    if let Some(index) = self
      .offscreen_pool
      .iter()
      .position(|pixmap| pixmap.width() == size.width && pixmap.height() == size.height)
    {
      let mut pixmap = self.offscreen_pool.swap_remove(index);
      pixmap.data_mut().fill(0);
      return Ok(pixmap);
    }

    Pixmap::new(size).ok_or_else(dimension_mismatch)
  }

  pub(crate) fn recycle_offscreen(&mut self, pixmap: Pixmap) {
    const MAX_POOLED_OFFSCREENS: usize = 2;
    const MAX_POOLED_OFFSCREEN_BYTES: usize = 16 << 20;

    let bytes = pixmap.data().len();
    if bytes > MAX_POOLED_OFFSCREEN_BYTES {
      return;
    }

    let mut pooled_bytes: usize = self.offscreen_pool.iter().map(|p| p.data().len()).sum();
    while self.offscreen_pool.len() >= MAX_POOLED_OFFSCREENS
      || pooled_bytes.saturating_add(bytes) > MAX_POOLED_OFFSCREEN_BYTES
    {
      if self.offscreen_pool.is_empty() {
        return;
      }
      let evicted = self.offscreen_pool.remove(0);
      pooled_bytes -= evicted.data().len();
    }

    self.offscreen_pool.push(pixmap);
  }

  /// Keeps the output clip on the parent device, as Skia's `internalSaveLayer` does.
  pub(crate) fn begin_effect_subcanvas(&mut self, bounds: Placement) -> Result<CanvasSubcanvas> {
    self.begin_subcanvas_with_clips(bounds, SubcanvasClips::Output)
  }

  pub(crate) fn begin_subcanvas(&mut self, bounds: Placement) -> Result<CanvasSubcanvas> {
    self.begin_subcanvas_with_clips(bounds, SubcanvasClips::Inherit)
  }

  fn begin_subcanvas_with_clips(
    &mut self,
    bounds: Placement,
    clips: SubcanvasClips,
  ) -> Result<CanvasSubcanvas> {
    let image = self.acquire_offscreen(Size {
      width: bounds.width,
      height: bounds.height,
    })?;

    if bounds == self.viewport().placement() {
      return Ok(CanvasSubcanvas {
        image: replace(&mut self.image, image),
        origin: None,
        is_clear: replace(&mut self.is_clear, true),
        is_opaque: replace(&mut self.is_opaque, false),
        constraint_mask_stack: match clips {
          SubcanvasClips::Inherit => None,
          SubcanvasClips::Output => Some(take(&mut self.constraint_mask_stack)),
        },
        offset: Point { x: 0, y: 0 },
      });
    }

    let offset = Point {
      x: bounds.left - self.origin.x,
      y: bounds.top - self.origin.y,
    };
    let origin = Point {
      x: bounds.left,
      y: bounds.top,
    };
    let constraint_mask_stack = match clips {
      SubcanvasClips::Inherit => self.constraint_mask_stack.clone(),
      SubcanvasClips::Output => Vec::new(),
    };

    Ok(CanvasSubcanvas {
      image: replace(&mut self.image, image),
      origin: Some(replace(&mut self.origin, origin)),
      is_clear: replace(&mut self.is_clear, true),
      is_opaque: replace(&mut self.is_opaque, false),
      constraint_mask_stack: Some(replace(
        &mut self.constraint_mask_stack,
        constraint_mask_stack,
      )),
      offset,
    })
  }

  /// Ends `subcanvas` without compositing it, returning what was painted into it.
  pub(crate) fn take_subcanvas(&mut self, subcanvas: CanvasSubcanvas) -> Pixmap {
    let CanvasSubcanvas {
      image,
      origin,
      is_clear,
      is_opaque,
      constraint_mask_stack,
      ..
    } = subcanvas;
    let painted = replace(&mut self.image, image);

    self.restore_subcanvas_state(origin, is_clear, is_opaque, constraint_mask_stack);
    painted
  }

  pub(crate) fn composite_subcanvas(
    &mut self,
    subcanvas: CanvasSubcanvas,
    mode: BlendMode,
    opacity: f32,
  ) {
    let CanvasSubcanvas {
      image,
      origin,
      is_clear,
      is_opaque,
      constraint_mask_stack,
      offset,
    } = subcanvas;

    if opacity <= 0.0 {
      // `image` is the parent pixmap the subcanvas replaced, so it goes back even
      // when nothing the group painted is kept.
      let discarded = replace(&mut self.image, image);
      self.recycle_offscreen(discarded);
      self.restore_subcanvas_state(origin, is_clear, is_opaque, constraint_mask_stack);
      return;
    }

    let child_is_opaque = self.is_opaque;
    let mut isolated_image = replace(&mut self.image, image);
    self.restore_subcanvas_state(origin, is_clear, is_opaque, constraint_mask_stack);
    let was_clipped = !self.constraint_mask_stack.is_empty();
    self.clip_layer(&mut isolated_image, offset);

    if mode != BlendMode::Normal {
      self.is_opaque = false;
    }

    if mode == BlendMode::Normal && opacity != 1.0 {
      blit_translucent_translation(
        &mut self.image.as_mut(),
        isolated_image.as_ref(),
        offset,
        opacity,
      );
      self.is_clear = false;
      self.recycle_offscreen(isolated_image);
      return;
    }

    if mode != BlendMode::Normal {
      let alpha = (opacity * f32::from(u8::MAX)).round() as u8;
      if alpha != u8::MAX {
        for pixel in isolated_image.pixels_mut() {
          *pixel = scale_premultiplied_pixel(*pixel, alpha);
        }
      }
    }

    let covers_parent = !was_clipped
      && offset == Point { x: 0, y: 0 }
      && isolated_image.width() == self.image.width()
      && isolated_image.height() == self.image.height();

    // A fully opaque normal subcanvas lands whole-pixel over the parent, so it copies row by row.
    blit_paint_source_translation_inner(
      &mut self.image.as_mut(),
      PaintSource::Pixmap(isolated_image.as_ref()),
      Point {
        x: offset.x as f32,
        y: offset.y as f32,
      },
      mode,
      None,
      self.is_clear,
    );
    if mode == BlendMode::Normal && opacity == 1.0 && child_is_opaque && covers_parent {
      self.is_opaque = true;
    }
    self.is_clear = false;
    self.recycle_offscreen(isolated_image);
  }

  /// Composites a freshly filtered pixmap at `offset` (relative to `self.origin`) through the
  /// canvas's current constraint mask stack, in `BlendMode::Normal` at full opacity.
  pub(crate) fn composite_filtered_pixmap(&mut self, mut filtered: Pixmap, offset: Point<i32>) {
    self.clip_layer(&mut filtered, offset);
    blit_paint_source_translation_inner(
      &mut self.image.as_mut(),
      PaintSource::Pixmap(filtered.as_ref()),
      Point {
        x: offset.x as f32,
        y: offset.y as f32,
      },
      BlendMode::Normal,
      None,
      self.is_clear,
    );
    self.is_clear = false;
  }

  /// Keeps only what the current clips let through of a layer placed at `offset`, as Skia's
  /// `restore` draws a layer through the clip it was saved in.
  fn clip_layer(&self, layer: &mut Pixmap, offset: Point<i32>) {
    let Some(entry) = self.constraint_mask_stack.last() else {
      return;
    };
    let clip = MaskView {
      data: &entry.data,
      size: entry.size,
      origin: entry.origin,
      canvas_origin: self.origin,
    };
    let width = layer.width() as usize;
    let pixels = layer.pixels_mut();

    for (y, row) in pixels.chunks_exact_mut(width).enumerate() {
      let (first, alphas) = clip.row(offset.y + y as i32, offset.x).covered(width);
      let (outside, rest) = row.split_at_mut(first);
      let (inside, past) = rest.split_at_mut(alphas.len());

      outside.fill([0; 4]);
      past.fill([0; 4]);

      let (pixel_runs, pixel_tail) = inside.as_chunks_mut::<MASK_RUN>();
      let (alpha_runs, alpha_tail) = alphas.as_chunks::<MASK_RUN>();

      for (pixels, alphas) in pixel_runs.iter_mut().zip(alpha_runs) {
        match u64::from_ne_bytes(*alphas) {
          u64::MAX => {}
          0 => pixels.fill([0; 4]),
          _ => scale_by_alphas(pixels, alphas),
        }
      }
      scale_by_alphas(pixel_tail, alpha_tail);
    }
  }

  pub(crate) fn has_no_constraint_mask(&self) -> bool {
    self.constraint_mask_stack.is_empty()
  }

  pub(crate) fn push_mask(&mut self, mask: PlacedMask) {
    let PlacedMask {
      data,
      size,
      origin,
      opaque_rect,
    } = self.intersect_with_constraint_mask(mask);

    self.constraint_mask_stack.push(MaskStackEntry {
      data,
      size,
      origin,
      opaque_rect,
    });
  }

  pub(crate) fn pop_mask(&mut self) {
    self.constraint_mask_stack.pop();
  }

  pub(crate) fn into_inner(self) -> Result<Bitmap> {
    let (width, height) = (self.image.width(), self.image.height());
    let mut data = self.image.take();
    if !self.is_opaque && !self.is_clear {
      demultiply_rgba_in_place(&mut data);
    }

    Bitmap::from_raw(width, height, data).ok_or_else(dimension_mismatch)
  }

  pub(crate) fn image_ref(&self) -> PixmapRef<'_> {
    self.image.as_ref()
  }

  pub(crate) fn with_pixmap<R>(&mut self, f: impl FnOnce(&mut Pixmap) -> R) -> R {
    self.is_clear = false;
    self.is_opaque = false;
    f(&mut self.image)
  }

  /// Copies the pixels under `region`, which must lie inside the pixmap.
  pub(crate) fn read_region(&self, region: Placement) -> Vec<u8> {
    let row_bytes = region.width as usize * 4;
    let canvas_width = self.image.width() as usize;
    let canvas_raw = self.image.data();
    let mut raw = vec![0; row_bytes * region.height as usize];

    for (y, dest_row) in raw.chunks_exact_mut(row_bytes).enumerate() {
      let src_start = ((region.top as usize + y) * canvas_width + region.left as usize) * 4;
      dest_row.copy_from_slice(&canvas_raw[src_start..src_start + row_bytes]);
    }

    raw
  }

  /// Writes `raw` back over `region`, the inverse of [`Self::read_region`].
  pub(crate) fn write_region(&mut self, region: Placement, raw: &[u8]) {
    self.is_clear = false;
    self.is_opaque = false;
    let row_bytes = region.width as usize * 4;
    let canvas_width = self.image.width() as usize;
    let canvas_raw = self.image.data_mut();

    for (y, src_row) in raw.chunks_exact(row_bytes).enumerate() {
      let dst_start = ((region.top as usize + y) * canvas_width + region.left as usize) * 4;
      canvas_raw[dst_start..dst_start + row_bytes].copy_from_slice(src_row);
    }
  }

  pub(crate) fn draw_mask(
    &mut self,
    mask: &[u8],
    placement: Placement,
    color: Color,
    mode: BlendMode,
  ) {
    let placement = self.localize_placement(placement);
    self.with_overlay_state(mode, |target| {
      blit::draw_mask(
        target.pixmap,
        mask,
        placement,
        color.0,
        mode,
        target.combined_mask,
      );
    });
  }

  /// Looks up or computes a cached mask through `mask_l1` and the shared glyph cache.
  pub(crate) fn cached_mask(
    &mut self,
    key: u64,
    render: impl Fn() -> CoverageMask,
  ) -> CoverageMask<Arc<Vec<u8>>> {
    let glyphs = self.caches.cache.glyphs();
    let mask_l1 = &mut self.caches.mask_l1;
    if let Some(entry) = mask_l1.get(glyphs, key, true) {
      return entry;
    }
    let fresh = glyphs.glyph_mask(key, render);
    if !fresh.alpha.is_empty() {
      mask_l1.insert(glyphs, key, fresh.clone());
    }
    fresh
  }

  /// Draws a mask keyed by `key` through the byte-bounded per-render L1 cache backed by the
  /// shared glyph cache, borrowing the mask alpha in place so repeated glyphs avoid both pool
  /// locks and `Arc` refcount traffic across threads.
  pub(crate) fn draw_cached_mask(
    &mut self,
    key: u64,
    offset: (i32, i32),
    color: Color,
    mode: BlendMode,
    render: impl Fn() -> CoverageMask,
  ) {
    let glyphs = self.caches.cache.glyphs();
    let mask_l1 = &mut self.caches.mask_l1;
    let budget = MaskL1::budget(glyphs);
    let fresh;
    let mask = if budget > 0
      && let Some(entry) = mask_l1.entries.get(&key)
    {
      mask_l1.hits.set(mask_l1.hits.get() + 1);
      entry
    } else {
      fresh = glyphs.glyph_mask(key, render);
      let entry_bytes = (fresh.alpha.capacity() as u64).saturating_add(MASK_L1_ENTRY_OVERHEAD);
      if budget > 0 && mask_l1.bytes.saturating_add(entry_bytes) <= budget {
        mask_l1.bytes += entry_bytes;
        mask_l1.entries.entry(key).or_insert(fresh)
      } else {
        &fresh
      }
    };
    let placement = Placement {
      left: mask.placement.left + offset.0 - self.origin.x,
      top: mask.placement.top + offset.1 - self.origin.y,
      width: mask.placement.width,
      height: mask.placement.height,
    };
    let combined_mask = self.constraint_mask_stack.last().map(|entry| MaskView {
      data: &entry.data,
      size: entry.size,
      origin: entry.origin,
      canvas_origin: self.origin,
    });
    let mut pixmap = self.image.as_mut();
    blit::draw_mask(
      &mut pixmap,
      &mask.alpha,
      placement,
      color.0,
      mode,
      combined_mask,
    );
    self.is_clear = false;
    if mode != BlendMode::Normal {
      self.is_opaque = false;
    }
  }

  pub(crate) fn composite_mask_source(
    &mut self,
    mask: &[u8],
    placement: Placement,
    source: PaintSource<'_>,
    sampling: MaskSamplingOptions,
    mode: BlendMode,
  ) {
    let placement = self.localize_placement(placement);
    let sampling = self.localize_mask_sampling(sampling);
    self.with_overlay_state(mode, |target| {
      composite::source(
        target.pixmap,
        mask,
        source,
        composite::Options {
          placement,
          sampling,
          mode,
          combined_mask: target.combined_mask,
        },
      );
    });
  }

  pub(crate) fn overlay_sampled_pixmap(
    &mut self,
    source: PixmapRef<'_>,
    size: Size<u32>,
    border: BorderProperties,
    transform: Affine,
    sampling: SamplingOptions,
    mode: BlendMode,
  ) {
    let transform = self.localize_transform(transform);
    self.with_overlay_state(mode, |target| {
      overlay_sampled_paint_source(
        target,
        PaintSource::from(source),
        size,
        OverlayOptions {
          border,
          transform,
          algorithm: sampling.algorithm,
          mode,
        },
        sampling,
      );
    });
  }

  pub(crate) fn size(&self) -> Size<u32> {
    Size {
      width: self.image.width(),
      height: self.image.height(),
    }
  }

  pub(crate) fn viewport(&self) -> CanvasViewport {
    CanvasViewport {
      origin: self.origin,
      size: self.size(),
    }
  }

  /// Overlays an image onto the canvas with optional border radius.
  pub(crate) fn overlay_image<'a, I: Into<PaintSource<'a>>>(
    &mut self,
    image: I,
    border: BorderProperties,
    transform: Affine,
    algorithm: ImageScalingAlgorithm,
    mode: BlendMode,
  ) {
    let transform = self.localize_transform(transform);
    self.with_overlay_state(mode, |target| {
      overlay_image(
        target,
        image,
        OverlayOptions {
          border,
          transform,
          algorithm,
          mode,
        },
      );
    });
  }

  pub(crate) fn overlay_background_tile_direct(
    &mut self,
    tile: &BackgroundTile,
    translation: Point<f32>,
    mode: BlendMode,
  ) -> bool {
    let localized_translation = Point {
      x: translation.x - self.origin.x as f32,
      y: translation.y - self.origin.y as f32,
    };
    let canvas_size = self.size();
    let no_clip = self.constraint_mask_stack.is_empty();
    let prev_clear = self.is_clear;
    let prev_opaque = self.is_opaque;

    let handled = self.with_overlay_state(mode, |target| {
      let ok = try_overlay_gradient_tile(
        target.pixmap,
        tile,
        localized_translation,
        mode,
        target.combined_mask,
      );
      if ok
        && mode == BlendMode::Normal
        && no_clip
        && gradient_covers_canvas_opaquely(tile, localized_translation, canvas_size)
      {
        target.became_opaque = true;
      }
      ok
    });
    if !handled {
      self.is_clear = prev_clear;
      self.is_opaque = prev_opaque;
    }
    handled
  }

  fn with_overlay_state<R>(
    &mut self,
    mode: BlendMode,
    f: impl FnOnce(&mut DrawTarget<'_, '_>) -> R,
  ) -> R {
    let combined_mask = self.constraint_mask_stack.last();
    let combined_mask = combined_mask.map(|entry| MaskView {
      data: &entry.data,
      size: entry.size,
      origin: entry.origin,
      canvas_origin: self.origin,
    });
    let clear_dst = self.is_clear;
    let mut pixmap = self.image.as_mut();
    let mut target = DrawTarget {
      pixmap: &mut pixmap,
      combined_mask,
      glyphs: self.caches.cache.glyphs(),
      mask_l1: Some(&mut self.caches.mask_l1),
      clear_dst,
      became_opaque: false,
    };
    let out = f(&mut target);
    let became_opaque = target.became_opaque;
    if mode != BlendMode::Normal {
      self.is_opaque = false;
    } else if became_opaque {
      self.is_opaque = true;
    }
    self.is_clear = false;
    out
  }

  fn intersect_with_constraint_mask(&self, mut placed: PlacedMask) -> PlacedMask {
    let Some(previous_entry) = self.constraint_mask_stack.last() else {
      return placed;
    };

    let placed_bounds = Placement {
      left: placed.origin.x,
      top: placed.origin.y,
      width: placed.size.width,
      height: placed.size.height,
    };
    if let Some(prev_opaque) = previous_entry.opaque_rect
      && prev_opaque.left <= placed_bounds.left
      && prev_opaque.top <= placed_bounds.top
      && prev_opaque.right() >= placed_bounds.right()
      && prev_opaque.bottom() >= placed_bounds.bottom()
    {
      return placed;
    }

    let previous = MaskView {
      data: &previous_entry.data,
      size: previous_entry.size,
      origin: previous_entry.origin,
      canvas_origin: self.origin,
    };
    let mask_width = placed.size.width as usize;
    let left = placed.origin.x - self.origin.x;
    let top = placed.origin.y - self.origin.y;
    let data = Arc::make_mut(&mut placed.data);

    for (y, row) in data.chunks_exact_mut(mask_width).enumerate() {
      let (first, lefts) = previous.row(top + y as i32, left).covered(mask_width);
      let (outside, rest) = row.split_at_mut(first);
      let (inside, past) = rest.split_at_mut(lefts.len());

      outside.fill(0);
      past.fill(0);

      let (right_runs, right_tail) = inside.as_chunks_mut::<MASK_RUN>();
      let (left_runs, left_tail) = lefts.as_chunks::<MASK_RUN>();

      for (rights, lefts) in right_runs.iter_mut().zip(left_runs) {
        match u64::from_ne_bytes(*lefts) {
          u64::MAX => {}
          0 => rights.fill(0),
          _ if u64::from_ne_bytes(*rights) != 0 => intersect_alphas(rights, lefts),
          _ => {}
        }
      }
      intersect_alphas(right_tail, left_tail);
    }
    placed.opaque_rect = previous_entry
      .opaque_rect
      .zip(placed.opaque_rect)
      .and_then(|(a, b)| placement_overlap(a, b).map(|o| o.placement));
    placed
  }

  fn localize_transform(&self, transform: Affine) -> Affine {
    Affine::translation(-(self.origin.x as f32), -(self.origin.y as f32)) * transform
  }

  fn localize_mask_sampling(&self, sampling: MaskSamplingOptions) -> MaskSamplingOptions {
    MaskSamplingOptions {
      canvas_to_source: sampling.canvas_to_source
        * Affine::translation(self.origin.x as f32, self.origin.y as f32),
      ..sampling
    }
  }

  fn localize_placement(&self, placement: Placement) -> Placement {
    Placement {
      left: placement.left - self.origin.x,
      top: placement.top - self.origin.y,
      ..placement
    }
  }

  fn restore_subcanvas_state(
    &mut self,
    origin: Option<Point<i32>>,
    is_clear: bool,
    is_opaque: bool,
    constraint_mask_stack: Option<Vec<MaskStackEntry>>,
  ) {
    if let Some(origin) = origin {
      self.origin = origin;
    }
    self.is_clear = is_clear;
    self.is_opaque = is_opaque;
    if let Some(constraint_mask_stack) = constraint_mask_stack {
      self.constraint_mask_stack = constraint_mask_stack;
    }
  }
}

/// Undoes premultiplication in place, skipping runs whose alpha is uniform.
pub(crate) fn demultiply_rgba_in_place(data: &mut [u8]) {
  let simd = Simd::detect();

  #[cfg(feature = "rayon")]
  if data.len() >= 4 * 1024 * 1024 * 4 {
    data.par_chunks_mut(256 * 1024).for_each(|chunk| {
      simd.demultiply_rgba_in_place(chunk);
    });
    return;
  }

  simd.demultiply_rgba_in_place(data);
}

/// Bytes from a fixed hash of `index`, so every test run sees the same noise.
#[cfg(test)]
fn noise(index: usize, salt: u32) -> u8 {
  ((index as u32 ^ salt).wrapping_mul(2_654_435_761) >> 13) as u8
}

/// Mask bytes tested at once for a uniformly empty or full run.
pub(crate) const MASK_RUN: usize = 8;

/// `rights` narrowed to where `lefts` also covers, as `SkAAClip`'s intersect multiplies two
/// clips' coverage with `SkMulDiv255Round`.
fn intersect_alphas(rights: &mut [u8], lefts: &[u8]) {
  simd::intersect_bytes(rights, lefts);
}

fn scale_by_alphas(pixels: &mut [[u8; 4]], alphas: &[u8]) {
  simd::scale_pixels_by_alphas(pixels, alphas);
}

fn dimension_mismatch() -> Error {
  Error::encode(io::Error::new(
    io::ErrorKind::InvalidData,
    "the canvas pixels do not match its dimensions",
  ))
}

#[cfg(test)]
mod tests {
  use super::*;

  /// `SkMulDiv255Round(103, 103)` is 42, where adding 128 and shifting by 8 rounds it to 41.
  #[test]
  fn stacked_clips_multiply_their_coverage_as_skia_rounds_it() {
    let mut rights = [103, 3, 255, 77, 0];

    intersect_alphas(&mut rights, &[103, 213, 9, 255, 200]);

    assert_eq!(rights, [42, 3, 9, 77, 0]);
  }

  #[test]
  fn checked_area_accepts_sane_dimensions() {
    assert_eq!(checked_area(1024, 1024, 1), Some(1024 * 1024));
    assert_eq!(checked_area(1024, 1024, 4), Some(4 * 1024 * 1024));
    assert_eq!(checked_area(16384, 16384, 1), Some(1 << 28));
  }

  /// The ceiling counts pixels, so a node far past the canvas budget still
  /// paints its 4-byte-per-pixel buffers.
  #[test]
  fn checked_area_accepts_a_node_larger_than_the_canvas() {
    assert_eq!(checked_area(9000, 9000, 4), Some(9000 * 9000 * 4));
    assert_eq!(checked_area(16384, 16384, 4), Some(1 << 30));
  }

  #[test]
  fn checked_area_rejects_empty() {
    assert_eq!(checked_area(0, 1024, 4), None);
    assert_eq!(checked_area(1024, 0, 4), None);
  }

  #[test]
  fn checked_area_rejects_u32_wrapping_products() {
    // `box-shadow: 0 0 100000px` on a large node produces ~1.5M px dimensions,
    // and `width: 100000px; height: 100000px` reaches the same range directly.
    assert_eq!(checked_area(1_500_000, 1_500_000, 1), None);
    assert_eq!(checked_area(100_000, 100_000, 4), None);
    assert_eq!(checked_area(u32::MAX, u32::MAX, 4), None);
    // Wraps to zero in `u32`, to a short buffer the caller would then overrun.
    assert_eq!(checked_area(1 << 16, 1 << 16, 4), None);
  }

  #[test]
  fn an_invisible_subcanvas_gives_the_parent_pixmap_back() {
    let mut canvas = Canvas::new(Size {
      width: 4,
      height: 4,
    });

    canvas.with_pixmap(|pixmap| pixmap.data_mut().fill(0xff));

    let subcanvas = canvas
      .begin_subcanvas(Placement {
        left: 0,
        top: 0,
        width: 2,
        height: 2,
      })
      .expect("the subcanvas pixmap allocates");

    canvas.composite_subcanvas(subcanvas, BlendMode::Normal, 0.0);

    let painted = canvas.into_inner().expect("the canvas converts");

    assert_eq!(painted.dimensions(), (4, 4));
    assert!(painted.as_raw().iter().all(|byte| *byte == 0xff));
  }
}

#[cfg(test)]
mod demultiply_tests {

  use super::demultiply_rgba_in_place;

  fn reference(pixel: [u8; 4]) -> [u8; 4] {
    let alpha = pixel[3] as u32;

    if alpha == 255 || alpha == 0 {
      return pixel;
    }

    let channel = |c: u8| ((c as u32 * 510 + alpha) / (alpha * 2)) as u8;
    [
      channel(pixel[0]),
      channel(pixel[1]),
      channel(pixel[2]),
      pixel[3],
    ]
  }

  #[test]
  fn matches_the_per_pixel_formula_for_every_run_shape() {
    let alphas = [0u8, 1, 66, 128, 254, 255];

    for count in [0usize, 1, 15, 16, 17, 31, 32, 33] {
      for &alpha in &alphas {
        let mut uniform: Vec<[u8; 4]> = (0..count)
          .map(|i| {
            [
              11u8.min(alpha),
              17u8.min(alpha),
              (31 + i as u8).min(alpha),
              alpha,
            ]
          })
          .collect();
        let expected: Vec<[u8; 4]> = uniform.iter().map(|&p| reference(p)).collect();
        demultiply_rgba_in_place(bytemuck::cast_slice_mut(&mut uniform));
        assert_eq!(uniform, expected, "uniform alpha {alpha} count {count}");
      }

      let mut mixed: Vec<[u8; 4]> = (0..count)
        .map(|i| {
          let alpha = alphas[i % alphas.len()];
          [
            (i as u8).min(alpha),
            17u8.min(alpha),
            200u8.min(alpha),
            alpha,
          ]
        })
        .collect();
      let expected: Vec<[u8; 4]> = mixed.iter().map(|&p| reference(p)).collect();
      demultiply_rgba_in_place(bytemuck::cast_slice_mut(&mut mixed));
      assert_eq!(mixed, expected, "mixed count {count}");
      let mut clear_noise: Vec<[u8; 4]> = (0..count).map(|i| [i as u8, 7, 250, 0]).collect();
      let expected = clear_noise.clone();
      demultiply_rgba_in_place(bytemuck::cast_slice_mut(&mut clear_noise));
      assert_eq!(clear_noise, expected, "transparent noise count {count}");
    }
  }

  /// The exact halfway case: 11/66 is 42.5, which rounds up.
  #[test]
  fn rounds_a_half_step_up() {
    let mut pixel = [11, 11, 11, 66];
    demultiply_rgba_in_place(&mut pixel);

    assert_eq!(pixel[0], 43);
  }
}
