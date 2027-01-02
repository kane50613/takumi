//! What makes a picture's pixels repeat or lie near 0, and the numbers a reader needs to undo it.

use std::array;

use super::{BLOCK, LEVELS, Pixel, THOROUGH, code::Bits, tokens::color_hash};

/// At most 256 colors, each found by a hash of its channels.
pub(super) struct Palette {
  pub(super) colors: Vec<Pixel>,
  pub(super) slots: [u16; Self::SLOTS],
}

impl Palette {
  pub(super) const SLOT_BITS: u32 = 10;
  pub(super) const SLOTS: usize = 1 << Self::SLOT_BITS;

  /// The colors of `pixels`, sorted. `None` when a byte cannot tell them apart.
  pub(super) fn new(pixels: &[Pixel]) -> Option<Self> {
    let mut palette = Self {
      colors: Vec::new(),
      slots: [0; Self::SLOTS],
    };
    let mut previous = None;
    let (chunks, rest) = pixels.as_chunks::<8>();

    for &chunk in chunks {
      if previous == Some(chunk[0]) && chunk == [chunk[0]; 8] {
        continue;
      }
      for pixel in chunk {
        if !palette.insert(pixel, &mut previous) {
          return None;
        }
      }
    }
    for &pixel in rest {
      if !palette.insert(pixel, &mut previous) {
        return None;
      }
    }

    order_by_steps(&mut palette.colors);
    palette.slots.fill(0);

    for index in 0..palette.colors.len() {
      let slot = palette.slot(palette.colors[index]);

      palette.slots[slot] = index as u16 + 1;
    }

    Some(palette)
  }

  #[inline(always)]
  fn insert(&mut self, pixel: Pixel, previous: &mut Option<Pixel>) -> bool {
    if *previous == Some(pixel) {
      return true;
    }
    *previous = Some(pixel);
    let slot = self.slot(pixel);
    if self.slots[slot] == 0 {
      if self.colors.len() == LEVELS {
        return false;
      }
      self.colors.push(pixel);
      self.slots[slot] = self.colors.len() as u16;
    }
    true
  }

  /// The slot that holds a color, or the free one it belongs in.
  pub(super) fn slot(&self, pixel: Pixel) -> usize {
    let mut slot = color_hash(pixel, Self::SLOT_BITS);

    while let Some(index) = usize::from(self.slots[slot]).checked_sub(1)
      && self.colors[index] != pixel
    {
      slot = (slot + 1) % Self::SLOTS;
    }

    slot
  }

  /// The number of a color that the palette holds.
  pub(super) fn index(&self, pixel: Pixel) -> u16 {
    self.slots[self.slot(pixel)] - 1
  }

  /// How many pixels share one byte, as a power of two.
  pub(super) fn packing(&self) -> u32 {
    match self.colors.len() {
      ..=2 => 3,
      3..=4 => 2,
      5..=16 => 1,
      _ => 0,
    }
  }

