//! The coverage scan converters and edge clipper, reachable by the fuzz targets.

use takumi_core::geometry::{Point, Rect, Size};
use takumi_core::path::Path;

use crate::style::FillRule;

use super::{
  aliased,
  edge::Edge,
  edge_builder::{build_edges, is_convex},
  edge_clipper::{EdgeClipper, Segment},
};

/// The anti-aliased coverage of `path` over a `size` mask.
pub fn fill_path(path: &Path, fill_rule: FillRule, size: Size<u32>) -> Vec<u8> {
  super::fill_path(path, fill_rule, size)
}

/// The aliased coverage of `path` over a `size` mask.
pub fn fill_path_aliased(path: &Path, fill_rule: FillRule, size: Size<u32>) -> Vec<u8> {
  super::fill_path_aliased(path, fill_rule, size)
}

/// Whether the edge builder takes `path` as convex.
pub fn is_path_convex(path: &Path) -> bool {
  is_convex(path)
}

/// How many analytic and aliased edges `path` builds into, clipped to `clip` when given.
pub fn edge_counts(path: &Path, clip: Option<Rect<f32>>) -> (usize, usize) {
  let clipper = clip.map(|clip| EdgeClipper::new(clip, !is_convex(path)));
  let analytic: Vec<Edge> = build_edges(path, clipper.as_ref());
  let aliased: Vec<aliased::Edge> = build_edges(path, clipper.as_ref());

  (analytic.len(), aliased.len())
}

/// The points of each piece `clip` cuts a line, quad, or cubic into, by its point count.
pub fn clip_segment(
  points: &[Point<f32>],
  clip: Rect<f32>,
  can_cull_to_the_right: bool,
) -> Vec<Vec<Point<f32>>> {
  let clipper = EdgeClipper::new(clip, can_cull_to_the_right);
  let mut out = Vec::new();

  match *points {
    [p0, p1] => clipper.clip_line(p0, p1, &mut out),
    [p0, p1, p2] => clipper.clip_quad([p0, p1, p2], &mut out),
    [p0, p1, p2, p3] => clipper.clip_cubic([p0, p1, p2, p3], &mut out),
    _ => {}
  }

  out
    .into_iter()
    .map(|segment| match segment {
      Segment::Line(p0, p1) => vec![p0, p1],
      Segment::Quad(quad) => quad.to_vec(),
      Segment::Cubic(cubic) => cubic.to_vec(),
    })
    .collect()
}
