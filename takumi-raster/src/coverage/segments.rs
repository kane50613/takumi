//! A path as pieces monotonic in y and cut to a rect, which become edges: Skia's
//! `SkEdgeBuilder::build` (`src/core/SkEdgeBuilder.cpp`), `SkEdgeClipper`
//! (`src/core/SkEdgeClipper.cpp`) and `SkLineClipper::ClipLine` (`src/core/SkLineClipper.cpp`).
//! Parts left or right of the clip become vertical lines on its edge, so the winding of what stays
//! inside is unchanged.

use std::iter;

use takumi_core::{
  geometry::{Point, Rect},
  math::{NEARLY_ZERO, nearly_zero},
  path::{
    Path, PathVerb, chop_cubic_at, chop_quad_at, find_cubic_extrema, find_quad_extrema,
    find_unit_quad_roots,
  },
};

/// The rect a path is cut to, dropping what lies right of it when the fill allows.
#[derive(Clone, Copy)]
pub(super) struct Clip {
  pub(super) rect: Rect<f32>,
  pub(super) can_cull_to_the_right: bool,
}

/// Hands `out` the points of every line, quad and cubic of `path`, each monotonic in y and cut to
/// `clip`, closing each contour as `SkPathEdgeIter` does.
pub(super) fn segments(path: &Path, clip: Option<Clip>, out: &mut impl FnMut(&[Point<f32>])) {
  let mut points = path.points();
  let mut start = None;
  let mut last = Point::ZERO;

  for verb in path.verbs() {
    let count = match verb {
      PathVerb::Close => 0,
      PathVerb::Move | PathVerb::Line => 1,
      PathVerb::Quad => 2,
      PathVerb::Cubic => 3,
    };
    let (taken, rest) = points.split_at(count);

    points = rest;
    match *taken {
      [to] if *verb == PathVerb::Line => add([last, to], clip, out),
      [control, to] => add([last, control, to], clip, out),
      [first, second, to] => add([last, first, second, to], clip, out),
      _ => {
        if let Some(start) = start.replace(taken.first().copied().or(start).unwrap_or(last)) {
          add([last, start], clip, out);
        }
      }
    }
    last = taken.last().copied().or(start).unwrap_or(last);
  }
  if let Some(start) = start {
    add([last, start], clip, out);
  }
}

/// The pieces of one segment, cut to `clip` when it is given.
pub(super) fn add<S: Segment>(segment: S, clip: Option<Clip>, out: &mut impl FnMut(&[Point<f32>])) {
  let Some(clip) = clip else {
    for piece in segment.monotonic() {
      out(piece.as_ref());
    }
    return;
  };
  let Rect { top, bottom, .. } = clip.rect;
  let points = segment.as_ref();

  if points.iter().all(|point| point.y <= top) || points.iter().all(|point| point.y >= bottom) {
    return;
  }

  // `too_big_for_reliable_float_math`: such a curve is clipped as its chord.
  let limit = (1 << 22) as f32;

  if let [start, .., end] = *points
    && points.len() > 2
    && points
      .iter()
      .any(|point| point.x.abs() > limit || point.y.abs() > limit)
  {
    return clip.cut([start, end], out);
  }

  for piece in segment.monotonic() {
    for piece in piece.transposed().monotonic() {
      clip.cut(piece.transposed(), out);
    }
  }
}

