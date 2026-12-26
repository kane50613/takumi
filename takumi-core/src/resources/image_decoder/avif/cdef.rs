//! Section 7.15: takes the ringing out of blocks of eight by eight, along the direction they have.

use super::{
  Blocks, Plane, Planes,
  header::{Frame, Sequence, Strength},
  tables::{CDEF_DIRECTIONS, CDEF_UV_DIR, DIV_TABLE},
};

/// Marks a sample outside the picture. Larger than any sample by more than any strength reaches.
const OUTSIDE: u16 = 30000;
const BORDER: usize = 2;
const WIDE: usize = 16;

/// Filters `source`, which stays as it is, into `planes`.
#[inline(never)]
pub fn filter(
  seq: &Sequence,
  frame: &Frame,
  source: &Planes,
  planes: &mut Planes,
  blocks: &Blocks,
) {
  let depth = seq.bit_depth - 8;
  for row in (0..frame.rows).step_by(2) {
    for col in (0..frame.cols).step_by(2) {
      if !blocks.coded[(row / 2) * (frame.cols / 2) + col / 2] {
        continue;
      }
      let Some(index) = blocks.cdef[(row >> 4) * frame.cols.div_ceil(16) + (col >> 4)] else {
        continue;
      };
      let [luma, chroma] = frame.cdef[usize::from(index)];
      let off = |strength: Strength| strength.primary == 0 && strength.secondary == 0;
      if off(luma) && off(chroma) {
        continue;
      }
      let (direction, variance) = direction(&source[0], col * 4, row * 4, depth);
      for plane in 0..seq.planes {
        let (sub_x, sub_y) = if plane == 0 {
          (0, 0)
        } else {
          (seq.sub_x, seq.sub_y)
        };
        let mut strength = if plane == 0 { luma } else { chroma };
        if off(strength) {
          continue;
        }
        let odd = strength.primary & 1;
        let turn = match (strength.primary, plane) {
          (0, _) => 0,
          (_, 0) => direction,
          _ => usize::from(CDEF_UV_DIR[sub_x][sub_y][direction]),
        };
        strength.primary <<= depth;
        strength.secondary <<= depth;
        let mut odd = odd;
        if plane == 0 {
          let spread = if variance >> 6 > 0 {
            (variance >> 6).ilog2().min(12) as i32
          } else {
            0
          };
          strength.primary = if variance > 0 {
            (strength.primary * (4 + spread) + 8) >> 4
          } else {
            0
          };
          odd = strength.primary >> depth & 1;
        }
        let block = Filter {
          x: (col * 4) >> sub_x,
          y: (row * 4) >> sub_y,
          width: 8 >> sub_x,
          height: 8 >> sub_y,
          limit: ((frame.cols * 4) >> sub_x, (frame.rows * 4) >> sub_y),
          strength,
          taps: if odd == 1 { [3, 3] } else { [4, 2] },
          damping: frame.cdef_damping + depth as i32 - i32::from(plane > 0),
          direction: turn,
        };
        block.run(&source[plane], &mut planes[plane]);
      }
    }
  }
}

struct Filter {
  x: usize,
  y: usize,
  width: usize,
  height: usize,
  limit: (usize, usize),
  strength: Strength,
  taps: [i32; 2],
  damping: i32,
  direction: usize,
}

impl Filter {
  fn run(&self, source: &Plane, out: &mut Plane) {
    let inside = self.x >= BORDER
      && self.y >= BORDER
      && self.x + 8 + BORDER <= self.limit.0
      && self.y + self.height + BORDER <= self.limit.1;
    if inside {
      return self.lines(
        &source.data,
        self.y * source.stride + self.x,
        source.stride,
        out,
      );
    }
    let mut around = [OUTSIDE; WIDE * (8 + 2 * BORDER)];
    let (left, top) = (self.x.min(BORDER), self.y.min(BORDER));
    let right = (self.x + self.width + BORDER).min(self.limit.0);
    let bottom = (self.y + self.height + BORDER).min(self.limit.1);
    for y in self.y - top..bottom {
      let from = &source.data[y * source.stride + self.x - left..y * source.stride + right];
      around[(y + BORDER - self.y) * WIDE + BORDER - left..][..from.len()].copy_from_slice(from);
    }
    self.lines(&around, BORDER * WIDE + BORDER, WIDE, out);
  }

  fn lines(&self, from: &[u16], at: usize, stride: usize, out: &mut Plane) {
    match self.width {
      4 => self.lanes::<4>(from, at, stride, out),
      _ => self.lanes::<8>(from, at, stride, out),
    }
  }

