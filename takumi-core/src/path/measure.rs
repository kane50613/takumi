//! `SkContourMeasure` and `SkContourMeasureIter` in Skia's `src/core/SkContourMeasure.cpp`: a path's
//! contours measured into segments, which dashing cuts and motion paths sample.

use std::cmp::Ordering;

use crate::style::lerp;

use super::{
  Path, PathBuilder, PathVerb, Point, chop_cubic_at, chop_quad_at, conic::with_length,
  eval_cubic_pos_at, eval_cubic_tangent, eval_quad_at, eval_quad_tangent,
};

/// `kMaxTValue`: a curve parameter in 30-bit fixed point.
const MAX_T_VALUE: u32 = 0x3FFF_FFFF;

/// `CHEAP_DIST_LIMIT`.
const CHEAP_DIST_LIMIT: f32 = 0.5;

/// `kMaxRecursionDepth`.
const MAX_RECURSION_DEPTH: u32 = 8;

/// Skia's `SkPathMeasure`: a path's contours measured once, so it can be sampled many times.
pub(crate) struct PathMeasure {
  contours: Vec<ContourMeasure>,
  /// How far along the path each contour ends.
  ends: Vec<f32>,
  start: Point<f32>,
}

impl PathMeasure {
  /// `path` measured contour by contour.
  pub(crate) fn new(path: &Path) -> Self {
    let mut measures = ContourMeasures::new(path, 1.0);
    let mut contours = Vec::new();
    let mut ends = Vec::new();
    let mut length = 0.0;

    while let Some(contour) = measures.next() {
      length += contour.length;
      ends.push(length);
      contours.push(contour);
    }

    Self {
      contours,
      ends,
      start: path.points().first().copied().unwrap_or_default(),
    }
  }

  /// Blink's `Path::length`: the lengths of the contours summed.
  pub(crate) fn length(&self) -> f32 {
    self.ends.last().copied().unwrap_or(0.0)
  }

  /// Blink's `Path::PointAndNormalAtLength`: the point `distance` along the path and the direction
  /// there in degrees, or the first point and no angle where no contour reaches it.
  pub(crate) fn point_and_tangent_at_length(&self, distance: f32) -> (Point<f32>, f32) {
    let distance = if distance.is_finite() { distance } else { 0.0 };
    let first = self.ends.partition_point(|&end| end < distance);

    for (index, contour) in self.contours.iter().enumerate().skip(first) {
      let start = index
        .checked_sub(1)
        .map_or(0.0, |previous| self.ends[previous]);

      if let Some((point, tangent)) = contour.position_and_tangent(distance - start) {
        return (point, tangent.y.atan2(tangent.x).to_degrees());
      }
    }

    (self.start, 0.0)
  }
}

#[derive(Copy, Clone, PartialEq)]
enum SegmentType {
  Line,
  Quad,
  Cubic,
}

impl Path {
  /// How long the contours are together, measured finely enough to space dashes by.
  pub(crate) fn length(&self) -> f32 {
    const RESOLUTION: f32 = 16.0;

    let mut measures = ContourMeasures::new(self, RESOLUTION);
    let mut length = 0.0;

    while let Some(contour) = measures.next() {
      length += contour.length;
    }
    length
  }
}

/// `SkContourMeasure::Segment`: where a piece of the contour ends along it.
#[derive(Copy, Clone)]
struct Segment {
  distance: f32,
  point_index: usize,
  t_value: u32,
  kind: SegmentType,
}

impl Segment {
  fn scalar_t(&self) -> f32 {
    self.t_value as f32 * (1.0 / MAX_T_VALUE as f32)
  }
}

/// `SkContourMeasure`: one contour measured into segments.
pub(super) struct ContourMeasure {
  segments: Vec<Segment>,
  points: Vec<Point<f32>>,
  pub(super) length: f32,
  pub(super) closed: bool,
}

/// `SkContourMeasureIter`: the contours of a path, measured one at a time.
pub(super) struct ContourMeasures<'a> {
  path: &'a Path,
  verb: usize,
  point: usize,
  tolerance: f32,
}

/// `tspan_big_enough`.
fn tspan_big_enough(span: u32) -> bool {
  span >> 10 != 0
}

fn quad_too_curvy(points: &[Point<f32>; 3], tolerance: f32) -> bool {
  let dx = (points[1].x / 2.0) - (((points[0].x + points[2].x) / 2.0) / 2.0);
  let dy = (points[1].y / 2.0) - (((points[0].y + points[2].y) / 2.0) / 2.0);

  dx.abs().max(dy.abs()) > tolerance
}

