//! The outline a stroke of a path fills, after Skia's `src/core/SkStroke.cpp` and
//! `src/core/SkStrokerPriv.cpp`: each segment moved to both sides by half the width, with the gaps
//! between segments joined and the ends capped.

use crate::math::{NEARLY_ZERO, eq_f32, hash_f32, nearly_zero};
use std::{
  cmp::Ordering,
  f32::consts::SQRT_2,
  hash::{Hash, Hasher},
};

use super::{
  Path, PathBuilder, PathVerb, Point, RectContour, StrokeDash,
  conic::{CONIC_TOLERANCE, Conic, ConicSplit, ROOT_2_OVER_2, with_length},
  eval_cubic_derivative, eval_cubic_pos_at, eval_cubic_tangent, eval_quad_at, find_cubic_extrema,
  find_unit_quad_roots, outside,
};
use crate::{
  geometry::Rect,
  style::{LineCap, LineJoin},
};

/// The stroke of a path: its width, caps, joins, and miter limit.
#[derive(Clone, Debug)]
pub struct Stroke {
  /// The full width.
  pub width: f32,
  /// How far a miter join may reach, in widths.
  pub miter_limit: f32,
  /// How open ends end.
  pub line_cap: LineCap,
  /// How corners join.
  pub line_join: LineJoin,
  /// The dashes the path is cut into before it is stroked, Skia's dash path effect.
  pub dash: Option<StrokeDash>,
}

impl PartialEq for Stroke {
  fn eq(&self, other: &Self) -> bool {
    eq_f32(self.width, other.width)
      && eq_f32(self.miter_limit, other.miter_limit)
      && self.line_cap == other.line_cap
      && self.line_join == other.line_join
      && self.dash == other.dash
  }
}

impl Eq for Stroke {}

impl Hash for Stroke {
  fn hash<H: Hasher>(&self, state: &mut H) {
    hash_f32(self.width, state);
    hash_f32(self.miter_limit, state);
    self.line_cap.hash(state);
    self.line_join.hash(state);
    self.dash.hash(state);
  }
}

impl Default for Stroke {
  fn default() -> Self {
    Self {
      width: 1.0,
      miter_limit: 4.0,
      line_cap: LineCap::Butt,
      line_join: LineJoin::Miter,
      dash: None,
    }
  }
}

impl Stroke {
  /// `SkStrokeRec::GetInflationRadius` in Skia's `src/core/SkStrokeRec.cpp`: how far from the path
  /// the stroke draws at most.
  fn reach(&self) -> f32 {
    let mut multiplier = 1.0_f32;

    if self.line_join == LineJoin::Miter {
      multiplier = multiplier.max(self.miter_limit);
    }
    if self.line_cap == LineCap::Square {
      multiplier = multiplier.max(SQRT_2);
    }

    self.width / 2.0 * multiplier
  }
}

impl RectContour {
  /// The corners in the order the contour turns, from the top left.
  fn corners(self) -> [Point<f32>; 4] {
    let rect = self.rect;
    let mut corners = [
      Point::new(rect.left, rect.top),
      Point::new(rect.right, rect.top),
      Point::new(rect.right, rect.bottom),
      Point::new(rect.left, rect.bottom),
    ];

    if !self.clockwise {
      corners[1..].reverse();
    }
    corners
  }

