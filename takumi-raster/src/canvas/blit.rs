//! Free blitters and the image/mask overlay dispatchers that paint onto a
//! [`DrawTarget`].

#[cfg(feature = "rayon")]
use rayon::prelude::*;

use crate::pixmap::{Pixmap, PixmapMut, PixmapRef};
use std::ops::Range;
use takumi_core::geometry::{Point, Size};

use super::{
  CanvasViewport, DrawTarget, Fill, MASK_RUN, MaskView, Paint, PaintSource, SamplingOptions,
  mask::render_cached_mask, whole_pixel_translation,
};
use crate::{
  BorderProperties, Placement,
  blend::*,
  int_rect::IntRect,
  resources::image_buffer::composite_premultiplied_over_row,
  source_over::{composite_premultiplied_over_run, scale_premultiplied_pixel},
  style::{Affine, BlendMode},
};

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

/// How a row of premultiplied source pixels blends over the destination's bytes.
pub(crate) trait RowBlend {
  type Pixel: Copy + Default;

  /// `row` over `dst`.
  fn blend_row(&self, dst: &mut [[u8; 4]], row: &[Self::Pixel]);

  /// `row` over `dst` under the coverage `alphas`.
  fn blend_row_masked(&self, dst: &mut [[u8; 4]], row: &[Self::Pixel], alphas: &[u8]);
}

/// Byte sources, blended as Skia's `lowp` pipeline does in this mode.
impl RowBlend for BlendMode {
  type Pixel = [u8; 4];

  #[optimize(speed)]
  fn blend_row(&self, dst: &mut [[u8; 4]], row: &[[u8; 4]]) {
    blend_row(dst, row, *self);
  }

  fn blend_row_masked(&self, dst: &mut [[u8; 4]], row: &[[u8; 4]], alphas: &[u8]) {
    blend_row_masked(dst, row, alphas, *self);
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

  #[optimize(speed)]
  fn blend_row(&self, dst: &mut [[u8; 4]], row: &[[f32; 4]]) {
    if self.mode == BlendMode::Normal {
      for (dst, &src) in dst.iter_mut().zip(row) {
        *dst = srcover_highp(*dst, src, self.dithered);
      }
      return;
    }

    for (dst, &src) in dst.iter_mut().zip(row) {
      blend_highp_pixel(dst, src, u8::MAX, self.mode, self.dithered);
    }
  }

  fn blend_row_masked(&self, dst: &mut [[u8; 4]], row: &[[f32; 4]], alphas: &[u8]) {
    for ((dst, &src), &alpha) in dst.iter_mut().zip(row).zip(alphas) {
      blend_highp_pixel(dst, src, alpha, self.mode, self.dithered);
    }
  }
}

/// Excludes clear runs on either edge without scanning interior pixels.
pub(super) fn active_span(alphas: &[u8]) -> Range<usize> {
  let (runs, tail) = alphas.as_chunks::<MASK_RUN>();
  let is_clear = |run: &&[u8; MASK_RUN]| u64::from_ne_bytes(**run) == 0;
  let leading = runs.iter().take_while(is_clear).count();
  let end = if tail.iter().any(|&alpha| alpha != 0) {
    alphas.len()
  } else {
    (runs.len() - runs[leading..].iter().rev().take_while(is_clear).count()) * MASK_RUN
  };

  leading * MASK_RUN..end
}

/// `row` blended over `dst` in `mode` under `alphas`, a [`MASK_RUN`] at a time: a clear run
/// skips, an opaque run blends unscaled, and only the rest scale by their alphas.
#[optimize(speed)]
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
      u64::MAX if mode == BlendMode::Normal => blend_run(dst, row),
      u64::MAX => blend_row(dst, row, mode),
      _ => blend_masked(dst, row, alphas, mode),
    }
  }
  blend_masked(dst_tail, row_tail, alpha_tail, mode);
}

#[optimize(speed)]
fn blend_masked(dst: &mut [[u8; 4]], row: &[[u8; 4]], alphas: &[u8], mode: BlendMode) {
  if mode == BlendMode::Normal {
    composite_premultiplied_over_run(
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
      blend_premultiplied_pixel_covered(dst, src, alpha, mode);
    }
  }
}

