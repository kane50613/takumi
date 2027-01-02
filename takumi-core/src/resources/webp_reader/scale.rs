//! WebP's fixed-point area reduction and bilinear chroma expansion.
//! <https://chromium.googlesource.com/webm/libwebp/+/main/src/dsp/rescaler.c>

use std::{array, mem};

use super::Pixel;
use crate::cpu::dispatch;

const ONE: u64 = 1 << 32;

#[inline(always)]
fn rounded(product: u64) -> u64 {
  (product + ONE / 2) >> 32
}

#[derive(Clone, Copy)]
enum HorizPlan {
  Upscale,
  Identity,
  Exact(usize),
  Fractional { q: usize, r: usize, scale: u32 },
}

impl HorizPlan {
  fn new(stride: usize, width: usize) -> Self {
    if stride < width {
      return Self::Upscale;
    }
    let q = stride / width;
    let r = stride % width;
    if r == 0 {
      if q == 1 {
        Self::Identity
      } else {
        Self::Exact(q)
      }
    } else {
      Self::Fractional {
        q,
        r,
        scale: (ONE / width as u64) as u32,
      }
    }
  }
}

/// Horizontal resampling for plans that do not gain from per-CPU vector dispatch.
#[cfg_attr(target_arch = "wasm32", optimize(size))]
#[inline(never)]
fn horizontal_slow(plan: HorizPlan, source: &[u8], row: &mut [u32]) {
  let width = row.len();
  let w = width as u32;

  match plan {
    HorizPlan::Upscale => {
      let span = width - 1;
      let step = source.len() - 1;
      let mut left = 0_usize;
      let mut weight = 0_usize;
      for out in row.iter_mut() {
        let right = (left + 1).min(step);
        *out = (usize::from(source[left]) * (span - weight) + usize::from(source[right]) * weight)
          as u32;
        weight += step;
        if weight >= span {
          weight -= span;
          left += 1;
        }
      }
    }
    HorizPlan::Identity => {
      for (out, &s) in row.iter_mut().zip(source) {
        *out = u32::from(s) * w;
      }
    }
    HorizPlan::Exact(q) => {
      for (out, chunk) in row.iter_mut().zip(source.chunks_exact(q)) {
        let sum: u32 = chunk.iter().map(|&v| u32::from(v)).sum();
        *out = sum * w;
      }
    }
    HorizPlan::Fractional { q, r, scale } => {
      let mut src = source;
      let mut sum = 0_u32;
      let mut rem = 0_usize;
      for out in row.iter_mut() {
        let delta = if rem >= r {
          rem -= r;
          q
        } else {
          rem = rem + width - r;
          q + 1
        };
        let (head, tail) = src.split_at(delta);
        src = tail;
        let mut last = 0_u32;
        for &v in head {
          last = u32::from(v);
          sum += last;
        }
        let fraction = rem as u32 * last;
        *out = sum * w - fraction;
        sum = rounded(u64::from(fraction) * u64::from(scale)) as u32;
      }
    }
  }
}

/// One downscaling step on 32-bit vertical sums. Only the vectorizable horizontal (`Identity`,
/// `Exact(2)`) and vertical loops run inside `dispatch`, shared across all callers.
#[cfg_attr(not(target_arch = "wasm32"), optimize(speed))]
#[cfg_attr(target_arch = "wasm32", optimize(size))]
#[inline(never)]
fn downscale_u32_row(
  plan: HorizPlan,
  source: &[u8],
  row: &mut [u32],
  sums: &mut [u32],
  out_row: &mut [u8],
  scale: u32,
  emit_weight: Option<u32>,
) {
  if !matches!(plan, HorizPlan::Identity | HorizPlan::Exact(2)) {
    horizontal_slow(plan, source, row);
  }
  dispatch(
    #[inline(always)]
    || {
      let w = row.len() as u32;
      match plan {
        HorizPlan::Identity => {
          for (out, &s) in row.iter_mut().zip(source) {
            *out = u32::from(s) * w;
          }
        }
        HorizPlan::Exact(2) => {
          for (out, &[a, b]) in row.iter_mut().zip(source.as_chunks::<2>().0) {
            *out = (u32::from(a) + u32::from(b)) * w;
          }
        }
        _ => {}
      }
      match emit_weight {
        None => {
          for (sum, &value) in sums.iter_mut().zip(row.iter()) {
            *sum += value;
          }
        }
        Some(0) => {
          for ((out, sum), &value) in out_row.iter_mut().zip(sums.iter_mut()).zip(row.iter()) {
            let used = *sum + value;
            *out = rounded(u64::from(used) * u64::from(scale)).min(255) as u8;
            *sum = 0;
          }
        }
        Some(weight) => {
          for ((out, sum), &value) in out_row.iter_mut().zip(sums.iter_mut()).zip(row.iter()) {
            let rest = ((u64::from(value) * u64::from(weight)) >> 32) as u32;
            let used = *sum + value - rest;
            *out = rounded(u64::from(used) * u64::from(scale)).min(255) as u8;
            *sum = rest;
          }
        }
      }
    },
  );
}

