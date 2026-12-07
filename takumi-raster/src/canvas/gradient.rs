//! Gradient tile overlay fast paths and their reference-parity tests.

use std::f32::consts::TAU;

use crate::pixmap::PixmapMut;
#[cfg(feature = "rayon")]
use rayon::prelude::*;
use takumi_core::{
  geometry::{Point, Size},
  paint::{
    ConicGradientTile, GradientOverlayTile, LinearGradientFastPathKind, LinearGradientTile,
    RadialGradientTile,
  },
};

use super::{
  MaskView,
  blit::{OverlayBounds, blend_row_masked, blit_rows},
};

use crate::{BackgroundTile, blend::*, simd, style::BlendMode};

/// Pixel count above which compute-heavy (radial/conic) gradient overlays fan out across rayon.
#[cfg(feature = "rayon")]
const PARALLEL_GRADIENT_PIXELS: usize = 131_072;

/// Pixel count above which oblique linear gradient overlays fan out across rayon.
#[cfg(feature = "rayon")]
const PARALLEL_LINEAR_GRADIENT_PIXELS: usize = 262_144;

/// Rows per rayon band for gradient overlays.
#[cfg(feature = "rayon")]
const GRADIENT_BAND_ROWS: usize = 32;

/// Whether `tile` at `offset` is a fully-opaque gradient that covers the whole `canvas` with no
/// transparent stops.
pub(super) fn gradient_covers_canvas_opaquely(
  tile: &BackgroundTile,
  offset: Point<f32>,
  canvas: Size<u32>,
) -> bool {
  let (fully_opaque, tile_size) = match tile {
    BackgroundTile::Linear(g) => (
      g.fully_opaque && !g.lut.colors().is_empty(),
      Size::new(g.width(), g.height()),
    ),
    BackgroundTile::Radial(g) => (
      g.fully_opaque && !g.lut.colors().is_empty(),
      Size::new(g.width(), g.height()),
    ),
    BackgroundTile::Conic(g) => (
      g.fully_opaque && !g.lut.colors().is_empty(),
      Size::new(g.width(), g.height()),
    ),
    _ => return false,
  };
  if !fully_opaque {
    return false;
  }

  OverlayBounds::new(canvas, offset, tile_size).is_some_and(|b| {
    b.x_min == 0
      && b.y_min == 0
      && b.x_max == canvas.width as i32
      && b.y_max == canvas.height as i32
  })
}

/// Overlays a gradient-shaped [`BackgroundTile`] at a plain translation, reporting whether the tile
/// was one. Non-gradient tiles are left for the caller's generic overlay path.
pub(crate) fn try_overlay_gradient_tile(
  pixmap: &mut PixmapMut<'_>,
  tile: &BackgroundTile,
  offset: Point<f32>,
  mode: BlendMode,
  combined_mask: Option<MaskView<'_>>,
) -> bool {
  match tile {
    BackgroundTile::Linear(gradient) => {
      overlay_linear_gradient_tile(pixmap, gradient, offset, mode, combined_mask)
    }
    BackgroundTile::Radial(gradient) => {
      overlay_radial_gradient_tile(pixmap, gradient, offset, mode, combined_mask)
    }
    BackgroundTile::Conic(gradient) => {
      overlay_conic_gradient_tile(pixmap, gradient, offset, mode, combined_mask)
    }
    _ => return false,
  }

  true
}

/// [`GradientOverlayTile`] without its row state, so one overlay serves every gradient.
trait GradientRows {
  fn tile_size(&self) -> Size<u32>;
  fn fill_tile_row(&self, x_start: u32, y: u32, out: &mut [[u8; 4]]);
  fn overlay_tile(
    &self,
    pixels: &mut [[u8; 4]],
    bottom_width: u32,
    bottom_height: u32,
    offset: Point<f32>,
  );
}

impl<T: GradientOverlayTile> GradientRows for T {
  fn tile_size(&self) -> Size<u32> {
    Size::new(self.width(), self.height())
  }

  fn fill_tile_row(&self, x_start: u32, y: u32, out: &mut [[u8; 4]]) {
    self.fill_row(x_start, y, out);
  }

  fn overlay_tile(
    &self,
    pixels: &mut [[u8; 4]],
    bottom_width: u32,
    bottom_height: u32,
    offset: Point<f32>,
  ) {
    self.overlay_unconstrained(pixels, bottom_width, bottom_height, offset);
  }
}

fn overlay_gradient_tile(
  pixmap: &mut PixmapMut<'_>,
  gradient: &dyn GradientRows,
  offset: Point<f32>,
  mode: BlendMode,
  combined_mask: Option<MaskView<'_>>,
) {
  let bottom_width = pixmap.width();
  let bottom_height = pixmap.height();

  if mode == BlendMode::Normal && combined_mask.is_none() {
    gradient.overlay_tile(pixmap.pixels_mut(), bottom_width, bottom_height, offset);
    return;
  }

  let Some(bounds) = OverlayBounds::new(
    Size::new(bottom_width, bottom_height),
    offset,
    gradient.tile_size(),
  ) else {
    return;
  };

  let pixels = pixmap.pixels_mut();
  let x_start = (bounds.x_min - bounds.offset_x) as u32;
  blit_rows(
    pixels,
    bottom_width,
    bounds,
    mode,
    combined_mask,
    |y, span, row| gradient.fill_tile_row(x_start + span.start as u32, y, &mut row[span]),
  );
}

fn try_overlay_linear_gradient_tile_fast_normal_unconstrained(
  pixels: &mut [[u8; 4]],
  bottom_width: u32,
  bottom_height: u32,
  gradient: &LinearGradientTile,
  offset: Point<f32>,
) -> bool {
  let Some(bounds) = OverlayBounds::new(
    Size::new(bottom_width, bottom_height),
    offset,
    Size::new(gradient.width(), gradient.height()),
  ) else {
    return true;
  };

  let Some(fast_path) = gradient.fast_path() else {
    return overlay_linear_gradient_row_lanes(pixels, bottom_width, bounds, gradient);
  };

  let row_stride = bottom_width as usize;
  let row_count = (bounds.y_max - bounds.y_min) as usize;
  let segment_pixel_count = (bounds.x_max - bounds.x_min) as usize;
  let dest_start = bounds.x_min as usize;
  let dest_end = dest_start + segment_pixel_count;
  let rows = &mut pixels[bounds.y_min as usize * row_stride..bounds.y_max as usize * row_stride];

  match fast_path.kind {
    LinearGradientFastPathKind::Horizontal => {
      let src_x_start = (bounds.x_min - bounds.offset_x) as usize;
      let src_x_end = src_x_start + segment_pixel_count;
      let src_y_start = (bounds.y_min - bounds.offset_y) as usize;
      let width = gradient.width() as usize;
      let variant = |src_y: usize| {
        if fast_path.dithered {
          &fast_path.axis_samples[(src_y & 7) * width..][src_x_start..src_x_end]
        } else {
          &fast_path.axis_samples[src_x_start..src_x_end]
        }
      };

      if fast_path.fully_opaque {
        for (row_offset, row) in rows.chunks_mut(row_stride).enumerate() {
          row[dest_start..dest_end].copy_from_slice(variant(src_y_start + row_offset));
        }
      } else {
        for (row_offset, row) in rows.chunks_mut(row_stride).enumerate() {
          composite_premultiplied_over_span(
            &mut row[dest_start..dest_end],
            variant(src_y_start + row_offset),
          );
        }
      }
    }
    LinearGradientFastPathKind::Vertical => {
      let src_y_start = (bounds.y_min - bounds.offset_y) as usize;
      let src_x_start = (bounds.x_min - bounds.offset_x) as usize;

      if fast_path.dithered {
        for (row_offset, row) in rows.chunks_mut(row_stride).enumerate() {
          let src_y = src_y_start + row_offset;
          let pattern = &fast_path.axis_samples[src_y * 8..src_y * 8 + 8];
          let phase = src_x_start & 7;
          let rotated: [[u8; 4]; 8] = std::array::from_fn(|k| pattern[(phase + k) & 7]);
          let row_segment = &mut row[dest_start..dest_end];
          let (chunks, tail) = row_segment.as_chunks_mut::<8>();

          if fast_path.fully_opaque {
            for chunk in chunks {
              *chunk = rotated;
            }
            tail.copy_from_slice(&rotated[..tail.len()]);
          } else {
            for chunk in chunks {
              simd::composite_over_row(chunk, &rotated);
            }
            simd::composite_over_row(tail, &rotated[..tail.len()]);
          }
        }
      } else {
        let src_pixels = &fast_path.axis_samples[src_y_start..src_y_start + row_count];

        for (row_offset, row) in rows.chunks_mut(row_stride).enumerate() {
          let row_segment = &mut row[dest_start..dest_end];
          let pixel = src_pixels[row_offset];
          if fast_path.fully_opaque {
            row_segment.fill(pixel);
          } else {
            blend_repeated_premultiplied_pixel(row_segment, pixel);
          }
        }
      }
    }
  }

  true
}

