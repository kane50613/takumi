//! Skia's stroker, `SkStroke` and `SkPathStroker` in `src/core/SkStroke.cpp` with the caps and
//! joins of `src/core/SkStrokerPriv.cpp`: the outline a stroke of a path fills.

use crate::math::{NEARLY_ZERO, eq_f32, hash_f32, nearly_zero};
use std::{
  cmp::Ordering,
  hash::{Hash, Hasher},
};

use super::{
  CurveRoots, Path, PathBuilder, PathVerb, Point, RectContour, StrokeDash, chop_cubic_at,
  conic::{CONIC_TOLERANCE, Conic, ConicSplit, ROOT_2_OVER_2, can_normalize, with_length},
  eval_cubic_derivative, eval_cubic_pos_at, eval_cubic_tangent, eval_quad_at, eval_quad_tangent,
  find_unit_quad_roots, outside,
};
use crate::{
  geometry::Rect,
  style::{LineCap, LineJoin},
};
use std::f32::consts::SQRT_2;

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
  /// `SkStroke::strokeRect`: the outline of a closed rect, grown by half the width with its corners
  /// joined, and the rect shrunk by it turning the other way where the stroke leaves a hole.
  fn stroke(self, stroke: &Stroke, resolution_scale: f32) -> Option<Path> {
    let radius = stroke.width / 2.0;
    let RectContour {
      rect, clockwise, ..
    } = self;
    let outer = Rect {
      left: rect.left - radius,
      top: rect.top - radius,
      right: rect.right + radius,
      bottom: rect.bottom + radius,
    };
    let mut builder = PathBuilder::new();

    match stroke.line_join {
      LineJoin::Miter if stroke.miter_limit >= SQRT_2 => builder.push_rect(outer, clockwise),
      LineJoin::Round => {
        let split = ConicSplit {
          tolerance: CONIC_TOLERANCE / resolution_scale,
          cull: None,
        };

        builder.push_round_rect(outer, radius, clockwise, split)
      }
      LineJoin::Miter | LineJoin::Bevel => {
        // `addBevel`: the outer rect with its corners cut at the rect's edges.
        let mut corners = [
          Point::new(rect.left, outer.top),
          Point::new(rect.right, outer.top),
          Point::new(outer.right, rect.top),
          Point::new(outer.right, rect.bottom),
          Point::new(rect.right, outer.bottom),
          Point::new(rect.left, outer.bottom),
          Point::new(outer.left, rect.bottom),
          Point::new(outer.left, rect.top),
        ];

        if !clockwise {
          corners.reverse();
        }

        builder.push_polygon(&corners);
      }
    }

    if stroke.width < rect.width().min(rect.height()) {
      let inner = Rect {
        left: rect.left + radius,
        top: rect.top + radius,
        right: rect.right - radius,
        bottom: rect.bottom - radius,
      };

      builder.push_rect(inner, !clockwise);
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

    if let Some(contour) = self.rect_contour().filter(|contour| contour.closed) {
      return contour.stroke(stroke, resolution_scale);
    }

    let mut stroker = Stroker::new(self, radius, stroke, resolution_scale, cull);
    let mut records = Records::new(self);
    let mut last_segment = PathVerb::Move;
    let reach = stroke.reach();
    let cull = cull.map(|cull| cull.outset(reach, reach));

    while let Some(record) = records.next() {
      match record {
        Record::Move(point) => {
          if cull.is_some_and(|cull| records.skip_contour_outside(cull)) {
            stroker.finish_contour(false, false);
          } else {
            stroker.move_to(point);
          }
        }
        Record::Line(_, to) => {
          stroker.line_to(to, Some(&records));
          last_segment = PathVerb::Line;
        }
        Record::Quad(_, control, to) => {
          stroker.curve_to(Curve::Quad([stroker.prev_point, control, to]));
          last_segment = PathVerb::Quad;
        }
        Record::Cubic(_, first, second, to) => {
          stroker.curve_to(Curve::Cubic([stroker.prev_point, first, second, to]));
          last_segment = PathVerb::Cubic;
        }
        Record::Close => {
          if stroke.line_cap != LineCap::Butt {
            // A move and a close, or zero-length segments and a close, draw as a zero-length line,
            // which has square and round caps.
            if stroker.segment_count == 0 {
              stroker.line_to(stroker.first_point, None);
              last_segment = PathVerb::Line;
              continue;
            }

            if stroker.is_current_contour_empty() {
              last_segment = PathVerb::Line;
              continue;
            }
          }

          stroker.finish_contour(true, last_segment == PathVerb::Line);
        }
      }
    }

    stroker.finish_contour(false, last_segment == PathVerb::Line);
    stroker.outer.finish()
  }
}

/// A segment as `SkPath::Iter` walks it without forcing contours closed: a close after a
/// contour that ends away from its start comes first as the line back.
#[derive(Copy, Clone)]
enum Record {
  Move(Point<f32>),
  Line(Point<f32>, Point<f32>),
  Quad(Point<f32>, Point<f32>, Point<f32>),
  Cubic(Point<f32>, Point<f32>, Point<f32>, Point<f32>),
  Close,
}

/// `SkPath::Iter` over a path.
#[derive(Clone)]
struct Records<'a> {
  path: &'a Path,
  verb: usize,
  point: usize,
  move_to: Point<f32>,
  last: Point<f32>,
}

impl<'a> Records<'a> {
  fn new(path: &'a Path) -> Self {
    Self {
      path,
      verb: 0,
      point: 0,
      move_to: Point::ZERO,
      last: Point::ZERO,
    }
  }

  /// Passes over the rest of the contour just started when all of it lies on one side of `cull`,
  /// and returns whether it did.
  fn skip_contour_outside(&mut self, cull: Rect<f32>) -> bool {
    let verbs = self.path.verbs()[self.verb..]
      .iter()
      .take_while(|&&verb| verb != PathVerb::Move);
    let (mut verb_count, mut point_count) = (0, 0);

    for verb in verbs {
      verb_count += 1;
      point_count += match verb {
        PathVerb::Move | PathVerb::Close => 0,
        PathVerb::Line => 1,
        PathVerb::Quad => 2,
        PathVerb::Cubic => 3,
      };
    }

    // The start is the point before, which the move has taken.
    let points = &self.path.points()[self.point - 1..self.point + point_count];
    let outside = outside(points, cull);

    if outside {
      self.verb += verb_count;
      self.point += point_count;
    }

    outside
  }

