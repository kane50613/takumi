//! Free blitters and the image/mask overlay dispatchers that paint onto a
//! [`DrawTarget`].

use crate::pixmap::{PixmapMut, PixmapRef};
use std::ops::Range;
use takumi_core::geometry::{CoverageMask, Point, Size};

use super::{
  DrawTarget, MASK_RUN, MaskSamplingOptions, MaskView, OverlayOptions, PaintSource,
  SamplingOptions, composite,
  composite::PixelSampler,
  mask::{MaskRow, render_cached_mask},
  paint_source::{RowSource, ScaledRows},
};
use crate::{
  Placement,
  blend::*,
  resources::image_buffer::{
    composite_premultiplied_over_row, premultiplied_or_transparent, premultiply_pixel,
  },
  simd::{FusedMulAdd, HighpStages, run_highp},
  style::{Affine, BlendMode, ImageScalingAlgorithm},
};

/// The clipped canvas region an overlay writes, with the overlay's top-left.
#[derive(Clone, Copy)]
pub(crate) struct OverlayBounds {
  pub offset_x: i32,
  pub offset_y: i32,
  pub x_min: i32,
  pub x_max: i32,
  pub y_min: i32,
  pub y_max: i32,
}

#[derive(Clone, Copy)]
pub(crate) struct PlacementOverlap {
  pub(crate) placement: Placement,
  pub(crate) lhs_offset: Point<u32>,
  pub(crate) rhs_offset: Point<u32>,
}

pub(crate) fn placement_overlap(lhs: Placement, rhs: Placement) -> Option<PlacementOverlap> {
  let placement = Placement::from_bounds(
    lhs.left.max(rhs.left),
    lhs.top.max(rhs.top),
    lhs.right().min(rhs.right()),
    lhs.bottom().min(rhs.bottom()),
  )?;

  Some(PlacementOverlap {
    lhs_offset: Point::new(
      (placement.left - lhs.left) as u32,
      (placement.top - lhs.top) as u32,
    ),
    rhs_offset: Point::new(
      (placement.left - rhs.left) as u32,
      (placement.top - rhs.top) as u32,
    ),
    placement,
  })
}

impl OverlayBounds {
  /// Clips a `size` overlay at `offset` to a `canvas`-sized pixmap, or `None`
  /// when nothing of it lands inside.
  #[inline(always)]
  pub(crate) fn new(canvas: Size<u32>, offset: Point<f32>, size: Size<u32>) -> Option<Self> {
    Self::at_whole_pixel(
      canvas,
      Point {
        x: offset.x.trunc() as i32,
        y: offset.y.trunc() as i32,
      },
      size,
    )
  }

  /// [`Self::new`] for an `offset` already in whole pixels, which `f32` cannot hold past 2^24.
  #[inline(always)]
  pub(crate) fn at_whole_pixel(
    canvas: Size<u32>,
    offset: Point<i32>,
    size: Size<u32>,
  ) -> Option<Self> {
    if size.width == 0 || size.height == 0 {
      return None;
    }

    let clipped = Placement {
      left: offset.x,
      top: offset.y,
      width: size.width,
      height: size.height,
    }
    .clamp_to(canvas)?;

    Some(Self {
      offset_x: offset.x,
      offset_y: offset.y,
      x_min: clipped.left,
      x_max: clipped.right(),
      y_min: clipped.top,
      y_max: clipped.bottom(),
    })
  }
}

#[inline(always)]
pub(crate) fn apply_mask_row(
  src: [u8; 4],
  row: Option<MaskRow<'_>>,
  offset: usize,
) -> Option<[u8; 4]> {
  let Some(row) = row else {
    return Some(src);
  };
  let alpha = row.alpha_at_offset(offset);
  if alpha == 0 {
    return None;
  }
  let src = scale_premultiplied_pixel(src, alpha);
  if src[3] == 0 {
    return None;
  }
  Some(src)
}

fn blit_sampled_paint_source_translation(
  pixmap: &mut PixmapMut<'_>,
  source: PaintSource<'_>,
  size: Size<u32>,
  offset: Point<f32>,
  sampling: SamplingOptions,
  mode: BlendMode,
  combined_mask: Option<MaskView<'_>>,
) {
  if sampling.logical_to_source.is_identity()
    && size.width == source.width()
    && size.height == source.height()
  {
    blit_paint_source_translation(pixmap, source, offset, mode, combined_mask);
    return;
  }

  let canvas_width = pixmap.width();
  let Some(bounds) = OverlayBounds::new(Size::new(canvas_width, pixmap.height()), offset, size)
  else {
    return;
  };

  let pixels = pixmap.pixels_mut();
  let resolved = source.resolve();

  if let Some(rows) = ScaledRows::new(
    resolved,
    sampling.logical_to_source,
    sampling.algorithm,
    (bounds.x_min - bounds.offset_x) as f32 + 0.5,
    (bounds.x_max - bounds.x_min) as usize,
  ) {
    blit_rows(
      pixels,
      canvas_width,
      bounds,
      mode,
      combined_mask,
      |src_y, _, row| {
        rows.fill(src_y as f32 + 0.5, row);
        None
      },
    );

    return;
  }

  PixelSampler {
    resolved,
    transform: sampling.logical_to_source,
    algorithm: sampling.algorithm,
    mode,
    combined_mask,
  }
  .sample_into(
    pixels,
    canvas_width as usize,
    bounds,
    |dest_y| {
      sampling.logical_to_source.transform_point(
        (bounds.x_min - bounds.offset_x) as f32 + 0.5,
        (dest_y - bounds.offset_y) as f32 + 0.5,
      )
    },
    |_, _| u8::MAX,
  );
}