/// Fallback downscaling step when vertical sums can exceed 32 bits.
#[cold]
#[inline(never)]
fn downscale_u64_row(
  plan: HorizPlan,
  source: &[u8],
  row: &mut [u32],
  sums: &mut [u64],
  out_row: &mut [u8],
  scale: u64,
  emit_weight: Option<u32>,
) {
  horizontal_slow(plan, source, row);
  match emit_weight {
    None => {
      for (sum, &value) in sums.iter_mut().zip(row.iter()) {
        *sum += u64::from(value);
      }
    }
    Some(0) => {
      for ((out, sum), &value) in out_row.iter_mut().zip(sums.iter_mut()).zip(row.iter()) {
        let used = *sum + u64::from(value);
        *out = rounded(used * scale).min(255) as u8;
        *sum = 0;
      }
    }
    Some(weight) => {
      for ((out, sum), &value) in out_row.iter_mut().zip(sums.iter_mut()).zip(row.iter()) {
        let v = u64::from(value);
        let rest = (v * u64::from(weight)) >> 32;
        let used = *sum + v - rest;
        *out = rounded(used * scale).min(255) as u8;
        *sum = rest;
      }
    }
  }
}

enum Sums {
  U32(Vec<u32>),
  U64(Vec<u64>),
}

/// Fixed-point vertical resampling with one pending row and its accumulated weights.
pub(super) struct Scaler {
  rows: usize,
  height: usize,
  scale: u64,
  identity: bool,
  plan: HorizPlan,
  input: usize,
  output: usize,
  row: Vec<u32>,
  /// The row before, which enlarging blends with.
  previous: Vec<u32>,
  /// The rows an output row adds up so far. Uses 32-bit storage whenever the maximum sum fits.
  sums: Sums,
  /// Reusable contiguous output row buffer.
  out_row: Vec<u8>,
}

impl Scaler {
  pub(super) fn new((stride, rows): (usize, usize), (width, height): (usize, usize)) -> Self {
    let span = if stride < width { width - 1 } else { stride };
    let scale = if height == 0 {
      0
    } else if rows < height {
      ONE / span as u64
    } else {
      ONE * height as u64 / (span as u64 * rows as u64)
    };
    let identity =
      height > 0 && stride == width && rows == height && rounded(255 * width as u64 * scale) == 255;
    let empty = height == 0 || identity;
    let plan = if empty {
      HorizPlan::Identity
    } else {
      HorizPlan::new(stride, width)
    };
    let sums = if !empty && rows >= height {
      let max_row = 255_u64
        .saturating_mul(stride.max(width) as u64)
        .saturating_add(width as u64);
      let max_rows = (rows / height + 2) as u64;
      if scale < ONE
        && max_row
          .checked_mul(max_rows)
          .is_some_and(|m| m <= u64::from(u32::MAX))
      {
        Sums::U32(vec![0; width])
      } else {
        Sums::U64(vec![0; width])
      }
    } else {
      Sums::U32(Vec::new())
    };
    Self {
      rows,
      height,
      scale,
      identity,
      plan,
      input: 0,
      output: 0,
      row: vec![0; if empty { 0 } else { width }],
      previous: vec![0; if !empty && rows < height { width } else { 0 }],
      sums,
      out_row: vec![0; if !empty && rows >= height { width } else { 0 }],
    }
  }

