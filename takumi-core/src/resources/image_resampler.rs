//! A fixed-point separable resampler fed one source row at a time, matching `image::imageops::resize`.

#[cfg(any(feature = "png", test))]
use std::collections::VecDeque;

#[cfg(feature = "rayon")]
use rayon::prelude::*;

#[cfg(any(feature = "png", test))]
use crate::resources::image::within_raster_pixel_budget;
use crate::{cpu::dispatch, resources::image_buffer::ImageBuffer, style::ImageScalingAlgorithm};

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

/// Channels accumulated in registers per strip during the vertical pass (8 RGBA pixels).
const V_CHUNK: usize = 32;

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

/// Source window `[left, right)` and Q14 weights summing to [`WEIGHT_SCALE`], matching
/// `imageops`' clamping and normalization, with leading and trailing zeros trimmed.
#[allow(clippy::too_many_arguments)]
fn sample_quantized_window(
  out: u32,
  ratio: f32,
  sratio: f32,
  support: f32,
  source_len: u32,
  kernel: fn(f32) -> f32,
  raw: &mut Vec<f64>,
  quantized: &mut Vec<i16>,
) -> (u32, u32) {
  let input = (out as f32 + 0.5) * ratio;
  let src_support = support * sratio;

  let left = ((input - src_support).floor() as i64).clamp(0, source_len as i64 - 1) as u32;
  let right =
    ((input + src_support).ceil() as i64).clamp(left as i64 + 1, source_len as i64) as u32;
  let center = input - 0.5;

  raw.clear();
  let mut sum = 0.0_f64;
  for i in left..right {
    let weight = f64::from(kernel((i as f32 - center) / sratio));
    raw.push(weight);
    sum += weight;
  }

  quantized.clear();
  if sum != 0.0 {
    let inv_sum = f64::from(WEIGHT_SCALE) / sum;
    let mut acc = 0.0_f64;
    let mut prev = 0_i32;
    for &w in raw.iter() {
      acc += w * inv_sum;
      let curr = acc.round() as i32;
      quantized.push((curr - prev) as i16);
      prev = curr;
    }
  } else {
    quantized.resize(raw.len(), 0);
    if let Some(first) = quantized.first_mut() {
      *first = WEIGHT_SCALE as i16;
    }
  }

  let first = quantized.iter().position(|&w| w != 0).unwrap_or(0);
  let last = quantized
    .iter()
    .rposition(|&w| w != 0)
    .map_or(first + 1, |idx| idx + 1);
  if first > 0 || last < quantized.len() {
    quantized.copy_within(first..last, 0);
    quantized.truncate(last - first);
  }

  let trimmed_left = left + first as u32;
  let trimmed_right = trimmed_left + quantized.len() as u32;
  (trimmed_left, trimmed_right)
}

struct AxisWindow {
  left: u32,
  right: u32,
  #[cfg(any(feature = "png", test))]
  retain_from: u32,
  weight_start: usize,
}

struct AxisTable {
  windows: Box<[AxisWindow]>,
  weights: Box<[i16]>,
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
    if native_len == 0 || target_len == 0 {
      return Self {
        windows: Box::new([]),
        weights: Box::new([]),
        max_taps: 0,
        #[cfg(any(feature = "png", test))]
        ring_rows: 0,
        #[cfg(any(feature = "png", test))]
        max_active: 0,
        #[cfg(any(feature = "png", test))]
        monotone_windows: true,
      };
    }

    let ratio = native_len as f32 / target_len as f32;
    let sratio = ratio.max(1.0);
    let mut raw = Vec::new();
    let mut quantized = Vec::new();

    let mut windows = Vec::with_capacity(target_len as usize);
    let mut weights = Vec::new();
    let mut max_taps = 0_usize;

