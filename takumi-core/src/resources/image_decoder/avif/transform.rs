//! Section 7.13: turns coefficients back into differences and adds them to the prediction.
//!
//! A transform is a list of steps, and each step works on whole rows. The rows of a strip are eight samples
//! wide, so one step is one or two vector instructions.

use super::{Plane, tables::*};

#[derive(Clone, Copy, PartialEq)]
enum Kind {
  Cosine,
  Sine,
  Flipped,
  Same,
}

use Kind::{Cosine as C, Flipped as F, Same as I, Sine as S};

/// The kinds down the columns and along the rows, for each of the sixteen types.
const DOWN: [Kind; 16] = [C, S, C, S, F, C, F, S, F, I, C, I, S, I, F, I];
const ALONG: [Kind; 16] = [C, C, S, S, C, F, F, F, S, I, I, C, I, S, I, F];

pub const IDENTITY: usize = 9;

const LANES: usize = 8;

type Lanes<T> = [T; LANES];

/// A number between two steps. The specification keeps those of 8-bit pictures within 16 bits.
trait Number: Copy + Default {
  fn new(value: i32) -> Self;
  fn get(self) -> i32;
  fn add(self, other: Self, limit: (i32, i32)) -> Self;
  fn sub(self, other: Self, limit: (i32, i32)) -> Self;
}

impl Number for i16 {
  #[inline(always)]
  fn new(value: i32) -> Self {
    value as Self
  }

  #[inline(always)]
  fn get(self) -> i32 {
    i32::from(self)
  }

  #[inline(always)]
  fn add(self, other: Self, _: (i32, i32)) -> Self {
    self.saturating_add(other)
  }

  #[inline(always)]
  fn sub(self, other: Self, _: (i32, i32)) -> Self {
    self.saturating_sub(other)
  }
}

impl Number for i32 {
  #[inline(always)]
  fn new(value: i32) -> Self {
    value
  }

  #[inline(always)]
  fn get(self) -> i32 {
    self
  }

  #[inline(always)]
  fn add(self, other: Self, (low, high): (i32, i32)) -> Self {
    self.wrapping_add(other).clamp(low, high)
  }

  #[inline(always)]
  fn sub(self, other: Self, (low, high): (i32, i32)) -> Self {
    self.wrapping_sub(other).clamp(low, high)
  }
}

/// The block between the two passes, and the strip that is worked on. Kept so that they are not cleared for
/// every block.
struct Work<T> {
  middle: Box<[[Lanes<T>; 64]; 8]>,
  strip: Box<[Lanes<T>; 64]>,
}

impl<T: Number> Default for Work<T> {
  fn default() -> Self {
    Self {
      middle: Box::new([[[T::default(); LANES]; 64]; 8]),
      strip: Box::new([[T::default(); LANES]; 64]),
    }
  }
}

/// The coefficients of one block, in rows of at most 32, and how far they reach.
pub struct Coefficients {
  pub values: Box<[i32; 1024]>,
  pub last_row: usize,
  pub last_col: usize,
  narrow: Work<i16>,
  wide: Work<i32>,
}

impl Default for Coefficients {
  fn default() -> Self {
    Self {
      values: Box::new([0; 1024]),
      last_row: 0,
      last_col: 0,
      narrow: Work::default(),
      wide: Work::default(),
    }
  }
}

pub struct Target<'a> {
  pub plane: &'a mut Plane,
  pub x: usize,
  pub y: usize,
  pub bit_depth: u32,
}

