//! VP8 key frames, using the decoder's unfiltered reconstruction for prediction.

use std::array;

use super::{
  BANDS, DC, DEFAULT_PROBABILITIES, GRADIENT, HORIZONTAL, LARGE, MODE_PROBABILITIES, Plane,
  Segment, UPDATE_PROBABILITIES, VERTICAL, ZIGZAG, block_averages, walsh,
};
use crate::resources::webp_writer::alpha_stream;

const DETAIL: usize = 0;
const FLAT: usize = 1;
const SMOOTH: usize = 2;

struct Partition {
  bytes: Vec<u8>,
  low: u32,
  range: u32,
  pending: u32,
}

impl Partition {
  #[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
  fn new() -> Self {
    Self {
      bytes: Vec::new(),
      low: 0,
      range: 255,
      pending: 0,
    }
  }

  #[cfg_attr(not(target_arch = "wasm32"), inline)]
  #[cfg_attr(target_arch = "wasm32", optimize(speed), inline(never))]
  fn bit(&mut self, one: bool, probability: u8) {
    let split = 1 + (((self.range - 1) * u32::from(probability)) >> 8);
    if one {
      self.low += split;
      self.range -= split;
    } else {
      self.range = split;
    }
    let shift = self.range.leading_zeros() - 24;
    self.low <<= shift;
    self.range <<= shift;
    self.pending += shift;
    if self.pending >= 16 {
      self.pending -= 8;
      let byte = self.low >> (self.pending + 8);
      self.low -= byte << (self.pending + 8);
      if byte > 255 {
        for previous in self.bytes.iter_mut().rev() {
          *previous = previous.wrapping_add(1);
          if *previous != 0 {
            break;
          }
        }
      }
      self.bytes.push(byte as u8);
    }
  }

  #[cfg_attr(target_arch = "wasm32", optimize(speed), inline(never))]
  fn number(&mut self, value: u32, length: u32) {
    for i in (0..length).rev() {
      self.bit(value & (1 << i) != 0, 128);
    }
  }

  fn finish(mut self) -> Vec<u8> {
    self.number(0, 32);
    self.bytes
  }

  fn parameter(&mut self, value: i32, bits: u32) {
    self.bit(value != 0, 128);
    if value != 0 {
      self.number((value as u32) << 1, bits + 1);
    }
  }

  // https://www.rfc-editor.org/rfc/rfc6386#section-9.3
  #[cfg_attr(target_arch = "wasm32", optimize(speed), inline(never))]
  fn frame(segments: &[Segment; 3], counts: [u32; 3], probabilities: &[u8]) -> (Self, [u8; 2]) {
    let [detail, flat, smooth] = counts;
    let mut header = Self::new();
    let probability =
      |left: u32, right: u32| (left * 255).checked_div(left + right).unwrap_or(255) as u8;
    let map = [
      probability(detail + flat, smooth),
      probability(detail, flat),
    ];
    header.number(0, 2);
    header.number(0b1111, 4);
    for segment in segments {
      header.parameter(segment.quantizer, 7);
    }
    header.bit(false, 128);
    for segment in segments {
      header.parameter(segment.filter_level, 6);
    }
    header.bit(false, 128);
    for p in map {
      header.bit(true, 128);
      header.number(u32::from(p), 8);
    }
    header.bit(false, 128);
    let level = segments[SMOOTH].filter_level as u32;
    header.bit(false, 128);
    header.number(level, 6);
    header.number(level.max(1).ilog2(), 3);
    header.number(0, 3);
    header.number(segments[DETAIL].quantizer as u32, 7);
    header.number(0, 6);
    let defaults = DEFAULT_PROBABILITIES
      .as_flattened()
      .as_flattened()
      .as_flattened();
    let updates = UPDATE_PROBABILITIES
      .as_flattened()
      .as_flattened()
      .as_flattened();
    for ((&probability, &old), &update) in probabilities.iter().zip(defaults).zip(updates) {
      header.bit(probability != old, update);
      if probability != old {
        header.number(u32::from(probability), 8);
      }
    }
    (header, map)
  }

  #[cfg_attr(target_arch = "wasm32", optimize(speed))]
  fn luma(&mut self, y: u8) {
    self.bit(true, 145);
    let high = matches!(y, HORIZONTAL | GRADIENT);
    self.bit(high, 156);
    self.bit(
      matches!(y, VERTICAL | GRADIENT),
      if high { 128 } else { 163 },
    );
  }

