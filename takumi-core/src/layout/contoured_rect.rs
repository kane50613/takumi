//! Corners of a rectangle whose corners follow `corner-shape`, after Blink's
//! [`ContouredRect`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/platform/geometry/contoured_rect.h)
//! and the radii constraint in
//! [`contoured_border_geometry.cc`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/paint/contoured_border_geometry.cc).

// Follows Blink, under the notice in LICENSE-CHROMIUM.

use std::{
  array::from_fn,
  f32::consts::{FRAC_1_SQRT_2, SQRT_2},
};

use crate::{
  geometry::{PathCommand, Point, Rect, Size},
  layout::border::{BorderProperties, append_shaped_corner},
  style::{Sides, SpacePair, Superellipse},
};

/// Blink's `CornerCurvature` values: `kNotch`, `kRound` and `kStraight`.
const NOTCH: f32 = 1.0 / STRAIGHT;
pub(crate) const ROUND: f32 = 2.0;
const STRAIGHT: f32 = 1000.0;

/// One corner: the curve from `start` to `end` inside the rectangle with `outer` and `center` as
/// its other two vertices, and the superellipse exponent it follows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Corner {
  pub(crate) start: Point<f32>,
  pub(crate) outer: Point<f32>,
  pub(crate) end: Point<f32>,
  pub(crate) center: Point<f32>,
  pub(crate) curvature: f32,
}

impl Corner {
  /// The four corners clockwise from the top-right, as Blink's `TopRightCorner` and its siblings.
  pub(crate) fn of_box(
    origin: Point<f32>,
    size: Size<f32>,
    radii: &Sides<SpacePair<f32>>,
    curvatures: [f32; 4],
  ) -> [Self; 4] {
    // `radii` and `curvatures` go clockwise from the top-left.
    [1, 2, 3, 0].map(|index| {
      let SpacePair { x, y } = radii.0[index];
      let (outer_x, inner_x) = if matches!(index, 1 | 2) {
        (size.width, size.width - x)
      } else {
        (0.0, x)
      };
      let (outer_y, inner_y) = if index >= 2 {
        (size.height, size.height - y)
      } else {
        (0.0, y)
      };
      let on_horizontal = origin + Point::new(inner_x, outer_y);
      let on_vertical = origin + Point::new(outer_x, inner_y);
      let (start, end) = if index % 2 == 1 {
        (on_horizontal, on_vertical)
      } else {
        (on_vertical, on_horizontal)
      };

      Self {
        start,
        outer: origin + Point::new(outer_x, outer_y),
        end,
        center: origin + Point::new(inner_x, inner_y),
        curvature: curvatures[index],
      }
    })
  }

  /// Each corner's curvature, clockwise from the top-left: its shape's exponent, or `round` where
  /// the radius is empty, as Blink's `EffectiveCurvature`.
  pub(crate) fn curvatures(
    radii: &Sides<SpacePair<f32>>,
    shapes: &Sides<Superellipse>,
  ) -> [f32; 4] {
    let mut curvatures = [ROUND; 4];

    for (index, curvature) in curvatures.iter_mut().enumerate() {
      let radius = radii.0[index];

      if radius.x != 0.0 && radius.y != 0.0 {
        *curvature = shapes.0[index].exponent().clamp(NOTCH, STRAIGHT);
      }
    }

    curvatures
  }

  fn v1(&self) -> Point<f32> {
    self.outer - self.start
  }

  fn v2(&self) -> Point<f32> {
    self.end - self.outer
  }

  fn v3(&self) -> Point<f32> {
    self.center - self.end
  }

  /// Whether the corner has no extent along either edge, as Blink's `IsEmpty`.
  fn is_empty(&self) -> bool {
    self.v1().length() == 0.0 || self.v2().length() == 0.0
  }