/// Every alpha bit set in the run and every bit set in at least one pixel.
#[inline(always)]
fn alpha_bits(row: &[[u8; 4]]) -> (u8, u8) {
  // Folding whole words keeps the alpha in the high byte and lets LLVM vectorize both reductions.
  let (all, any) = row.iter().fold((u32::MAX, 0), |(all, any), &pixel| {
    let word = u32::from_le_bytes(pixel);

    (all & word, any | word)
  });

  ((all >> 24) as u8, (any >> 24) as u8)
}

#[inline(always)]
fn blend_run(dst: &mut [[u8; 4]], row: &[[u8; 4]]) {
  match alpha_bits(row) {
    (_, 0) => {}
    (u8::MAX, _) => dst.copy_from_slice(row),
    _ => composite_premultiplied_over_row(dst, row),
  }
}

/// `row` over `dst` in `mode`, the row compositor's vectorized source-over in normal mode.
#[optimize(speed)]
fn blend_row(dst: &mut [[u8; 4]], row: &[[u8; 4]], mode: BlendMode) {
  if mode == BlendMode::Normal {
    for (dst, row) in dst.chunks_mut(64).zip(row.chunks(64)) {
      blend_run(dst, row);
    }
    return;
  }

  if mode == BlendMode::Screen {
    screen_row(dst, row);
    return;
  }

  for (dst, &src) in dst.iter_mut().zip(row) {
    blend_premultiplied_pixel(dst, src, mode);
  }
}

impl PaintSource<'_> {
  pub(crate) fn blit(
    self,
    target: &mut PixmapMut<'_>,
    offset: Point<i32>,
    mode: BlendMode,
    clip: Option<MaskView<'_>>,
    part: Option<IntRect>,
  ) {
    let size = self.size();
    Fill {
      placement: Placement {
        left: offset.x,
        top: offset.y,
        width: size.width,
        height: size.height,
      },
      coverage: None,
      clip,
      mode,
    }
    .paint(
      target,
      Paint::Tile(self, part.filter(|area| area.size() != size)),
    );
  }
}

/// Composites `src` with its top left at `offset` in `mode`, scaled by `alpha` and through `clip`.
pub(crate) fn composite_pixmap(
  pixmap: &mut PixmapMut<'_>,
  src: PixmapRef<'_>,
  offset: Point<i32>,
  mode: BlendMode,
  alpha: u8,
  clip: Option<MaskView<'_>>,
) {
  if alpha == 0 && matches!(mode, BlendMode::Normal | BlendMode::PlusLighter) {
    return;
  }

  let placement = Placement {
    left: offset.x,
    top: offset.y,
    width: src.width(),
    height: src.height(),
  };

  #[cfg(feature = "rayon")]
  if let Some(bounds) = placement.clamp_to(pixmap.size())
    && (bounds.width as usize).saturating_mul(bounds.height as usize) >= 65_536
    && rayon::current_num_threads() > 1
  {
    composite_pixmap_parallel(pixmap, src, offset, bounds, mode, alpha, clip);
    return;
  }

  Fill {
    placement,
    coverage: None,
    clip,
    mode,
  }
  .paint(pixmap, Paint::Layer(src, alpha));
}