    for out in 0..target_len {
      let (left, right) = sample_quantized_window(
        out,
        ratio,
        sratio,
        support,
        native_len,
        kernel,
        &mut raw,
        &mut quantized,
      );
      let weight_start = weights.len();
      let len = (right - left) as usize;
      max_taps = max_taps.max(len);
      weights.extend_from_slice(&quantized);
      windows.push(AxisWindow {
        left,
        right,
        #[cfg(any(feature = "png", test))]
        retain_from: left,
        weight_start,
      });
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
      for window in &windows {
        max_right = max_right.max(window.right);
        ring_rows = ring_rows.max((max_right - window.retain_from) as usize);
      }

      let monotone_windows = windows
        .windows(2)
        .all(|pair| pair[0].left <= pair[1].left && pair[0].right <= pair[1].right);
      let mut max_active = 0_usize;
      if monotone_windows {
        let mut start = 0_usize;
        for (out, window) in windows.iter().enumerate() {
          while start < out && windows[start].right <= window.left {
            start += 1;
          }
          max_active = max_active.max(out - start + 1);
        }
      }
      (ring_rows, max_active, monotone_windows)
    };

    Self {
      windows: windows.into(),
      weights: weights.into(),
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

/// Resamples a Q6 `i16` intermediate row horizontally into premultiplied RGBA `u8` pixels,
/// clamping each color channel to `0..=alpha` so negative filter lobes never exceed alpha.
#[inline(never)]
#[optimize(speed)]
fn resample_horizontal(horizontal: &AxisTable, intermediate: &[i16], out: &mut [u8]) {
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
            ((i32::from(p[0]) + round) >> INTERMEDIATE_BITS)
              .max(0)
              .min(a) as u8,
            ((i32::from(p[1]) + round) >> INTERMEDIATE_BITS)
              .max(0)
              .min(a) as u8,
            ((i32::from(p[2]) + round) >> INTERMEDIATE_BITS)
              .max(0)
              .min(a) as u8,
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
          (a0[0] >> H_OUT_SHIFT).max(0).min(a) as u8,
          (a0[1] >> H_OUT_SHIFT).max(0).min(a) as u8,
          (a0[2] >> H_OUT_SHIFT).max(0).min(a) as u8,
          a as u8,
        ];
      }
    },
  );
}

/// Resamples a contiguous vertical window of RGBA `u8` rows into `intermediate`.
#[inline(never)]
#[optimize(speed)]
fn vertical_from_contiguous(
  seg: &[u8],
  src_row_bytes: usize,
  weights: &[i16],
  intermediate: &mut [i16],
) {
  debug_assert_eq!(intermediate.len(), src_row_bytes);
  debug_assert_eq!(seg.len(), weights.len() * src_row_bytes);

  dispatch(
    #[inline(always)]
    || {
      let seg = &seg[..weights.len() * src_row_bytes];

      if weights.len() == 1 && weights[0] == WEIGHT_SCALE as i16 {
        for (dst, &s) in intermediate.iter_mut().zip(&seg[..src_row_bytes]) {
          *dst = i16::from(s) << INTERMEDIATE_BITS;
        }
        return;
      }

      let (int_chunks, int_rem) = intermediate.as_chunks_mut::<V_CHUNK>();
      for (chunk_idx, int_chunk) in int_chunks.iter_mut().enumerate() {
        let col = chunk_idx * V_CHUNK;
        let mut acc = [V_TO_H_ROUND; V_CHUNK];

        let mut base = col;
        for &w in weights {
          let w = i32::from(w);
          let src = &seg[base..base + V_CHUNK];
          for i in 0..V_CHUNK {
            acc[i] += i32::from(src[i]) * w;
          }
          base += src_row_bytes;
        }

        for i in 0..V_CHUNK {
          int_chunk[i] = (acc[i] >> V_TO_H_SHIFT) as i16;
        }
      }

      if !int_rem.is_empty() {
        let col = int_chunks.len() * V_CHUNK;
        let rem_len = int_rem.len();
        let mut acc = [V_TO_H_ROUND; V_CHUNK];

        let mut base = col;
        for &w in weights {
          let w = i32::from(w);
          let src = &seg[base..base + rem_len];
          for (a, &s) in acc[..rem_len].iter_mut().zip(src) {
            *a += i32::from(s) * w;
          }
          base += src_row_bytes;
        }

        for (dst, &a) in int_rem.iter_mut().zip(&acc[..rem_len]) {
          *dst = (a >> V_TO_H_SHIFT) as i16;
        }
      }
    },
  );
}

