//! Skia's analytic anti-aliasing scan converter, `SkScan::AAAFillPath` and its walks in
//! `src/core/SkScan_AAAPath.cpp`, writing A8 coverage. Each horizontal strip between consecutive
//! scan lines is a set of trapezoids whose exact pixel coverage is computed from the edges'
//! slopes, so no supersampling is involved.

use smallvec::SmallVec;
use takumi_core::{geometry::Rect, path::Path};

use crate::style::FillRule;

use super::{
  convexity::is_convex,
  edge::{
    ACCURACY, Edge, FIXED_ONE, Fixed, MAX_S32, MIN_S32, ceil_to_fixed, ceil_to_int, fixed_mul,
    floor_to_fixed, floor_to_int, int_to_fixed, left_shift, round_to_int,
  },
  segments::{Clip, segments},
  target::{IntBounds, Target, snap_alpha},
};

/// The `nullptr` of the index-linked edge list.
const NONE: u32 = u32::MAX;

/// `trapezoid_to_alpha`: the alpha of a trapezoid of height 1.
const fn trapezoid_to_alpha(l1: Fixed, l2: Fixed) -> u8 {
  (((l1 + l2) / 2) >> 8) as u8
}

/// `partial_triangle_to_alpha`: the alpha of the right triangle `(a, a * b)`.
const fn partial_triangle_to_alpha(a: Fixed, b: Fixed) -> u8 {
  (((a >> 11) * (a >> 11) * (b >> 11)) >> 8) as u8
}

/// `get_partial_alpha(SkAlpha, SkAlpha)`.
const fn partial_alpha(alpha: u8, full_alpha: u8) -> u8 {
  ((alpha as i32 * full_alpha as i32) >> 8) as u8
}

/// `fixed_to_alpha`.
const fn fixed_to_alpha(value: Fixed) -> u8 {
  round_to_int(0xFF * value) as u8
}

/// `approximate_intersection`: a coarse x where `(l1, y)-(r1, y + 1)` crosses `(l2, y)-(r2, y + 1)`.
fn approximate_intersection(l1: Fixed, r1: Fixed, l2: Fixed, r2: Fixed) -> Fixed {
  (l1.min(r1).max(l2.min(r2)) + l1.max(r1).min(l2.max(r2))) / 2
}

/// One side of a strip: its x at the top and bottom of the row, and `fDY` of its edge.
#[derive(Clone, Copy)]
struct Side {
  upper: Fixed,
  lower: Fixed,
  dy: Fixed,
}

impl Side {
  const fn upright(x: Fixed) -> Self {
    Self {
      upper: x,
      lower: x,
      dy: 0,
    }
  }

  fn rightward(self) -> Self {
    Self {
      upper: self.upper.min(self.lower),
      lower: self.upper.max(self.lower),
      dy: self.dy,
    }
  }

  /// Takes what lies beyond the side off the pixels it crosses, `compute_alpha_below_line` for a
  /// left side at the start of `alphas` and `compute_alpha_above_line` for a right one at its end.
  #[inline]
  fn cut(self, alphas: &mut [u8], full_alpha: u8, is_right: bool) {
    let start = floor_to_fixed(self.upper);
    let count = ceil_to_int(self.lower - start) as usize;
    let first = FIXED_ONE - (self.upper - start);
    let last = self.lower - start - int_to_fixed(count as i32 - 1);
    // The extent within the pixel that loses most, and within the one that loses least.
    let (near, far) = if is_right {
      (last, first)
    } else {
      (first, last)
    };
    let len = alphas.len();
    let mut lose = |index: usize, alpha: u8| {
      let index = if is_right { len - 1 - index } else { index };

      alphas[index] = alphas[index].saturating_sub(alpha);
    };

    match count {
      0 => return,
      1 => {
        let alpha = trapezoid_to_alpha(FIXED_ONE - near, far);

        return lose(0, partial_alpha(alpha, full_alpha));
      }
      2 => lose(1, partial_triangle_to_alpha(far, self.dy)),
      _ => {
        let height = fixed_mul(far, self.dy);
        let mut alpha = height.saturating_add(self.dy >> 1);

        lose(count - 1, (fixed_mul(far, height) >> 9) as u8);
        for index in (1..count - 1).rev() {
          lose(index, (alpha >> 8) as u8);
          alpha = alpha.saturating_add(self.dy);
        }
      }
    }
    lose(
      0,
      full_alpha.wrapping_sub(partial_triangle_to_alpha(near, self.dy)),
    );
  }
}

