//! Sections 7.16 and 7.17: stretches a picture that was coded narrower, and restores detail.

use super::{
  Blocks, Plane, Planes,
  header::{Frame, RESTORE_NONE, RESTORE_WIENER, Sequence},
  tables::{SGR_PARAMS, UPSCALE_FILTER},
};

/// How one square of the picture is restored.
#[derive(Clone, Copy)]
pub struct Unit {
  pub kind: u8,
  /// The outer three taps down and along. The others mirror them.
  pub taps: [[i32; 3]; 2],
  pub set: usize,
  pub weights: [i32; 2],
}

impl Default for Unit {
  fn default() -> Self {
    Self {
      kind: RESTORE_NONE,
      taps: [[3, -7, 15]; 2],
      set: 0,
      weights: [-32, 31],
    }
  }
}

pub fn unit_count(size: usize, length: usize) -> usize {
  ((length + (size >> 1)) / size.max(1)).max(1)
}

pub fn stretch(seq: &Sequence, frame: &Frame, planes: &Planes) -> Planes {
  let mut index = 0;
  planes.each_ref().map(|plane| {
    let sub_x = if index == 0 { 0 } else { seq.sub_x };
    index += 1;
    if plane.data.is_empty() {
      return Plane::default();
    }
    let (from, to) = (
      frame.width.div_ceil(1 << sub_x) as i64,
      frame.upscaled_width.div_ceil(1 << sub_x) as i64,
    );
    let mut out = Plane::new(to as usize, plane.height, plane.data.len() / plane.stride);
    let step = ((from << 14) + to / 2) / to;
    let error = to * step - (from << 14);
    let start = ((-((to - from) << 13) + to / 2) / to + 128 - error / 2) & 0x3fff;
    let last = ((frame.cols >> sub_x) * 4 - 1) as i64;
    for (row, line) in plane
      .data
      .chunks(plane.stride)
      .zip(out.data.chunks_mut(out.stride))
      .take(plane.height)
    {
      for (x, out) in line[..to as usize].iter_mut().enumerate() {
        let position = -(1 << 14) + start + x as i64 * step;
        let taps = &UPSCALE_FILTER[(position as usize & 0x3fff) >> 8];
        let sum: i32 = taps
          .iter()
          .zip(-3..)
          .map(|(&tap, offset)| {
            i32::from(tap) * i32::from(row[((position >> 14) + offset).clamp(0, last) as usize])
          })
          .sum();
        *out = ((sum + 64) >> 7).clamp(0, (1 << seq.bit_depth) - 1) as u16;
      }
    }
    out
  })
}

/// The widest a unit can be, since the last one of a row takes what is left.
const WIDE: usize = 384;
const TALL: usize = 64;
const AROUND: usize = 3;
const STRIDE: usize = WIDE + 2 * AROUND;

pub struct Scratch {
  source: Vec<u16>,
  middle: Vec<i32>,
}

/// Restores `planes`. `before` is the picture without the filter of [`super::cdef`], which is what a stripe sees
/// of the stripes above and below it.
#[inline(never)]
pub fn restore(
  seq: &Sequence,
  frame: &Frame,
  before: &Planes,
  planes: &mut Planes,
  blocks: &Blocks,
) {
  let mut scratch = Scratch {
    source: vec![0; STRIDE * (TALL + 2 * AROUND)],
    middle: Vec::new(),
  };
  for plane in 0..seq.planes {
    if frame.restoration[plane] == RESTORE_NONE {
      continue;
    }
    let (sub_x, sub_y) = if plane == 0 {
      (0, 0)
    } else {
      (seq.sub_x, seq.sub_y)
    };
    let source = planes[plane].clone();
    let (width, height) = (
      frame.upscaled_width.div_ceil(1 << sub_x),
      frame.height.div_ceil(1 << sub_y),
    );
    let size = frame.restoration_size[plane];
    let (cols, rows) = blocks.unit_count[plane];
    let offset = 8 >> sub_y;
    let mut top = 0;
    while top < height {
      let stripe = (top + offset) / (64 >> sub_y);
      let start = (stripe * (64 >> sub_y)) as isize - offset as isize;
      let bottom = (start + (64 >> sub_y)) as usize;
      let end = bottom.min(height);
      let row = ((top + offset) / size).min(rows - 1);
      for col in 0..cols {
        let unit = &blocks.units[plane][row * cols + col];
        if unit.kind == RESTORE_NONE {
          continue;
        }
        let left = col * size;
        let w = if col + 1 == cols { width - left } else { size };
        let h = end - top;
        for y in 0..h + 2 * AROUND {
          let y_in = (top + y) as isize - AROUND as isize;
          let clamped = y_in.clamp(0, height as isize - 1);
          let (from, y_in) = if clamped < start {
            (&before[plane], clamped.max(start - 2))
          } else if clamped >= bottom as isize {
            (&before[plane], clamped.min(bottom as isize + 1))
          } else {
            (&source, clamped)
          };
          let line = &from.data[y_in as usize * from.stride..][..width];
          let into = &mut scratch.source[y * STRIDE..][..w + 2 * AROUND];
          let before = left.min(AROUND);
          let known = (left + w + AROUND).min(width);
          let from = &line[left - before..known];
          into[..AROUND - before].fill(line[0]);
          into[AROUND - before..][..from.len()].copy_from_slice(from);
          into[AROUND - before + from.len()..].fill(line[width - 1]);
        }
        let stride = planes[plane].stride;
        let out = &mut planes[plane].data[top * stride + left..];
        if unit.kind == RESTORE_WIENER {
          wiener(&mut scratch, unit, seq.bit_depth, (w, h), out, stride);
        } else {
          guided(&mut scratch, unit, seq.bit_depth, (w, h), out, stride);
        }
      }
      top = end;
    }
  }
}