/// How a row of premultiplied source pixels blends over the destination's bytes.
pub(crate) trait RowBlend {
  type Pixel: Copy + Default;

  /// `row` over `dst`.
  fn blend_row(&self, dst: &mut [[u8; 4]], row: &[Self::Pixel]);

  /// `row` over `dst` under the coverage `alphas`.
  fn blend_row_masked(&self, dst: &mut [[u8; 4]], row: &[Self::Pixel], alphas: &[u8]);

  /// `row` stored over `dst`, as Skia's `src` mode does.
  fn store_row(&self, dst: &mut [[u8; 4]], row: &[Self::Pixel]);
}

/// `normal` mode as `B` blends it, for a source Skia knows is opaque, whose `srcover` its blitter
/// strength-reduces to `src`: a fully covered row stores the source. Partial coverage blends as
/// `B` does.
pub(crate) struct OpaqueSource<B>(pub(crate) B);

impl<B: RowBlend> RowBlend for OpaqueSource<B> {
  type Pixel = B::Pixel;

  fn blend_row(&self, dst: &mut [[u8; 4]], row: &[Self::Pixel]) {
    self.0.store_row(dst, row);
  }

  fn blend_row_masked(&self, dst: &mut [[u8; 4]], row: &[Self::Pixel], alphas: &[u8]) {
    self.0.blend_row_masked(dst, row, alphas);
  }

  fn store_row(&self, dst: &mut [[u8; 4]], row: &[Self::Pixel]) {
    self.0.store_row(dst, row);
  }
}

/// Byte sources, blended as Skia's `lowp` pipeline does in this mode.
impl RowBlend for BlendMode {
  type Pixel = [u8; 4];

  fn blend_row(&self, dst: &mut [[u8; 4]], row: &[[u8; 4]]) {
    blend_row(dst, row, *self);
  }

  fn blend_row_masked(&self, dst: &mut [[u8; 4]], row: &[[u8; 4]], alphas: &[u8]) {
    blend_row_masked(dst, row, alphas, *self);
  }

  fn store_row(&self, dst: &mut [[u8; 4]], row: &[[u8; 4]]) {
    dst.copy_from_slice(row);
  }
}

/// Float sources from a shader, blitted as Skia's `highp` pipeline does: [`blend_highp_pixel`].
#[derive(Clone, Copy)]
pub(crate) struct HighpBlend {
  pub(crate) mode: BlendMode,
  /// Whether the `dither` stage follows the shader.
  pub(crate) dithered: bool,
}

impl RowBlend for HighpBlend {
  type Pixel = [f32; 4];

  fn blend_row(&self, dst: &mut [[u8; 4]], row: &[[f32; 4]]) {
    run_highp(HighpRowBlend {
      blend: *self,
      dst,
      row,
      alphas: None,
    });
  }

  fn blend_row_masked(&self, dst: &mut [[u8; 4]], row: &[[f32; 4]], alphas: &[u8]) {
    run_highp(HighpRowBlend {
      blend: *self,
      dst,
      row,
      alphas: Some(alphas),
    });
  }

  /// `store_8888`.
  fn store_row(&self, dst: &mut [[u8; 4]], row: &[[f32; 4]]) {
    for (dst, &src) in dst.iter_mut().zip(row) {
      *dst = store_unorm(src);
    }
  }
}

/// A row of float sources over `dst` as [`HighpBlend`] blits it, under the coverage `alphas` or
/// covered fully.
struct HighpRowBlend<'a> {
  blend: HighpBlend,
  dst: &'a mut [[u8; 4]],
  row: &'a [[f32; 4]],
  alphas: Option<&'a [u8]>,
}

impl HighpStages for HighpRowBlend<'_> {
  type Output = ();

  #[inline(always)]
  fn run<M: FusedMulAdd>(self, mad: M) {
    let Self {
      blend: HighpBlend { mode, dithered },
      dst,
      row,
      alphas,
    } = self;

    if let Some(alphas) = alphas {
      for ((dst, &src), &alpha) in dst.iter_mut().zip(row).zip(alphas) {
        blend_highp_pixel(dst, src, alpha, mode, dithered, mad);
      }
    } else if mode == BlendMode::Normal {
      for (dst, &src) in dst.iter_mut().zip(row) {
        *dst = srcover_highp(*dst, src, dithered, mad);
      }
    } else {
      for (dst, &src) in dst.iter_mut().zip(row) {
        blend_highp_pixel(dst, src, u8::MAX, mode, dithered, mad);
      }
    }
  }
}

