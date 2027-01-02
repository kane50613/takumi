//! Canvas operations and image blending.

pub(crate) mod blit;
mod composite;
mod gradient;
mod mask;
mod paint_source;

use std::{
  io,
  mem::{replace, take},
  rc::Rc,
};

use crate::pixmap::{Pixmap, PixmapMut, PixmapRef};
#[cfg(feature = "rayon")]
pub(crate) use blit::composite_pixmap;
pub(crate) use blit::{composite_layer, placement_overlap};
pub(crate) use composite::{Fill, Paint};
pub(crate) use gradient::{GradientRows, GradientTile};
use mask::MaskStackEntry;
pub(crate) use mask::{
  CanvasViewport, MaskRegion, MaskView, NodeMask, PlacedMask, alpha_mask, clip_alpha, cull_bounds,
  render_aliased_mask, render_mask, render_rect_mask, union_alpha_masks,
};
pub(crate) use paint_source::{PaddedTile, PaintSource};
#[cfg(feature = "rayon")]
use takumi_core::geometry::PathCommand;
use takumi_core::{
  Cache,
  geometry::{Point, Size},
  painter::BoxBackground,
  resources::{
    glyph_cache::GlyphCache,
    image::{MAX_RASTER_PIXELS, within_raster_pixel_budget},
    image_buffer::demultiply_pixel,
  },
  scene::SceneBounds,
};

use crate::{
  Bitmap, BorderProperties, BoxStyle, Placement, Result, TileLayer,
  error::Error,
  int_rect::IntRect,
  mul_div_255,
  pixel_budget::{PixelBudget, area},
  source_over::scale_premultiplied_pixel,
  style::{Affine, BlendMode, ImageScalingAlgorithm},
};

/// The largest pixel buffer allocated, 1 GiB, which fits wasm's 32-bit `usize`.
const MAX_BUFFER_PIXELS: u64 = 1 << 28;

/// The byte length of a `width * height` buffer, `None` when empty or past [`MAX_BUFFER_PIXELS`].
#[inline]
pub(crate) fn checked_area(width: u32, height: u32, bytes_per_pixel: u32) -> Option<usize> {
  let pixels = u64::from(width).saturating_mul(u64::from(height));

  (pixels > 0 && pixels <= MAX_BUFFER_PIXELS)
    .then(|| (pixels * u64::from(bytes_per_pixel)) as usize)
}

/// cc's max texture size, the most a render surface spans on each side. takumi sets it to the side
/// of the largest square a raster may be, so a clamped surface always fits.
const MAX_TEXTURE_SIZE: u32 = 8192;

const _: () = assert!(MAX_TEXTURE_SIZE as u64 * MAX_TEXTURE_SIZE as u64 <= MAX_RASTER_PIXELS);

/// cc's `RenderSurfaceImpl::CalculateContentRectFromAccumulatedContentRect`: `placement` with its
/// width and height each clamped to [`MAX_TEXTURE_SIZE`], keeping its origin.
/// <https://source.chromium.org/chromium/chromium/src/+/main:cc/layers/render_surface_impl.cc>
pub(crate) fn clamp_to_max_texture_size(placement: Placement) -> Placement {
  Placement {
    width: placement.width.min(MAX_TEXTURE_SIZE),
    height: placement.height.min(MAX_TEXTURE_SIZE),
    ..placement
  }
}

/// `around` cut, side by side, to what reaches past `wanted`, which a filter's output must cover
/// whole, only as far as keeps each side within [`MAX_TEXTURE_SIZE`]. A filter reads past its
/// output for a blur's kernel or a mirrored crop, which Skia samples lazily or rescales and takumi
/// writes out as pixels, so the reach gives way and the output stays whole.
pub(crate) fn fit_to_max_texture_size(wanted: SceneBounds, around: SceneBounds) -> SceneBounds {
  let room = |near: i32, far: i32| {
    (MAX_TEXTURE_SIZE as i32)
      .saturating_sub(far.saturating_sub(near))
      .max(0)
      / 2
  };
  let (x, y) = (
    room(wanted.left, wanted.right),
    room(wanted.top, wanted.bottom),
  );

  let fit = |x: i32, y: i32| SceneBounds {
    left: around.left.max(wanted.left.saturating_sub(x)),
    top: around.top.max(wanted.top.saturating_sub(y)),
    right: around.right.min(wanted.right.saturating_add(x)),
    bottom: around.bottom.min(wanted.bottom.saturating_add(y)),
  };
  let fitted = fit(x, y);

  // Room on each side can still pass the pixmap budget together, so the reach gives way whole.
  if within_raster_pixel_budget(
    fitted.right.abs_diff(fitted.left),
    fitted.bottom.abs_diff(fitted.top),
  ) {
    fitted
  } else {
    fit(0, 0)
  }
}