  fn take(&mut self, count: usize) -> &'a [Point<f32>] {
    let points = &self.path.points()[self.point..self.point + count];

    self.point += count;
    points
  }
}

impl Iterator for Records<'_> {
  type Item = Record;

  fn next(&mut self) -> Option<Record> {
    let verb = *self.path.verbs().get(self.verb)?;

    self.verb += 1;

    Some(match verb {
      PathVerb::Move => {
        let point = self.take(1)[0];

        (self.move_to, self.last) = (point, point);
        Record::Move(point)
      }
      PathVerb::Line => {
        let to = self.take(1)[0];
        let from = std::mem::replace(&mut self.last, to);

        Record::Line(from, to)
      }
      PathVerb::Quad => {
        let points = self.take(2);
        let from = std::mem::replace(&mut self.last, points[1]);

        Record::Quad(from, points[0], points[1])
      }
      PathVerb::Cubic => {
        let points = self.take(3);
        let from = std::mem::replace(&mut self.last, points[2]);

        Record::Cubic(from, points[0], points[1], points[2])
      }
      PathVerb::Close => {
        let last = self.last;
        let start = self.move_to;

        if last != start && !last.x.is_nan() && !last.y.is_nan() {
          // `autoClose`: the line back, with the close itself still to come.
          self.verb -= 1;
          self.last = start;
          Record::Line(last, start)
        } else {
          self.last = start;
          Record::Close
        }
      }
    })
  }
}

/// `has_valid_tangent`: whether a segment with a direction comes before the contour ends.
fn has_valid_tangent(records: &Records) -> bool {
  for record in records.clone() {
    match record {
      Record::Move(_) | Record::Close => return false,
      Record::Line(from, to) if from == to => {}
      Record::Quad(from, control, to) if from == control && from == to => {}
      Record::Cubic(from, first, second, to) if from == first && from == second && from == to => {}
      _ => return true,
    }
  }

  false
}

fn distance_squared(a: Point<f32>, b: Point<f32>) -> f32 {
  (a - b).length_squared()
}

fn degenerate_vector(v: Point<f32>) -> bool {
  !can_normalize(v.x, v.y)
}

/// `set_normal_unitnormal`: the left-turned unit vector along `vector` and it scaled by `radius`.
fn normals(vector: Point<f32>, radius: f32) -> Option<(Point<f32>, Point<f32>)> {
  let unit = with_length(vector.x, vector.y, 1.0)?;
  // `SkPointPriv::RotateCCW`.
  let unit = Point::new(unit.y, -unit.x);

  Some((unit.scale(radius), unit))
}

/// `SkQuadConstruct`: a quad stroke being fitted to a span of the original curve.
#[derive(Copy, Clone, Default)]
struct QuadConstruct {
  quad: [Point<f32>; 3],
  tangent_start: Point<f32>,
  tangent_end: Point<f32>,
  start_t: f32,
  mid_t: f32,
  end_t: f32,
  start_set: bool,
  end_set: bool,
  opposite_tangents: bool,
}

impl QuadConstruct {
  fn new(start: f32, end: f32) -> Self {
    Self {
      start_t: start,
      mid_t: (start + end) * 0.5,
      end_t: end,
      ..Self::default()
    }
  }

  /// The halves of the span, each with the end it shares with the whole, none where floats are too
  /// coarse for one.
  fn halves(&self) -> [Option<Self>; 2] {
    let first = Self {
      quad: self.quad,
      tangent_start: self.tangent_start,
      start_set: true,
      ..Self::new(self.start_t, self.mid_t)
    };
    let second = Self {
      quad: self.quad,
      tangent_end: self.tangent_end,
      end_set: true,
      ..Self::new(self.mid_t, self.end_t)
    };

    [first, second]
      .map(|half| (half.start_t < half.mid_t && half.mid_t < half.end_t).then_some(half))
  }
}

#[derive(Copy, Clone, PartialEq)]
enum StrokeType {
  Outer,
  Inner,
}

#[derive(Copy, Clone, PartialEq)]
enum ResultType {
  Split,
  Degenerate,
  Quad,
}

/// A curve being stroked.
#[derive(Copy, Clone)]
enum Curve {
  Quad([Point<f32>; 3]),
  Cubic([Point<f32>; 4]),
}

impl Curve {
  fn points(&self) -> &[Point<f32>] {
    match self {
      Self::Quad(points) => points,
      Self::Cubic(points) => points,
    }
  }

  fn at(&self, t: f32) -> Point<f32> {
    match self {
      Self::Quad(quad) => eval_quad_at(quad, t),
      Self::Cubic(cubic) => eval_cubic_pos_at(cubic, t),
    }
  }

  /// The way the curve heads at `t`, as `quadPerpRay` and `cubicPerpRay` find it.
  fn direction(&self, t: f32) -> Point<f32> {
    let cubic = match self {
      Self::Quad(quad) => {
        let direction = eval_quad_tangent(quad, t);

        return if direction == Point::ZERO {
          quad[2] - quad[0]
        } else {
          direction
        };
      }
      Self::Cubic(cubic) => cubic,
    };
    let mut direction = eval_cubic_tangent(cubic, t);
    let mut whole = cubic[3] - cubic[0];

    if direction == Point::ZERO {
      if nearly_zero(t, NEARLY_ZERO) {
        direction = cubic[2] - cubic[0];
      } else if nearly_zero(1.0 - t, NEARLY_ZERO) {
        direction = cubic[3] - cubic[1];
      } else {
        let chopped = chop_cubic_at(cubic, t);

        direction = chopped[3] - chopped[2];
        if direction == Point::ZERO {
          direction = chopped[3] - chopped[1];
          whole = chopped[3] - chopped[0];
        }
      }
    }

    if direction == Point::ZERO {
      whole
    } else {
      direction
    }
  }

