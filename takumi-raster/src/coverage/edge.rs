//! The edges a fill walks, stepped in 16.16 `SkFixed` and 26.6 `SkFDot6` arithmetic as Skia's
//! `SkAnalyticEdge` (`src/core/SkAnalyticEdge.{h,cpp}`) and `SkEdge` (`src/core/SkEdge.cpp`) are.

use takumi_core::geometry::Point;

pub(super) type Fixed = i32;
pub(super) type FDot6 = i32;

pub(super) const FIXED_ONE: Fixed = 1 << 16;
/// `SK_MaxS32`.
pub(super) const MAX_S32: i32 = i32::MAX;
/// `SK_MinS32`, which Skia defines as `-SK_MaxS32`.
pub(super) const MIN_S32: i32 = -i32::MAX;

/// `SkAnalyticEdge::kDefaultAccuracy`: y snaps to a quarter pixel.
pub(super) const ACCURACY: u32 = 2;
/// `MAX_COEFF_SHIFT` in `SkAnalyticEdge.cpp`.
const MAX_COEFF_SHIFT: i32 = 6;
/// `kInverseTableSize` in `SkAnalyticEdge.cpp`.
const INVERSE_TABLE_SIZE: i32 = 1024;

/// `SkLeftShift`.
pub(super) const fn left_shift(value: i32, shift: u32) -> i32 {
  ((value as u32) << shift) as i32
}

/// `SkFixedMul`.
pub(super) const fn fixed_mul(a: Fixed, b: Fixed) -> Fixed {
  ((a as i64 * b as i64) >> 16) as i32
}

/// `SkFDot6Div`.
pub(super) fn fdot6_div(a: FDot6, b: FDot6) -> Fixed {
  if a == a as i16 as i32 {
    left_shift(a, 16) / b
  } else {
    ((i64::from(a) << 16) / i64::from(b)).clamp(MIN_S32.into(), MAX_S32.into()) as i32
  }
}

/// `SkFDot6ToFixed`.
pub(super) const fn fdot6_to_fixed(value: FDot6) -> Fixed {
  left_shift(value, 10)
}

/// `SkFixedToFDot6`.
pub(super) const fn fixed_to_fdot6(value: Fixed) -> FDot6 {
  value >> 10
}

/// `SkFDot6Round`.
pub(super) const fn fdot6_round(value: FDot6) -> i32 {
  (value + 32) >> 6
}

/// `SkIntToFixed`.
pub(super) const fn int_to_fixed(value: i32) -> Fixed {
  left_shift(value, 16)
}

/// `SkFixedFloorToInt`.
pub(super) const fn floor_to_int(value: Fixed) -> i32 {
  value >> 16
}

/// `SkFixedCeilToInt`.
pub(super) const fn ceil_to_int(value: Fixed) -> i32 {
  value.wrapping_add(FIXED_ONE - 1) >> 16
}

/// `SkFixedRoundToInt`.
pub(super) const fn round_to_int(value: Fixed) -> i32 {
  value.wrapping_add(FIXED_ONE >> 1) >> 16
}

/// `SkFixedFloorToFixed`.
pub(super) const fn floor_to_fixed(value: Fixed) -> Fixed {
  value & !(FIXED_ONE - 1)
}

/// `SkFixedCeilToFixed`.
pub(super) const fn ceil_to_fixed(value: Fixed) -> Fixed {
  floor_to_fixed(value.wrapping_add(FIXED_ONE - 1))
}

/// `SkAnalyticEdge::SnapY`.
const fn snap_y(y: Fixed) -> Fixed {
  y.wrapping_add(FIXED_ONE >> (ACCURACY + 1)) & !((FIXED_ONE >> ACCURACY) - 1)
}

/// `quick_inverse` in `SkAnalyticEdge.cpp`, whose table holds `(1 << 22) / x` truncated.
const fn quick_inverse(x: FDot6) -> Fixed {
  if x == 0 { 0 } else { (1 << 22) / x }
}