#[derive(Clone, Copy)]
pub(crate) struct SamplingOptions {
  pub logical_to_source: Affine,
  pub algorithm: ImageScalingAlgorithm,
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
pub(crate) struct DrawTarget<'a> {
  pub pixmap: PixmapMut<'a>,
  pub clip: Option<MaskView<'a>>,
  pub glyphs: &'a GlyphCache,
}

/// A collecting animation can retain one full-frame gradient between paints.
pub(crate) type FrameBackground =
  Box<dyn FnMut(&mut Canvas, &TileLayer, &BoxBackground<'_>, &BoxStyle) -> bool + Send>;

pub(crate) fn frame_background() -> FrameBackground {
  let mut saved = None;
  Box::new(move |canvas, layer, background, context| {
    let ([css], &[x], &[y], PaintSource::Gradient(tile)) = (
      background.layers.as_slice(),
      layer.xs.as_slice(),
      layer.ys.as_slice(),
      PaintSource::from(&layer.tile),
    ) else {
      return false;
    };
    let at = layer.tile_transform(canvas.transform, x, y);
    let Some(part) = layer.visible_part(x, y, background.border_box()) else {
      return false;
    };
    if layer.blend_mode != BlendMode::Normal
      || !canvas.constraint_mask_stack.is_empty()
      || canvas.localize_transform(at) != Affine::IDENTITY
      || tile.origin != Point::new(0, 0)
      || part.left != 0
      || part.top != 0
      || part.size() != canvas.size()
      || PaintSource::Gradient(tile).size() != canvas.size()
      || !tile.shader.is_opaque()
    {
      return false;
    }
    let settings = (
      context.zoom(),
      context.current_color(),
      context.resources.dither_gradients(),
    );
    if let Some((image, options, pixels)) = &saved
      && image == css.image
      && options == &settings
      && Pixmap::size(pixels) == canvas.size()
    {
      canvas
        .image
        .pixels_mut()
        .copy_from_slice(pixels.as_ref().pixels());
      #[cfg(test)]
      BACKGROUND_HITS.set(BACKGROUND_HITS.get() + 1);
      return true;
    }
    drop(saved.take());
    canvas.blit_tile(PaintSource::Gradient(tile), at, part, layer.blend_mode);
    saved = Some((css.image.clone(), settings, canvas.image.clone()));
    true
  })
}

#[cfg(test)]
thread_local! {pub(crate) static BACKGROUND_HITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };}

/// A canvas that can be used to draw images onto.
pub(crate) struct Canvas {
  pub(crate) transform: Affine,
  image: Pixmap,
  origin: Point<i32>,
  constraint_mask_stack: Vec<MaskStackEntry>,
  pub(crate) background: Option<FrameBackground>,
  /// The cache of the render painting it, which keeps its glyph and shape masks.
  cache: Cache,
  /// Size of the last shadow, so one-off sizes bypass the mask pool.
  pub(crate) shadow_size: Size<u32>,
  /// What its layers, masks and filters may still draw.
  pub(crate) budget: PixelBudget,
  /// The pixels of the layers it has taken.
  #[cfg(test)]
  pub(crate) layer_pixels: u64,
  /// The pixels of the largest of them.
  #[cfg(test)]
  pub(crate) largest_layer: u64,
}