/// Blends `bounds` row by row. `fill` produces each source-local row, premultiplied: into the
/// buffer it is handed, over the span the mask covers, or as a row it already holds.
pub(super) fn blit_rows<'source, B: RowBlend>(
  pixels: &mut [[u8; 4]],
  canvas_width: u32,
  bounds: OverlayBounds,
  blend: B,
  combined_mask: Option<MaskView<'_>>,
  mut fill: impl FnMut(u32, Range<usize>, &mut [B::Pixel]) -> Option<&'source [B::Pixel]>,
) where
  B::Pixel: 'source,
{
  let mut buffer = vec![B::Pixel::default(); (bounds.x_max - bounds.x_min).max(0) as usize];

  for dest_y in bounds.y_min..bounds.y_max {
    let mask_row = combined_mask.map(|view| view.row(dest_y, bounds.x_min));
    if mask_row.is_some_and(|row| row.is_empty()) {
      continue;
    }

    // Only pixels under a nonzero mask alpha read the row, so runs of zero at either end need no
    // fill.
    let span = mask_row.map_or(0..buffer.len(), |mask_row| {
      let (first, alphas) = mask_row.covered(buffer.len());
      let (runs, tail) = alphas.as_chunks::<MASK_RUN>();
      let is_clear = |run: &&[u8; MASK_RUN]| u64::from_ne_bytes(**run) == 0;
      let leading = runs.iter().take_while(is_clear).count();
      let end = if tail.iter().any(|&alpha| alpha != 0) {
        alphas.len()
      } else {
        (runs.len() - runs[leading..].iter().rev().take_while(is_clear).count()) * MASK_RUN
      };

      first + leading * MASK_RUN..first + end
    });

    let row = match fill((dest_y - bounds.offset_y) as u32, span, &mut buffer) {
      Some(row) => row,
      None => &buffer,
    };
    let dst_start = dest_y as usize * canvas_width as usize + bounds.x_min as usize;
    let dst = &mut pixels[dst_start..dst_start + row.len()];

    let Some(mask_row) = mask_row else {
      blend.blend_row(dst, row);
      continue;
    };
    let (first, alphas) = mask_row.covered(row.len());

    blend.blend_row_masked(
      &mut dst[first..first + alphas.len()],
      &row[first..first + alphas.len()],
      alphas,
    );
  }
}

/// `row` blended over `dst` in `mode` under `alphas`, a [`MASK_RUN`] at a time: a clear run
/// skips, an opaque run blends unscaled, and only the rest scale by their alphas.
pub(super) fn blend_row_masked(
  dst: &mut [[u8; 4]],
  row: &[[u8; 4]],
  alphas: &[u8],
  mode: BlendMode,
) {
  let (dst_runs, dst_tail) = dst.as_chunks_mut::<MASK_RUN>();
  let (row_runs, row_tail) = row.as_chunks::<MASK_RUN>();
  let (alpha_runs, alpha_tail) = alphas.as_chunks::<MASK_RUN>();

  for ((dst, row), alphas) in dst_runs.iter_mut().zip(row_runs).zip(alpha_runs) {
    match u64::from_ne_bytes(*alphas) {
      0 => {}
      u64::MAX => blend_row(dst, row, mode),
      _ => blend_masked(dst, row, alphas, mode),
    }
  }
  blend_masked(dst_tail, row_tail, alpha_tail, mode);
}

fn blend_masked(dst: &mut [[u8; 4]], row: &[[u8; 4]], alphas: &[u8], mode: BlendMode) {
  if mode == BlendMode::Normal {
    composite_run_over(
      dst,
      row
        .iter()
        .zip(alphas)
        .map(|(&src, &alpha)| scale_premultiplied_pixel(src, alpha)),
    );
    return;
  }

  for ((dst, &src), &alpha) in dst.iter_mut().zip(row).zip(alphas) {
    if src[3] != 0 && alpha != 0 {
      blend_premultiplied_pixel(dst, scale_premultiplied_pixel(src, alpha), mode);
    }
  }
}

/// `sources` over `dst`, at most a [`MASK_RUN`] long, gathered first so the compositing
/// vectorizes.
#[inline(always)]
pub(super) fn composite_run_over(dst: &mut [[u8; 4]], sources: impl Iterator<Item = [u8; 4]>) {
  let mut run = [[0; 4]; MASK_RUN];

  for (slot, source) in run.iter_mut().zip(sources) {
    *slot = source;
  }
  composite_premultiplied_over_row(dst, &run[..dst.len()]);
}