const ROW_LANES: usize = 4;

/// Four rows at a time, each keeping the generic path's per-pixel projection recurrence.
fn overlay_linear_gradient_row_lanes(
  pixels: &mut [[u8; 4]],
  bottom_width: u32,
  bounds: OverlayBounds,
  gradient: &LinearGradientTile,
) -> bool {
  if gradient.repeating || gradient.lut.dither_active() {
    return false;
  }

  let lut = gradient.lut.colors();
  if lut.is_empty() {
    return true;
  }

  let row_pixels = bottom_width as usize;
  #[cfg(feature = "rayon")]
  let (x_min, x_max) = (bounds.x_min as usize, bounds.x_max as usize);
  let total_rows = (bounds.y_max - bounds.y_min) as usize;
  #[cfg(feature = "rayon")]
  let span = x_max - x_min;
  let rows_slice =
    &mut pixels[bounds.y_min as usize * row_pixels..bounds.y_max as usize * row_pixels];

  #[cfg(feature = "rayon")]
  if total_rows * span >= PARALLEL_LINEAR_GRADIENT_PIXELS && total_rows >= ROW_LANES * 2 {
    const BAND_ROWS: usize = GRADIENT_BAND_ROWS;
    rows_slice
      .par_chunks_mut(BAND_ROWS * row_pixels)
      .enumerate()
      .for_each(|(band, band_pixels)| {
        let y_start = bounds.y_min + (band * BAND_ROWS) as i32;
        let band_rows = band_pixels.len() / row_pixels;
        fill_linear_gradient_band(
          band_pixels,
          row_pixels,
          y_start,
          band_rows,
          bounds,
          gradient,
          lut,
        );
      });
    return true;
  }

  fill_linear_gradient_band(
    rows_slice,
    row_pixels,
    bounds.y_min,
    total_rows,
    bounds,
    gradient,
    lut,
  );
  true
}

fn fill_linear_gradient_band(
  band_pixels: &mut [[u8; 4]],
  row_pixels: usize,
  y_start: i32,
  row_count: usize,
  bounds: OverlayBounds,
  gradient: &LinearGradientTile,
  lut: &[[u8; 4]],
) {
  let max_index = (lut.len() - 1) as u32;
  let src_x_start = (bounds.x_min - bounds.offset_x) as f32 + 0.5;
  let row_projection = |dest_y: i32| {
    let src_y = (dest_y - bounds.offset_y) as f32 + 0.5;
    src_x_start * gradient.dir_x + src_y * gradient.dir_y + gradient.projection_bias
  };
  let (x_min, x_max) = (bounds.x_min as usize, bounds.x_max as usize);
  let mut row_idx = 0usize;

  if gradient.fully_opaque {
    while row_idx + ROW_LANES <= row_count {
      let dest_y = y_start + row_idx as i32;
      let band = &mut band_pixels[row_idx * row_pixels..(row_idx + ROW_LANES) * row_pixels];
      let (r0, rest) = band.split_at_mut(row_pixels);
      let (r1, rest) = rest.split_at_mut(row_pixels);
      let (r2, r3) = rest.split_at_mut(row_pixels);
      let projections: [f32; ROW_LANES] =
        std::array::from_fn(|lane| row_projection(dest_y + lane as i32));

      #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
      {
        // SAFETY: NEON is baseline on aarch64 and every index is clamped to `<= max_index < lut.len()`.
        unsafe {
          use std::arch::aarch64::*;
          let mut vproj = vld1q_f32(projections.as_ptr());
          let vdx = vdupq_n_f32(gradient.dir_x);
          let vzero = vdupq_n_f32(0.0);
          let vaxis = vdupq_n_f32(gradient.axis_length);
          let vscale = vdupq_n_f32(gradient.position_to_lut_scale);
          let vmax = vdupq_n_u32(max_index);

          for (((p0, p1), p2), p3) in r0[x_min..x_max]
            .iter_mut()
            .zip(&mut r1[x_min..x_max])
            .zip(&mut r2[x_min..x_max])
            .zip(&mut r3[x_min..x_max])
          {
            let pos = vminq_f32(vmaxq_f32(vproj, vzero), vaxis);
            let idx = vminq_u32(vcvtq_u32_f32(vrndaq_f32(vmulq_f32(pos, vscale))), vmax);
            *p0 = lut[vgetq_lane_u32::<0>(idx) as usize];
            *p1 = lut[vgetq_lane_u32::<1>(idx) as usize];
            *p2 = lut[vgetq_lane_u32::<2>(idx) as usize];
            *p3 = lut[vgetq_lane_u32::<3>(idx) as usize];
            vproj = vaddq_f32(vproj, vdx);
          }
        }
      }

      #[cfg(not(all(target_arch = "aarch64", target_endian = "little")))]
      {
        let mut projections = projections;
        for (((p0, p1), p2), p3) in r0[x_min..x_max]
          .iter_mut()
          .zip(&mut r1[x_min..x_max])
          .zip(&mut r2[x_min..x_max])
          .zip(&mut r3[x_min..x_max])
        {
          let [i0, i1, i2, i3] = simd::linear_lut_indices(
            projections,
            gradient.axis_length,
            gradient.position_to_lut_scale,
            max_index,
          );
          *p0 = lut[i0 as usize];
          *p1 = lut[i1 as usize];
          *p2 = lut[i2 as usize];
          *p3 = lut[i3 as usize];
          for projection in &mut projections {
            *projection += gradient.dir_x;
          }
        }
      }
      row_idx += ROW_LANES;
    }

    for r in row_idx..row_count {
      let dest_y = y_start + r as i32;
      let row = &mut band_pixels[r * row_pixels + x_min..r * row_pixels + x_max];
      let mut projection = row_projection(dest_y);
      for pixel in row {
        let index = simd::scalar::lut_index(
          projection,
          gradient.axis_length,
          gradient.position_to_lut_scale,
          max_index,
        );
        *pixel = lut[index as usize];
        projection += gradient.dir_x;
      }
    }
    return;
  }

  // Translucent oblique: sample 16 columns at a time per 4-row band, then SIMD composite each row.
  const CHUNK: usize = 16;
  while row_idx + ROW_LANES <= row_count {
    let dest_y = y_start + row_idx as i32;
    let band = &mut band_pixels[row_idx * row_pixels..(row_idx + ROW_LANES) * row_pixels];
    let (r0, rest) = band.split_at_mut(row_pixels);
    let (r1, rest) = rest.split_at_mut(row_pixels);
    let (r2, r3) = rest.split_at_mut(row_pixels);
    let mut projections: [f32; ROW_LANES] =
      std::array::from_fn(|lane| row_projection(dest_y + lane as i32));
    let mut c0 = [[0u8; 4]; CHUNK];
    let mut c1 = [[0u8; 4]; CHUNK];
    let mut c2 = [[0u8; 4]; CHUNK];
    let mut c3 = [[0u8; 4]; CHUNK];
    let mut x = x_min;

    while x < x_max {
      let n = (x_max - x).min(CHUNK);
      for k in 0..n {
        let [i0, i1, i2, i3] = simd::linear_lut_indices(
          projections,
          gradient.axis_length,
          gradient.position_to_lut_scale,
          max_index,
        );
        c0[k] = lut[i0 as usize];
        c1[k] = lut[i1 as usize];
        c2[k] = lut[i2 as usize];
        c3[k] = lut[i3 as usize];
        for projection in &mut projections {
          *projection += gradient.dir_x;
        }
      }
      simd::composite_over_row(&mut r0[x..x + n], &c0[..n]);
      simd::composite_over_row(&mut r1[x..x + n], &c1[..n]);
      simd::composite_over_row(&mut r2[x..x + n], &c2[..n]);
      simd::composite_over_row(&mut r3[x..x + n], &c3[..n]);
      x += n;
    }
    row_idx += ROW_LANES;
  }

  let mut buf = [[0u8; 4]; CHUNK];
  for r in row_idx..row_count {
    let dest_y = y_start + r as i32;
    let row = &mut band_pixels[r * row_pixels + x_min..r * row_pixels + x_max];
    let mut projection = row_projection(dest_y);
    for chunk in row.chunks_mut(CHUNK) {
      for slot in buf.iter_mut().take(chunk.len()) {
        let index = simd::scalar::lut_index(
          projection,
          gradient.axis_length,
          gradient.position_to_lut_scale,
          max_index,
        );
        *slot = lut[index as usize];
        projection += gradient.dir_x;
      }
      simd::composite_over_row(chunk, &buf[..chunk.len()]);
    }
  }
}