impl Target {
  /// `blit_aaa_trapezoid_row`. `shared` tells that another strip may cover the same pixels of a
  /// whole row, so that the coverage must add up.
  fn slanted(&mut self, y: i32, left: Side, right: Side, full_alpha: u8, shared: bool) {
    let x = floor_to_int(left.upper);
    let len = ceil_to_int(right.lower) - x;

    if len == 1 {
      let alpha = trapezoid_to_alpha(right.upper - left.upper, right.lower - left.lower);

      return self.single(x, y, alpha, full_alpha, shared);
    }

    let mut alphas: SmallVec<[u8; 32]> = SmallVec::from_elem(full_alpha, len.max(0) as usize);

    left.cut(&mut alphas, full_alpha, false);
    right.cut(&mut alphas, full_alpha, true);
    if full_alpha == 0xFF && !shared && !self.small {
      self.store_each(x, y, &alphas);
    } else {
      self.add_each(x, y, &alphas);
    }
  }

  /// `blit_single_alpha`.
  #[inline]
  fn single(&mut self, x: i32, y: i32, alpha: u8, full_alpha: u8, shared: bool) {
    if full_alpha == 0xFF && !shared {
      self.pixel(x, y, alpha, true);
    } else {
      self.pixel(x, y, partial_alpha(alpha, full_alpha), false);
    }
  }

  /// The part of a trapezoid between a slanted side and the whole pixels that start or end at
  /// `join`.
  #[inline]
  fn beside(&mut self, y: i32, side: Side, join: Fixed, full_alpha: u8, shared: bool) {
    let is_right = side.upper >= join;
    let start = floor_to_fixed(side.upper);
    let x = floor_to_int(start);

    match ceil_to_int(side.lower - start) {
      1 => {
        let alpha = trapezoid_to_alpha((join - side.upper).abs(), (join - side.lower).abs());

        self.single(x, y, alpha, full_alpha, shared);
      }
      2 => {
        let first = partial_triangle_to_alpha(start + FIXED_ONE - side.upper, side.dy);
        let last = partial_triangle_to_alpha(side.lower - start - FIXED_ONE, side.dy);
        // `blit_two_alphas`, whose alphas wrap where rounding passes a partial row's.
        let (first, last) = if is_right {
          (full_alpha.wrapping_sub(first), last)
        } else {
          (first, full_alpha.wrapping_sub(last))
        };
        let replace = full_alpha == 0xFF && !shared && !self.small;

        self.pixel(x, y, first, replace);
        self.pixel(x + 1, y, last, replace);
      }
      _ => {
        let join = Side::upright(join);
        let (left, right) = if is_right { (join, side) } else { (side, join) };

        self.slanted(y, left, right, full_alpha, shared);
      }
    }
  }