  /// `SkStroke::strokeRect`: the rect grown by half the width with its corners joined, and the rect
  /// shrunk by it turning the other way where the stroke leaves a hole.
  fn stroke(self, stroke: &Stroke, split: ConicSplit) -> Option<Path> {
    let radius = stroke.width / 2.0;
    let grown = |by: f32, clockwise: bool| {
      Self {
        rect: self.rect.outset(by, by),
        clockwise,
        ..self
      }
      .corners()
    };
    let outer = grown(radius, self.clockwise);
    let near = self.corners();
    // Where the join of a corner begins and ends, beside the corner of the rect itself.
    let ends = |index: usize| {
      let (corner, near) = (outer[index % 4], near[index % 4]);
      let mut ends = [Point::new(corner.x, near.y), Point::new(near.x, corner.y)];

      if index.is_multiple_of(2) != self.clockwise {
        ends.reverse();
      }
      ends
    };
    let mut builder = PathBuilder::new();

    match stroke.line_join {
      LineJoin::Miter if stroke.miter_limit >= SQRT_2 => builder.push_polygon(&outer),
      LineJoin::Round => {
        let first = if self.clockwise { 3 } else { 0 };
        let start = ends(first)[1];

        builder.move_to(start.x, start.y);
        for index in first + 1..first + 5 {
          let ([from, to], corner) = (ends(index), outer[index % 4]);

          builder.line_to(from.x, from.y);
          builder.conic_to(corner.x, corner.y, to.x, to.y, ROOT_2_OVER_2, split);
        }
        builder.close();
      }
      LineJoin::Miter | LineJoin::Bevel => {
        builder.push_polygon([0, 1, 2, 3].map(ends).as_flattened());
      }
    }
    if stroke.width < self.rect.width().min(self.rect.height()) {
      builder.push_polygon(&grown(-radius, !self.clockwise));
    }
    builder.finish()
  }
}

impl Path {
  /// `SkStroke::strokePath`: the outline `stroke` draws around the path, approximated to
  /// `resolution_scale`. None where the stroke has no width or draws nothing.
  ///
  /// `cull` is the part of the path's space that shows, `skpathutils::FillPathWithPaint`'s
  /// `cullRect`. Only dashing reads it, as in Skia: dashes that draw nothing there are left out.
  pub fn stroke(
    &self,
    stroke: &Stroke,
    resolution_scale: f32,
    cull: Option<Rect<f32>>,
  ) -> Option<Path> {
    if let Some(dashed) = stroke
      .dash
      .as_ref()
      .and_then(|dash| self.dashes(dash, resolution_scale))
    {
      return dashed?.stroke_outline(stroke, resolution_scale, cull);
    }

    self.stroke_outline(stroke, resolution_scale, None)
  }

  /// [`Self::stroke`] without the dashes.
  fn stroke_outline(
    &self,
    stroke: &Stroke,
    resolution_scale: f32,
    cull: Option<Rect<f32>>,
  ) -> Option<Path> {
    let radius = stroke.width / 2.0;

    // Also refuses a NaN width.
    if radius.partial_cmp(&0.0) != Some(Ordering::Greater) {
      return None;
    }

    let conic_split = ConicSplit {
      tolerance: CONIC_TOLERANCE / resolution_scale,
      cull,
    };

    if let Some(contour) = self.rect_contour().filter(|contour| contour.closed) {
      return contour.stroke(stroke, conic_split);
    }

    let resolution = CONIC_TOLERANCE / resolution_scale;
    let mut stroker = Stroker {
      radius,
      resolution,
      tolerance: resolution,
      conic_split,
      cap: stroke.line_cap,
      join: stroke.line_join,
      miter_limit: stroke.miter_limit,
      start: None,
      last: Ray::default(),
      is_line: false,
      outer: PathBuilder::new(),
      inner: PathBuilder::new(),
      cusps: PathBuilder::new(),
      depth: 0,
    };

    stroker.outer.points.reserve(self.points.len() * 3);
    stroker.inner.points.reserve(self.points.len());

    let reach = stroke.reach();
    let cull = cull.map(|cull| cull.outset(reach, reach));
    let mut points = &self.points[..];

    for verbs in self.verbs.chunk_by(|_, &verb| verb != PathVerb::Move) {
      let count = verbs.iter().map(|verb| verb.point_count()).sum();
      let (contour, rest) = points.split_at(count);

      points = rest;
      if !cull.is_some_and(|cull| outside(contour, cull)) {
        stroker.contour(verbs, contour);
      }
    }
    stroker.outer.finish()
  }
}

/// A point of an outline or the segment it follows, and the way it heads or faces there.
#[derive(Clone, Copy, Default)]
struct Ray {
  point: Point<f32>,
  direction: Point<f32>,
}

/// How often a piece of a curve is cut in half, one of the `kRecursiveLimits`.
const HALVINGS: u32 = 16;

/// How far off, as a part of its size, a coordinate of the outline can be.
const FLOAT_ERROR: f32 = 4.0 * f32::EPSILON;