  /// `CheckQuadLinear` and `CheckCubicLinear`: the points at which a curve that lies on a line
  /// turns back, or `None` for one that bends.
  fn turns(&self) -> Option<Vec<Point<f32>>> {
    let points = self.points();
    let moves = points
      .windows(2)
      .filter(|pair| !degenerate_vector(pair[1] - pair[0]))
      .count();

    if moves < 2 {
      return Some(Vec::new());
    }

    match self {
      Self::Quad(quad) => in_line(quad, 0.000_005).then(|| {
        let t = find_quad_max_curvature(quad);

        if t == 0.0 || t == 1.0 {
          Vec::new()
        } else {
          vec![self.at(t)]
        }
      }),
      Self::Cubic(cubic) => in_line(cubic, 0.000_01).then(|| {
        find_cubic_max_curvature(cubic)
          .iter()
          .filter(|&&t| 0.0 < t && t < 1.0)
          .map(|&t| self.at(t))
          .filter(|&point| point != cubic[0] && point != cubic[3])
          .collect()
      }),
    }
  }
}

/// `kRecursiveLimits` for the tangent search, cubics, and quads.
const TANGENT_RECURSIVE_LIMIT: u32 = 5 * 3;
const CUBIC_RECURSIVE_LIMIT: u32 = 24;
const QUAD_RECURSIVE_LIMIT: u32 = 16;

/// `kOneOverSqrt2` in `SkStrokerPriv.cpp`.
const ONE_OVER_SQRT_2: f32 = 0.707_106_77;

/// How far off, as a part of its size, a coordinate of the outline can be.
const FLOAT_ERROR: f32 = 4.0 * f32::EPSILON;

/// `SkPathStroker`.
struct Stroker {
  radius: f32,
  inv_miter_limit: f32,
  res_scale: f32,
  inv_res_scale: f32,
  /// How far the quads of the curve being stroked may lie from its outline.
  curve_tolerance: f32,
  /// How caps, joins, and cusps split their conics, to a quarter of a device pixel.
  conic_split: ConicSplit,
  first_normal: Point<f32>,
  prev_normal: Point<f32>,
  first_unit_normal: Point<f32>,
  prev_unit_normal: Point<f32>,
  first_point: Point<f32>,
  prev_point: Point<f32>,
  first_outer_point: Point<f32>,
  first_outer_point_index_in_contour: usize,
  segment_count: i32,
  prev_is_line: bool,
  cap: LineCap,
  join: LineJoin,
  inner: PathBuilder,
  outer: PathBuilder,
  cusper: PathBuilder,
  stroke_type: StrokeType,
  recursion_depth: u32,
  found_tangents: bool,
  join_completed: bool,
}

impl Stroker {
  fn new(
    source: &Path,
    radius: f32,
    stroke: &Stroke,
    res_scale: f32,
    cull: Option<Rect<f32>>,
  ) -> Self {
    let mut join = stroke.line_join;
    let mut inv_miter_limit = 0.0;

    if join == LineJoin::Miter {
      if stroke.miter_limit <= 1.0 {
        join = LineJoin::Bevel;
      } else {
        inv_miter_limit = 1.0 / stroke.miter_limit;
      }
    }

    let inv_res_scale = 1.0 / (res_scale * 4.0);
    let mut outer = PathBuilder::new();
    let mut inner = PathBuilder::new();

    outer.points.reserve(source.points().len() * 3);
    inner.points.reserve(source.points().len());

    Self {
      radius,
      inv_miter_limit,
      res_scale,
      inv_res_scale,
      curve_tolerance: inv_res_scale,
      conic_split: ConicSplit {
        tolerance: CONIC_TOLERANCE / res_scale,
        cull,
      },
      first_normal: Point::ZERO,
      prev_normal: Point::ZERO,
      first_unit_normal: Point::ZERO,
      prev_unit_normal: Point::ZERO,
      first_point: Point::ZERO,
      prev_point: Point::ZERO,
      first_outer_point: Point::ZERO,
      first_outer_point_index_in_contour: 0,
      segment_count: -1,
      prev_is_line: false,
      cap: stroke.line_cap,
      join,
      inner,
      outer,
      cusper: PathBuilder::new(),
      stroke_type: StrokeType::Outer,
      recursion_depth: 0,
      found_tangents: false,
      join_completed: false,
    }
  }

  fn is_current_contour_empty(&self) -> bool {
    is_zero_length_since_point(self.inner.points(), 0)
      && is_zero_length_since_point(self.outer.points(), self.first_outer_point_index_in_contour)
  }

  fn move_to(&mut self, point: Point<f32>) {
    if self.segment_count > 0 {
      self.finish_contour(false, false);
    }

    self.segment_count = 0;
    self.first_point = point;
    self.prev_point = point;
    self.join_completed = false;
  }

  fn pre_join_to(&mut self, point: Point<f32>, is_line: bool) -> Option<(Point<f32>, Point<f32>)> {
    let (normal, unit_normal) =
      match normals((point - self.prev_point).scale(self.res_scale), self.radius) {
        Some(normals) => normals,
        // Square and round caps draw even a zero-length segment, upright.
        None if self.cap != LineCap::Butt => (Point::new(self.radius, 0.0), Point::new(1.0, 0.0)),
        None => return None,
      };

    if self.segment_count == 0 {
      self.first_normal = normal;
      self.first_unit_normal = unit_normal;
      self.first_outer_point = self.prev_point + normal;
      self
        .outer
        .move_to(self.first_outer_point.x, self.first_outer_point.y);

      let inner = self.prev_point - normal;

      self.inner.move_to(inner.x, inner.y);
    } else {
      self.join_to(unit_normal, is_line);
    }

    self.prev_is_line = is_line;
    Some((normal, unit_normal))
  }