  #[cfg_attr(target_arch = "wasm32", optimize(speed))]
  fn chroma(&mut self, uv: u8) {
    for (mode, probability) in [(DC, 142), (VERTICAL, 114), (HORIZONTAL, 183)] {
      self.bit(uv != mode, probability);
      if uv == mode {
        break;
      }
    }
  }
}

const NODES: usize = 4 * 8 * 3 * 11;

struct Tokens {
  bits: Partition,
  counts: Box<[[u32; 2]]>,
  pending: Vec<u16>,
  probabilities: Vec<u8>,
}

impl Tokens {
  #[cfg_attr(target_arch = "wasm32", optimize(speed), inline(never))]
  fn new() -> Self {
    Self {
      bits: Partition::new(),
      counts: vec![[0; 2]; NODES].into_boxed_slice(),
      pending: Vec::new(),
      probabilities: Vec::new(),
    }
  }

  #[cfg_attr(target_arch = "wasm32", optimize(speed), inline(never))]
  fn bit(&mut self, one: bool, index: usize) {
    if self.probabilities.is_empty() {
      if index < NODES {
        self.counts[index][usize::from(one)] += 1;
      }
      self.pending.push((index as u16) * 2 + u16::from(one));
    } else {
      self.bits.bit(one, self.probabilities[index]);
    }
  }

  #[cfg_attr(target_arch = "wasm32", optimize(speed))]
  fn fixed(&mut self, one: bool, probability: u8) {
    self.bit(one, NODES + usize::from(probability));
  }

  #[cfg_attr(target_arch = "wasm32", optimize(speed))]
  fn train(&mut self) {
    if !self.probabilities.is_empty() {
      return;
    }
    let defaults = DEFAULT_PROBABILITIES
      .as_flattened()
      .as_flattened()
      .as_flattened();
    let updates = UPDATE_PROBABILITIES
      .as_flattened()
      .as_flattened()
      .as_flattened();
    for ((&[zeros, ones], &old), &update) in self.counts.iter().zip(defaults).zip(updates) {
      let total = zeros + ones;
      let mut probability = old;
      if let Some(ratio) = (zeros * 256 + total / 2).checked_div(total) {
        let candidate = ratio.clamp(1, 255) as u8;
        let cost = |p: u8| {
          let p = f32::from(p);
          -(zeros as f32 * p.log2() + ones as f32 * (256. - p).log2())
        };
        let update_cost = 8. + (f32::from(update) / (256. - f32::from(update))).log2();
        if cost(old) - cost(candidate) > update_cost {
          probability = candidate;
        }
      }
      self.probabilities.push(probability);
    }
    self.probabilities.extend(0..=255);
    for token in self.pending.drain(..) {
      self
        .bits
        .bit(token & 1 != 0, self.probabilities[usize::from(token >> 1)]);
    }
  }

  #[cfg_attr(target_arch = "wasm32", optimize(speed))]
  fn block(&mut self, block: &[i16; 16], kind: usize, above: &mut u8, left: &mut u8) {
    let mut context = usize::from(*above + *left);
    let first = usize::from(kind == 0);
    let mut end = 16;
    while end > first && block[usize::from(ZIGZAG[end - 1])] == 0 {
      end -= 1;
    }
    *above = u8::from(end > first);
    *left = *above;
    for place in first..16 {
      let p = ((kind * 8 + usize::from(BANDS[place])) * 3 + context) * 11;
      if place == first || context != 0 {
        self.bit(place < end, p);
        if place == end {
          break;
        }
      }
      let value = block[usize::from(ZIGZAG[place])];
      let magnitude = value.unsigned_abs();
      context = usize::from(magnitude.min(2));
      self.bit(value != 0, p + 1);
      if value == 0 {
        continue;
      }
      self.bit(magnitude > 1, p + 2);
      if magnitude > 1 {
        self.magnitude(magnitude, p);
      }
      self.fixed(value < 0, 128);
    }
  }

