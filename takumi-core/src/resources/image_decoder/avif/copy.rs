//! Intra block copy: a block that repeats an earlier part of its own tile, as screen content does.
//!
//! Sections 5.11.26, 6.10.25 and 7.10.2, for a single vector in whole samples.

use super::{
  Error, Plane,
  symbol::Symbols,
  tables::{Cdfs, SUBSAMPLED_SIZE},
};

/// A distance in luma samples, down and right.
pub type Vector = [i32; 2];

/// What a block leaves for the ones that guess their vector from it.
#[derive(Clone, Copy, Default)]
pub struct Neighbour {
  pub is_written: bool,
  pub w4: u8,
  pub h4: u8,
  pub vector: Option<Vector>,
}

/// The place of a block, in units of four samples, within its tile and the picture.
pub struct Place<'a> {
  pub row: usize,
  pub col: usize,
  pub w4: usize,
  pub h4: usize,
  pub rows: std::ops::Range<usize>,
  pub cols: std::ops::Range<usize>,
  pub picture_rows: usize,
  pub picture_cols: usize,
  pub neighbours: &'a [Neighbour],
}

const MOST: usize = 8;

#[derive(Default)]
struct Found {
  vectors: [Vector; MOST],
  weights: [u32; MOST],
  count: usize,
}

impl Found {
  fn add(&mut self, neighbour: Neighbour, weight: u32) {
    let Some(vector) = neighbour.vector else {
      return;
    };
    if let Some(index) = self.vectors[..self.count]
      .iter()
      .position(|known| *known == vector)
    {
      self.weights[index] += weight;
    } else if self.count < MOST {
      self.vectors[self.count] = vector;
      self.weights[self.count] = weight;
      self.count += 1;
    }
  }

  fn sort(&mut self, range: std::ops::Range<usize>) {
    for end in range.clone() {
      for index in (range.start + 1..=end).rev() {
        if self.weights[index - 1] < self.weights[index] {
          self.weights.swap(index - 1, index);
          self.vectors.swap(index - 1, index);
        }
      }
    }
  }
}

impl Place<'_> {
  fn at(&self, down: isize, right: isize) -> Option<Neighbour> {
    let row = self
      .row
      .checked_add_signed(down)
      .filter(|row| self.rows.contains(row))?;
    let col = self
      .col
      .checked_add_signed(right)
      .filter(|col| self.cols.contains(col))?;
    Some(self.neighbours[row * self.picture_cols + col])
  }

  /// Looks at the blocks along the row `away` above, or along the column `away` to the left.
  fn scan(&self, found: &mut Found, is_row: bool, away: isize) {
    let (length, start, rest) = if is_row {
      (self.w4, (self.row, self.col), self.picture_cols - self.col)
    } else {
      (self.h4, (self.col, self.row), self.picture_rows - self.row)
    };
    let (mut across, mut along) = (-away, 0);
    if away > 1 {
      across += (start.0 & 1) as isize;
      along = 1 - (start.1 & 1) as isize;
    }
    let mut step = 0;
    while step < length.min(rest).min(16) {
      let place = along + step as isize;
      let Some(near) = (if is_row {
        self.at(across, place)
      } else {
        self.at(place, across)
      }) else {
        break;
      };
      let mut size = length.min(usize::from(if is_row { near.w4 } else { near.h4 }));
      if away > 1 {
        size = size.max(2);
      }
      if length >= 16 {
        size = size.max(4);
      }
      found.add(near, 2 * size as u32);
      step += size.max(1);
    }
  }

  fn point(&self, found: &mut Found, down: isize, right: isize) {
    if let Some(near) = self.at(down, right).filter(|near| near.is_written) {
      found.add(near, 4);
    }
  }

  /// Section 7.10.2: the vector that is most likely.
  fn guess(&self, superblock: usize) -> Vector {
    let mut found = Found::default();
    self.scan(&mut found, true, 1);
    self.scan(&mut found, false, 1);
    if self.w4.max(self.h4) <= 16 {
      self.point(&mut found, -1, self.w4 as isize);
    }
    let nearest = found.count;
    self.point(&mut found, -1, -1);
    self.scan(&mut found, true, 3);
    self.scan(&mut found, false, 3);
    if self.h4 > 1 {
      self.scan(&mut found, true, 5);
    }
    if self.w4 > 1 {
      self.scan(&mut found, false, 5);
    }
    let count = found.count;
    found.sort(0..nearest);
    found.sort(nearest..count);
    let near = |value: i32, at: usize, size: usize, whole: usize| {
      // A vector may point this far outside the picture, in samples.
      let border = 16 + 4 * size as i32;
      let (before, after) = (4 * at as i32, 4 * (whole as i32 - size as i32 - at as i32));
      value.max(-before - border).min(after + border)
    };
    for [down, right] in found.vectors.into_iter().take(count.min(2)) {
      let vector = [
        near(down, self.row, self.h4, self.picture_rows),
        near(right, self.col, self.w4, self.picture_cols),
      ];
      if vector != [0; 2] {
        return vector;
      }
    }
    let size = 4 * superblock as i32;
    if self.row < self.rows.start + superblock {
      [0, -size - 256]
    } else {
      [-size, 0]
    }
  }

  pub fn read(
    &self,
    symbols: &mut Symbols,
    cdfs: &mut Cdfs,
    chroma: Sub,
    superblock: usize,
  ) -> Result<Vector, Error> {
    let mut vector = self.guess(superblock);
    let joint = symbols.symbol(&mut cdfs.mv_joint);
    for (part, is_coded) in [(0, joint >= 2), (1, joint & 1 == 1)] {
      if is_coded {
        vector[part] += component(symbols, cdfs, part);
      }
    }
    if self.is_allowed(vector, chroma, superblock) {
      Ok(vector)
    } else {
      Err(Error::Malformed)
    }
  }

  /// Section 6.10.25: whether the source lies in the tile and is far enough behind.
  fn is_allowed(&self, [down, right]: Vector, chroma: Sub, superblock: usize) -> bool {
    if down.abs().max(right.abs()) >= 1 << 11 {
      return false;
    }
    let (w, h) = (4 * self.w4 as i32, 4 * self.h4 as i32);
    let (row, col) = (4 * self.row as i32, 4 * self.col as i32);
    let (mut top, mut left) = (row + down, col + right);
    let (bottom, end) = (top + h, left + w);
    if let Some((sub_x, sub_y)) = chroma {
      left -= if w < 8 && sub_x == 1 { 4 } else { 0 };
      top -= if h < 8 && sub_y == 1 { 4 } else { 0 };
    }
    let samples = |blocks: usize| 4 * blocks as i32;
    if top < samples(self.rows.start)
      || left < samples(self.cols.start)
      || bottom > samples(self.rows.end)
      || end > samples(self.cols.end)
    {
      return false;
    }
    let size = 4 * superblock as i32;
    let (active_row, active_col) = (row / size, col >> 6);
    let (source_row, source_col) = ((bottom - 1) / size, (end - 1) >> 6);
    let in_row = ((self.cols.len() as i32 - 1) >> 4) + 1;
    let front = (1 + 4 + i32::from(superblock == 32)) * (active_row - source_row);
    source_row * in_row + source_col < active_row * in_row + active_col - 4
      && source_row <= active_row
      && source_col < active_col - 4 + front
  }
}