  fn lanes<const LANES: usize>(&self, from: &[u16], at: usize, stride: usize, out: &mut Plane) {
    let offset = |turn: usize, step: usize| {
      let [y, x] = CDEF_DIRECTIONS[(self.direction + turn) & 7][step].map(isize::from);
      y * stride as isize + x
    };
    let shift = |strength: i32| (self.damping - strength.max(1).ilog2() as i32).max(0) as u32;
    let Strength { primary, secondary } = self.strength;
    let (primary_shift, secondary_shift) = (shift(primary), shift(secondary));
    let (along, across) = (
      [0, 1].map(|step| offset(0, step)),
      [[2, 0], [2, 1], [6, 0], [6, 1]].map(|[turn, step]| offset(turn, step)),
    );
    for row in 0..self.height {
      let at = at + row * stride;
      let line = |offset: isize| {
        from[at.wrapping_add_signed(offset)..]
          .first_chunk::<LANES>()
          .copied()
          .unwrap_or([0; LANES])
      };
      let mut sums = Sums::new(line(0));
      // A strength of zero adds nothing, and what is left stays within the limits without its samples.
      if primary > 0 {
        for (offset, weight) in along.into_iter().zip(self.taps) {
          sums.add(line(offset), weight as i16, primary as u16, primary_shift);
          sums.add(line(-offset), weight as i16, primary as u16, primary_shift);
        }
      }
      if secondary > 0 {
        for (offset, weight) in across.into_iter().zip([2, 1, 2, 1]) {
          sums.add(line(offset), weight, secondary as u16, secondary_shift);
          sums.add(line(-offset), weight, secondary as u16, secondary_shift);
        }
      }
      out.data[(self.y + row) * out.stride + self.x..][..LANES].copy_from_slice(&sums.finish());
    }
  }
}

struct Sums<const LANES: usize> {
  here: [u16; LANES],
  sum: [i16; LANES],
  low: [u16; LANES],
  high: [u16; LANES],
}

impl<const LANES: usize> Sums<LANES> {
  #[inline(always)]
  fn new(here: [u16; LANES]) -> Self {
    Self {
      here,
      sum: [0; LANES],
      low: here,
      high: here,
    }
  }

  /// A sample [`OUTSIDE`] is so far from the others that its share is zero.
  #[inline(always)]
  fn add(&mut self, values: [u16; LANES], weight: i16, strength: u16, shift: u32) {
    for (lane, value) in values.into_iter().enumerate() {
      let difference = value.wrapping_sub(self.here[lane]) as i16;
      let size = difference.unsigned_abs();
      let kept = size.min(strength.saturating_sub(size >> (shift & 15))) as i16;
      let sign = difference >> 15;
      self.sum[lane] =
        self.sum[lane].wrapping_add(weight.wrapping_mul((kept ^ sign).wrapping_sub(sign)));
      self.low[lane] = self.low[lane].min(value);
      self.high[lane] = self.high[lane].max(if value == OUTSIDE { 0 } else { value });
    }
  }

  #[inline(always)]
  fn finish(self) -> [u16; LANES] {
    std::array::from_fn(|lane| {
      let sum = self.sum[lane];
      let change = (sum + 8 + (sum >> 15)) >> 4;
      let value = (self.here[lane] as i16).wrapping_add(change);
      value.max(self.low[lane] as i16).min(self.high[lane] as i16) as u16
    })
  }
}

#[inline(never)]
fn direction(plane: &Plane, x: usize, y: usize, depth: u32) -> (usize, u32) {
  let mut partial = [[0i32; 15]; 8];
  for (i, row) in plane.data[y * plane.stride + x..]
    .chunks(plane.stride)
    .take(8)
    .enumerate()
  {
    for (j, &value) in row[..8].iter().enumerate() {
      let value = i32::from(value >> depth) - 128;
      partial[0][i + j] += value;
      partial[1][i + j / 2] += value;
      partial[2][i] += value;
      partial[3][3 + i - j / 2] += value;
      partial[4][7 + i - j] += value;
      partial[5][3 - i / 2 + j] += value;
      partial[6][j] += value;
      partial[7][i / 2 + j] += value;
    }
  }
  let square = |value: i32| (value * value) as u32;
  let weight = DIV_TABLE.map(u32::from);
  let mut cost = [0u32; 8];
  for index in [2, 6] {
    cost[index] = partial[index][..8]
      .iter()
      .map(|&value| square(value))
      .sum::<u32>()
      * weight[8];
  }
  for index in [0, 4] {
    for i in 0..7 {
      cost[index] += (square(partial[index][i]) + square(partial[index][14 - i])) * weight[i + 1];
    }
    cost[index] += square(partial[index][7]) * weight[8];
  }
  for index in [1, 3, 5, 7] {
    cost[index] = partial[index][3..8]
      .iter()
      .map(|&value| square(value))
      .sum::<u32>()
      * weight[8];
    for j in 0..3 {
      cost[index] +=
        (square(partial[index][j]) + square(partial[index][10 - j])) * weight[2 * j + 2];
    }
  }
  let mut best = 0;
  for index in 1..8 {
    if cost[index] > cost[best] {
      best = index;
    }
  }
  (best, (cost[best] - cost[(best + 4) & 7]) >> 10)
}