  fn post_join_to(&mut self, point: Point<f32>, normal: Point<f32>, unit_normal: Point<f32>) {
    self.join_completed = true;
    self.prev_point = point;
    self.prev_unit_normal = unit_normal;
    self.prev_normal = normal;
    self.segment_count += 1;
  }

  fn finish_contour(&mut self, close: bool, is_line: bool) {
    if self.segment_count > 0 {
      if close {
        self.join_to(self.first_unit_normal, is_line);
        self.outer.close();

        if let Some(last) = self.inner.last_point() {
          self.outer.move_to(last.x, last.y);
          self.outer.push_reversed(&self.inner);
          self.outer.close();
        }
      } else if let Some(last) = self.inner.last_point() {
        self.cap_to(self.prev_point, self.prev_normal, last, is_line);
        self.outer.push_reversed(&self.inner);
        self.cap_to(
          self.first_point,
          self.first_normal.negate(),
          self.first_outer_point,
          self.prev_is_line,
        );
        self.outer.close();
      }

      if !self.cusper.is_empty() {
        self.outer.push_builder(&self.cusper);
        self.cusper.clear();
      }
    }

    self.inner.clear();
    self.segment_count = -1;
    self.first_outer_point_index_in_contour = self.outer.points().len();
  }

  fn line_to_both(&mut self, point: Point<f32>, normal: Point<f32>) {
    let outer = point + normal;
    let inner = point - normal;

    self.outer.line_to(outer.x, outer.y);
    self.inner.line_to(inner.x, inner.y);
  }

  fn line_to(&mut self, point: Point<f32>, records: Option<&Records>) {
    let tolerance = NEARLY_ZERO * self.inv_res_scale;
    let teeny = nearly_zero(self.prev_point.x - point.x, tolerance)
      && nearly_zero(self.prev_point.y - point.y, tolerance);

    if self.cap == LineCap::Butt && teeny {
      return;
    }

    if teeny && (self.join_completed || records.is_some_and(has_valid_tangent)) {
      return;
    }

    if let Some((normal, unit_normal)) = self.pre_join_to(point, true) {
      self.line_to_both(point, normal);
      self.post_join_to(point, normal, unit_normal);
    }
  }

  /// Draws `steps`, lines through the reduced points of a degenerate curve, joined round.
  fn degenerate_lines(&mut self, steps: &[Point<f32>]) {
    let join = std::mem::replace(&mut self.join, LineJoin::Round);

    for &step in steps {
      self.line_to(step, None);
    }

    self.join = join;
  }

  /// Skia asks for a quarter of a device pixel however far out a curve runs, and halves it to its
  /// limit where floats are coarser than that.
  fn fit_curve_tolerance(&mut self, curve: &[Point<f32>]) {
    let extent = curve.iter().fold(0.0_f32, |extent, point| {
      extent.max(point.x.abs()).max(point.y.abs())
    });

    self.curve_tolerance = self.inv_res_scale.max((extent + self.radius) * FLOAT_ERROR);
  }

  fn curve_to(&mut self, curve: Curve) {
    let points = curve.points();
    let to = points[points.len() - 1];

    if let Some(turns) = curve.turns() {
      let steps: Vec<_> = turns.into_iter().chain([to]).collect();

      self.line_to(steps[0], None);
      self.degenerate_lines(&steps[1..]);
      return;
    }

    let aim = if degenerate_vector(points[1] - points[0]) {
      points[2]
    } else {
      points[1]
    };
    let Some(start_normals) = self.pre_join_to(aim, false) else {
      self.line_to(to, None);
      return;
    };
    let inflections = match &curve {
      Curve::Quad(_) => CurveRoots::from_parts([0.0; 2], 0),
      Curve::Cubic(cubic) => find_cubic_inflections(cubic),
    };
    let mut last_t = 0.0;

    self.fit_curve_tolerance(points);

    for next_t in inflections.iter().copied().chain([1.0]) {
      for stroke_type in [StrokeType::Outer, StrokeType::Inner] {
        self.stroke_type = stroke_type;
        // A quad turns one way, so its tangents always meet where its stroke can.
        self.found_tangents = matches!(curve, Curve::Quad(_));
        self.recursion_depth = 0;
        self.curve_stroke(&curve, &mut QuadConstruct::new(last_t, next_t));
      }
      last_t = next_t;
    }

    if let Curve::Cubic(cubic) = &curve
      && let Some(cusp) = find_cubic_cusp(cubic)
    {
      self
        .cusper
        .push_circle(curve.at(cusp), self.radius, self.conic_split);
    }

    // `setQuadEndNormal` and `setCubicEndNormal`.
    let last = to - points[points.len() - 2];
    let end = if degenerate_vector(last) {
      to - points[points.len() - 3]
    } else {
      last
    };
    let (normal, unit_normal) =
      normals(end.scale(self.res_scale), self.radius).unwrap_or(start_normals);

    self.post_join_to(to, normal, unit_normal);
  }

  fn sink(&mut self) -> &mut PathBuilder {
    match self.stroke_type {
      StrokeType::Outer => &mut self.outer,
      StrokeType::Inner => &mut self.inner,
    }
  }

  fn add_degenerate_line(&mut self, quad_points: &QuadConstruct) {
    let end = quad_points.quad[2];

    self.sink().line_to(end.x, end.y);
  }

  fn add_quad(&mut self, quad_points: &QuadConstruct) {
    let [_, control, end] = quad_points.quad;

    self.sink().quad_to(control.x, control.y, end.x, end.y);
  }

  /// `setRayPts`: the point `radius` off `point` across `direction`, on this stroke's side.
  fn ray_points(&self, point: Point<f32>, direction: Point<f32>) -> (Point<f32>, Point<f32>) {
    let direction =
      with_length(direction.x, direction.y, self.radius).unwrap_or(Point::new(self.radius, 0.0));
    let flip = match self.stroke_type {
      StrokeType::Outer => 1.0,
      StrokeType::Inner => -1.0,
    };

    (
      Point::new(point.x + flip * direction.y, point.y - flip * direction.x),
      direction,
    )
  }

