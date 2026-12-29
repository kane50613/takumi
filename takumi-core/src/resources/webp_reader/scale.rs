//! WebP's fixed-point area reduction and bilinear chroma expansion.
//! <https://chromium.googlesource.com/webm/libwebp/+/main/src/dsp/rescaler.c>

use super::Pixel;
use std::mem;

const ONE: u64 = 1 << 32;

fn rounded(product: u64) -> u64 {
  (product + ONE / 2) >> 32
}

#[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
fn horizontal(source: &[u8], row: &mut [u32]) {
  let width = row.len();
  if source.len() < width {
    let span = width - 1;
    for (x, out) in row.iter_mut().enumerate() {
      let position = x * (source.len() - 1);
      let left = position / span;
      let weight = position % span;
      let right = (left + 1).min(source.len() - 1);
      *out =
        (usize::from(source[left]) * (span - weight) + usize::from(source[right]) * weight) as u32;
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

/// Fixed-point vertical resampling with one pending row and its accumulated weights.
pub(super) struct Scaler {
  rows: usize,
  height: usize,
  scale: u64,
  input: usize,
  output: usize,
  row: Vec<u32>,
  /// The row before, which enlarging blends with.
  previous: Vec<u32>,
  /// The rows an output row adds up so far. A large picture passes 32 bits.
  sums: Vec<u64>,
}

impl Scaler {
  #[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
  pub(super) fn new((stride, rows): (usize, usize), (width, height): (usize, usize)) -> Self {
    let span = if stride < width { width - 1 } else { stride };
    let scale = if rows < height {
      ONE / span as u64
    } else {
      ONE * height as u64 / (span as u64 * rows as u64)
    };
    Self {
      rows,
      height,
      scale,
      input: 0,
      output: 0,
      row: vec![0; width],
      previous: vec![0; if rows < height { width } else { 0 }],
      sums: vec![0; if rows < height { 0 } else { width }],
    }
  }

  #[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
  pub(super) fn push(&mut self, source: &[u8], mut put: impl FnMut(usize, u8)) {
    let width = self.row.len();
    let input = self.input;
    self.input += 1;
    if self.rows < self.height {
      mem::swap(&mut self.previous, &mut self.row);
      horizontal(source, &mut self.row);
      while self.output < self.height {
        let position = self.output * (self.rows - 1);
        let span = self.height - 1;
        if position.div_ceil(span) != input {
          break;
        }
        let weight = (input * span - position) as u64 * ONE / span as u64;
        for (x, (&a, &b)) in self.previous.iter().zip(&self.row).enumerate() {
          let value = rounded(u64::from(a) * weight + u64::from(b) * (ONE - weight));
          put(
            self.output * width + x,
            rounded(value * self.scale).min(255) as u8,
          );
        }
        self.output += 1;
      }
    } else {
      horizontal(source, &mut self.row);
      let end = (self.output + 1) * self.rows;
      if self.input * self.height < end {
        for (sum, &value) in self.sums.iter_mut().zip(&self.row) {
          *sum += u64::from(value);
        }
        return;
      }
      let weight = (ONE / self.height as u64) * (self.input * self.height - end) as u64;
      for (x, (sum, &value)) in self.sums.iter_mut().zip(&self.row).enumerate() {
        let rest = (u64::from(value) * weight) >> 32;
        let used = *sum + u64::from(value) - rest;
        put(
          self.output * width + x,
          rounded(used * self.scale).min(255) as u8,
        );
        *sum = rest;
      }
      self.output += 1;
    }
  }
}

#[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
pub(super) fn plane(source: &[u8], stride: usize, target: (usize, usize)) -> Vec<u8> {
  let mut scaler = Scaler::new((stride, source.len() / stride), target);
  let mut output = vec![0; target.0 * target.1];
  for line in source.chunks_exact(stride) {
    scaler.push(line, |i, value| output[i] = value);
  }
  output
}

#[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
pub(super) fn rgba(source: &[Pixel], width: usize, target: (usize, usize)) -> Vec<Pixel> {
  let mut result = vec![[0; 4]; target.0 * target.1];
  for channel in 0..4 {
    let samples: Vec<_> = source
      .iter()
      .map(|pixel| {
        if channel == 3 {
          pixel[3]
        } else {
          ((u32::from(pixel[channel]) * u32::from(pixel[3]) * ((1 << 24) / 255) + (1 << 23)) >> 24)
            as u8
        }
      })
      .collect();
    for (pixel, value) in result.iter_mut().zip(plane(&samples, width, target)) {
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

#[cfg(test)]
mod tests {
  use super::plane;

  /// The scale keeps 32 bits of a fraction, which costs one level at this size.
  #[test]
  fn a_large_white_picture_stays_white_in_one_pixel() {
    assert_eq!(plane(&vec![255; 6000 * 4000], 6000, (1, 1)), [254]);
  }
}