  /// How far the corner lies inside the `origin` one at its start and end, `edges` being the insets
  /// of the edges there. Blink keeps insets beyond the radius because `FloatRoundedRect` clamps the
  /// inset radii to zero.
  fn insets_from(&self, origin: &Self, edges: [f32; 2]) -> [f32; 2] {
    let inset = |edge: f32, own: Point<f32>, origin: Point<f32>| {
      if edge >= 0.0 && own.length() == 0.0 {
        edge
      } else {
        origin.length() - own.length()
      }
    };

    [
      inset(edges[0], self.v2(), origin.v2()),
      inset(edges[1], self.v3(), origin.v3()),
    ]
  }

  /// Blink's `AlignedToOrigin`: this corner of a rectangle inset from the one `origin` belongs to,
  /// reshaped so the band between them keeps one thickness along the curve.
  fn aligned_to_origin(&self, origin: &Self, edges: [f32; 2]) -> Self {
    if origin.is_empty() || self == origin {
      return *self;
    }

    let [start_radius, end_radius] = [origin.v2(), origin.v3()].map(Point::length);
    let [start_inset, end_inset] = self.insets_from(origin, edges);
    let parameter = origin.curvature.log2();
    let convex_half_corner = 0.5f32.powf(1.0 / parameter.abs().exp2());
    let half_corner = if parameter < 0.0 {
      1.0 - convex_half_corner
    } else {
      convex_half_corner
    };
    let control_point = (half_corner / (SQRT_2 - 1.0) - FRAC_1_SQRT_2).clamp(0.0, 1.0);
    let inset_difference = (end_inset - start_inset).clamp(-start_radius, end_radius);
    let mut start_control = control_point;

    if inset_difference != 0.0 {
      let normal_delta = (start_radius * start_radius + end_radius * end_radius
        - inset_difference * inset_difference)
        .sqrt();
      let normal_x = end_radius * inset_difference + start_radius * normal_delta;
      let normal_y = -start_radius * inset_difference + end_radius * normal_delta;
      let bevel_control =
        start_radius * normal_y / (start_radius * normal_y + end_radius * normal_x);

      start_control = if parameter < 0.0 {
        bevel_control * (2.0 * control_point)
      } else {
        1.0 - (1.0 - bevel_control) * (2.0 * (1.0 - control_point))
      };
    }

    let end_control = 2.0 * control_point - start_control;
    let (v2, v3) = (normalize(origin.v2()), normalize(origin.v3()));
    let normal = |x: f32, y: f32| {
      let unmapped = normalize(Point::new(x * start_radius, y * end_radius));

      v3.scale(unmapped.x) + v2.scale(unmapped.y)
    };
    let start_normal = normal(1.0 - start_control, start_control);
    let end_normal = normal(end_control, 1.0 - end_control);
    let original_outer = self.outer - v3.scale(end_inset) - v2.scale(start_inset);
    let mut start = original_outer + v3.scale(end_radius) + start_normal.scale(start_inset);
    let mut end = original_outer + v2.scale(start_radius) + end_normal.scale(end_inset);
    let start_tangent = Point::new(start_normal.y, -start_normal.x);
    let end_tangent = Point::new(-end_normal.y, end_normal.x);

    if parameter >= 0.0 && start_inset < 0.0 {
      start =
        intersection(start, start + start_tangent, self.outer + v3, self.outer).unwrap_or(start);
    }
    if parameter >= 0.0 && end_inset < 0.0 {
      end = intersection(end, end + end_tangent, self.outer + v2, self.outer).unwrap_or(end);
    }

    if parameter > -1.0 && parameter < 0.0 {
      let outer =
        intersection(start, start + start_tangent, end, end + end_tangent).unwrap_or(start);

      return Self {
        start,
        outer,
        end,
        center: start + (end - outer),
        curvature: ROUND,
      };
    }

    let height = v2.scale((end - start).dot(v2));

    Self {
      start,
      outer: end - height,
      end,
      center: start + height,
      curvature: origin.curvature,
    }
  }