  /// The stroke point beside the curve's at `t`, and the tangent there.
  fn perp_ray(&self, curve: &Curve, t: f32) -> (Point<f32>, Point<f32>) {
    self.ray_points(curve.at(t), curve.direction(t))
  }

  /// `quadStroke`'s and `cubicQuadEnds`: finds the ends of the span that its parent did not.
  fn set_ends(&self, curve: &Curve, quad_points: &mut QuadConstruct) {
    if !quad_points.start_set {
      (quad_points.quad[0], quad_points.tangent_start) = self.perp_ray(curve, quad_points.start_t);
      quad_points.start_set = true;
    }

    if !quad_points.end_set {
      (quad_points.quad[2], quad_points.tangent_end) = self.perp_ray(curve, quad_points.end_t);
      quad_points.end_set = true;
    }
  }

  /// `intersectRay`: where the tangents at the quad's ends meet, set as its control point.
  fn intersect_ray(&self, quad_points: &mut QuadConstruct) -> ResultType {
    let start = quad_points.quad[0];
    let end = quad_points.quad[2];
    let a = quad_points.tangent_start;
    let b = quad_points.tangent_end;
    let denom = a.cross(b);

    if denom == 0.0 || !denom.is_finite() {
      quad_points.opposite_tangents = a.dot(b) < 0.0;
      return ResultType::Degenerate;
    }

    quad_points.opposite_tangents = false;

    let ab0 = start - end;
    let mut numer_a = b.cross(ab0);
    let numer_b = a.cross(ab0);

    if (numer_a >= 0.0) == (numer_b >= 0.0) {
      let dist1 = pt_to_tangent_line(start, end, quad_points.tangent_end);
      let dist2 = pt_to_tangent_line(end, start, quad_points.tangent_start);

      return if dist1.max(dist2) <= self.curve_tolerance * self.curve_tolerance {
        ResultType::Degenerate
      } else {
        ResultType::Split
      };
    }

    numer_a /= denom;

    if numer_a > numer_a - 1.0 {
      quad_points.quad[1] = start + quad_points.tangent_start.scale(numer_a);
      return ResultType::Quad;
    }

    quad_points.opposite_tangents = a.dot(b) < 0.0;
    ResultType::Degenerate
  }

  fn pt_in_quad_bounds(&self, quad: &[Point<f32>; 3], point: Point<f32>) -> bool {
    let min_x = quad[0].x.min(quad[1].x).min(quad[2].x);
    let max_x = quad[0].x.max(quad[1].x).max(quad[2].x);
    let min_y = quad[0].y.min(quad[1].y).min(quad[2].y);
    let max_y = quad[0].y.max(quad[1].y).max(quad[2].y);

    !(point.x + self.curve_tolerance < min_x
      || point.x - self.curve_tolerance > max_x
      || point.y + self.curve_tolerance < min_y
      || point.y - self.curve_tolerance > max_y)
  }

  /// `strokeCloseEnough`: whether the quad stroke stays within the resolution of the ray from the
  /// curve's middle.
  fn stroke_close_enough(&self, stroke: &[Point<f32>; 3], ray: [Point<f32>; 2]) -> ResultType {
    let on_stroke = |t: f32, limit: f32| points_within_dist(ray[0], eval_quad_at(stroke, t), limit);
    let close = on_stroke(0.5, self.curve_tolerance)
      || self.pt_in_quad_bounds(stroke, ray[0])
        && match *intersect_quad_ray(ray, stroke) {
          [root] => on_stroke(
            root,
            self.curve_tolerance * (1.0 - (root - 0.5).abs() * 2.0),
          ),
          _ => false,
        };

    if close && !sharp_angle(stroke) {
      ResultType::Quad
    } else {
      ResultType::Split
    }
  }

  /// `compareQuadQuad` and `compareQuadCubic`: whether one quad follows the stroke of the span.
  fn compare(&self, curve: &Curve, quad_points: &mut QuadConstruct) -> ResultType {
    self.set_ends(curve, quad_points);

    let result = self.intersect_ray(quad_points);

    if result != ResultType::Quad {
      return result;
    }

    let (on, _) = self.perp_ray(curve, quad_points.mid_t);

    self.stroke_close_enough(&quad_points.quad, [on, curve.at(quad_points.mid_t)])
  }

  /// `cubicMidOnLine`.
  fn mid_on_line(&self, curve: &Curve, quad_points: &QuadConstruct) -> bool {
    let (mid, _) = self.perp_ray(curve, quad_points.mid_t);

    pt_to_line(mid, quad_points.quad[0], quad_points.quad[2])
      < self.curve_tolerance * self.curve_tolerance
  }

  /// `quadStroke` and `cubicStroke`: strokes the span with one quad, or in two halves, false where
  /// one gives up. A span that cannot split or recurses past its limit gets a line.
  fn curve_stroke(&mut self, curve: &Curve, quad_points: &mut QuadConstruct) -> bool {
    if !self.found_tangents {
      self.set_ends(curve, quad_points);

      let result = self.intersect_ray(quad_points);

      if result == ResultType::Quad {
        self.found_tangents = true;
      } else {
        let [start, _, end] = quad_points.quad;

        if (result == ResultType::Degenerate
          || points_within_dist(start, end, self.curve_tolerance))
          && self.mid_on_line(curve, quad_points)
        {
          self.add_degenerate_line(quad_points);
          return true;
        }
      }
    }

    let is_quad = matches!(curve, Curve::Quad(_));

    if self.found_tangents {
      match self.compare(curve, quad_points) {
        ResultType::Quad => {
          self.add_quad(quad_points);
          return true;
        }
        ResultType::Degenerate if is_quad || !quad_points.opposite_tangents => {
          self.add_degenerate_line(quad_points);
          return true;
        }
        _ => {}
      }
    }

    if !quad_points.quad[2].is_finite() {
      return false;
    }

    let limit = if is_quad {
      QUAD_RECURSIVE_LIMIT
    } else if self.found_tangents {
      CUBIC_RECURSIVE_LIMIT
    } else {
      TANGENT_RECURSIVE_LIMIT
    };

    self.recursion_depth += 1;
    if self.recursion_depth > limit {
      // Skia leaves the depth raised, so a span beside this one that needs a split is a line too.
      self.add_degenerate_line(quad_points);
      return true;
    }

    for half in quad_points.halves() {
      let Some(mut half) = half else {
        self.add_degenerate_line(quad_points);
        break;
      };

      if !self.curve_stroke(curve, &mut half) {
        return false;
      }
    }

    self.recursion_depth -= 1;
    true
  }