  /// `blit_trapezoid_row`.
  #[inline]
  fn trapezoid(&mut self, y: i32, mut left: Side, mut right: Side, full_alpha: u8, shared: bool) {
    let y = y - self.origin.1;
    if !(0..self.size.height).contains(&y) || left.upper > right.upper {
      return;
    }
    // Edges only cross here through precision loss, so a coarse intersection is enough.
    if left.lower > right.lower {
      left.lower = approximate_intersection(left.upper, left.lower, right.upper, right.lower);
      right.lower = left.lower;
    }
    if left.upper == right.upper && left.lower == right.lower {
      return;
    }

    if self.origin.0 != 0 {
      let offset = int_to_fixed(self.origin.0);
      left.upper -= offset;
      left.lower -= offset;
      right.upper -= offset;
      right.lower -= offset;
    }
    let (left, right) = (left.rightward(), right.rightward());
    let join_left = ceil_to_fixed(left.lower);
    let join_right = floor_to_fixed(right.upper);

    if join_left > join_right {
      return self.slanted(y, left, right, full_alpha, shared);
    }
    if left.upper < join_left {
      self.beside(y, left, join_left, full_alpha, shared);
    }
    if join_left < join_right {
      let (x, len) = (
        floor_to_int(join_left),
        floor_to_int(join_right - join_left),
      );

      if full_alpha == 0xFF && !shared && !self.small {
        self.store(x, y, len, 0xFF);
      } else {
        self.add(x, y, len, full_alpha);
      }
    }
    if right.lower > join_right {
      self.beside(y, right, join_right, full_alpha, shared);
    }
  }

  /// `blitFatAntiRect` for a rect at least three pixels wide.
  #[cfg_attr(target_arch = "wasm32", inline(never))]
  fn fat_rect(&mut self, rect: Rect<f32>) {
    let bounds = IntBounds::round_out(rect);
    let height = bounds.height();

    if height == 0 {
      return;
    }

    let widths = [
      bounds.left as f32 + 1.0 - rect.left,
      1.0,
      rect.right - (bounds.right as f32 - 1.0),
    ];
    let heights = [
      if height == 1 {
        rect.bottom - rect.top
      } else {
        bounds.top as f32 + 1.0 - rect.top
      },
      1.0,
      rect.bottom - (bounds.bottom as f32 - 1.0),
    ];

    self.grid(
      [
        (bounds.left, 1),
        (bounds.left + 1, bounds.width() - 2),
        (bounds.right - 1, 1),
      ],
      [
        (bounds.top, 1),
        (bounds.top + 1, height - 2),
        (bounds.bottom - 1, (height - 1).min(1)),
      ],
      Self::store,
      |column, row| snap_alpha((widths[column] * heights[row] * 255.0) as u8),
    );
  }

  /// The part of a convex walk between two vertical edges.
  fn upright(&mut self, left: Fixed, right: Fixed, top: Fixed, bottom: Fixed) {
    let (first, last) = (ceil_to_int(left), floor_to_int(right));
    let (full_top, full_bottom) = (ceil_to_int(top), floor_to_int(bottom));
    let mut heights = [
      int_to_fixed(full_top) - top,
      FIXED_ONE,
      bottom - int_to_fixed(full_bottom),
    ];

    if full_top > full_bottom {
      heights[0] -= FIXED_ONE - heights[2];
      heights[2] = 0;
    }

    // Both edges may lie in one pixel column.
    let widths = if last >= first {
      [
        int_to_fixed(first) - left,
        FIXED_ONE,
        right - int_to_fixed(last),
      ]
    } else {
      [(right - left).max(0), 0, 0]
    };
    let partial = |extent: Fixed| i32::from(extent > 0);

    self.grid(
      [
        (first - 1, partial(widths[0])),
        (first, last - first),
        (last, partial(widths[2])),
      ],
      [
        (full_top - 1, partial(heights[0])),
        (full_top, full_bottom - full_top),
        (full_bottom, partial(heights[2])),
      ],
      Self::add,
      |column, row| fixed_to_alpha(fixed_mul(heights[row], widths[column])),
    );
  }
}

/// `remove_edge` in `SkScanPriv.h`.
fn remove_edge(edges: &mut [Edge], edge: usize) {
  let prev = edges[edge].prev;
  let next = edges[edge].next;

  edges[prev as usize].next = next;
  edges[next as usize].prev = prev;
}