/// `quick_div` in `SkAnalyticEdge.cpp`.
fn quick_div(a: FDot6, b: FDot6) -> Fixed {
  if (8..INVERSE_TABLE_SIZE).contains(&b.abs()) && a.abs() < 1 << 12 {
    (a * quick_inverse(b)) >> 6
  } else {
    fdot6_div(a, b)
  }
}

/// `SkScalarToFDot6` of `value` scaled by `1 << shift`.
fn scalar_to_fdot6(value: f32, shift: u32) -> FDot6 {
  (value * (1 << (shift + 6)) as f32) as i32
}

/// `diff_to_shift` in `SkAnalyticEdge.cpp`, over its `cheap_distance`.
fn diff_to_shift(delta: Point<FDot6>, shift_aa: u32) -> i32 {
  let (dx, dy) = (delta.x.abs(), delta.y.abs());
  let distance = dx.max(dy) + (dx.min(dy) >> 1);
  let steps = (distance + (1 << (2 + shift_aa))) >> (3 + shift_aa);

  (32 - steps.leading_zeros() as i32) >> 1
}

/// `cubic_delta_from_line` in `SkAnalyticEdge.cpp`.
fn cubic_delta_from_line([a, b, c, d]: [FDot6; 4]) -> FDot6 {
  let one_third = ((a * 8 - b * 15 + 6 * c + d) * 19) >> 9;
  let two_third = ((a + 6 * b - c * 15 + d * 8) * 19) >> 9;

  one_third.abs().max(two_third.abs())
}

/// A line end in 26.6 at `shift` more bits than a pixel's.
pub(super) fn to_fdot6(point: Point<f32>, shift: u32) -> Point<FDot6> {
  point.map(|value| scalar_to_fdot6(value, shift))
}

fn zip<T: Copy, R>(a: Point<T>, b: Point<T>, f: impl Fn(T, T) -> R) -> Point<R> {
  Point::new(f(a.x, b.x), f(a.y, b.y))
}

/// The forward differences a curve edge steps along in lines. A quad is a cubic without a third
/// difference.
#[derive(Clone, Copy)]
pub(super) struct Curve {
  /// How many lines are left.
  pub(super) segments: u8,
  pub(super) step_shift: u8,
  pub(super) change_shift: u8,
  cubic: bool,
  pub(super) at: Point<Fixed>,
  pub(super) first: Point<Fixed>,
  pub(super) second: Point<Fixed>,
  third: Point<Fixed>,
  last: Point<Fixed>,
  /// Where the line before this one ended once snapped.
  snapped: Point<Fixed>,
}

impl Curve {
  /// `setQuadratic` and `setCubic` of three or four points monotonic in y: the curve running down
  /// and the winding of its direction. None where it crosses no row at `accuracy`.
  pub(super) fn new(points: &[Point<f32>], accuracy: u32) -> Option<(Self, i8)> {
    match *points {
      [p0, p1, p2] => Self::through([p0, p1, p2], accuracy),
      [p0, p1, p2, p3] => Self::through([p0, p1, p2, p3], accuracy),
      _ => None,
    }
  }

