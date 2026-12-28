//! WebP's fixed-point area reduction and bilinear chroma expansion.
//! <https://chromium.googlesource.com/webm/libwebp/+/main/src/dsp/rescaler.c>

use super::Pixel;
use std::mem;

const ONE: u64 = 1 << 32;

fn rounded(product: u64) -> u64 {
  (product + ONE / 2) >> 32
}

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

pub(super) fn plane(source: &[u8], stride: usize, (width, height): (usize, usize)) -> Vec<u8> {
  let rows = source.len() / stride;
  let span = if stride < width { width - 1 } else { stride };
  let mut output = vec![0; width * height];
  let mut row = vec![0u32; width];
  let mut sums = vec![0u32; width];
  if rows < height {
    let scale = ONE / span as u64;
    let mut last = 0;
    horizontal(&source[..stride], &mut row);
    for (y, dest) in output.chunks_exact_mut(width).enumerate() {
      let position = y * (rows - 1);
      let next = position.div_ceil(height - 1);
      if next != last {
        mem::swap(&mut sums, &mut row);
        horizontal(&source[next * stride..][..stride], &mut row);
        last = next;
      }
      let weight = (next * (height - 1) - position) as u64 * ONE / (height - 1) as u64;
      for ((out, &a), &b) in dest.iter_mut().zip(&sums).zip(&row) {
        let value = rounded(u64::from(a) * weight + u64::from(b) * (ONE - weight));
        *out = rounded(value * scale).min(255) as u8;
      }
    }
  } else {
    let scale = ONE * height as u64 / (span * rows) as u64;
    let mut used = 0;
    for (y, dest) in output.chunks_exact_mut(width).enumerate() {
      let end = (y + 1) * rows;
      let next = end.div_ceil(height);
      for line in source[used * stride..next * stride].chunks_exact(stride) {
        horizontal(line, &mut row);
        for (sum, &value) in sums.iter_mut().zip(&row) {
          *sum = sum.wrapping_add(value);
        }
      }
      let weight = (ONE / height as u64) * (next * height - end) as u64;
      for ((out, sum), &value) in dest.iter_mut().zip(&mut sums).zip(&row) {
        let rest = ((u64::from(value) * weight) >> 32) as u32;
        *out = rounded(u64::from(sum.wrapping_sub(rest)) * scale).min(255) as u8;
        *sum = rest;
      }
      used = next;
    }
  }
  output
}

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