impl Clip {
  /// `clipMonoQuad`, `clipMonoCubic` and `ClipLine` of a piece monotonic in x and y.
  fn cut<S: Segment>(self, mut piece: S, out: &mut impl FnMut(&[Point<f32>])) {
    let Rect {
      left,
      top,
      right,
      bottom,
    } = self.rect;
    let ends = |piece: &S| {
      let points = piece.as_ref();

      (points[0], points[points.len() - 1])
    };
    let (start, end) = ends(&piece);
    let mut reverse = start.y > end.y;

    if reverse {
      piece.as_mut().reverse();
    }

    let (start, end) = ends(&piece);

    if end.y <= top || start.y >= bottom {
      return;
    }
    piece = piece.between(top, bottom);

    let (start, end) = ends(&piece);

    if start.x > end.x {
      piece.as_mut().reverse();
      reverse = !reverse;
    }

    let (start, end) = ends(&piece);
    let vertical = |x: f32, y0: f32, y1: f32| {
      let (y0, y1) = if reverse { (y1, y0) } else { (y0, y1) };

      [Point::new(x, y0), Point::new(x, y1)]
    };

    if end.x <= left {
      return out(&vertical(left, start.y, end.y));
    }
    if start.x >= right {
      if !self.can_cull_to_the_right {
        out(&vertical(right, start.y, end.y));
      }
      return;
    }

    let mut before = None;
    let mut after = None;

    if start.x < left {
      piece = piece.transposed().split(left).1.transposed();
      before = Some(vertical(left, start.y, ends(&piece).0.y));
    }
    if end.x > right {
      piece = piece.transposed().split(right).0.transposed();
      after = Some(vertical(right, ends(&piece).1.y, end.y));
    }
    if reverse {
      piece.as_mut().reverse();
      // A line keeps its direction, by which vertical lines merge. A curve goes left to right.
      if piece.as_ref().len() == 2 {
        (before, after) = (after, before);
      }
    }
    if let Some(line) = before {
      out(&line);
    }
    out(piece.as_ref());
    if let Some(line) = after {
      out(&line);
    }
  }
}

/// A line, quad or cubic by its points.
pub(super) trait Segment: Copy + AsRef<[Point<f32>]> + AsMut<[Point<f32>]> {
  /// The pieces between the segment's extrema in y.
  fn monotonic(self) -> impl Iterator<Item = Self>;

  /// The two halves of a segment rising in y, split where it reaches `y`.
  fn split(self, y: f32) -> (Self, Self);

  /// The part of a segment rising in y that lies between `top` and `bottom`.
  fn between(mut self, top: f32, bottom: f32) -> Self {
    if self.as_ref()[0].y < top {
      self = self.split(top).1;
    }
    if self.as_ref().last().is_some_and(|end| end.y > bottom) {
      self = self.split(bottom).0;
    }

    self
  }

  /// The segment with x and y exchanged, which turns a rule for y into one for x.
  fn transposed(mut self) -> Self {
    for point in self.as_mut() {
      *point = Point::new(point.y, point.x);
    }

    self
  }
}

impl Segment for [Point<f32>; 2] {
  fn monotonic(self) -> impl Iterator<Item = Self> {
    iter::once(self)
  }

  /// `sect_clamp_with_vertical`.
  fn split(self, y: f32) -> (Self, Self) {
    let [start, end] = self;
    let middle = Point::new(
      crossing(self, y).clamp(start.x.min(end.x), start.x.max(end.x)),
      y,
    );

    ([start, middle], [middle, end])
  }

  /// Measures both cuts on the whole line.
  fn between(self, top: f32, bottom: f32) -> Self {
    let [start, end] = self;

    [
      if start.y < top {
        self.split(top).0[1]
      } else {
        start
      },
      if end.y > bottom {
        self.split(bottom).0[1]
      } else {
        end
      },
    ]
  }
}

/// `sect_with_horizontal`: the x where a line crosses `y`.
fn crossing([start, end]: [Point<f32>; 2], y: f32) -> f32 {
  if nearly_zero(end.y - start.y, NEARLY_ZERO) {
    return (start.x + end.x) * 0.5;
  }

  let (start, end) = (start.map(f64::from), end.map(f64::from));

  (start.x + (f64::from(y) - start.y) * (end.x - start.x) / (end.y - start.y)) as f32
}

/// Joins the halves of a split exactly at `y`, with no control point beyond it.
fn joined<const N: usize>(
  mut before: [Point<f32>; N],
  mut after: [Point<f32>; N],
  y: f32,
) -> ([Point<f32>; N], [Point<f32>; N]) {
  before[N - 1].y = y;
  before[N - 2].y = before[N - 2].y.min(y);
  after[0].y = y;
  after[1].y = after[1].y.max(y);

  (before, after)
}