fn cheap_dist_exceeds_limit(point: Point<f32>, x: f32, y: f32, tolerance: f32) -> bool {
  (x - point.x).abs().max((y - point.y).abs()) > tolerance
}

fn cubic_too_curvy(points: &[Point<f32>; 4], tolerance: f32) -> bool {
  let at = |t: f32| {
    (
      lerp(points[0].x, points[3].x, t),
      lerp(points[0].y, points[3].y, t),
    )
  };
  let (x1, y1) = at(1.0 / 3.0);
  let (x2, y2) = at(2.0 / 3.0);

  cheap_dist_exceeds_limit(points[1], x1, y1, tolerance)
    || cheap_dist_exceeds_limit(points[2], x2, y2, tolerance)
}

impl<'a> ContourMeasures<'a> {
  pub(super) fn new(path: &'a Path, resolution_scale: f32) -> Self {
    Self {
      path,
      verb: 0,
      point: 0,
      tolerance: CHEAP_DIST_LIMIT * (1.0 / resolution_scale),
    }
  }

  pub(super) fn next(&mut self) -> Option<ContourMeasure> {
    while self.verb < self.path.verbs().len() {
      if let Some(contour) = self.build_segments() {
        return Some(contour);
      }
    }

    None
  }

  /// `buildSegments`: measures the next contour, none where it has no length.
  fn build_segments(&mut self) -> Option<ContourMeasure> {
    let mut contour = ContourMeasure {
      segments: Vec::new(),
      points: Vec::new(),
      length: 0.0,
      closed: false,
    };
    let mut point_index: isize = -1;
    let mut distance = 0.0_f32;
    let mut seen_move = false;
    let verbs = self.path.verbs();
    let points = self.path.points();
    let mut last = Point::ZERO;

    while self.verb < verbs.len() {
      let verb = verbs[self.verb];

      if seen_move && verb == PathVerb::Move {
        break;
      }

      let index = point_index.max(0) as usize;

      match verb {
        PathVerb::Move => {
          last = points[self.point];
          self.point += 1;
          point_index += 1;
          contour.points.push(last);
          seen_move = true;
        }
        PathVerb::Line => {
          let to = points[self.point];
          let previous = distance;

          self.point += 1;
          distance = contour.line_segment(last, to, distance, index);

          if distance > previous {
            contour.points.push(to);
            point_index += 1;
          }

          last = to;
        }
        PathVerb::Quad => {
          let quad = [last, points[self.point], points[self.point + 1]];
          let previous = distance;

          self.point += 2;
          distance =
            contour.quad_segments(&quad, distance, 0, MAX_T_VALUE, index, 0, self.tolerance);

          if distance > previous {
            contour.points.extend_from_slice(&quad[1..]);
            point_index += 2;
          }

          last = quad[2];
        }
        PathVerb::Cubic => {
          let cubic = [
            last,
            points[self.point],
            points[self.point + 1],
            points[self.point + 2],
          ];
          let previous = distance;

          self.point += 3;
          distance =
            contour.cubic_segments(&cubic, distance, 0, MAX_T_VALUE, index, 0, self.tolerance);

          if distance > previous {
            contour.points.extend_from_slice(&cubic[1..]);
            point_index += 3;
          }

          last = cubic[3];
        }
        PathVerb::Close => contour.closed = true,
      }

      self.verb += 1;
    }

    if !distance.is_finite() || contour.segments.is_empty() {
      return None;
    }

    if contour.closed {
      let index = point_index.max(0) as usize;
      let previous = distance;
      let first = contour.points[0];

      distance = contour.line_segment(contour.points[index], first, distance, index);

      if distance > previous {
        contour.points.push(first);
      }
    }

    contour.length = distance;
    Some(contour)
  }
}

impl ContourMeasure {
  fn push(&mut self, distance: f32, point_index: usize, kind: SegmentType, t_value: u32) {
    self.segments.push(Segment {
      distance,
      point_index,
      t_value,
      kind,
    });
  }

  /// `compute_line_seg`.
  fn line_segment(
    &mut self,
    from: Point<f32>,
    to: Point<f32>,
    distance: f32,
    point_index: usize,
  ) -> f32 {
    let next = distance + from.distance(to);

    if next > distance {
      self.push(next, point_index, SegmentType::Line, MAX_T_VALUE);
    }

    next
  }

