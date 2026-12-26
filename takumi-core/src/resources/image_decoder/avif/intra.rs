//! Section 7.11.2: predicts a block from the row above it and the column to its left.

use super::{
  Plane,
  tables::{DR_INTRA_DERIVATIVE, INTRA_EDGE_KERNEL, INTRA_FILTER_TAPS, MODE_TO_ANGLE, SM_WEIGHTS},
};

pub const DC: u8 = 0;
pub const VERTICAL: u8 = 1;
const D67: u8 = 8;
const SMOOTH: u8 = 9;
const SMOOTH_V: u8 = 10;
const SMOOTH_H: u8 = 11;
pub const CHROMA_FROM_LUMA: u8 = 13;

pub fn is_directional(mode: u8) -> bool {
  (VERTICAL..=D67).contains(&mode)
}

pub fn is_smooth(mode: u8) -> bool {
  (SMOOTH..=SMOOTH_H).contains(&mode)
}

/// The place of the first sample in an edge. What comes before it is the corner, and one more after upsampling.
const START: usize = 16;

type Edge = [u16; START + 128 + 16];

/// What a prediction may use, and how.
pub struct Prediction {
  pub x: usize,
  pub y: usize,
  pub width: usize,
  pub height: usize,
  pub have_left: bool,
  pub have_above: bool,
  pub have_above_right: bool,
  pub have_below_left: bool,
  /// The size of the plane in whole blocks.
  pub limit: (usize, usize),
  pub mode: u8,
  /// The angle in steps of three degrees around the one of `mode`.
  pub turn: i32,
  pub filter: Option<usize>,
  pub edge_filter: bool,
  pub smooth_around: bool,
}

impl Prediction {
  #[inline(never)]
  pub fn draw(&self, plane: &mut Plane, max: i32) {
    let (w, h) = (self.width, self.height);
    let angle = if is_directional(self.mode) && self.filter.is_none() {
      i32::from(MODE_TO_ANGLE[self.mode as usize]) + self.turn * 3
    } else {
      0
    };
    let mut above: Edge = [0; START + 144];
    let mut left: Edge = [0; START + 144];
    self.read_edges(plane, max, angle, &mut above, &mut left);
    let origin = self.y * plane.stride + self.x;
    let stride = plane.stride;
    let rows = plane.data[origin..].chunks_mut(stride).take(h);
    let row = &above[START..START + w];
    let column = &left[START..START + h];
    if let Some(filter) = self.filter {
      return recursive(
        &mut plane.data[origin..],
        stride,
        w,
        h,
        &above,
        &left,
        filter,
        max,
      );
    }
    match self.mode {
      DC => {
        let sum = |edge: &[u16]| edge.iter().map(|&value| u32::from(value)).sum::<u32>();
        let average = |sum: u32, count: usize| ((sum + count as u32 / 2) / count as u32) as u16;
        let value = match (self.have_left, self.have_above) {
          (true, true) => average(sum(row) + sum(column), w + h),
          (true, false) => average(sum(column), h),
          (false, true) => average(sum(row), w),
          _ => (max as u16).div_ceil(2),
        };
        rows.for_each(|line| line[..w].fill(value));
      }
      SMOOTH => {
        let (across, down) = (&SM_WEIGHTS[w - 4..][..w], &SM_WEIGHTS[h - 4..][..h]);
        let (right, bottom) = (u32::from(row[w - 1]), u32::from(column[h - 1]));
        for ((line, &side), &weight) in rows.zip(column).zip(down) {
          let (side, weight) = (u32::from(side), u32::from(weight));
          let base = (256 - weight) * bottom + 256 * right + 256;
          for ((out, &top), &across) in line[..w].iter_mut().zip(row).zip(across) {
            let across = u32::from(across);
            *out = ((weight * u32::from(top) + base + across * side - across * right) >> 9) as u16;
          }
        }
      }
      SMOOTH_V => {
        let bottom = u32::from(column[h - 1]);
        for (line, &weight) in rows.zip(&SM_WEIGHTS[h - 4..][..h]) {
          let weight = u32::from(weight);
          let base = (256 - weight) * bottom + 128;
          for (out, &top) in line[..w].iter_mut().zip(row) {
            *out = ((weight * u32::from(top) + base) >> 8) as u16;
          }
        }
      }
      SMOOTH_H => {
        let right = u32::from(row[w - 1]);
        for (line, &side) in rows.zip(column) {
          let side = u32::from(side);
          for (out, &weight) in line[..w].iter_mut().zip(&SM_WEIGHTS[w - 4..][..w]) {
            let weight = u32::from(weight);
            *out = ((weight * side + (256 - weight) * right + 128) >> 8) as u16;
          }
        }
      }
      _ if angle == 90 => rows.for_each(|line| line[..w].copy_from_slice(row)),
      _ if angle == 180 => rows
        .zip(column)
        .for_each(|(line, &side)| line[..w].fill(side)),
      _ if angle > 0 => {
        self.directional(&mut plane.data[origin..], stride, angle, max, above, left)
      }
      _ => {
        let corner = i32::from(above[START - 1]);
        for (line, &side) in rows.zip(column) {
          let side = i32::from(side);
          let from_above = (side - corner).abs();
          for (out, &top) in line[..w].iter_mut().zip(row) {
            let top = i32::from(top);
            let from_left = (top - corner).abs();
            let from_corner = (top + side - 2 * corner).abs();
            let rest = if from_above <= from_corner {
              top
            } else {
              corner
            };
            let near = from_left <= from_above && from_left <= from_corner;
            *out = if near { side } else { rest } as u16;
          }
        }
      }
    }
  }

