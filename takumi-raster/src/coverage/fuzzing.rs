//! The coverage scan converters and edge clipper, reachable by the fuzz targets.

use takumi_core::geometry::{Point, Rect, Size};
use takumi_core::path::Path;

use crate::style::FillRule;

use super::{
  aliased,
  convexity::is_convex,
  scan,
  segments::{Clip, add},
};

/// The anti-aliased coverage of `path` over a `size` mask.
pub fn fill_path(path: &Path, fill_rule: FillRule, size: Size<u32>) -> Vec<u8> {
  super::fill_path(path, fill_rule, size)
}

/// The aliased coverage of `path` over a `size` mask.
pub fn fill_path_aliased(path: &Path, fill_rule: FillRule, size: Size<u32>) -> Vec<u8> {
  super::fill_path_aliased(path, fill_rule, size)
}

/// How many analytic and aliased edges `path` builds into, clipped to `clip` when given.
pub fn edge_counts(path: &Path, clip: Option<Rect<f32>>) -> (usize, usize) {
  let clip = clip.map(|rect| Clip {
    rect,
    can_cull_to_the_right: !is_convex(path),
  });

  (
    scan::build_edges(path, clip).len(),
    aliased::build_edges(path, clip).len(),
  )
}

/// The points of each piece `clip` cuts a line, quad, or cubic into, by its point count.
pub fn clip_segment(
  points: &[Point<f32>],
  clip: Rect<f32>,
  can_cull_to_the_right: bool,
) -> Vec<Vec<Point<f32>>> {
  let clip = Some(Clip {
    rect: clip,
    can_cull_to_the_right,
  });
  let mut pieces = Vec::new();
  let mut out = |points: &[Point<f32>]| pieces.push(points.to_vec());

  match *points {
    [p0, p1] => add([p0, p1], clip, &mut out),
    [p0, p1, p2] => add([p0, p1, p2], clip, &mut out),
    [p0, p1, p2, p3] => add([p0, p1, p2, p3], clip, &mut out),
    _ => {}
  }

  pieces
}