/// `insert_edge_after` in `SkScanPriv.h`.
fn insert_edge_after(edges: &mut [Edge], edge: usize, after: usize) {
  let next = edges[after].next;

  edges[edge].prev = after as u32;
  edges[edge].next = next;
  edges[next as usize].prev = edge as u32;
  edges[after].next = edge as u32;
}

/// `backward_insert_edge_based_on_x` in `SkScanPriv.h`.
fn backward_insert_edge_based_on_x(edges: &mut [Edge], edge: usize) {
  let x = edges[edge].x;
  let mut prev = edges[edge].prev as usize;

  while edges[prev].prev != NONE && edges[prev].x > x {
    prev = edges[prev].prev as usize;
  }
  if edges[prev].next as usize != edge {
    remove_edge(edges, edge);
    insert_edge_after(edges, edge, prev);
  }
}

/// How far an edge walks back before its row is sorted whole instead. Walking costs less for the
/// few crossings of an ordinary shape.
const MAX_WALK: usize = 32;

/// `backward_insert_edge_based_on_x` where it walks at most [`MAX_WALK`] edges back, else false with
/// the edge left in place.
fn try_backward_insert(edges: &mut [Edge], edge: usize) -> bool {
  let x = edges[edge].x;
  let mut prev = edges[edge].prev as usize;

  for _ in 0..MAX_WALK {
    if edges[prev].prev == NONE || edges[prev].x <= x {
      if edges[prev].next as usize != edge {
        remove_edge(edges, edge);
        insert_edge_after(edges, edge, prev);
      }
      return true;
    }
    prev = edges[prev].prev as usize;
  }

  false
}

/// Sorts the edges before `end` by x, edges of one x keeping their order, which is where
/// `backward_insert_edge_based_on_x` for each of them would leave them.
fn sort_edges_before(edges: &mut [Edge], head: usize, end: usize, order: &mut Vec<(Fixed, u32)>) {
  order.clear();

  let mut edge = edges[head].next;

  while edge as usize != end {
    order.push((edges[edge as usize].x, edge));
    edge = edges[edge as usize].next;
  }
  order.sort_by_key(|&(x, _)| x);

  let mut prev = head as u32;

  for &(_, edge) in order.iter() {
    edges[prev as usize].next = edge;
    edges[edge as usize].prev = prev;
    prev = edge;
  }
  edges[prev as usize].next = end as u32;
  edges[end].prev = prev;
}

/// `backward_insert_start` in `SkScanPriv.h`.
fn backward_insert_start(edges: &[Edge], mut prev: usize, x: Fixed) -> usize {
  while edges[prev].prev != NONE && edges[prev].x > x {
    prev = edges[prev].prev as usize;
  }

  prev
}

/// `is_smooth_enough(thisEdge, nextEdge, stop_y)`.
fn is_edge_smooth(this: &Edge, next: &Edge) -> bool {
  match &this.curve {
    Some(curve) if curve.segments > 0 => {
      let (step, change) = (curve.first, curve.second);
      let slow = |step: Fixed, change: Fixed| step.abs() >> 1 >= change.abs() >> curve.change_shift;

      slow(step.x, change.x)
        && slow(step.y, change.y)
        && (step.y - (change.y >> curve.change_shift)) >> curve.step_shift >= FIXED_ONE
    }
    _ => {
      next.dx.saturating_sub(this.dx).unsigned_abs() <= FIXED_ONE as u32
        && next.lower_y - next.upper_y >= FIXED_ONE
    }
  }
}

