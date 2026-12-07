//! Free blitters and the image/mask overlay dispatchers that paint onto a
//! [`DrawTarget`].

use crate::pixmap::{PixmapMut, PixmapRef};
use std::ops::Range;
use takumi_core::geometry::{CoverageMask, Point, Size};

use super::{
  DrawTarget, MASK_RUN, MaskSamplingOptions, MaskView, OverlayOptions, PaintSource,
  SamplingOptions, composite,
  composite::PixelSampler,
  gradient::try_overlay_gradient_tile,
  mask::{MaskRow, render_cached_mask, render_cached_mask_l1},
  paint_source::{RowScratch, RowSource, ScaledRows},
};
use crate::{
  BackgroundTile, Placement,
  blend::*,
  resources::image_buffer::{premultiplied_or_transparent, premultiply_pixel},
  simd,
  style::{Affine, BlendMode, ImageScalingAlgorithm},
};
#[cfg(feature = "rayon")]
use rayon::prelude::*;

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
  target: &mut DrawTarget,
  source: PaintSource<'_>,
  size: Size<u32>,
  offset: Point<f32>,
  sampling: SamplingOptions,
  mode: BlendMode,
) -> bool {
  if sampling.logical_to_source.is_identity()
    && size.width == source.width()
    && size.height == source.height()
  {
    return blit_paint_source_translation_inner(
      target.pixmap,
      source,
      offset,
      mode,
      target.combined_mask,
      target.clear_dst,
    );
  }

  let canvas_width = target.pixmap.width();
  let Some(bounds) = OverlayBounds::new(
    Size::new(canvas_width, target.pixmap.height()),
    offset,
    size,
  ) else {
    return false;
  };

  let pixels = target.pixmap.pixels_mut();
  let resolved = source.resolve();

  if let Some(rows) = ScaledRows::new(
    resolved,
    sampling.logical_to_source,
    sampling.algorithm,
    (bounds.x_min - bounds.offset_x) as f32 + 0.5,
    (bounds.x_max - bounds.x_min) as usize,
  ) {
    blit_rows_sync(
      pixels,
      canvas_width,
      bounds,
      mode,
      target.combined_mask,
      |src_y, _, scratch, row| {
        rows.fill_with_scratch(src_y as f32 + 0.5, scratch, row);
      },
    );

    return false;
  }

  PixelSampler {
    resolved,
    transform: sampling.logical_to_source,
    algorithm: sampling.algorithm,
    mode,
    combined_mask: target.combined_mask,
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
  false
}

/// Blends `bounds` row by row in parallel when large enough, giving each worker thread its own
/// [`RowScratch`] and row buffer.
fn blit_rows_sync(
  pixels: &mut [[u8; 4]],
  canvas_width: u32,
  bounds: OverlayBounds,
  mode: BlendMode,
  combined_mask: Option<MaskView<'_>>,
  fill: impl Fn(u32, Range<usize>, &mut RowScratch, &mut [[u8; 4]]) + Sync,
) {
  let row_len = (bounds.x_max - bounds.x_min).max(0) as usize;
  let height = (bounds.y_max - bounds.y_min).max(0) as usize;
  if row_len == 0 || height == 0 {
    return;
  }

  let blit_one =
    |dest_y: i32, dst_row: &mut [[u8; 4]], scratch: &mut RowScratch, row: &mut [[u8; 4]]| {
      let mask_row = combined_mask.map(|view| view.row(dest_y, bounds.x_min));
      if mask_row.is_some_and(|row| row.is_empty()) {
        return;
      }

      let trimmed = mask_row.map(|mask_row| mask_row.trimmed_covered(row.len()));
      let span = trimmed.map_or(0..row.len(), |(first, alphas)| first..first + alphas.len());
      if span.is_empty() {
        return;
      }

      fill((dest_y - bounds.offset_y) as u32, span, scratch, row);

      let dst = &mut dst_row[bounds.x_min as usize..bounds.x_min as usize + row.len()];
      let Some((first, alphas)) = trimmed else {
        blend_row(dst, row, mode);
        return;
      };
      blend_row_masked(
        &mut dst[first..first + alphas.len()],
        &row[first..first + alphas.len()],
        alphas,
        mode,
      );
    };

  let cw = canvas_width as usize;
  let y_start = bounds.y_min as usize;
  let y_end = bounds.y_max as usize;

  #[cfg(feature = "rayon")]
  if row_len * height >= 131_072 && height >= 16 {
    const BAND_ROWS: usize = 16;
    pixels[y_start * cw..y_end * cw]
      .par_chunks_mut(BAND_ROWS * cw)
      .enumerate()
      .for_each_init(
        || (RowScratch::default(), vec![[0u8; 4]; row_len]),
        |(scratch, row), (band, chunk)| {
          let band_y = bounds.y_min + (band * BAND_ROWS) as i32;
          for (dy, dst_row) in chunk.chunks_exact_mut(cw).enumerate() {
            blit_one(band_y + dy as i32, dst_row, scratch, row);
          }
        },
      );
    return;
  }

  let mut scratch = RowScratch::default();
  let mut row = vec![[0u8; 4]; row_len];
  for (dy, dst_row) in pixels[y_start * cw..y_end * cw]
    .chunks_exact_mut(cw)
    .enumerate()
  {
    blit_one(bounds.y_min + dy as i32, dst_row, &mut scratch, &mut row);
  }
}

/// Blends `bounds` row by row; `fill` produces each source-local row, premultiplied.
pub(super) fn blit_rows(
  pixels: &mut [[u8; 4]],
  canvas_width: u32,
  bounds: OverlayBounds,
  mode: BlendMode,
  combined_mask: Option<MaskView<'_>>,
  mut fill: impl FnMut(u32, Range<usize>, &mut [[u8; 4]]),
) {
  let mut row = vec![[0u8; 4]; (bounds.x_max - bounds.x_min).max(0) as usize];

  for dest_y in bounds.y_min..bounds.y_max {
    let mask_row = combined_mask.map(|view| view.row(dest_y, bounds.x_min));
    if mask_row.is_some_and(|row| row.is_empty()) {
      continue;
    }

    // Only pixels under a nonzero mask alpha read the row, so runs of zero at either end need no
    // fill.
    let trimmed = mask_row.map(|mask_row| mask_row.trimmed_covered(row.len()));
    let span = trimmed.map_or(0..row.len(), |(first, alphas)| first..first + alphas.len());
    if span.is_empty() {
      continue;
    }

    fill((dest_y - bounds.offset_y) as u32, span, &mut row);

    let dst_start = dest_y as usize * canvas_width as usize + bounds.x_min as usize;
    let dst = &mut pixels[dst_start..dst_start + row.len()];

    let Some((first, alphas)) = trimmed else {
      blend_row(dst, &row, mode);
      continue;
    };

    blend_row_masked(
      &mut dst[first..first + alphas.len()],
      &row[first..first + alphas.len()],
      alphas,
      mode,
    );
  }
}

/// `row` blended over `dst` in `mode` under `alphas`, a [`MASK_RUN`] at a time: clear runs skip,
/// contiguous opaque runs coalesce into a single unmasked `blend_row` call so wide interior spans
/// hit the 16-pixel SIMD fast path, and only partial runs scale by their alphas.
pub(crate) fn blend_row_masked(
  dst: &mut [[u8; 4]],
  row: &[[u8; 4]],
  alphas: &[u8],
  mode: BlendMode,
) {
  let (dst_runs, dst_tail) = dst.as_chunks_mut::<MASK_RUN>();
  let (row_runs, row_tail) = row.as_chunks::<MASK_RUN>();
  let (alpha_runs, alpha_tail) = alphas.as_chunks::<MASK_RUN>();

  let mut i = 0;
  let n = alpha_runs.len();
  while i < n {
    match u64::from_ne_bytes(alpha_runs[i]) {
      0 => {
        i += 1;
      }
      u64::MAX => {
        let start = i;
        i += 1;
        while i < n && u64::from_ne_bytes(alpha_runs[i]) == u64::MAX {
          i += 1;
        }
        blend_row(
          dst_runs[start..i].as_flattened_mut(),
          row_runs[start..i].as_flattened(),
          mode,
        );
      }
      _ => {
        blend_masked(&mut dst_runs[i], &row_runs[i], &alpha_runs[i], mode);
        i += 1;
      }
    }
  }
  if !dst_tail.is_empty() {
    blend_masked(dst_tail, row_tail, alpha_tail, mode);
  }
}

fn blend_masked(dst: &mut [[u8; 4]], row: &[[u8; 4]], alphas: &[u8], mode: BlendMode) {
  if mode == BlendMode::Normal {
    if let (Ok(dst_run), Ok(row_run), Ok(alpha_run)) = (
      <&mut [[u8; 4]; MASK_RUN]>::try_from(&mut *dst),
      <&[[u8; 4]; MASK_RUN]>::try_from(row),
      <&[u8; MASK_RUN]>::try_from(alphas),
    ) {
      simd::blend_masked_over_run(dst_run, row_run, alpha_run);
      return;
    }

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
  simd::composite_over_row(dst, &run[..dst.len()]);
}

/// Whether every pixel of `row` is opaque, which makes source-over of it a copy.
#[cfg(test)]
#[inline(always)]
fn is_opaque_row(row: &[[u8; 4]]) -> bool {
  row.iter().fold(u8::MAX, |all, pixel| all & pixel[3]) == u8::MAX
}

/// `row` over `dst` in `mode`, the row compositor's vectorized source-over in normal mode.
fn blend_row(dst: &mut [[u8; 4]], row: &[[u8; 4]], mode: BlendMode) {
  if mode == BlendMode::Normal {
    simd::composite_over_row(dst, row);
    return;
  }

  blend_premultiplied_row_slow(dst, row, mode);
}

pub(crate) fn blit_paint_source_translation(
  pixmap: &mut PixmapMut<'_>,
  source: PaintSource<'_>,
  offset: Point<f32>,
  mode: BlendMode,
  combined_mask: Option<MaskView<'_>>,
) {
  blit_paint_source_translation_inner(pixmap, source, offset, mode, combined_mask, false);
}

/// Like [`blit_paint_source_translation`], additionally knowing whether `pixmap` is currently all
/// zeroes (`clear_dst`) and returning whether the operation filled the entire pixmap opaquely.
pub(super) fn blit_paint_source_translation_inner(
  pixmap: &mut PixmapMut<'_>,
  source: PaintSource<'_>,
  offset: Point<f32>,
  mode: BlendMode,
  combined_mask: Option<MaskView<'_>>,
  clear_dst: bool,
) -> bool {
  if let Some(color) = source.premultiplied_constant() {
    return blit_solid_translation(
      pixmap,
      source.width(),
      source.height(),
      color,
      offset,
      mode,
      combined_mask,
    );
  }

  let canvas_width = pixmap.width();
  let canvas_height = pixmap.height();
  let Some(bounds) = OverlayBounds::new(
    Size::new(canvas_width, canvas_height),
    offset,
    Size::new(source.width(), source.height()),
  ) else {
    return false;
  };

  let pixels = pixmap.pixels_mut();
  let rows = source.rows(
    (bounds.x_min - bounds.offset_x) as u32,
    (bounds.x_max - bounds.x_min) as u32,
  );
  match rows {
    RowSource::Copy { source, x_start } if combined_mask.is_none() => {
      let source_pixels = source.pixels();
      let source_width = source.width() as usize;
      let copy_width = (bounds.x_max - bounds.x_min) as usize;
      #[cfg(feature = "rayon")]
      let height = (bounds.y_max - bounds.y_min).max(0) as usize;
      #[cfg(feature = "rayon")]
      let cw = canvas_width as usize;
      #[cfg(feature = "rayon")]
      let y_start = bounds.y_min as usize;
      #[cfg(feature = "rayon")]
      let y_end = bounds.y_max as usize;

      if mode == BlendMode::Normal {
        let composite_row: fn(&mut [[u8; 4]], &[[u8; 4]]) = if clear_dst {
          simd::composite_over_clear_row
        } else {
          simd::composite_over_row
        };

        #[cfg(feature = "rayon")]
        if copy_width * height >= 1_048_576 && height >= 32 {
          const BAND_ROWS: usize = 32;
          pixels[y_start * cw..y_end * cw]
            .par_chunks_mut(BAND_ROWS * cw)
            .enumerate()
            .for_each(|(band, chunk)| {
              let band_y = bounds.y_min + (band * BAND_ROWS) as i32;
              for (dy, dst_row) in chunk.chunks_exact_mut(cw).enumerate() {
                let dest_y = band_y + dy as i32;
                let src_start =
                  (dest_y - bounds.offset_y) as usize * source_width + x_start as usize;
                composite_row(
                  &mut dst_row[bounds.x_min as usize..bounds.x_min as usize + copy_width],
                  &source_pixels[src_start..src_start + copy_width],
                );
              }
            });
          return false;
        }

        for dest_y in bounds.y_min..bounds.y_max {
          let src_start = (dest_y - bounds.offset_y) as usize * source_width + x_start as usize;
          let dst_start = (dest_y as u32 * canvas_width + bounds.x_min as u32) as usize;
          composite_row(
            &mut pixels[dst_start..dst_start + copy_width],
            &source_pixels[src_start..src_start + copy_width],
          );
        }
      } else {
        for dest_y in bounds.y_min..bounds.y_max {
          let src_start = (dest_y - bounds.offset_y) as usize * source_width + x_start as usize;
          let dst_start = (dest_y as u32 * canvas_width + bounds.x_min as u32) as usize;
          blend_premultiplied_row_slow(
            &mut pixels[dst_start..dst_start + copy_width],
            &source_pixels[src_start..src_start + copy_width],
            mode,
          );
        }
      }
    }
    RowSource::Copy { source, x_start } => {
      let source_pixels = source.pixels();
      let source_width = source.width() as usize;
      let copy_width = (bounds.x_max - bounds.x_min) as usize;
      let Some(mask_view) = combined_mask else {
        return false;
      };
      for dest_y in bounds.y_min..bounds.y_max {
        let mask_row = mask_view.row(dest_y, bounds.x_min);
        if mask_row.is_empty() {
          continue;
        }
        let (first, alphas) = mask_row.covered(copy_width);
        let src_start =
          (dest_y - bounds.offset_y) as usize * source_width + x_start as usize + first;
        let dst_start = (dest_y as u32 * canvas_width + bounds.x_min as u32) as usize + first;
        blend_row_masked(
          &mut pixels[dst_start..dst_start + alphas.len()],
          &source_pixels[src_start..src_start + alphas.len()],
          alphas,
          mode,
        );
      }
    }
    rows => blit_rows_sync(
      pixels,
      canvas_width,
      bounds,
      mode,
      combined_mask,
      |src_y, _, scratch, row| rows.fill_with_scratch(src_y, scratch, row),
    ),
  }
  false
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
  #[cfg(feature = "rayon")]
  let height = (bounds.y_max - bounds.y_min) as usize;
  let alpha = unorm_to_byte(opacity);
  let x_min = bounds.x_min as usize;
  let src_x = (bounds.x_min - bounds.offset_x) as usize;
  let dst_slice =
    &mut pixels[bounds.y_min as usize * canvas_width..bounds.y_max as usize * canvas_width];

  #[cfg(feature = "rayon")]
  if width * height >= 262_144 {
    const BAND_ROWS: usize = 32;
    dst_slice
      .par_chunks_mut(BAND_ROWS * canvas_width)
      .enumerate()
      .for_each(|(band, band_pixels)| {
        let band_y0 = bounds.y_min + (band * BAND_ROWS) as i32;
        for (row_offset, dst_row) in band_pixels.chunks_exact_mut(canvas_width).enumerate() {
          let dest_y = band_y0 + row_offset as i32;
          let source_start = (dest_y - bounds.offset_y) as usize * source_width + src_x;
          simd::composite_scaled_over_row(
            &mut dst_row[x_min..x_min + width],
            &source_pixels[source_start..source_start + width],
            alpha,
          );
        }
      });
    return;
  }

  for (row_offset, dst_row) in dst_slice.chunks_exact_mut(canvas_width).enumerate() {
    let dest_y = bounds.y_min + row_offset as i32;
    let source_start = (dest_y - bounds.offset_y) as usize * source_width + src_x;
    simd::composite_scaled_over_row(
      &mut dst_row[x_min..x_min + width],
      &source_pixels[source_start..source_start + width],
      alpha,
    );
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
) -> bool {
  if color[3] == 0 {
    return false;
  }

  let canvas_width = pixmap.width();
  let canvas_height = pixmap.height();
  let Some(bounds) = OverlayBounds::new(
    Size::new(canvas_width, canvas_height),
    offset,
    Size::new(source_width, source_height),
  ) else {
    return false;
  };

  let pixels = pixmap.pixels_mut();

  if mode == BlendMode::Normal && combined_mask.is_none() {
    let covers_all = bounds.x_min == 0
      && bounds.y_min == 0
      && bounds.x_max == canvas_width as i32
      && bounds.y_max == canvas_height as i32;
    if color[3] == u8::MAX {
      if covers_all {
        pixels.fill(color);
        return true;
      }
      for dest_y in bounds.y_min..bounds.y_max {
        let row_start = dest_y as usize * canvas_width as usize;
        pixels[row_start + bounds.x_min as usize..row_start + bounds.x_max as usize].fill(color);
      }
    } else {
      let premul = premultiplied_or_transparent(color);
      for dest_y in bounds.y_min..bounds.y_max {
        let row_start = dest_y as usize * canvas_width as usize;
        let row = &mut pixels[row_start + bounds.x_min as usize..row_start + bounds.x_max as usize];
        simd::blend_repeated_premultiplied(row, premul);
      }
    }
    return false;
  }

  blit_rows(
    pixels,
    canvas_width,
    bounds,
    mode,
    combined_mask,
    |_, span, row| row[span].fill(color),
  );
  false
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
    if blit_paint_source_translation_inner(
      target.pixmap,
      image,
      offset,
      options.mode,
      target.combined_mask,
      target.clear_dst,
    ) {
      target.became_opaque = true;
    }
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

  let viewport = target.viewport();
  let CoverageMask {
    alpha: mask,
    placement,
  } = if let Some(mask_l1) = target.mask_l1.as_deref_mut() {
    render_cached_mask_l1(
      target.glyphs,
      mask_l1,
      &paths,
      size.map(|v| v as f32),
      options.transform,
      crate::style::FillRule::NonZero,
      viewport,
    )
  } else {
    render_cached_mask(
      target.glyphs,
      &paths,
      size.map(|v| v as f32),
      options.transform,
      viewport,
    )
  };
  if let Some(color) = source.premultiplied_constant() {
    composite::constant(
      target.pixmap,
      &mask,
      placement,
      color,
      options.mode,
      target.combined_mask,
    );
    return;
  }

  if let PaintSource::BackgroundTile(
    tile @ (BackgroundTile::Linear(_) | BackgroundTile::Radial(_) | BackgroundTile::Conic(_)),
  ) = source
    && logical_to_source.is_identity()
    && options.transform.only_translation()
    && options.transform.x.fract() == 0.0
    && options.transform.y.fract() == 0.0
    && options.mode == BlendMode::Normal
    && placement.width > 0
    && placement.height > 0
  {
    let combined_owned;
    let effective_mask = if let Some(clip) = target.combined_mask {
      let w = placement.width as usize;
      let h = placement.height as usize;
      let mut intersected = vec![0u8; w * h];
      for y in 0..h {
        let clip_row = clip.row(placement.top + y as i32, placement.left);
        if clip_row.is_empty() {
          continue;
        }
        let dst_row = &mut intersected[y * w..(y + 1) * w];
        clip_row.write_alphas(0, dst_row);
        simd::intersect_bytes(dst_row, &mask[y * w..(y + 1) * w]);
      }
      combined_owned = intersected;
      MaskView {
        data: &combined_owned,
        size: Size::new(placement.width, placement.height),
        origin: Point {
          x: placement.left,
          y: placement.top,
        },
        canvas_origin: Point { x: 0, y: 0 },
      }
    } else {
      MaskView {
        data: &mask,
        size: Size::new(placement.width, placement.height),
        origin: Point {
          x: placement.left,
          y: placement.top,
        },
        canvas_origin: Point { x: 0, y: 0 },
      }
    };

    if try_overlay_gradient_tile(
      target.pixmap,
      tile,
      Point {
        x: options.transform.x,
        y: options.transform.y,
      },
      options.mode,
      Some(effective_mask),
    ) {
      return;
    }
  }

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
    if blit_sampled_paint_source_translation(target, source, size, offset, sampling, options.mode) {
      target.became_opaque = true;
    }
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
    BorderProperties, Canvas, PaintSource, PlacedMask, Result,
    canvas::noise,
    resources::image_buffer::{ImageBuffer, composite_premultiplied_over_row},
    style::ImageScalingAlgorithm,
  };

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
      data: clip.data(),
      size: Size::new(clip.width(), clip.height()),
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
    let fill = |y: u32, _: Range<usize>, row: &mut [[u8; 4]]| {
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
        fill,
      );
      for dest_y in bounds.y_min..bounds.y_max {
        let mut row = vec![[0; 4]; (bounds.x_max - bounds.x_min) as usize];

        let len = row.len();

        fill((dest_y - bounds.offset_y) as u32, 0..len, &mut row);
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