/// The unit vector to the left of `direction`, or one to the right of the plane for no direction.
fn normal(direction: Point<f32>) -> Point<f32> {
  with_length(direction.y, -direction.x, 1.0).unwrap_or(Point::new(1.0, 0.0))
}

/// `SkPathStroker`: the outline so far.
struct Stroker {
  radius: f32,
  /// A quarter of a device pixel, how far off the outline may be, and the same for the curve at hand.
  resolution: f32,
  tolerance: f32,
  conic_split: ConicSplit,
  cap: LineCap,
  join: LineJoin,
  miter_limit: f32,
  /// Where the contour starts and the normal there, once it has a segment.
  start: Option<Ray>,
  /// Where the segment before ends, and the normal there.
  last: Ray,
  /// Whether that segment is a line.
  is_line: bool,
  outer: PathBuilder,
  inner: PathBuilder,
  /// A circle for each point where a curve turns back on itself.
  cusps: PathBuilder,
  depth: u32,
}

impl Stroker {
  /// Strokes one contour of a path.
  fn contour(&mut self, verbs: &[PathVerb], mut points: &[Point<f32>]) {
    let first = points[0];

    self.last.point = first;
    for verb in verbs {
      let (taken, rest) = points.split_at(verb.point_count());
      let from = self.last.point;

      match *taken {
        [] => self.line_to(first),
        [to] => self.line_to(to),
        // The same curve as a cubic, whose control points are closer to the line between its ends.
        [control, to] => {
          let cubic = [
            from,
            control.lerp(from, 1.0 / 3.0),
            control.lerp(to, 1.0 / 3.0),
            to,
          ];

          self.curve_to(&cubic, 0.000_005 * 4.0 / 9.0);
        }
        [first, second, to, ..] => self.curve_to(&[from, first, second, to], 0.000_01),
      }
      points = rest;
    }

    // Square and round caps draw even a contour of no length, upright.
    if self.start.is_none() && verbs.len() > 1 && self.cap != LineCap::Butt {
      self.leave(Point::new(1.0, 0.0), true);
      self.lines_to(first);
      self.finish(false);
    } else {
      self.finish(verbs.last() == Some(&PathVerb::Close));
    }
  }

  /// Starts a segment at the last point, which it leaves with `normal`.
  fn leave(&mut self, normal: Point<f32>, is_line: bool) {
    if self.start.is_some() {
      self.join_to(normal, is_line);
    } else {
      let point = self.last.point;
      let [outer, inner] = self.sides(point, normal);

      self.start = Some(Ray {
        point,
        direction: normal,
      });
      self.outer.move_to(outer.x, outer.y);
      self.inner.move_to(inner.x, inner.y);
    }
    self.last.direction = normal;
    self.is_line = is_line;
  }

  /// The points of the outer and the inner side beside `point`.
  fn sides(&self, point: Point<f32>, normal: Point<f32>) -> [Point<f32>; 2] {
    let across = normal.scale(self.radius);

    [point + across, point - across]
  }

  /// Draws both sides of a line to `point`.
  fn lines_to(&mut self, point: Point<f32>) {
    let [outer, inner] = self.sides(point, self.last.direction);

    self.outer.line_to(outer.x, outer.y);
    self.inner.line_to(inner.x, inner.y);
    self.last.point = point;
  }

  fn line_to(&mut self, point: Point<f32>) {
    let line = point - self.last.point;
    let tolerance = NEARLY_ZERO * self.resolution;

    if !nearly_zero(line.x, tolerance) || !nearly_zero(line.y, tolerance) {
      self.leave(normal(line), true);
      self.lines_to(point);
    }
  }

