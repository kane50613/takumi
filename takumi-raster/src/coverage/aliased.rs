//! Aliased path fills: Skia's `SkScan::FillPath` (`src/core/SkScan_Path.cpp`), walking the
//! `SkEdge`, `SkQuadraticEdge`, and `SkCubicEdge` of `src/core/SkEdge.cpp`. A convex path walks
//! through `walk_edges` too, where Skia takes `walk_simple_edges`, which fills the same spans.
//! Vertical lines also skip `SkBasicEdgeBuilder::combineVertical`, and the unmerged edges walk to
//! the same spans.

use std::{iter, mem};

use crate::style::FillRule;
use takumi_core::{geometry::Rect, path::Path};

use super::{
  convexity::is_convex,
  edge::{
    Curve, FDot6, Fixed, fdot6_div, fdot6_round, fdot6_to_fixed, fixed_mul, fixed_to_fdot6,
    left_shift, round_to_int, to_fdot6,
  },
  segments::{Clip, segments},
  target::IntBounds,
};

/// `kConservativeRoundBias` in `SkScan_Path.cpp`.
const CONSERVATIVE_ROUND_BIAS: f64 = 0.5 + 1.5 / 64.0;

/// `clip_to_limit`: edges are 16.16 fixed point, so the clip stays within this many pixels.
const CLIP_LIMIT: i32 = 32767 >> 1;

/// Fills `path` by `fill_rule` into `mask`, `bounds`' width wide, setting covered pixels to 255.
#[cfg_attr(target_arch = "wasm32", inline(never), optimize(speed))]
pub(super) fn fill_path(path: &Path, fill_rule: FillRule, bounds: IntBounds, mask: &mut [u8]) {
  let clip = bounds.intersect(IntBounds {
    left: -CLIP_LIMIT,
    top: -CLIP_LIMIT,
    right: CLIP_LIMIT,
    bottom: CLIP_LIMIT,
  });
  let ir = conservative_round_out(path.bounds());

  if ir.is_empty() || clip.is_empty() {
    return;
  }

  let cut = (!clip.contains(ir))
    .then(|| clip.to_rect())
    .flatten()
    .map(|rect| Clip {
      rect,
      can_cull_to_the_right: !is_convex(path),
    });
  let mut edges = build_edges(path, cut);

  edges.sort_by_key(|edge| (edge.rows.first_y, edge.rows.x));

  let rows = ir.intersect(clip);
  let mut span = |left: i32, y: i32, right: i32| {
    let left = left.max(clip.left);
    let right = right.min(clip.right);

    if left < right {
      let row = (y - bounds.top) as usize * bounds.width() as usize;

      mask[row + (left - bounds.left) as usize..row + (right - bounds.left) as usize].fill(255);
    }
  };

  walk_edges(
    edges,
    fill_rule,
    rows.top,
    rows.bottom,
    clip.right,
    &mut span,
  );
}

/// `conservative_round_to_int`: `bounds` rounded out a little past `SkRect::round`.
fn conservative_round_out(bounds: Rect<f32>) -> IntBounds {
  let down = |value: f32| (f64::from(value) - CONSERVATIVE_ROUND_BIAS).ceil() as i32;
  let up = |value: f32| (f64::from(value) + CONSERVATIVE_ROUND_BIAS).floor() as i32;

  IntBounds {
    left: down(bounds.left),
    top: down(bounds.top),
    right: up(bounds.right),
    bottom: up(bounds.bottom),
  }
}

/// `walk_edges`: the spans between `edges` on each row from `start_y` to `stop_y`, handed to
/// `span` as `left, y, right`, with an interval left open at `right_clip` closed there.
fn walk_edges(
  edges: Vec<Edge>,
  fill_rule: FillRule,
  start_y: i32,
  stop_y: i32,
  right_clip: i32,
  span: &mut impl FnMut(i32, i32, i32),
) {
  let winding_mask = if fill_rule == FillRule::EvenOdd {
    1
  } else {
    -1
  };
  let mut pending = edges.into_iter().peekable();
  let mut active: Vec<Edge> = Vec::new();
  let mut y = start_y;

  while y < stop_y {
    // The list stays sorted by x, ties in the order they arrived, as Skia's `insert_new_edges` and
    // `backward_insert_edge_based_on_x` keep it: the edges that crossed move back, then the
    // arrivals merge in.
    for index in 1..active.len() {
      let mut at = index;

      while at > 0 && active[at - 1].rows.x > active[at].rows.x {
        active.swap(at - 1, at);
        at -= 1;
      }
    }

    let mut arrivals: Vec<Edge> =
      iter::from_fn(|| pending.next_if(|edge| edge.rows.first_y <= y)).collect();

    if !arrivals.is_empty() {
      arrivals.sort_by_key(|edge| edge.rows.x);
      active = merge_by_x(mem::take(&mut active), arrivals);
    }

    let mut winding = 0;
    let mut left = 0;

    for edge in &active {
      let x = round_to_int(edge.rows.x);

      if winding & winding_mask == 0 {
        left = x;
      }

      winding += edge.winding;

      if winding & winding_mask == 0 && x > left {
        span(left, y, x);
      }
    }

    if winding & winding_mask != 0 {
      span(left, y, right_clip);
    }

    active.retain_mut(|edge| edge.advance(y));
    y += 1;
  }
}