  /// The pixels as indices, the first of a byte in its lowest bits.
  #[cfg_attr(not(target_arch = "wasm32"), optimize(speed))]
  pub(super) fn indices(&self, pixels: &[Pixel], width: usize) -> Vec<Pixel> {
    let packing = self.packing();
    let mut last = pixels[0];
    let mut index = self.index(last);
    let mut output =
      Vec::with_capacity(pixels.len().div_ceil(width) * width.div_ceil(1 << packing));

    if packing == 0 {
      let initial = index;
      let mut output = vec![[0, initial as u8, 0, 255]; pixels.len()];
      let mut at = 0;
      let (chunks, rest) = pixels.as_chunks::<8>();
      for &chunk in chunks {
        if chunk == [last; 8] {
          if index != initial {
            output[at..at + 8].fill([0, index as u8, 0, 255]);
          }
        } else {
          for (dst, pixel) in output[at..at + 8].iter_mut().zip(chunk) {
            if pixel != last {
              last = pixel;
              index = self.index(pixel);
            }
            *dst = [0, index as u8, 0, 255];
          }
        }
        at += 8;
      }
      for (dst, &pixel) in output[at..].iter_mut().zip(rest) {
        if pixel != last {
          last = pixel;
          index = self.index(pixel);
        }
        *dst = [0, index as u8, 0, 255];
      }
      return output;
    }

    if packing == 3 {
      for row in pixels.chunks(width) {
        let (chunks, rest) = row.as_chunks::<8>();
        for &chunk in chunks {
          if chunk == [last; 8] {
            output.push([0, if index == 0 { 0 } else { 0xFF }, 0, 255]);
            continue;
          }
          let mut byte = 0_u8;
          for (at, pixel) in chunk.into_iter().enumerate() {
            if pixel != last {
              last = pixel;
              index = self.index(pixel);
            }
            byte |= (index as u8) << at;
          }
          output.push([0, byte, 0, 255]);
        }
        if !rest.is_empty() {
          let mut byte = 0_u8;
          for (at, &pixel) in rest.iter().enumerate() {
            if pixel != last {
              last = pixel;
              index = self.index(pixel);
            }
            byte |= (index as u8) << at;
          }
          output.push([0, byte, 0, 255]);
        }
      }
      return output;
    }

    for row in pixels.chunks(width) {
      for group in row.chunks(1 << packing) {
        let mut byte = 0;

        for (at, &pixel) in group.iter().enumerate() {
          if pixel != last {
            last = pixel;
            index = self.index(pixel);
          }

          byte |= index << (at << (3 - packing));
        }

        output.push([0, byte as u8, 0, 255]);
      }
    }

    output
  }

  /// Writes the transform that names the colors.
  pub(super) fn write(&self, bits: &mut Bits) {
    let mut previous = [0; 4];
    let mut steps: Vec<_> = self
      .colors
      .iter()
      .map(|&color| {
        let step = difference(color, previous);

        previous = color;
        step
      })
      .collect();

    if green_explains(&steps).0 {
      subtract_green(&mut steps, bits);
    }
    bits.write(0b111, 3);
    bits.write(steps.len() as u32 - 1, 8);
    bits.picture(&steps, steps.len());
  }
}

/// Puts after each color the one nearest to it, since a file holds the steps between them.
#[cfg_attr(not(target_arch = "wasm32"), optimize(speed))]
pub(super) fn order_by_steps(colors: &mut [Pixel]) {
  let mut previous = [0; 4];

  colors.sort_unstable();
  for start in 0..colors.len() {
    let step = |&color: &Pixel| {
      let [red, green, blue, alpha] =
        difference(color, previous).map(|level| u32::from((level as i8).unsigned_abs()));

      // Alpha is mostly the same in all of them.
      (red + green + blue) * 9 + alpha
    };

    // Two passes, since the search for the least step alone takes vectors.
    let least = colors[start..].iter().map(step).min();

    if let Some(nearest) = colors[start..]
      .iter()
      .position(|color| Some(step(color)) == least)
    {
      colors.swap(start, start + nearest);
      previous = colors[start];
    }
  }
}

/// Each channel of one pixel less that of another.
#[inline(always)]
pub(super) fn difference(pixel: Pixel, other: Pixel) -> Pixel {
  array::from_fn(|channel| pixel[channel].wrapping_sub(other[channel]))
}

/// Whether residuals of red and blue are smaller as differences from green, by a sample.
#[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
#[cfg_attr(not(target_arch = "wasm32"), optimize(speed))]
pub(super) fn green_explains(residuals: &[Pixel]) -> (bool, u16) {
  const SAMPLE: usize = 1 << 16;
  let (mut plain, mut less_green) = (0_u32, 0_u32);
  let (mut sampled, mut zero) = (0_u32, 0_u32);

  for &[red, green, blue, alpha] in residuals.iter().step_by(residuals.len().div_ceil(SAMPLE)) {
    sampled += 1;
    zero += u32::from((red | green | blue | alpha) == 0);
    plain += size_of_level(red) + size_of_level(blue);
    less_green += size_of_level(red.wrapping_sub(green)) + size_of_level(blue.wrapping_sub(green));
  }

  let zero_per_mille = (zero * 1000).checked_div(sampled).unwrap_or(0) as u16;
  (less_green < plain, zero_per_mille)
}

pub(super) fn subtract_green(pixels: &mut [Pixel], bits: &mut Bits) {
  bits.write(0b101, 3);

  for pixel in pixels {
    *pixel = less_green(*pixel);
  }
}