  /// `SkStrokerPriv`'s cappers: ends the contour at `pivot` from its outer side `normal` to `stop`.
  fn cap_to(
    &mut self,
    pivot: Point<f32>,
    normal: Point<f32>,
    stop: Point<f32>,
    extend_last_point: bool,
  ) {
    match self.cap {
      LineCap::Butt => self.outer.line_to(stop.x, stop.y),
      LineCap::Round => {
        // `SkPointPriv::RotateCW`.
        let parallel = Point::new(-normal.y, normal.x);
        let center = pivot + parallel;
        let first = center + normal;
        let second = center - normal;

        let split = self.conic_split;

        self
          .outer
          .conic_to(first.x, first.y, center.x, center.y, ROOT_2_OVER_2, split);
        self
          .outer
          .conic_to(second.x, second.y, stop.x, stop.y, ROOT_2_OVER_2, split);
      }
      LineCap::Square => {
        let parallel = Point::new(-normal.y, normal.x);
        let near = pivot + normal + parallel;
        let far = pivot - normal + parallel;

        if extend_last_point {
          self.outer.set_last_point(near);
          self.outer.line_to(far.x, far.y);
        } else {
          self.outer.line_to(near.x, near.y);
          self.outer.line_to(far.x, far.y);
          self.outer.line_to(stop.x, stop.y);
        }
      }
    }
  }

  /// `SkStrokerPriv`'s joiners: joins the segment before the last point to one that leaves it with
  /// the unit normal `after`.
  fn join_to(&mut self, mut after: Point<f32>, is_line: bool) {
    let (mut before, pivot, radius) = (self.prev_unit_normal, self.prev_point, self.radius);
    let dot = before.dot(after);
    let angle = angle_type(dot);

    if angle == AngleType::NearlyLine && self.join != LineJoin::Bevel {
      return;
    }

    // Skia leaves the sides of a miter that turns right round where they are.
    let turns_back = self.join == LineJoin::Miter && angle == AngleType::Nearly180;
    let ccw = !turns_back && !is_clockwise(before, after);

    if ccw {
      (before, after) = (before.negate(), after.negate());
    }

    let after_end = pivot + after.scale(radius);
    let split = self.conic_split;
    let prev_is_line = self.prev_is_line;
    let mut ends_at_miter = false;
    let miter = match self.join {
      LineJoin::Miter => self.miter(before, after, dot, angle, ccw),
      _ => None,
    };
    let conics = match self.join {
      LineJoin::Round => Conic::unit_arc(before, after, ccw, radius, pivot),
      _ => Default::default(),
    };

    if self.join == LineJoin::Round && conics.is_empty() {
      return;
    }

    let (outer, inner) = if ccw {
      (&mut self.inner, &mut self.outer)
    } else {
      (&mut self.outer, &mut self.inner)
    };

    if let Some(miter) = miter {
      if prev_is_line {
        outer.set_last_point(pivot + miter);
      } else {
        outer.line_to(pivot.x + miter.x, pivot.y + miter.y);
      }
      ends_at_miter = is_line;
    }
    for conic in &conics {
      let [_, control, to] = conic.points;

      outer.conic_to(control.x, control.y, to.x, to.y, conic.weight, split);
    }
    if conics.is_empty() && !ends_at_miter {
      outer.line_to(after_end.x, after_end.y);
    }
    // `HandleInnerJoin`: goes through the pivot, so a radius wider than the segments does not show
    // a diagonal across the inner side.
    inner.line_to(pivot.x, pivot.y);
    inner.line_to(pivot.x - after.x * radius, pivot.y - after.y * radius);
  }

  /// `MiterJoiner`: where the outer sides of a join meet, seen from its pivot, none past the limit.
  fn miter(
    &self,
    before: Point<f32>,
    after: Point<f32>,
    dot: f32,
    angle: AngleType,
    ccw: bool,
  ) -> Option<Point<f32>> {
    if angle == AngleType::Nearly180 {
      return None;
    }
    if dot == 0.0 && self.inv_miter_limit <= ONE_OVER_SQRT_2 {
      // An upright right angle, the common corner of a stroked rect.
      return Some((before + after).scale(self.radius));
    }

    let sin_half_angle = ((1.0 + dot) / 2.0).sqrt();

    if sin_half_angle < self.inv_miter_limit {
      return None;
    }

    let mid = if angle == AngleType::Sharp {
      let mid = Point::new(after.y - before.y, before.x - after.x);

      if ccw { mid.negate() } else { mid }
    } else {
      before + after
    };

    Some(with_length(mid.x, mid.y, self.radius / sin_half_angle).unwrap_or(Point::ZERO))
  }
}

/// `isZeroLengthSincePoint`.
fn is_zero_length_since_point(points: &[Point<f32>], start: usize) -> bool {
  let Some(points) = points.get(start..) else {
    return true;
  };

  points.len() < 2 || points[1..].iter().all(|&point| point == points[0])
}

/// `is_clockwise` in `SkStrokerPriv.cpp`.
fn is_clockwise(before: Point<f32>, after: Point<f32>) -> bool {
  before.x * after.y > before.y * after.x
}

#[derive(Copy, Clone, PartialEq)]
enum AngleType {
  Nearly180,
  Sharp,
  Shallow,
  NearlyLine,
}

/// `Dot2AngleType`.
fn angle_type(dot: f32) -> AngleType {
  if dot >= 0.0 {
    if nearly_zero(1.0 - dot, NEARLY_ZERO) {
      AngleType::NearlyLine
    } else {
      AngleType::Shallow
    }
  } else if nearly_zero(1.0 + dot, NEARLY_ZERO) {
    AngleType::Nearly180
  } else {
    AngleType::Sharp
  }
}