  #[inline(always)]
  fn through<const N: usize>(points: [Point<f32>; N], accuracy: u32) -> Option<(Self, i8)> {
    let mut points = points.map(|point| to_fdot6(point, accuracy));
    let mut winding = 1;

    if points[0].y > points[N - 1].y {
      points.reverse();
      winding = -1;
    }

    let (start, last) = (points[0], points[N - 1]);

    if fdot6_round(start.y) == fdot6_round(last.y) {
      return None;
    }

    let cubic = N == 4;
    let (shift, step_shift, difference): (i32, i32, [Point<Fixed>; 3]) = if let [p0, p1, p2, p3] =
      *points.as_slice()
    {
      let delta = Point::new(
        cubic_delta_from_line([p0.x, p1.x, p2.x, p3.x]),
        cubic_delta_from_line([p0.y, p1.y, p2.y, p3.y]),
      );
      let shift = (diff_to_shift(delta, 2) + 1).min(MAX_COEFF_SHIFT);
      // The coefficients carry a 3×, so the safest upshift is 6.
      let up_shift = (10 - shift).max(6) as u32;
      let coefficients = |p0: i32, p1: i32, p2: i32, p3: i32| {
        let b = left_shift(3 * (p1 - p0), up_shift);
        let c = left_shift(3 * (p0 - p1 - p1 + p2), up_shift);
        let d = left_shift(p3 + 3 * (p1 - p2) - p0, up_shift);
        let third = (3 * i64::from(d)) >> (shift - 1);

        [
          b.wrapping_add(c >> shift).wrapping_add(d >> (2 * shift)),
          (2 * i64::from(c) + third) as i32,
          third as i32,
        ]
      };
      let x = coefficients(p0.x, p1.x, p2.x, p3.x);
      let y = coefficients(p0.y, p1.y, p2.y, p3.y);

      (
        shift,
        (shift - 4).max(0),
        [0, 1, 2].map(|order| Point::new(x[order], y[order])),
      )
    } else {
      let (p0, p1, p2) = (start, points[1], last);
      let bend = zip(zip(p0, p2, |a, c| a + c), p1, |sum, b| sum - b - b);
      let shift = diff_to_shift(bend.map(|value| -value >> 2), accuracy).clamp(1, MAX_COEFF_SHIFT);
      // Half the coefficient, so that it fits, which one shift less makes up for.
      let half = bend.map(|value| left_shift(value, 9));

      (
        shift,
        shift - 1,
        [
          zip(zip(p1, p0, |b, a| fdot6_to_fixed(b - a)), half, |b, a| {
            b.wrapping_add(a >> shift)
          }),
          half.map(|value| value >> (shift - 1)),
          Point::new(0, 0),
        ],
      )
    };
    let [first, second, third] = difference.map(|point| point.map(|value| value >> accuracy));
    let [at, last] = [start, last].map(|point| point.map(|v| fdot6_to_fixed(v) >> accuracy));

    Some((
      Self {
        segments: 1 << shift,
        step_shift: step_shift as u8,
        change_shift: if cubic { shift as u8 } else { 0 },
        cubic,
        at,
        first,
        second,
        third,
        last,
        snapped: at,
      },
      winding,
    ))
  }

  /// Moves to the end of the next line, which is returned.
  #[inline]
  pub(super) fn step(&mut self) -> Point<Fixed> {
    let from = self.at;

    self.segments -= 1;
    self.at = self.last;
    if self.segments > 0 {
      self.at = zip(from, self.first, |at, d| {
        at.wrapping_add(d >> self.step_shift)
      });
      self.first = zip(self.first, self.second, |d, dd| {
        d.wrapping_add(dd >> self.change_shift)
      });
      self.second = zip(self.second, self.third, i32::wrapping_add);
    }
    // Finite fixed point does not always keep a cubic's y increasing.
    if self.cubic {
      self.at.y = self.at.y.max(from.y);
    }

    self.at
  }

  /// `updateQuadratic` and `updateCubic`: the next line with its slope, None where it does not
  /// leave the quarter row it starts on.
  #[inline]
  fn next_line(&mut self) -> Option<(Point<Fixed>, Point<Fixed>, Fixed)> {
    let (from, step) = (self.at, self.first);
    let to = self.step();
    // A quad's long and steep line ends on a whole row, and x follows it there.
    let steep = !self.cubic
      && self.segments > 0
      && (step.y >> self.step_shift).abs() >= FIXED_ONE * 2
      && i64::from(step.y.abs()) << 6 > i64::from(step.x.abs());
    let y = if steep {
      floor_to_fixed(to.y.wrapping_add(FIXED_ONE >> 1))
    } else {
      snap_y(to.y)
    };

    if self.cubic && self.last.y < y {
      self.segments = 0;
    }

    let y = y.min(self.last.y);
    let rise = fixed_to_fdot6(if steep { to.y } else { y } - self.snapped.y);

    if rise == 0 || y == self.snapped.y {
      return None;
    }

    let (start_x, slope) = if self.cubic {
      let run = fixed_to_fdot6(to.x.wrapping_sub(from.x));

      (from.x, fdot6_div(run, rise))
    } else {
      let run = fixed_to_fdot6(to.x.wrapping_sub(self.snapped.x));

      (self.snapped.x, quick_div(run, rise))
    };
    let x = if steep {
      to.x - fixed_mul(slope, to.y - y)
    } else {
      to.x
    };
    let start = Point::new(start_x, self.snapped.y);

    self.snapped = Point::new(x, y);

    Some((start, self.snapped, slope))
  }
}