  /// Strokes a cubic. One within `line_tolerance` of a line, as a part of its length squared, is
  /// drawn as lines that turn where it turns back.
  fn curve_to(&mut self, cubic: &[Point<f32>; 4], line_tolerance: f32) {
    let [from, first, second, to] = *cubic;

    if let Some(line) = line_through(cubic, line_tolerance) {
      let [a, b, c, d] = cubic.map(|point| line.dot(point - from));
      let turns = find_cubic_extrema(a, b, c, d);
      let join = self.join;

      for point in turns
        .iter()
        .map(|&t| eval_cubic_pos_at(cubic, t))
        .chain([to])
      {
        self.line_to(point);
        self.join = LineJoin::Round;
      }
      self.join = join;
      return;
    }

    // Skia asks for a quarter of a device pixel however far out a curve runs, and halves it to its
    // limit where floats are coarser than that.
    let extent = cubic.iter().fold(0.0_f32, |extent, point| {
      extent.max(point.x.abs()).max(point.y.abs())
    });

    self.tolerance = self.resolution.max((extent + self.radius) * FLOAT_ERROR);
    self.leave(normal(direction_at(cubic, 0.0)), false);

    // `SkFindCubicInflections`. A cubic with a cusp has one there, the only root it has.
    let a = first - from;
    let b = second - first.scale(2.0) + from;
    let c = to + (first - second).scale(3.0) - from;
    let (squared, linear) = (b.cross(c), a.cross(c));
    let inflections = find_unit_quad_roots(squared, linear, a.cross(b));

    for is_outer in [true, false] {
      let mut start_t = 0.0;
      let mut start = self.offset(cubic, start_t, is_outer);

      for end_t in inflections.iter().copied().chain([1.0]) {
        let end = self.offset(cubic, end_t, is_outer);

        self.depth = 0;
        self.fit(cubic, is_outer, [start_t, end_t], [start, end]);
        (start_t, start) = (end_t, end);
      }
    }

    let cusp = -linear / (2.0 * squared);
    let size =
      a.length_squared() + (second - first).length_squared() + (to - second).length_squared();

    if 0.0 < cusp
      && cusp < 1.0
      && second != to
      && eval_cubic_derivative(cubic, cusp).length_squared() < size * 1e-8
    {
      let center = eval_cubic_pos_at(cubic, cusp);

      self
        .cusps
        .push_circle(center, self.radius, self.conic_split);
    }

    self.last = Ray {
      point: to,
      direction: normal(direction_at(cubic, 1.0)),
    };
  }

  /// The point of one side beside the curve's at `t`, and the way the curve heads there.
  fn offset(&self, cubic: &[Point<f32>; 4], t: f32, is_outer: bool) -> Ray {
    let direction = direction_at(cubic, t);
    let [outer, inner] = self.sides(eval_cubic_pos_at(cubic, t), normal(direction));

    Ray {
      point: if is_outer { outer } else { inner },
      direction,
    }
  }

  /// `cubicStroke`: draws one side of the curve between the parameters `span`, with `ends` there, as
  /// a line or a quad where one is close enough, or in two halves.
  fn fit(&mut self, cubic: &[Point<f32>; 4], is_outer: bool, span: [f32; 2], ends: [Ray; 2]) {
    let [start, end] = ends.map(|end| end.point);

    if !end.is_finite() {
      return;
    }

    let middle_t = (span[0] + span[1]) * 0.5;
    let middle = self.offset(cubic, middle_t, is_outer);
    let control = meeting(ends).filter(|&control| {
      self.is_close(
        &[start, control, end],
        middle.point,
        eval_cubic_pos_at(cubic, middle_t),
      )
    });
    let limit = self.tolerance * self.tolerance;
    let is_flat = control.is_none()
      && distance_to_line(middle.point, start, end - start) < limit
      && ((start - end).length_squared() <= limit
        || distance_to_line(start, end, ends[1].direction) <= limit
          && distance_to_line(end, start, ends[0].direction) <= limit);
    let can_halve = control.is_none() && !is_flat && span[0] < middle_t && middle_t < span[1];

    // Skia leaves the depth raised, so a span beside this one that needs a split is a line too.
    self.depth += u32::from(can_halve);
    if can_halve && self.depth <= HALVINGS {
      self.fit(cubic, is_outer, [span[0], middle_t], [ends[0], middle]);
      self.fit(cubic, is_outer, [middle_t, span[1]], [middle, ends[1]]);
      self.depth -= 1;
      return;
    }

    let side = if is_outer {
      &mut self.outer
    } else {
      &mut self.inner
    };

    match control {
      Some(control) => side.quad_to(control.x, control.y, end.x, end.y),
      None => side.line_to(end.x, end.y),
    }
  }