impl PathBuilder {
  /// `SkPathBuilder::addPolygon`, closed.
  fn push_polygon(&mut self, points: &[Point<f32>]) {
    self.move_to(points[0].x, points[0].y);

    for point in &points[1..] {
      self.line_to(point.x, point.y);
    }

    self.close();
  }

  /// `SkPathBuilder::addRect` from the top left corner.
  fn push_rect(&mut self, rect: Rect<f32>, clockwise: bool) {
    let top_right = Point::new(rect.right, rect.top);
    let bottom_left = Point::new(rect.left, rect.bottom);
    let (second, fourth) = if clockwise {
      (top_right, bottom_left)
    } else {
      (bottom_left, top_right)
    };

    self.push_polygon(&[
      Point::new(rect.left, rect.top),
      second,
      Point::new(rect.right, rect.bottom),
      fourth,
    ]);
  }

  /// `SkPathBuilder::addRRect` of `SkRRect::MakeRectXY(rect, radius, radius)` from its default start,
  /// the bottom of its left side clockwise and the top of it counterclockwise, its corners made
  /// quads as `split` says.
  fn push_round_rect(&mut self, rect: Rect<f32>, radius: f32, clockwise: bool, split: ConicSplit) {
    let Rect {
      left,
      top,
      right,
      bottom,
    } = rect;
    // `SkPath_RRectPointIterator`, clockwise from the left end of the top side.
    let ends = [
      Point::new(left + radius, top),
      Point::new(right - radius, top),
      Point::new(right, top + radius),
      Point::new(right, bottom - radius),
      Point::new(right - radius, bottom),
      Point::new(left + radius, bottom),
      Point::new(left, bottom - radius),
      Point::new(left, top + radius),
    ];
    // `SkPath_RectPointIterator`, clockwise from the top left.
    let corners = [
      Point::new(left, top),
      Point::new(right, top),
      Point::new(right, bottom),
      Point::new(left, bottom),
    ];
    let (start, corner_start, end_step, corner_step) = if clockwise {
      (6, 3, 1, 1)
    } else {
      (7, 0, 7, 3)
    };
    let end = |index: usize| ends[(start + index * end_step) % 8];
    let corner = |index: usize| corners[(corner_start + index * corner_step) % 4];

    self.move_to(end(0).x, end(0).y);

    for side in 0..4 {
      let line_end = end(2 * side + 1);
      let corner = corner(side + 1);
      let conic_end = end(2 * side + 2);

      self.line_to(line_end.x, line_end.y);
      self.conic_to(
        corner.x,
        corner.y,
        conic_end.x,
        conic_end.y,
        ROOT_2_OVER_2,
        split,
      );
    }

    self.close();
  }

  /// `SkPathBuilder::addCircle`: a clockwise circle of four conics from its right.
  fn push_circle(&mut self, center: Point<f32>, radius: f32, split: ConicSplit) {
    let left = center.x - radius;
    let top = center.y - radius;
    let right = center.x + radius;
    let bottom = center.y + radius;
    let middle = Point::new(left * 0.5 + right * 0.5, top * 0.5 + bottom * 0.5);

    self.move_to(right, middle.y);
    self.conic_to(right, bottom, middle.x, bottom, ROOT_2_OVER_2, split);
    self.conic_to(left, bottom, left, middle.y, ROOT_2_OVER_2, split);
    self.conic_to(left, top, middle.x, top, ROOT_2_OVER_2, split);
    self.conic_to(right, top, right, middle.y, ROOT_2_OVER_2, split);
    self.close();
  }
}

fn pt_to_line(point: Point<f32>, start: Point<f32>, end: Point<f32>) -> f32 {
  pt_to_tangent_line(point, start, end - start)
}

fn pt_to_tangent_line(point: Point<f32>, start: Point<f32>, tangent: Point<f32>) -> f32 {
  let t = tangent.dot(point - start) / tangent.dot(tangent);

  if (0.0..=1.0).contains(&t) {
    distance_squared(start + tangent.scale(t), point)
  } else {
    distance_squared(point, start)
  }
}

fn points_within_dist(near: Point<f32>, far: Point<f32>, limit: f32) -> bool {
  distance_squared(near, far) <= limit * limit
}

fn sharp_angle(quad: &[Point<f32>; 3]) -> bool {
  let mut smaller = quad[1] - quad[0];
  let mut larger = quad[1] - quad[2];
  let smaller_length = smaller.length_squared();
  let mut larger_length = larger.length_squared();

  if smaller_length > larger_length {
    std::mem::swap(&mut smaller, &mut larger);
    larger_length = smaller_length;
  }

  let Some(smaller) = with_length(smaller.x, smaller.y, larger_length) else {
    return false;
  };

  smaller.dot(larger) > 0.0
}

fn intersect_quad_ray(line: [Point<f32>; 2], quad: &[Point<f32>; 3]) -> CurveRoots<2> {
  let vector = line[1] - line[0];
  let r = quad.map(|point| vector.cross(point - line[0]));
  let (mut a, mut b, c) = (r[2], r[1], r[0]);

  a += c - 2.0 * b;
  b -= c;
  find_unit_quad_roots(a, 2.0 * b, c)
}

/// `quad_in_line` and `cubic_in_line`: whether every point lies close to the line between the two
/// farthest apart.
fn in_line(points: &[Point<f32>], tolerance: f32) -> bool {
  let mut farthest = -1.0;
  let mut ends = [Point::ZERO; 2];

  for (index, &start) in points.iter().enumerate() {
    for &end in &points[index + 1..] {
      let diff = end - start;
      let distance = diff.x.abs().max(diff.y.abs());

      if farthest < distance {
        (farthest, ends) = (distance, [start, end]);
      }
    }
  }

  let slop = farthest * farthest * tolerance;

  points
    .iter()
    .all(|&point| ends.contains(&point) || pt_to_line(point, ends[0], ends[1]) <= slop)
}