/// A pixel with red and blue as differences from green.
#[inline(always)]
pub(super) fn less_green([red, green, blue, alpha]: Pixel) -> Pixel {
  [
    red.wrapping_sub(green),
    green,
    blue.wrapping_sub(green),
    alpha,
  ]
}

/// About the bits of a residual byte near 0 (`ceil(log2(|r as i8| + 1))`).
#[cfg(not(target_arch = "wasm32"))]
const LEVEL_BITS: [u8; 256] = {
  let mut table = [0_u8; 256];
  let mut i = 1_usize;

  while i < 256 {
    table[i] = 8 - (i as u8 as i8).unsigned_abs().leading_zeros() as u8;
    i += 1;
  }

  table
};

/// About the bits of a level that is most often near 0.
#[inline(always)]
pub(super) fn size_of_level(level: u8) -> u32 {
  #[cfg(target_arch = "wasm32")]
  {
    32 - u32::from((level as i8).unsigned_abs()).leading_zeros()
  }
  #[cfg(not(target_arch = "wasm32"))]
  {
    u32::from(LEVEL_BITS[usize::from(level)])
  }
}

/// The share of one channel that a factor finds in another.
#[inline(always)]
pub(super) fn share(factor: u8, level: u8) -> u8 {
  ((i32::from(factor as i8) * i32::from(level as i8)) >> 5) as u8
}

/// A pixel less the shares that a block's factors take from green and red.
#[inline(always)]
pub(super) fn less_shares([red, green, blue, alpha]: Pixel, factors: Pixel) -> Pixel {
  let [red_to_blue, green_to_blue, green_to_red, _] = factors;

  [
    red.wrapping_sub(share(green_to_red, green)),
    green,
    blue
      .wrapping_sub(share(green_to_blue, green))
      .wrapping_sub(share(red_to_blue, red)),
    alpha,
  ]
}

/// The factors of each block that fit its colors with the least squares. `None` when they save less
/// than their own size.
#[cfg_attr(not(target_arch = "wasm32"), optimize(speed))]
pub(super) fn color_factors(pixels: &[Pixel], width: usize, fast: bool) -> Option<Vec<Pixel>> {
  const NONE: Pixel = [0, 0, 0, 255];
  const PRICE: u32 = 24;

  let height = pixels.len() / width;
  let stride = width.div_ceil(BLOCK);
  let rows_count = height.div_ceil(BLOCK);
  let total_blocks = rows_count * stride;

  let factor_for = |idx: usize| -> (Pixel, u32) {
    let top = (idx / stride) * BLOCK;
    let start = (idx % stride) * BLOCK;
    let end = (start + BLOCK).min(width);
    let step = if fast { 4_usize } else { 2_usize };
    let rows = (top..(top + BLOCK).min(height)).step_by(step);
    let block = || {
      rows.clone().flat_map(move |row| {
        pixels[row * width + start..row * width + end]
          .iter()
          .copied()
      })
    };
    let (mut gg, mut gr, mut gb, mut rr, mut rb) = (0_i64, 0_i64, 0_i64, 0_i64, 0_i64);

    for [red, green, blue, _] in block() {
      let red = i64::from(red as i8);
      let green = i64::from(green as i8);
      let blue = i64::from(blue as i8);

      gg += green * green;
      gr += green * red;
      gb += green * blue;
      rr += red * red;
      rb += red * blue;
    }

    let factor = |top: i64, bottom: i64| {
      if bottom == 0 {
        0
      } else {
        (top * 32 / bottom).clamp(-128, 127) as u8
      }
    };
    let determinant = gg * rr - gr * gr;
    let (red_to_blue, green_to_blue) = if determinant > 0 {
      (
        factor(rb * gg - gb * gr, determinant),
        factor(gb * rr - rb * gr, determinant),
      )
    } else {
      (0, factor(gb, gg))
    };
    let trial = [red_to_blue, green_to_blue, factor(gr, gg), 255];

    if trial == NONE {
      return (NONE, 0);
    }

    let (mut before, mut after) = (0, 0);
    for pixel in block() {
      let less = less_shares(pixel, trial);
      before += size_of_level(pixel[0]) + size_of_level(pixel[2]);
      after += size_of_level(less[0]) + size_of_level(less[2]);
    }

    if (before.saturating_sub(after)) * step as u32 > PRICE {
      (trial, (before - after) * step as u32 - PRICE)
    } else {
      (NONE, 0)
    }
  };

  use std::sync::atomic::{AtomicU32, Ordering};
  let saved = AtomicU32::new(0);
  let mut factors = vec![NONE; total_blocks];
  let chunk = total_blocks.div_ceil(8).max(8);
  super::par_chunks_mut_bytes(
    factors.as_flattened_mut(),
    chunk * 4,
    total_blocks >= 64,
    &|bi, raw_slice| {
      let slice = raw_slice.as_chunks_mut::<4>().0;
      let base = bi * chunk;
      let mut local_saved = 0_u32;
      for (i, dst) in slice.iter_mut().enumerate() {
        let (trial, gain) = factor_for(base + i);
        *dst = trial;
        local_saved += gain;
      }
      if local_saved > 0 {
        saved.fetch_add(local_saved, Ordering::Relaxed);
      }
    },
  );
  (saved.into_inner() > 0).then_some(factors)
}