impl Segment for [Point<f32>; 3] {
  /// `SkChopQuadAtYExtrema`.
  fn monotonic(self) -> impl Iterator<Item = Self> {
    let [p0, mut p1, p2] = self;
    let (a, b, c) = (p0.y, p1.y, p2.y);
    let mut rest = None;

    if a == b || (a - b < 0.0) != (b - c < 0.0) && b != c {
      if let Some(t) = find_quad_extrema(a, b, c) {
        let [_, p01, middle, p12, _] = chop_quad_at(self, t);

        rest = Some([middle, Point::new(p12.x, middle.y), p2]);

        return iter::once([p0, Point::new(p01.x, middle.y), middle]).chain(rest);
      }

      // The unit divide underflowed, so the control point is forced onto an end point.
      p1.y = if (a - b).abs() < (b - c).abs() { a } else { c };
    }

    iter::once([p0, p1, p2]).chain(rest)
  }

  /// `chopMonoQuadAt`. A quad without a root reaches `y` at its end but for rounding.
  fn split(self, y: f32) -> (Self, Self) {
    let [a, b, c] = self.map(|point| point.y);
    let t = find_unit_quad_roots(a - b - b + c, 2.0 * (b - a), a - y)
      .first()
      .copied()
      .unwrap_or(if y - a < c - y { 0.0 } else { 1.0 });
    let [p0, p01, middle, p12, p2] = chop_quad_at(self, t);

    joined([p0, p01, middle], [middle, p12, p2], y)
  }
}

impl Segment for [Point<f32>; 4] {
  /// `SkChopCubicAtYExtrema`.
  fn monotonic(self) -> impl Iterator<Item = Self> {
    let [a, b, c, d] = self.map(|point| point.y);
    let roots = find_cubic_extrema(a, b, c, d);
    let mut points = [self[3]; 10];

    points[..4].copy_from_slice(&self);
    match *roots {
      [] => {}
      [t] => points[..7].copy_from_slice(&chop_cubic_at(&self, t)),
      // `SkChopCubicAt(src, dst, t0, t1)`, which chops the original cubic at both roots.
      [t0, t1, ..] => {
        let [_, ab0, abc0, abcd0, bcd0, _, _] = chop_cubic_at(&self, t0);
        let [_, _, abc1, abcd1, bcd1, cd1, _] = chop_cubic_at(&self, t1);
        let (first, second) = (abc0.lerp(bcd0, t1), abc1.lerp(bcd1, t0));

        points[1..9].copy_from_slice(&[ab0, abc0, abcd0, first, second, abcd1, bcd1, cd1]);
      }
    }

    // `flatten_double_cubic_extrema` at each split point.
    for end in (1..=roots.len()).map(|split| 3 * split) {
      points[end - 1].y = points[end].y;
      points[end + 1].y = points[end].y;
    }

    (0..=roots.len()).map(move |piece| [0, 1, 2, 3].map(|index| points[3 * piece + index]))
  }

  /// Newton's method for where the cubic reaches `y`, kept between the ends, since it only rises.
  fn split(self, y: f32) -> (Self, Self) {
    let points = self.map(|point| point.map(f64::from));
    let [p0, p1, p2, p3] = points.map(|point| point.y);
    let y64 = f64::from(y);
    let (a, b, c) = (
      p3 - p0 + 3.0 * (p1 - p2),
      3.0 * (p0 - 2.0 * p1 + p2),
      3.0 * (p1 - p0),
    );
    let (mut low, mut high) = (0.0, 1.0);
    let mut t = 0.5;

    // Halving alone runs out of doubles after this many steps.
    for _ in 0..52 {
      let above = ((a * t + b) * t + c) * t + p0 - y64;

      if above < 0.0 {
        low = t;
      } else {
        high = t;
      }

      let mut next = t - above / ((3.0 * a * t + 2.0 * b) * t + c);

      if !(low..=high).contains(&next) {
        next = (low + high) * 0.5;
      }

      let step: f64 = next - t;

      t = next;
      if step.abs() <= f64::EPSILON {
        break;
      }
    }

    let mix =
      |a: Point<f64>, b: Point<f64>| Point::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t);
    let [ab, bc, cd] = [0, 1, 2].map(|index| mix(points[index], points[index + 1]));
    let (abc, bcd) = (mix(ab, bc), mix(bc, cd));
    let [ab, abc, middle, bcd, cd] =
      [ab, abc, mix(abc, bcd), bcd, cd].map(|point| point.map(|value| value as f32));

    joined([self[0], ab, abc, middle], [middle, bcd, cd, self[3]], y)
  }
}