#[inline(always)]
fn mask_chunk_all_opaque(first: usize, alphas: &[u8], col: usize, n: usize) -> bool {
  if col < first || col + n > first + alphas.len() {
    return false;
  }
  let slice = &alphas[col - first..col - first + n];
  let (words, tail) = slice.as_chunks::<8>();
  words.iter().all(|w| u64::from_ne_bytes(*w) == u64::MAX) && tail.iter().all(|&a| a == u8::MAX)
}

#[inline(always)]
fn blend_masked_chunk(
  dst: &mut [[u8; 4]],
  src: &[[u8; 4]],
  col: usize,
  first: usize,
  alphas: &[u8],
  mode: BlendMode,
) {
  let end = col + src.len();
  let cov_end = first + alphas.len();
  let lo = col.max(first);
  let hi = end.min(cov_end);
  if lo >= hi {
    return;
  }
  let src_off = lo - col;
  let alpha_off = lo - first;
  let len = hi - lo;
  blend_row_masked(
    &mut dst[lo..hi],
    &src[src_off..src_off + len],
    &alphas[alpha_off..alpha_off + len],
    mode,
  );
}

#[inline(always)]
fn blend_oblique_masked_row(
  dst: &mut [[u8; 4]],
  alphas: &[u8],
  mut projection: f32,
  gradient: &LinearGradientTile,
  mode: BlendMode,
  buf: &mut [[u8; 4]],
) {
  let lut = gradient.lut.colors();
  let max_index = (lut.len() - 1) as u32;
  let mut off = 0usize;
  while off < alphas.len() {
    let n = (alphas.len() - off).min(buf.len());
    for slot in &mut buf[..n] {
      let index = simd::scalar::lut_index(
        projection,
        gradient.axis_length,
        gradient.position_to_lut_scale,
        max_index,
      );
      *slot = lut[index as usize];
      projection += gradient.dir_x;
    }
    blend_row_masked(
      &mut dst[off..off + n],
      &buf[..n],
      &alphas[off..off + n],
      mode,
    );
    off += n;
  }
}

fn overlay_linear_gradient_masked(
  pixmap: &mut PixmapMut<'_>,
  gradient: &LinearGradientTile,
  offset: Point<f32>,
  mode: BlendMode,
  mask_view: MaskView<'_>,
) -> bool {
  if gradient.repeating || gradient.dither_active() {
    return false;
  }

  let bottom_width = pixmap.width();
  let bottom_height = pixmap.height();
  let Some(bounds) = OverlayBounds::new(
    Size::new(bottom_width, bottom_height),
    offset,
    Size::new(gradient.width(), gradient.height()),
  ) else {
    return true;
  };

  let lut = gradient.lut.colors();
  if lut.is_empty() {
    return true;
  }

  let row_pixels = bottom_width as usize;
  let x_min = bounds.x_min as usize;
  let span = (bounds.x_max - bounds.x_min) as usize;
  let total_rows = (bounds.y_max - bounds.y_min) as usize;
  let pixels = pixmap.pixels_mut();
  let rows_slice =
    &mut pixels[bounds.y_min as usize * row_pixels..bounds.y_max as usize * row_pixels];

  if let Some(fast_path) = gradient.fast_path() {
    match fast_path.kind {
      LinearGradientFastPathKind::Horizontal => {
        let src_x = (bounds.x_min - bounds.offset_x) as usize;
        let src = &fast_path.axis_samples[src_x..src_x + span];
        for (r, dst_full) in rows_slice.chunks_exact_mut(row_pixels).enumerate() {
          let dest_y = bounds.y_min + r as i32;
          let mask_row = mask_view.row(dest_y, bounds.x_min);
          if mask_row.is_empty() {
            continue;
          }
          let (first, alphas) = mask_row.covered(span);
          blend_row_masked(
            &mut dst_full[x_min + first..x_min + first + alphas.len()],
            &src[first..first + alphas.len()],
            alphas,
            mode,
          );
        }
        return true;
      }
      LinearGradientFastPathKind::Vertical => {
        let mut row_buf = Vec::new();
        for (r, dst_full) in rows_slice.chunks_exact_mut(row_pixels).enumerate() {
          let dest_y = bounds.y_min + r as i32;
          let (first, alphas) = mask_view.row(dest_y, bounds.x_min).trimmed_covered(span);
          if alphas.is_empty() {
            continue;
          }
          let src_y = (dest_y - bounds.offset_y) as usize;
          let color = fast_path.axis_samples[src_y];
          if row_buf.len() < alphas.len() {
            row_buf.resize(alphas.len(), [0; 4]);
          }
          row_buf[..alphas.len()].fill(color);
          blend_row_masked(
            &mut dst_full[x_min + first..x_min + first + alphas.len()],
            &row_buf[..alphas.len()],
            alphas,
            mode,
          );
        }
        return true;
      }
    }
  }

  let max_index = (lut.len() - 1) as u32;
  let src_x_base = bounds.x_min - bounds.offset_x;
  let row_projection = |dest_y: i32, col: usize| {
    let src_x = (src_x_base + col as i32) as f32 + 0.5;
    let src_y = (dest_y - bounds.offset_y) as f32 + 0.5;
    src_x * gradient.dir_x + src_y * gradient.dir_y + gradient.projection_bias
  };
  let direct_opaque_ok = gradient.fully_opaque && mode == BlendMode::Normal;
  const CHUNK: usize = 64;
  let mut c0 = [[0u8; 4]; CHUNK];
  let mut c1 = [[0u8; 4]; CHUNK];
  let mut c2 = [[0u8; 4]; CHUNK];
  let mut c3 = [[0u8; 4]; CHUNK];
  let mut row_idx = 0usize;

  while row_idx + ROW_LANES <= total_rows {
    let dest_y = bounds.y_min + row_idx as i32;
    let (f0, a0) = mask_view.row(dest_y, bounds.x_min).trimmed_covered(span);
    let (f1, a1) = mask_view
      .row(dest_y + 1, bounds.x_min)
      .trimmed_covered(span);
    let (f2, a2) = mask_view
      .row(dest_y + 2, bounds.x_min)
      .trimmed_covered(span);
    let (f3, a3) = mask_view
      .row(dest_y + 3, bounds.x_min)
      .trimmed_covered(span);
    let covered_total = a0.len() + a1.len() + a2.len() + a3.len();
    if covered_total == 0 {
      row_idx += ROW_LANES;
      continue;
    }

    let band = &mut rows_slice[row_idx * row_pixels..(row_idx + ROW_LANES) * row_pixels];
    let (r0, rest) = band.split_at_mut(row_pixels);
    let (r1, rest) = rest.split_at_mut(row_pixels);
    let (r2, r3) = rest.split_at_mut(row_pixels);
    let r0 = &mut r0[x_min..x_min + span];
    let r1 = &mut r1[x_min..x_min + span];
    let r2 = &mut r2[x_min..x_min + span];
    let r3 = &mut r3[x_min..x_min + span];

    let mut col_start = span;
    let mut col_end = 0usize;
    for (first, alphas) in [(f0, a0), (f1, a1), (f2, a2), (f3, a3)] {
      if !alphas.is_empty() {
        col_start = col_start.min(first);
        col_end = col_end.max(first + alphas.len());
      }
    }

    // Route sparse 4-row bands through per-row covered spans so uncovered columns are not sampled.
    if ROW_LANES * (col_end - col_start) > 2 * covered_total {
      for (lane, (dst, (first, alphas))) in [
        (r0, (f0, a0)),
        (r1, (f1, a1)),
        (r2, (f2, a2)),
        (r3, (f3, a3)),
      ]
      .into_iter()
      .enumerate()
      {
        if !alphas.is_empty() {
          blend_oblique_masked_row(
            &mut dst[first..first + alphas.len()],
            alphas,
            row_projection(dest_y + lane as i32, first),
            gradient,
            mode,
            &mut c0,
          );
        }
      }
      row_idx += ROW_LANES;
      continue;
    }

    let mut projections: [f32; ROW_LANES] =
      std::array::from_fn(|lane| row_projection(dest_y + lane as i32, col_start));
    let mut col = col_start;

    while col < col_end {
      let n = (col_end - col).min(CHUNK);
      if direct_opaque_ok
        && mask_chunk_all_opaque(f0, a0, col, n)
        && mask_chunk_all_opaque(f1, a1, col, n)
        && mask_chunk_all_opaque(f2, a2, col, n)
        && mask_chunk_all_opaque(f3, a3, col, n)
      {
        for (((p0, p1), p2), p3) in r0[col..col + n]
          .iter_mut()
          .zip(&mut r1[col..col + n])
          .zip(&mut r2[col..col + n])
          .zip(&mut r3[col..col + n])
        {
          let [i0, i1, i2, i3] = simd::linear_lut_indices(
            projections,
            gradient.axis_length,
            gradient.position_to_lut_scale,
            max_index,
          );
          *p0 = lut[i0 as usize];
          *p1 = lut[i1 as usize];
          *p2 = lut[i2 as usize];
          *p3 = lut[i3 as usize];
          for projection in &mut projections {
            *projection += gradient.dir_x;
          }
        }
      } else {
        for k in 0..n {
          let [i0, i1, i2, i3] = simd::linear_lut_indices(
            projections,
            gradient.axis_length,
            gradient.position_to_lut_scale,
            max_index,
          );
          c0[k] = lut[i0 as usize];
          c1[k] = lut[i1 as usize];
          c2[k] = lut[i2 as usize];
          c3[k] = lut[i3 as usize];
          for projection in &mut projections {
            *projection += gradient.dir_x;
          }
        }
        blend_masked_chunk(r0, &c0[..n], col, f0, a0, mode);
        blend_masked_chunk(r1, &c1[..n], col, f1, a1, mode);
        blend_masked_chunk(r2, &c2[..n], col, f2, a2, mode);
        blend_masked_chunk(r3, &c3[..n], col, f3, a3, mode);
      }
      col += n;
    }

    row_idx += ROW_LANES;
  }

  for r in row_idx..total_rows {
    let dest_y = bounds.y_min + r as i32;
    let (first, alphas) = mask_view.row(dest_y, bounds.x_min).trimmed_covered(span);
    if alphas.is_empty() {
      continue;
    }
    let dst = &mut rows_slice[r * row_pixels + x_min..r * row_pixels + x_min + span];
    blend_oblique_masked_row(
      &mut dst[first..first + alphas.len()],
      alphas,
      row_projection(dest_y, first),
      gradient,
      mode,
      &mut c0,
    );
  }

  true
}