  /// `strokeCloseEnough`: whether `quad` passes `on`, which lies across from `center` of the curve,
  /// within the tolerance near its middle, and does not turn sharply.
  fn is_close(&self, quad: &[Point<f32>; 3], on: Point<f32>, center: Point<f32>) -> bool {
    let is_near = |t: f32| {
      let limit = self.tolerance * (1.0 - (t - 0.5).abs() * 2.0);

      (eval_quad_at(quad, t) - on).length_squared() <= limit * limit
    };
    let [a, b, c] = quad.map(|point| (center - on).cross(point - on));

    (quad[1] - quad[0]).dot(quad[1] - quad[2]) <= 0.0
      && (is_near(0.5)
        || matches!(*find_unit_quad_roots(a - 2.0 * b + c, 2.0 * (b - a), a), [t] if is_near(t)))
  }

  /// Ends the contour, back at its start where `is_closed`.
  fn finish(&mut self, is_closed: bool) {
    let Some(Ray { point, direction }) = self.start else {
      return;
    };

    if is_closed {
      self.join_to(direction, true);
      self.outer.close();
      if let Some(last) = self.inner.last_point() {
        self.outer.move_to(last.x, last.y);
      }
      self.outer.push_reversed(&self.inner);
    } else {
      self.cap_to(self.last.point, self.last.direction);
      self.outer.push_reversed(&self.inner);
      self.cap_to(point, direction.negate());
    }
    self.outer.close();
    self.outer.push_builder(&self.cusps);
    self.cusps.clear();
    self.inner.clear();
    self.start = None;
  }

  /// `SkStrokerPriv`'s cappers: goes round the end at `pivot`, from the side of `normal`.
  fn cap_to(&mut self, pivot: Point<f32>, normal: Point<f32>) {
    let across = normal.scale(self.radius);
    // `SkPointPriv::RotateCW`.
    let out = Point::new(-across.y, across.x);
    let [near, end, far, stop] =
      [across + out, out, out - across, across.negate()].map(|by| pivot + by);
    let split = self.conic_split;

    match self.cap {
      LineCap::Butt => {}
      LineCap::Round => {
        for (corner, to) in [(near, end), (far, stop)] {
          self
            .outer
            .conic_to(corner.x, corner.y, to.x, to.y, ROOT_2_OVER_2, split);
        }
        return;
      }
      LineCap::Square => {
        // As in Skia, the last segment of the contour decides for both ends.
        self.outer.extend_to(near, self.is_line);
        self.outer.line_to(far.x, far.y);
      }
    }
    self.outer.line_to(stop.x, stop.y);
  }

  /// `SkStrokerPriv`'s joiners: joins the segment before the last point to one that leaves it with
  /// the normal `after`, a line where `is_line`.
  fn join_to(&mut self, mut after: Point<f32>, is_line: bool) {
    let Ray {
      point: pivot,
      direction: mut before,
    } = self.last;
    let dot = before.dot(after);

    if nearly_zero(1.0 - dot, NEARLY_ZERO) && self.join != LineJoin::Bevel {
      return;
    }

    let is_left = before.cross(after) <= 0.0;
    let (outer, inner) = if is_left {
      (before, after) = (before.negate(), after.negate());
      (&mut self.inner, &mut self.outer)
    } else {
      (&mut self.outer, &mut self.inner)
    };
    let across = after.scale(self.radius);
    let end = pivot + across;
    // The sine of half the angle between the segments, squared, is half of this.
    let opening = 1.0 + dot;

    match self.join {
      LineJoin::Round => {
        for conic in Conic::unit_arc(before, after, is_left, self.radius, pivot) {
          let [_, corner, to] = conic.points;

          outer.conic_to(
            corner.x,
            corner.y,
            to.x,
            to.y,
            conic.weight,
            self.conic_split,
          );
        }
      }
      LineJoin::Miter
        if !nearly_zero(opening, NEARLY_ZERO)
          && (opening / 2.0).sqrt() * self.miter_limit >= 1.0 =>
      {
        outer.extend_to(
          pivot + (before + after).scale(self.radius / opening),
          self.is_line,
        );
        if !is_line {
          outer.line_to(end.x, end.y);
        }
      }
      LineJoin::Miter | LineJoin::Bevel => outer.line_to(end.x, end.y),
    }

    // `HandleInnerJoin`: goes through the pivot, so a radius wider than the segments does not show
    // a diagonal across the inner side.
    let end = pivot - across;

    inner.line_to(pivot.x, pivot.y);
    inner.line_to(end.x, end.y);
  }
}