/// `is_smooth_enough(leftE, riteE, currE, stop_y)`: whether both edges change slowly enough that
/// fractional scan lines can be skipped.
fn are_edges_smooth(
  edges: &[Edge],
  left: usize,
  right: usize,
  current: usize,
  stop_y: i32,
) -> bool {
  let left = &edges[left];
  let right = &edges[right];
  let mut current = current;

  if edges[current].upper_y >= left_shift(stop_y, 16) {
    return false;
  }
  if left.lower_y.wrapping_add(FIXED_ONE) < right.lower_y {
    return is_edge_smooth(left, &edges[current]);
  }
  if left.lower_y > right.lower_y.wrapping_add(FIXED_ONE) {
    return is_edge_smooth(right, &edges[current]);
  }

  let mut next = edges[current].next as usize;

  if edges[next].upper_y >= left_shift(stop_y, 16) {
    return false;
  }
  if edges[next].upper_x < edges[current].upper_x {
    (current, next) = (next, current);
  }

  is_edge_smooth(left, &edges[current]) && is_edge_smooth(right, &edges[next])
}

/// What a walk is cut to.
struct Limits {
  top: i32,
  bottom: i32,
  left: Fixed,
  right: Fixed,
}

/// `aaa_walk_convex_edges`.
#[cfg_attr(target_arch = "wasm32", inline(never), optimize(speed))]
fn walk_convex_edges(edges: &mut [Edge], head: usize, target: &mut Target, limits: &Limits) {
  let mut left_edge = edges[head].next as usize;
  let mut right_edge = edges[left_edge].next as usize;
  let mut current = edges[right_edge].next as usize;
  let mut y = edges[left_edge].upper_y.max(edges[right_edge].upper_y);

  loop {
    // Edges may be left alone in a scan line through precision loss, so `fLowerY` is checked
    // first, and a smooth jump may pass several short edges.
    for side in [&mut left_edge, &mut right_edge] {
      while edges[*side].lower_y <= y {
        if !edges[*side].update() {
          if floor_to_int(edges[current].upper_y) >= limits.bottom {
            return;
          }
          *side = current;
          current = edges[current].next as usize;
        }
      }
    }

    if floor_to_int(y) >= limits.bottom {
      return;
    }

    edges[left_edge].go_y(y);
    edges[right_edge].go_y(y);

    let order = |edge: &Edge| (edge.x, edge.dx);

    if order(&edges[left_edge]) > order(&edges[right_edge]) {
      (left_edge, right_edge) = (right_edge, left_edge);
    }

    let mut bottom = edges[left_edge].lower_y.min(edges[right_edge].lower_y);

    if are_edges_smooth(edges, left_edge, right_edge, current, limits.bottom) {
      bottom = ceil_to_fixed(bottom);
    }
    bottom = bottom.min(int_to_fixed(limits.bottom));

    let (left_dx, right_dx) = (edges[left_edge].dx, edges[right_edge].dx);
    let mut left = edges[left_edge].x.max(limits.left);
    let mut right = edges[right_edge].x.min(limits.right);

    if left_dx | right_dx == 0 {
      target.upright(left, right, y, bottom);
    } else {
      // x snaps to 1/16 pixel, which avoids tiny triangles and precision edge cases.
      const SNAP: Fixed = FIXED_ONE >> 4;
      const HALF: Fixed = SNAP >> 1;

      let side = |upper: Fixed, lower: Fixed, edge: usize| Side {
        upper: upper & !(SNAP - 1),
        lower: lower & !(SNAP - 1),
        dy: edges[edge].dy,
      };

      left += HALF;
      right += HALF;
      loop {
        let next_y = ceil_to_fixed(y + 1).min(bottom);
        let dy = next_y - y;
        let mut next_left = left + fixed_mul(left_dx, dy);
        let mut next_right = right + fixed_mul(right_dx, dy);

        // Jumping smoothly to an integer y can take the last x out of bounds.
        if next_y == bottom {
          next_left = next_left.max(limits.left + HALF);
          next_right = next_right.min(limits.right + HALF);
        }
        target.trapezoid(
          floor_to_int(y),
          side(left, next_left, left_edge),
          side(right, next_right, right_edge),
          fixed_to_alpha(dy),
          false,
        );
        (left, right, y) = (next_left, next_right, next_y);
        if y == bottom {
          break;
        }
      }
      left -= HALF;
      right -= HALF;
    }
    y = bottom;

    for (edge, x) in [(left_edge, left), (right_edge, right)] {
      edges[edge].x = x;
      edges[edge].y = y;
    }
  }
}