pub(crate) fn overlay_linear_gradient_tile(
  pixmap: &mut PixmapMut<'_>,
  gradient: &LinearGradientTile,
  offset: Point<f32>,
  mode: BlendMode,
  combined_mask: Option<MaskView<'_>>,
) {
  if let Some(mask_view) = combined_mask
    && overlay_linear_gradient_masked(pixmap, gradient, offset, mode, mask_view)
  {
    return;
  }

  overlay_gradient_tile_with_fast_path(
    pixmap,
    gradient,
    offset,
    mode,
    combined_mask,
    try_overlay_linear_gradient_tile_fast_normal_unconstrained,
  );
}

fn overlay_gradient_tile_with_fast_path<T>(
  pixmap: &mut PixmapMut<'_>,
  gradient: &T,
  offset: Point<f32>,
  mode: BlendMode,
  combined_mask: Option<MaskView<'_>>,
  try_fast_path: impl FnOnce(&mut [[u8; 4]], u32, u32, &T, Point<f32>) -> bool,
) where
  T: GradientOverlayTile,
{
  let bottom_width = pixmap.width();
  let bottom_height = pixmap.height();

  if mode == BlendMode::Normal
    && combined_mask.is_none()
    && try_fast_path(
      pixmap.pixels_mut(),
      bottom_width,
      bottom_height,
      gradient,
      offset,
    )
  {
    return;
  }

  overlay_gradient_tile(pixmap, gradient, offset, mode, combined_mask);
}

struct RadialDx2Stepper {
  dx2: f32,
  dx2_step: f32,
  dx2_step_delta: f32,
}

impl RadialDx2Stepper {
  #[inline(always)]
  fn new(gradient: &RadialGradientTile, src_x_start: u32) -> Self {
    let dx = (src_x_start as f32 + 0.5 - gradient.cx) * gradient.inv_radius_x;
    let dx_step = gradient.inv_radius_x;
    Self {
      dx2: dx * dx,
      dx2_step: 2.0 * dx * dx_step + dx_step * dx_step,
      dx2_step_delta: 2.0 * dx_step * dx_step,
    }
  }

  #[inline(always)]
  fn next(&mut self) -> f32 {
    let value = self.dx2;
    self.dx2 += self.dx2_step;
    self.dx2_step += self.dx2_step_delta;
    value
  }

  #[inline(always)]
  fn next4(&mut self) -> [f32; 4] {
    [self.next(), self.next(), self.next(), self.next()]
  }
}

#[inline(always)]
fn fill_radial_row_undithered(
  gradient: &RadialGradientTile,
  src_x_start: u32,
  src_y: u32,
  out: &mut [[u8; 4]],
) {
  let lut = gradient.lut.colors();
  let Some(&outer_pixel) = lut.last() else {
    out.fill([0; 4]);
    return;
  };
  let max_index = (lut.len() - 1) as u32;
  let src_x_end = src_x_start + out.len() as u32;
  let Some((active_x_start, active_x_end)) =
    gradient.non_repeating_active_span(src_x_start, src_x_end, src_y)
  else {
    gradient.fill_row(src_x_start, src_y, out);
    return;
  };

  let left_pixels = (active_x_start - src_x_start) as usize;
  if left_pixels > 0 {
    out[..left_pixels].fill(outer_pixel);
  }

  let center_pixels = (active_x_end - active_x_start) as usize;
  if center_pixels > 0 {
    let center = &mut out[left_pixels..left_pixels + center_pixels];
    let dy = (src_y as f32 + 0.5 - gradient.cy) * gradient.inv_radius_y;
    let dy2 = dy * dy;
    let mut stepper = RadialDx2Stepper::new(gradient, active_x_start);
    let (chunks, tail) = center.as_chunks_mut::<4>();
    for chunk in chunks {
      let [i0, i1, i2, i3] = simd::radial_lut_indices(
        stepper.next4(),
        dy2,
        gradient.radius_scale,
        gradient.position_to_lut_scale,
        max_index,
      );
      chunk[0] = lut[i0 as usize];
      chunk[1] = lut[i1 as usize];
      chunk[2] = lut[i2 as usize];
      chunk[3] = lut[i3 as usize];
    }
    for pixel in tail {
      let dist = (stepper.next() + dy2).sqrt() * gradient.radius_scale;
      let idx = simd::scalar::lut_index(
        dist,
        gradient.radius_scale,
        gradient.position_to_lut_scale,
        max_index,
      );
      *pixel = lut[idx as usize];
    }
  }

  let right_pixels = (src_x_end - active_x_end) as usize;
  if right_pixels > 0 {
    let right_start = out.len() - right_pixels;
    out[right_start..].fill(outer_pixel);
  }
}

