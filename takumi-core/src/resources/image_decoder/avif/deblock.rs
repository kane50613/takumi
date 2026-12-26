//! Section 7.14: smooths the edges between transforms.

use super::{
  Blocks, Plane, Planes,
  header::{Frame, Sequence},
  tables::{TX_HEIGHT_LOG2, TX_WIDTH_LOG2},
};

/// Section 7.14.5: how strong the filter is for vertical luma edges, horizontal ones, and the two other planes.
pub fn level(frame: &Frame, index: usize, segment: usize, change: i32) -> u8 {
  let mut level = (change + frame.deblock[index]).clamp(0, 63);
  if let Some(delta) = frame.segments.features[segment][1 + index] {
    level = (level + delta).clamp(0, 63);
  }
  if let Some(delta) = frame.intra_delta {
    level = (level + (delta << (level >> 5))).clamp(0, 63);
  }
  level as u8
}

pub fn has_own_levels(frame: &Frame) -> bool {
  frame.delta_lf.is_some()
    || frame
      .segments
      .features
      .iter()
      .any(|features| features[1..5].iter().any(Option::is_some))
}

#[inline(never)]
pub fn filter(seq: &Sequence, frame: &Frame, planes: &mut Planes, blocks: &Blocks) {
  if frame.deblock[..2] == [0; 2] {
    return;
  }
  let limits: [Limits; 64] =
    std::array::from_fn(|level| Limits::new(level as i32, frame.sharpness, seq.bit_depth));
  let same = [0, 1, 2, 3].map(|index| level(frame, index, 0, 0));
  for plane in 0..seq.planes {
    if plane > 0 && frame.deblock[1 + plane] == 0 {
      continue;
    }
    let (sub_x, sub_y) = if plane == 0 {
      (0, 0)
    } else {
      (seq.sub_x, seq.sub_y)
    };
    let stride = frame.cols >> sub_x;
    let cols = frame.width.div_ceil(4 << sub_x).min(stride);
    let rows = frame.height.div_ceil(4 << sub_y).min(frame.rows >> sub_y);
    let sizes = &blocks.tx[plane];
    for pass in 0..2 {
      let index = if plane == 0 { pass } else { plane + 1 };
      let level = |x: usize, y: usize| match blocks
        .levels
        .get(((y << sub_y) | sub_y) * frame.cols + ((x << sub_x) | sub_x))
      {
        Some(levels) => levels[index],
        None => same[index],
      };
      let log2 = if pass == 0 {
        &TX_WIDTH_LOG2
      } else {
        &TX_HEIGHT_LOG2
      };
      for y in 0..rows {
        let mut x = 0;
        while x < cols {
          let size = log2[usize::from(sizes[y * stride + x])];
          let step = if pass == 0 { 1 << (size - 2) } else { 1 };
          let (before, at_edge) = if pass == 0 {
            ((x.wrapping_sub(1), y), x > 0)
          } else {
            (
              (x, y.wrapping_sub(1)),
              y > 0 && y & ((1 << (size - 2)) - 1) == 0,
            )
          };
          if at_edge {
            let size = size
              .min(log2[usize::from(sizes[before.1 * stride + before.0])])
              .min(if plane == 0 { 4 } else { 3 });
            let strength = match level(x, y) {
              0 => level(before.0, before.1),
              level => level,
            };
            if strength > 0 {
              let limits = &limits[usize::from(strength)];
              let (target, at) = (&mut planes[plane], (x * 4, y * 4));
              match size {
                2 => edge::<2>(target, at, pass, limits),
                3 if plane > 0 => edge::<3>(target, at, pass, limits),
                3 => edge::<4>(target, at, pass, limits),
                _ => edge::<7>(target, at, pass, limits),
              }
            }
          }
          x += step;
        }
      }
    }
  }
}

struct Limits {
  flat: i32,
  inside: i32,
  across: i32,
  steep: i32,
  depth: u32,
}

impl Limits {
  fn new(level: i32, sharpness: i32, bit_depth: u32) -> Self {
    let shift = i32::from(sharpness > 0) + i32::from(sharpness > 4);
    let limit = level >> shift;
    let limit = if sharpness > 0 {
      limit.clamp(1, 9 - sharpness)
    } else {
      limit.max(1)
    };
    let depth = bit_depth - 8;
    Self {
      flat: 1 << depth,
      inside: limit << depth,
      across: (2 * (level + 2) + limit) << depth,
      steep: level >> 4 << depth,
      depth: bit_depth,
    }
  }
}

const LANES: usize = 4;

type Lanes = [i32; LANES];

fn lanes(value: impl FnMut(usize) -> i32) -> Lanes {
  std::array::from_fn(value)
}

/// Filters four samples along an edge, which are the lanes. `REACH` is how many samples it looks at on each side.
fn edge<const REACH: usize>(
  plane: &mut Plane,
  (x, y): (usize, usize),
  pass: usize,
  limits: &Limits,
) {
  let (along, across) = if pass == 0 {
    (plane.stride, 1)
  } else {
    (1, plane.stride)
  };
  let first = y * plane.stride + x - REACH * across;
  let window = &mut plane.data[first..first + (2 * REACH - 1) * across + (LANES - 1) * along + 1];
  let mut line = [[0; LANES]; 14];
  for (index, values) in line[..2 * REACH].iter_mut().enumerate() {
    *values = if along == 1 {
      let row = &window[index * across..][..LANES];
      lanes(|lane| i32::from(row[lane]))
    } else {
      lanes(|lane| i32::from(window[index + lane * along]))
    };
  }
  let Some((from, to)) = smooth::<REACH>(&mut line, limits) else {
    return;
  };
  for (index, values) in line.iter().enumerate().take(to).skip(from) {
    for (lane, &value) in values.iter().enumerate() {
      window[index * across + lane * along] = value as u16;
    }
  }
}