  /// Processes one source row for `rows >= height` downscaling, returning whether an output row
  /// was emitted into `self.out_row`.
  #[inline(never)]
  fn push_downscale(&mut self, source: &[u8]) -> bool {
    if self.height == 0 {
      return false;
    }
    self.input += 1;
    let end = (self.output + 1) * self.rows;
    let emit_weight = if self.input * self.height < end {
      None
    } else {
      let excess = self.input * self.height - end;
      let weight = if excess == 0 {
        0
      } else {
        ((ONE / self.height as u64) * excess as u64) as u32
      };
      Some(weight)
    };

    match &mut self.sums {
      Sums::U32(sums) => downscale_u32_row(
        self.plan,
        source,
        &mut self.row,
        sums,
        &mut self.out_row,
        self.scale as u32,
        emit_weight,
      ),
      Sums::U64(sums) => downscale_u64_row(
        self.plan,
        source,
        &mut self.row,
        sums,
        &mut self.out_row,
        self.scale,
        emit_weight,
      ),
    }

    if emit_weight.is_some() {
      self.output += 1;
      true
    } else {
      false
    }
  }

  #[cfg_attr(target_arch = "wasm32", optimize(size))]
  #[inline(never)]
  pub(super) fn start_upscale_row(&mut self, source: &[u8]) {
    self.input += 1;
    mem::swap(&mut self.previous, &mut self.row);
    horizontal_slow(self.plan, source, &mut self.row);
  }

  #[cfg_attr(target_arch = "wasm32", optimize(size))]
  #[inline(never)]
  pub(super) fn next_upscale_row(&mut self, out_row: &mut [u8]) -> bool {
    if self.output >= self.height {
      return false;
    }
    let input = self.input - 1;
    let span = self.height - 1;
    let position = self.output * (self.rows - 1);
    if position.div_ceil(span) != input {
      return false;
    }
    let weight = (input * span - position) as u64 * ONE / span as u64;
    let inv_weight = ONE - weight;
    let scale = self.scale;
    for (out, (&a, &b)) in out_row.iter_mut().zip(self.previous.iter().zip(&self.row)) {
      let value = rounded(u64::from(a) * weight + u64::from(b) * inv_weight);
      *out = rounded(value * scale).min(255) as u8;
    }
    self.output += 1;
    true
  }

  #[inline(never)]
  fn push_upscale_row(&mut self, source: &[u8], emit: &mut dyn FnMut(&[u8])) {
    self.start_upscale_row(source);
    let mut out = mem::take(&mut self.out_row);
    if out.is_empty() {
      out.resize(self.row.len(), 0);
    }
    while self.next_upscale_row(&mut out) {
      emit(&out);
    }
    self.out_row = out;
  }

  /// Processes one source row, calling `emit` for each produced output row.
  #[inline(never)]
  pub(super) fn push_row(&mut self, source: &[u8], emit: &mut dyn FnMut(&[u8])) {
    if self.height == 0 {
      return;
    }
    if self.identity {
      self.input += 1;
      self.output += 1;
      emit(source);
      return;
    }

    if self.rows >= self.height {
      if self.push_downscale(source) {
        emit(&self.out_row);
      }
      return;
    }

    self.push_upscale_row(source, emit);
  }
}

#[cfg(test)]
#[cfg_attr(target_arch = "wasm32", optimize(size))]
#[inline(never)]
pub(super) fn plane(source: &[u8], stride: usize, target: (usize, usize)) -> Vec<u8> {
  if target.1 == 0 {
    return Vec::new();
  }
  let rows = source.len() / stride;
  let mut scaler = Scaler::new((stride, rows), target);
  if rows < target.1 {
    let mut output = vec![0; target.0 * target.1];
    let mut out_y = 0;
    for line in source.chunks_exact(stride) {
      scaler.start_upscale_row(line);
      while out_y < target.1
        && scaler.next_upscale_row(&mut output[out_y * target.0..(out_y + 1) * target.0])
      {
        out_y += 1;
      }
    }
    return output;
  }
  let mut output = Vec::with_capacity(target.0 * target.1);
  for line in source.chunks_exact(stride) {
    scaler.push_row(line, &mut |row| output.extend_from_slice(row));
  }
  output
}

#[cfg_attr(not(target_arch = "wasm32"), optimize(speed))]
#[cfg_attr(target_arch = "wasm32", optimize(size))]
#[inline(never)]
fn deinterleave_opaque(line: &[Pixel], [r, g, b, a]: &mut [Vec<u8>; 4]) -> bool {
  dispatch(
    #[inline(always)]
    || {
      if !line.iter().all(|p| p[3] == 255) {
        return false;
      }
      for (((p, r), g), b) in line
        .iter()
        .zip(r.iter_mut())
        .zip(g.iter_mut())
        .zip(b.iter_mut())
      {
        *r = p[0];
        *g = p[1];
        *b = p[2];
      }
      a.fill(255);
      true
    },
  )
}