#[cfg(feature = "rayon")]
#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn composite_pixmap_parallel(
  pixmap: &mut PixmapMut<'_>,
  src: PixmapRef<'_>,
  offset: Point<i32>,
  bounds: Placement,
  mode: BlendMode,
  alpha: u8,
  clip: Option<MaskView<'_>>,
) {
  const BAND_ROWS: usize = 64;
  let dst_stride = pixmap.width() as usize;
  let src_stride = src.width() as usize;
  let src_pixels = src.pixels();
  let width = bounds.width as usize;
  let dx = (bounds.left - offset.x) as usize;
  let dy = (bounds.top - offset.y) as usize;
  let dst_slice = &mut pixmap.pixels_mut()
    [bounds.top as usize * dst_stride..bounds.bottom() as usize * dst_stride];

  dst_slice
    .par_chunks_mut(BAND_ROWS * dst_stride)
    .enumerate()
    .for_each(|(band, rows)| {
      let row_base = band * BAND_ROWS;
      let mut scaled = [[0u8; 4]; 64];
      for (i, dst_full_row) in rows.chunks_exact_mut(dst_stride).enumerate() {
        let row_idx = row_base + i;
        let y = bounds.top + row_idx as i32;
        let (col_off, len, clip_alphas) = match clip {
          None => (0, width, None),
          Some(view) => {
            let (first, alphas) = view.covered(y, bounds.left, width);
            if alphas.is_empty() {
              continue;
            }
            (first, alphas.len(), Some(alphas))
          }
        };
        let dst = &mut dst_full_row[bounds.left as usize + col_off..][..len];
        let src_row = &src_pixels[(dy + row_idx) * src_stride + dx + col_off..][..len];

        if alpha == u8::MAX {
          match clip_alphas {
            None => blend_row(dst, src_row, mode),
            Some(alphas) => blend_row_masked(dst, src_row, alphas, mode),
          }
          continue;
        }

        for (idx, (dst_chunk, src_chunk)) in dst.chunks_mut(64).zip(src_row.chunks(64)).enumerate()
        {
          if mode == BlendMode::Normal && alpha_bits(src_chunk).1 == 0 {
            continue;
          }
          let chunk = &mut scaled[..src_chunk.len()];
          for (out, &pixel) in chunk.iter_mut().zip(src_chunk) {
            *out = scale_premultiplied_pixel(pixel, alpha);
          }
          match clip_alphas {
            None => blend_row(dst_chunk, chunk, mode),
            Some(alphas) => {
              blend_row_masked(dst_chunk, chunk, &alphas[idx * 64..][..chunk.len()], mode)
            }
          }
        }
      }
    });
}

/// Composites `layer` with its top left at `offset` in `mode`, at `opacity` and through `clip`, as
/// Skia's `restore` draws a layer: `scale_1_float`, then the blend under the clip's coverage.
pub(crate) fn composite_layer(
  pixmap: &mut PixmapMut<'_>,
  layer: &Pixmap,
  offset: Point<i32>,
  mode: BlendMode,
  opacity: f32,
  clip: Option<MaskView<'_>>,
) {
  composite_pixmap(
    pixmap,
    layer.as_ref(),
    offset,
    mode,
    unorm_to_byte(opacity),
    clip,
  );
}

impl DrawTarget<'_> {
  pub(crate) fn overlay(
    mut self,
    source: PaintSource<'_>,
    size: Size<u32>,
    border: BorderProperties,
    transform: Affine,
    mut sampling: SamplingOptions,
    mode: BlendMode,
  ) {
    let mask;
    let (placement, coverage, paint) = if border.is_zero()
      && let Some(at) = whole_pixel_translation(transform)
    {
      let placement = Placement {
        left: at.x as i32,
        top: at.y as i32,
        width: size.width,
        height: size.height,
      };
      if sampling.logical_to_source.is_identity() && size == source.size() {
        return source.blit(
          &mut self.pixmap,
          Point::new(placement.left, placement.top),
          mode,
          self.clip,
          None,
        );
      }
      (placement, None, Paint::Image(source, sampling))
    } else {
      let Some(inverse) = transform.skia_invert() else {
        return;
      };
      let mut path = Vec::new();
      let size = size.map(|v| v as f32);
      border.append_mask_commands(&mut path, size, Point::ZERO);
      mask = render_cached_mask(
        self.glyphs,
        &path,
        size,
        transform,
        CanvasViewport::local(self.pixmap.size()),
      );
      sampling.logical_to_source *= inverse;
      (
        mask.placement,
        Some(mask.alpha.as_slice()),
        Paint::Image(source, sampling),
      )
    };
    Fill {
      placement,
      coverage,
      clip: self.clip,
      mode,
    }
    .paint(&mut self.pixmap, paint);
  }
}

#[cfg(test)]
mod tests;