/// `SkAnalyticEdge`, linked by index into the edge list of [`super::scan`].
#[derive(Clone, Copy)]
pub(super) struct Edge {
  pub(super) next: u32,
  pub(super) prev: u32,
  pub(super) x: Fixed,
  pub(super) dx: Fixed,
  pub(super) upper_x: Fixed,
  pub(super) y: Fixed,
  pub(super) upper_y: Fixed,
  pub(super) lower_y: Fixed,
  pub(super) dy: Fixed,
  pub(super) winding: i8,
  /// None for an edge that started as a line.
  pub(super) curve: Option<Curve>,
}

impl Edge {
  /// A head or tail sentinel of the edge list.
  pub(super) const fn sentinel(y: Fixed, x: Fixed) -> Self {
    Self {
      next: u32::MAX,
      prev: u32::MAX,
      x,
      dx: 0,
      upper_x: x,
      y: 0,
      upper_y: y,
      lower_y: y,
      dy: MAX_S32,
      winding: 1,
      curve: None,
    }
  }

  /// `SkAnalyticEdge::setLine`.
  pub(super) fn line(p0: Point<f32>, p1: Point<f32>) -> Option<Self> {
    let [start, end] = [p0, p1].map(|point| {
      let point = to_fdot6(point, ACCURACY).map(|value| fdot6_to_fixed(value) >> ACCURACY);

      Point::new(point.x, snap_y(point.y))
    });
    let rise = fixed_to_fdot6(end.y - start.y);

    if rise == 0 {
      return None;
    }

    let mut edge = Self::sentinel(0, 0);
    let slope = if rise > 0 {
      quick_div(fixed_to_fdot6(end.x - start.x), rise)
    } else {
      quick_div(fixed_to_fdot6(start.x - end.x), -rise)
    };

    edge.set_line(start, end, slope, slope.abs());

    Some(edge)
  }

  /// `SkAnalyticQuadraticEdge::setQuadratic` and `SkAnalyticCubicEdge::setCubic`.
  pub(super) fn curve(points: &[Point<f32>]) -> Option<Self> {
    let (mut curve, winding) = Curve::new(points, ACCURACY)?;

    curve.at.y = snap_y(curve.at.y);
    curve.last.y = snap_y(curve.last.y);
    curve.snapped = curve.at;

    let mut edge = Self {
      winding,
      curve: Some(curve),
      ..Self::sentinel(0, 0)
    };

    edge.update().then_some(edge)
  }

  /// `SkAnalyticEdge::updateLine`. `steepness` is the slope as `quick_inverse` takes it.
  #[inline]
  fn set_line(
    &mut self,
    mut start: Point<Fixed>,
    mut end: Point<Fixed>,
    slope: Fixed,
    steepness: i32,
  ) {
    if start.y > end.y {
      (start, end) = (end, start);
      self.winding = -self.winding;
    }

    let run = fixed_to_fdot6(end.x.wrapping_sub(start.x));
    let rise = fixed_to_fdot6(end.y - start.y);

    self.x = start.x;
    self.dx = slope;
    self.upper_x = start.x;
    self.y = start.y;
    self.upper_y = start.y;
    self.lower_y = end.y;
    self.dy = if run == 0 || slope == 0 {
      MAX_S32
    } else if steepness < INVERSE_TABLE_SIZE {
      quick_inverse(steepness)
    } else {
      quick_div(rise, run).abs()
    };
  }

