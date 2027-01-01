//! The runs of one color that the `lowp` stages give along a gradient's `t`, which a pixel looks
//! up instead of running the stages.

use super::{Fill, Gradient};
use crate::pipeline::{F, LANES, lanes, truncate_byte};
use takumi_core::paint::SpreadMethod;

/// How many buckets [0, 1] splits into, a power of two so that a `t`'s bucket is exact.
const BUCKETS: usize = 2048;

/// How many pixels [`ColorRuns::fill`] writes at a time.
const BLOCK: usize = 16;

/// A gradient's colors as `t` rises.
pub(super) struct ColorRuns {
  runs: Vec<Run>,
  /// The run that holds the first `t` of each bucket, of which one more holds what lies below 0
  /// and two what lies from 1 up.
  buckets: Box<[u16; BUCKETS + 3]>,
}

#[derive(Clone, Copy)]
struct Run {
  /// The first `t` after the run.
  end: f32,
  color: [u8; 4],
}

impl ColorRuns {
  /// The runs of `gradient`, or `None` when its colors change more than `most` times.
  pub(super) fn new(gradient: &Gradient, most: u16) -> Option<Self> {
    let one = 1.0f32.to_bits();
    let interval = |t: f32| gradient.fill.intervals(&[t; LANES])[0];
    let low = interval(0.0);
    let high = interval(1.0);

    // Arbitrary intervals after index zero have distinct, ordered starts.
    if matches!(gradient.fill, Fill::Stops(_)) && high - low >= u32::from(most) {
      return None;
    }

    let mut starts = vec![0.0];

    push_changes(&interval, (0, low), (one, high), &mut starts);

    let ends: Vec<u32> = starts[1..]
      .iter()
      .map(|start| start.to_bits() - 1)
      .chain([one])
      .collect();

    let mut changes = starts.len();

    // Within an interval each channel's byte rises or falls with `t`, so two `t`s that agree on
    // it agree with every `t` between them.
    for (index, end) in ends.into_iter().enumerate() {
      let start = starts[index].to_bits();
      let (factor, bias) = gradient.fill.interval(interval(starts[index]) as usize);

      for channel in 0..4 {
        let factor = factor[channel];
        let bias = bias[channel];
        let byte = |t: f32| lowp_byte(t * factor + bias);

        let low = byte(f32::from_bits(start));
        let high = byte(f32::from_bits(end));

        changes += low.abs_diff(high) as usize;
        if changes > usize::from(most) {
          return None;
        }
        push_linear_changes(start, end, factor, bias, low, high, &mut starts);
      }
    }

    starts.extend([-1.0, 2.0]);
    starts.sort_unstable_by(f32::total_cmp);
    starts.dedup();

    let mut runs: Vec<Run> = Vec::with_capacity(starts.len());

    for starts in starts.chunks(LANES) {
      let mut colors = [[0; 4]; LANES];
      let mut t = lanes(|lane| starts[lane.min(starts.len() - 1)]);

      // The other spreads already keep `t` in [0, 1].
      if gradient.spread == SpreadMethod::Pad {
        gradient.tile(&mut t);
      }
      gradient.shade_lowp(&t, &mut colors);

      for (&start, color) in starts.iter().zip(colors) {
        if let Some(last) = runs.last_mut() {
          if last.color == color {
            continue;
          }
          last.end = if start == 2.0 {
            1.0f32.next_up()
          } else {
            start
          };
        }
        runs.push(Run {
          end: f32::INFINITY,
          color,
        });
      }
    }

    let mut buckets = Box::new([0; BUCKETS + 3]);
    let mut run = 0;

    for (bucket, first) in buckets.iter_mut().skip(1).enumerate() {
      while runs[run].end <= bucket as f32 / BUCKETS as f32 {
        run += 1;
      }
      *first = run as u16;
    }

    Some(Self { runs, buckets })
  }

  /// The most runs that [`Self::fill`] is worth it for on a row whose `t` moves by `step` a pixel.
  pub(super) fn most_to_fill(step: f32) -> u16 {
    const PIXELS_PER_RUN: f32 = 4.0;

    (1.0 / (step.abs() * PIXELS_PER_RUN)) as u16
  }

  pub(super) fn len(&self) -> usize {
    self.runs.len()
  }

  /// Fills `out` with the colors of the pixels' `t`, which moves by about `step` from one to the
  /// next and never turns back.
  pub(super) fn fill(&self, t: impl Fn(usize) -> f32, step: f32, out: &mut [[u8; 4]]) {
    let len = out.len();
    let first = t(0);
    let per_step = 1.0 / step;
    let rises = step > 0.0;
    let mut run = self.runs.partition_point(|run| run.end <= first);
    let mut at = 0;

    while at < len {
      let boundary = match (rises, run) {
        (true, _) => self.runs[run].end,
        (false, 0) => f32::NEG_INFINITY,
        (false, _) => self.runs[run - 1].end,
      };
      let holds = |pixel: usize| (t(pixel) < boundary) == rises;
      if cfg!(target_arch = "wasm32") && self.len() > usize::from(Self::most_to_fill(step)) {
        while at < len && holds(at) {
          out[at] = self.runs[run].color;
          at += 1;
        }
      } else {
        let guess = ((boundary - first) * per_step).min(len as f32) as i32 as usize;
        let guess = guess.clamp(at, len);
        let mut end = guess + usize::from(guess < len && holds(guess));

        // Rounding can put the boundary elsewhere.
        if (end < len && holds(end)) || (end > at && !holds(end - 1)) {
          end = (at..len).find(|&pixel| !holds(pixel)).unwrap_or(len);
        }

        // Whole blocks, whose excess the next runs paint over.
        let color = self.runs[run].color;
        while at < end {
          match out[at..].first_chunk_mut::<BLOCK>() {
            Some(block) => *block = [color; BLOCK],
            None => out[at..end].fill(color),
          }
          at += BLOCK;
        }

        at = end;
      }
      if at < len {
        run = if rises { run + 1 } else { run - 1 };
      }
    }
  }