#[cfg_attr(not(target_arch = "wasm32"), optimize(speed))]
pub(super) fn subtract_colors(pixels: &mut [Pixel], width: usize, factors: &[Pixel]) {
  let stride = width.div_ceil(BLOCK);
  let apply_row = |row: usize, line: &mut [Pixel]| {
    let row_factors = &factors[row / BLOCK * stride..];
    for (block, &factor) in line.chunks_mut(BLOCK).zip(row_factors) {
      for pixel in block {
        *pixel = less_shares(*pixel, factor);
      }
    }
  };

  let parallel = pixels.len() >= 131_072;
  super::par_chunks_mut_bytes(
    pixels.as_flattened_mut(),
    width * BLOCK * 4,
    parallel,
    &|band, raw_chunk| {
      let chunk = raw_chunk.as_chunks_mut::<4>().0;
      let base_row = band * BLOCK;
      for (dr, line) in chunk.chunks_mut(width).enumerate() {
        apply_row(base_row + dr, line);
      }
    },
  );
}

/// Subtracts each prediction before its neighbors are changed.
#[cfg_attr(not(target_arch = "wasm32"), optimize(speed))]
pub(super) fn subtract_predictions(pixels: &[Pixel], width: usize, modes: &[Pixel]) -> Vec<Pixel> {
  let stride = width.div_ceil(BLOCK);
  let from_above = !THOROUGH || (modes.len() == 1 && modes[0][1] == 2);
  let mut out = vec![[0_u8; 4]; pixels.len()];

  out[0] = [
    pixels[0][0],
    pixels[0][1],
    pixels[0][2],
    pixels[0][3].wrapping_sub(255),
  ];
  for column in 1..width {
    out[column] =
      array::from_fn(|channel| pixels[column][channel].wrapping_sub(pixels[column - 1][channel]));
  }

  if !THOROUGH {
    #[inline(never)]
    #[optimize(speed)]
    fn subtract_above(dst: &mut [u8], src: &[u8], above: &[u8]) {
      let n = dst.len().min(src.len()).min(above.len());
      for ((d, &s), &a) in dst[..n].iter_mut().zip(&src[..n]).zip(&above[..n]) {
        *d = s.wrapping_sub(a);
      }
    }
    subtract_above(
      out[width..].as_flattened_mut(),
      pixels[width..].as_flattened(),
      pixels[..pixels.len() - width].as_flattened(),
    );
    return out;
  }

  let compute_row = |row: usize, dst: &mut [Pixel]| {
    let start = row * width;
    let above = &pixels[start - width..start];
    let source = &pixels[start..start + width];

    if from_above {
      for ((output, &value), &prediction) in dst
        .as_flattened_mut()
        .iter_mut()
        .zip(source.as_flattened())
        .zip(above.as_flattened())
      {
        *output = value.wrapping_sub(prediction);
      }
      return;
    }

    let row_modes = &modes[row / BLOCK * stride..];
    dst[0] = array::from_fn(|i| source[0][i].wrapping_sub(above[0][i]));

    for (block, mode) in row_modes[..stride].iter().enumerate() {
      let from = (block * BLOCK).max(1);
      let end = ((block + 1) * BLOCK).min(width);
      if from >= end {
        continue;
      }
      let here = &source[from..end];
      let left = &source[from - 1..end - 1];
      let up = &above[from..end];
      let up_left = &above[from - 1..end - 1];
      let residual = &mut dst[from..end];

      match mode[1] {
        1 | 2 => {
          let prediction = if mode[1] == 1 { left } else { up };
          if here != prediction {
            for ((output, &value), &estimate) in residual
              .as_flattened_mut()
              .iter_mut()
              .zip(here.as_flattened())
              .zip(prediction.as_flattened())
            {
              *output = value.wrapping_sub(estimate);
            }
          }
        }
        7 => {
          for (((output, &value), &horizontal), &vertical) in residual
            .as_flattened_mut()
            .iter_mut()
            .zip(here.as_flattened())
            .zip(left.as_flattened())
            .zip(up.as_flattened())
          {
            *output = value.wrapping_sub(average(horizontal, vertical));
          }
        }
        11 => {
          for ((((output, &value), &l), &t), &c) in
            residual.iter_mut().zip(here).zip(left).zip(up).zip(up_left)
          {
            let prediction = select(l, t, c);
            *output = array::from_fn(|i| value[i].wrapping_sub(prediction[i]));
          }
        }
        12 => {
          for ((((output, &value), &l), &t), &c) in residual
            .as_flattened_mut()
            .iter_mut()
            .zip(here.as_flattened())
            .zip(left.as_flattened())
            .zip(up.as_flattened())
            .zip(up_left.as_flattened())
          {
            *output = value.wrapping_sub(gradient(l, t, c));
          }
        }
        3 => {
          let up_right = &pixels[start - width + from + 1..start - width + end + 1];
          if here != up_right {
            for ((output, &value), &estimate) in residual
              .as_flattened_mut()
              .iter_mut()
              .zip(here.as_flattened())
              .zip(up_right.as_flattened())
            {
              *output = value.wrapping_sub(estimate);
            }
          }
        }
        4 => {
          if here != up_left {
            for ((output, &value), &estimate) in residual
              .as_flattened_mut()
              .iter_mut()
              .zip(here.as_flattened())
              .zip(up_left.as_flattened())
            {
              *output = value.wrapping_sub(estimate);
            }
          }
        }
        13 => {
          for ((((output, &value), &l), &t), &c) in residual
            .as_flattened_mut()
            .iter_mut()
            .zip(here.as_flattened())
            .zip(left.as_flattened())
            .zip(up.as_flattened())
            .zip(up_left.as_flattened())
          {
            let mid = i16::from(average(l, t));
            let estimate = (mid + (mid - i16::from(c)) / 2).clamp(0, 255) as u8;
            *output = value.wrapping_sub(estimate);
          }
        }
        other => {
          for (column, output) in (from..end).zip(residual) {
            let l = source[column - 1];
            let c = above[column - 1];
            let top_px = above[column];
            let r = above.get(column + 1).copied().unwrap_or(source[0]);
            let prediction = predict(other, l, top_px, r, c);
            *output = array::from_fn(|i| source[column][i].wrapping_sub(prediction[i]));
          }
        }
      }
    }
  };

  super::par_chunks_mut_bytes(
    out[width..].as_flattened_mut(),
    width * BLOCK * 4,
    pixels.len() >= 131_072 && pixels.len() > width,
    &|band, raw_chunk| {
      let chunk = raw_chunk.as_chunks_mut::<4>().0;
      let base_row = 1 + band * BLOCK;
      for (dr, dst) in chunk.chunks_mut(width).enumerate() {
        compute_row(base_row + dr, dst);
      }
    },
  );
  out
}