pub(crate) struct CanvasSubcanvas {
  image: Pixmap,
  origin: Option<Point<i32>>,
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
    if !within_raster_pixel_budget(size.width, size.height) {
      return None;
    }

    let image = Pixmap::checked_size(size.width, size.height)
      .and_then(|s| {
        let len = s.width as usize * s.height as usize * 4;
        let mut data = cache.take_bytes(len)?;
        data.resize(len, 0);
        Pixmap::from_vec(data, s)
      })
      .or_else(|| Pixmap::new(size))?;
    Some(Self {
      image,
      origin: Point { x: 0, y: 0 },
      transform: Affine::IDENTITY,
      background: None,
      constraint_mask_stack: Vec::new(),
      cache,
      shadow_size: Size::new(0, 0),
      budget: PixelBudget::default(),
      #[cfg(test)]
      layer_pixels: 0,
      #[cfg(test)]
      largest_layer: 0,
    })
  }

  /// The glyphs and masks the canvas draws through.
  pub(crate) fn glyphs(&self) -> &GlyphCache {
    self.cache.glyphs()
  }

  /// The canvas painting the area of a scene that starts at `origin`.
  #[cfg(feature = "pages")]
  pub(crate) fn with_origin(self, origin: Point<i32>) -> Self {
    Self { origin, ..self }
  }

  /// Fills the entire canvas with `color` (straight RGBA, premultiplied on write).
  #[cfg(feature = "pages")]
  pub(crate) fn fill_color(&mut self, color: takumi_core::style::Color) {
    let [r, g, b, a] = color.0;
    if a == 0 {
      return;
    }
    let pixel = if a == u8::MAX {
      [r, g, b, u8::MAX]
    } else {
      [mul_div_255(r, a), mul_div_255(g, a), mul_div_255(b, a), a]
    };
    self.image.pixels_mut().fill(pixel);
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

  fn acquire_offscreen(size: Size<u32>) -> Result<Pixmap> {
    if !within_raster_pixel_budget(size.width, size.height) {
      return Err(Error::InvalidViewport);
    }

    Pixmap::new(size).ok_or_else(dimension_mismatch)
  }

  /// Keeps the output clip on the parent device, as Skia's `internalSaveLayer` does.
  pub(crate) fn begin_effect_subcanvas(&mut self, bounds: Placement) -> Result<CanvasSubcanvas> {
    self.begin_subcanvas_with_clips(bounds, SubcanvasClips::Output)
  }

  /// Opens an effect subcanvas initialized directly from `image` without allocating or copying.
  pub(crate) fn begin_effect_subcanvas_with(
    &mut self,
    bounds: Placement,
    image: Pixmap,
  ) -> CanvasSubcanvas {
    debug_assert_eq!(image.size(), Size::new(bounds.width, bounds.height));
    self.push_subcanvas(bounds, image, SubcanvasClips::Output)
  }

  pub(crate) fn begin_subcanvas(&mut self, bounds: Placement) -> Result<CanvasSubcanvas> {
    self.begin_subcanvas_with_clips(bounds, SubcanvasClips::Inherit)
  }

  fn begin_subcanvas_with_clips(
    &mut self,
    bounds: Placement,
    clips: SubcanvasClips,
  ) -> Result<CanvasSubcanvas> {
    let size = Size::new(bounds.width, bounds.height);
    let pixels = area(size);
    self.budget.spend(pixels)?;
    let image = Self::acquire_offscreen(size)?;

    #[cfg(test)]
    {
      self.layer_pixels += pixels;
      self.largest_layer = self.largest_layer.max(pixels);
    }

    Ok(self.push_subcanvas(bounds, image, clips))
  }

  fn push_subcanvas(
    &mut self,
    bounds: Placement,
    image: Pixmap,
    clips: SubcanvasClips,
  ) -> CanvasSubcanvas {
    if bounds == self.viewport().placement() {
      return CanvasSubcanvas {
        image: replace(&mut self.image, image),
        origin: None,
        constraint_mask_stack: match clips {
          SubcanvasClips::Inherit => None,
          SubcanvasClips::Output => Some(take(&mut self.constraint_mask_stack)),
        },
        offset: Point { x: 0, y: 0 },
      };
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

    CanvasSubcanvas {
      image: replace(&mut self.image, image),
      origin: Some(replace(&mut self.origin, origin)),
      constraint_mask_stack: Some(replace(
        &mut self.constraint_mask_stack,
        constraint_mask_stack,
      )),
      offset,
    }
  }

  /// Ends `subcanvas` and warps it onto this canvas through its projective homography.
  #[cfg(feature = "native-motion")]
  #[cold]
  #[inline(never)]
  pub(crate) fn finish_projective(
    &mut self,
    subcanvas: CanvasSubcanvas,
    output: crate::projective::ProjectiveOutput,
    mode: BlendMode,
  ) -> takumi_core::error::Result<()> {
    let pixmap = self.take_subcanvas(subcanvas);
    let clip = self.constraint_mask_stack.last().map(|entry| MaskView {
      mask: &entry.mask,
      origin: entry.origin,
      canvas_origin: self.origin,
    });
    crate::projective::finish_projective(
      output,
      &mut self.image.as_mut(),
      self.origin,
      clip,
      pixmap.as_ref(),
      mode,
      &self.budget,
    )
  }

  /// Ends `subcanvas` without compositing it, returning what was painted into it.
  pub(crate) fn take_subcanvas(&mut self, subcanvas: CanvasSubcanvas) -> Pixmap {
    let CanvasSubcanvas {
      image,
      origin,
      constraint_mask_stack,
      ..
    } = subcanvas;
    let painted = replace(&mut self.image, image);

    self.restore_subcanvas_state(origin, constraint_mask_stack);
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
      constraint_mask_stack,
      offset,
    } = subcanvas;

    if opacity <= 0.0 {
      // `image` is the parent pixmap the subcanvas replaced, so it goes back even
      // when nothing the group painted is kept.
      self.image = image;
      self.restore_subcanvas_state(origin, constraint_mask_stack);
      return;
    }

    let mut isolated_image = replace(&mut self.image, image);
    self.restore_subcanvas_state(origin, constraint_mask_stack);
    self.clip_layer(&mut isolated_image, offset);
    composite_layer(
      &mut self.image.as_mut(),
      &isolated_image,
      offset,
      mode,
      opacity,
      None,
    );
  }

  /// Keeps only what the current clips let through of a layer placed at `offset`, as Skia's
  /// `restore` draws a layer through the clip it was saved in.
  fn clip_layer(&self, layer: &mut Pixmap, offset: Point<i32>) {
    let Some(entry) = self.constraint_mask_stack.last() else {
      return;
    };
    let clip = MaskView {
      mask: &entry.mask,
      origin: entry.origin,
      canvas_origin: self.origin,
    };
    let width = layer.width() as usize;
    let pixels = layer.pixels_mut();

    for (y, row) in pixels.chunks_exact_mut(width).enumerate() {
      let (first, alphas) = clip.covered(offset.y + y as i32, offset.x, width);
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

  pub(crate) fn push_mask(&mut self, mask: PlacedMask) {
    let PlacedMask { mask, origin } = self.intersect_with_constraint_mask(mask);

    self.constraint_mask_stack.push(MaskStackEntry {
      mask: Rc::new(mask),
      origin,
    });
  }

  pub(crate) fn pop_mask(&mut self) {
    self.constraint_mask_stack.pop();
  }

  pub(crate) fn into_inner(self) -> Result<Bitmap> {
    let (width, height) = (self.image.width(), self.image.height());
    let mut data = self.image.take();
    demultiply_rgba_in_place(&mut data);

    let mut bitmap = Bitmap::from_raw(width, height, data).ok_or_else(dimension_mismatch)?;
    bitmap.cache = Some(self.cache.downgrade());
    Ok(bitmap)
  }

  pub(crate) fn pixmap(&self) -> PixmapRef<'_> {
    self.image.as_ref()
  }

  /// Composites an upright filter/backdrop pixmap at scene `origin` through the active clip.
  #[cfg(feature = "rayon")]
  pub(crate) fn composite_filter_image(&mut self, image: PixmapRef<'_>, origin: Point<i32>) {
    let offset = Point::new(origin.x - self.origin.x, origin.y - self.origin.y);
    let mut target = self.target();
    composite_pixmap(
      &mut target.pixmap,
      image,
      offset,
      BlendMode::Normal,
      u8::MAX,
      target.clip,
    );
  }

  /// Paints a transformed backdrop `image` into an empty unclipped effect subcanvas.
  #[cfg(feature = "rayon")]
  #[inline(never)]
  pub(crate) fn paint_backdrop_transformed(
    &mut self,
    image: PixmapRef<'_>,
    to_layer: Affine,
  ) -> bool {
    if !self.constraint_mask_stack.is_empty() {
      return false;
    }
    let transform = self.localize_transform(to_layer);
    let Some(inverse) = transform.skia_invert() else {
      return true;
    };
    let size = image.size().map(|v| v as f32);
    let path = [
      PathCommand::MoveTo(Point::ZERO),
      PathCommand::LineTo(Point::new(size.width, 0.0)),
      PathCommand::LineTo(Point::new(size.width, size.height)),
      PathCommand::LineTo(Point::new(0.0, size.height)),
      PathCommand::Close,
    ];
    let mask = mask::render_cached_mask(
      self.cache.glyphs(),
      &path,
      size,
      transform,
      CanvasViewport::local(self.image.size()),
    );
    crate::sampler::paint_transformed_into_empty(
      &mut self.image.as_mut(),
      image,
      inverse,
      mask.placement,
      &mask.alpha,
    )
  }

  pub(crate) fn paint_mask(&mut self, mask: &[u8], placement: Placement, mut paint: Paint<'_>) {
    if let Paint::Image(_, sampling) = &mut paint {
      sampling.logical_to_source *= Affine::translation(self.origin.x as f32, self.origin.y as f32);
    }
    let placement = self.viewport().to_local(placement);
    let mut target = self.target();
    Fill {
      placement,
      coverage: Some(mask),
      clip: target.clip,
      mode: BlendMode::Normal,
    }
    .paint(&mut target.pixmap, paint);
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
    self
      .target()
      .overlay(source.into(), size, border, transform, sampling, mode);
  }

  pub(crate) fn size(&self) -> Size<u32> {
    self.image.size()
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
    let source = image.into();
    self.target().overlay(
      source,
      source.size(),
      border,
      transform,
      SamplingOptions {
        logical_to_source: Affine::IDENTITY,
        algorithm,
      },
      mode,
    );
  }

  pub(crate) fn blit_tile(
    &mut self,
    source: PaintSource<'_>,
    at: Affine,
    part: IntRect,
    mode: BlendMode,
  ) {
    let at = self.localize_transform(at);
    let mut target = self.target();
    source.blit(
      &mut target.pixmap,
      Point::new(at.x as i32, at.y as i32),
      mode,
      target.clip,
      Some(part),
    );
  }

  fn target(&mut self) -> DrawTarget<'_> {
    DrawTarget {
      pixmap: self.image.as_mut(),
      clip: self.constraint_mask_stack.last().map(|entry| MaskView {
        mask: entry.mask.as_ref(),
        origin: entry.origin,
        canvas_origin: self.origin,
      }),
      glyphs: self.cache.glyphs(),
    }
  }

  fn intersect_with_constraint_mask(&self, mut placed: PlacedMask) -> PlacedMask {
    let Some(previous) = self.constraint_mask_stack.last() else {
      return placed;
    };

    let previous = MaskView {
      mask: previous.mask.as_ref(),
      origin: previous.origin,
      canvas_origin: self.origin,
    };
    let mask_width = placed.mask.width() as usize;
    let left = placed.origin.x - self.origin.x;
    let top = placed.origin.y - self.origin.y;

    for (y, row) in placed
      .mask
      .data_mut()
      .chunks_exact_mut(mask_width)
      .enumerate()
    {
      let (first, lefts) = previous.covered(top + y as i32, left, mask_width);
      let (outside, rest) = row.split_at_mut(first);
      let (inside, past) = rest.split_at_mut(lefts.len());

      outside.fill(0);
      past.fill(0);

      let (right_runs, right_tail) = inside.as_chunks_mut::<MASK_RUN>();
      let (left_runs, left_tail) = lefts.as_chunks::<MASK_RUN>();

      for (rights, lefts) in right_runs.iter_mut().zip(left_runs) {
        if u64::from_ne_bytes(*rights) != 0 && u64::from_ne_bytes(*lefts) != u64::MAX {
          intersect_alphas(rights, lefts);
        }
      }
      intersect_alphas(right_tail, left_tail);
    }
    placed
  }

  fn localize_transform(&self, transform: Affine) -> Affine {
    Affine::translation(-(self.origin.x as f32), -(self.origin.y as f32)) * transform
  }

  fn restore_subcanvas_state(
    &mut self,
    origin: Option<Point<i32>>,
    constraint_mask_stack: Option<Vec<MaskStackEntry>>,
  ) {
    if let Some(origin) = origin {
      self.origin = origin;
    }
    if let Some(constraint_mask_stack) = constraint_mask_stack {
      self.constraint_mask_stack = constraint_mask_stack;
    }
  }
}