/// `update_next_next_y`.
fn update_next_next_y(y: Fixed, next_y: Fixed, next_next_y: &mut Fixed) {
  if y > next_y && y < *next_next_y {
    *next_next_y = y;
  }
}

/// The next scan line after `next_y` when two edges cross within a quarter pixel.
const QUARTER: Fixed = FIXED_ONE >> ACCURACY;

/// `check_intersection`.
fn check_intersection(edges: &[Edge], edge: usize, next_y: Fixed, next_next_y: &mut Fixed) {
  let prev = &edges[edges[edge].prev as usize];

  if prev.prev != NONE && prev.x.wrapping_add(prev.dx) > edges[edge].x.wrapping_add(edges[edge].dx)
  {
    *next_next_y = next_y + QUARTER;
  }
}

/// `check_intersection_fwd`.
fn check_intersection_forward(edges: &[Edge], edge: usize, next_y: Fixed, next_next_y: &mut Fixed) {
  let next = &edges[edges[edge].next as usize];

  if next.next != NONE && edges[edge].x.wrapping_add(edges[edge].dx) > next.x.wrapping_add(next.dx)
  {
    *next_next_y = next_y + QUARTER;
  }
}

/// `insert_new_edges`: moves edges starting at `y` into x order.
fn insert_new_edges(edges: &mut [Edge], mut new_edge: usize, y: Fixed, next_next_y: &mut Fixed) {
  if edges[new_edge].upper_y > y {
    update_next_next_y(edges[new_edge].upper_y, y, next_next_y);
    return;
  }

  let prev = edges[new_edge].prev as usize;

  if edges[prev].x <= edges[new_edge].x {
    while edges[new_edge].upper_y <= y {
      check_intersection(edges, new_edge, y, next_next_y);
      update_next_next_y(edges[new_edge].lower_y, y, next_next_y);
      new_edge = edges[new_edge].next as usize;
    }
    update_next_next_y(edges[new_edge].upper_y, y, next_next_y);
    return;
  }

  let mut start = backward_insert_start(edges, prev, edges[new_edge].x);

  loop {
    let next = edges[new_edge].next as usize;
    let mut placed = false;

    loop {
      if edges[start].next as usize == new_edge {
        placed = true;
        break;
      }

      let after = edges[start].next as usize;

      if edges[after].x >= edges[new_edge].x {
        break;
      }
      start = after;
    }
    if !placed {
      remove_edge(edges, new_edge);
      insert_edge_after(edges, new_edge, start);
    }
    check_intersection(edges, new_edge, y, next_next_y);
    check_intersection_forward(edges, new_edge, y, next_next_y);
    update_next_next_y(edges[new_edge].lower_y, y, next_next_y);
    start = new_edge;
    new_edge = next;

    if edges[new_edge].upper_y > y {
      break;
    }
  }
  update_next_next_y(edges[new_edge].upper_y, y, next_next_y);
}

/// `edges_too_close(prev, next, lowerY)`: whether two edges are within a pixel in this row.
fn edges_too_close(edges: &[Edge], prev: u32, next: u32, lower_y: Fixed) -> bool {
  if prev == NONE || next == NONE {
    return false;
  }

  let prev = &edges[prev as usize];
  let next = &edges[next as usize];

  next.upper_y < lower_y && prev.x.wrapping_add(FIXED_ONE) >= next.x.wrapping_sub(next.dx.abs())
}