impl PathVerb {
  /// How many points it consumes.
  fn point_count(self) -> usize {
    match self {
      Self::Close => 0,
      Self::Move | Self::Line => 1,
      Self::Quad => 2,
      Self::Cubic => 3,
    }
  }
}

impl PathBuilder {
  /// Moves the end of a line drawn last to `point`, which lies ahead of it, or draws a line there.
  fn extend_to(&mut self, point: Point<f32>, is_line: bool) {
    match self.points.last_mut() {
      Some(last) if is_line => *last = point,
      _ => self.line_to(point.x, point.y),
    }
  }

  /// `SkPathBuilder::addPolygon`, closed.
  fn push_polygon(&mut self, points: &[Point<f32>]) {
    self.move_to(points[0].x, points[0].y);
    for point in &points[1..] {
      self.line_to(point.x, point.y);
    }
    self.close();
  }

  /// `SkPathBuilder::addCircle`: a clockwise circle of four conics from its right.
  fn push_circle(&mut self, center: Point<f32>, radius: f32, split: ConicSplit) {
    let mut out = Point::new(radius, 0.0);

    self.move_to(center.x + out.x, center.y);
    for _ in 0..4 {
      let next = Point::new(-out.y, out.x);
      let (corner, to) = (center + out + next, center + next);

      self.conic_to(corner.x, corner.y, to.x, to.y, ROOT_2_OVER_2, split);
      out = next;
    }
    self.close();
  }
}

/// The way `cubic` heads at `t`. Where it stands still that is the way it came.
fn direction_at(cubic: &[Point<f32>; 4], t: f32) -> Point<f32> {
  let [from, first, second, to] = *cubic;
  let bend = (first - from - (second - first)).lerp(second - first - (to - second), t);

  [eval_cubic_tangent(cubic, t), bend]
    .into_iter()
    .find(|&direction| direction != Point::ZERO)
    .unwrap_or(to - from)
}

/// `intersectRay`: where the tangents at both ends meet, after the one and before the other.
fn meeting([start, end]: [Ray; 2]) -> Option<Point<f32>> {
  let between = start.point - end.point;
  let turn = start.direction.cross(end.direction);
  let along = end.direction.cross(between);
  let is_ahead = (along >= 0.0) != (start.direction.cross(between) >= 0.0);

  (is_ahead && turn != 0.0 && turn.is_finite())
    .then(|| start.point + start.direction.scale(along / turn))
}

/// The squared distance of `point` from the line that leaves `start` for `line`, or from `start`
/// where it lies beside neither.
fn distance_to_line(point: Point<f32>, start: Point<f32>, line: Point<f32>) -> f32 {
  let t = line.dot(point - start) / line.dot(line);
  let nearest = if (0.0..=1.0).contains(&t) {
    line.scale(t)
  } else {
    Point::ZERO
  };

  (start + nearest - point).length_squared()
}

/// `cubic_in_line`: the line between the two points farthest apart, if every other lies within
/// `tolerance` of it, as a part of its length squared.
fn line_through(points: &[Point<f32>; 4], tolerance: f32) -> Option<Point<f32>> {
  let mut farthest = -1.0;
  let mut ends = [0; 2];

  for start in 0..3 {
    for end in start + 1..4 {
      let line = points[end] - points[start];
      let distance = line.x.abs().max(line.y.abs());

      if farthest < distance {
        (farthest, ends) = (distance, [start, end]);
      }
    }
  }

  let [start, end] = ends.map(|index| points[index]);

  points
    .iter()
    .all(|&point| {
      point == start
        || point == end
        || distance_to_line(point, start, end - start) <= farthest * farthest * tolerance
    })
    .then_some(end - start)
}