fn overlay_radial_row(
  gradient: &RadialGradientTile,
  row: &mut [[u8; 4]],
  src_x_start: u32,
  src_y: u32,
  outer_pixel: [u8; 4],
  lut: &[[u8; 4]],
  dither: bool,
) {
  let src_x_end = src_x_start + row.len() as u32;
  let Some((active_x_start, active_x_end)) =
    gradient.non_repeating_active_span(src_x_start, src_x_end, src_y)
  else {
    return;
  };
  let max_index = (lut.len() - 1) as u32;
  let lut_len = lut.len();

  let fill_outer = |span: &mut [[u8; 4]], span_x_start: u32| {
    if dither {
      let tile: [[u8; 4]; 8] = std::array::from_fn(|k| {
        gradient.sample_dithered_at(lut_len - 1, span_x_start + k as u32, src_y)
      });
      let (chunks, tail) = span.as_chunks_mut::<8>();
      if gradient.fully_opaque {
        for chunk in chunks {
          *chunk = tile;
        }
        tail.copy_from_slice(&tile[..tail.len()]);
      } else {
        for chunk in chunks {
          simd::composite_over_row(chunk, &tile);
        }
        simd::composite_over_row(tail, &tile[..tail.len()]);
      }
    } else {
      composite_repeated_premultiplied_pixel_normal(span, outer_pixel);
    }
  };

  let left_pixels = (active_x_start - src_x_start) as usize;
  if left_pixels > 0 {
    fill_outer(&mut row[..left_pixels], src_x_start);
  }

  let center_pixels = (active_x_end - active_x_start) as usize;
  if center_pixels > 0 {
    let center_row = &mut row[left_pixels..left_pixels + center_pixels];
    let dy = (src_y as f32 + 0.5 - gradient.cy) * gradient.inv_radius_y;
    let dy2 = dy * dy;
    let mut stepper = RadialDx2Stepper::new(gradient, active_x_start);

    if !dither && gradient.fully_opaque {
      let (chunks, tail) = center_row.as_chunks_mut::<4>();
      for chunk in chunks {
        let [i0, i1, i2, i3] = simd::radial_lut_indices(
          stepper.next4(),
          dy2,
          gradient.radius_scale,
          gradient.position_to_lut_scale,
          max_index,
        );
        chunk[0] = lut[i0 as usize];
        chunk[1] = lut[i1 as usize];
        chunk[2] = lut[i2 as usize];
        chunk[3] = lut[i3 as usize];
      }
      for pixel in tail {
        let dist = (stepper.next() + dy2).sqrt() * gradient.radius_scale;
        let idx = simd::scalar::lut_index(
          dist,
          gradient.radius_scale,
          gradient.position_to_lut_scale,
          max_index,
        );
        *pixel = lut[idx as usize];
      }
    } else if !dither {
      const CHUNK: usize = 64;
      let mut buf = [[0u8; 4]; CHUNK];
      for dst_chunk in center_row.chunks_mut(CHUNK) {
        let n = dst_chunk.len();
        let (buf4, buf_tail) = buf[..n].as_chunks_mut::<4>();
        for chunk in buf4 {
          let [i0, i1, i2, i3] = simd::radial_lut_indices(
            stepper.next4(),
            dy2,
            gradient.radius_scale,
            gradient.position_to_lut_scale,
            max_index,
          );
          chunk[0] = lut[i0 as usize];
          chunk[1] = lut[i1 as usize];
          chunk[2] = lut[i2 as usize];
          chunk[3] = lut[i3 as usize];
        }
        for slot in buf_tail {
          let dist = (stepper.next() + dy2).sqrt() * gradient.radius_scale;
          let idx = simd::scalar::lut_index(
            dist,
            gradient.radius_scale,
            gradient.position_to_lut_scale,
            max_index,
          );
          *slot = lut[idx as usize];
        }
        simd::composite_over_row(dst_chunk, &buf[..n]);
      }
    } else {
      let (chunks, tail) = center_row.as_chunks_mut::<4>();
      let mut x_u = active_x_start;
      for chunk in chunks {
        let indices = simd::radial_lut_indices(
          stepper.next4(),
          dy2,
          gradient.radius_scale,
          gradient.position_to_lut_scale,
          max_index,
        );
        let sampled = [
          gradient.sample_dithered_at(indices[0] as usize, x_u, src_y),
          gradient.sample_dithered_at(indices[1] as usize, x_u + 1, src_y),
          gradient.sample_dithered_at(indices[2] as usize, x_u + 2, src_y),
          gradient.sample_dithered_at(indices[3] as usize, x_u + 3, src_y),
        ];
        if gradient.fully_opaque {
          *chunk = sampled;
        } else {
          simd::composite_over_row(chunk, &sampled);
        }
        x_u += 4;
      }
      for pixel in tail {
        let dist = (stepper.next() + dy2).sqrt() * gradient.radius_scale;
        let idx = simd::scalar::lut_index(
          dist,
          gradient.radius_scale,
          gradient.position_to_lut_scale,
          max_index,
        );
        let src = gradient.sample_dithered_at(idx as usize, x_u, src_y);
        if gradient.fully_opaque {
          *pixel = src;
        } else {
          blend_premultiplied_pixel_normal(pixel, src);
        }
        x_u += 1;
      }
    }
  }

  let right_pixels = (src_x_end - active_x_end) as usize;
  if right_pixels > 0 {
    let right_start = row.len() - right_pixels;
    fill_outer(&mut row[right_start..], active_x_end);
  }
}

fn try_overlay_radial_gradient_tile_fast_normal_unconstrained(
  pixels: &mut [[u8; 4]],
  bottom_width: u32,
  bottom_height: u32,
  gradient: &RadialGradientTile,
  offset: Point<f32>,
) -> bool {
  let Some(bounds) = OverlayBounds::new(
    Size::new(bottom_width, bottom_height),
    offset,
    Size::new(gradient.width(), gradient.height()),
  ) else {
    return true;
  };

  if gradient.repeating {
    return false;
  }

  let Some(outer_pixel) = gradient.outer_sample() else {
    return true;
  };

  let lut = gradient.lut.colors();
  if lut.is_empty() {
    return true;
  }

  let row_stride = bottom_width as usize;
  let dither = gradient.dither_active();
  let x_min = bounds.x_min as usize;
  let x_max = bounds.x_max as usize;
  #[cfg(feature = "rayon")]
  let span = x_max - x_min;
  #[cfg(feature = "rayon")]
  let total_rows = (bounds.y_max - bounds.y_min) as usize;
  let src_x_start = (bounds.x_min - bounds.offset_x) as u32;
  let rows_slice =
    &mut pixels[bounds.y_min as usize * row_stride..bounds.y_max as usize * row_stride];

  #[cfg(feature = "rayon")]
  if total_rows * span >= PARALLEL_GRADIENT_PIXELS {
    rows_slice
      .par_chunks_mut(GRADIENT_BAND_ROWS * row_stride)
      .enumerate()
      .for_each(|(band, band_pixels)| {
        let y0 = bounds.y_min + (band * GRADIENT_BAND_ROWS) as i32;
        for (offset_y, row) in band_pixels.chunks_exact_mut(row_stride).enumerate() {
          let src_y = (y0 + offset_y as i32 - bounds.offset_y) as u32;
          overlay_radial_row(
            gradient,
            &mut row[x_min..x_max],
            src_x_start,
            src_y,
            outer_pixel,
            lut,
            dither,
          );
        }
      });
    return true;
  }

  for (offset_y, row) in rows_slice.chunks_exact_mut(row_stride).enumerate() {
    let src_y = (bounds.y_min + offset_y as i32 - bounds.offset_y) as u32;
    overlay_radial_row(
      gradient,
      &mut row[x_min..x_max],
      src_x_start,
      src_y,
      outer_pixel,
      lut,
      dither,
    );
  }

  true
}

pub(crate) fn overlay_radial_gradient_tile(
  pixmap: &mut PixmapMut<'_>,
  gradient: &RadialGradientTile,
  offset: Point<f32>,
  mode: BlendMode,
  combined_mask: Option<MaskView<'_>>,
) {
  let bottom_width = pixmap.width();
  let bottom_height = pixmap.height();

  if mode == BlendMode::Normal
    && combined_mask.is_none()
    && try_overlay_radial_gradient_tile_fast_normal_unconstrained(
      pixmap.pixels_mut(),
      bottom_width,
      bottom_height,
      gradient,
      offset,
    )
  {
    return;
  }

  if !gradient.repeating
    && !gradient.dither_active()
    && let Some(bounds) = OverlayBounds::new(
      Size::new(bottom_width, bottom_height),
      offset,
      Size::new(gradient.width(), gradient.height()),
    )
  {
    let pixels = pixmap.pixels_mut();
    let x_start = (bounds.x_min - bounds.offset_x) as u32;
    #[cfg(feature = "rayon")]
    let span = (bounds.x_max - bounds.x_min) as usize;
    #[cfg(feature = "rayon")]
    let total_rows = (bounds.y_max - bounds.y_min) as usize;

    #[cfg(feature = "rayon")]
    if total_rows * span >= PARALLEL_GRADIENT_PIXELS
      && let Some(mask_view) = combined_mask
    {
      let row_stride = bottom_width as usize;
      let x_min = bounds.x_min as usize;
      let rows_slice =
        &mut pixels[bounds.y_min as usize * row_stride..bounds.y_max as usize * row_stride];
      rows_slice
        .par_chunks_mut(GRADIENT_BAND_ROWS * row_stride)
        .enumerate()
        .for_each_init(
          || vec![[0u8; 4]; span],
          |row_buf, (band, band_pixels)| {
            let y0 = bounds.y_min + (band * GRADIENT_BAND_ROWS) as i32;
            for (row_off, dst_full) in band_pixels.chunks_exact_mut(row_stride).enumerate() {
              let dest_y = y0 + row_off as i32;
              let (fill_start, alphas) = mask_view.row(dest_y, bounds.x_min).trimmed_covered(span);
              if alphas.is_empty() {
                continue;
              }
              let fill_end = fill_start + alphas.len();
              let src_y = (dest_y - bounds.offset_y) as u32;
              fill_radial_row_undithered(
                gradient,
                x_start + fill_start as u32,
                src_y,
                &mut row_buf[fill_start..fill_end],
              );
              let dst_row = &mut dst_full[x_min..x_min + span];
              blend_row_masked(
                &mut dst_row[fill_start..fill_end],
                &row_buf[fill_start..fill_end],
                alphas,
                mode,
              );
            }
          },
        );
      return;
    }

    blit_rows(
      pixels,
      bottom_width,
      bounds,
      mode,
      combined_mask,
      |y, span, row| {
        fill_radial_row_undithered(gradient, x_start + span.start as u32, y, &mut row[span])
      },
    );
    return;
  }

  overlay_gradient_tile(pixmap, gradient, offset, mode, combined_mask);
}

#[inline(always)]
fn conic_stable_floor_index(scaled: f32, max_index: usize) -> usize {
  const EPSILON: f32 = 0.001;
  let nearest = scaled.round();
  let sample = if (scaled - nearest).abs() <= EPSILON {
    nearest
  } else {
    scaled.floor()
  };
  (sample as usize).min(max_index)
}