#[inline(never)]
fn wiener(
  scratch: &mut Scratch,
  unit: &Unit,
  depth: u32,
  (w, h): (usize, usize),
  out: &mut [u16],
  stride: usize,
) {
  let (first, second) = if depth == 12 { (5, 9) } else { (3, 11) };
  let taps = unit.taps.map(|[a, b, c]| [a, b, c, 128 - 2 * (a + b + c)]);
  let low = 1 << (depth + 7 - first - 1);
  let high = (1 << (depth + 1 + 7 - first)) - 1 - low;
  scratch.middle.resize(WIDE * (TALL + 2 * AROUND), 0);
  let [down, along] = taps;
  for (row, middle) in scratch
    .source
    .chunks(STRIDE)
    .zip(scratch.middle.chunks_mut(WIDE))
    .take(h + 6)
  {
    let at = |offset: usize| {
      row[offset..offset + w]
        .iter()
        .map(|&value| i32::from(value))
    };
    let pairs = at(0)
      .zip(at(6))
      .zip(at(1).zip(at(5)))
      .zip(at(2).zip(at(4)).zip(at(3)));
    for (out, (((a, g), (b, f)), ((c, e), d))) in middle[..w].iter_mut().zip(pairs) {
      let sum = along[0] * (a + g) + along[1] * (b + f) + along[2] * (c + e) + along[3] * d;
      *out = ((sum + (1 << first >> 1)) >> first).clamp(-low, high);
    }
  }
  let max = (1 << depth) - 1;
  for (y, out) in out.chunks_mut(stride).take(h).enumerate() {
    let at = |offset: usize| scratch.middle[(y + offset) * WIDE..][..w].iter();
    let pairs = at(0)
      .zip(at(6))
      .zip(at(1).zip(at(5)))
      .zip(at(2).zip(at(4)).zip(at(3)));
    for (out, (((a, g), (b, f)), ((c, e), d))) in out[..w].iter_mut().zip(pairs) {
      let sum = down[0] * (a + g) + down[1] * (b + f) + down[2] * (c + e) + down[3] * d;
      *out = ((sum + (1 << second >> 1)) >> second).clamp(0, max) as u16;
    }
  }
}

#[inline(never)]
fn guided(
  scratch: &mut Scratch,
  unit: &Unit,
  depth: u32,
  (w, h): (usize, usize),
  out: &mut [u16],
  stride: usize,
) {
  let [r0, e0, r1, e1] = SGR_PARAMS[unit.set].map(u32::from);
  let [w0, w1] = unit.weights;
  let w2 = 128 - w0 - w1;
  let size = WIDE * TALL;
  scratch
    .middle
    .resize((size * 2).max(WIDE * (TALL + 2 * AROUND)), 0);
  let (wide, narrow) = scratch.middle.split_at_mut(size);
  if r0 > 0 {
    box_filter(&scratch.source, r0 as usize, e0, true, depth, (w, h), wide);
  }
  if r1 > 0 {
    box_filter(
      &scratch.source,
      r1 as usize,
      e1,
      false,
      depth,
      (w, h),
      narrow,
    );
  }
  let max = (1 << depth) - 1;
  for (y, out) in out.chunks_mut(stride).take(h).enumerate() {
    let source = &scratch.source[(y + AROUND) * STRIDE + AROUND..][..w];
    let (wide, narrow) = (&wide[y * WIDE..][..w], &narrow[y * WIDE..][..w]);
    for ((out, &here), (&wide, &narrow)) in
      out[..w].iter_mut().zip(source).zip(wide.iter().zip(narrow))
    {
      let here = i32::from(here) << 4;
      let sum =
        w1 * here + w0 * if r0 > 0 { wide } else { here } + w2 * if r1 > 0 { narrow } else { here };
      *out = ((sum + 1024) >> 11).clamp(0, max) as u16;
    }
  }
}