  #[cfg_attr(target_arch = "wasm32", optimize(speed))]
  fn magnitude(&mut self, n: u16, p: usize) {
    self.bit(n > 4, p + 3);
    if n <= 4 {
      self.bit(n > 2, p + 4);
      if n > 2 {
        self.bit(n == 4, p + 5);
      }
      return;
    }
    self.bit(n > 10, p + 6);
    if n <= 10 {
      self.bit(n > 6, p + 7);
      if n <= 6 {
        self.fixed(n == 6, 159);
      } else {
        self.fixed(n >= 9, 165);
        self.fixed(n & 1 == 0, 145);
      }
      return;
    }
    let group = ((n - 3).ilog2() as usize - 3).min(3);
    self.bit(group >= 2, p + 8);
    self.bit(group & 1 != 0, p + 9 + group / 2);
    let extra = n - 3 - (8 << group);
    for (bit, &probability) in LARGE[group].iter().rev().enumerate().rev() {
      self.fixed(extra & (1 << bit) != 0, probability);
    }
  }
}

// https://chromium.googlesource.com/webm/libwebp/+/main/src/dsp/enc.c#FTransform_C
#[cfg_attr(target_arch = "wasm32", optimize(speed), inline(never))]
fn forward(mut values: [i32; 16]) -> [i32; 16] {
  for row in values.as_chunks_mut::<4>().0 {
    let [a, b, c, d] = *row;
    *row = [
      (a + b + c + d) * 8,
      ((b - c) * 2217 + (a - d) * 5352 + 1812) >> 9,
      (a - b - c + d) * 8,
      ((a - d) * 2217 - (b - c) * 5352 + 937) >> 9,
    ];
  }
  for x in 0..4 {
    let [a, b, c, d] = array::from_fn(|y| values[x + y * 4]);
    values[x] = (a + b + c + d + 7) >> 4;
    values[x + 4] = (((b - c) * 2217 + (a - d) * 5352 + 12000) >> 16) + i32::from(a != d);
    values[x + 8] = (a - b - c + d + 7) >> 4;
    values[x + 12] = ((a - d) * 2217 - (b - c) * 5352 + 51000) >> 16;
  }
  values
}

#[cfg_attr(target_arch = "wasm32", optimize(speed), inline(never))]
fn quantize(values: [i32; 16], steps: [i32; 2]) -> ([i16; 16], [i16; 16]) {
  let mut levels = [0; 16];
  let reconstructed = array::from_fn(|i| {
    let step = steps[usize::from(i != 0)];
    let value = values[i];
    let level = value.signum() * ((value.abs() + step / 2) / step).min(2047);
    levels[i] = level as i16;
    (level * step) as i16
  });
  (levels, reconstructed)
}

struct Samples {
  y: [u8; 256],
  uv: [[u8; 64]; 2],
}