/// How a plane of chroma is subsampled, when the block has any.
type Sub = Option<(usize, usize)>;

fn component(symbols: &mut Symbols, cdfs: &mut Cdfs, part: usize) -> i32 {
  let is_negative = symbols.flag(&mut cdfs.mv_sign[part]);
  let class = symbols.symbol(&mut cdfs.mv_class[part]);
  let size = if class == 0 {
    i32::from(symbols.flag(&mut cdfs.mv_class0_bit[part])) + 1
  } else {
    let bits = &mut cdfs.mv_bit[part];
    let low = (0..class).fold(0, |low, bit| {
      low | i32::from(symbols.flag(&mut bits[bit])) << bit
    });
    (1 << class) + low + 1
  };
  if is_negative { -size } else { size }
}

/// Copies the block of `plane` that covers the luma block `size` at `row` and `col`. Between two samples of chroma
/// it takes their average.
pub fn copy(
  plane: &mut Plane,
  (row, col, size): (usize, usize, usize),
  (sub_x, sub_y): (usize, usize),
  [down, right]: Vector,
  (cols, rows): (usize, usize),
) {
  let size = usize::from(SUBSAMPLED_SIZE[size][sub_x][sub_y]);
  let (w, h) = (
    4 << super::tables::MI_WIDTH_LOG2[size],
    4 << super::tables::MI_HEIGHT_LOG2[size],
  );
  let (x, y) = ((col >> sub_x) * 4, (row >> sub_y) * 4);
  let (last_x, last_y) = (((cols * 4) >> sub_x) - 1, ((rows * 4) >> sub_y) - 1);
  let from_x = x.saturating_add_signed((right >> sub_x) as isize);
  let from_y = y.saturating_add_signed((down >> sub_y) as isize);
  let (half_x, half_y) = (right & sub_x as i32 != 0, down & sub_y as i32 != 0);
  let stride = plane.stride;
  // Blocks may start inside the picture and end outside it.
  let (w, h) = (w.min(stride - x), h.min(plane.data.len() / stride - y));
  let mut line = [0u16; 128];
  for step in 0..h {
    let above = (from_y + step).min(last_y) * stride;
    let below = (from_y + step + usize::from(half_y)).min(last_y) * stride;
    for (index, out) in line[..w].iter_mut().enumerate() {
      let left = (from_x + index).min(last_x);
      let next = (from_x + index + usize::from(half_x)).min(last_x);
      let sum = [above + left, above + next, below + left, below + next]
        .map(|at| u32::from(plane.data[at]));
      // With one direction or none between samples, the sum holds each of them twice or four times.
      *out = match (half_x, half_y) {
        (false, false) => sum[0] as u16,
        (true, true) => ((sum.iter().sum::<u32>() + 2) >> 2) as u16,
        _ => ((sum[0] + sum[3] + 1) >> 1) as u16,
      };
    }
    let at = (y + step) * stride + x;
    plane.data[at..at + w].copy_from_slice(&line[..w]);
  }
}