#[cfg_attr(not(target_arch = "wasm32"), optimize(speed))]
#[cfg_attr(target_arch = "wasm32", optimize(size))]
#[inline(never)]
fn deinterleave_alpha(line: &[Pixel], [r, g, b, a]: &mut [Vec<u8>; 4]) {
  dispatch(
    #[inline(always)]
    || {
      for ((((p, r), g), b), a) in line
        .iter()
        .zip(r.iter_mut())
        .zip(g.iter_mut())
        .zip(b.iter_mut())
        .zip(a.iter_mut())
      {
        let alpha = u32::from(p[3]);
        let factor = alpha * ((1 << 24) / 255);
        *r = ((u32::from(p[0]) * factor + (1 << 23)) >> 24) as u8;
        *g = ((u32::from(p[1]) * factor + (1 << 23)) >> 24) as u8;
        *b = ((u32::from(p[2]) * factor + (1 << 23)) >> 24) as u8;
        *a = p[3];
      }
    },
  );
}

#[inline(never)]
fn deinterleave_row(line: &[Pixel], rows: &mut [Vec<u8>; 4]) {
  if !deinterleave_opaque(line, rows) {
    deinterleave_alpha(line, rows);
  }
}

#[cfg_attr(not(target_arch = "wasm32"), optimize(speed))]
#[cfg_attr(target_arch = "wasm32", optimize(size))]
#[inline(never)]
fn interleave_opaque(out: &mut [Pixel], r: &[u8], g: &[u8], b: &[u8], a: &[u8]) -> bool {
  dispatch(
    #[inline(always)]
    || {
      if !a.iter().all(|&v| v == 255) {
        return false;
      }
      for (dst, ((&r, &g), &b)) in out.iter_mut().zip(r.iter().zip(g).zip(b)) {
        *dst = [r, g, b, 255];
      }
      true
    },
  )
}

#[inline(never)]
fn interleave_alpha(out: &mut [Pixel], r: &[u8], g: &[u8], b: &[u8], a: &[u8]) {
  for (dst, (((&r, &g), &b), &alpha)) in out.iter_mut().zip(r.iter().zip(g).zip(b).zip(a)) {
    if alpha == 255 || alpha == 0 {
      *dst = [r, g, b, alpha];
    } else {
      let scale = (255_u64 << 24) / u64::from(alpha);
      *dst = [
        ((u64::from(r) * scale + (1 << 23)) >> 24) as u8,
        ((u64::from(g) * scale + (1 << 23)) >> 24) as u8,
        ((u64::from(b) * scale + (1 << 23)) >> 24) as u8,
        alpha,
      ];
    }
  }
}

#[inline(never)]
fn interleave_row(out: &mut [Pixel], r: &[u8], g: &[u8], b: &[u8], a: &[u8]) {
  if !interleave_opaque(out, r, g, b, a) {
    interleave_alpha(out, r, g, b, a);
  }
}