impl Target<'_> {
  /// Adds the block and leaves the coefficients at zero.
  pub fn add(&mut self, from: &mut Coefficients, tx: usize, kind: usize, lossless: bool) {
    let shape = Shape {
      w_log2: TX_WIDTH_LOG2[tx] as usize,
      h_log2: TX_HEIGHT_LOG2[tx] as usize,
      shift: if lossless {
        0
      } else {
        u32::from(TRANSFORM_ROW_SHIFT[tx])
      },
      along: if lossless { None } else { Some(ALONG[kind]) },
      down: if lossless { None } else { Some(DOWN[kind]) },
      rows: from.last_row + 1,
      cols: from.last_col + 1,
    };
    let Coefficients {
      values,
      narrow,
      wide,
      ..
    } = from;
    if kind == 0 && !lossless && shape.rows == 1 && shape.cols == 1 {
      let half = |value: i32| (value * 2896 + 2048) >> 12;
      let value = std::mem::take(&mut values[0]);
      let value = half(if shape.is_oblong() {
        half(value)
      } else {
        value
      });
      let (low, high) = column_limit(self.bit_depth);
      let value = half(round(value, shape.shift).clamp(low, high));
      return self.shift_all(1 << shape.w_log2, 1 << shape.h_log2, round(value, 4));
    }
    let scales = [shape.along, shape.down]
      .iter()
      .any(|kind| matches!(kind, None | Some(Same)));
    if self.bit_depth == 8 && !scales {
      self.both_passes(values, narrow, &shape);
    } else {
      self.both_passes(values, wide, &shape);
    }
  }

  #[inline(never)]
  fn both_passes<T: Number>(
    &mut self,
    coefficients: &mut [i32; 1024],
    work: &mut Work<T>,
    shape: &Shape,
  ) {
    let (w, h) = (1 << shape.w_log2, 1 << shape.h_log2);
    let (rows, cols, stored) = (shape.rows, shape.cols, w.min(32));
    let Work { middle, strip } = work;
    let row_limit = limit(self.bit_depth + 8);
    let (low, high) = column_limit(self.bit_depth);
    let order = order_of(shape.along, shape.w_log2);
    for start in (0..rows).step_by(LANES) {
      let count = (rows - start).min(LANES);
      strip[..w].fill([T::default(); LANES]);
      for lane in 0..count {
        let row = &mut coefficients[(start + lane) * stored..][..cols];
        for (col, value) in row.iter_mut().enumerate() {
          let value = std::mem::take(value);
          strip[order.map_or(col, |order| usize::from(order[col & 63])) & 63][lane] =
            T::new(if shape.is_oblong() {
              (value * 2896 + 2048) >> 12
            } else {
              value
            });
        }
      }
      run(strip, shape.along, shape.w_log2, row_limit, 2);
      for (values, middle) in strip[..w].chunks(LANES).zip(middle.iter_mut()) {
        let values: &[Lanes<T>] = values;
        let out = &mut middle[start..start + LANES];
        for (col, values) in values.iter().enumerate() {
          for (out, value) in out.iter_mut().zip(values) {
            out[col & 7] = T::new(round(value.get(), shape.shift).clamp(low, high));
          }
        }
      }
    }

    let order = order_of(shape.down, shape.h_log2);
    let (turn_x, turn_y) = (shape.along == Some(F), shape.down == Some(F));
    let shift = if shape.down.is_none() { 0 } else { 4 };
    let max = (1 << self.bit_depth) - 1;
    for (index, middle) in middle[..w.div_ceil(LANES)].iter().enumerate() {
      strip[..h].fill([T::default(); LANES]);
      for (row, values) in middle[..rows].iter().enumerate() {
        strip[order.map_or(row, |order| usize::from(order[row & 63])) & 63] = *values;
      }
      run(strip, shape.down, shape.h_log2, (low, high), 0);
      let lanes = w.min(LANES);
      let left = if turn_x {
        w - (index + 1) * lanes
      } else {
        index * lanes
      };
      let origin = self.y * self.plane.stride + self.x + left;
      for (row, out) in self.plane.data[origin..]
        .chunks_mut(self.plane.stride)
        .take(h)
        .enumerate()
      {
        let mut values = strip[if turn_y { h - 1 - row } else { row }];
        if turn_x {
          values[..lanes].reverse();
        }
        if let Some(out) = out.first_chunk_mut::<LANES>()
          && lanes == LANES
        {
          add_to(out, &values, shift, max);
        } else {
          add_to(&mut out[..lanes], &values, shift, max);
        }
      }
    }
  }

  fn shift_all(&mut self, w: usize, h: usize, value: i32) {
    let max = (1 << self.bit_depth) - 1;
    for row in self.plane.data[self.y * self.plane.stride + self.x..]
      .chunks_mut(self.plane.stride)
      .take(h)
    {
      for out in &mut row[..w] {
        *out = (i32::from(*out) + value).clamp(0, max) as u16;
      }
    }
  }
}

struct Shape {
  w_log2: usize,
  h_log2: usize,
  shift: u32,
  /// `None` is the transform of lossless blocks.
  along: Option<Kind>,
  down: Option<Kind>,
  rows: usize,
  cols: usize,
}

impl Shape {
  fn is_oblong(&self) -> bool {
    self.w_log2.abs_diff(self.h_log2) == 1
  }
}

fn limit(bits: u32) -> (i32, i32) {
  (-(1 << (bits - 1)), (1 << (bits - 1)) - 1)
}

fn column_limit(bit_depth: u32) -> (i32, i32) {
  limit((bit_depth + 6).max(16))
}

#[inline(always)]
fn add_to<T: Number>(out: &mut [u16], values: &Lanes<T>, shift: u32, max: i32) {
  for (out, value) in out.iter_mut().zip(values) {
    *out = (i32::from(*out) + round(value.get(), shift)).clamp(0, max) as u16;
  }
}

/// `Round2(value, 12)` in two halves, since a sum of 12-bit video leaves no room for the 2048.
#[inline(always)]
fn round12(value: i32) -> i32 {
  ((value >> 11) + 1) >> 1
}

#[inline(always)]
fn round(value: i32, shift: u32) -> i32 {
  (value + ((1 << shift) >> 1)) >> shift
}

