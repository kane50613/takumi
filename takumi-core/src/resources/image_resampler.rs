//! A fixed-point separable resampler fed one source row at a time, matching `image::imageops::resize`.

#[cfg(target_arch = "aarch64")]
use std::arch::aarch64::*;
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
use std::arch::wasm32::*;
#[cfg(target_arch = "x86_64")]
use std::arch::x86_64::*;
#[cfg(any(feature = "png", test))]
use std::collections::VecDeque;

#[cfg(feature = "rayon")]
use rayon::prelude::*;

#[cfg(target_arch = "x86_64")]
use crate::cpu::Level;
#[cfg(any(not(target_arch = "wasm32"), feature = "png", test))]
use crate::cpu::dispatch;
#[cfg(any(feature = "png", test))]
use crate::resources::image::within_raster_pixel_budget;
use crate::{resources::image_buffer::ImageBuffer, style::ImageScalingAlgorithm};

/// Fractional bits of quantized filter weights (Q14, sum = 16384).
const WEIGHT_BITS: u32 = 14;
const WEIGHT_SCALE: i32 = 1 << WEIGHT_BITS;

/// Fractional bits kept in vertical intermediate `i16` values (Q6).
/// Worst-case Lanczos3 overshoot (`~1.35 * 255 * 64 ≈ 22,032`) stays well inside `i16`.
const INTERMEDIATE_BITS: u32 = 6;
const V_TO_H_SHIFT: u32 = WEIGHT_BITS - INTERMEDIATE_BITS;
const V_TO_H_ROUND: i32 = 1 << (V_TO_H_SHIFT - 1);

/// Total fractional bits in horizontal `i32` accumulators (`6 + 14 = 20`).
/// Worst-case magnitude (`~22,032 * 24,576 ≈ 5.4e8`) stays well below `i32::MAX`.
const H_OUT_SHIFT: u32 = INTERMEDIATE_BITS + WEIGHT_BITS;
const H_OUT_ROUND: i32 = 1 << (H_OUT_SHIFT - 1);

/// Trailing zero-padded `i16` RGBA pixel per intermediate row for branchless paired SIMD loads.
const INTERMEDIATE_PAD: usize = 4;

/// Output rows per parallel band in [`resample_premultiplied`].
#[cfg(feature = "rayon")]
const BAND_ROWS: usize = 32;

/// Output rows per band in [`resample_generated`], sized to keep each thread's scratch in L2.
#[cfg(any(feature = "jpeg", test))]
const GENERATED_BAND_ROWS: usize = 16;

/// Maximum per-thread source band buffer before sub-chunking or row-by-row accumulation.
#[cfg(any(feature = "jpeg", test))]
const MAX_BAND_SRC_BYTES: usize = 2 << 20;

/// Minimum output pixels worth splitting across `rayon` threads.
#[cfg(feature = "rayon")]
const PARALLEL_PIXELS: usize = 1 << 16;

fn sinc(t: f32) -> f32 {
  let a = t * std::f32::consts::PI;
  if t == 0.0 { 1.0 } else { a.sin() / a }
}

fn lanczos3_kernel(x: f32) -> f32 {
  if x.abs() < 3.0 {
    sinc(x) * sinc(x / 3.0)
  } else {
    0.0
  }
}

/// Catmull-Rom spline: `bc_cubic_spline(x, 0.0, 0.5)`.
fn catmullrom_kernel(x: f32) -> f32 {
  let a = x.abs();
  let k = if a < 1.0 {
    9.0 * a.powi(3) - 15.0 * a.powi(2) + 6.0
  } else if a < 2.0 {
    -3.0 * a.powi(3) + 15.0 * a.powi(2) - 24.0 * a + 12.0
  } else {
    0.0
  };
  k / 6.0
}

fn box_kernel(_x: f32) -> f32 {
  1.0
}

fn filter(algorithm: ImageScalingAlgorithm) -> (fn(f32) -> f32, f32) {
  match algorithm {
    ImageScalingAlgorithm::Smooth => (lanczos3_kernel, 3.0),
    ImageScalingAlgorithm::Pixelated => (box_kernel, 0.0),
    _ => (catmullrom_kernel, 2.0),
  }
}

struct AxisWindow {
  left: u32,
  right: u32,
  #[cfg(any(feature = "png", test))]
  retain_from: u32,
  weight_start: usize,
}

struct AxisTable {
  src_len: u32,
  windows: Vec<AxisWindow>,
  weights: Vec<i16>,
  #[cfg(not(target_arch = "wasm32"))]
  max_taps: usize,
  #[cfg(any(feature = "png", test))]
  ring_rows: usize,
  #[cfg(any(feature = "png", test))]
  max_active: usize,
  #[cfg(any(feature = "png", test))]
  monotone_windows: bool,
}

impl AxisTable {
  #[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
  fn new(native_len: u32, target_len: u32, kernel: fn(f32) -> f32, support: f32) -> Self {
    let mut windows = Vec::new();
    let mut weights = Vec::new();
    #[cfg(not(target_arch = "wasm32"))]
    let mut max_taps = 0_usize;

    if native_len > 0 && target_len > 0 {
      let ratio = native_len as f32 / target_len as f32;
      let sratio = ratio.max(1.0);
      let src_support = support * sratio;
      windows = Vec::with_capacity(target_len as usize);

      for out in 0..target_len {
        let input = (out as f32 + 0.5) * ratio;
        let left = ((input - src_support).floor() as i64).clamp(0, native_len as i64 - 1) as u32;
        let right =
          ((input + src_support).ceil() as i64).clamp(left as i64 + 1, native_len as i64) as u32;
        let center = input - 0.5;

        let mut sum = 0.0_f64;
        for i in left..right {
          sum += f64::from(kernel((i as f32 - center) / sratio));
        }

        let weight_start = weights.len();
        let (left, right) = if sum != 0.0 {
          let inv_sum = f64::from(WEIGHT_SCALE) / sum;
          let mut acc = 0.0_f64;
          let mut prev = 0_i32;
          let mut trimmed_left = left;
          for i in left..right {
            acc += f64::from(kernel((i as f32 - center) / sratio)) * inv_sum;
            let curr = acc.round() as i32;
            let w = (curr - prev) as i16;
            prev = curr;
            if weights.len() == weight_start && w == 0 {
              trimmed_left += 1;
            } else {
              weights.push(w);
            }
          }
          if weights.len() == weight_start {
            trimmed_left = left;
            weights.push(0);
          } else {
            while weights.last() == Some(&0) {
              weights.pop();
            }
          }
          (
            trimmed_left,
            trimmed_left + (weights.len() - weight_start) as u32,
          )
        } else {
          weights.push(WEIGHT_SCALE as i16);
          (left, left + 1)
        };
        let len = (right - left) as usize;
        #[cfg(not(target_arch = "wasm32"))]
        {
          max_taps = max_taps.max(len);
        }
        if (len & 1) != 0 {
          weights.push(0);
        }
        windows.push(AxisWindow {
          left,
          right,
          #[cfg(any(feature = "png", test))]
          retain_from: left,
          weight_start,
        });
      }
    }

    #[cfg(any(feature = "png", test))]
    let (ring_rows, max_active, monotone_windows) = {
      let mut min_left = native_len;
      for window in windows.iter_mut().rev() {
        min_left = min_left.min(window.left);
        window.retain_from = min_left;
      }

      let mut max_right = 0_u32;
      let mut ring_rows = 0_usize;
      let mut monotone_windows = true;
      let mut max_active = 0_usize;
      let mut start = 0_usize;
      let mut prev_left = 0_u32;
      let mut prev_right = 0_u32;
      for (out, window) in windows.iter().enumerate() {
        max_right = max_right.max(window.right);
        ring_rows = ring_rows.max((max_right - window.retain_from) as usize);
        if out > 0 && (prev_left > window.left || prev_right > window.right) {
          monotone_windows = false;
        }
        prev_left = window.left;
        prev_right = window.right;
        while start < out && windows[start].right <= window.left {
          start += 1;
        }
        max_active = max_active.max(out - start + 1);
      }
      if !monotone_windows {
        max_active = 0;
      }
      (ring_rows, max_active, monotone_windows)
    };

    Self {
      src_len: native_len,
      windows,
      weights,
      #[cfg(not(target_arch = "wasm32"))]
      max_taps,
      #[cfg(any(feature = "png", test))]
      ring_rows,
      #[cfg(any(feature = "png", test))]
      max_active,
      #[cfg(any(feature = "png", test))]
      monotone_windows,
    }
  }

  #[inline(always)]
  fn weights_for(&self, window: &AxisWindow) -> &[i16] {
    let start = window.weight_start;
    let len = (window.right - window.left) as usize;
    &self.weights[start..start + len]
  }
}

#[cfg(target_arch = "x86_64")]
#[inline(always)]
fn pack_pair(lo: i16, hi: i16) -> i32 {
  (u32::from(lo as u16) | (u32::from(hi as u16) << 16)) as i32
}

#[cfg(not(target_arch = "wasm32"))]
mod fallback {
  use super::*;

  /// Byte width of each vertical strip in the auto-vectorized scalar fallback.
  const V_STRIP: usize = 32;

  /// Resamples a Q6 `i16` intermediate row horizontally into premultiplied RGBA `u8` pixels,
  /// clamping each color channel to `0..=alpha` so negative filter lobes never exceed alpha.
  #[inline(never)]
  #[optimize(speed)]
  pub(super) fn resample_horizontal(horizontal: &AxisTable, intermediate: &[i16], out: &mut [u8]) {
    debug_assert_eq!(out.len(), horizontal.windows.len() * 4);

    dispatch(
      #[inline(always)]
      || {
        let src_px = intermediate.as_chunks::<4>().0;
        let dst_px = out.as_chunks_mut::<4>().0;

        if horizontal.max_taps <= 1 {
          let round = 1 << (INTERMEDIATE_BITS - 1);
          for (dst, window) in dst_px.iter_mut().zip(&horizontal.windows) {
            let p = src_px[window.left as usize];
            let a = ((i32::from(p[3]) + round) >> INTERMEDIATE_BITS).clamp(0, 255);
            *dst = [
              ((i32::from(p[0]) + round) >> INTERMEDIATE_BITS).clamp(0, a) as u8,
              ((i32::from(p[1]) + round) >> INTERMEDIATE_BITS).clamp(0, a) as u8,
              ((i32::from(p[2]) + round) >> INTERMEDIATE_BITS).clamp(0, a) as u8,
              a as u8,
            ];
          }
          return;
        }

        for (dst, window) in dst_px.iter_mut().zip(&horizontal.windows) {
          let src_slice = &src_px[window.left as usize..window.right as usize];
          let weights = horizontal.weights_for(window);
          let (src_quads, src_rem) = src_slice.as_chunks::<4>();
          let (w_quads, w_rem) = weights.as_chunks::<4>();

          let mut a0 = [H_OUT_ROUND; 4];
          let mut a1 = [0_i32; 4];
          let mut a2 = [0_i32; 4];
          let mut a3 = [0_i32; 4];

          for (ps, ws) in src_quads.iter().zip(w_quads) {
            let w0 = i32::from(ws[0]);
            let w1 = i32::from(ws[1]);
            let w2 = i32::from(ws[2]);
            let w3 = i32::from(ws[3]);
            for c in 0..4 {
              a0[c] += i32::from(ps[0][c]) * w0;
              a1[c] += i32::from(ps[1][c]) * w1;
              a2[c] += i32::from(ps[2][c]) * w2;
              a3[c] += i32::from(ps[3][c]) * w3;
            }
          }
          for c in 0..4 {
            a0[c] += a1[c] + a2[c] + a3[c];
          }
          for (&p, &w) in src_rem.iter().zip(w_rem) {
            let w = i32::from(w);
            for c in 0..4 {
              a0[c] += i32::from(p[c]) * w;
            }
          }

          let a = (a0[3] >> H_OUT_SHIFT).clamp(0, 255);
          *dst = [
            (a0[0] >> H_OUT_SHIFT).clamp(0, a) as u8,
            (a0[1] >> H_OUT_SHIFT).clamp(0, a) as u8,
            (a0[2] >> H_OUT_SHIFT).clamp(0, a) as u8,
            a as u8,
          ];
        }
      },
    );
  }