/// The mean rounded down, per the lossless format.
#[inline(always)]
pub(super) fn average(left: u8, above: u8) -> u8 {
  ((u16::from(left) + u16::from(above)) / 2) as u8
}

/// Extrapolates the change from the upper left to both neighbors.
#[inline(always)]
pub(super) fn gradient(left: u8, above: u8, corner: u8) -> u8 {
  (i16::from(left) + i16::from(above) - i16::from(corner)).clamp(0, 255) as u8
}

/// The estimate of a pixel from its neighbors for the less common predictor modes.
#[inline(always)]
fn predict(mode: u8, left: Pixel, top: Pixel, right: Pixel, corner: Pixel) -> Pixel {
  let mean = |a: Pixel, b: Pixel| array::from_fn(|i| average(a[i], b[i]));
  match mode {
    5 => mean(mean(left, right), top),
    6 => mean(left, corner),
    8 => mean(corner, top),
    9 => mean(top, right),
    _ => mean(mean(left, corner), mean(top, right)),
  }
}

/// The predictor of each block by the sizes of a sample of its residuals.
#[cfg_attr(not(target_arch = "wasm32"), optimize(speed))]
pub(super) fn block_modes(pixels: &[Pixel], width: usize, fast: bool) -> Vec<Pixel> {
  // Coprime to 8 so JPEG 8x8 block boundaries are sampled evenly across rows.
  const FAST_MODES: [u8; 8] = [1, 2, 7, 11, 12, 3, 4, 13];
  const ALL_MODES: [u8; 13] = [1, 2, 7, 11, 12, 3, 4, 13, 5, 6, 8, 9, 10];
  let row_step = if fast { 5 } else { 3 };

  let height = pixels.len() / width;
  let stride = width.div_ceil(BLOCK);
  let rows_count = height.div_ceil(BLOCK);
  let total_blocks = rows_count * stride;

  let block_choice = |idx: usize| -> u8 {
    let top = (idx / stride) * BLOCK;
    let start = (idx % stride) * BLOCK;
    let from = start.max(1);
    let end = (start + BLOCK).min(width);
    let rows = (top.max(1)..(top + BLOCK).min(height)).step_by(row_step);
    let repeats = |back: usize| {
      rows.clone().all(|row| {
        let (from, end) = (row * width + from, row * width + end);

        pixels[from..end] == pixels[from - back..end - back]
      })
    };

    match (repeats(1), repeats(width)) {
      (true, true) => 0,
      (true, false) => 1,
      (false, true) => 2,
      (false, false) => {
        if fast {
          let mut scores = [0_u32; FAST_MODES.len()];
          for row in rows {
            let row_start = row * width;
            let above_start = row_start - width;
            if from >= end {
              continue;
            }
            let here = &pixels[row_start + from..row_start + end];
            let left = &pixels[row_start + from - 1..row_start + end - 1];
            let top_row = &pixels[above_start + from..above_start + end];
            let top_right = &pixels[above_start + from + 1..above_start + end + 1];
            let corner = &pixels[above_start + from - 1..above_start + end - 1];

            for ((((&h, &l), &t), &r), &c) in here
              .iter()
              .zip(left)
              .zip(top_row)
              .zip(top_right)
              .zip(corner)
            {
              let mut s1 = 0_u32;
              let mut s2 = 0_u32;
              let mut s3 = 0_u32;
              let mut s4 = 0_u32;
              let mut s7 = 0_u32;
              let mut s12 = 0_u32;
              let mut s13 = 0_u32;
              let mut delta = 0_i32;

              for i in 0..4 {
                let hi = h[i];
                let li = l[i];
                let ti = t[i];
                let ri = r[i];
                let ci = c[i];
                s1 += size_of_level(hi.wrapping_sub(li));
                s2 += size_of_level(hi.wrapping_sub(ti));
                s3 += size_of_level(hi.wrapping_sub(ri));
                s4 += size_of_level(hi.wrapping_sub(ci));
                let avg = average(li, ti);
                s7 += size_of_level(hi.wrapping_sub(avg));
                s12 += size_of_level(hi.wrapping_sub(gradient(li, ti, ci)));
                let mid = i16::from(avg);
                let half = (mid + (mid - i16::from(ci)) / 2).clamp(0, 255) as u8;
                s13 += size_of_level(hi.wrapping_sub(half));
                delta += i32::from(ti.abs_diff(ci)) - i32::from(li.abs_diff(ci));
              }

              scores[0] += s1;
              scores[1] += s2;
              scores[2] += s7;
              scores[3] += if delta < 0 { s1 } else { s2 };
              scores[4] += s12;
              scores[5] += s3;
              scores[6] += s4;
              scores[7] += s13;
            }
          }
          (0..scores.len())
            .min_by_key(|&mode| scores[mode])
            .map_or(1, |best| FAST_MODES[best])
        } else {
          let mut scores = [0_u32; ALL_MODES.len()];
          for row in rows {
            let row_start = row * width;
            let above_start = row_start - width;
            if from >= end {
              continue;
            }
            let here = &pixels[row_start + from..row_start + end];
            let left = &pixels[row_start + from - 1..row_start + end - 1];
            let top_row = &pixels[above_start + from..above_start + end];
            let top_right = &pixels[above_start + from + 1..above_start + end + 1];
            let corner = &pixels[above_start + from - 1..above_start + end - 1];

            for ((((&h, &l), &t), &r), &c) in here
              .iter()
              .zip(left)
              .zip(top_row)
              .zip(top_right)
              .zip(corner)
            {
              let mut s1 = 0_u32;
              let mut s2 = 0_u32;
              let mut s3 = 0_u32;
              let mut s4 = 0_u32;
              let mut s5 = 0_u32;
              let mut s6 = 0_u32;
              let mut s7 = 0_u32;
              let mut s8 = 0_u32;
              let mut s9 = 0_u32;
              let mut s10 = 0_u32;
              let mut s12 = 0_u32;
              let mut s13 = 0_u32;
              let mut delta = 0_i32;

              for i in 0..4 {
                let hi = h[i];
                let li = l[i];
                let ti = t[i];
                let ri = r[i];
                let ci = c[i];
                let b = |pred: u8| size_of_level(hi.wrapping_sub(pred));
                s1 += b(li);
                s2 += b(ti);
                s3 += b(ri);
                s4 += b(ci);
                let m_lr = average(li, ri);
                let m_lc = average(li, ci);
                let m_lt = average(li, ti);
                let m_ct = average(ci, ti);
                let m_tr = average(ti, ri);
                s5 += b(average(m_lr, ti));
                s6 += b(m_lc);
                s7 += b(m_lt);
                s8 += b(m_ct);
                s9 += b(m_tr);
                s10 += b(average(m_lc, m_tr));
                s12 += b(gradient(li, ti, ci));
                let mid = i16::from(m_lt);
                s13 += b((mid + (mid - i16::from(ci)) / 2).clamp(0, 255) as u8);
                delta += i32::from(ti.abs_diff(ci)) - i32::from(li.abs_diff(ci));
              }

              scores[0] += s1;
              scores[1] += s2;
              scores[2] += s7;
              scores[3] += if delta < 0 { s1 } else { s2 };
              scores[4] += s12;
              scores[5] += s3;
              scores[6] += s4;
              scores[7] += s13;
              scores[8] += s5;
              scores[9] += s6;
              scores[10] += s8;
              scores[11] += s9;
              scores[12] += s10;
            }
          }
          (0..scores.len())
            .min_by_key(|&mode| scores[mode])
            .map_or(1, |best| ALL_MODES[best])
        }
      }
    }
  };

  let mut raw = vec![0_u8; total_blocks];
  let chunk = total_blocks.div_ceil(8).max(8);
  super::par_chunks_mut_bytes(&mut raw, chunk, total_blocks >= 64, &|bi, slice| {
    let base = bi * chunk;
    for (i, dst) in slice.iter_mut().enumerate() {
      *dst = block_choice(base + i);
    }
  });

  let mut modes: Vec<Pixel> = Vec::with_capacity(total_blocks);
  for (idx, choice) in raw.into_iter().enumerate() {
    let mode = if choice == 0 {
      if idx % stride > 0 {
        modes[idx - 1][1]
      } else if idx >= stride {
        modes[idx - stride][1]
      } else {
        1
      }
    } else {
      choice
    };
    modes.push([0, mode, 0, 255]);
  }

  modes
}

/// Chooses the closer neighbor in the format's Manhattan distance.
#[inline(always)]
pub(super) fn select(left: Pixel, above: Pixel, corner: Pixel) -> Pixel {
  let delta = (0..4)
    .map(|channel| {
      i32::from(above[channel].abs_diff(corner[channel]))
        - i32::from(left[channel].abs_diff(corner[channel]))
    })
    .sum::<i32>();

  if delta < 0 { left } else { above }
}