  /// Blink's `AddCurvedCorner`: a line to the corner's start, then its curve to the end.
  fn append_curve(&self, path: &mut Vec<PathCommand>) {
    path.push(PathCommand::LineTo(self.start));

    if self.curvature >= STRAIGHT || self.is_empty() {
      path.extend([self.outer, self.end].map(PathCommand::LineTo));
      return;
    }

    append_shaped_corner(
      path,
      Superellipse(self.curvature.log2()),
      self.center,
      self.v1(),
      self.start - self.center,
    );
  }

  /// The corner's curve as segments from start to end.
  fn segments(&self) -> Vec<Segment> {
    let mut commands = Vec::new();
    let mut current = self.start;

    self.append_curve(&mut commands);
    commands
      .into_iter()
      .filter_map(|command| {
        let segment = match command {
          PathCommand::LineTo(end) if end != current => Segment::line(current, end),
          PathCommand::CubicTo(c1, c2, end) => Segment {
            points: [current, c1, c2, end],
            is_line: false,
          },
          _ => return None,
        };

        current = segment.points[3];
        Some(segment)
      })
      .collect()
  }

  /// Blink's `MapPoint`: `(x, y)` in the unit square whose origin is the center.
  fn map(&self, x: f32, y: f32) -> Point<f32> {
    self.center + self.v1().scale(x) + (self.start - self.center).scale(y)
  }

  fn bounding_box(&self) -> Rect<f32> {
    bounds(&[self.start, self.end])
  }

  /// Blink's `ComputeHullQuad`: the curve's hull, cut by the tangent at its half point.
  fn hull(&self) -> [Point<f32>; 4] {
    let half = 0.5f32.powf(1.0 / self.curvature);
    let half = self.map(half, half);
    let tangent_end = half + Point::new(self.outer.y - half.y, half.x - self.outer.x);
    let cut = |end| intersection(half, tangent_end, end, self.center).unwrap_or(self.center);

    [self.start, cut(self.start), cut(self.end), self.end]
  }

  /// The same corner traversed from end to start, as Blink's `Reverse`.
  fn reverse(&self) -> Self {
    Self {
      start: self.end,
      end: self.start,
      ..*self
    }
  }

  /// The concave corner as the convex one mirrored across its chord, as Blink's `Inverse`.
  fn inverse(&self) -> Self {
    Self {
      outer: self.center,
      center: self.outer,
      curvature: 1.0 / self.curvature,
      ..*self
    }
  }

  /// Blink's `QuadraticControlPoint`: the control point of the quadratic closest to the curve.
  fn quadratic_control_point(&self) -> Point<f32> {
    if self.curvature < 1.0 {
      return self.inverse().quadratic_control_point();
    }
    if self.curvature >= ROUND {
      return self.outer;
    }

    let normalized = 2.0 * 0.5f32.powf(1.0 / self.curvature) - 0.5;

    self.map(normalized, normalized)
  }
}

/// The smallest rectangle around `points`.
fn bounds(points: &[Point<f32>]) -> Rect<f32> {
  Rect::from_points(points).unwrap_or(Rect::ZERO)
}

fn boxes_intersect(a: &Rect<f32>, b: &Rect<f32>) -> bool {
  a.left.max(b.left) < a.right.min(b.right) && a.top.max(b.top) < a.bottom.min(b.bottom)
}

/// How far to scale every radius so that no two opposite concave corners overlap, as Blink's
/// `RadiiConstraintFactorForOppositeCorners` decides for each diagonal.
pub(crate) fn opposite_corners_factor(corners: &[Corner; 4]) -> f32 {
  let [top_right, bottom_right, bottom_left, top_left] = corners;

  opposite_pair_factor(top_left, bottom_right).min(opposite_pair_factor(bottom_left, top_right))
}