  /// Resamples one vertical window over `start_col..src_bytes` in fixed strips (rows outside,
  /// bytes inside) so the fallback auto-vectorizes across SIMD levels and scalar targets.
  #[inline(never)]
  #[optimize(speed)]
  fn vertical_range<'a, F>(
    weights: &[i16],
    dst: &mut [i16],
    start_col: usize,
    src_bytes: usize,
    row_chunk: F,
  ) where
    F: Fn(usize, usize, usize) -> &'a [u8],
  {
    debug_assert!(start_col <= src_bytes);
    debug_assert!(dst.len() >= src_bytes);

    dispatch(
      #[inline(always)]
      || {
        let dst = &mut dst[start_col..src_bytes];

        if weights.len() == 1 && weights[0] == WEIGHT_SCALE as i16 {
          let len = dst.len();
          for (out, &s) in dst.iter_mut().zip(row_chunk(0, start_col, len)) {
            *out = i16::from(s) << INTERMEDIATE_BITS;
          }
          return;
        }

        let (dst_chunks, dst_rem) = dst.as_chunks_mut::<V_STRIP>();
        for (chunk_idx, dst_chunk) in dst_chunks.iter_mut().enumerate() {
          let col = start_col + chunk_idx * V_STRIP;
          let mut acc = [V_TO_H_ROUND; V_STRIP];
          for (row_idx, &w) in weights.iter().enumerate() {
            let w = i32::from(w);
            let src = row_chunk(row_idx, col, V_STRIP);
            for i in 0..V_STRIP {
              acc[i] += i32::from(src[i]) * w;
            }
          }
          for i in 0..V_STRIP {
            dst_chunk[i] = (acc[i] >> V_TO_H_SHIFT) as i16;
          }
        }

        if !dst_rem.is_empty() {
          let col = start_col + dst_chunks.len() * V_STRIP;
          let rem_len = dst_rem.len();
          let mut acc = [V_TO_H_ROUND; V_STRIP];
          for (row_idx, &w) in weights.iter().enumerate() {
            let w = i32::from(w);
            let src = row_chunk(row_idx, col, rem_len);
            for (a, &s) in acc[..rem_len].iter_mut().zip(src) {
              *a += i32::from(s) * w;
            }
          }
          for (out, &a) in dst_rem.iter_mut().zip(&acc[..rem_len]) {
            *out = (a >> V_TO_H_SHIFT) as i16;
          }
        }
      },
    );
  }

  #[inline(always)]
  pub(super) fn vertical_from_rows(
    weights: &[i16],
    rows: &[&[u8]],
    dst: &mut [i16],
    start_col: usize,
    src_bytes: usize,
  ) {
    vertical_range(weights, dst, start_col, src_bytes, |r, c, l| {
      &rows[r][c..c + l]
    });
  }

  #[inline(always)]
  pub(super) fn resample_contiguous_plain(
    h: &AxisTable,
    v: &AxisTable,
    src: &[u8],
    base_y: usize,
    ws: &[AxisWindow],
    out: &mut [u8],
    intermediate: &mut [i16],
  ) -> bool {
    let (src_bytes, dst_bytes) = (h.src_len as usize * 4, h.windows.len() * 4);
    for (w, out_row) in ws.iter().zip(out.chunks_exact_mut(dst_bytes)) {
      let seg_start = (w.left as usize - base_y) * src_bytes;
      let seg_end = (w.right as usize - base_y) * src_bytes;
      let seg = &src[seg_start..seg_end];
      vertical_range(v.weights_for(w), intermediate, 0, src_bytes, |r, c, l| {
        let off = r * src_bytes + c;
        &seg[off..off + l]
      });
      resample_horizontal(h, intermediate, out_row);
    }
    true
  }
}

#[cfg(target_arch = "wasm32")]
mod fallback {
  use super::*;

  /// Horizontal resample for WebAssembly: reuses the `simd128` kernel when available so
  /// production wasm carries no duplicate horizontal loop; scalar wasm uses a minimal plain loop.
  #[cfg(target_feature = "simd128")]
  #[inline(always)]
  pub(super) fn resample_horizontal(horizontal: &AxisTable, intermediate: &[i16], out: &mut [u8]) {
    let _ = simd_horizontal(horizontal, intermediate, 0, out, 1);
  }

  #[cfg(not(target_feature = "simd128"))]
  #[inline(never)]
  pub(super) fn resample_horizontal(horizontal: &AxisTable, intermediate: &[i16], out: &mut [u8]) {
    debug_assert_eq!(out.len(), horizontal.windows.len() * 4);
    let src_px = intermediate.as_chunks::<4>().0;
    let dst_px = out.as_chunks_mut::<4>().0;
    for (dst, window) in dst_px.iter_mut().zip(&horizontal.windows) {
      let mut acc = [H_OUT_ROUND; 4];
      for (&p, &w) in src_px[window.left as usize..window.right as usize]
        .iter()
        .zip(horizontal.weights_for(window))
      {
        let w = i32::from(w);
        for c in 0..4 {
          acc[c] += i32::from(p[c]) * w;
        }
      }
      let a = (acc[3] >> H_OUT_SHIFT).clamp(0, 255);
      *dst = [
        (acc[0] >> H_OUT_SHIFT).clamp(0, a) as u8,
        (acc[1] >> H_OUT_SHIFT).clamp(0, a) as u8,
        (acc[2] >> H_OUT_SHIFT).clamp(0, a) as u8,
        a as u8,
      ];
    }
  }

  /// Plain vertical resample over `start_col..src_bytes` for odd-width tails and scalar wasm.
  #[inline(never)]
  pub(super) fn vertical_from_rows(
    weights: &[i16],
    rows: &[&[u8]],
    dst: &mut [i16],
    start_col: usize,
    src_bytes: usize,
  ) {
    debug_assert!(start_col <= src_bytes);
    debug_assert!(dst.len() >= src_bytes);
    for (offset, slot) in dst[start_col..src_bytes].iter_mut().enumerate() {
      let col = start_col + offset;
      let mut acc = V_TO_H_ROUND;
      for (row, &w) in rows.iter().zip(weights) {
        acc += i32::from(row[col]) * i32::from(w);
      }
      *slot = (acc >> V_TO_H_SHIFT) as i16;
    }
  }

  #[inline(always)]
  pub(super) fn resample_contiguous_plain(
    _h: &AxisTable,
    _v: &AxisTable,
    _src: &[u8],
    _base_y: usize,
    _ws: &[AxisWindow],
    _out: &mut [u8],
    _intermediate: &mut [i16],
  ) -> bool {
    false
  }
}

use fallback::{resample_contiguous_plain, resample_horizontal, vertical_from_rows};

/// # Safety
/// Caller must ensure AVX2 support, `stride >= h.src_len * 4 + INTERMEDIATE_PAD`, `buf.len() >= 3 * stride + h.src_len * 4 + INTERMEDIATE_PAD`, and `out.len() >= h.windows.len() * 16`.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[optimize(speed)]
unsafe fn h4_avx2(h: &AxisTable, buf: &[i16], stride: usize, out: &mut [u8]) {
  // SAFETY: Caller verified AVX2, padded row lengths, output lengths, and even-padded weights.
  unsafe {
    const SHUF: [i32; 4] = [0x0908_0100, 0x0B0A_0302, 0x0D0C_0504, 0x0F0E_0706];
    let shuf = _mm256_broadcastsi128_si256(_mm_loadu_si128(SHUF.as_ptr().cast()));
    let rnd = _mm256_set1_epi32(H_OUT_ROUND);
    let (z, m) = (_mm256_setzero_si256(), _mm256_set1_epi32(255));
    let dst_bytes = h.windows.len() * 4;
    let rp = buf.as_ptr();
    let r = [rp, rp.add(stride), rp.add(stride * 2), rp.add(stride * 3)];
    let op = out.as_mut_ptr();
    let o = [
      op,
      op.add(dst_bytes),
      op.add(dst_bytes * 2),
      op.add(dst_bytes * 3),
    ];
    let cl = |a| {
      let s = _mm256_srai_epi32::<{ H_OUT_SHIFT as i32 }>(a);
      let v = _mm256_min_epi32(_mm256_max_epi32(s, z), m);
      _mm256_min_epi32(v, _mm256_shuffle_epi32::<0xFF>(v))
    };
    for (x, win) in h.windows.iter().enumerate() {
      let mut off = win.left as usize * 4;
      let mut wp = h.weights.as_ptr().add(win.weight_start);
      let (mut a01, mut a23) = (rnd, rnd);
      for _ in 0..((win.right - win.left) as usize).div_ceil(2) {
        let w = _mm256_set1_epi32(wp.cast::<i32>().read_unaligned());
        let l = |i: usize| _mm_loadu_si128(r[i].add(off).cast());
        let v01 = _mm256_inserti128_si256::<1>(_mm256_castsi128_si256(l(0)), l(1));
        let v23 = _mm256_inserti128_si256::<1>(_mm256_castsi128_si256(l(2)), l(3));
        a01 = _mm256_add_epi32(a01, _mm256_madd_epi16(_mm256_shuffle_epi8(v01, shuf), w));
        a23 = _mm256_add_epi32(a23, _mm256_madd_epi16(_mm256_shuffle_epi8(v23, shuf), w));
        off += 8;
        wp = wp.add(2);
      }
      let p16 = _mm256_packus_epi32(cl(a01), cl(a23));
      let p8 = _mm256_packus_epi16(p16, p16);
      let lo = _mm256_castsi256_si128(p8);
      let hi = _mm256_extracti128_si256::<1>(p8);
      let put = |p: *mut u8, v: i32| p.add(x * 4).cast::<i32>().write_unaligned(v);
      put(o[0], _mm_cvtsi128_si32(lo));
      put(o[1], _mm_cvtsi128_si32(hi));
      put(o[2], _mm_extract_epi32::<1>(lo));
      put(o[3], _mm_extract_epi32::<1>(hi));
    }
  }
}