/// `survivors` and `arrivals`, each sorted by x, merged into one list sorted by x with a survivor
/// ahead of an arrival at the same x.
fn merge_by_x(survivors: Vec<Edge>, arrivals: Vec<Edge>) -> Vec<Edge> {
  let mut merged = Vec::with_capacity(survivors.len() + arrivals.len());
  let mut arrivals = arrivals.into_iter().peekable();

  for survivor in survivors {
    while let Some(arrival) = arrivals.next_if(|arrival| arrival.rows.x < survivor.rows.x) {
      merged.push(arrival);
    }

    merged.push(survivor);
  }

  merged.extend(arrivals);

  merged
}

/// `SkEdge`: a monotonic piece of the outline stepped one row at a time.
pub(super) struct Edge {
  rows: Rows,
  winding: i32,
  /// None for a line.
  curve: Option<Curve>,
}

/// The line an edge steps along now: its x at the center of its first row, its slope, and its
/// rows.
#[derive(Default)]
struct Rows {
  x: Fixed,
  dx: Fixed,
  first_y: i32,
  last_y: i32,
}

impl Rows {
  /// The line through `(x0, y0)` and `(x1, y1)`, with `y0 <= y1`, as `SkEdge::setLine` steps it.
  /// None where it crosses no row center.
  fn new(x0: FDot6, y0: FDot6, x1: FDot6, y1: FDot6) -> Option<Self> {
    let top = fdot6_round(y0);
    let bottom = fdot6_round(y1);

    if top == bottom {
      return None;
    }

    let slope = fdot6_div(x1 - x0, y1 - y0);
    // `SkEdge_Compute_DY`.
    let dy = left_shift(top, 6) + 32 - y0;

    Some(Self {
      x: fdot6_to_fixed(x0.wrapping_add(fixed_mul(slope, dy))),
      dx: slope,
      first_y: top,
      last_y: bottom - 1,
    })
  }
}

impl Edge {
  /// Moves onto the curve's next line that crosses a row center, false where none is left.
  fn next_segment(&mut self) -> bool {
    while let Some(curve) = &mut self.curve
      && curve.segments > 0
    {
      let from = curve.at.map(fixed_to_fdot6);
      let to = curve.step().map(fixed_to_fdot6);

      if let Some(rows) = Rows::new(from.x, from.y, to.x, to.y) {
        self.rows = rows;
        return true;
      }
    }

    false
  }

  /// Steps past row `y`, false once the edge ends there.
  fn advance(&mut self, y: i32) -> bool {
    if self.rows.last_y != y {
      self.rows.x = self.rows.x.wrapping_add(self.rows.dx);
      return true;
    }

    self.next_segment()
  }
}

/// The edges of `path` in the order it draws them.
pub(super) fn build_edges(path: &Path, clip: Option<Clip>) -> Vec<Edge> {
  let mut edges = Vec::with_capacity(path.points().len());

  segments(path, clip, &mut |points| {
    if let [start, end] = *points {
      // `SkEdge::setLine`.
      let (mut start, mut end) = (to_fdot6(start, 0), to_fdot6(end, 0));
      let mut winding = 1;

      if start.y > end.y {
        mem::swap(&mut start, &mut end);
        winding = -1;
      }

      edges.extend(Rows::new(start.x, start.y, end.x, end.y).map(|rows| Edge {
        rows,
        winding,
        curve: None,
      }));
    } else if let Some((curve, winding)) = Curve::new(points, 0) {
      let mut edge = Edge {
        rows: Rows::default(),
        winding: winding.into(),
        curve: Some(curve),
      };

      if edge.next_segment() {
        edges.push(edge);
      }
    }
  });

  edges
}