/// Resamples a vertical window stored as up to two slices of owned rows into `intermediate`.
#[cfg(any(feature = "png", test))]
#[inline(never)]
#[optimize(speed)]
fn vertical_from_rows(
  rows1: &[Box<[u8]>],
  rows2: &[Box<[u8]>],
  src_row_bytes: usize,
  weights: &[i16],
  intermediate: &mut [i16],
) {
  debug_assert_eq!(intermediate.len(), src_row_bytes);
  debug_assert_eq!(rows1.len() + rows2.len(), weights.len());

  dispatch(
    #[inline(always)]
    || {
      let (w1, w2) = weights.split_at(rows1.len());

      if weights.len() == 1 && weights[0] == WEIGHT_SCALE as i16 {
        let row = if let [row] = rows1 { row } else { &rows2[0] };
        for (dst, &s) in intermediate.iter_mut().zip(&row[..src_row_bytes]) {
          *dst = i16::from(s) << INTERMEDIATE_BITS;
        }
        return;
      }

      let (int_chunks, int_rem) = intermediate.as_chunks_mut::<V_CHUNK>();
      for (chunk_idx, int_chunk) in int_chunks.iter_mut().enumerate() {
        let col = chunk_idx * V_CHUNK;
        let mut acc = [V_TO_H_ROUND; V_CHUNK];

        for (row, &w) in rows1.iter().zip(w1) {
          let w = i32::from(w);
          let src = &row[col..col + V_CHUNK];
          for i in 0..V_CHUNK {
            acc[i] += i32::from(src[i]) * w;
          }
        }
        for (row, &w) in rows2.iter().zip(w2) {
          let w = i32::from(w);
          let src = &row[col..col + V_CHUNK];
          for i in 0..V_CHUNK {
            acc[i] += i32::from(src[i]) * w;
          }
        }

        for i in 0..V_CHUNK {
          int_chunk[i] = (acc[i] >> V_TO_H_SHIFT) as i16;
        }
      }

      if !int_rem.is_empty() {
        let col = int_chunks.len() * V_CHUNK;
        let rem_len = int_rem.len();
        let mut acc = [V_TO_H_ROUND; V_CHUNK];

        for (row, &w) in rows1.iter().zip(w1) {
          let w = i32::from(w);
          for (a, &s) in acc[..rem_len].iter_mut().zip(&row[col..col + rem_len]) {
            *a += i32::from(s) * w;
          }
        }
        for (row, &w) in rows2.iter().zip(w2) {
          let w = i32::from(w);
          for (a, &s) in acc[..rem_len].iter_mut().zip(&row[col..col + rem_len]) {
            *a += i32::from(s) * w;
          }
        }

        for (dst, &a) in int_rem.iter_mut().zip(&acc[..rem_len]) {
          *dst = (a >> V_TO_H_SHIFT) as i16;
        }
      }
    },
  );
}

/// Adds one source row into each currently active vertical accumulator.
#[cfg(any(feature = "png", test))]
#[inline(never)]
#[optimize(speed)]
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

