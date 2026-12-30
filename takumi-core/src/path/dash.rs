//! Skia's dashing, `SkDashPath` in `src/utils/SkDashPath.cpp`, walking contours as
//! `SkContourMeasure` in `src/core/SkContourMeasure.cpp` measures them. Approximate: a lone line
//! dashes through the general walk, where Skia's `SpecialLineRec` emits the dashes as rects. No
//! cull rect trims a line or rect to the clip before the dash limit as `cull_path` does with one.

use crate::math::{NEARLY_ZERO, hash_f32};
use std::hash::{Hash, Hasher};

use super::{Path, PathBuilder, PathVerb, measure::ContourMeasures};

/// `kMaxDashCount`: past this many dashes a path is not dashed.
const MAX_DASH_COUNT: f32 = 1_000_000.0;

/// A dash pattern: alternating on and off lengths, and how far into them the path starts.
#[derive(Clone, PartialEq, Debug)]
pub struct StrokeDash {
  intervals: Vec<f32>,
  phase: f32,
  initial_dash_length: f32,
  initial_dash_index: usize,
  interval_length: f32,
}

impl StrokeDash {
  /// The pattern of `intervals` started `phase` along, none where Skia's `ValidDashPath` rejects
  /// it: fewer than two or an odd number of intervals, a negative one, or no length.
  pub fn new(intervals: Vec<f32>, phase: f32) -> Option<Self> {
    if intervals.len() < 2
      || !intervals.len().is_multiple_of(2)
      || intervals.iter().any(|&interval| interval < 0.0)
    {
      return None;
    }

    let length: f32 = intervals.iter().sum();

    if !(length > 0.0 && length.is_finite() && phase.is_finite()) {
      return None;
    }

    let original_phase = phase;
    // `CalcDashParameters`.
    let mut phase = phase;

    if phase < 0.0 {
      phase = -phase;

      if phase > length {
        phase %= length;
      }

      phase = length - phase;

      if phase == length {
        phase = 0.0;
      }
    } else if phase >= length {
      phase %= length;
    }

    let (initial_dash_length, initial_dash_index) = first_interval(&intervals, phase);

    Some(Self {
      intervals,
      phase: original_phase,
      initial_dash_length,
      initial_dash_index,
      interval_length: length,
    })
  }

  /// The on and off lengths.
  pub fn intervals(&self) -> &[f32] {
    &self.intervals
  }

  /// How far into the intervals the path starts.
  pub fn phase(&self) -> f32 {
    self.phase
  }
}

impl Eq for StrokeDash {}

impl Hash for StrokeDash {
  fn hash<H: Hasher>(&self, state: &mut H) {
    for interval in &self.intervals {
      hash_f32(*interval, state);
    }

    hash_f32(self.phase, state);
  }
}

/// `find_first_interval`: the length left of the interval `phase` falls in, and its index.
fn first_interval(intervals: &[f32], mut phase: f32) -> (f32, usize) {
  for (index, &gap) in intervals.iter().enumerate() {
    if phase > gap || (phase == gap && gap != 0.0) {
      phase -= gap;
    } else {
      return (gap - phase, index);
    }
  }

  (intervals[0], 0)
}

impl Path {
  /// `SkDashPath::InternalFilter`: the dashes `dash` cuts the path into, measured to
  /// `resolution_scale`. None where it has more than a million dashes or none at all.
  pub fn dash(&self, dash: &StrokeDash, resolution_scale: f32) -> Option<Path> {
    self.dashes(dash, resolution_scale).flatten()
  }

  /// [`Self::dash`], none past the dash limit, where `skpathutils::FillPathWithPaint` strokes the
  /// path undashed.
  pub(super) fn dashes(&self, dash: &StrokeDash, resolution_scale: f32) -> Option<Option<Path>> {
    let count = dash.intervals.len();
    let mut builder = PathBuilder::new();
    let mut dash_count = 0.0;
    let bumped = self.bump_zero_length_line();
    let mut contours = ContourMeasures::new(bumped.as_ref().unwrap_or(self), resolution_scale);

    while let Some(contour) = contours.next() {
      let mut skip_first_segment = contour.closed;
      let mut added_segment = false;
      let length = contour.length;
      let mut index = dash.initial_dash_index;

      dash_count += length * (count >> 1) as f32 / dash.interval_length;

      if dash_count > MAX_DASH_COUNT {
        return None;
      }

      let mut distance = 0.0_f64;
      let mut dash_length = f64::from(dash.initial_dash_length);

      while distance < f64::from(length) {
        added_segment = false;

        if index.is_multiple_of(2) && !skip_first_segment {
          added_segment = true;
          contour.segment(
            distance as f32,
            (distance + dash_length) as f32,
            &mut builder,
            true,
          );
        }

        distance += dash_length;
        skip_first_segment = false;
        index += 1;

        if index == count {
          index = 0;
        }

        dash_length = f64::from(dash.intervals[index]);
      }

      if contour.closed
        && dash.initial_dash_index.is_multiple_of(2)
        && dash.initial_dash_length >= 0.0
      {
        contour.segment(0.0, dash.initial_dash_length, &mut builder, !added_segment);
      }
    }

    Some(builder.finish())
  }

  /// How many dashes [`Self::dash`] cuts the path into, or a period more for each contour. None at
  /// all past the dash limit, which leaves the path whole. The limit itself estimates by length, so
  /// it misses the intervals a contour passes without getting anywhere.
  #[cfg(feature = "svg")]
  pub(crate) fn count_dashes(&self, dash: &StrokeDash) -> usize {
    let per_period = (dash.intervals.len() / 2) as f32;
    let mut contours = ContourMeasures::new(self, 1.0);
    let mut estimate = 0.0;
    let mut periods = 0.0;

    while let Some(contour) = contours.next() {
      let length = contour.length / dash.interval_length;

      estimate += length * per_period;
      periods += length.ceil() + 1.0;
    }

    // The contours measure a little longer or shorter at another scale.
    if estimate > MAX_DASH_COUNT * 1.1 {
      return 0;
    }

    (periods * per_period) as usize
  }

  /// `cull_path` without a cull rect: a lone line of no length with its end moved out by
  /// `adjust_zero_length_line`, so its caps draw.
  fn bump_zero_length_line(&self) -> Option<Path> {
    let ([PathVerb::Move, PathVerb::Line], [start, end]) = (self.verbs(), self.points()) else {
      return None;
    };

    if start != end {
      return None;
    }

    let mut builder = PathBuilder::new();

    builder.move_to(start.x, start.y);
    builder.line_to(end.x + end.x.max(1.001) * NEARLY_ZERO, end.y);
    builder.finish()
  }
}