/// Blink's `SolveOptimalHullScale`: the largest scale, to within 0.05, at which the hulls of `a` and
/// `b` scaled about their outer corners stop intersecting.
fn opposite_pair_factor(a: &Corner, b: &Corner) -> f32 {
  /// Blink shrinks the hulls by this much before calling them touching, to ignore floating-point
  /// noise.
  const NEAR_TOUCHING_SCALE: f32 = 1.0 - 5.0 * f32::EPSILON;

  if !boxes_intersect(&a.bounding_box(), &b.bounding_box()) {
    return 1.0;
  }

  let (hull_a, hull_b) = (a.hull(), b.hull());
  let intersect_at = |scale: f32| {
    quads_intersect(
      &hull_a.map(|point| a.outer.lerp(point, scale)),
      &hull_b.map(|point| b.outer.lerp(point, scale)),
    )
  };

  if !intersect_at(1.0) || !intersect_at(NEAR_TOUCHING_SCALE) {
    return 1.0;
  }

  let (mut min, mut max) = (0.0, 1.0);

  while max - min > 0.05 {
    let middle = (min + max) / 2.0;

    if intersect_at(middle) {
      max = middle;
    } else {
      min = middle;
    }
  }
  min
}

/// Where the lines through `a`–`b` and `c`–`d` cross, as gfx's `LineF::IntersectionWith`.
fn intersection(a: Point<f32>, b: Point<f32>, c: Point<f32>, d: Point<f32>) -> Option<Point<f32>> {
  let (ab, cd) = (b - a, d - c);
  let denominator = ab.cross(cd);

  if denominator == 0.0 {
    return None;
  }

  let param = (c - a).cross(cd) / denominator;

  Some(Point {
    x: a.x + ab.x * param,
    y: a.y + ab.y * param,
  })
}

/// gfx's `QuadF::IntersectsQuad` for convex quads.
fn quads_intersect(a: &[Point<f32>; 4], b: &[Point<f32>; 4]) -> bool {
  !fully_outside_one_edge(a, b) && !fully_outside_one_edge(b, a)
}

/// gfx's `QuadF::FullyOutsideOneEdge`: whether `other` lies left of or on one edge of `quad`.
fn fully_outside_one_edge(quad: &[Point<f32>; 4], other: &[Point<f32>; 4]) -> bool {
  let next = if counter_clockwise(quad) { 3 } else { 1 };

  (0..4).any(|index| {
    let base = quad[index];
    let edge = quad[(index + next) % 4] - base;

    other.iter().all(|&point| edge.cross(point - base) < 0.0)
  })
}

/// gfx's `QuadF::IsCounterClockwise`, in screen coordinates with y pointing down.
fn counter_clockwise(quad: &[Point<f32>; 4]) -> bool {
  let [p1, p2, p3, p4] = *quad;
  let p24 = f64::from(p2.y - p4.y);
  let p31 = f64::from(p3.y - p1.y);

  f64::from(p1.x) * p24 + f64::from(p2.x) * p31 < f64::from(p3.x) * p24 + f64::from(p4.x) * p31
}

fn normalize(v: Point<f32>) -> Point<f32> {
  let length = v.length();

  if length == 0.0 {
    v
  } else {
    v.scale(1.0 / length)
  }
}

/// Whether a box with `radii` and `curvatures` is a plain rounded rectangle, as Blink's
/// `HasRoundCurvature`: every corner is round, or none is rounded at all.
pub(crate) fn has_round_curvature(radii: &Sides<SpacePair<f32>>, curvatures: [f32; 4]) -> bool {
  curvatures.iter().all(|&curvature| curvature == ROUND)
    || radii
      .0
      .iter()
      .all(|radius| radius.x == 0.0 && radius.y == 0.0)
}

/// One piece of a corner curve as a cubic, whose control points lie on it where it is a line.
#[derive(Debug, Clone, Copy)]
struct Segment {
  points: [Point<f32>; 4],
  is_line: bool,
}

impl Segment {
  fn line(start: Point<f32>, end: Point<f32>) -> Self {
    Self {
      points: [
        start,
        start.lerp(end, 1.0 / 3.0),
        start.lerp(end, 2.0 / 3.0),
        end,
      ],
      is_line: true,
    }
  }

  /// The two halves at `t`, by de Casteljau subdivision.
  fn split(&self, t: f32) -> [Self; 2] {
    let [p0, p1, p2, p3] = self.points;
    let (p01, p12, p23) = (p0.lerp(p1, t), p1.lerp(p2, t), p2.lerp(p3, t));
    let (p012, p123) = (p01.lerp(p12, t), p12.lerp(p23, t));
    let middle = p012.lerp(p123, t);

    [[p0, p01, p012, middle], [middle, p123, p23, p3]].map(|points| Self { points, ..*self })
  }