  fn read_edges(&self, plane: &Plane, max: i32, angle: i32, above: &mut Edge, left: &mut Edge) {
    let (x, y, w, h) = (self.x, self.y, self.width, self.height);
    let at = |x: usize, y: usize| plane.data[y * plane.stride + x];
    let middle = (max as u16).div_ceil(2);
    let (across, down) = (
      if (1..90).contains(&angle) { w + h } else { w },
      if angle > 180 { w + h } else { h },
    );
    if self.have_above {
      let known = across
        .min(if self.have_above_right { 2 * w } else { w })
        .min(self.limit.0 - x);
      let row = (y - 1) * plane.stride + x;
      above[START..START + known].copy_from_slice(&plane.data[row..row + known]);
      let last = above[START + known - 1];
      above[START + known..START + across].fill(last);
    } else {
      above[START..START + across].fill(if self.have_left {
        at(x - 1, y)
      } else {
        middle - 1
      });
    }
    if self.have_left {
      let known = down
        .min(if self.have_below_left { 2 * h } else { h })
        .min(self.limit.1 - y);
      let column = plane.data[y * plane.stride + x - 1..]
        .iter()
        .step_by(plane.stride);
      left[START..START + known]
        .iter_mut()
        .zip(column)
        .for_each(|(out, &value)| *out = value);
      let last = left[START + known - 1];
      left[START + known..START + down].fill(last);
    } else {
      left[START..START + down].fill(if self.have_above {
        at(x, y - 1)
      } else {
        middle + 1
      });
    }
    let corner = match (self.have_above, self.have_left) {
      (true, true) => at(x - 1, y - 1),
      (true, false) => at(x, y - 1),
      (false, true) => at(x - 1, y),
      _ => middle,
    };
    above[START - 1] = corner;
    left[START - 1] = corner;
  }