/// # Safety
/// `count` must be in `1..=4`, `buf.len()` must be at least `(count - 1) * stride + h.src_len * 4 + INTERMEDIATE_PAD`, and `out.len()` must be at least `count * h.windows.len() * 4`.
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
#[inline(never)]
unsafe fn h4_wasm(h: &AxisTable, buf: &[i16], stride: usize, out: &mut [u8], count: usize) {
  // SAFETY: Caller verified `count` in `1..=4`, padded row lengths, output lengths, and even-padded weights.
  unsafe {
    // Prevent LLVM from rematerializing an 18-byte `v128.const` for each of the four accumulators.
    let rnd = i32x4_splat(core::hint::black_box(H_OUT_ROUND));
    let dst_bytes = h.windows.len() * 4;
    let r0 = buf.as_ptr();
    let r1 = r0.add(if count > 1 { stride } else { 0 });
    let r2 = r1.add(if count > 2 { stride } else { 0 });
    let r3 = r2.add(if count > 3 { stride } else { 0 });
    let o0 = out.as_mut_ptr();
    let o1 = o0.add(if count > 1 { dst_bytes } else { 0 });
    let o2 = o1.add(if count > 2 { dst_bytes } else { 0 });
    let o3 = o2.add(if count > 3 { dst_bytes } else { 0 });
    #[inline(always)]
    fn tap(v: v128, w: v128, acc: v128) -> v128 {
      let s = i16x8_shuffle::<0, 4, 1, 5, 2, 6, 3, 7>(v, v);
      i32x4_add(acc, i32x4_dot_i16x8(s, w))
    }
    for (x, win) in h.windows.iter().enumerate() {
      let mut off = win.left as usize * 4;
      let mut wp = h.weights.as_ptr().add(win.weight_start);
      let (mut a0, mut a1, mut a2, mut a3) = (rnd, rnd, rnd, rnd);
      for _ in 0..((win.right - win.left) as usize).div_ceil(2) {
        let w = i32x4_splat(wp.cast::<i32>().read_unaligned());
        a0 = tap(v128_load(r0.add(off).cast()), w, a0);
        a1 = tap(v128_load(r1.add(off).cast()), w, a1);
        a2 = tap(v128_load(r2.add(off).cast()), w, a2);
        a3 = tap(v128_load(r3.add(off).cast()), w, a3);
        off += 8;
        wp = wp.add(2);
      }
      // Shifted horizontal sums stay within `±515`, well inside `i16`, so signed `i32 -> i16`
      // followed by unsigned `i16 -> u8` narrowing is exact.
      let p01 = i16x8_narrow_i32x4(i32x4_shr(a0, H_OUT_SHIFT), i32x4_shr(a1, H_OUT_SHIFT));
      let p23 = i16x8_narrow_i32x4(i32x4_shr(a2, H_OUT_SHIFT), i32x4_shr(a3, H_OUT_SHIFT));
      let raw = u8x16_narrow_i16x8(p01, p23);
      let alpha = i8x16_shuffle::<3, 3, 3, 3, 7, 7, 7, 7, 11, 11, 11, 11, 15, 15, 15, 15>(raw, raw);
      let p8 = u8x16_min(raw, alpha);
      let ox = x * 4;
      o0.add(ox)
        .cast::<u32>()
        .write_unaligned(u32x4_extract_lane::<0>(p8));
      o1.add(ox)
        .cast::<u32>()
        .write_unaligned(u32x4_extract_lane::<1>(p8));
      o2.add(ox)
        .cast::<u32>()
        .write_unaligned(u32x4_extract_lane::<2>(p8));
      o3.add(ox)
        .cast::<u32>()
        .write_unaligned(u32x4_extract_lane::<3>(p8));
    }
  }
}

/// # Safety
/// `stride` must be at least `h.src_len * 4 + INTERMEDIATE_PAD`, `buf.len()` must be at least `3 * stride + h.src_len * 4 + INTERMEDIATE_PAD`, and `out.len()` must be at least `h.windows.len() * 16`.
#[cfg(target_arch = "aarch64")]
#[optimize(speed)]
unsafe fn h4_neon(h: &AxisTable, buf: &[i16], stride: usize, out: &mut [u8]) {
  // SAFETY: Caller verified padded row lengths, output lengths, and even-padded weights.
  unsafe {
    let (rnd, z, m) = (vdupq_n_s32(H_OUT_ROUND), vdupq_n_s32(0), vdupq_n_s32(255));
    let dst_bytes = h.windows.len() * 4;
    let rp = buf.as_ptr();
    let r = [rp, rp.add(stride), rp.add(stride * 2), rp.add(stride * 3)];
    let op = out.as_mut_ptr();
    let o = [
      op,
      op.add(dst_bytes),
      op.add(dst_bytes * 2),
      op.add(dst_bytes * 3),
    ];
    let cl = |v| {
      let c = vminq_s32(vmaxq_s32(vshrq_n_s32::<{ H_OUT_SHIFT as i32 }>(v), z), m);
      vminq_s32(c, vdupq_laneq_s32::<3>(c))
    };
    for (x, win) in h.windows.iter().enumerate() {
      let mut off = win.left as usize * 4;
      let mut wp = h.weights.as_ptr().add(win.weight_start);
      let mut a = [rnd; 4];
      for _ in 0..((win.right - win.left) as usize).div_ceil(2) {
        let (w0, w1) = (vdup_n_s16(*wp), vdup_n_s16(*wp.add(1)));
        for k in 0..4 {
          let v = vld1q_s16(r[k].add(off));
          a[k] = vmlal_s16(vmlal_s16(a[k], vget_low_s16(v), w0), vget_high_s16(v), w1);
        }
        off += 8;
        wp = wp.add(2);
      }
      let p01 = vcombine_s16(vmovn_s32(cl(a[0])), vmovn_s32(cl(a[1])));
      let p23 = vcombine_s16(vmovn_s32(cl(a[2])), vmovn_s32(cl(a[3])));
      let p8 = vreinterpretq_u32_u8(vcombine_u8(vqmovun_s16(p01), vqmovun_s16(p23)));
      let put = |p: *mut u8, v: u32| p.add(x * 4).cast::<u32>().write_unaligned(v);
      put(o[0], vgetq_lane_u32::<0>(p8));
      put(o[1], vgetq_lane_u32::<1>(p8));
      put(o[2], vgetq_lane_u32::<2>(p8));
      put(o[3], vgetq_lane_u32::<3>(p8));
    }
  }
}

/// # Safety
/// Caller must ensure AVX-512 (F/BW/DQ/VL) support, `rows.len() >= w4.len() * 2`, every row in `rows` has length at least `len`, and `dst.len() >= 3 * stride + len` with `stride >= len`.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f,avx512bw,avx512dq,avx512vl")]
#[optimize(speed)]
unsafe fn v4_avx512(
  rows: &[&[u8]],
  w4: &[[i16; 8]],
  dst: &mut [i16],
  stride: usize,
  len: usize,
) -> usize {
  let mut col = 0;
  // SAFETY: Caller verified AVX-512 support and that all row and output slices cover `len`.
  unsafe {
    let r = _mm512_set1_epi32(V_TO_H_ROUND);
    let dp = dst.as_mut_ptr();
    let d = [dp, dp.add(stride), dp.add(stride * 2), dp.add(stride * 3)];
    while col + 32 <= len {
      let (mut lo, mut hi) = ([r; 4], [r; 4]);
      for (p, ws) in w4.iter().enumerate() {
        let x = _mm256_loadu_si256(rows.get_unchecked(2 * p).as_ptr().add(col).cast());
        let y = _mm256_loadu_si256(rows.get_unchecked(2 * p + 1).as_ptr().add(col).cast());
        let pl = _mm512_cvtepu8_epi16(_mm256_unpacklo_epi8(x, y));
        let ph = _mm512_cvtepu8_epi16(_mm256_unpackhi_epi8(x, y));
        for k in 0..4 {
          let w = pack_pair(ws[2 * k], ws[2 * k + 1]);
          if w != 0 {
            let wv = _mm512_set1_epi32(w);
            lo[k] = _mm512_add_epi32(lo[k], _mm512_madd_epi16(pl, wv));
            hi[k] = _mm512_add_epi32(hi[k], _mm512_madd_epi16(ph, wv));
          }
        }
      }
      for k in 0..4 {
        let q0 = _mm512_cvtepi32_epi16(_mm512_srai_epi32::<V_TO_H_SHIFT>(lo[k]));
        let q1 = _mm512_cvtepi32_epi16(_mm512_srai_epi32::<V_TO_H_SHIFT>(hi[k]));
        let dst = d[k].add(col);
        _mm256_storeu_si256(dst.cast(), _mm256_permute2x128_si256::<0x20>(q0, q1));
        let hi_q = _mm256_permute2x128_si256::<0x31>(q0, q1);
        _mm256_storeu_si256(dst.add(16).cast(), hi_q);
      }
      col += 32;
    }
  }
  col
}

/// # Safety
/// Caller must ensure AVX2 support, `rows.len() >= w4.len() * 2`, every row in `rows` has length at least `len`, and `dst.len() >= 3 * stride + len` with `stride >= len`.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[optimize(speed)]
unsafe fn v4_avx2(
  rows: &[&[u8]],
  w4: &[[i16; 8]],
  dst: &mut [i16],
  stride: usize,
  len: usize,
) -> usize {
  let mut col = 0;
  // SAFETY: Caller verified AVX2 support and that all row and output slices cover `len`.
  unsafe {
    let r = _mm256_set1_epi32(V_TO_H_ROUND);
    let dp = dst.as_mut_ptr();
    let d = [dp, dp.add(stride), dp.add(stride * 2), dp.add(stride * 3)];
    let st = |dst: *mut i16, a, b| {
      let sa = _mm256_srai_epi32::<{ V_TO_H_SHIFT as i32 }>(a);
      let sb = _mm256_srai_epi32::<{ V_TO_H_SHIFT as i32 }>(b);
      let p = _mm256_permute4x64_epi64::<0xD8>(_mm256_packs_epi32(sa, sb));
      _mm256_storeu_si256(dst.cast(), p);
    };
    while col + 32 <= len {
      for (k0, k1) in [(0, 1), (2, 3)] {
        let (mut s0, mut s1) = ([r; 4], [r; 4]);
        for (p, ws) in w4.iter().enumerate() {
          let w0 = pack_pair(ws[2 * k0], ws[2 * k0 + 1]);
          let w1 = pack_pair(ws[2 * k1], ws[2 * k1 + 1]);
          if (w0 | w1) == 0 {
            continue;
          }
          let r0 = rows.get_unchecked(2 * p).as_ptr().add(col);
          let r1 = rows.get_unchecked(2 * p + 1).as_ptr().add(col);
          let ld = |q: *const u8| _mm_loadu_si128(q.cast());
          let (x0, y0, x1, y1) = (ld(r0), ld(r1), ld(r0.add(16)), ld(r1.add(16)));
          let ps = [
            _mm256_cvtepu8_epi16(_mm_unpacklo_epi8(x0, y0)),
            _mm256_cvtepu8_epi16(_mm_unpackhi_epi8(x0, y0)),
            _mm256_cvtepu8_epi16(_mm_unpacklo_epi8(x1, y1)),
            _mm256_cvtepu8_epi16(_mm_unpackhi_epi8(x1, y1)),
          ];
          for (s, w) in [(&mut s0, w0), (&mut s1, w1)] {
            if w != 0 {
              let wv = _mm256_set1_epi32(w);
              for i in 0..4 {
                s[i] = _mm256_add_epi32(s[i], _mm256_madd_epi16(ps[i], wv));
              }
            }
          }
        }
        for (k, s) in [(k0, s0), (k1, s1)] {
          st(d[k].add(col), s[0], s[1]);
          st(d[k].add(col + 16), s[2], s[3]);
        }
      }
      col += 32;
    }
  }
  col
}

