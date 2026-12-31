//! What makes a picture's pixels repeat or lie near 0, and the numbers a reader needs to undo it.

use std::array;

use super::{BLOCK, LEVELS, Pixel, THOROUGH, code::Bits, tokens::color_hash};
use crate::cpu::dispatch;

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
    }
    for &pixel in rest {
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
  #[optimize(speed)]
  pub(super) fn indices(&self, pixels: &[Pixel], width: usize) -> Vec<Pixel> {
    let packing = self.packing();
    let mut last = pixels[0];
    let mut index = self.index(last);
    let mut output =
      Vec::with_capacity(pixels.len().div_ceil(width) * width.div_ceil(1 << packing));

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

    if green_explains(&steps) {
      subtract_green(&mut steps, bits);
    }
    bits.write(0b111, 3);
    bits.write(steps.len() as u32 - 1, 8);
    bits.picture(&steps, steps.len());
  }
}

/// Puts after each color the one nearest to it, since a file holds the steps between them.
#[optimize(speed)]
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
  const PRICE: u32 = 24;

  let height = pixels.len() / width;
  let stride = width.div_ceil(BLOCK);
  let rows_count = height.div_ceil(BLOCK);
  let total_blocks = rows_count * stride;

  let factor_for = |idx: usize| -> (Pixel, u32) {
    let top = (idx / stride) * BLOCK;
    let start = (idx % stride) * BLOCK;
    let end = (start + BLOCK).min(width);
    let rows = (top..(top + BLOCK).min(height)).step_by(2);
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

    if (before.saturating_sub(after)) * 2 > PRICE {
      (trial, (before - after) * 2 - PRICE)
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

#[optimize(speed)]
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
#[optimize(speed)]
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
      let here = &source[from..end];
      let left = &source[from - 1..end - 1];
      let up = &above[from..end];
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
        other => {
          for (column, output) in (from..end).zip(residual) {
            let left = source[column - 1];
            let corner = above[column - 1];
            let top = above[column];
            let right = above.get(column + 1).copied().unwrap_or(source[0]);
            let prediction = predict(other, left, top, right, corner);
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
#[inline(always)]
pub(super) fn gradient(left: u8, above: u8, corner: u8) -> u8 {
  (i16::from(left) + i16::from(above) - i16::from(corner)).clamp(0, 255) as u8
}

/// The predictor of each block by the sizes of a sample of its residuals.
pub(super) fn block_modes(pixels: &[Pixel], width: usize) -> Vec<Pixel> {
  // Pictures that were JPEG files change with the rows of their 8 by 8 blocks, so a sample in step
  // with those would see only some of them.
  const ROW_STEP: usize = 3;
  const MODES: [u8; 13] = [1, 2, 7, 11, 12, 3, 4, 13, 5, 6, 8, 9, 10];

  let height = pixels.len() / width;
  let stride = width.div_ceil(BLOCK);
  let rows_count = height.div_ceil(BLOCK);
  let total_blocks = rows_count * stride;

  let block_choice = |idx: usize| -> u8 {
    let top = (idx / stride) * BLOCK;
    let start = (idx % stride) * BLOCK;
    let from = start.max(1);
    let end = (start + BLOCK).min(width);
    let rows = (top.max(1)..(top + BLOCK).min(height)).step_by(ROW_STEP);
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
        let scores = dispatch(
          #[inline(always)]
          || {
            let mut scores = [0_u32; MODES.len()];

            for row in rows.clone() {
              // The picture's last column has no upper right neighbor in the row above, but the
              // first pixel of its own row comes next in memory, which is what the format takes.
              let near = |back: usize| &pixels[row * width + from - back..row * width + end - back];
              let around = [near(1), near(width), near(width - 1), near(width + 1)];

              for (score, mode) in scores.iter_mut().zip(MODES) {
                *score += size_of_row(mode, near(0), around);
              }
            }
            scores
          },
        );

        (0..scores.len())
          .min_by_key(|&mode| scores[mode])
          .map_or(1, |best| MODES[best])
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

/// About the bits of the residuals of at most [`BLOCK`] pixels, from the pixels to the left, above,
/// above to the right and above to the left of each.
#[inline(always)]
fn size_of_row(mode: u8, here: &[Pixel], around: [&[Pixel]; 4]) -> u32 {
  /// A match on the mode outside of the loop lets each loop take vectors.
  #[inline(always)]
  fn sum(mode: u8, here: &[Pixel], [left, top, right, corner]: [&[Pixel]; 4]) -> u32 {
    let mut sizes = [[0_u8; 4]; BLOCK];
    let count = here.len().min(BLOCK);
    let (here, left, top) = (&here[..count], &left[..count], &top[..count]);
    let (right, corner) = (&right[..count], &corner[..count]);

    for (at, size) in sizes[..count].iter_mut().enumerate() {
      let residual = difference(
        here[at],
        predict(mode, left[at], top[at], right[at], corner[at]),
      );

      *size = residual.map(|level| {
        let level = (level as i8).unsigned_abs();

        [1, 2, 4, 8, 16, 32, 64, 128]
          .map(|least| u8::from(level >= least))
          .iter()
          .sum()
      });
    }
    sizes
      .as_flattened()
      .iter()
      .map(|&size| u32::from(size))
      .sum()
  }

  match mode {
    1 => sum(1, here, around),
    2 => sum(2, here, around),
    3 => sum(3, here, around),
    4 => sum(4, here, around),
    5 => sum(5, here, around),
    6 => sum(6, here, around),
    7 => sum(7, here, around),
    8 => sum(8, here, around),
    9 => sum(9, here, around),
    10 => sum(10, here, around),
    11 => sum(11, here, around),
    12 => sum(12, here, around),
    _ => sum(13, here, around),
  }
}

/// Chooses the closer neighbor in the format’s Manhattan distance.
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