  #[inline(never)]
  fn directional(
    &self,
    out: &mut [u16],
    stride: usize,
    angle: i32,
    max: i32,
    mut above: Edge,
    mut left: Edge,
  ) {
    let (w, h) = (self.width, self.height);
    let (mut fine_above, mut fine_left) = (0, 0);
    if self.edge_filter {
      if angle > 90 && angle < 180 && w + h >= 24 {
        let corner = u32::from(left[START]) * 5
          + u32::from(above[START - 1]) * 6
          + u32::from(above[START]) * 5;
        let corner = ((corner + 8) >> 4) as u16;
        above[START - 1] = corner;
        left[START - 1] = corner;
      }
      if self.have_above {
        let count = w.min(self.limit.0 - self.x) + if angle < 90 { h } else { 0 } + 1;
        soften(
          &mut above,
          count,
          strength(w + h, self.smooth_around, (angle - 90).abs()),
        );
      }
      if self.have_left {
        let count = h.min(self.limit.1 - self.y) + if angle > 180 { w } else { 0 } + 1;
        soften(
          &mut left,
          count,
          strength(w + h, self.smooth_around, (angle - 180).abs()),
        );
      }
      let finer =
        |turn: i32| turn > 0 && turn < 40 && w + h <= if self.smooth_around { 8 } else { 16 };
      if finer((angle - 90).abs()) {
        fine_above = 1;
        upsample(&mut above, w + if angle < 90 { h } else { 0 }, max);
      }
      if finer((angle - 180).abs()) {
        fine_left = 1;
        upsample(&mut left, h + if angle > 180 { w } else { 0 }, max);
      }
    }
    let step = |angle: i32| i32::from(DR_INTRA_DERIVATIVE[angle as usize]);
    if angle < 90 {
      let mut line = [0; 64];
      for (index, row) in out.chunks_mut(stride).take(h).enumerate() {
        sweep(
          &above,
          index,
          step(angle),
          fine_above,
          w + h,
          &mut line[..w],
        );
        row[..w].copy_from_slice(&line[..w]);
      }
    } else if angle > 180 {
      let mut line = [0; 64];
      for x in 0..w {
        sweep(
          &left,
          x,
          step(270 - angle),
          fine_left,
          w + h,
          &mut line[..h],
        );
        for (row, &value) in out.chunks_mut(stride).zip(&line[..h]) {
          row[x] = value;
        }
      }
    } else {
      let (dx, dy) = (step(180 - angle), step(angle - 90));
      let mix = |edge: &Edge, position: i32, fine: u32| {
        let base = (START as i32 + (position >> (6 - fine))) as usize;
        let part = ((position << fine) >> 1 & 31) as u32;
        ((u32::from(edge[base]) * (32 - part) + u32::from(edge[base + 1]) * part + 16) >> 5) as u16
      };
      for (y, row) in out.chunks_mut(stride).take(h).enumerate() {
        let y = y as i32;
        for (x, out) in row[..w].iter_mut().enumerate() {
          let x = x as i32;
          let position = (x << 6) - (y + 1) * dx;
          *out = if position >> (6 - fine_above) >= -(1 << fine_above) {
            mix(&above, position, fine_above)
          } else {
            mix(&left, (y << 6) - (x + 1) * dy, fine_left)
          };
        }
      }
    }
  }
}

/// One line parallel to `edge`, `index` samples away from it.
fn sweep(edge: &Edge, index: usize, step: i32, fine: u32, length: usize, line: &mut [u16]) {
  let position = (index as i32 + 1) * step;
  let base = (position >> (6 - fine)) as usize;
  let part = ((position << fine) >> 1 & 31) as u32;
  let end = (length - 1) << fine;
  let edge = &edge[START..];
  let last = edge[end];
  let known = end.saturating_sub(base).div_ceil(1 << fine).min(line.len());
  let (inside, outside) = line.split_at_mut(known);
  outside.fill(last);
  let mix = |a: u16, b: u16| ((u32::from(a) * (32 - part) + u32::from(b) * part + 16) >> 5) as u16;
  if known == 0 {
    return;
  }
  if fine == 0 {
    for (out, pair) in inside.iter_mut().zip(edge[base..].windows(2)) {
      *out = mix(pair[0], pair[1]);
    }
  } else {
    for (out, pair) in inside.iter_mut().zip(edge[base..].windows(2).step_by(2)) {
      *out = mix(pair[0], pair[1]);
    }
  }
}

fn strength(size: usize, smooth: bool, turn: i32) -> usize {
  let pick = |steps: &[i32]| steps.iter().filter(|&&step| turn >= step).count();
  match (smooth, size) {
    (false, ..=8) => pick(&[56]),
    (false, ..=16) => pick(&[40]),
    (false, ..=24) => pick(&[8, 16, 32]),
    (false, ..=32) => pick(&[0, 4, 32]),
    (true, ..=8) => pick(&[40, 64]),
    (true, ..=16) => pick(&[20, 48]),
    (true, ..=24) => 3 * pick(&[4]),
    _ => 3,
  }
}

fn soften(edge: &mut Edge, count: usize, strength: usize) {
  if strength == 0 {
    return;
  }
  let kernel = INTRA_EDGE_KERNEL[strength - 1].map(u32::from);
  let source = *edge;
  let source = &source[START - 1..][..count];
  for index in 1..count {
    let sum: u32 = kernel
      .iter()
      .enumerate()
      .map(|(tap, weight)| {
        weight * u32::from(source[(index + tap).saturating_sub(2).min(count - 1)])
      })
      .sum();
    edge[START - 1 + index] = ((sum + 8) >> 4) as u16;
  }
}