#[cfg_attr(target_arch = "wasm32", optimize(size))]
#[inline(never)]
pub(super) fn rgba(source: &[Pixel], width: usize, target: (usize, usize)) -> Vec<Pixel> {
  if target.1 == 0 {
    return Vec::new();
  }
  let height = source.len() / width;
  let mut scalers = array::from_fn::<_, 4, _>(|_| Scaler::new((width, height), target));
  let mut src_rows = array::from_fn::<_, 4, _>(|_| vec![0_u8; width]);
  let mut result = vec![[0; 4]; target.0 * target.1];
  let mut out_y = 0_usize;

  if scalers[0].identity {
    for (line, out) in source
      .chunks_exact(width)
      .zip(result.chunks_exact_mut(width))
    {
      deinterleave_row(line, &mut src_rows);
      interleave_row(out, &src_rows[0], &src_rows[1], &src_rows[2], &src_rows[3]);
    }
    return result;
  }

  if height >= target.1 {
    for line in source.chunks_exact(width) {
      deinterleave_row(line, &mut src_rows);
      let mut emitted = false;
      for c in 0..4 {
        emitted = scalers[c].push_downscale(&src_rows[c]);
      }
      if emitted {
        let out = &mut result[out_y * target.0..(out_y + 1) * target.0];
        interleave_row(
          out,
          &scalers[0].out_row,
          &scalers[1].out_row,
          &scalers[2].out_row,
          &scalers[3].out_row,
        );
        out_y += 1;
      }
    }
    return result;
  }

  let mut out_rows = array::from_fn::<_, 4, _>(|_| vec![0_u8; target.0]);
  for line in source.chunks_exact(width) {
    deinterleave_row(line, &mut src_rows);
    for c in 0..4 {
      scalers[c].start_upscale_row(&src_rows[c]);
    }
    while scalers[0].next_upscale_row(&mut out_rows[0]) {
      for c in 1..4 {
        let emitted = scalers[c].next_upscale_row(&mut out_rows[c]);
        debug_assert!(emitted);
      }
      let out = &mut result[out_y * target.0..(out_y + 1) * target.0];
      interleave_row(out, &out_rows[0], &out_rows[1], &out_rows[2], &out_rows[3]);
      out_y += 1;
    }
  }
  result
}

#[cfg(test)]
mod tests {
  use std::mem;

  use super::{ONE, Pixel, Scaler, plane, rgba, rounded};

  fn reference_horizontal(source: &[u8], row: &mut [u32]) {
    let width = row.len();
    if source.len() < width {
      let span = width - 1;
      for (x, out) in row.iter_mut().enumerate() {
        let position = x * (source.len() - 1);
        let left = position / span;
        let weight = position % span;
        let right = (left + 1).min(source.len() - 1);
        *out = (usize::from(source[left]) * (span - weight) + usize::from(source[right]) * weight)
          as u32;
      }
      return;
    }

    let scale = ONE / width as u64;
    let mut sum = 0;
    let mut used = 0;
    for (x, out) in row.iter_mut().enumerate() {
      let end = (x + 1) * source.len();
      let next = end.div_ceil(width);
      sum += source[used..next]
        .iter()
        .map(|&v| u32::from(v))
        .sum::<u32>();
      let fraction = (next * width - end) as u32 * u32::from(source[next - 1]);
      *out = sum * width as u32 - fraction;
      sum = rounded(u64::from(fraction) * scale) as u32;
      used = next;
    }
  }

  fn reference_plane(source: &[u8], stride: usize, (width, height): (usize, usize)) -> Vec<u8> {
    let rows = source.len() / stride;
    let span = if stride < width { width - 1 } else { stride };
    let scale = if rows < height {
      ONE / span as u64
    } else {
      ONE * height as u64 / (span as u64 * rows as u64)
    };
    let mut row = vec![0_u32; width];
    let mut previous = vec![0_u32; if rows < height { width } else { 0 }];
    let mut sums = vec![0_u64; if rows < height { 0 } else { width }];
    let mut output = vec![0_u8; width * height];
    let mut out_y = 0;

    for (input, line) in source.chunks_exact(stride).enumerate() {
      if rows < height {
        mem::swap(&mut previous, &mut row);
        reference_horizontal(line, &mut row);
        while out_y < height {
          let position = out_y * (rows - 1);
          let vspan = height - 1;
          if position.div_ceil(vspan) != input {
            break;
          }
          let weight = (input * vspan - position) as u64 * ONE / vspan as u64;
          for (x, (&a, &b)) in previous.iter().zip(&row).enumerate() {
            let value = rounded(u64::from(a) * weight + u64::from(b) * (ONE - weight));
            output[out_y * width + x] = rounded(value * scale).min(255) as u8;
          }
          out_y += 1;
        }
      } else {
        reference_horizontal(line, &mut row);
        let end = (out_y + 1) * rows;
        if (input + 1) * height < end {
          for (sum, &value) in sums.iter_mut().zip(&row) {
            *sum += u64::from(value);
          }
          continue;
        }
        let weight = (ONE / height as u64) * ((input + 1) * height - end) as u64;
        for (x, (sum, &value)) in sums.iter_mut().zip(&row).enumerate() {
          let rest = (u64::from(value) * weight) >> 32;
          let used = *sum + u64::from(value) - rest;
          output[out_y * width + x] = rounded(used * scale).min(255) as u8;
          *sum = rest;
        }
        out_y += 1;
      }
    }
    output
  }