/// Whether every pixel of `row` is opaque, which makes source-over of it a copy.
#[inline(always)]
fn is_opaque_row(row: &[[u8; 4]]) -> bool {
  // Each pixel as a little-endian word, its alpha in the top byte, so the fold vectorizes.
  row
    .iter()
    .fold(u32::MAX, |all, &pixel| all & u32::from_le_bytes(pixel))
    >> 24
    == u32::from(u8::MAX)
}

/// `row` over `dst` in `mode`, the row compositor's vectorized source-over in normal mode.
fn blend_row(dst: &mut [[u8; 4]], row: &[[u8; 4]], mode: BlendMode) {
  if mode == BlendMode::Normal {
    if is_opaque_row(row) {
      dst.copy_from_slice(row);
    } else {
      composite_premultiplied_over_row(dst, row);
    }
    return;
  }

  for (dst, &src) in dst.iter_mut().zip(row) {
    blend_premultiplied_pixel(dst, src, mode);
  }
}

pub(crate) fn blit_paint_source_translation(
  pixmap: &mut PixmapMut<'_>,
  source: PaintSource<'_>,
  offset: Point<f32>,
  mode: BlendMode,
  combined_mask: Option<MaskView<'_>>,
) {
  if let Some(color) = source.premultiplied_constant() {
    blit_solid_translation(
      pixmap,
      source.width(),
      source.height(),
      color,
      offset,
      mode,
      combined_mask,
    );
    return;
  }

  let canvas_width = pixmap.width();
  let Some(bounds) = OverlayBounds::new(
    Size::new(canvas_width, pixmap.height()),
    offset,
    Size::new(source.width(), source.height()),
  ) else {
    return;
  };

  let pixels = pixmap.pixels_mut();
  let rows = source.rows(
    (bounds.x_min - bounds.offset_x) as u32,
    (bounds.x_max - bounds.x_min) as u32,
  );
  match rows {
    RowSource::Copy { source, x_start } if mode == BlendMode::Normal && combined_mask.is_none() => {
      let source_pixels = source.pixels();
      let source_width = source.width() as usize;
      let copy_width = (bounds.x_max - bounds.x_min) as usize;
      for dest_y in bounds.y_min..bounds.y_max {
        let src_start = (dest_y - bounds.offset_y) as usize * source_width + x_start as usize;
        let dst_start = (dest_y as u32 * canvas_width + bounds.x_min as u32) as usize;
        composite_premultiplied_over_span(
          &mut pixels[dst_start..dst_start + copy_width],
          &source_pixels[src_start..src_start + copy_width],
        );
      }
    }
    rows => blit_rows(
      pixels,
      canvas_width,
      bounds,
      mode,
      combined_mask,
      |src_y, _, row| {
        rows.fill(src_y, row);
        None
      },
    ),
  }
}

/// Composites `source` at `offset` and `opacity` as Skia's 8-bit pipeline draws an image under a
/// paint alpha: `scale_1_float`, then `srcover`. Approximate: `div255` rounds to nearest on every
/// target, as Skia does only on NEON, where elsewhere Skia's `(v + 255) / 256` can come out one higher.
pub(super) fn blit_translucent_translation(
  pixmap: &mut PixmapMut<'_>,
  source: PixmapRef<'_>,
  offset: Point<i32>,
  opacity: f32,
) {
  let canvas_width = pixmap.width() as usize;
  let Some(bounds) = OverlayBounds::at_whole_pixel(
    Size::new(pixmap.width(), pixmap.height()),
    offset,
    Size::new(source.width(), source.height()),
  ) else {
    return;
  };
  let pixels = pixmap.pixels_mut();
  let source_pixels = source.pixels();
  let source_width = source.width() as usize;
  let width = (bounds.x_max - bounds.x_min) as usize;
  let alpha = unorm_to_byte(opacity);

  for dest_y in bounds.y_min..bounds.y_max {
    let source_start = (dest_y - bounds.offset_y) as usize * source_width
      + (bounds.x_min - bounds.offset_x) as usize;
    let dest_start = dest_y as usize * canvas_width + bounds.x_min as usize;

    for (dest, source) in pixels[dest_start..dest_start + width]
      .chunks_mut(MASK_RUN)
      .zip(source_pixels[source_start..source_start + width].chunks(MASK_RUN))
    {
      composite_run_over(
        dest,
        source
          .iter()
          .map(|&pixel| scale_premultiplied_pixel(pixel, alpha)),
      );
    }
  }
}