impl Samples {
  #[cfg_attr(target_arch = "wasm32", optimize(speed), inline(never))]
  fn new(pixels: &[[u8; 4]], width: usize, height: usize, (x, y): (usize, usize)) -> Self {
    let mut samples = Self {
      y: [0; 256],
      uv: [[0; 64]; 2],
    };
    if 16 * x + 16 <= width && 16 * y + 16 <= height {
      let mut alpha_and = 255_u8;
      for j in 0..8 {
        let row0 = &pixels[(16 * y + 2 * j) * width + 16 * x..][..16];
        let row1 = &pixels[(16 * y + 2 * j + 1) * width + 16 * x..][..16];
        for i in 0..8 {
          let p00 = row0[2 * i];
          let p01 = row0[2 * i + 1];
          let p10 = row1[2 * i];
          let p11 = row1[2 * i + 1];
          alpha_and &= p00[3] & p01[3] & p10[3] & p11[3];
          let mut r = 0_i32;
          let mut g = 0_i32;
          let mut b = 0_i32;
          for (dy, pair) in [(0, [p00, p01]), (1, [p10, p11])] {
            for (dx, p) in pair.into_iter().enumerate() {
              let (pr, pg, pb) = (i32::from(p[0]), i32::from(p[1]), i32::from(p[2]));
              samples.y[(2 * j + dy) * 16 + 2 * i + dx] =
                (16 + ((16839 * pr + 33059 * pg + 6420 * pb + 32768) >> 16)) as u8;
              r += pr;
              g += pg;
              b += pb;
            }
          }
          samples.uv[0][j * 8 + i] =
            (128 + ((-9719 * r - 19081 * g + 28800 * b + 131072) >> 18)) as u8;
          samples.uv[1][j * 8 + i] =
            (128 + ((28800 * r - 24116 * g - 4684 * b + 131072) >> 18)) as u8;
        }
      }
      if alpha_and == 255 {
        return samples;
      }
      // Guess wrong: redo only 8x8 UV with alpha weighting.
      for j in 0..8 {
        let row0 = &pixels[(16 * y + 2 * j) * width + 16 * x..][..16];
        let row1 = &pixels[(16 * y + 2 * j + 1) * width + 16 * x..][..16];
        for i in 0..8 {
          let quad = [row0[2 * i], row0[2 * i + 1], row1[2 * i], row1[2 * i + 1]];
          let mut alpha = 0_i32;
          let mut rgb = [0_i32; 3];
          let mut weighted = [0_i32; 3];
          for p in quad {
            let [pr, pg, pb, pa] = p.map(i32::from);
            alpha += pa;
            rgb[0] += pr;
            rgb[1] += pg;
            rgb[2] += pb;
            weighted[0] += pr * pa;
            weighted[1] += pg * pa;
            weighted[2] += pb * pa;
          }
          if alpha != 0 && alpha != 4 * 255 {
            let [r, g, b] = weighted.map(|v| (v * 4 + alpha / 2) / alpha);
            samples.uv[0][j * 8 + i] =
              (128 + ((-9719 * r - 19081 * g + 28800 * b + 131072) >> 18)) as u8;
            samples.uv[1][j * 8 + i] =
              (128 + ((28800 * r - 24116 * g - 4684 * b + 131072) >> 18)) as u8;
          }
        }
      }
      return samples;
    }
    for j in 0..8 {
      for i in 0..8 {
        let mut rgb = [0; 3];
        let mut alpha = 0;
        let mut weighted = [0; 3];
        for dy in 0..2 {
          let row = (16 * y + 2 * j + dy).min(height - 1) * width;
          for dx in 0..2 {
            let pixel = pixels[row + (16 * x + 2 * i + dx).min(width - 1)];
            let [r, g, b, a] = pixel.map(i32::from);
            alpha += a;
            weighted[0] += r * a;
            weighted[1] += g * a;
            weighted[2] += b * a;
            samples.y[(2 * j + dy) * 16 + 2 * i + dx] =
              (16 + ((16839 * r + 33059 * g + 6420 * b + 32768) >> 16)) as u8;
            rgb[0] += r;
            rgb[1] += g;
            rgb[2] += b;
          }
        }
        let [r, g, b] = if alpha == 0 || alpha == 4 * 255 {
          rgb
        } else {
          weighted.map(|v| (v * 4 + alpha / 2) / alpha)
        };
        samples.uv[0][j * 8 + i] =
          (128 + ((-9719 * r - 19081 * g + 28800 * b + 131072) >> 18)) as u8;
        samples.uv[1][j * 8 + i] =
          (128 + ((28800 * r - 24116 * g - 4684 * b + 131072) >> 18)) as u8;
      }
    }
    samples
  }

  #[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
  fn segment(&self, step: i32) -> usize {
    if self.y == [self.y[0]; 256] && self.uv.iter().all(|plane| *plane == [plane[0]; 64]) {
      return FLAT;
    }
    // One DC step changes each sample by one eighth of the step.
    let limit = (step / 8).max(1) as u8;
    let smooth = |plane: &[u8], stride: usize| {
      plane
        .chunks_exact(stride)
        .all(|row| row.windows(2).all(|p| p[0].abs_diff(p[1]) <= limit))
        && plane
          .iter()
          .zip(&plane[stride..])
          .all(|(&a, &b)| a.abs_diff(b) <= limit)
    };
    // A glyph may interrupt a smooth ramp inside the block.
    let ramp = |row: &[u8]| {
      row[0] != row[15]
        && row
          .windows(2)
          .all(|pair| pair[0].abs_diff(pair[1]) <= limit)
    };
    if (smooth(&self.y, 16) && self.uv.iter().all(|plane| smooth(plane, 8)))
      || ramp(&self.y[..16])
      || ramp(&self.y[240..])
    {
      SMOOTH
    } else {
      DETAIL
    }
  }
}

type Position = (usize, usize);