/// Changes the samples around the middle of the first `2 * REACH` and returns which of them.
#[inline(always)]
fn smooth<const REACH: usize>(line: &mut [Lanes; 14], limits: &Limits) -> Option<(usize, usize)> {
  let old = *line;
  let q = |index: usize| old[REACH + index];
  let p = |index: usize| old[REACH - 1 - index];
  // The largest difference on either side, between neighbours or from the sample at the edge.
  let most = |pairs: std::ops::Range<usize>, from_edge: bool| {
    pairs.fold([0; LANES], |most, index| {
      let near = if from_edge { 0 } else { index - 1 };
      let (p, p_near, q, q_near) = (p(index), p(near), q(index), q(near));
      lanes(|lane| {
        most[lane]
          .max((p[lane] - p_near[lane]).abs())
          .max((q[lane] - q_near[lane]).abs())
      })
    })
  };
  let near = REACH.min(4);
  let (p1, p0, q0, q1) = (p(1), p(0), q(0), q(1));
  let uneven = most(1..near, false);
  let active = lanes(|lane| {
    let across = (p0[lane] - q0[lane]).abs() * 2 + (p1[lane] - q1[lane]).abs() / 2;
    -i32::from(uneven[lane] <= limits.inside && across <= limits.across)
  });
  if active == [0; LANES] {
    return None;
  }
  let choose = |mask: Lanes, yes: Lanes, no: Lanes| {
    lanes(|lane| (yes[lane] & mask[lane]) | (no[lane] & !mask[lane]))
  };
  let level =
    |mask: Lanes, most: Lanes| lanes(|lane| mask[lane] & -i32::from(most[lane] <= limits.flat));
  let flat = if REACH > 2 {
    level(active, most(1..near, true))
  } else {
    [0; LANES]
  };
  let wide = if REACH == 7 && flat != [0; LANES] {
    level(flat, most(4..7, true))
  } else {
    [0; LANES]
  };

  if flat != active {
    let half = 1 << (limits.depth - 1);
    let clamp = |value: i32| value.clamp(-half, half - 1);
    let narrow: [Lanes; 4] = {
      let mut out = [p1, p0, q0, q1];
      for lane in 0..LANES {
        let (p1, p0, q0, q1) = (
          p1[lane] - half,
          p0[lane] - half,
          q0[lane] - half,
          q1[lane] - half,
        );
        let steep = -i32::from((p1 - p0).abs().max((q1 - q0).abs()) > limits.steep);
        let change = clamp((clamp(p1 - q1) & steep) + 3 * (q0 - p0));
        let (down, up) = (clamp(change + 4) >> 3, clamp(change + 3) >> 3);
        let outer = ((down + 1) >> 1) & !steep;
        out[0][lane] = clamp(p1 + outer) + half;
        out[1][lane] = clamp(p0 + up) + half;
        out[2][lane] = clamp(q0 - down) + half;
        out[3][lane] = clamp(q1 - outer) + half;
      }
      out
    };
    for (out, value) in line[REACH - 2..REACH + 2].iter_mut().zip(narrow) {
      *out = choose(active, value, *out);
    }
  }
  if flat == [0; LANES] {
    return Some((REACH - 2, REACH + 2));
  }
  let taps = near - 1;
  if wide != flat {
    average::<REACH>(&old, line, taps, flat);
  }
  if wide == [0; LANES] {
    return Some((REACH - taps, REACH + taps));
  }
  average::<REACH>(&old, line, 6, wide);
  Some((REACH - 6, REACH + 6))
}

/// Replaces `taps` samples on each side by the average around them, where `mask` is set. The middle of the average
/// counts twice, so it is the sum of a wide window and a narrow one, and both slide along.
#[inline(always)]
fn average<const REACH: usize>(
  old: &[Lanes; 14],
  line: &mut [Lanes; 14],
  taps: usize,
  mask: Lanes,
) {
  let (inner, shift) = match taps {
    2 => (1, 3),
    3 => (0, 3),
    _ => (1, 4),
  };
  let (reach, taps) = (REACH as isize, taps as isize);
  let at = |index: isize| old[(reach + index.clamp(-taps - 1, taps)) as usize % 14];
  let mut sum = [0; LANES];
  for index in (-2 * taps..=0).chain(-taps - inner..=-taps + inner) {
    let value = at(index);
    sum = lanes(|lane| sum[lane] + value[lane]);
  }
  for index in -taps..taps {
    let out = &mut line[(reach + index) as usize % 14];
    *out = lanes(|lane| {
      let value = (sum[lane] + (1 << shift >> 1)) >> shift;
      (value & mask[lane]) | (out[lane] & !mask[lane])
    });
    let (a, b, c, d) = (
      at(index + taps + 1),
      at(index + inner + 1),
      at(index - taps),
      at(index - inner),
    );
    sum = lanes(|lane| sum[lane] + a[lane] + b[lane] - c[lane] - d[lane]);
  }
}