#[inline(always)]
fn conic_row_indices_4(
  dy: f32,
  dx: [f32; 4],
  start_turns: f32,
  turns_to_lut_scale: f32,
  max_index: usize,
) -> [usize; 4] {
  let turns = simd::conic_unit_angles(-dy, dx);
  let dy_zero = dy.abs() <= f32::EPSILON;
  std::array::from_fn(|k| {
    if dy_zero && dx[k].abs() <= f32::EPSILON {
      return 0;
    }
    let adjusted = turns[k] - start_turns;
    let adjusted = if adjusted < 0.0 {
      adjusted + 1.0
    } else {
      adjusted
    };
    conic_stable_floor_index(adjusted * turns_to_lut_scale, max_index)
  })
}

fn overlay_conic_row(
  gradient: &ConicGradientTile,
  row: &mut [[u8; 4]],
  (src_x_start, src_y): (u32, u32),
  lut: &[[u8; 4]],
  start_turns: f32,
  turns_to_lut_scale: f32,
  dither: bool,
) {
  let max_index = lut.len() - 1;
  let dy = src_y as f32 + 0.5 - gradient.cy;
  let mut dx0 = src_x_start as f32 + 0.5 - gradient.cx;

  if !dither && gradient.fully_opaque {
    let (chunks, tail) = row.as_chunks_mut::<4>();
    for chunk in chunks {
      let [i0, i1, i2, i3] = conic_row_indices_4(
        dy,
        [dx0, dx0 + 1.0, dx0 + 2.0, dx0 + 3.0],
        start_turns,
        turns_to_lut_scale,
        max_index,
      );
      chunk[0] = lut[i0];
      chunk[1] = lut[i1];
      chunk[2] = lut[i2];
      chunk[3] = lut[i3];
      dx0 += 4.0;
    }
    for pixel in tail {
      let idx = if dy.abs() <= f32::EPSILON && dx0.abs() <= f32::EPSILON {
        0
      } else {
        let adjusted = simd::scalar::unit_angle(-dy, dx0) - start_turns;
        let adjusted = if adjusted < 0.0 {
          adjusted + 1.0
        } else {
          adjusted
        };
        conic_stable_floor_index(adjusted * turns_to_lut_scale, max_index)
      };
      *pixel = lut[idx];
      dx0 += 1.0;
    }
    return;
  }

  if !dither {
    const CHUNK: usize = 64;
    let mut buf = [[0u8; 4]; CHUNK];
    for dst_chunk in row.chunks_mut(CHUNK) {
      let n = dst_chunk.len();
      let (buf4, buf_tail) = buf[..n].as_chunks_mut::<4>();
      for chunk in buf4 {
        let [i0, i1, i2, i3] = conic_row_indices_4(
          dy,
          [dx0, dx0 + 1.0, dx0 + 2.0, dx0 + 3.0],
          start_turns,
          turns_to_lut_scale,
          max_index,
        );
        chunk[0] = lut[i0];
        chunk[1] = lut[i1];
        chunk[2] = lut[i2];
        chunk[3] = lut[i3];
        dx0 += 4.0;
      }
      for slot in buf_tail {
        let idx = if dy.abs() <= f32::EPSILON && dx0.abs() <= f32::EPSILON {
          0
        } else {
          let adjusted = simd::scalar::unit_angle(-dy, dx0) - start_turns;
          let adjusted = if adjusted < 0.0 {
            adjusted + 1.0
          } else {
            adjusted
          };
          conic_stable_floor_index(adjusted * turns_to_lut_scale, max_index)
        };
        *slot = lut[idx];
        dx0 += 1.0;
      }
      simd::composite_over_row(dst_chunk, &buf[..n]);
    }
    return;
  }

  let (chunks, tail) = row.as_chunks_mut::<4>();
  let mut x_u = src_x_start;
  for chunk in chunks {
    let [i0, i1, i2, i3] = conic_row_indices_4(
      dy,
      [dx0, dx0 + 1.0, dx0 + 2.0, dx0 + 3.0],
      start_turns,
      turns_to_lut_scale,
      max_index,
    );
    let sampled = [
      gradient.sample_dithered_at(i0, x_u, src_y),
      gradient.sample_dithered_at(i1, x_u + 1, src_y),
      gradient.sample_dithered_at(i2, x_u + 2, src_y),
      gradient.sample_dithered_at(i3, x_u + 3, src_y),
    ];
    if gradient.fully_opaque {
      *chunk = sampled;
    } else {
      simd::composite_over_row(chunk, &sampled);
    }
    dx0 += 4.0;
    x_u += 4;
  }
  for pixel in tail {
    let idx = if dy.abs() <= f32::EPSILON && dx0.abs() <= f32::EPSILON {
      0
    } else {
      let adjusted = simd::scalar::unit_angle(-dy, dx0) - start_turns;
      let adjusted = if adjusted < 0.0 {
        adjusted + 1.0
      } else {
        adjusted
      };
      conic_stable_floor_index(adjusted * turns_to_lut_scale, max_index)
    };
    let src = gradient.sample_dithered_at(idx, x_u, src_y);
    if gradient.fully_opaque {
      *pixel = src;
    } else {
      blend_premultiplied_pixel_normal(pixel, src);
    }
    dx0 += 1.0;
    x_u += 1;
  }
}

fn try_overlay_conic_gradient_tile_fast_normal_unconstrained(
  pixels: &mut [[u8; 4]],
  bottom_width: u32,
  bottom_height: u32,
  gradient: &ConicGradientTile,
  offset: Point<f32>,
) -> bool {
  let Some(bounds) = OverlayBounds::new(
    Size::new(bottom_width, bottom_height),
    offset,
    Size::new(gradient.width(), gradient.height()),
  ) else {
    return true;
  };

  if gradient.repeating {
    return false;
  }

  let lut = gradient.lut.colors();
  if lut.is_empty() {
    return true;
  }
  if lut.len() == 1 {
    let row_stride = bottom_width as usize;
    let (x_min, x_max) = (bounds.x_min as usize, bounds.x_max as usize);
    for dest_y in bounds.y_min..bounds.y_max {
      let start = dest_y as usize * row_stride;
      composite_repeated_premultiplied_pixel_normal(
        &mut pixels[start + x_min..start + x_max],
        lut[0],
      );
    }
    return true;
  }

  let row_stride = bottom_width as usize;
  let dither = gradient.dither_active();
  let start_turns = gradient.start_rad / TAU;
  let turns_to_lut_scale = lut.len() as f32;
  let x_min = bounds.x_min as usize;
  let x_max = bounds.x_max as usize;
  #[cfg(feature = "rayon")]
  let span = x_max - x_min;
  #[cfg(feature = "rayon")]
  let total_rows = (bounds.y_max - bounds.y_min) as usize;
  let src_x_start = (bounds.x_min - bounds.offset_x) as u32;
  let rows_slice =
    &mut pixels[bounds.y_min as usize * row_stride..bounds.y_max as usize * row_stride];

  #[cfg(feature = "rayon")]
  if total_rows * span >= PARALLEL_GRADIENT_PIXELS {
    rows_slice
      .par_chunks_mut(GRADIENT_BAND_ROWS * row_stride)
      .enumerate()
      .for_each(|(band, band_pixels)| {
        let y0 = bounds.y_min + (band * GRADIENT_BAND_ROWS) as i32;
        for (offset_y, row) in band_pixels.chunks_exact_mut(row_stride).enumerate() {
          let src_y = (y0 + offset_y as i32 - bounds.offset_y) as u32;
          overlay_conic_row(
            gradient,
            &mut row[x_min..x_max],
            (src_x_start, src_y),
            lut,
            start_turns,
            turns_to_lut_scale,
            dither,
          );
        }
      });
    return true;
  }

  for (offset_y, row) in rows_slice.chunks_exact_mut(row_stride).enumerate() {
    let src_y = (bounds.y_min + offset_y as i32 - bounds.offset_y) as u32;
    overlay_conic_row(
      gradient,
      &mut row[x_min..x_max],
      (src_x_start, src_y),
      lut,
      start_turns,
      turns_to_lut_scale,
      dither,
    );
  }

  true
}

pub(crate) fn overlay_conic_gradient_tile(
  pixmap: &mut PixmapMut<'_>,
  gradient: &ConicGradientTile,
  offset: Point<f32>,
  mode: BlendMode,
  combined_mask: Option<MaskView<'_>>,
) {
  overlay_gradient_tile_with_fast_path(
    pixmap,
    gradient,
    offset,
    mode,
    combined_mask,
    try_overlay_conic_gradient_tile_fast_normal_unconstrained,
  );
}

#[cfg(test)]
mod tests {
  use crate::{Bitmap, pixmap::PixmapMut};
  use takumi_core::paint::{ConicGradientTile, LinearGradientTile, RadialGradientTile};

  use super::*;
  use crate::{
    Canvas, Fonts, RenderContext, Result,
    blend::blend_pixel,
    canvas::demultiply_rgba_in_place,
    style::{
      Angle, Color, ColorInterpolationMethod, ConicGradient, FromCssStr, GradientStop, Length,
      LinearGradient, PositionValue, RadialGradient, SizingContext, StopPosition,
    },
    viewport::Viewport,
  };