fn blit_solid_translation(
  pixmap: &mut PixmapMut<'_>,
  source_width: u32,
  source_height: u32,
  color: [u8; 4],
  offset: Point<f32>,
  mode: BlendMode,
  combined_mask: Option<MaskView<'_>>,
) {
  if color[3] == 0 {
    return;
  }

  let canvas_width = pixmap.width();
  let Some(bounds) = OverlayBounds::new(
    Size::new(canvas_width, pixmap.height()),
    offset,
    Size::new(source_width, source_height),
  ) else {
    return;
  };

  let pixels = pixmap.pixels_mut();

  if mode == BlendMode::Normal && combined_mask.is_none() {
    for dest_y in bounds.y_min..bounds.y_max {
      let row_start = dest_y as usize * canvas_width as usize;
      let row = &mut pixels[row_start + bounds.x_min as usize..row_start + bounds.x_max as usize];
      if color[3] == u8::MAX {
        row.fill(color);
      } else {
        blend_repeated_premultiplied_pixel(row, premultiplied_or_transparent(color));
      }
    }
    return;
  }

  blit_rows(
    pixels,
    canvas_width,
    bounds,
    mode,
    combined_mask,
    |_, span, row| {
      row[span].fill(color);
      None
    },
  );
}

pub(crate) fn draw_mask(
  pixmap: &mut PixmapMut<'_>,
  mask: &[u8],
  placement: Placement,
  color: [u8; 4],
  mode: BlendMode,
  combined_mask: Option<MaskView<'_>>,
) {
  if mask.is_empty() {
    return;
  }

  assert_eq!(
    mask.len(),
    placement.width as usize * placement.height as usize,
  );

  composite::constant(
    pixmap,
    mask,
    placement,
    premultiply_pixel(color),
    mode,
    combined_mask,
  );
}

pub(crate) fn overlay_image<'a, I: Into<PaintSource<'a>>>(
  target: &mut DrawTarget,
  image: I,
  options: OverlayOptions,
) {
  let image = image.into();
  let content_size = Size {
    width: image.width(),
    height: image.height(),
  };

  if let Some(offset) = options.whole_pixel_translation() {
    blit_paint_source_translation(
      target.pixmap,
      image,
      offset,
      options.mode,
      target.combined_mask,
    );
    return;
  }

  composite_bordered_source(
    target,
    image,
    content_size,
    Affine::IDENTITY,
    options.algorithm,
    options,
  );
}

/// Composites a bordered or transformed overlay through its border mask.
fn composite_bordered_source(
  target: &mut DrawTarget,
  source: PaintSource<'_>,
  size: Size<u32>,
  logical_to_source: Affine,
  algorithm: ImageScalingAlgorithm,
  options: OverlayOptions,
) {
  let mut paths = Vec::new();
  options
    .border
    .append_mask_commands(&mut paths, size.map(|v| v as f32), Point::ZERO);

  let CoverageMask {
    alpha: mask,
    placement,
  } = render_cached_mask(
    target.glyphs,
    &paths,
    size.map(|v| v as f32),
    options.transform,
    target.viewport(),
  );
  let canvas_to_source =
    if options.transform.is_identity() && placement.left >= 0 && placement.top >= 0 {
      Some(logical_to_source)
    } else {
      options
        .transform
        .skia_invert()
        .map(|inverse| logical_to_source * inverse)
    };

  if let Some(canvas_to_source) = canvas_to_source {
    composite::source(
      target.pixmap,
      &mask,
      source,
      composite::Options {
        placement,
        sampling: MaskSamplingOptions {
          canvas_to_source,
          sample_bias: Point { x: 0.5, y: 0.5 },
          algorithm,
        },
        mode: options.mode,
        combined_mask: target.combined_mask,
      },
    );
  }
}

pub(crate) fn overlay_sampled_paint_source(
  target: &mut DrawTarget,
  source: PaintSource<'_>,
  size: Size<u32>,
  options: OverlayOptions,
  sampling: SamplingOptions,
) {
  // A whole-pixel translation copies row spans directly.
  if let Some(offset) = options.whole_pixel_translation() {
    blit_sampled_paint_source_translation(
      target.pixmap,
      source,
      size,
      offset,
      sampling,
      options.mode,
      target.combined_mask,
    );
    return;
  }

  composite_bordered_source(
    target,
    source,
    size,
    sampling.logical_to_source,
    sampling.algorithm,
    options,
  );
}

#[cfg(test)]
mod tests {
  use crate::{
    Bitmap,
    pixmap::{Mask, Pixmap, PixmapRef},
  };
  use takumi_core::geometry::Size;

  use super::*;
  use crate::{
    BorderProperties, Canvas, PaintSource, PlacedMask, Result, canvas::noise,
    resources::image_buffer::ImageBuffer, style::ImageScalingAlgorithm,
  };