  /// `compute_quad_segs`.
  #[allow(clippy::too_many_arguments)]
  fn quad_segments(
    &mut self,
    quad: &[Point<f32>; 3],
    distance: f32,
    min_t: u32,
    max_t: u32,
    point_index: usize,
    depth: u32,
    tolerance: f32,
  ) -> f32 {
    if depth < MAX_RECURSION_DEPTH
      && tspan_big_enough(max_t - min_t)
      && quad_too_curvy(quad, tolerance)
    {
      let halves = chop_quad_at(*quad, 0.5);
      let half_t = (min_t + max_t) >> 1;
      let first = [halves[0], halves[1], halves[2]];
      let second = [halves[2], halves[3], halves[4]];
      let distance = self.quad_segments(
        &first,
        distance,
        min_t,
        half_t,
        point_index,
        depth + 1,
        tolerance,
      );

      return self.quad_segments(
        &second,
        distance,
        half_t,
        max_t,
        point_index,
        depth + 1,
        tolerance,
      );
    }

    let next = distance + quad[0].distance(quad[2]);

    if next > distance {
      self.push(next, point_index, SegmentType::Quad, max_t);
    }

    next
  }

  /// `compute_cubic_segs`.
  #[allow(clippy::too_many_arguments)]
  fn cubic_segments(
    &mut self,
    cubic: &[Point<f32>; 4],
    distance: f32,
    min_t: u32,
    max_t: u32,
    point_index: usize,
    depth: u32,
    tolerance: f32,
  ) -> f32 {
    if depth < MAX_RECURSION_DEPTH
      && tspan_big_enough(max_t - min_t)
      && cubic_too_curvy(cubic, tolerance)
    {
      let halves = chop_cubic_at(cubic, 0.5);
      let half_t = (min_t + max_t) >> 1;
      let first = [halves[0], halves[1], halves[2], halves[3]];
      let second = [halves[3], halves[4], halves[5], halves[6]];
      let distance = self.cubic_segments(
        &first,
        distance,
        min_t,
        half_t,
        point_index,
        depth + 1,
        tolerance,
      );

      return self.cubic_segments(
        &second,
        distance,
        half_t,
        max_t,
        point_index,
        depth + 1,
        tolerance,
      );
    }

    let next = distance + cubic[0].distance(cubic[3]);

    if next > distance {
      self.push(next, point_index, SegmentType::Cubic, max_t);
    }

    next
  }

  /// `distanceToSegment`: the segment `distance` falls in and the curve parameter there.
  fn distance_to_segment(&self, distance: f32) -> (usize, f32) {
    // `SkTKSearch`, folded to the insertion index where the distance is not found.
    let index = self
      .segments
      .partition_point(|segment| segment.distance < distance);
    let index = index.min(self.segments.len() - 1);
    let segment = &self.segments[index];
    let mut start_t = 0.0;
    let mut start_d = 0.0;

    if index > 0 {
      let previous = &self.segments[index - 1];

      start_d = previous.distance;

      if previous.point_index == segment.point_index {
        start_t = previous.scalar_t();
      }
    }

    let t = start_t
      + (segment.scalar_t() - start_t) * (distance - start_d) / (segment.distance - start_d);

    (index, t)
  }

  /// [`SkContourMeasure::getPosTan`](https://github.com/google/skia/blob/main/src/core/SkContourMeasure.cpp):
  /// the point `distance` along the contour and the unit tangent there.
  fn position_and_tangent(&self, distance: f32) -> Option<(Point<f32>, Point<f32>)> {
    if distance.is_nan() {
      return None;
    }

    let (index, t) = self.distance_to_segment(distance.clamp(0.0, self.length));

    if t.is_nan() {
      return None;
    }

    let points = self.curve(index);
    let tangent = match self.segments[index].kind {
      SegmentType::Line => points[1] - points[0],
      SegmentType::Quad => eval_quad_tangent(&[points[0], points[1], points[2]], t),
      SegmentType::Cubic => eval_cubic_tangent(&[points[0], points[1], points[2], points[3]], t),
    };

    Some((
      self.position(index, t),
      with_length(tangent.x, tangent.y, 1.0).unwrap_or_default(),
    ))
  }