/// `aaa_walk_edges` for non-inverse fills, without `SkAAClip`'s forced run blitting.
#[cfg_attr(target_arch = "wasm32", inline(never), optimize(speed))]
fn walk_edges(
  edges: &mut [Edge],
  head: usize,
  tail: usize,
  fill_rule: FillRule,
  target: &mut Target,
  limits: &Limits,
  skip_intersect: bool,
) {
  edges[head].x = limits.left;
  edges[head].upper_x = limits.left;
  edges[tail].x = limits.right;
  edges[tail].upper_x = limits.right;

  let mut y = edges[edges[head].next as usize]
    .upper_y
    .max(int_to_fixed(limits.top));
  let mut next_next_y = MAX_S32;

  let mut edge = edges[head].next as usize;

  while edges[edge].upper_y <= y {
    edges[edge].go_y(y);
    update_next_next_y(edges[edge].lower_y, y, &mut next_next_y);
    edge = edges[edge].next as usize;
  }
  update_next_next_y(edges[edge].upper_y, y, &mut next_next_y);

  let winding_mask = if fill_rule == FillRule::EvenOdd {
    1
  } else {
    -1
  };

  // With `skip_intersect` nothing reads the order within a row, so one with many crossings is
  // sorted at its end: each of its edges would walk back past all the others.
  let mut order = Vec::new();

  loop {
    let mut unsorted = false;
    let mut winding = 0;
    let mut in_interval = false;
    let mut prev_x = edges[head].x;
    let mut next_y = next_next_y.min(ceil_to_fixed(y + 1));
    let mut current = edges[head].next as usize;
    let mut left_edge = head;
    let mut left = limits.left;
    let mut left_dy = 0;
    let mut prev_right = floor_to_int(limits.left);

    next_next_y = MAX_S32;

    let mut y_shift = 0;

    if (next_y - y) & (FIXED_ONE >> 2) != 0 {
      y_shift = 2;
      next_y = y + (FIXED_ONE >> 2);
    } else if (next_y - y) & (FIXED_ONE >> 1) != 0 {
      y_shift = 1;
    }

    let full_alpha = fixed_to_alpha(next_y - y);

    while edges[current].upper_y <= y {
      winding += i32::from(edges[current].winding);

      let prev_in_interval = in_interval;

      in_interval = winding & winding_mask != 0;

      let is_left = in_interval && !prev_in_interval;
      let is_right = !in_interval && prev_in_interval;

      if is_right {
        let right = edges[current].x;

        edges[current].go_y_shift(next_y, y_shift);

        let next_left = limits.left.max(edges[left_edge].x);
        let right = limits.right.min(right);
        let next_right = limits.right.min(edges[current].x);
        let too_close = full_alpha == 0xFF
          && (prev_right > floor_to_int(left.min(edges[left_edge].x))
            || edges_too_close(edges, current as u32, edges[current].next, next_y));

        target.trapezoid(
          floor_to_int(y),
          Side {
            upper: left,
            lower: next_left,
            dy: left_dy,
          },
          Side {
            upper: right,
            lower: next_right,
            dy: edges[current].dy,
          },
          full_alpha,
          too_close,
        );
        prev_right = ceil_to_int(right.max(edges[current].x));
      } else {
        if is_left {
          left = edges[current].x.max(limits.left);
          left_dy = edges[current].dy;
          left_edge = current;
        }
        edges[current].go_y_shift(next_y, y_shift);
      }

      let next = edges[current].next as usize;

      while edges[current].lower_y <= next_y && edges[current].can_step() {
        edges[current].keep_continuous();
        if !edges[current].update() {
          break;
        }
      }

      if edges[current].lower_y <= next_y {
        remove_edge(edges, current);
      } else {
        update_next_next_y(edges[current].lower_y, next_y, &mut next_next_y);

        let new_x = edges[current].x;

        if new_x < prev_x {
          if !skip_intersect {
            backward_insert_edge_based_on_x(edges, current);
          } else if !unsorted {
            unsorted = !try_backward_insert(edges, current);
          }
        } else {
          prev_x = new_x;
        }
        if !skip_intersect {
          check_intersection(edges, current, next_y, &mut next_next_y);
        }
      }

      current = next;
    }

    if unsorted {
      sort_edges_before(edges, head, current, &mut order);
    }

    // The right edge was culled away.
    if in_interval {
      let too_close = full_alpha == 0xFF
        && edges_too_close(edges, edges[left_edge].prev, left_edge as u32, next_y);

      target.trapezoid(
        floor_to_int(y),
        Side {
          upper: left,
          lower: edges[left_edge].x.max(limits.left),
          dy: left_dy,
        },
        Side::upright(limits.right),
        full_alpha,
        too_close,
      );
    }

    y = next_y;
    if y >= int_to_fixed(limits.bottom) {
      break;
    }

    insert_new_edges(edges, current, y, &mut next_next_y);
  }
}