/// Undoes premultiplication in place, skipping runs whose alpha is uniform.
#[inline(never)]
#[optimize(speed)]
fn demultiply_rgba_in_place(data: &mut [u8]) {
  for run in data.as_chunks_mut::<4>().0.chunks_mut(16) {
    let (all, any) = run.iter().fold((u32::MAX, 0), |(all, any), &pixel| {
      let word = u32::from_le_bytes(pixel);

      (all & word, any | word)
    });

    if all >> 24 != 0xFF && any >> 24 != 0 {
      run.iter_mut().for_each(demultiply_pixel);
    }
  }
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
  for (right, &left) in rights.iter_mut().zip(lefts) {
    *right = mul_div_255(*right, left);
  }
}

fn scale_by_alphas(pixels: &mut [[u8; 4]], alphas: &[u8]) {
  for (pixel, &alpha) in pixels.iter_mut().zip(alphas) {
    *pixel = scale_premultiplied_pixel(*pixel, alpha);
  }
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

  #[test]
  fn layers_share_the_canvas_allowance_and_a_failed_open_keeps_the_parent() {
    let mut canvas = Canvas::new(Size::new(4, 4));
    let placement = canvas.viewport().placement();

    canvas.budget = PixelBudget::new(16);
    let layer = canvas.begin_effect_subcanvas(placement).unwrap();
    assert!(canvas.begin_subcanvas(placement).is_err());
    canvas.take_subcanvas(layer);
    assert_eq!(canvas.layer_pixels, 16);
    assert_eq!(canvas.viewport().placement(), placement);
  }

  /// A wide output's reach gives way where the room on each side would pass the pixmap budget
  /// together, and the output stays whole.
  #[test]
  fn a_fitted_reach_stays_within_the_pixmap_budget() {
    let wanted = SceneBounds {
      left: 0,
      top: 0,
      right: 9000,
      bottom: 100,
    };
    let around = SceneBounds {
      left: -20_000,
      top: -20_000,
      right: 29_000,
      bottom: 20_100,
    };
    let fitted = fit_to_max_texture_size(wanted, around);

    assert!(within_raster_pixel_budget(
      fitted.right.abs_diff(fitted.left),
      fitted.bottom.abs_diff(fitted.top),
    ));
    assert!(fitted.left <= 0 && fitted.right >= 9000 && fitted.top <= 0 && fitted.bottom >= 100);
  }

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

    canvas.image.data_mut().fill(0xff);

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
        demultiply_rgba_in_place(uniform.as_flattened_mut());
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
      demultiply_rgba_in_place(mixed.as_flattened_mut());
      assert_eq!(mixed, expected, "mixed count {count}");
      let mut clear_noise: Vec<[u8; 4]> = (0..count).map(|i| [i as u8, 7, 250, 0]).collect();
      let expected = clear_noise.clone();
      demultiply_rgba_in_place(clear_noise.as_flattened_mut());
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