  fn reference_rgba(source: &[Pixel], width: usize, target: (usize, usize)) -> Vec<Pixel> {
    let mut result = vec![[0; 4]; target.0 * target.1];
    for channel in 0..4 {
      let samples: Vec<_> = source
        .iter()
        .map(|pixel| {
          if channel == 3 {
            pixel[3]
          } else {
            ((u32::from(pixel[channel]) * u32::from(pixel[3]) * ((1 << 24) / 255) + (1 << 23))
              >> 24) as u8
          }
        })
        .collect();
      for (pixel, value) in result
        .iter_mut()
        .zip(reference_plane(&samples, width, target))
      {
        pixel[channel] = value;
      }
    }
    for pixel in &mut result {
      let alpha = u64::from(pixel[3]);
      if alpha != 0 && alpha != 255 {
        let scale = (255 << 24) / alpha;
        for value in &mut pixel[..3] {
          *value = ((u64::from(*value) * scale + (1 << 23)) >> 24) as u8;
        }
      }
    }
    result
  }

  #[test]
  fn zero_target_height_returns_empty() {
    let gray = vec![128_u8; 45 * 38];
    let pixels = vec![[10_u8, 20, 30, 255]; 45 * 38];
    for target in [(10, 0), (1, 0), (45, 0)] {
      assert!(plane(&gray, 45, target).is_empty());
      assert!(rgba(&pixels, 45, target).is_empty());
      let mut scaler = Scaler::new((45, 38), target);
      let mut emitted = 0_usize;
      for row in gray.as_chunks::<45>().0 {
        scaler.push_row(row, &mut |_| emitted += 1);
      }
      assert_eq!(emitted, 0);
    }
  }

  /// The scale keeps 32 bits of a fraction, which costs one level at this size.
  #[test]
  fn a_large_white_picture_stays_white_in_one_pixel() {
    assert_eq!(plane(&vec![255; 6000 * 4000], 6000, (1, 1)), [254]);
  }

  #[test]
  fn plane_and_rgba_match_reference_bit_for_bit() {
    let cases = [
      ((1, 1), (1, 1)),
      ((1, 1), (7, 5)),
      ((1, 10), (15, 30)),
      ((10, 1), (30, 15)),
      ((16, 16), (16, 16)),
      ((16, 16), (8, 8)),
      ((24, 18), (8, 6)),
      ((37, 29), (13, 11)),
      ((65, 63), (22, 19)),
      ((13, 9), (40, 37)),
      ((13, 40), (37, 11)),
      ((40, 13), (11, 37)),
      ((64, 48), (1, 1)),
      ((64, 48), (64, 1)),
      ((64, 48), (1, 48)),
      ((97, 53), (38, 25)),
      ((32, 2), (8, 40)),
      ((32, 2), (32, 40)),
      ((64, 1), (8, 1)),
      ((64, 2), (8, 2)),
      ((16, 3), (4, 12)),
    ];
    let mut seed = 0x1234_5678_u32;
    let mut next_u8 = || {
      seed ^= seed << 13;
      seed ^= seed >> 17;
      seed ^= seed << 5;
      seed as u8
    };

    for (src_size, dst_size) in cases {
      let n = src_size.0 * src_size.1;
      let gray: Vec<u8> = (0..n).map(|_| next_u8()).collect();
      assert_eq!(
        plane(&gray, src_size.0, dst_size),
        reference_plane(&gray, src_size.0, dst_size),
        "plane {src_size:?} -> {dst_size:?}"
      );

      let opaque: Vec<Pixel> = (0..n)
        .map(|_| [next_u8(), next_u8(), next_u8(), 255])
        .collect();
      assert_eq!(
        rgba(&opaque, src_size.0, dst_size),
        reference_rgba(&opaque, src_size.0, dst_size),
        "rgba opaque {src_size:?} -> {dst_size:?}"
      );

      let alphas = [0_u8, 1, 64, 127, 128, 254, 255];
      let mixed: Vec<Pixel> = (0..n)
        .map(|i| [next_u8(), next_u8(), next_u8(), alphas[i % alphas.len()]])
        .collect();
      assert_eq!(
        rgba(&mixed, src_size.0, dst_size),
        reference_rgba(&mixed, src_size.0, dst_size),
        "rgba mixed {src_size:?} -> {dst_size:?}"
      );
    }
  }
}