  fn overlay_area_reference(
    bottom: &mut Bitmap,
    offset: Point<f32>,
    top_size: Size<u32>,
    f: impl Fn(u32, u32) -> [u8; 4],
  ) {
    let offset_x = offset.x as i32;
    let offset_y = offset.y as i32;
    let dest_x_min = offset_x.max(0);
    let dest_x_max = (offset_x + top_size.width as i32).min(bottom.width() as i32);
    let dest_y_min = offset_y.max(0);
    let dest_y_max = (offset_y + top_size.height as i32).min(bottom.height() as i32);

    for dest_y in dest_y_min..dest_y_max {
      let src_y = (dest_y - offset_y) as u32;
      for dest_x in dest_x_min..dest_x_max {
        let src_x = (dest_x - offset_x) as u32;
        let pixel = f(src_x, src_y);
        if pixel[3] == 0 {
          continue;
        }
        let current = bottom.get_pixel_mut(dest_x as u32, dest_y as u32);
        blend_pixel(current, pixel, BlendMode::Normal);
      }
    }
  }

  fn assert_gradient_overlay_matches_reference_with<T>(
    tile: &T,
    canvas_size: Size<u32>,
    offset: Point<f32>,
    overlay: impl FnOnce(&mut PixmapMut<'_>, &T, Point<f32>),
  ) -> Result<()>
  where
    T: GradientOverlayTile,
  {
    let mut canvas = Canvas::new(canvas_size);
    let mut reference = Bitmap::from_pixel(canvas_size.width, canvas_size.height, [0, 0, 0, 0]);

    canvas.with_pixmap(|pixmap| {
      overlay(&mut pixmap.as_mut(), tile, offset);
    });

    overlay_area_reference(
      &mut reference,
      offset,
      Size {
        width: tile.width(),
        height: tile.height(),
      },
      |x, y| {
        // The canvas demultiplies on the way out, so the reference has to use
        // the same rounding or this compares two conversions, not two paths.
        let color = tile.sample_pixel_dithered(x, y);
        let mut pixel = color;
        demultiply_rgba_in_place(&mut pixel);
        pixel
      },
    );

    let fast = canvas.into_inner()?;
    assert_eq!(fast.as_raw(), reference.as_raw());
    Ok(())
  }

  fn assert_gradient_overlay_matches_reference<T>(
    tile: &T,
    canvas_size: Size<u32>,
    offset: Point<f32>,
  ) -> Result<()>
  where
    T: GradientOverlayTile,
  {
    assert_gradient_overlay_matches_reference_with(
      tile,
      canvas_size,
      offset,
      |pixmap, tile, offset| {
        overlay_gradient_tile(pixmap, tile, offset, BlendMode::Normal, None);
      },
    )
  }

  #[test]
  fn test_overlay_linear_gradient_matches_reference() -> Result<()> {
    let gradient = LinearGradient::from_css_str("linear-gradient(to right, red, blue)")?;
    let global_context = Fonts::default();
    let render_context = RenderContext::builder()
      .fonts(global_context.snapshot())
      .sizing(
        SizingContext::builder()
          .viewport(Viewport::new((32, 16)))
          .build(),
      )
      .build();
    let tile = LinearGradientTile::new(
      &gradient,
      32,
      16,
      &render_context.sizing,
      render_context.current_color,
      true,
    );
    assert_gradient_overlay_matches_reference_with(
      &tile,
      Size {
        width: 40,
        height: 24,
      },
      Point { x: 3.0, y: 4.0 },
      |pixmap, tile, offset| {
        overlay_linear_gradient_tile(pixmap, tile, offset, BlendMode::Normal, None);
      },
    )?;
    Ok(())
  }

  /// Row tails, clipped offsets, and every quadrant against the generic per-row recurrence.
  #[test]
  fn oblique_linear_gradient_rows_match_the_generic_overlay() -> Result<()> {
    let fonts = Fonts::default();
    let canvas_size = Size {
      width: 4101,
      height: 12,
    };

    for angle in [33, 135, 225, 315] {
      let gradient =
        LinearGradient::from_css_str(&format!("linear-gradient({angle}deg, red, blue)"))?;
      for height in 1..=9 {
        let render_context = RenderContext::builder()
          .fonts(fonts.snapshot())
          .sizing(
            SizingContext::builder()
              .viewport(Viewport::new((4099, height)))
              .build(),
          )
          .build();
        let tile = LinearGradientTile::new(
          &gradient,
          4099,
          height,
          &render_context.sizing,
          render_context.current_color,
          false,
        );
        assert!(tile.fast_path().is_none() && tile.fully_opaque && !tile.repeating);

        for offset in [Point { x: 0.0, y: 0.0 }, Point { x: -3.0, y: -1.0 }] {
          let mut fast = Canvas::new(canvas_size);
          let mut generic = Canvas::new(canvas_size);
          {
            let mut pixmap = fast.image.as_mut();
            overlay_linear_gradient_tile(&mut pixmap, &tile, offset, BlendMode::Normal, None);
          }

          generic.with_pixmap(|pixmap| {
            tile.overlay_unconstrained(
              pixmap.pixels_mut(),
              canvas_size.width,
              canvas_size.height,
              offset,
            );
          });
          assert_eq!(
            fast.into_inner()?.as_raw(),
            generic.into_inner()?.as_raw(),
            "angle {angle} height {height} offset {offset:?}"
          );
        }
      }
    }

    Ok(())
  }

  #[test]
  fn translucent_oblique_linear_gradient_rows_match_the_generic_overlay() -> Result<()> {
    let fonts = Fonts::default();
    let canvas_size = Size {
      width: 1031,
      height: 12,
    };

    for (angle, stops) in [
      (33, "#2563eb, transparent"),
      (135, "rgba(255, 0, 0, 0.5), rgba(0, 0, 255, 0.2)"),
      (225, "transparent, white 40%, rgba(0, 0, 0, 0.3)"),
      (315, "rgba(0, 128, 255, 0.9), rgba(0, 128, 255, 0)"),
    ] {
      let gradient =
        LinearGradient::from_css_str(&format!("linear-gradient({angle}deg, {stops})"))?;
      for height in 1..=9 {
        let render_context = RenderContext::builder()
          .fonts(fonts.snapshot())
          .sizing(
            SizingContext::builder()
              .viewport(Viewport::new((1029, height)))
              .build(),
          )
          .build();
        let tile = LinearGradientTile::new(
          &gradient,
          1029,
          height,
          &render_context.sizing,
          render_context.current_color,
          false,
        );
        assert!(tile.fast_path().is_none() && !tile.fully_opaque && !tile.repeating);

        for offset in [Point { x: 0.0, y: 0.0 }, Point { x: -3.0, y: -1.0 }] {
          let mut fast = Canvas::new(canvas_size);
          let mut generic = Canvas::new(canvas_size);

          // Destinations of every alpha, so the blend is checked over clear, translucent and
          // opaque pixels.
          for canvas in [&mut fast, &mut generic] {
            canvas.with_pixmap(|pixmap| {
              let pixels = pixmap.pixels_mut();

              for (index, pixel) in pixels.iter_mut().enumerate() {
                let byte = |shift: u32| ((index as u32).wrapping_mul(2_654_435_761) >> shift) as u8;
                let alpha = match index % 3 {
                  0 => 0,
                  1 => u8::MAX,
                  _ => byte(24),
                };

                *pixel = [byte(3), byte(9), byte(15), u8::MAX].map(|channel| channel.min(alpha));
              }
            });
          }
          {
            let mut pixmap = fast.image.as_mut();
            overlay_linear_gradient_tile(&mut pixmap, &tile, offset, BlendMode::Normal, None);
          }

          generic.with_pixmap(|pixmap| {
            tile.overlay_unconstrained(
              pixmap.pixels_mut(),
              canvas_size.width,
              canvas_size.height,
              offset,
            );
          });
          assert_eq!(
            fast.into_inner()?.as_raw(),
            generic.into_inner()?.as_raw(),
            "angle {angle} stops {stops} height {height} offset {offset:?}"
          );
        }
      }
    }

    Ok(())
  }

  #[test]
  fn test_overlay_radial_gradient_fast_paths_match_reference() -> Result<()> {
    let cases = [
      (
        "radial-gradient(circle, red, blue)",
        Size {
          width: 32,
          height: 24,
        },
        Size {
          width: 40,
          height: 30,
        },
        Point { x: 4.0, y: 3.0 },
      ),
      (
        "radial-gradient(circle at 20% 30%, red, rgba(0,0,255,0.25))",
        Size {
          width: 40,
          height: 28,
        },
        Size {
          width: 52,
          height: 36,
        },
        Point { x: 5.0, y: 4.0 },
      ),
      // The outer stop premultiplies to a fractional channel, so the exterior
      // spans must dither per pixel like the generic path.
      (
        "radial-gradient(circle closest-side at 20% 30%, red, rgba(100,0,0,0.45))",
        Size {
          width: 40,
          height: 28,
        },
        Size {
          width: 52,
          height: 36,
        },
        Point { x: 5.0, y: 4.0 },
      ),
    ];

    let global_context = Fonts::default();
    for (gradient_css, tile_size, canvas_size, offset) in cases {
      let gradient = RadialGradient::from_css_str(gradient_css)?;
      let render_context = RenderContext::builder()
        .fonts(global_context.snapshot())
        .sizing(
          SizingContext::builder()
            .viewport(Viewport::new((tile_size.width, tile_size.height)))
            .build(),
        )
        .build();
      let tile = RadialGradientTile::new(
        &gradient,
        tile_size.width,
        tile_size.height,
        &render_context.sizing,
        render_context.current_color,
        true,
      );
      assert_gradient_overlay_matches_reference_with(
        &tile,
        canvas_size,
        offset,
        |pixmap, tile, offset| {
          overlay_radial_gradient_tile(pixmap, tile, offset, BlendMode::Normal, None);
        },
      )?;
    }
    Ok(())
  }

  #[test]
  fn test_overlay_conic_gradient_matches_reference() -> Result<()> {
    let gradient = ConicGradient::from_css_str("conic-gradient(red, blue)")?;

    let global_context = Fonts::default();
    let render_context = RenderContext::builder()
      .fonts(global_context.snapshot())
      .sizing(
        SizingContext::builder()
          .viewport(Viewport::new((32, 24)))
          .build(),
      )
      .build();
    let tile = ConicGradientTile::new(
      &gradient,
      32,
      24,
      &render_context.sizing,
      render_context.current_color,
      true,
    );
    assert_gradient_overlay_matches_reference_with(
      &tile,
      Size {
        width: 40,
        height: 30,
      },
      Point { x: 4.0, y: 3.0 },
      |pixmap, tile, offset| {
        overlay_gradient_tile(pixmap, tile, offset, BlendMode::Normal, None);
      },
    )?;
    Ok(())
  }

  #[test]
  fn test_overlay_linear_gradient_fast_paths_match_reference() -> Result<()> {
    let cases = [
      (
        "linear-gradient(to right, red 0px, lime 0.5px, blue 32px)",
        Size {
          width: 32,
          height: 16,
        },
        Size {
          width: 40,
          height: 24,
        },
        Point { x: 3.0, y: 4.0 },
      ),
      (
        "linear-gradient(90deg, #ff3b30, #ffcc00, #34c759, #007aff, #5856d6)",
        Size {
          width: 48,
          height: 12,
        },
        Size {
          width: 56,
          height: 24,
        },
        Point { x: 4.0, y: 6.0 },
      ),
      (
        "linear-gradient(180deg, rgba(0,128,255,0.9), rgba(0,128,255,0))",
        Size {
          width: 24,
          height: 48,
        },
        Size {
          width: 36,
          height: 64,
        },
        Point { x: 6.0, y: 5.0 },
      ),
      (
        "linear-gradient(to right, grey 1px, transparent 1px)",
        Size {
          width: 40,
          height: 8,
        },
        Size {
          width: 48,
          height: 16,
        },
        Point { x: 4.0, y: 3.0 },
      ),
      (
        "repeating-linear-gradient(90deg, red 0px 5px, blue 5px 10px)",
        Size {
          width: 40,
          height: 8,
        },
        Size {
          width: 52,
          height: 16,
        },
        Point { x: 5.0, y: 4.0 },
      ),
    ];

    let global_context = Fonts::default();
    for (gradient_css, tile_size, canvas_size, offset) in cases {
      let gradient = LinearGradient::from_css_str(gradient_css)?;
      let render_context = RenderContext::builder()
        .fonts(global_context.snapshot())
        .sizing(
          SizingContext::builder()
            .viewport(Viewport::new((tile_size.width, tile_size.height)))
            .build(),
        )
        .build();
      let tile = LinearGradientTile::new(
        &gradient,
        tile_size.width,
        tile_size.height,
        &render_context.sizing,
        render_context.current_color,
        true,
      );
      assert_gradient_overlay_matches_reference_with(
        &tile,
        canvas_size,
        offset,
        |pixmap, tile, offset| {
          overlay_linear_gradient_tile(pixmap, tile, offset, BlendMode::Normal, None);
        },
      )?;
    }
    Ok(())
  }

  #[test]
  fn test_overlay_conic_gradient_hard_stops_matches_reference() -> Result<()> {
    let gradient = ConicGradient {
      repeating: false,
      from_angle: Angle::zero(),
      center: PositionValue::center(),
      interpolation: ColorInterpolationMethod::default(),
      stops: [
        GradientStop::ColorHint {
          color: Color([255, 0, 0, 255]).into(),
          hint: Some(StopPosition(Length::Percentage(0.0))),
        },
        GradientStop::ColorHint {
          color: Color([255, 0, 0, 255]).into(),
          hint: Some(StopPosition(Length::Percentage(25.0))),
        },
        GradientStop::ColorHint {
          color: Color([0, 0, 255, 255]).into(),
          hint: Some(StopPosition(Length::Percentage(25.0))),
        },
        GradientStop::ColorHint {
          color: Color([0, 0, 255, 255]).into(),
          hint: Some(StopPosition(Length::Percentage(100.0))),
        },
      ]
      .into(),
    };

    let global_context = Fonts::default();
    let render_context = RenderContext::builder()
      .fonts(global_context.snapshot())
      .sizing(
        SizingContext::builder()
          .viewport(Viewport::new((48, 48)))
          .build(),
      )
      .build();
    let tile = ConicGradientTile::new(
      &gradient,
      48,
      48,
      &render_context.sizing,
      render_context.current_color,
      true,
    );
    assert_gradient_overlay_matches_reference(
      &tile,
      Size {
        width: 56,
        height: 56,
      },
      Point { x: 4.0, y: 4.0 },
    )
  }

  #[test]
  fn test_overlay_radial_gradient_clustered_stops_matches_reference() -> Result<()> {
    let gradient =
      RadialGradient::from_css_str("radial-gradient(circle, red 0%, lime 1%, blue 100%)")?;
    let global_context = Fonts::default();
    let render_context = RenderContext::builder()
      .fonts(global_context.snapshot())
      .sizing(
        SizingContext::builder()
          .viewport(Viewport::new((32, 24)))
          .build(),
      )
      .build();
    let tile = RadialGradientTile::new(
      &gradient,
      32,
      24,
      &render_context.sizing,
      render_context.current_color,
      true,
    );
    assert_gradient_overlay_matches_reference(
      &tile,
      Size {
        width: 40,
        height: 30,
      },
      Point { x: 4.0, y: 3.0 },
    )?;
    Ok(())
  }

  #[test]
  fn vertical_masked_linear_gradient_matches_generic_when_mask_widens() -> Result<()> {
    let gradient = LinearGradient::from_css_str("linear-gradient(to bottom, red, blue)")?;
    let global_context = Fonts::default();
    let render_context = RenderContext::builder()
      .fonts(global_context.snapshot())
      .sizing(
        SizingContext::builder()
          .viewport(Viewport::new((32, 16)))
          .build(),
      )
      .build();
    let tile = LinearGradientTile::new(
      &gradient,
      32,
      16,
      &render_context.sizing,
      render_context.current_color,
      false,
    );

    // Mask widens from 1 pixel on row 0 to 16 pixels on row 15 so `row_buf` grows on every row.
    let mut mask = vec![0u8; 32 * 16];
    for y in 0..16usize {
      let width = y + 1;
      for x in 0..width {
        mask[y * 32 + x] = 255;
      }
    }
    let mask =
      crate::pixmap::Mask::from_vec(mask, crate::pixmap::Pixmap::checked_size(32, 16).unwrap())
        .unwrap();
    let mask_view = MaskView {
      mask: &mask,
      origin: Point { x: 0, y: 0 },
      canvas_origin: Point { x: 0, y: 0 },
    };

    let mut fast = crate::pixmap::Pixmap::new(Size {
      width: 32,
      height: 16,
    })
    .unwrap();
    let mut generic = crate::pixmap::Pixmap::new(Size {
      width: 32,
      height: 16,
    })
    .unwrap();
    overlay_linear_gradient_tile(
      &mut fast.as_mut(),
      &tile,
      Point { x: 0.0, y: 0.0 },
      BlendMode::Normal,
      Some(mask_view),
    );
    overlay_gradient_tile(
      &mut generic.as_mut(),
      &tile,
      Point { x: 0.0, y: 0.0 },
      BlendMode::Normal,
      Some(mask_view),
    );
    assert_eq!(fast.data(), generic.data());
    Ok(())
  }
}