  /// The colors at the lanes' tiled `t`.
  #[inline(always)]
  pub(super) fn colors(&self, t: &F) -> [[u8; 4]; LANES] {
    let bucket: [u32; LANES] = lanes(|lane| {
      let bucket = ((t[lane] * BUCKETS as f32) as u32).min(BUCKETS as u32 + 1) + 1;

      if t[lane] < 0.0 { 0 } else { bucket }
    });

    lanes(|lane| {
      let mut run = usize::from(self.buckets[bucket[lane] as usize]);

      run += usize::from(t[lane] >= self.runs[run].end);
      while t[lane] >= self.runs[run].end {
        run += 1;
      }
      self.runs[run].color
    })
  }
}

/// Adds the first `t` of each `value` after `low`'s and up to `high`'s, which are bits of `t`: those
/// of floats from 0 up order as the floats do.
fn push_changes<T: Copy + PartialEq>(
  value: &impl Fn(f32) -> T,
  low: (u32, T),
  high: (u32, T),
  starts: &mut Vec<f32>,
) {
  if low.1 == high.1 {
    return;
  }
  if high.0 - low.0 == 1 {
    starts.push(f32::from_bits(high.0));
    return;
  }

  let middle = low.0 + (high.0 - low.0) / 2;
  let middle = (middle, value(f32::from_bits(middle)));

  push_changes(value, low, middle, starts);
  push_changes(value, middle, high, starts);
}

/// Solves each byte transition of the monotonic linear ramp `lowp_byte(t * factor + bias)` over
/// non-negative float bit patterns `[start, end]` directly, avoiding recursive search under `-Oz`.
fn push_linear_changes(
  start: u32,
  end: u32,
  factor: f32,
  bias: f32,
  low: u32,
  high: u32,
  starts: &mut Vec<f32>,
) {
  if low == high {
    return;
  }

  let rising = low < high;
  let (range, offset) = if rising {
    ((low + 1)..=high, -0.5_f32)
  } else {
    (high..=(low - 1), 0.5_f32)
  };
  let lo_f = f32::from_bits(start);
  let hi_f = f32::from_bits(end);

  for target in range {
    let is_before = |bits: u32| {
      let v = lowp_byte(f32::from_bits(bits) * factor + bias);
      if rising { v < target } else { v > target }
    };
    let approx = ((target as f32 + offset) / 255.0 - bias) / factor;
    let mut b = if approx.is_finite() {
      approx.clamp(lo_f, hi_f).to_bits().clamp(start + 1, end)
    } else {
      start + 1
    };

    if is_before(b) {
      for _ in 0..4 {
        if b >= end || !is_before(b) {
          break;
        }
        b += 1;
      }
    } else {
      for _ in 0..4 {
        if b <= start + 1 || is_before(b - 1) {
          break;
        }
        b -= 1;
      }
    }

    if !is_before(b - 1) || is_before(b) {
      let (mut lo, mut hi) = if is_before(b) { (b, end) } else { (start, b) };
      while hi - lo > 1 {
        let mid = lo + (hi - lo) / 2;
        if is_before(mid) {
          lo = mid;
        } else {
          hi = mid;
        }
      }
      b = hi;
    }

    starts.push(f32::from_bits(b));
  }
}

/// `round_F_to_U16`, which clamps a color channel and takes the alpha to be in range.
#[inline(always)]
pub(super) fn lowp_byte(channel: f32) -> u32 {
  truncate_byte(channel * 255.0 + 0.5)
}

impl Fill {
  /// The factors and biases of the `index`th interval's equation.
  fn interval(&self, index: usize) -> ([f32; 4], [f32; 4]) {
    match self {
      Self::TwoStops { factor, bias } => (*factor, *bias),
      Self::EvenlySpaced { factors, biases } => (factors[index], biases[index]),
      Self::Stops(intervals) => (intervals.factors[index], intervals.biases[index]),
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn linear_changes_match_binary_search() {
    let cases = [
      (0.0_f32, 1.0_f32, 0.05882353_f32, 0.05882353_f32),
      (0.0, 1.0, -0.75, 0.9),
      (0.0, 1.0, 3.5, -0.5),
      (0.0, 1.0, -4.0, 1.8),
      (0.25, 0.75, 0.002, 0.5),
      (0.0, 1.0, 1e-3, 0.5),
      (0.0, 1.0, -1e-3, 0.5),
      (0.1, 0.9, 100.0, -20.0),
    ];
    for (a, b, factor, bias) in cases {
      let start = a.to_bits();
      let end = b.to_bits();
      let byte = |t: f32| lowp_byte(t * factor + bias);
      let low = byte(a);
      let high = byte(b);

      let mut expected = Vec::new();
      push_changes(&byte, (start, low), (end, high), &mut expected);
      expected.sort_unstable_by(f32::total_cmp);
      expected.dedup();

      let mut actual = Vec::new();
      push_linear_changes(start, end, factor, bias, low, high, &mut actual);
      actual.sort_unstable_by(f32::total_cmp);
      actual.dedup();

      assert_eq!(actual, expected, "({a}, {b}, {factor}, {bias})");
    }
  }
}