#[cfg_attr(target_arch = "wasm32", optimize(speed), inline(never))]
fn predict<const N: usize>(
  planes: &mut [Plane],
  sources: &[[u8; N]],
  pos: Position,
  flat: bool,
) -> (u8, bool) {
  let mut best = (u32::MAX, DC);
  'modes: for mode in [DC, VERTICAL, HORIZONTAL, GRADIENT] {
    let mut error = 0;
    for (plane, source) in planes.iter_mut().zip(sources) {
      let size = N.isqrt();
      plane.predict(pos, size, mode);
      let start = plane.at(pos.0 * size, pos.1 * size);
      for (row, prediction) in source
        .chunks_exact(size)
        .zip(plane.samples[start..].chunks(plane.stride))
      {
        for (&a, &b) in row.iter().zip(&prediction[..size]) {
          error += u32::from(a.abs_diff(b));
        }
        if error >= best.0 || (flat && mode != DC && error > 0) {
          continue 'modes;
        }
      }
    }
    // A constant residual needs only DC. An inexact edge predictor would introduce AC.
    if error < best.0 && (!flat || mode == DC) {
      best = (error, mode);
    }
    if error == 0 {
      return (mode, true);
    }
  }
  for plane in planes {
    plane.predict(pos, plane.size, best.1);
  }
  (best.1, false)
}

#[cfg_attr(target_arch = "wasm32", optimize(speed))]
fn coefficient_cost(block: &[i16; 16]) -> u32 {
  let mut cost = 0;
  let mut end = 0;
  for (i, &index) in ZIGZAG.iter().enumerate() {
    let magnitude = block[usize::from(index)].unsigned_abs();
    if magnitude != 0 {
      cost += 2 + 2 * magnitude.ilog2();
      end = i as u32 + 1;
    }
  }
  cost + end
}

impl Plane {
  #[cfg_attr(target_arch = "wasm32", optimize(speed), inline(never))]
  fn try_small(
    &mut self,
    pos: Position,
    source: &[u8; 256],
    segment: &Segment,
    blocks: &mut [[i16; 16]],
    averages: &[i16; 16],
  ) -> Option<u16> {
    let budget = coefficient_cost(averages) + blocks.iter().map(coefficient_cost).sum::<u32>();
    if budget <= 16 {
      return None;
    }
    let start = self.at(pos.0 * 16, pos.1 * 16);
    let mut saved = [[0; 16]; 16];
    for (y, row) in saved.iter_mut().enumerate() {
      row.copy_from_slice(&self.samples[start + y * self.stride..][..16]);
    }
    let mut small = [[0; 16]; 16];
    let mut mask = 0;
    let mut cost = 16;
    for (i, block) in small.iter_mut().enumerate() {
      let x = i % 4 * 4;
      let y = i / 4 * 4;
      let at = start + y * self.stride + x;
      let edge = self.edge(at, Some([0; 4]));
      let residual = |plane: &Plane| -> [i32; 16] {
        array::from_fn(|j| {
          i32::from(source[(y + j / 4) * 16 + x + j % 4])
            - i32::from(plane.samples[at + j / 4 * plane.stride + j % 4])
        })
      };
      self.predict_small_block(at, DC, &edge);
      let flat = residual(self);
      self.predict_edge(at, 4, GRADIENT);
      let gradient = residual(self);
      let error = |v: &[i32; 16]| v.iter().map(|n| n.abs()).sum::<i32>();
      let values = if error(&flat) <= error(&gradient) {
        self.predict_small_block(at, DC, &edge);
        flat
      } else {
        mask |= 1 << i;
        cost += 1;
        gradient
      };
      let (levels, decoded) = quantize(forward(values), segment.steps[0]);
      cost += coefficient_cost(&levels);
      if cost >= budget {
        for (y, row) in saved.iter().enumerate() {
          self.samples[start + y * self.stride..][..16].copy_from_slice(row);
        }
        return None;
      }
      *block = levels;
      self.add_block(at, &decoded);
    }
    blocks.copy_from_slice(&small);
    Some(mask)
  }