  fn at(&self, t: f32) -> Point<f32> {
    let [start, c1, c2, end] = self.points;
    let u = 1.0 - t;

    if self.is_line {
      return start.lerp(end, t);
    }
    start.scale(u * u * u)
      + c1.scale(3.0 * u * u * t)
      + c2.scale(3.0 * u * t * t)
      + end.scale(t * t * t)
  }

  /// Where the increasing `measure` reaches zero: 0 when it starts at or above zero, 1 when it never
  /// does.
  fn crossing(&self, measure: impl Fn(Point<f32>) -> f32) -> f32 {
    if measure(self.points[0]) >= 0.0 {
      return 0.0;
    }
    if measure(self.points[3]) < 0.0 {
      return 1.0;
    }

    let (mut low, mut high) = (0.0, 1.0);

    for _ in 0..32 {
      let middle = (low + high) / 2.0;

      if measure(self.at(middle)) >= 0.0 {
        high = middle;
      } else {
        low = middle;
      }
    }
    high
  }

  fn command(&self) -> PathCommand {
    let [_, c1, c2, end] = self.points;

    if self.is_line {
      PathCommand::LineTo(end)
    } else {
      PathCommand::CubicTo(c1, c2, end)
    }
  }
}

/// The corner of an inset rectangle after Blink's `AddContouredRect` subtracts the
/// [border-aligned corner clip-out path](https://drafts.csswg.org/css-borders-4/#border-aligned-corner-clip-out-path),
/// empty when it stays square.
fn inset_corner(origin: &Corner, target: &Corner, edges: [f32; 2]) -> Vec<Segment> {
  let [start_radius, end_radius] = [origin.v2(), origin.v3()].map(Point::length);

  if start_radius == 0.0 || end_radius == 0.0 || origin.curvature >= STRAIGHT {
    return Vec::new();
  }

  let [start_inset, end_inset] = target.insets_from(origin, edges);
  let inset_difference = end_inset - start_inset;

  if origin.curvature <= 1.0
    && (inset_difference <= -start_radius || inset_difference >= end_radius)
  {
    return Vec::new();
  }

  let aligned = target.aligned_to_origin(origin, edges);
  let (along_start, along_end) = (normalize(origin.v1()), normalize(origin.v2()));
  let segments = if origin.curvature <= NOTCH {
    vec![
      Segment::line(aligned.start, aligned.center),
      Segment::line(aligned.center, aligned.end),
    ]
  } else {
    aligned.segments()
  };

  segments
    .iter()
    .filter_map(|segment| {
      // Past the start edge, and still inside the end edge.
      let from = segment.crossing(|point| (point - target.outer).dot(along_end));
      let to = segment.crossing(|point| (point - target.outer).dot(along_start));

      (from < to).then(|| segment.split(from)[1].split((to - from) / (1.0 - from))[0])
    })
    .collect()
}

/// The corners of a rectangle and of `inner` inside it, whose radii shrink by the insets, each with
/// the insets of the edges at its start and end.
fn inset_corners(
  offset: Point<f32>,
  size: Size<f32>,
  radii: &Sides<SpacePair<f32>>,
  curvatures: [f32; 4],
  inner: Rect<f32>,
) -> [(Corner, Corner, [f32; 2]); 4] {
  let insets = Rect {
    left: inner.left - offset.x,
    top: inner.top - offset.y,
    right: offset.x + size.width - inner.right,
    bottom: offset.y + size.height - inner.bottom,
  };
  let mut border = BorderProperties {
    radius: *radii,
    ..BorderProperties::default()
  };

  border.expand_by(insets.map(|inset| -inset));

  let inner_size = Size::new(inner.width().max(0.0), inner.height().max(0.0));
  let origin = Corner::of_box(offset, size, radii, curvatures);
  let target = Corner::of_box(inner.top_left(), inner_size, &border.radius, curvatures);
  let edges = [insets.top, insets.right, insets.bottom, insets.left];

  from_fn(|index| {
    (
      origin[index],
      target[index],
      [edges[index], edges[(index + 1) % 4]],
    )
  })
}

