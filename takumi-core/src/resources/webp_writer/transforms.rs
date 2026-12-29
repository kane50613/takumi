//! What makes a picture's pixels repeat or lie near 0, and the numbers a reader needs to undo it.

use std::array;

use super::{BLOCK, LEVELS, Pixel, THOROUGH, code::Bits, tokens::color_hash};
use crate::resources::pixel_runs::equal;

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

    for &pixel in pixels {
      if previous == Some(pixel) {
        continue;
      }

      previous = Some(pixel);
      let slot = palette.slot(pixel);

      if palette.slots[slot] == 0 {
        if palette.colors.len() == LEVELS {
          return None;
        }

        palette.colors.push(pixel);
        palette.slots[slot] = palette.colors.len() as u16;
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
  #[optimize(speed)]
  pub(super) fn indices(&self, pixels: &[Pixel], width: usize) -> Vec<Pixel> {
    let packing = self.packing();
    let mut last = pixels[0];
    let mut index = self.slots[self.slot(last)] - 1;
    let mut output =
      Vec::with_capacity(pixels.len().div_ceil(width) * width.div_ceil(1 << packing));

    for row in pixels.chunks(width) {
      for group in row.chunks(1 << packing) {
        let mut byte = 0;

        for (at, &pixel) in group.iter().enumerate() {
          if pixel != last {
            last = pixel;
            index = self.slots[self.slot(pixel)] - 1;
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

    if green_explains(&steps) {
      subtract_green(&mut steps, bits);
    }
    bits.write(0b111, 3);
    bits.write(steps.len() as u32 - 1, 8);
    bits.picture(&steps, steps.len());
  }
}

/// Puts after each color the one nearest to it, since a file holds the steps between them.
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

    if let Some(nearest) = (start..colors.len()).min_by_key(|&index| step(&colors[index])) {
      colors.swap(start, nearest);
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
#[optimize(speed)]
pub(super) fn green_explains(residuals: &[Pixel]) -> bool {
  const SAMPLE: usize = 1 << 16;
  let (mut plain, mut less_green) = (0_u32, 0_u32);

  for &[red, green, blue, _] in residuals.iter().step_by(residuals.len().div_ceil(SAMPLE)) {
    plain += size_of_level(red) + size_of_level(blue);
    less_green += size_of_level(red.wrapping_sub(green)) + size_of_level(blue.wrapping_sub(green));
  }

  less_green < plain
}

pub(super) fn subtract_green(pixels: &mut [Pixel], bits: &mut Bits) {
  bits.write(0b101, 3);

  for [red, green, blue, _] in pixels {
    *red = red.wrapping_sub(*green);
    *blue = blue.wrapping_sub(*green);
  }
}

/// Whether most colors change in small steps, by a sample of the rows. Predictors pay only there.
#[optimize(speed)]
pub(super) fn is_smooth(pixels: &[Pixel], width: usize) -> bool {
  const ROW_STEP: usize = 4;
  /// The greatest step of a channel in a gradient.
  const STEP: u8 = 4;
  /// Text over a gradient hides much of it.
  const SHARE: usize = 4;
  let (mut small, mut large) = (0_usize, 0_usize);

  for start in (width..pixels.len()).step_by(width * ROW_STEP) {
    for at in start + 1..start + width {
      let pixel = pixels[at];
      let (left, above) = (pixels[at - 1], pixels[at - width]);

      if pixel == left || pixel == above {
        continue;
      }

      let near = |other: Pixel| pixel.iter().zip(other).all(|(&a, b)| a.abs_diff(b) <= STEP);

      if near(left) || near(above) {
        small += 1;
      } else {
        large += 1;
      }
    }
  }

  small * SHARE >= large
}

/// About the bits of a level that is most often near 0.
#[inline(always)]
pub(super) fn size_of_level(level: u8) -> u32 {
  (u32::from((level as i8).unsigned_abs()) * 2 + 1).ilog2()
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
#[optimize(speed)]
pub(super) fn color_factors(pixels: &[Pixel], width: usize) -> Option<Vec<Pixel>> {
  const NONE: Pixel = [0, 0, 0, 255];
  /// About the bits that a block's factors take.
  const PRICE: u32 = 24;

  let mut factors = Vec::new();
  let mut saved = 0;

  for rows in pixels.chunks(width * BLOCK) {
    for start in (0..width).step_by(BLOCK) {
      let block = || {
        rows
          .chunks(width)
          .step_by(2)
          .flat_map(move |row| &row[start..(start + BLOCK).min(width)])
          .copied()
          .filter(|pixel| pixel[..3] != [0; 3])
      };
      let [mut gg, mut gr, mut gb, mut rr, mut rb] = [0_i64; 5];

      for [red, green, blue, _] in block() {
        let [red, green, blue] = [red, green, blue].map(|level| i64::from(level as i8));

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
        factors.push(NONE);
        continue;
      }

      let (mut before, mut after) = (0, 0);

      for pixel in block() {
        let less = less_shares(pixel, trial);

        before += size_of_level(pixel[0]) + size_of_level(pixel[2]);
        after += size_of_level(less[0]) + size_of_level(less[2]);
      }

      // Every other row was counted.
      if (before.saturating_sub(after)) * 2 > PRICE {
        saved += (before - after) * 2 - PRICE;
        factors.push(trial);
      } else {
        factors.push(NONE);
      }
    }
  }

  (saved > 0).then_some(factors)
}

#[optimize(speed)]
pub(super) fn subtract_colors(pixels: &mut [Pixel], width: usize, factors: &[Pixel]) {
  let stride = width.div_ceil(BLOCK);

  for (row, line) in pixels.chunks_mut(width).enumerate() {
    let factors = &factors[row / BLOCK * stride..];

    for (block, &factors) in line.chunks_mut(BLOCK).zip(factors) {
      for pixel in block {
        *pixel = less_shares(*pixel, factors);
      }
    }
  }
}

/// Subtracts each prediction before its neighbors are changed.
#[optimize(speed)]
pub(super) fn subtract_predictions(pixels: &mut [Pixel], width: usize, modes: &[Pixel]) {
  let stride = width.div_ceil(BLOCK);

  let from_above = !THOROUGH || (modes.len() == 1 && modes[0][1] == 2);

  let mut output = vec![[0; 4]; if from_above { 0 } else { width }];
  for row in (1..pixels.len() / width).rev() {
    let start = row * width;

    if from_above {
      let (before, current) = pixels.split_at_mut(start);
      let above = before[start - width..].as_flattened();

      for (value, &prediction) in current[..width].as_flattened_mut().iter_mut().zip(above) {
        *value = value.wrapping_sub(prediction);
      }

      continue;
    }

    let (before, current) = pixels.split_at_mut(start);
    let above = &before[start - width..];
    let source = &current[..width];
    let modes = &modes[row / BLOCK * stride..];

    output[0] = array::from_fn(|i| source[0][i].wrapping_sub(above[0][i]));

    for (block, mode) in modes[..stride].iter().enumerate() {
      let from = (block * BLOCK).max(1);
      let end = ((block + 1) * BLOCK).min(width);
      let here = &source[from..end];
      let left = &source[from - 1..end - 1];
      let up = &above[from..end];
      let residual = &mut output[from..end];

      match mode[1] {
        1 | 2 => {
          let prediction = if mode[1] == 1 { left } else { up };

          if here == prediction {
            residual.fill([0; 4]);
          } else {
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
        other => {
          for (column, output) in (from..end).zip(residual) {
            let left = source[column - 1];
            let corner = above[column - 1];
            let top = above[column];
            // VP8L wraps the upper right neighbor to the start of this row.
            let right = above.get(column + 1).copied().unwrap_or(source[0]);
            let prediction = predict(other, left, top, right, corner);

            *output = array::from_fn(|i| source[column][i].wrapping_sub(prediction[i]));
          }
        }
      }
    }

    current[..width].copy_from_slice(&output);
  }

  for column in (1..width).rev() {
    pixels[column] =
      array::from_fn(|channel| pixels[column][channel].wrapping_sub(pixels[column - 1][channel]));
  }

  pixels[0][3] = pixels[0][3].wrapping_sub(255);
}

/// The mean rounded down, per the lossless format.
pub(super) fn average(left: u8, above: u8) -> u8 {
  ((u16::from(left) + u16::from(above)) / 2) as u8
}

/// The estimate of a pixel from the one to the left and those above, by the format's numbers.
#[inline(always)]
pub(super) fn predict(mode: u8, left: Pixel, top: Pixel, right: Pixel, corner: Pixel) -> Pixel {
  let mean = |a: Pixel, b: Pixel| array::from_fn(|i| average(a[i], b[i]));

  match mode {
    1 => left,
    2 => top,
    3 => right,
    4 => corner,
    5 => mean(mean(left, right), top),
    6 => mean(left, corner),
    7 => mean(left, top),
    8 => mean(corner, top),
    9 => mean(top, right),
    10 => mean(mean(left, corner), mean(top, right)),
    11 => select(left, top, corner),
    12 => array::from_fn(|i| gradient(left[i], top[i], corner[i])),
    _ => array::from_fn(|i| {
      let middle = i16::from(average(left[i], top[i]));

      (middle + (middle - i16::from(corner[i])) / 2).clamp(0, 255) as u8
    }),
  }
}

/// Extrapolates the change from the upper left to both neighbors.
pub(super) fn gradient(left: u8, above: u8, corner: u8) -> u8 {
  (i16::from(left) + i16::from(above) - i16::from(corner)).clamp(0, 255) as u8
}

/// Scores the predictors of each block by the sizes of a sample of their residuals.
#[optimize(speed)]
pub(super) fn block_modes(pixels: &[Pixel], width: usize) -> Vec<Pixel> {
  const SAMPLE_STEP: usize = 2;
  const SAMPLE_MASK: u32 = u32::MAX / ((1 << SAMPLE_STEP) - 1);
  const MODES: [u8; 13] = [1, 2, 7, 11, 12, 3, 4, 13, 5, 6, 8, 9, 10];

  let height = pixels.len() / width;
  let mut modes = Vec::new();

  for top in (0..height).step_by(BLOCK) {
    for start in (0..width).step_by(BLOCK) {
      let mut scores = [0_u32; MODES.len()];

      for row in (top.max(1)..(top + BLOCK).min(height)).step_by(SAMPLE_STEP) {
        let first = start + (row / SAMPLE_STEP) % SAMPLE_STEP;

        let from = first.max(1);
        let end = (start + BLOCK).min(width);
        let index = row * width + from;
        let mut changed = if from < end {
          let (left, above) = equal(pixels, index, width);
          !(left & above) & (u32::MAX >> (BLOCK - (end - from))) & SAMPLE_MASK
        } else {
          0
        };

        while changed != 0 {
          let index = index + changed.trailing_zeros() as usize;
          changed &= changed - 1;

          let pixel = pixels[index];
          let left = pixels[index - 1];
          let above = pixels[index - width];
          let corner = pixels[index - width - 1];
          let upper_right = pixels[index - width + 1];

          for (score, mode) in scores.iter_mut().zip(MODES) {
            let estimate = predict(mode, left, above, upper_right, corner);

            *score += difference(pixel, estimate)
              .map(size_of_level)
              .iter()
              .sum::<u32>();
          }
        }
      }

      if scores == [0; MODES.len()] {
        let previous = if start == 0 { width.div_ceil(BLOCK) } else { 1 };
        modes.push(if modes.is_empty() {
          [0, 1, 0, 255]
        } else {
          modes[modes.len() - previous]
        });
        continue;
      }

      let best = (0..scores.len())
        .min_by_key(|&mode| scores[mode])
        .unwrap_or_default();

      modes.push([0, MODES[best], 0, 255]);
    }
  }

  modes
}

/// Chooses the closer neighbor in the format’s Manhattan distance.
pub(super) fn select(left: Pixel, above: Pixel, corner: Pixel) -> Pixel {
  let delta = (0..4)
    .map(|channel| {
      i32::from(above[channel].abs_diff(corner[channel]))
        - i32::from(left[channel].abs_diff(corner[channel]))
    })
    .sum::<i32>();

  if delta < 0 { left } else { above }
}