  #[cfg_attr(target_arch = "wasm32", optimize(speed), inline(never))]
  fn encode(
    &mut self,
    pos: Position,
    source: &[u8],
    segment: &Segment,
    blocks: &mut [[i16; 16]],
    averages: Option<&mut [i16; 16]>,
  ) {
    let start = self.at(pos.0 * self.size, pos.1 * self.size);
    let count = self.size / 4;
    let mut dc = [0; 16];
    let mut rebuilt = [[0; 16]; 16];
    let steps = segment.steps[if averages.is_some() { 0 } else { 2 }];
    for (i, block) in blocks.iter_mut().enumerate() {
      let x = i % count * 4;
      let y = i / count * 4;
      let mut values = forward(array::from_fn(|j| {
        let (x, y) = (x + j % 4, y + j / 4);
        i32::from(source[y * self.size + x]) - i32::from(self.samples[start + y * self.stride + x])
      }));
      if averages.is_some() {
        dc[i] = values[0];
        values[0] = 0;
      }
      (*block, rebuilt[i]) = quantize(values, steps);
    }
    if let Some(averages) = averages {
      let (levels, values) = quantize(walsh(dc).map(|v| v >> 1), segment.steps[1]);
      *averages = levels;
      for (block, value) in rebuilt.iter_mut().zip(block_averages(values)) {
        block[0] = value;
      }
    }
    for (i, block) in rebuilt[..blocks.len()].iter().enumerate() {
      // Only the bottom row and right column feed the next unit's predictors.
      if i / count + 1 < count && i % count + 1 < count {
        continue;
      }
      self.add_block(start + 4 * (i / count * self.stride + i % count), block);
    }
  }
}

#[cfg_attr(target_arch = "wasm32", optimize(size))]
fn chunk(file: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
  file.extend(tag);
  file.extend((data.len() as u32).to_le_bytes());
  file.extend(data);
  file.resize(file.len().next_multiple_of(2), 0);
}