  /// The dithered source-over of 1200x630 translucent pixels under the baseline's multiply-add and
  /// under the FMA instruction, timed for CI to report.
  #[cfg(all(target_arch = "x86_64", not(target_feature = "fma")))]
  #[test]
  #[ignore = "a timing, which the WPT job runs in its optimized profile"]
  fn times_the_highp_blend() {
    use std::time::Instant;

    use crate::simd::{Baseline, fma::Fma};

    let Some(fma) = Fma::detect_for_tests() else {
      return;
    };
    let row: Vec<[f32; 4]> = (0..1200)
      .map(|x| {
        let t = x as f32 / 1200.0;

        [0.5 * (1.0 - t), 0.0, 0.3 * t, 0.5 - 0.2 * t]
      })
      .collect();
    let mut best = [f64::INFINITY; 2];

    for _ in 0..5 {
      for (index, best) in best.iter_mut().enumerate() {
        let mut dst = vec![[40, 90, 160, 255]; 1200];
        let start = Instant::now();

        for _ in 0..630 {
          let rows = HighpRowBlend {
            blend: HighpBlend {
              mode: BlendMode::Normal,
              dithered: true,
            },
            dst: &mut dst,
            row: &row,
            alphas: None,
          };

          if index == 0 {
            rows.run(Baseline);
          } else {
            fma.run(rows);
          }
        }
        *best = best.min(start.elapsed().as_secs_f64());
      }
    }

    eprintln!(
      "highp source-over of 1200x630 dithered pixels: baseline {:.2}ms, FMA {:.2}ms",
      best[0] * 1e3,
      best[1] * 1e3
    );
  }

  /// Every blend mode, dithered or not, fully and partly covered, over arbitrary bytes, as the
  /// `highp` blend runs it under the baseline's multiply-add and under the FMA instruction.
  #[cfg(all(target_arch = "x86_64", not(target_feature = "fma")))]
  #[test]
  fn the_fma_instruction_blends_as_the_baseline_does() {
    use std::array::from_fn;

    use crate::simd::{Baseline, fma::Fma};

    let Some(fma) = Fma::detect_for_tests() else {
      return;
    };
    let mut state = 0x2545_F491_4F6C_DD1D_u64;
    let mut next = || {
      state ^= state << 13;
      state ^= state >> 7;
      state ^= state << 17;
      state
    };
    let modes = [
      BlendMode::Normal,
      BlendMode::Multiply,
      BlendMode::Screen,
      BlendMode::Overlay,
      BlendMode::Darken,
      BlendMode::Lighten,
      BlendMode::ColorDodge,
      BlendMode::ColorBurn,
      BlendMode::HardLight,
      BlendMode::SoftLight,
      BlendMode::Difference,
      BlendMode::Exclusion,
      BlendMode::Hue,
      BlendMode::Saturation,
      BlendMode::Color,
      BlendMode::Luminosity,
      BlendMode::PlusLighter,
      BlendMode::PlusDarker,
    ];

    for _ in 0..64 {
      let dst: Vec<[u8; 4]> = (0..509)
        .map(|_| next().to_le_bytes()[..4].try_into().unwrap())
        .collect();
      // Premultiplied sources, with a few channels past their alpha.
      let row: Vec<[f32; 4]> = (0..509)
        .map(|_| {
          let alpha = (next() >> 40) as f32 / (1 << 24) as f32;

          from_fn(|channel| {
            let unit = (next() >> 40) as f32 / (1 << 24) as f32;

            if channel == 3 {
              alpha
            } else {
              (unit * alpha * 1.1).min(1.0)
            }
          })
        })
        .collect();
      let alphas: Vec<u8> = (0..509).map(|_| next() as u8).collect();

      for mode in modes {
        for dithered in [false, true] {
          for alphas in [None, Some(alphas.as_slice())] {
            let blend = HighpBlend { mode, dithered };
            let mut baseline = dst.clone();
            let mut instruction = dst.clone();

            HighpRowBlend {
              blend,
              dst: &mut baseline,
              row: &row,
              alphas,
            }
            .run(Baseline);
            fma.run(HighpRowBlend {
              blend,
              dst: &mut instruction,
              row: &row,
              alphas,
            });
            assert_eq!(
              baseline, instruction,
              "{mode:?} dithered {dithered} {alphas:?}"
            );
          }
        }
      }
    }
  }

  #[test]
  fn an_opaque_row_blends_to_the_bytes_it_copies() {
    // Destinations of every alpha, under rows that are opaque, opaque but for one pixel, and
    // translucent throughout.
    for (case, width) in [1, 7, 8, 9, 64, 97].into_iter().enumerate() {
      for translucent_at in [None, Some(0), Some(width / 2), Some(width - 1)] {
        let dst: Vec<[u8; 4]> = (0..width)
          .map(|index| {
            let alpha = noise(index + case, 3);

            [
              noise(index, 4) % alpha.saturating_add(1),
              noise(index, 5) % alpha.saturating_add(1),
              noise(index, 6) % alpha.saturating_add(1),
              alpha,
            ]
          })
          .collect();
        let row: Vec<[u8; 4]> = (0..width)
          .map(|index| {
            let alpha = if translucent_at == Some(index) {
              noise(index, 7) / 2
            } else {
              u8::MAX
            };

            [
              noise(index, 8) % alpha.saturating_add(1),
              noise(index, 9) % alpha.saturating_add(1),
              noise(index, 10) % alpha.saturating_add(1),
              alpha,
            ]
          })
          .collect();
        let mut blended = dst.clone();
        let mut composited = dst.clone();

        blend_row(&mut blended, &row, BlendMode::Normal);
        composite_premultiplied_over_row(&mut composited, &row);
        assert_eq!(is_opaque_row(&row), translucent_at.is_none());
        assert_eq!(
          blended, composited,
          "width {width}, hole {translucent_at:?}"
        );
      }
    }
  }