/// Quantizes one completed vertical accumulator to Q6 `i16` into `intermediate`.
#[cfg(any(feature = "png", test))]
#[inline(never)]
#[cfg_attr(target_arch = "wasm32", optimize(size))]
#[cfg_attr(not(target_arch = "wasm32"), optimize(speed))]
fn quantize_accumulator(acc: &[i32], intermediate: &mut [i16]) {
  debug_assert_eq!(acc.len(), intermediate.len());
  for (dst, &a) in intermediate.iter_mut().zip(acc.iter()) {
    *dst = (a >> V_TO_H_SHIFT) as i16;
  }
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
          let window = &self.vertical.windows[self.next_target_row as usize];
          if window.right > self.rows_pushed {
            break;
          }

          let out_y = self.next_target_row as usize;
          let win_start = (window.left - *start) as usize;
          let win_len = (window.right - window.left) as usize;
          let weights = self.vertical.weights_for(window);

          if self.intermediate.is_empty() {
            self.intermediate.resize(src_row_bytes, 0);
          }
          if self.output.is_empty() {
            self
              .output
              .resize(self.dst_row_bytes * self.target_height as usize, 0);
          }

          let (front, back) = rows.as_slices();
          let (rows1, rows2) = if win_start >= front.len() {
            let b = win_start - front.len();
            (&back[b..b + win_len], &[][..])
          } else {
            let take1 = (front.len() - win_start).min(win_len);
            let take2 = win_len - take1;
            (&front[win_start..win_start + take1], &back[..take2])
          };

          let out_start = out_y * self.dst_row_bytes;
          let out_row = &mut self.output[out_start..out_start + self.dst_row_bytes];
          vertical_from_rows(rows1, rows2, src_row_bytes, weights, &mut self.intermediate);
          resample_horizontal(&self.horizontal, &self.intermediate, out_row);
          self.next_target_row += 1;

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
            self.intermediate.resize(src_row_bytes, 0);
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
            quantize_accumulator(&acc, &mut self.intermediate);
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

  let render_band = |start_y: usize, out_band: &mut [u8], intermediate: &mut [i16]| {
    for (offset_y, out_row) in out_band.chunks_exact_mut(dst_row_bytes).enumerate() {
      let window = &vertical.windows[start_y + offset_y];
      let weights = vertical.weights_for(window);
      let seg = &data[window.left as usize * src_row_bytes..window.right as usize * src_row_bytes];
      vertical_from_contiguous(seg, src_row_bytes, weights, intermediate);
      resample_horizontal(&horizontal, intermediate, out_row);
    }
  };

  #[cfg(feature = "rayon")]
  if (target_width as usize).saturating_mul(target_height as usize) >= PARALLEL_PIXELS
    && target_height as usize >= BAND_ROWS
  {
    output
      .par_chunks_mut(BAND_ROWS * dst_row_bytes)
      .enumerate()
      .for_each_init(
        || vec![0_i16; src_row_bytes],
        |intermediate, (band, out_band)| {
          render_band(band * BAND_ROWS, out_band, intermediate);
        },
      );
    return ImageBuffer::from_premultiplied_rgba(output, target_width, target_height);
  }

  let mut intermediate = vec![0_i16; src_row_bytes];
  render_band(0, &mut output, &mut intermediate);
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
  src_row_bytes.checked_mul(native_height as usize)?;
  let dst_row_bytes = (target_width as usize).checked_mul(4)?;
  let output_len = dst_row_bytes.checked_mul(target_height as usize)?;

  let (kernel, support) = filter(algorithm);
  let horizontal = AxisTable::new(native_width, target_width, kernel, support);
  let vertical = AxisTable::new(native_height, target_height, kernel, support);
  let mut output = vec![0_u8; output_len];

  let make_scratch = || BandScratch {
    state: init(),
    intermediate: vec![0_i16; src_row_bytes],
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

        let cached_start = scratch.cached_start;
        let out_slice = &mut out_band[offset_y * dst_row_bytes..chunk_end * dst_row_bytes];
        for (window, out_row) in windows[offset_y..chunk_end]
          .iter()
          .zip(out_slice.chunks_exact_mut(dst_row_bytes))
        {
          let weights = vertical.weights_for(window);
          let rel_left = window.left as usize - cached_start;
          let rel_right = window.right as usize - cached_start;
          let seg = &scratch.src_buf[rel_left * src_row_bytes..rel_right * src_row_bytes];
          vertical_from_contiguous(seg, src_row_bytes, weights, &mut scratch.intermediate);
          resample_horizontal(&horizontal, &scratch.intermediate, out_row);
        }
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
        for (dst, &a) in scratch.intermediate.iter_mut().zip(&scratch.acc) {
          *dst = (a >> V_TO_H_SHIFT) as i16;
        }
        let out_row = &mut out_band[offset_y * dst_row_bytes..(offset_y + 1) * dst_row_bytes];
        resample_horizontal(&horizontal, &scratch.intermediate, out_row);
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

  #[cfg(target_arch = "x86_64")]
  #[test]
  fn dispatch_levels_match_bit_for_bit() {
    let source = (97, 73);
    let target = (41, 31);
    let data = gradient(source.0, source.1);
    let results = at_each_level(|| {
      resample_premultiplied(&data, source, target, ImageScalingAlgorithm::Smooth)
        .unwrap()
        .data()
        .to_vec()
    });
    for out in &results[1..] {
      assert_eq!(out, &results[0], "mismatch across CPU dispatch levels");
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