/// Where each input goes before the first step.
fn order_of(kind: Option<Kind>, log2: usize) -> Option<&'static [u8]> {
  Some(match (kind?, log2) {
    (Same, _) | (Sine | Flipped, 2) => return None,
    (Sine | Flipped, 3) => &ADST8_IN,
    (Sine | Flipped, _) => &ADST16_IN,
    (_, 2) => &DCT4_IN,
    (_, 3) => &DCT8_IN,
    (_, 4) => &DCT16_IN,
    (_, 5) => &DCT32_IN,
    _ => &DCT64_IN,
  })
}

use Kind::{Flipped, Same, Sine};

fn run<T: Number>(
  strip: &mut [Lanes<T>; 64],
  kind: Option<Kind>,
  log2: usize,
  limit: (i32, i32),
  walsh_shift: u32,
) {
  // Multiplies by `whole` and `part` parts of 4096. In two steps, since the product needs more than 32 bits.
  let scale = |strip: &mut [Lanes<T>; 64], whole: i32, part: i32| {
    for value in strip[..1 << log2].as_flattened_mut() {
      let number = value.get();
      *value = T::new(number * whole + round(number * part, 12));
    }
  };
  match (kind, log2) {
    (None, _) => walsh(strip, walsh_shift),
    (Some(Same), 2) => scale(strip, 1, 1697),
    (Some(Same), 3) => scale(strip, 2, 0),
    (Some(Same), 4) => scale(strip, 2, 3394),
    (Some(Same), _) => scale(strip, 4, 0),
    (Some(Sine | Flipped), 2) => sine4(strip),
    (Some(Sine | Flipped), 3) => {
      steps(strip, &ADST8, limit);
      sine_out(strip, &ADST8_OUT);
    }
    (Some(Sine | Flipped), _) => {
      steps(strip, &ADST16, limit);
      sine_out(strip, &ADST16_OUT);
    }
    (_, 2) => steps(strip, &DCT4, limit),
    (_, 3) => steps(strip, &DCT8, limit),
    (_, 4) => steps(strip, &DCT16, limit),
    (_, 5) => steps(strip, &DCT32, limit),
    _ => steps(strip, &DCT64, limit),
  }
}

#[inline(never)]
fn steps<T: Number>(strip: &mut [Lanes<T>; 64], steps: &[Step], limit: (i32, i32)) {
  for step in steps {
    let (a, b) = (usize::from(step.a & 63), usize::from(step.b & 63));
    let (x, y) = (strip[a], strip[b]);
    if step.by == [0; 4] {
      strip[a] = std::array::from_fn(|lane| x[lane].add(y[lane], limit));
      strip[b] = std::array::from_fn(|lane| x[lane].sub(y[lane], limit));
    } else {
      let [p, q, r, s] = step.by.map(i32::from);
      let turn = |p: i32, q: i32| {
        std::array::from_fn(|lane| {
          T::new(round12(
            x[lane]
              .get()
              .wrapping_mul(p)
              .wrapping_add(y[lane].get().wrapping_mul(q)),
          ))
        })
      };
      strip[a] = turn(p, q);
      strip[b] = turn(r, s);
    }
  }
}

fn sine_out<T: Number>(strip: &mut [Lanes<T>; 64], order: &[u8]) {
  let mut source = [[T::default(); LANES]; 16];
  source.copy_from_slice(&strip[..16]);
  for (index, (out, &from)) in strip.iter_mut().zip(order).enumerate() {
    *out = source[usize::from(from & 15)];
    if index & 1 == 1 {
      *out = out.map(|value| T::new(-value.get()));
    }
  }
}

fn sine4<T: Number>(strip: &mut [Lanes<T>; 64]) {
  for lane in 0..LANES {
    let [a, b, c, d] = [0, 1, 2, 3].map(|row| strip[row][lane].get());
    let first = (1321i32.wrapping_mul(a))
      .wrapping_add(3803i32.wrapping_mul(c))
      .wrapping_add(2482i32.wrapping_mul(d));
    let second = (2482i32.wrapping_mul(a))
      .wrapping_sub(1321i32.wrapping_mul(c))
      .wrapping_sub(3803i32.wrapping_mul(d));
    let third = 3344i32.wrapping_mul(b);
    let out = [
      first.wrapping_add(third),
      second.wrapping_add(third),
      3344i32.wrapping_mul(a.wrapping_sub(c).wrapping_add(d)),
      first.wrapping_add(second).wrapping_sub(third),
    ];
    for (row, value) in out.into_iter().enumerate() {
      strip[row][lane] = T::new(round12(value));
    }
  }
}

fn walsh<T: Number>(strip: &mut [Lanes<T>; 64], shift: u32) {
  for lane in 0..LANES {
    let [mut a, mut c, mut d, mut b] = [0, 1, 2, 3].map(|row| strip[row][lane].get() >> shift);
    a += c;
    d -= b;
    let e = (a - d) >> 1;
    b = e - b;
    c = e - c;
    a -= b;
    d += c;
    for (row, value) in [a, b, c, d].into_iter().enumerate() {
      strip[row][lane] = T::new(value);
    }
  }
}