  /// `SkContourMeasure::getSegment`: the stretch from `start` to `stop` along the contour, added
  /// to `builder`.
  pub(super) fn segment(
    &self,
    start: f32,
    stop: f32,
    builder: &mut PathBuilder,
    start_with_move_to: bool,
  ) -> bool {
    let start = start.max(0.0);
    let stop = stop.min(self.length);

    // Also refuses a NaN distance.
    if !matches!(
      start.partial_cmp(&stop),
      Some(Ordering::Less | Ordering::Equal)
    ) || self.segments.is_empty()
    {
      return false;
    }

    let (mut segment, start_t) = self.distance_to_segment(start);

    if !start_t.is_finite() {
      return false;
    }

    let (stop_segment, stop_t) = self.distance_to_segment(stop);

    if !stop_t.is_finite() {
      return false;
    }

    if start_with_move_to {
      let point = self.position(segment, start_t);

      builder.move_to(point.x, point.y);
    }

    let stop_index = self.segments[stop_segment].point_index;

    if self.segments[segment].point_index == stop_index {
      self.segment_to(segment, start_t, stop_t, builder);
    } else {
      let mut start_t = start_t;

      loop {
        self.segment_to(segment, start_t, 1.0, builder);
        segment = self.next_segment(segment);
        start_t = 0.0;

        if self.segments[segment].point_index >= stop_index {
          break;
        }
      }

      self.segment_to(segment, 0.0, stop_t, builder);
    }

    true
  }

  /// `SkContourMeasure::Segment::Next`: the first segment past the curve `index` belongs to.
  fn next_segment(&self, index: usize) -> usize {
    let point_index = self.segments[index].point_index;
    let mut next = index;

    while self.segments[next].point_index == point_index {
      next += 1;
    }

    next
  }

  /// The points of the curve segment `index` is a piece of, from its start.
  fn curve(&self, index: usize) -> &[Point<f32>] {
    &self.points[self.segments[index].point_index..]
  }

  /// `compute_pos_tan`'s position.
  fn position(&self, index: usize, t: f32) -> Point<f32> {
    let points = self.curve(index);

    match self.segments[index].kind {
      SegmentType::Line => Point::new(
        lerp(points[0].x, points[1].x, t),
        lerp(points[0].y, points[1].y, t),
      ),
      SegmentType::Quad => eval_quad_at(&[points[0], points[1], points[2]], t),
      SegmentType::Cubic => eval_cubic_pos_at(&[points[0], points[1], points[2], points[3]], t),
    }
  }

  /// `SkContourMeasure_segTo`: the curve of segment `index` from `start_t` to `stop_t`.
  fn segment_to(&self, index: usize, start_t: f32, stop_t: f32, builder: &mut PathBuilder) {
    if start_t == stop_t {
      // A zero-length dash adds a zero-length line, which the stroker caps.
      if let Some(last) = builder.last_point() {
        builder.line_to(last.x, last.y);
      }

      return;
    }

    let points = self.curve(index);

    match self.segments[index].kind {
      SegmentType::Line => {
        if stop_t == 1.0 {
          builder.line_to(points[1].x, points[1].y);
        } else {
          builder.line_to(
            lerp(points[0].x, points[1].x, stop_t),
            lerp(points[0].y, points[1].y, stop_t),
          );
        }
      }
      SegmentType::Quad => {
        let quad = [points[0], points[1], points[2]];
        let [control, to] = if start_t == 0.0 {
          if stop_t == 1.0 {
            [quad[1], quad[2]]
          } else {
            let chopped = chop_quad_at(quad, stop_t);

            [chopped[1], chopped[2]]
          }
        } else {
          let chopped = chop_quad_at(quad, start_t);

          if stop_t == 1.0 {
            [chopped[3], chopped[4]]
          } else {
            let rest = chop_quad_at(
              [chopped[2], chopped[3], chopped[4]],
              (stop_t - start_t) / (1.0 - start_t),
            );

            [rest[1], rest[2]]
          }
        };

        builder.quad_to(control.x, control.y, to.x, to.y);
      }
      SegmentType::Cubic => {
        let cubic = [points[0], points[1], points[2], points[3]];
        let [first, second, to] = if start_t == 0.0 {
          if stop_t == 1.0 {
            [cubic[1], cubic[2], cubic[3]]
          } else {
            let chopped = chop_cubic_at(&cubic, stop_t);

            [chopped[1], chopped[2], chopped[3]]
          }
        } else {
          let chopped = chop_cubic_at(&cubic, start_t);

          if stop_t == 1.0 {
            [chopped[4], chopped[5], chopped[6]]
          } else {
            let rest = chop_cubic_at(
              &[chopped[3], chopped[4], chopped[5], chopped[6]],
              (stop_t - start_t) / (1.0 - start_t),
            );

            [rest[1], rest[2], rest[3]]
          }
        };

        builder.cubic_to(first.x, first.y, second.x, second.y, to.x, to.y);
      }
    }
  }
}