/// # Safety
/// `count` must be in `1..=4`, `len >= 4`, `stride >= len.max(8)`, `rows.len() >= w4.len() * 2`, every row in `rows` must have length at least `len`, and `dst.len() >= count * stride`.
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
unsafe fn v4_wasm(
  rows: &[&[u8]],
  w4: &[[i16; 8]],
  dst: &mut [i16],
  stride: usize,
  len: usize,
  count: usize,
) -> usize {
  // SAFETY: Caller verified `count` in `1..=4`, `len >= 4`, `stride >= len.max(8)`, and that all row and output slices cover the accesses.
  unsafe {
    let d0 = dst.as_mut_ptr();
    let d1 = d0.add(if count > 1 { stride } else { 0 });
    let d2 = d1.add(if count > 2 { stride } else { 0 });
    let d3 = d2.add(if count > 3 { stride } else { 0 });
    // Prevent LLVM from rematerializing an 18-byte `v128.const` for each of the eight accumulators.
    let r = i32x4_splat(core::hint::black_box(V_TO_H_ROUND));
    #[inline(always)]
    fn step(w: i32, pl: v128, ph: v128, lo: &mut v128, hi: &mut v128) {
      if w != 0 {
        let wv = i32x4_splat(w);
        *lo = i32x4_add(*lo, i32x4_dot_i16x8(pl, wv));
        *hi = i32x4_add(*hi, i32x4_dot_i16x8(ph, wv));
      }
    }
    #[inline(always)]
    fn narrow_row(lo: v128, hi: v128) -> v128 {
      i16x8_narrow_i32x4(i32x4_shr(lo, V_TO_H_SHIFT), i32x4_shr(hi, V_TO_H_SHIFT))
    }
    let mut col = 0;
    loop {
      let (mut l0, mut l1, mut l2, mut l3) = (r, r, r, r);
      let (mut h0, mut h1, mut h2, mut h3) = (r, r, r, r);
      for (p, ws) in w4.iter().enumerate() {
        let p0 = rows.get_unchecked(2 * p).as_ptr().add(col);
        let p1 = rows.get_unchecked(2 * p + 1).as_ptr().add(col);
        let (x, y) = if len >= 8 {
          (v128_load64_zero(p0.cast()), v128_load64_zero(p1.cast()))
        } else {
          (v128_load32_zero(p0.cast()), v128_load32_zero(p1.cast()))
        };
        let xy = i8x16_shuffle::<0, 16, 1, 17, 2, 18, 3, 19, 4, 20, 5, 21, 6, 22, 7, 23>(x, y);
        let (pl, ph) = (u16x8_extend_low_u8x16(xy), u16x8_extend_high_u8x16(xy));
        let wp = ws.as_ptr().cast::<i32>();
        step(wp.read_unaligned(), pl, ph, &mut l0, &mut h0);
        step(wp.add(1).read_unaligned(), pl, ph, &mut l1, &mut h1);
        step(wp.add(2).read_unaligned(), pl, ph, &mut l2, &mut h2);
        step(wp.add(3).read_unaligned(), pl, ph, &mut l3, &mut h3);
      }
      // Write in reverse row order so inactive tail slots (`d_k == d_{count-1}`) are overwritten by the last live row.
      v128_store(d3.add(col).cast(), narrow_row(l3, h3));
      v128_store(d2.add(col).cast(), narrow_row(l2, h2));
      v128_store(d1.add(col).cast(), narrow_row(l1, h1));
      v128_store(d0.add(col).cast(), narrow_row(l0, h0));
      if col + 8 >= len {
        break;
      }
      col = (col + 8).min(len - 8);
    }
    len
  }
}

/// # Safety
/// `rows.len()` must be at least `w4.len() * 2`, every row in `rows` must have length at least `len`, and `dst.len() >= 3 * stride + len` with `stride >= len`.
#[cfg(target_arch = "aarch64")]
#[optimize(speed)]
unsafe fn v4_neon(
  rows: &[&[u8]],
  w4: &[[i16; 8]],
  dst: &mut [i16],
  stride: usize,
  len: usize,
) -> usize {
  let mut col = 0;
  // SAFETY: Caller verified that all row and output slices cover `len`.
  unsafe {
    let r = vdupq_n_s32(V_TO_H_ROUND);
    let dp = dst.as_mut_ptr();
    let d = [dp, dp.add(stride), dp.add(stride * 2), dp.add(stride * 3)];
    while col + 8 <= len {
      let (mut lo, mut hi) = ([r; 4], [r; 4]);
      for (p, ws) in w4.iter().enumerate() {
        let ld = |q: &[u8]| vreinterpretq_s16_u16(vmovl_u8(vld1_u8(q.as_ptr().add(col))));
        let x = ld(rows.get_unchecked(2 * p));
        let y = ld(rows.get_unchecked(2 * p + 1));
        for k in 0..4 {
          let (w0, w1) = (ws[2 * k], ws[2 * k + 1]);
          if (w0 | w1) != 0 {
            let (v0, v1) = (vdup_n_s16(w0), vdup_n_s16(w1));
            lo[k] = vmlal_s16(vmlal_s16(lo[k], vget_low_s16(x), v0), vget_low_s16(y), v1);
            hi[k] = vmlal_s16(vmlal_s16(hi[k], vget_high_s16(x), v0), vget_high_s16(y), v1);
          }
        }
      }
      for k in 0..4 {
        let ql = vshrn_n_s32::<{ V_TO_H_SHIFT as i32 }>(lo[k]);
        let qh = vshrn_n_s32::<{ V_TO_H_SHIFT as i32 }>(hi[k]);
        vst1q_s16(d[k].add(col), vcombine_s16(ql, qh));
      }
      col += 8;
    }
  }
  col
}

#[cfg(target_arch = "x86_64")]
#[inline(always)]
fn simd_rows(
  rows: &[&[u8]],
  w4: &[[i16; 8]],
  buf: &mut [i16],
  stride: usize,
  len: usize,
  count: usize,
) -> usize {
  let level = Level::detect();
  if level == Level::Baseline || count != 4 {
    return 0;
  }
  debug_assert!(stride >= len);
  let rows = &rows[..w4.len() * 2];
  for row in rows {
    let _ = &row[..len];
  }
  let _ = &buf[..stride][..len];
  let _ = &buf[..3 * stride + len];
  match level {
    // SAFETY: AVX-512 detected and row and intermediate slice lengths verified above.
    Level::Avx512 => unsafe { v4_avx512(rows, w4, buf, stride, len) },
    // SAFETY: AVX2 detected and row and intermediate slice lengths verified above.
    Level::Avx2 => unsafe { v4_avx2(rows, w4, buf, stride, len) },
    Level::Baseline => 0,
  }
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
#[inline(always)]
fn simd_rows(
  rows: &[&[u8]],
  w4: &[[i16; 8]],
  buf: &mut [i16],
  stride: usize,
  len: usize,
  count: usize,
) -> usize {
  let min_stride = len.max(8);
  assert!(count != 0 && count <= 4 && len >= 4 && stride >= min_stride);
  let rows = &rows[..w4.len() * 2];
  for row in rows {
    let _ = &row[..len];
  }
  let _ = &buf[..count * stride];
  // SAFETY: `count` in `1..=4`, `len >= 4`, `stride >= len.max(8)`, and row/buffer lengths verified above.
  unsafe { v4_wasm(rows, w4, buf, stride, len, count) }
}

#[cfg(target_arch = "aarch64")]
#[inline(always)]
fn simd_rows(
  rows: &[&[u8]],
  w4: &[[i16; 8]],
  buf: &mut [i16],
  stride: usize,
  len: usize,
  count: usize,
) -> usize {
  if count != 4 {
    return 0;
  }
  debug_assert!(stride >= len);
  let rows = &rows[..w4.len() * 2];
  for row in rows {
    let _ = &row[..len];
  }
  let _ = &buf[..stride][..len];
  let _ = &buf[..3 * stride + len];
  // SAFETY: Row and intermediate slice lengths verified above.
  unsafe { v4_neon(rows, w4, buf, stride, len) }
}

#[cfg(not(any(
  target_arch = "x86_64",
  target_arch = "aarch64",
  all(target_arch = "wasm32", target_feature = "simd128"),
)))]
#[inline(always)]
fn simd_rows(
  _rows: &[&[u8]],
  _w4: &[[i16; 8]],
  _buf: &mut [i16],
  _stride: usize,
  _len: usize,
  _count: usize,
) -> usize {
  0
}

#[cfg(target_arch = "x86_64")]
#[inline(always)]
fn simd_horizontal(
  h: &AxisTable,
  buf: &[i16],
  stride: usize,
  out: &mut [u8],
  count: usize,
) -> bool {
  if Level::detect() < Level::Avx2 || count != 4 {
    return false;
  }
  let min_row = h.src_len as usize * 4 + INTERMEDIATE_PAD;
  let dst_bytes = h.windows.len() * 4;
  debug_assert!(stride >= min_row);
  let _ = &buf[..stride][..min_row];
  let _ = &buf[..3 * stride + min_row];
  let _ = &out[..4 * dst_bytes];
  // SAFETY: AVX2 detected; padded row lengths and output lengths verified above, and `AxisTable` pads weights to even lengths.
  unsafe { h4_avx2(h, buf, stride, out) };
  true
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
#[inline(always)]
fn simd_horizontal(
  h: &AxisTable,
  buf: &[i16],
  stride: usize,
  out: &mut [u8],
  count: usize,
) -> bool {
  let min_row = h.src_len as usize * 4 + INTERMEDIATE_PAD;
  let dst_bytes = h.windows.len() * 4;
  assert!(count != 0 && count <= 4 && (count == 1 || stride >= min_row));
  let _ = &buf[..(count - 1) * stride + min_row];
  let _ = &out[..count * dst_bytes];
  // SAFETY: `count` in `1..=4`, padded row lengths and output lengths verified above, and `AxisTable` pads weights to even lengths.
  unsafe { h4_wasm(h, buf, stride, out, count) };
  true
}

#[cfg(target_arch = "aarch64")]
#[inline(always)]
fn simd_horizontal(
  h: &AxisTable,
  buf: &[i16],
  stride: usize,
  out: &mut [u8],
  count: usize,
) -> bool {
  if count != 4 {
    return false;
  }
  let min_row = h.src_len as usize * 4 + INTERMEDIATE_PAD;
  let dst_bytes = h.windows.len() * 4;
  debug_assert!(stride >= min_row);
  let _ = &buf[..stride][..min_row];
  let _ = &buf[..3 * stride + min_row];
  let _ = &out[..4 * dst_bytes];
  // SAFETY: Padded row lengths and output lengths verified above, and `AxisTable` pads weights to even lengths.
  unsafe { h4_neon(h, buf, stride, out) };
  true
}

#[cfg(not(any(
  target_arch = "x86_64",
  target_arch = "aarch64",
  all(target_arch = "wasm32", target_feature = "simd128"),
)))]
#[inline(always)]
fn simd_horizontal(
  _h: &AxisTable,
  _buf: &[i16],
  _stride: usize,
  _out: &mut [u8],
  _count: usize,
) -> bool {
  false
}