  #[test]
  fn normal_rows_match_the_pixel_path() {
    let canvas = Size::new(29, 13);
    let clip = Mask::from_vec(
      (0..24 * 11)
        .map(|index| match noise(index / 12, 1) % 3 {
          0 => 0,
          1 => u8::MAX,
          _ => noise(index, 2),
        })
        .collect(),
      Pixmap::checked_size(24, 11).unwrap(),
    )
    .unwrap();
    let view = MaskView {
      mask: &clip,
      origin: Point { x: 1, y: 0 },
      canvas_origin: Point { x: 0, y: 0 },
    };
    // Sources and destinations both include transparent pixels that keep colour.
    let pixel = |index: usize, salt: u32| {
      let [red, green, blue, alpha] = [0, 1, 2, 3].map(|lane| noise(index * 4 + lane, salt));

      [
        red,
        green,
        blue,
        if index.is_multiple_of(6) { 0 } else { alpha },
      ]
    };
    let bounds = OverlayBounds::new(canvas, Point { x: -2.0, y: 1.0 }, Size::new(27, 14)).unwrap();
    let start: Vec<[u8; 4]> = (0..29 * 13).map(|index| pixel(index, 3)).collect();
    let fill = |y: u32, row: &mut [[u8; 4]]| {
      for (x, src) in row.iter_mut().enumerate() {
        *src = pixel(y as usize * 31 + x, 4);
      }
    };

    for clip in [None, Some(view)] {
      let mut actual = start.clone();
      let mut expected = start.clone();

      blit_rows(
        &mut actual,
        canvas.width,
        bounds,
        BlendMode::Normal,
        clip,
        |y, _, row| {
          fill(y, row);
          None
        },
      );
      for dest_y in bounds.y_min..bounds.y_max {
        let mut row = vec![[0; 4]; (bounds.x_max - bounds.x_min) as usize];

        fill((dest_y - bounds.offset_y) as u32, &mut row);
        for (offset, &src) in row.iter().enumerate() {
          let dst = &mut expected[dest_y as usize * 29 + bounds.x_min as usize + offset];
          let alpha = clip.map_or(u8::MAX, |view| {
            view.row(dest_y, bounds.x_min).alpha_at_offset(offset)
          });

          if src[3] != 0 && alpha != 0 {
            composite_premultiplied_over(dst, scale_premultiplied_pixel(src, alpha));
          }
        }
      }
      assert_eq!(actual, expected, "clipped: {}", clip.is_some());
    }
  }

  /// A pixmap of valid premultiplied pixels, varied by `seed`.
  fn noisy_pixmap(width: u32, height: u32, seed: u32) -> Pixmap {
    let mut pixmap = Pixmap::new(Size::new(width, height)).unwrap();
    let mut state = seed;

    for pixel in pixmap.pixels_mut() {
      let mut next = || {
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (state >> 16) as u8
      };
      let alpha = next();

      *pixel = [
        next() % (alpha.saturating_add(1)),
        next() % (alpha.saturating_add(1)),
        next() % (alpha.saturating_add(1)),
        alpha,
      ];
    }
    pixmap
  }

  #[test]
  fn whole_pixel_bounds_keep_offsets_past_f32_precision() {
    let bounds = OverlayBounds::at_whole_pixel(
      Size::new(16_777_218, 1),
      Point {
        x: 16_777_217,
        y: 0,
      },
      Size::new(1, 1),
    )
    .unwrap();

    assert_eq!((bounds.x_min, bounds.x_max), (16_777_217, 16_777_218));
  }

  #[test]
  fn translucent_blit_scales_then_composites_as_skia_neon_does() {
    let rounded = |v: u32| ((v + 127) / 255) as u8;
    let source = noisy_pixmap(37, 23, 7);

    for (offset, opacity) in [
      (Point { x: 3, y: 4 }, 0.1),
      (Point { x: -5, y: 2 }, 1.0 / 3.0),
      (Point { x: 20, y: -6 }, 0.5),
      (Point { x: 30, y: 30 }, 0.731),
      (Point { x: 0, y: 0 }, 0.999),
    ] {
      let before = noisy_pixmap(50, 40, 11);
      let mut ours = before.clone();
      let alpha = u32::from(unorm_to_byte(opacity));

      blit_translucent_translation(&mut ours.as_mut(), source.as_ref(), offset, opacity);

      for y in 0..40 {
        for x in 0..50 {
          let index = (y * 50 + x) as usize * 4;
          let dest = &before.data()[index..index + 4];
          let from = Point::new(x, y) - offset;
          let expected: [u8; 4] = if (0..37).contains(&from.x) && (0..23).contains(&from.y) {
            let at = (from.y * 37 + from.x) as usize * 4;
            let scaled: [u8; 4] =
              std::array::from_fn(|lane| rounded(u32::from(source.data()[at + lane]) * alpha));

            std::array::from_fn(|lane| {
              scaled[lane] + rounded(u32::from(dest[lane]) * u32::from(255 - scaled[3]))
            })
          } else {
            [dest[0], dest[1], dest[2], dest[3]]
          };

          assert_eq!(
            &ours.data()[index..index + 4],
            expected,
            "({x}, {y}) at {opacity}"
          );
        }
      }
    }
  }