/// An inset contoured rectangle, as Blink's `AddContouredRect` draws it.
pub(crate) fn append_inset_contour(
  origin_offset: Point<f32>,
  origin_size: Size<f32>,
  radii: &Sides<SpacePair<f32>>,
  curvatures: [f32; 4],
  target: Rect<f32>,
  path: &mut Vec<PathCommand>,
) {
  let corners = inset_corners(origin_offset, origin_size, radii, curvatures, target);

  for (index, (origin, target, edges)) in corners.iter().enumerate() {
    let pieces = inset_corner(origin, target, *edges);
    let start = pieces.first().map_or(target.outer, |piece| piece.points[0]);

    path.push(if index == 0 {
      PathCommand::MoveTo(start)
    } else {
      PathCommand::LineTo(start)
    });
    path.extend(pieces.iter().map(Segment::command));
  }
  path.push(PathCommand::Close);
}

/// The corners of `inner` inside the `origin_size` border box, aligned to the border box's, as
/// Blink's `ContouredRect` hands out the corners of a rectangle with an origin.
pub(crate) fn aligned_inset_corners(
  origin_size: Size<f32>,
  radii: &Sides<SpacePair<f32>>,
  curvatures: [f32; 4],
  inner: Rect<f32>,
) -> [Corner; 4] {
  inset_corners(Point::ZERO, origin_size, radii, curvatures, inner)
    .map(|(origin, inner, edges)| inner.aligned_to_origin(&origin, edges))
}

/// A side's corner: the outer border edge's, the inner edge's aligned to it, and where the inner
/// edge's rectangle has its corner.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CornerInfo {
  pub(crate) outer: Corner,
  pub(crate) inner: Corner,
  pub(crate) unadjusted_inner_edge: Point<f32>,
}

impl CornerInfo {
  /// Blink's `ExtendInnerCornerToIncludePaddingEdgeIfNeeded`: grows the inner corner inward so it
  /// reaches the padding edge when the border is wider than the radius.
  fn extend_inner(&mut self) {
    if self.outer.start == self.outer.end || self.outer.curvature >= STRAIGHT {
      return;
    }

    let direction = normalize(self.inner.v2());
    let unadjusted = self.unadjusted_inner_edge - self.outer.outer;
    let reach = Point::new(unadjusted.x * direction.x, unadjusted.y * direction.y).length();
    let adjusted = direction.scale(reach.max(self.inner.v2().length()));

    self.inner.end = self.inner.outer + adjusted;
    self.inner.center = self.inner.start + adjusted;
  }

  fn reverse(&self) -> Self {
    Self {
      outer: self.outer.reverse(),
      inner: self.inner.reverse(),
      ..*self
    }
  }
}

/// One clip a side paints under.
pub(crate) struct SideClip {
  pub(crate) path: Vec<PathCommand>,
  /// Whether the clip keeps what lies outside the path.
  pub(crate) out: bool,
  pub(crate) antialias: bool,
}

fn polygon<const N: usize>(points: [Point<f32>; N]) -> Vec<PathCommand> {
  let mut path = Vec::from(points.map(PathCommand::LineTo));

  path[0] = PathCommand::MoveTo(points[0]);
  path.push(PathCommand::Close);
  path
}

/// The union of the inner corners' boxes and the rectangle between their unadjusted corners, as
/// Blink's `UnionInnerCornersAndEdge`.
fn inner_corners_and_edge(a: &CornerInfo, b: &CornerInfo) -> Rect<f32> {
  bounds(&[
    a.inner.start,
    a.inner.end,
    b.inner.start,
    b.inner.end,
    a.unadjusted_inner_edge,
    b.unadjusted_inner_edge,
  ])
}