#[cfg(target_arch = "x86_64")]
#[inline(always)]
fn has_simd_batch() -> bool {
  Level::detect() >= Level::Avx2
}

#[cfg(any(
  target_arch = "aarch64",
  all(target_arch = "wasm32", target_feature = "simd128"),
))]
#[inline(always)]
fn has_simd_batch() -> bool {
  true
}

#[cfg(not(any(
  target_arch = "x86_64",
  target_arch = "aarch64",
  all(target_arch = "wasm32", target_feature = "simd128"),
)))]
#[inline(always)]
fn has_simd_batch() -> bool {
  false
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
#[inline(always)]
fn can_simd_batch(_count: usize) -> bool {
  true
}

#[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
#[inline(always)]
fn can_simd_batch(count: usize) -> bool {
  count == 4 && has_simd_batch()
}

/// Chooses how many consecutive output rows (`1..=4`) to process in one batch and returns their
/// combined source span `[min_left, max_right)`.
///
/// Stops before widening the combined source span past the sum of individual window taps so
/// sparse downscales (such as `Pixelated` shrinks) do not buffer or scan empty gaps between rows.
fn next_batch(windows: &[AxisWindow]) -> (usize, u32, u32) {
  let Some(first) = windows.first() else {
    return (0, 0, 0);
  };
  let mut min_left = first.left;
  let mut max_right = first.right;
  if !has_simd_batch() {
    return (1, min_left, max_right);
  }
  let mut taps = (max_right - min_left) as usize;
  let mut count = 1;
  let limit = windows.len().min(4);
  while count < limit {
    let window = &windows[count];
    let next_left = min_left.min(window.left);
    let next_right = max_right.max(window.right);
    let next_taps = taps + (window.right - window.left) as usize;
    if (next_right - next_left) as usize > next_taps {
      break;
    }
    min_left = next_left;
    max_right = next_right;
    taps = next_taps;
    count += 1;
  }
  (count, min_left, max_right)
}

#[cfg(test)]
fn batch_len(windows: &[AxisWindow]) -> usize {
  next_batch(windows).0
}

#[inline(never)]
#[cfg_attr(not(target_arch = "wasm32"), optimize(speed))]
fn resample_batch(
  h: &AxisTable,
  v: &AxisTable,
  ws: &[AxisWindow],
  min_left: u32,
  rows: &mut Vec<&[u8]>,
  intermediate: &mut Vec<i16>,
  out: &mut [u8],
) {
  let count = ws.len().min(4);
  if count == 0 {
    return;
  }
  let ws = &ws[..count];
  let (src_bytes, dst_bytes) = (h.src_len as usize * 4, h.windows.len() * 4);
  let row_stride = src_bytes + INTERMEDIATE_PAD;
  debug_assert!(out.len() >= count * dst_bytes);
  let out = &mut out[..count * dst_bytes];

  if !can_simd_batch(count) {
    if intermediate.len() < row_stride {
      intermediate.resize(row_stride, 0);
    }
    let row_buf = &mut intermediate[..row_stride];
    for (w, out_row) in ws.iter().zip(out.chunks_exact_mut(dst_bytes)) {
      let row_off = (w.left - min_left) as usize;
      let w_rows = &rows[row_off..row_off + (w.right - w.left) as usize];
      vertical_from_rows(v.weights_for(w), w_rows, row_buf, 0, src_bytes);
      resample_horizontal(h, row_buf, out_row);
    }
    return;
  }

  if (rows.len() & 1) != 0
    && let Some(&last) = rows.last()
  {
    rows.push(last);
  }
  let pairs = rows.len() / 2;
  let buf_len = count * row_stride;
  intermediate.truncate(buf_len);
  intermediate.resize(buf_len + pairs * 8, 0);
  let (buf, w4_raw) = intermediate.split_at_mut(buf_len);
  for (k, w) in ws.iter().enumerate() {
    let base = (w.left - min_left) as usize;
    for (i, &weight) in v.weights_for(w).iter().enumerate() {
      let y = base + i;
      if let Some(slot) = w4_raw.get_mut((y & !1) * 4 + k * 2 + (y & 1)) {
        *slot = weight;
      }
    }
  }
  let w4 = w4_raw.as_chunks::<8>().0;
  let start_col = simd_rows(rows, w4, buf, row_stride, src_bytes, count);
  if start_col < src_bytes {
    for (k, w) in ws.iter().enumerate() {
      let row_off = (w.left - min_left) as usize;
      let w_rows = &rows[row_off..row_off + (w.right - w.left) as usize];
      let dst = &mut buf[k * row_stride..(k + 1) * row_stride];
      vertical_from_rows(v.weights_for(w), w_rows, dst, start_col, src_bytes);
    }
  }
  if !simd_horizontal(h, buf, row_stride, out, count) {
    for (k, out_row) in out.chunks_exact_mut(dst_bytes).enumerate() {
      resample_horizontal(h, &buf[k * row_stride..(k + 1) * row_stride], out_row);
    }
  }
  intermediate.truncate(buf_len);
}

/// Adds one source row into each currently active vertical accumulator.
#[cfg(any(feature = "png", test))]
#[inline(never)]
#[cfg_attr(not(target_arch = "wasm32"), optimize(speed))]
#[cfg_attr(target_arch = "wasm32", optimize(size))]
fn accumulate_active_rows(
  active: &mut VecDeque<(usize, Box<[i32]>)>,
  vertical: &AxisTable,
  row_idx: u32,
  row: &[u8],
) {
  dispatch(
    #[inline(always)]
    || {
      for (out_y, acc) in active.iter_mut() {
        let window = &vertical.windows[*out_y];
        let w = i32::from(vertical.weights[window.weight_start + (row_idx - window.left) as usize]);
        if w != 0 {
          for (a, &s) in acc.iter_mut().zip(row) {
            *a += i32::from(s) * w;
          }
        }
      }
    },
  );
}

/// Lazily allocated vertical buffer: keeps raw rows for small windows and running sums for strong
/// vertical shrinks so held memory stays bounded and grows only as rows arrive.
#[cfg(any(feature = "png", test))]
enum VerticalState {
  Ring {
    rows: VecDeque<Box<[u8]>>,
    spare: Vec<Box<[u8]>>,
    start: u32,
  },
  Accumulators {
    active: VecDeque<(usize, Box<[i32]>)>,
    spare: Vec<Box<[i32]>>,
    next_activate: usize,
  },
}

/// Takes premultiplied source rows in order and yields each target row once its window is full.
#[cfg(any(feature = "png", test))]
pub(crate) struct StreamResampler {
  native_height: u32,
  target_width: u32,
  target_height: u32,
  src_row_bytes: usize,
  dst_row_bytes: usize,
  horizontal: AxisTable,
  vertical: AxisTable,
  state: VerticalState,
  intermediate: Vec<i16>,
  rows_pushed: u32,
  next_target_row: u32,
  output: Vec<u8>,
}

#[cfg(any(feature = "png", test))]
impl StreamResampler {
  #[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
  pub(crate) fn new(
    (native_width, native_height): (u32, u32),
    (target_width, target_height): (u32, u32),
    algorithm: ImageScalingAlgorithm,
  ) -> Option<Self> {
    if native_width == 0
      || native_height == 0
      || target_width == 0
      || target_height == 0
      || !within_raster_pixel_budget(native_width, native_height)
      || !within_raster_pixel_budget(target_width, target_height)
    {
      return None;
    }

    let src_row_bytes = (native_width as usize).checked_mul(4)?;
    src_row_bytes.checked_add(INTERMEDIATE_PAD)?;
    let dst_row_bytes = (target_width as usize).checked_mul(4)?;
    dst_row_bytes.checked_mul(target_height as usize)?;

    let (kernel, support) = filter(algorithm);
    let horizontal = AxisTable::new(native_width, target_width, kernel, support);
    let vertical = AxisTable::new(native_height, target_height, kernel, support);

    let use_accumulators = vertical.monotone_windows
      && vertical
        .max_active
        .checked_mul(4)
        .is_some_and(|acc_equiv_rows| acc_equiv_rows < vertical.ring_rows)
      && src_row_bytes.checked_mul(size_of::<i32>()).is_some();

    let state = if use_accumulators {
      VerticalState::Accumulators {
        active: VecDeque::new(),
        spare: Vec::new(),
        next_activate: 0,
      }
    } else {
      VerticalState::Ring {
        rows: VecDeque::new(),
        spare: Vec::new(),
        start: 0,
      }
    };

    Some(Self {
      native_height,
      target_width,
      target_height,
      src_row_bytes,
      dst_row_bytes,
      horizontal,
      vertical,
      state,
      intermediate: Vec::new(),
      rows_pushed: 0,
      next_target_row: 0,
      output: Vec::new(),
    })
  }

  pub(crate) fn push_row(&mut self, row: &[u8]) {
    if self.rows_pushed >= self.native_height || self.next_target_row >= self.target_height {
      return;
    }

    let src_row_bytes = self.src_row_bytes;
    debug_assert_eq!(row.len(), src_row_bytes);
    let src_row = &row[..src_row_bytes];

    let row_idx = self.rows_pushed;
    self.rows_pushed += 1;

    match &mut self.state {
      VerticalState::Ring { rows, spare, start } => {
        let retain_from = self.vertical.windows[self.next_target_row as usize].retain_from;
        if rows.is_empty() && row_idx < retain_from {
          return;
        }
        if rows.is_empty() {
          *start = row_idx;
        }

        let mut stored = spare
          .pop()
          .unwrap_or_else(|| vec![0_u8; src_row_bytes].into_boxed_slice());
        stored.copy_from_slice(src_row);
        rows.push_back(stored);

        while self.next_target_row < self.target_height {
          let out_y = self.next_target_row as usize;
          let (count, min_left, max_right) = next_batch(&self.vertical.windows[out_y..]);
          let ws = &self.vertical.windows[out_y..out_y + count];
          if max_right > self.rows_pushed {
            break;
          }
          if self.output.is_empty() {
            self
              .output
              .resize(self.dst_row_bytes * self.target_height as usize, 0);
          }
          let win_start = (min_left - *start) as usize;
          let span = (max_right - min_left) as usize;
          let mut batch_rows = Vec::new();
          let mut idx = win_start;
          while idx < win_start + span {
            batch_rows.push(rows[idx].as_ref());
            idx += 1;
          }
          let out_start = out_y * self.dst_row_bytes;
          let out_slice = &mut self.output[out_start..out_start + count * self.dst_row_bytes];
          resample_batch(
            &self.horizontal,
            &self.vertical,
            ws,
            min_left,
            &mut batch_rows,
            &mut self.intermediate,
            out_slice,
          );
          self.next_target_row += count as u32;

          if self.next_target_row < self.target_height {
            let next_retain = self.vertical.windows[self.next_target_row as usize].retain_from;
            while *start < next_retain {
              let Some(old) = rows.pop_front() else {
                break;
              };
              spare.push(old);
              *start += 1;
            }
          } else {
            rows.clear();
            spare.clear();
          }
        }
      }
      VerticalState::Accumulators {
        active,
        spare,
        next_activate,
      } => {
        let target_height = self.target_height as usize;
        while *next_activate < target_height
          && self.vertical.windows[*next_activate].left <= row_idx
        {
          let mut buf = spare
            .pop()
            .unwrap_or_else(|| vec![V_TO_H_ROUND; src_row_bytes].into_boxed_slice());
          buf.fill(V_TO_H_ROUND);
          active.push_back((*next_activate, buf));
          *next_activate += 1;
        }

        if !active.is_empty() {
          accumulate_active_rows(active, &self.vertical, row_idx, src_row);
        }

        let mut ready_count = 0_usize;
        for &(out_y, _) in active.iter() {
          if self.vertical.windows[out_y].right <= self.rows_pushed {
            ready_count += 1;
          } else {
            break;
          }
        }

        if ready_count > 0 {
          if self.intermediate.is_empty() {
            self
              .intermediate
              .resize(src_row_bytes + INTERMEDIATE_PAD, 0);
          }
          if self.output.is_empty() {
            self.output.resize(self.dst_row_bytes * target_height, 0);
          }

          for _ in 0..ready_count {
            let Some((out_y, acc)) = active.pop_front() else {
              break;
            };
            debug_assert_eq!(out_y, self.next_target_row as usize);
            let out_start = out_y * self.dst_row_bytes;
            let out_row = &mut self.output[out_start..out_start + self.dst_row_bytes];
            for (dst, &a) in self.intermediate[..src_row_bytes].iter_mut().zip(&acc) {
              *dst = (a >> V_TO_H_SHIFT) as i16;
            }
            resample_horizontal(&self.horizontal, &self.intermediate, out_row);
            self.next_target_row += 1;
            if *next_activate < target_height {
              spare.push(acc);
            }
          }
          if *next_activate >= target_height {
            spare.clear();
          }
        }
      }
    }
  }

  /// The resampled image, or `None` if the stream ended before every target
  /// row's window was filled.
  pub(crate) fn finish(self) -> Option<ImageBuffer> {
    if self.next_target_row != self.target_height {
      return None;
    }
    ImageBuffer::from_premultiplied_rgba(self.output, self.target_width, self.target_height)
  }

  /// Bytes currently held by the vertical row or accumulator storage, intermediate row, and output.
  #[cfg(test)]
  fn held_buffer_bytes(&self) -> usize {
    let vertical_bytes = match &self.state {
      VerticalState::Ring { rows, spare, .. } => {
        rows.iter().map(|r| r.len()).sum::<usize>() + spare.iter().map(|r| r.len()).sum::<usize>()
      }
      VerticalState::Accumulators { active, spare, .. } => {
        (active.iter().map(|(_, a)| a.len()).sum::<usize>()
          + spare.iter().map(|a| a.len()).sum::<usize>())
          * size_of::<i32>()
      }
    };
    vertical_bytes + self.intermediate.len() * size_of::<i16>() + self.output.len()
  }
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
fn resample_contiguous(
  h: &AxisTable,
  v: &AxisTable,
  src: &[u8],
  base_y: usize,
  windows: &[AxisWindow],
  out: &mut [u8],
  intermediate: &mut Vec<i16>,
) {
  let (src_bytes, dst_bytes) = (h.src_len as usize * 4, h.windows.len() * 4);
  let row_stride = src_bytes + INTERMEDIATE_PAD;
  let mut rows = Vec::new();
  let mut offset = 0;
  while offset < windows.len() {
    let (count, min_left, max_right) = next_batch(&windows[offset..]);
    let ws = &windows[offset..offset + count];
    let out_chunk = &mut out[offset * dst_bytes..(offset + count) * dst_bytes];
    if !can_simd_batch(count) {
      if intermediate.len() < row_stride {
        intermediate.resize(row_stride, 0);
      }
      if resample_contiguous_plain(
        h,
        v,
        src,
        base_y,
        ws,
        out_chunk,
        &mut intermediate[..row_stride],
      ) {
        offset += count;
        continue;
      }
    }
    rows.clear();
    let mut off = (min_left as usize - base_y) * src_bytes;
    for _ in min_left..max_right {
      rows.push(&src[off..off + src_bytes]);
      off += src_bytes;
    }
    resample_batch(h, v, ws, min_left, &mut rows, intermediate, out_chunk);
    offset += count;
  }
}

/// Resamples a whole premultiplied RGBA buffer in one call.
pub(crate) fn resample_premultiplied(
  data: &[u8],
  source: (u32, u32),
  target: (u32, u32),
  algorithm: ImageScalingAlgorithm,
) -> Option<ImageBuffer> {
  let (native_width, native_height) = source;
  let (target_width, target_height) = target;
  if native_width == 0 || native_height == 0 || target_width == 0 || target_height == 0 {
    return None;
  }

  let src_row_bytes = (native_width as usize).checked_mul(4)?;
  src_row_bytes.checked_add(INTERMEDIATE_PAD)?;
  let expected_len = src_row_bytes.checked_mul(native_height as usize)?;
  if data.len() != expected_len {
    return None;
  }

  let dst_row_bytes = (target_width as usize).checked_mul(4)?;
  let output_len = dst_row_bytes.checked_mul(target_height as usize)?;

  let (kernel, support) = filter(algorithm);
  let horizontal = AxisTable::new(native_width, target_width, kernel, support);
  let vertical = AxisTable::new(native_height, target_height, kernel, support);
  let mut output = vec![0_u8; output_len];

  #[cfg(feature = "rayon")]
  if (target_width as usize).saturating_mul(target_height as usize) >= PARALLEL_PIXELS
    && target_height as usize >= BAND_ROWS
  {
    output
      .par_chunks_mut(BAND_ROWS * dst_row_bytes)
      .enumerate()
      .for_each_init(Vec::new, |intermediate, (band, out_band)| {
        let start_y = band * BAND_ROWS;
        let rows = out_band.len() / dst_row_bytes;
        resample_contiguous(
          &horizontal,
          &vertical,
          data,
          0,
          &vertical.windows[start_y..start_y + rows],
          out_band,
          intermediate,
        );
      });
    return ImageBuffer::from_premultiplied_rgba(output, target_width, target_height);
  }

  let mut intermediate = Vec::new();
  resample_contiguous(
    &horizontal,
    &vertical,
    data,
    0,
    &vertical.windows,
    &mut output,
    &mut intermediate,
  );
  ImageBuffer::from_premultiplied_rgba(output, target_width, target_height)
}

#[cfg(any(feature = "jpeg", test))]
struct BandScratch<S> {
  state: S,
  intermediate: Vec<i16>,
  src_buf: Vec<u8>,
  cached_start: usize,
  cached_end: usize,
  acc: Vec<i32>,
}

/// Resamples a premultiplied RGBA image whose source rows are generated on demand in bands,
/// avoiding allocation of a full-resolution intermediate RGBA buffer.
///
/// Output is byte-identical to [`resample_premultiplied`] for every thread count.
#[cfg(any(feature = "jpeg", test))]
#[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
pub(crate) fn resample_generated<S, Init, Make>(
  source: (u32, u32),
  target: (u32, u32),
  algorithm: ImageScalingAlgorithm,
  init: Init,
  make_band: Make,
) -> Option<ImageBuffer>
where
  Init: Fn() -> S + Sync,
  Make: Fn(&mut S, usize, usize, &mut [u8]) + Sync,
{
  let (native_width, native_height) = source;
  let (target_width, target_height) = target;
  if native_width == 0 || native_height == 0 || target_width == 0 || target_height == 0 {
    return None;
  }

  let src_row_bytes = (native_width as usize).checked_mul(4)?;
  let row_stride = src_row_bytes.checked_add(INTERMEDIATE_PAD)?;
  src_row_bytes.checked_mul(native_height as usize)?;
  let dst_row_bytes = (target_width as usize).checked_mul(4)?;
  let output_len = dst_row_bytes.checked_mul(target_height as usize)?;

  let (kernel, support) = filter(algorithm);
  let horizontal = AxisTable::new(native_width, target_width, kernel, support);
  let vertical = AxisTable::new(native_height, target_height, kernel, support);
  let mut output = vec![0_u8; output_len];

  let make_scratch = || BandScratch {
    state: init(),
    intermediate: Vec::new(),
    src_buf: Vec::new(),
    cached_start: 0,
    cached_end: 0,
    acc: Vec::new(),
  };

  let render_band = |start_y: usize, out_band: &mut [u8], scratch: &mut BandScratch<S>| {
    let band_rows = out_band.len() / dst_row_bytes;
    if band_rows == 0 {
      return;
    }
    let windows = &vertical.windows[start_y..start_y + band_rows];
    let mut offset_y = 0_usize;

    while offset_y < band_rows {
      let mut chunk_end = offset_y;
      let mut chunk_left = u32::MAX;
      let mut chunk_right = 0_u32;

      while chunk_end < band_rows {
        let window = &windows[chunk_end];
        let next_left = chunk_left.min(window.left);
        let next_right = chunk_right.max(window.right);
        let next_span = (next_right - next_left) as usize;
        if let Some(next_bytes) = next_span.checked_mul(src_row_bytes)
          && next_bytes <= MAX_BAND_SRC_BYTES
        {
          chunk_left = next_left;
          chunk_right = next_right;
          chunk_end += 1;
        } else {
          break;
        }
      }

      if chunk_end > offset_y {
        let band_left = chunk_left as usize;
        let band_right = chunk_right as usize;
        let band_bytes = (band_right - band_left) * src_row_bytes;

        if scratch.cached_start <= band_left && band_right <= scratch.cached_end {
          // All source rows for this sub-chunk are already cached in `scratch.src_buf`.
        } else if scratch.cached_end > band_left
          && scratch.cached_start <= band_left
          && scratch.cached_end < band_right
        {
          let keep = scratch.cached_end - band_left;
          let keep_bytes = keep * src_row_bytes;
          let src_off = (band_left - scratch.cached_start) * src_row_bytes;
          scratch
            .src_buf
            .copy_within(src_off..src_off + keep_bytes, 0);
          scratch.src_buf.resize(band_bytes, 0);
          make_band(
            &mut scratch.state,
            scratch.cached_end,
            band_right,
            &mut scratch.src_buf[keep_bytes..band_bytes],
          );
          scratch.cached_start = band_left;
          scratch.cached_end = band_right;
        } else {
          scratch.src_buf.resize(band_bytes, 0);
          make_band(
            &mut scratch.state,
            band_left,
            band_right,
            &mut scratch.src_buf[..band_bytes],
          );
          scratch.cached_start = band_left;
          scratch.cached_end = band_right;
        }

        let out_slice = &mut out_band[offset_y * dst_row_bytes..chunk_end * dst_row_bytes];
        resample_contiguous(
          &horizontal,
          &vertical,
          &scratch.src_buf,
          scratch.cached_start,
          &windows[offset_y..chunk_end],
          out_slice,
          &mut scratch.intermediate,
        );
        offset_y = chunk_end;
      } else {
        scratch.cached_start = 0;
        scratch.cached_end = 0;
        scratch.src_buf.resize(src_row_bytes, 0);
        let window = &windows[offset_y];
        let weights = vertical.weights_for(window);
        scratch.acc.clear();
        scratch.acc.resize(src_row_bytes, V_TO_H_ROUND);
        for (offset, &w) in weights.iter().enumerate() {
          let w = i32::from(w);
          if w != 0 {
            let src_y = window.left as usize + offset;
            make_band(
              &mut scratch.state,
              src_y,
              src_y + 1,
              &mut scratch.src_buf[..src_row_bytes],
            );
            for (a, &s) in scratch
              .acc
              .iter_mut()
              .zip(&scratch.src_buf[..src_row_bytes])
            {
              *a += i32::from(s) * w;
            }
          }
        }
        scratch.intermediate.resize(row_stride, 0);
        for (dst, &a) in scratch.intermediate[..src_row_bytes]
          .iter_mut()
          .zip(&scratch.acc)
        {
          *dst = (a >> V_TO_H_SHIFT) as i16;
        }
        let out_row = &mut out_band[offset_y * dst_row_bytes..(offset_y + 1) * dst_row_bytes];
        resample_horizontal(&horizontal, &scratch.intermediate[..row_stride], out_row);
        offset_y += 1;
      }
    }
  };

  #[cfg(feature = "rayon")]
  if (native_width as usize).saturating_mul(native_height as usize) >= PARALLEL_PIXELS
    && target_height as usize >= GENERATED_BAND_ROWS
  {
    output
      .par_chunks_mut(GENERATED_BAND_ROWS * dst_row_bytes)
      .enumerate()
      .for_each_init(make_scratch, |scratch, (band, out_band)| {
        render_band(band * GENERATED_BAND_ROWS, out_band, scratch);
      });
    return ImageBuffer::from_premultiplied_rgba(output, target_width, target_height);
  }

  let mut scratch = make_scratch();
  for (band, out_band) in output
    .chunks_mut(GENERATED_BAND_ROWS * dst_row_bytes)
    .enumerate()
  {
    render_band(band * GENERATED_BAND_ROWS, out_band, &mut scratch);
  }
  ImageBuffer::from_premultiplied_rgba(output, target_width, target_height)
}

#[cfg(test)]
mod tests {
  use super::*;
  #[cfg(target_arch = "x86_64")]
  use crate::cpu::at_each_level;
  use crate::resources::image_buffer::{demultiplied, premultiply_pixel};

  fn gradient(width: u32, height: u32) -> Vec<u8> {
    let mut data = Vec::with_capacity(width as usize * height as usize * 4);
    for y in 0..height {
      for x in 0..width {
        data.extend_from_slice(&[
          (x * 7 % 256) as u8,
          (y * 11 % 256) as u8,
          ((x + y) * 3 % 256) as u8,
          255,
        ]);
      }
    }
    data
  }

  fn transparent_pattern(width: u32, height: u32, seed: u64) -> Vec<u8> {
    let mut state = seed | 1;
    let mut next_u8 = || -> u8 {
      state ^= state << 13;
      state ^= state >> 7;
      state ^= state << 17;
      (state >> 24) as u8
    };
    let palette: [[u8; 4]; 3] = [[255, 20, 240, 255], [10, 250, 30, 12], [0, 0, 0, 0]];
    let mut data = Vec::with_capacity(width as usize * height as usize * 4);
    for idx in 0..(width as usize * height as usize) {
      let straight = if idx % 3 == 0 {
        palette[(next_u8() as usize) % palette.len()]
      } else {
        let a = match next_u8() % 5 {
          0 => 0,
          1 => 255,
          2 => next_u8() % 24,
          _ => next_u8(),
        };
        [next_u8(), next_u8(), next_u8(), a]
      };
      data.extend_from_slice(&premultiply_pixel(straight));
    }
    data
  }

  /// Exact f32 reference matching `image::imageops::resize` (vertical then horizontal),
  /// clamping premultiplied channels to `0..=alpha`.
  fn f32_oracle(
    data: &[u8],
    (native_width, native_height): (u32, u32),
    (target_width, target_height): (u32, u32),
    algorithm: ImageScalingAlgorithm,
  ) -> Vec<u8> {
    let (kernel, support) = filter(algorithm);
    let make_window = |out: u32, ratio: f32, sratio: f32, source_len: u32| -> (u32, Vec<f32>) {
      let input = (out as f32 + 0.5) * ratio;
      let src_support = support * sratio;
      let left = ((input - src_support).floor() as i64).clamp(0, source_len as i64 - 1) as u32;
      let right =
        ((input + src_support).ceil() as i64).clamp(left as i64 + 1, source_len as i64) as u32;
      let center = input - 0.5;
      let mut weights: Vec<f32> = (left..right)
        .map(|i| kernel((i as f32 - center) / sratio))
        .collect();
      let sum: f32 = weights.iter().sum();
      for w in &mut weights {
        *w /= sum;
      }
      (left, weights)
    };

    let h_ratio = native_width as f32 / target_width as f32;
    let h_sratio = h_ratio.max(1.0);
    let v_ratio = native_height as f32 / target_height as f32;
    let v_sratio = v_ratio.max(1.0);

    let horizontal: Vec<_> = (0..target_width)
      .map(|x| make_window(x, h_ratio, h_sratio, native_width))
      .collect();

    let mut intermediate = vec![0.0_f32; native_width as usize * 4];
    let mut output = vec![0_u8; target_width as usize * target_height as usize * 4];

    for out_y in 0..target_height {
      let (v_left, v_weights) = make_window(out_y, v_ratio, v_sratio, native_height);
      intermediate.fill(0.0);
      for (offset, &w) in v_weights.iter().enumerate() {
        let src_start = (v_left as usize + offset) * native_width as usize * 4;
        let row = &data[src_start..src_start + native_width as usize * 4];
        for (acc, &v) in intermediate.iter_mut().zip(row) {
          *acc += v as f32 * w;
        }
      }
      let out_row = out_y as usize * target_width as usize * 4;
      for (out_x, (h_left, h_weights)) in horizontal.iter().enumerate() {
        let mut t = [0.0_f32; 4];
        for (offset, &w) in h_weights.iter().enumerate() {
          let src = (*h_left as usize + offset) * 4;
          for (acc, &v) in t.iter_mut().zip(&intermediate[src..src + 4]) {
            *acc += v * w;
          }
        }
        let dst = out_row + out_x * 4;
        let a = t[3].clamp(0.0, 255.0).round() as u8;
        output[dst] = (t[0].clamp(0.0, 255.0).round() as u8).min(a);
        output[dst + 1] = (t[1].clamp(0.0, 255.0).round() as u8).min(a);
        output[dst + 2] = (t[2].clamp(0.0, 255.0).round() as u8).min(a);
        output[dst + 3] = a;
      }
    }
    output
  }

  #[test]
  fn streamed_and_direct_match_f32_oracle_within_one() {
    let cases = [
      ((64, 48), (17, 13)),
      ((64, 48), (32, 24)),
      ((64, 48), (63, 47)),
      ((64, 48), (64, 48)),
      ((64, 48), (1, 1)),
      ((64, 48), (96, 72)),
      ((33, 29), (11, 7)),
      ((16, 240), (8, 4)),
    ];

    for (source, target) in cases {
      let data = gradient(source.0, source.1);
      for algorithm in [
        ImageScalingAlgorithm::Auto,
        ImageScalingAlgorithm::Smooth,
        ImageScalingAlgorithm::Pixelated,
      ] {
        let oracle = f32_oracle(&data, source, target, algorithm);

        let mut resampler = StreamResampler::new(source, target, algorithm).unwrap();
        for row in data.chunks_exact(source.0 as usize * 4) {
          resampler.push_row(row);
        }
        let streamed = resampler.finish().unwrap();
        let direct = resample_premultiplied(&data, source, target, algorithm).unwrap();

        assert_eq!(
          streamed.data(),
          direct.data(),
          "streamed vs direct mismatch for {source:?} -> {target:?} ({algorithm:?})"
        );

        let max_diff = streamed
          .data()
          .iter()
          .zip(&oracle)
          .map(|(&a, &b)| a.abs_diff(b))
          .max()
          .unwrap_or(0);
        assert!(
          max_diff <= 1,
          "max channel diff {max_diff} > 1 for {source:?} -> {target:?} ({algorithm:?})"
        );
      }
    }
  }

  #[test]
  fn transparent_outputs_preserve_premultiplied_alpha_invariant() {
    let cases = [
      ((64, 64), (29, 29)),
      ((64, 64), (64, 29)),
      ((64, 64), (29, 64)),
      ((64, 48), (96, 72)),
      ((64, 240), (29, 8)),
      ((64, 240), (64, 8)),
      ((270, 270), (260, 260)),
    ];

    for (idx, (source, target)) in cases.into_iter().enumerate() {
      let data = transparent_pattern(source.0, source.1, 0x9e37_79b9_u64 + idx as u64);
      for algorithm in [
        ImageScalingAlgorithm::Auto,
        ImageScalingAlgorithm::Smooth,
        ImageScalingAlgorithm::Pixelated,
      ] {
        let mut resampler = StreamResampler::new(source, target, algorithm).unwrap();
        for row in data.chunks_exact(source.0 as usize * 4) {
          resampler.push_row(row);
        }
        let streamed = resampler.finish().unwrap();
        let direct = resample_premultiplied(&data, source, target, algorithm).unwrap();
        assert_eq!(
          streamed.data(),
          direct.data(),
          "streamed vs direct mismatch for {source:?} -> {target:?} ({algorithm:?})"
        );

        for &px in direct.data().as_chunks::<4>().0 {
          assert!(
            px[0] <= px[3] && px[1] <= px[3] && px[2] <= px[3],
            "channel exceeded alpha: {px:?} for {source:?} -> {target:?} ({algorithm:?})"
          );
        }

        if target.0 <= 96 {
          let oracle = f32_oracle(&data, source, target, algorithm);
          for (&got, &want) in direct
            .data()
            .as_chunks::<4>()
            .0
            .iter()
            .zip(oracle.as_chunks::<4>().0)
          {
            let max_premul = (0..4).map(|c| got[c].abs_diff(want[c])).max().unwrap_or(0);
            assert!(
              max_premul <= 1,
              "premultiplied diff {max_premul} > 1 for {source:?} -> {target:?} ({algorithm:?}): got {got:?}, want {want:?}"
            );
            let got_s = demultiplied(got);
            let want_s = demultiplied(want);
            if got_s[3] >= 128 && want_s[3] >= 128 {
              let max_straight = (0..4)
                .map(|c| got_s[c].abs_diff(want_s[c]))
                .max()
                .unwrap_or(0);
              assert!(
                max_straight <= 4,
                "straight-alpha diff {max_straight} > 4 for {source:?} -> {target:?} ({algorithm:?}): got {got_s:?}, want {want_s:?}"
              );
            }
          }
        }
      }
    }
  }

  #[test]
  fn held_memory_grows_with_pushed_rows_and_stays_bounded() {
    let row = vec![42_u8; 64 * 4];

    // Moderate shrink retains rows in a ring that allocates only as rows arrive.
    let mut ring = StreamResampler::new((64, 48), (32, 24), ImageScalingAlgorithm::Auto).unwrap();
    assert_eq!(ring.held_buffer_bytes(), 0);
    ring.push_row(&row);
    assert_eq!(ring.held_buffer_bytes(), row.len());
    ring.push_row(&row);
    assert_eq!(ring.held_buffer_bytes(), row.len() * 2);
    ring.push_row(&row);
    assert_eq!(ring.held_buffer_bytes(), row.len() * 3);

    // Strong vertical shrink folds arriving rows into running sums instead of keeping the window.
    let mut strong =
      StreamResampler::new((64, 240), (8, 4), ImageScalingAlgorithm::Smooth).unwrap();
    assert_eq!(strong.held_buffer_bytes(), 0);
    let full_window_bytes = strong.vertical.ring_rows * row.len();
    for _ in 0..32 {
      strong.push_row(&row);
      assert!(strong.held_buffer_bytes() > 0);
      assert!(strong.held_buffer_bytes() < full_window_bytes);
    }
  }

  #[test]
  fn rejects_dimensions_outside_budget() {
    assert!(StreamResampler::new((16_000, 16_000), (1, 1), ImageScalingAlgorithm::Auto).is_none());
    assert!(StreamResampler::new((u32::MAX, 1), (1, 1), ImageScalingAlgorithm::Auto).is_none());

    // Large dimensions within the raster pixel budget allocate no row buffers before rows arrive.
    let large =
      StreamResampler::new((16_000, 4_000), (1, 1), ImageScalingAlgorithm::Smooth).unwrap();
    assert_eq!(large.held_buffer_bytes(), 0);
  }

  #[cfg(not(target_arch = "wasm32"))]
  #[test]
  fn direct_resample_handles_large_target_dimensions() {
    let source = ImageBuffer::from_premultiplied_rgba(vec![255, 0, 0, 255], 1, 1).unwrap();
    let resized = source
      .resample(9_000, 8_000, ImageScalingAlgorithm::Pixelated)
      .unwrap();
    assert_eq!((resized.width(), resized.height()), (9_000, 8_000));
    assert_eq!(resized.pixel(0, 0), [255, 0, 0, 255]);
    assert_eq!(resized.pixel(8_999, 7_999), [255, 0, 0, 255]);
  }

  #[test]
  fn sparse_windows_do_not_buffer_gaps() {
    let width = 8192;
    let height = 8192;
    let row = vec![42_u8; width as usize * 4];
    let mut resampler =
      StreamResampler::new((width, height), (4, 4), ImageScalingAlgorithm::Pixelated).unwrap();
    assert_eq!(resampler.held_buffer_bytes(), 0);
    assert_eq!(batch_len(&resampler.vertical.windows), 1);

    let mut peak_held = 0;
    for _ in 0..height {
      resampler.push_row(&row);
      peak_held = peak_held.max(resampler.held_buffer_bytes());
    }
    let out = resampler.finish().unwrap();
    assert_eq!((out.width(), out.height()), (4, 4));

    let max_expected = row.len() + (row.len() + INTERMEDIATE_PAD) * size_of::<i16>() + 4 * 4 * 4;
    assert!(
      peak_held <= max_expected,
      "sparse Pixelated shrink buffered {peak_held} bytes (expected <= {max_expected})"
    );

    let smooth = StreamResampler::new((64, 48), (32, 24), ImageScalingAlgorithm::Smooth).unwrap();
    assert_eq!(
      batch_len(&smooth.vertical.windows),
      if has_simd_batch() { 4 } else { 1 }
    );
  }

  fn plain_resample(
    data: &[u8],
    source: (u32, u32),
    target: (u32, u32),
    algorithm: ImageScalingAlgorithm,
  ) -> Vec<u8> {
    let (kernel, support) = filter(algorithm);
    let h = AxisTable::new(source.0, target.0, kernel, support);
    let v = AxisTable::new(source.1, target.1, kernel, support);
    let src_bytes = source.0 as usize * 4;
    let dst_bytes = target.0 as usize * 4;
    let mut intermediate = vec![0_i16; src_bytes];
    let mut out = vec![0_u8; dst_bytes * target.1 as usize];

    for (out_y, v_win) in v.windows.iter().enumerate() {
      let v_weights = v.weights_for(v_win);
      for (col, slot) in intermediate.iter_mut().enumerate() {
        let mut acc = V_TO_H_ROUND;
        for (i, &w) in v_weights.iter().enumerate() {
          let row_off = (v_win.left as usize + i) * src_bytes;
          acc += i32::from(data[row_off + col]) * i32::from(w);
        }
        *slot = (acc >> V_TO_H_SHIFT) as i16;
      }
      let src_px = intermediate.as_chunks::<4>().0;
      let dst_px = out[out_y * dst_bytes..(out_y + 1) * dst_bytes]
        .as_chunks_mut::<4>()
        .0;
      for (dst, h_win) in dst_px.iter_mut().zip(&h.windows) {
        let mut acc = [H_OUT_ROUND; 4];
        for (&p, &w) in src_px[h_win.left as usize..h_win.right as usize]
          .iter()
          .zip(h.weights_for(h_win))
        {
          let w = i32::from(w);
          for c in 0..4 {
            acc[c] += i32::from(p[c]) * w;
          }
        }
        let a = (acc[3] >> H_OUT_SHIFT).clamp(0, 255);
        *dst = [
          (acc[0] >> H_OUT_SHIFT).clamp(0, a) as u8,
          (acc[1] >> H_OUT_SHIFT).clamp(0, a) as u8,
          (acc[2] >> H_OUT_SHIFT).clamp(0, a) as u8,
          a as u8,
        ];
      }
    }
    out
  }

  #[test]
  fn simd_matches_plain_loop_bit_for_bit() {
    let cases = [
      ((97, 73), (41, 31)),
      ((64, 48), (17, 13)),
      ((33, 29), (11, 7)),
      ((25, 29), (13, 17)),
      ((1, 29), (1, 13)),
      ((29, 1), (13, 1)),
      ((19, 17), (53, 47)),
      ((64, 240), (8, 4)),
    ];
    for (i, (source, target)) in cases.into_iter().enumerate() {
      let data = transparent_pattern(source.0, source.1, 17 + i as u64);
      let src_row_bytes = source.0 as usize * 4;
      for algorithm in [
        ImageScalingAlgorithm::Auto,
        ImageScalingAlgorithm::Smooth,
        ImageScalingAlgorithm::Pixelated,
      ] {
        let plain = plain_resample(&data, source, target, algorithm);
        let direct = resample_premultiplied(&data, source, target, algorithm).unwrap();
        assert_eq!(
          direct.data(),
          plain.as_slice(),
          "direct vs plain mismatch for {source:?} -> {target:?} ({algorithm:?})"
        );
        let mut stream = StreamResampler::new(source, target, algorithm).unwrap();
        for row in data.chunks_exact(src_row_bytes) {
          stream.push_row(row);
        }
        assert_eq!(
          stream.finish().unwrap().data(),
          plain.as_slice(),
          "stream vs plain mismatch for {source:?} -> {target:?} ({algorithm:?})"
        );
        let generated = resample_generated(
          source,
          target,
          algorithm,
          || (),
          |(), start_y, end_y, dst| {
            dst.copy_from_slice(&data[start_y * src_row_bytes..end_y * src_row_bytes]);
          },
        )
        .unwrap();
        assert_eq!(
          generated.data(),
          plain.as_slice(),
          "generated vs plain mismatch for {source:?} -> {target:?} ({algorithm:?})"
        );
      }
    }
  }

  #[cfg(target_arch = "x86_64")]
  #[test]
  fn dispatch_levels_match_bit_for_bit() {
    let cases = [
      ((97, 73), (41, 31)),
      ((25, 29), (13, 17)),
      ((1, 29), (1, 13)),
      ((29, 1), (13, 1)),
      ((19, 17), (53, 47)),
      ((64, 240), (8, 4)),
    ];
    for (i, (s, t)) in cases.into_iter().enumerate() {
      let data = transparent_pattern(s.0, s.1, 17 + i as u64);
      let src_row_bytes = s.0 as usize * 4;
      for algo in [
        ImageScalingAlgorithm::Auto,
        ImageScalingAlgorithm::Smooth,
        ImageScalingAlgorithm::Pixelated,
      ] {
        let plain = plain_resample(&data, s, t, algo);
        let res = at_each_level(|| {
          let direct = resample_premultiplied(&data, s, t, algo).unwrap();
          let mut stream = StreamResampler::new(s, t, algo).unwrap();
          for row in data.chunks_exact(src_row_bytes) {
            stream.push_row(row);
          }
          let streamed = stream.finish().unwrap();
          assert_eq!(direct.data(), streamed.data());
          direct.data().to_vec()
        });
        assert!(res.iter().all(|out| out == &plain));
      }
    }
  }

  #[test]
  fn resample_generated_matches_premultiplied() {
    let cases = [
      ((96, 80), (48, 40)),
      ((64, 240), (16, 4)),
      ((270, 270), (135, 135)),
      ((1024, 600), (16, 4)),
      ((1024, 8), (16, 31)),
      ((8192, 80), (64, 32)),
    ];
    for (source, target) in cases {
      let data = gradient(source.0, source.1);
      let src_row_bytes = source.0 as usize * 4;
      for algorithm in [
        ImageScalingAlgorithm::Auto,
        ImageScalingAlgorithm::Smooth,
        ImageScalingAlgorithm::Pixelated,
      ] {
        let expected = resample_premultiplied(&data, source, target, algorithm).unwrap();
        let actual = resample_generated(
          source,
          target,
          algorithm,
          || (),
          |(), start_y, end_y, dst| {
            dst.copy_from_slice(&data[start_y * src_row_bytes..end_y * src_row_bytes]);
          },
        )
        .unwrap();
        assert_eq!(
          actual.data(),
          expected.data(),
          "generated vs premultiplied mismatch for {source:?} -> {target:?} ({algorithm:?})"
        );
      }
    }
  }

  #[test]
  fn truncated_stream_returns_none() {
    let (width, height) = (16, 16);
    let data = gradient(width, height);

    let mut resampler =
      StreamResampler::new((width, height), (8, 8), ImageScalingAlgorithm::Auto).unwrap();
    for row in data.chunks_exact(width as usize * 4).take(4) {
      resampler.push_row(row);
    }

    assert!(resampler.finish().is_none());
  }
}