/// Section 7.17.3. `sparse` is the first of its two passes, which uses every second row.
#[inline(never)]
fn box_filter(
  source: &[u16],
  radius: usize,
  eps: u32,
  sparse: bool,
  depth: u32,
  (w, h): (usize, usize),
  out: &mut [i32],
) {
  const ROW: usize = WIDE + 2;
  let n = ((2 * radius + 1) * (2 * radius + 1)) as u32;
  let scale = ((1 << 20) + n * n * eps / 2) / (n * n * eps);
  let share = ((1 << 12) + n / 2) / n;
  let extra = depth - 8;
  let mut a = vec![0i32; ROW * (h + 2)];
  let mut b = vec![0i32; ROW * (h + 2)];
  let mut squares = [0u32; STRIDE];
  let mut sums = [0u32; STRIDE];
  // Rows and columns count from one before the block, so row 0 needs the samples around `AROUND - 1`.
  for row in (0..h + 2).step_by(if sparse { 2 } else { 1 }) {
    squares.fill(0);
    sums.fill(0);
    let middle = row + AROUND - 1;
    for line in source
      .chunks(STRIDE)
      .skip(middle - radius)
      .take(2 * radius + 1)
    {
      for ((square, sum), &value) in squares
        .iter_mut()
        .zip(&mut sums)
        .zip(&line[..w + 2 * AROUND])
      {
        *square += u32::from(value) * u32::from(value);
        *sum += u32::from(value);
      }
    }
    for col in 0..w + 2 {
      let around = col + AROUND - 1 - radius..col + AROUND + radius;
      let square: u32 = squares[around.clone()].iter().sum();
      let sum: u32 = sums[around].iter().sum();
      let rounded = |value: u32, shift: u32| (value + (1 << shift >> 1)) >> shift;
      let mean = rounded(sum, extra);
      let spread = (rounded(square, 2 * extra) * n).saturating_sub(mean * mean);
      let z = ((u64::from(spread) * u64::from(scale) + (1 << 19)) >> 20).min(255) as u32;
      let keep = match z {
        255 => 256,
        0 => 1,
        z => ((z << 8) + z / 2) / (z + 1),
      };
      a[row * ROW + col] = keep as i32;
      b[row * ROW + col] = rounded((256 - keep) * sum * share, 12) as i32;
    }
  }
  for y in 0..h {
    let here = &source[(y + AROUND) * STRIDE + AROUND..][..w];
    let out = &mut out[y * WIDE..][..w];
    let row = |values: &'_ [i32], row: usize, x: usize| {
      let line = &values[row * ROW + x..][..3];
      (line[0] + line[2], line[1])
    };
    for (x, (out, &here)) in out.iter_mut().zip(here).enumerate() {
      let weigh = |values: &[i32]| match (sparse, y & 1) {
        (true, 0) => {
          let ((s0, m0), (s2, m2)) = (row(values, y, x), row(values, y + 2, x));
          5 * (s0 + s2) + 6 * (m0 + m2)
        }
        (true, _) => {
          let (s, m) = row(values, y + 1, x);
          5 * s + 6 * m
        }
        _ => {
          let ((s0, m0), (s1, m1), (s2, m2)) = (
            row(values, y, x),
            row(values, y + 1, x),
            row(values, y + 2, x),
          );
          3 * (s0 + s2) + 4 * (m0 + s1 + m1 + m2)
        }
      };
      let shift = if sparse && y & 1 == 1 { 8 } else { 9 };
      *out = (weigh(&a) * i32::from(here) + weigh(&b) + (1 << (shift - 1))) >> shift;
    }
  }
}