/// `SkFindQuadMaxCurvature`.
fn find_quad_max_curvature(quad: &[Point<f32>; 3]) -> f32 {
  let ax = quad[1].x - quad[0].x;
  let ay = quad[1].y - quad[0].y;
  let bx = quad[0].x - quad[1].x - quad[1].x + quad[2].x;
  let by = quad[0].y - quad[1].y - quad[1].y + quad[2].y;
  let mut numer = -(ax * bx + ay * by);
  let mut denom = bx * bx + by * by;

  if denom < 0.0 {
    numer = -numer;
    denom = -denom;
  }

  if numer <= 0.0 {
    return 0.0;
  }

  if numer >= denom {
    return 1.0;
  }

  numer / denom
}

/// `SkFindCubicInflections`.
fn find_cubic_inflections(cubic: &[Point<f32>; 4]) -> CurveRoots<2> {
  let ax = cubic[1].x - cubic[0].x;
  let ay = cubic[1].y - cubic[0].y;
  let bx = cubic[2].x - 2.0 * cubic[1].x + cubic[0].x;
  let by = cubic[2].y - 2.0 * cubic[1].y + cubic[0].y;
  let cx = cubic[3].x + 3.0 * (cubic[1].x - cubic[2].x) - cubic[0].x;
  let cy = cubic[3].y + 3.0 * (cubic[1].y - cubic[2].y) - cubic[0].y;

  find_unit_quad_roots(bx * cy - by * cx, ax * cy - ay * cx, ax * by - ay * bx)
}

/// `formulate_F1DotF2`.
fn f1_dot_f2(p0: f32, p1: f32, p2: f32, p3: f32) -> [f32; 4] {
  let a = p1 - p0;
  let b = p2 - 2.0 * p1 + p0;
  let c = p3 + 3.0 * (p1 - p2) - p0;

  [c * c, 3.0 * b * c, 2.0 * b * b + c * a, a * b]
}

/// `SkTPin`: `value` within `low` to `high`, NaN pinned to `low`.
fn pin(value: f32, low: f32, high: f32) -> f32 {
  let below = if high < value { high } else { value };

  if low < below { below } else { low }
}

/// `solve_cubic_poly`: the roots of the cubic `coeff`, clamped to 0 to 1, ascending and distinct.
fn solve_cubic_poly(coeff: [f32; 4]) -> CurveRoots<3> {
  let mut values = [0.0; 3];

  if nearly_zero(coeff[0], NEARLY_ZERO) {
    let roots = find_unit_quad_roots(coeff[1], coeff[2], coeff[3]);

    values[..roots.len()].copy_from_slice(&roots);
    return CurveRoots::from_parts(values, roots.len());
  }

  let inverse = 1.0 / coeff[0];
  let (a, b, c) = (coeff[1] * inverse, coeff[2] * inverse, coeff[3] * inverse);
  let q = (a * a - b * 3.0) / 9.0;
  let r = (2.0 * a * a * a - 9.0 * a * b + 27.0 * c) / 54.0;
  let q3 = q * q * q;
  let r2_minus_q3 = r * r - q3;
  let a_third = a / 3.0;

  if r2_minus_q3 < 0.0 {
    let theta = pin(r / q3.sqrt(), -1.0, 1.0).acos();
    let neg_2_root_q = -2.0 * q.sqrt();
    let pi = std::f32::consts::PI;

    values = [
      theta / 3.0,
      (theta + 2.0 * pi) / 3.0,
      (theta - 2.0 * pi) / 3.0,
    ]
    .map(|angle| pin(neg_2_root_q * angle.cos() - a_third, 0.0, 1.0));
    values.sort_by(f32::total_cmp);

    // `collaps_duplicates`.
    let mut count = 1;

    for index in 1..3 {
      if values[index] != values[count - 1] {
        values[count] = values[index];
        count += 1;
      }
    }

    return CurveRoots::from_parts(values, count);
  }

  // `SkScalarCubeRoot`.
  let mut big_a = (r.abs() + r2_minus_q3.sqrt()).powf(0.333_333_3);

  if r > 0.0 {
    big_a = -big_a;
  }

  if big_a != 0.0 {
    big_a += q / big_a;
  }

  values[0] = pin(big_a - a_third, 0.0, 1.0);
  CurveRoots::from_parts(values, 1)
}

/// `SkFindCubicMaxCurvature`.
fn find_cubic_max_curvature(cubic: &[Point<f32>; 4]) -> CurveRoots<3> {
  let x = f1_dot_f2(cubic[0].x, cubic[1].x, cubic[2].x, cubic[3].x);
  let y = f1_dot_f2(cubic[0].y, cubic[1].y, cubic[2].y, cubic[3].y);

  solve_cubic_poly([x[0] + y[0], x[1] + y[1], x[2] + y[2], x[3] + y[3]])
}

/// `on_same_side`.
fn on_same_side(cubic: &[Point<f32>; 4], test: usize, line: usize) -> bool {
  let origin = cubic[line];
  let direction = cubic[line + 1] - origin;
  let crosses = [0, 1].map(|index| direction.cross(cubic[test + index] - origin));

  crosses[0] * crosses[1] >= 0.0
}

/// `SkFindCubicCusp`: where the cubic doubles back on itself, if it does.
fn find_cubic_cusp(cubic: &[Point<f32>; 4]) -> Option<f32> {
  if cubic[0] == cubic[1] || cubic[2] == cubic[3] {
    return None;
  }

  if on_same_side(cubic, 0, 2) || on_same_side(cubic, 2, 0) {
    return None;
  }

  let values = find_cubic_max_curvature(cubic);
  // `calc_cubic_precision`.
  let precision = (distance_squared(cubic[1], cubic[0])
    + distance_squared(cubic[2], cubic[1])
    + distance_squared(cubic[3], cubic[2]))
    * 1e-8;

  values
    .iter()
    .copied()
    .find(|&t| 0.0 < t && t < 1.0 && (eval_cubic_derivative(cubic, t)).length_squared() < precision)
}