fn upsample(edge: &mut Edge, count: usize, max: i32) {
  let mut source = [0i32; 36];
  source[0] = i32::from(edge[START - 1]);
  for index in 0..=count {
    source[index + 1] = i32::from(edge[START - 1 + index]);
  }
  source[count + 2] = i32::from(edge[START + count - 1]);
  edge[START - 2] = source[0] as u16;
  for index in 0..count {
    let sum = 9 * (source[index + 1] + source[index + 2]) - source[index] - source[index + 3];
    edge[START + 2 * index - 1] = ((sum + 8) >> 4).clamp(0, max) as u16;
    edge[START + 2 * index] = source[index + 2] as u16;
  }
}

#[expect(clippy::too_many_arguments)]
fn recursive(
  out: &mut [u16],
  stride: usize,
  w: usize,
  h: usize,
  above: &Edge,
  left: &Edge,
  filter: usize,
  max: i32,
) {
  let taps = &INTRA_FILTER_TAPS[filter];
  for y in (0..h).step_by(2) {
    for x in (0..w).step_by(4) {
      let near = |dx: usize, dy: usize| {
        // `dx` and `dy` count from the sample above and left of these eight.
        i32::from(match (x + dx, y + dy) {
          (column, 0) => above[START - 1 + column],
          (0, row) => left[START - 1 + row],
          (column, row) => out[(row - 1) * stride + column - 1],
        })
      };
      let known = [
        near(0, 0),
        near(1, 0),
        near(2, 0),
        near(3, 0),
        near(4, 0),
        near(0, 1),
        near(0, 2),
      ];
      for (index, taps) in taps.iter().enumerate() {
        let sum: i32 = taps
          .iter()
          .zip(known)
          .map(|(&tap, value)| i32::from(tap) * value)
          .sum();
        let value = if sum < 0 {
          -((8 - sum) >> 4)
        } else {
          (sum + 8) >> 4
        };
        out[(y + index / 4) * stride + x + index % 4] = value.clamp(0, max) as u16;
      }
    }
  }
}

/// Section 7.11.5: adds the detail of the luma samples `luma` to a flat chroma block.
#[expect(clippy::too_many_arguments)]
pub fn chroma_from_luma(
  luma: &Plane,
  chroma: &mut Plane,
  (x, y): (usize, usize),
  (w, h): (usize, usize),
  (sub_x, sub_y): (usize, usize),
  end: (usize, usize),
  alpha: i32,
  max: i32,
) {
  let mut detail = [[0i32; 32]; 32];
  let mut sum = 0;
  for (row, line) in detail[..h].iter_mut().enumerate() {
    let y = ((y + row) << sub_y).min(end.1 - (1 << sub_y));
    let known = ((end.0 - (x << sub_x)) >> sub_x).min(w);
    let from = |y: usize| &luma.data[y * luma.stride + (x << sub_x)..][..known << sub_x];
    let (first, second) = (from(y), from(y + sub_y));
    match (sub_x, sub_y) {
      (0, _) => line
        .iter_mut()
        .zip(first)
        .for_each(|(out, &value)| *out = i32::from(value) << 3),
      (_, 0) => {
        for (out, pair) in line.iter_mut().zip(first.as_chunks::<2>().0) {
          *out = (i32::from(pair[0]) + i32::from(pair[1])) << 2;
        }
      }
      _ => {
        for ((out, a), b) in line
          .iter_mut()
          .zip(first.as_chunks::<2>().0)
          .zip(second.as_chunks::<2>().0)
        {
          *out = (i32::from(a[0]) + i32::from(a[1]) + i32::from(b[0]) + i32::from(b[1])) << 1;
        }
      }
    }
    let last = line[known - 1];
    line[known..w].fill(last);
    sum += line[..w].iter().sum::<i32>();
  }
  let average = (sum + (w * h / 2) as i32) >> (w * h).ilog2();
  for (line, row) in detail[..h]
    .iter()
    .zip(chroma.data[y * chroma.stride + x..].chunks_mut(chroma.stride))
  {
    for (out, &value) in row[..w].iter_mut().zip(line) {
      let scaled = alpha * (value - average);
      let scaled = ((scaled.abs() + 32) >> 6) * scaled.signum();
      *out = (i32::from(*out) + scaled).clamp(0, max) as u16;
    }
  }
}