/// `SkScan::AAAFillPath` for a non-inverse `path` with rounded-out bounds `ir`, clipped to `clip`.
#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(super) fn fill_path(
  path: &Path,
  fill_rule: FillRule,
  ir: IntBounds,
  clip: IntBounds,
  target: &mut Target,
) {
  target.begin(ir);
  // `try_blit_fat_anti_rect`.
  if target.small
    && let Some(contour) = path.rect_contour()
    && let Some(clip) = clip.to_rect()
  {
    let rect = contour.rect;
    let Some(rect) = Rect::from_ltrb(
      rect.left.max(clip.left),
      rect.top.max(clip.top),
      rect.right.min(clip.right),
      rect.bottom.min(clip.bottom),
    ) else {
      return;
    };

    if IntBounds::round_out(rect).width() >= 3 {
      return target.fat_rect(rect);
    }
  }

  let convex = is_convex(path);
  // A convex path needs both edges even past the clip's right side.
  let cut = (!clip.contains(ir))
    .then(|| clip.to_rect())
    .flatten()
    .map(|rect| Clip {
      rect,
      can_cull_to_the_right: !convex,
    });
  let mut edges = build_edges(path, cut);
  let count = edges.len();

  if count == 0 {
    return;
  }

  edges.sort_unstable_by_key(|edge| (edge.upper_y, edge.x, edge.dx));

  let head = count;

  edges.push(Edge::sentinel(MIN_S32, MIN_S32));
  edges.push(Edge::sentinel(MAX_S32, MAX_S32));
  for index in 0..=count {
    let after = if index == 0 { head } else { index - 1 };
    let next = if index == count { count + 1 } else { index };

    edges[after].next = next as u32;
    edges[next].prev = after as u32;
  }

  let clipped = ir.intersect(clip);
  // A small path keeps to its bounds, which edge drift must not leave.
  let sides = if target.small { clipped } else { clip };
  let limits = Limits {
    top: clipped.top,
    bottom: clipped.bottom,
    left: int_to_fixed(sides.left),
    right: int_to_fixed(sides.right),
  };

  if convex && count >= 2 {
    walk_convex_edges(&mut edges, head, target, &limits);
  } else {
    // Many points already give enough fractional scan lines, so intersections are skipped.
    let skip_intersect = path.points().len() > (clipped.height() * 2) as usize;

    walk_edges(
      &mut edges,
      head,
      count + 1,
      fill_rule,
      target,
      &limits,
      skip_intersect,
    );
  }
  target.flush();
}

/// `SkEdgeBuilder::buildEdges`, merging vertical lines with the edge before them.
#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(super) fn build_edges(path: &Path, clip: Option<Clip>) -> Vec<Edge> {
  let mut edges: Vec<Edge> = Vec::with_capacity(path.points().len());

  segments(path, clip, &mut |points| {
    let [start, end] = *points else {
      return edges.extend(Edge::curve(points));
    };
    let Some(edge) = Edge::line(start, end) else {
      return;
    };

    match edges
      .last_mut()
      .and_then(|last| edge.combine_vertical(last))
    {
      Some(true) => {}
      Some(false) => {
        edges.pop();
      }
      None => edges.push(edge),
    }
  });

  edges
}