  /// `SkAnalyticEdge::goY(SkFixed)`.
  pub(super) fn go_y(&mut self, y: Fixed) {
    if y == self.y.wrapping_add(FIXED_ONE) {
      self.x = self.x.wrapping_add(self.dx);
    } else if y != self.y {
      self.x = self
        .upper_x
        .wrapping_add(fixed_mul(self.dx, y.wrapping_sub(self.upper_y)));
    }
    self.y = y;
  }

  /// `SkAnalyticEdge::goY(SkFixed, int)`.
  pub(super) fn go_y_shift(&mut self, y: Fixed, y_shift: u32) {
    self.y = y;
    self.x = self.x.wrapping_add(self.dx >> y_shift);
  }

  /// Whether a curve has another line to step to.
  pub(super) fn can_step(&self) -> bool {
    self.curve.as_ref().is_some_and(|curve| curve.segments > 0)
  }

  /// `SkAnalyticEdge::update`: steps a curve edge to its next line, false once it ends.
  pub(super) fn update(&mut self) -> bool {
    while let Some(curve) = &mut self.curve
      && curve.segments > 0
    {
      if let Some((start, end, slope)) = curve.next_line() {
        self.set_line(start, end, slope, fixed_to_fdot6(slope).abs());
        return true;
      }
    }

    false
  }

  /// `keepContinuous`: the next line starts where the walk left this one.
  pub(super) fn keep_continuous(&mut self) {
    if let Some(curve) = &mut self.curve {
      curve.snapped = Point::new(self.x, self.y);
      if curve.cubic {
        curve.at.x = self.x;
      }
    }
  }

  /// `SkAnalyticEdgeBuilder::combineVertical`: merges this vertical line into the edge before it.
  /// None where they stay apart, or whether anything is left of `last`.
  pub(super) fn combine_vertical(&self, last: &mut Self) -> Option<bool> {
    let near = |a: Fixed, b: Fixed| (a - b).abs() < 0x100;

    if self.dx != 0 || last.curve.is_some() || last.dx != 0 || self.x != last.x {
      return None;
    }

    let (upper_y, lower_y, winding) = if self.winding == last.winding {
      if self.lower_y == last.upper_y {
        (self.upper_y, last.lower_y, last.winding)
      } else if near(self.upper_y, last.lower_y) {
        (last.upper_y, self.lower_y, last.winding)
      } else {
        return None;
      }
    } else if near(self.upper_y, last.upper_y) {
      if near(self.lower_y, last.lower_y) {
        return Some(false);
      } else if self.lower_y < last.lower_y {
        (self.lower_y, last.lower_y, last.winding)
      } else {
        (last.lower_y, self.lower_y, self.winding)
      }
    } else if near(self.lower_y, last.lower_y) {
      if self.upper_y > last.upper_y {
        (last.upper_y, self.upper_y, last.winding)
      } else {
        (self.upper_y, last.upper_y, self.winding)
      }
    } else {
      return None;
    };

    last.upper_y = upper_y;
    last.y = upper_y;
    last.lower_y = lower_y;
    last.winding = winding;

    Some(true)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn quick_inverse_matches_skia_table() {
    // Entries of `quick_inverse`'s table in `SkAnalyticEdge.cpp`, indexed by `x + 1024`.
    for (x, expected) in [
      (-1024, -4096),
      (-1009, -4156),
      (-1008, -4161),
      (-1, -4194304),
      (0, 0),
    ] {
      assert_eq!(quick_inverse(x), expected);
      assert_eq!(quick_inverse(-x), -expected);
    }
  }

  #[test]
  fn snap_y_rounds_to_quarter_pixels() {
    assert_eq!(snap_y(FIXED_ONE / 8 - 1), 0);
    assert_eq!(snap_y(FIXED_ONE / 8), FIXED_ONE / 4);
  }
}