/// Encodes an RGBA picture as a VP8 key frame with a lossless alpha plane.
#[cfg_attr(target_arch = "wasm32", optimize(size))]
pub fn encode_webp_lossy(rgba: &[u8], (width, height): (u32, u32), quality: u8) -> Option<Vec<u8>> {
  if !(1..16384).contains(&width)
    || !(1..16384).contains(&height)
    || rgba.len() != width as usize * height as usize * 4
  {
    return None;
  }
  let pixels = rgba.as_chunks::<4>().0;
  let q = f32::from(quality.min(100)) / 100.;
  let compression = if q < 0.75 { q * 2. / 3. } else { 2. * q - 1. };
  let quantizer = (127. * (1. - compression.cbrt())) as i32;
  let mut segments = [quantizer, 0, quantizer / 2].map(|quantizer| {
    let mut segment = Segment {
      quantizer,
      ..Segment::default()
    };
    segment.set_steps([0; 5]);
    segment
  });
  segments[SMOOTH].filter_level = segments[SMOOTH].steps[0][1] / 4;
  let mut counts = [0; 3];
  let mut tokens = Tokens::new();
  let mut modes = Vec::new();
  let mut nonempty = 0_u32;
  let mut small_count = 0;
  let across = (width as usize).div_ceil(16);
  let mut planes = [
    Plane::new(across, 16),
    Plane::new(across, 8),
    Plane::new(across, 8),
  ];
  let mut above = vec![[0; 9]; across];
  for y in 0..(height as usize).div_ceil(16) {
    let mut left = [0; 9];
    for (x, above) in above.iter_mut().enumerate() {
      let pos = (x, y);
      let samples = Samples::new(pixels, width as usize, height as usize, pos);
      let id = samples.segment(segments[DETAIL].steps[0][1]);
      counts[id] += 1;
      let segment = &segments[id];
      let (luma, chroma) = planes.split_at_mut(1);
      let (y_mode, y_exact) = predict(luma, &[samples.y], pos, id == FLAT);
      let (uv_mode, uv_exact) = predict(chroma, &samples.uv, pos, id == FLAT);

      let mut blocks = [[0; 16]; 24];
      let mut averages = [0; 16];
      if !y_exact {
        luma[0].encode(
          pos,
          &samples.y,
          segment,
          &mut blocks[..16],
          Some(&mut averages),
        );
      }
      let small = if id != FLAT && !y_exact && small_count < (1 << 22) / (16 * 2 * 8) {
        luma[0].try_small(pos, &samples.y, segment, &mut blocks[..16], &averages)
      } else {
        None
      };
      if small.is_some() {
        small_count += 1;
        averages = [0; 16];
      }
      if !uv_exact {
        for ((plane, source), blocks) in chroma
          .iter_mut()
          .zip(&samples.uv)
          .zip(blocks[16..].chunks_mut(4))
        {
          plane.encode(pos, source, segment, blocks, None);
        }
      }
      let empty = averages == [0; 16] && blocks == [[0; 16]; 24];
      modes.push((y_mode, uv_mode, empty, small, id));
      if empty {
        let kept = usize::from(small.is_some());
        above[kept..].fill(0);
        left[kept..].fill(0);
        continue;
      }
      nonempty += 1;
      if tokens.pending.len() >= 1 << 20 {
        tokens.train();
      }
      let kind = if small.is_some() {
        3
      } else {
        tokens.block(&averages, 1, &mut above[0], &mut left[0]);
        0
      };
      for (start, flag, size, kind) in [(0, 1, 4, kind), (16, 5, 2, 2), (20, 7, 2, 2)] {
        for i in 0..size * size {
          tokens.block(
            &blocks[start + i],
            kind,
            &mut above[flag + i % size],
            &mut left[flag + i / size],
          );
        }
      }
    }
    for plane in &mut planes {
      let last = plane.at(0, (y + 1) * plane.size - 1) - 1;
      plane
        .samples
        .copy_within(last..last + plane.stride, plane.stride * (plane.size / 2));
      plane.top += plane.size;
    }
  }
  tokens.train();
  let (mut header, map) = Partition::frame(&segments, counts, &tokens.probabilities);
  let skip = nonempty < modes.len() as u32;
  let probability = (nonempty * 255 / modes.len() as u32) as u8;
  header.bit(skip, 128);
  if skip {
    header.number(u32::from(probability), 8);
  }
  let mut top = vec![[DC; 4]; across];
  let mut left = [DC; 4];
  for (i, (y, uv, empty, small, id)) in modes.into_iter().enumerate() {
    let x = i % across;
    if x == 0 {
      left = [DC; 4];
    }
    header.bit(id == SMOOTH, map[0]);
    if id == SMOOTH {
      header.bit(false, 255);
    } else {
      header.bit(id == FLAT, map[1]);
    }
    if skip {
      header.bit(empty, probability);
    }
    if let Some(mask) = small {
      header.bit(false, 145);
      for j in 0..16 {
        let mode = ((mask >> j) & 1) as u8;
        let p = &MODE_PROBABILITIES[usize::from(top[x][j % 4])][usize::from(left[j / 4])];
        header.bit(mode != DC, p[0]);
        if mode == GRADIENT {
          header.bit(false, p[1]);
        }
        top[x][j % 4] = mode;
        left[j / 4] = mode;
      }
    } else {
      header.luma(y);
      top[x] = [y; 4];
      left = [y; 4];
    }
    header.chroma(uv);
  }
  let header = header.finish();
  if header.len() >= 1 << 19 {
    return None;
  }
  let mut vp8 = Vec::new();
  vp8.extend(&((header.len() as u32) << 5 | 16).to_le_bytes()[..3]);
  vp8.extend([0x9d, 1, 0x2a]);
  vp8.extend((width as u16).to_le_bytes());
  vp8.extend((height as u16).to_le_bytes());
  vp8.extend(header);
  vp8.extend(tokens.bits.finish());
  let mut file = b"RIFF\0\0\0\0WEBP".to_vec();
  if pixels.iter().any(|p| p[3] != 255) {
    let mut flags = vec![16, 0, 0, 0];
    flags.extend(&(width - 1).to_le_bytes()[..3]);
    flags.extend(&(height - 1).to_le_bytes()[..3]);
    chunk(&mut file, b"VP8X", &flags);
    chunk(&mut file, b"ALPH", &alpha_stream(pixels, width as usize));
  }
  chunk(&mut file, b"VP8 ", &vp8);
  let size = (file.len() - 8) as u32;
  file[4..8].copy_from_slice(&size.to_le_bytes());
  Some(file)
}

#[cfg(test)]
mod tests {
  use super::Samples;

  #[test]
  fn transparent_neighbors_do_not_desaturate_a_colored_line() {
    let blue = [0, 0, 255, 255];
    let clear = [0; 4];
    let line = Samples::new(&[blue, clear, blue, clear], 2, 2, (0, 0));
    let solid = Samples::new(&[blue; 4], 2, 2, (0, 0));
    for (line, solid) in line.uv.iter().zip(solid.uv) {
      assert_eq!(line[0], solid[0]);
    }
  }
}