  #[test]
  fn placement_overlap_tracks_both_source_offsets() {
    let overlap = placement_overlap(
      Placement {
        left: 0,
        top: 0,
        width: 4,
        height: 3,
      },
      Placement {
        left: -1,
        top: 1,
        width: 4,
        height: 3,
      },
    )
    .unwrap();

    assert_eq!(
      overlap.placement,
      Placement {
        left: 0,
        top: 1,
        width: 3,
        height: 2,
      }
    );
    assert_eq!(overlap.lhs_offset, Point::new(0, 1));
    assert_eq!(overlap.rhs_offset, Point::new(1, 0));
    assert!(
      placement_overlap(
        Placement {
          left: 0,
          top: 0,
          width: 1,
          height: 1,
        },
        Placement {
          left: 1,
          top: 0,
          width: 1,
          height: 1,
        },
      )
      .is_none()
    );
  }

  #[test]
  fn test_subcanvas_overlay_sampled_image_matches_direct_render() -> Result<()> {
    let source = Bitmap::from_fn(2, 1, |x, _| {
      if x == 0 {
        [255, 0, 0, 255]
      } else {
        [0, 0, 255, 255]
      }
    });
    let source_buffer =
      ImageBuffer::from_rgba_bytes(source.as_raw().to_vec(), source.width(), source.height())
        .expect("fixture image buffer");
    let source_pixmap = Pixmap::try_from(&source_buffer).expect("fixture pixmap conversion");

    let mut direct = Canvas::new(Size {
      width: 8,
      height: 6,
    });
    direct.overlay_sampled_pixmap(
      source_pixmap.as_ref(),
      Size {
        width: 4,
        height: 2,
      },
      BorderProperties::default(),
      Affine::translation(2.0, 2.0),
      SamplingOptions {
        logical_to_source: Affine::scale(0.5, 0.5),
        algorithm: ImageScalingAlgorithm::Pixelated,
      },
      BlendMode::Normal,
    );

    let mut isolated = Canvas::new(Size {
      width: 8,
      height: 6,
    });
    let subcanvas = isolated.begin_subcanvas(Placement {
      left: 2,
      top: 2,
      width: 4,
      height: 2,
    })?;
    isolated.overlay_sampled_pixmap(
      source_pixmap.as_ref(),
      Size {
        width: 4,
        height: 2,
      },
      BorderProperties::default(),
      Affine::translation(2.0, 2.0),
      SamplingOptions {
        logical_to_source: Affine::scale(0.5, 0.5),
        algorithm: ImageScalingAlgorithm::Pixelated,
      },
      BlendMode::Normal,
    );
    isolated.composite_subcanvas(subcanvas, BlendMode::Normal, 1.0);

    assert_eq!(
      direct.into_inner()?.into_raw(),
      isolated.into_inner()?.into_raw()
    );
    Ok(())
  }

  #[test]
  fn test_overlay_image_with_parent_mask() {
    use takumi_core::style::{Sides, SpacePair};

    let mut canvas = Canvas::new(Size {
      width: 10,
      height: 10,
    });

    let mut parent_mask = Mask::new(Size::new(10, 10)).unwrap();
    parent_mask.data_mut()[0..50].fill(255);
    canvas.push_mask(PlacedMask::covering(canvas.viewport(), parent_mask));

    let image_data = [0u8, 255, 0, 255].repeat(16);
    let image_pixmap = PixmapRef::from_bytes(&image_data, Size::new(4, 4)).unwrap();
    let paint_source = PaintSource::Pixmap(image_pixmap);

    let border = BorderProperties {
      radius: Sides([SpacePair::from_single(1.0); 4]),
      ..Default::default()
    };

    canvas.overlay_image(
      paint_source,
      border,
      Affine::translation(1.0, 1.0),
      ImageScalingAlgorithm::Pixelated,
      BlendMode::Normal,
    );

    canvas.pop_mask();

    let output = canvas.into_inner().unwrap();
    let pixel = output.get_pixel(2, 2);
    assert_eq!(pixel[1], 255);
    assert_eq!(pixel[3], 255);
  }
}