/// Blink's `ClipOutHalfCornerWithMiter`: cuts away the half of `corners[0]` the adjacent side
/// owns past the miter.
fn clip_out_half_corner(corners: [&CornerInfo; 4], antialias: bool) -> SideClip {
  let [slice, other, opposite, adjacent] = corners;
  let (opposite, adjacent) = (opposite.outer.outer, adjacent.outer.outer);
  let (miter_start, miter_end) = (slice.outer.outer, slice.unadjusted_inner_edge);
  let tangent_end = if other.inner.curvature < 1.0 {
    other.inner.quadratic_control_point()
  } else {
    other.inner.start
  };
  let other_box = other.inner.bounding_box();
  let tangent_hit =
    intersection(other.inner.end, tangent_end, miter_start, miter_end).filter(|hit| {
      (other_box.left..=other_box.right).contains(&hit.x)
        && (other_box.top..=other_box.bottom).contains(&hit.y)
    });
  let path = if let Some(hit) = tangent_hit {
    let across = intersection(
      other.inner.end,
      tangent_end,
      other.outer.outer,
      other.outer.start,
    )
    .unwrap_or(other.inner.center);

    polygon([
      miter_start,
      hit,
      across,
      opposite,
      adjacent,
      slice.outer.start,
    ])
  } else {
    let offset = miter_end - miter_start;
    let hypot = intersection(miter_start, miter_end, opposite + offset, adjacent + offset);

    polygon([
      miter_start - offset,
      hypot.unwrap_or(opposite),
      adjacent + offset,
      adjacent - offset,
    ])
  };

  SideClip {
    path,
    out: true,
    antialias,
  }
}

/// Blink's `ClipBorderSidePolygonFromCorners`: the clips a side between `corners[0]` and
/// `corners[1]` paints under, `corners[2]` and `corners[3]` being the opposite side's.
pub(crate) fn side_clips_from_corners(
  [mut first, mut second, third, fourth]: [CornerInfo; 4],
  first_antialias: bool,
  second_antialias: bool,
  width_vector: Point<f32>,
  needs_miters: bool,
) -> Vec<SideClip> {
  let edge = inner_corners_and_edge(&first, &second);
  let opposite = inner_corners_and_edge(&third, &fourth);
  let contains = |area: &Rect<f32>, corner: &CornerInfo| {
    let point = corner.unadjusted_inner_edge;

    (area.left..area.right).contains(&point.x) && (area.top..area.bottom).contains(&point.y)
  };
  let meets_opposite = boxes_intersect(&edge, &opposite)
    || contains(&edge, &third)
    || contains(&edge, &fourth)
    || contains(&opposite, &first)
    || contains(&opposite, &second);
  let path = if meets_opposite {
    let (start, end) = (&first.outer, &second.outer);
    let mut path = vec![
      PathCommand::MoveTo(start.outer),
      PathCommand::LineTo(start.start),
    ];

    first.inner.append_curve(&mut path);
    path.extend([start.end + width_vector, end.start + width_vector].map(PathCommand::LineTo));
    second.inner.append_curve(&mut path);
    path.extend([end.end, end.outer].map(PathCommand::LineTo));
    path.push(PathCommand::Close);
    path.extend(polygon([
      end.outer,
      start.outer,
      start.outer + width_vector,
      end.outer + width_vector,
    ]));
    path
  } else {
    polygon([
      Point::new(opposite.left, opposite.top),
      Point::new(opposite.right, opposite.top),
      Point::new(opposite.right, opposite.bottom),
      Point::new(opposite.left, opposite.bottom),
    ])
  };
  let mut clips = vec![SideClip {
    path,
    out: !meets_opposite,
    antialias: meets_opposite,
  }];

  if needs_miters {
    first.extend_inner();
    second.extend_inner();
    second = second.reverse();
    clips.push(clip_out_half_corner(
      [&first, &second, &third, &fourth],
      first_antialias,
    ));
    clips.push(clip_out_half_corner(
      [&second, &first, &fourth, &third],
      second_antialias,
    ));
  }
  clips
}
