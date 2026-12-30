//! Whether a path is convex, which picks the walk of the scan converter: Skia's
//! `SkPathPriv::ComputeConvexity` (`src/core/SkPathPriv.cpp`).

use takumi_core::{
  geometry::Point,
  path::{Path, PathVerb},
};

/// Whether `path` is one contour that never turns back. Its control points stand for its curves.
pub(super) fn is_convex(path: &Path) -> bool {
  let is_move = |verb: &PathVerb| *verb == PathVerb::Move;
  let verbs = path.verbs();
  let Some(end) = verbs.iter().rposition(|verb| !is_move(verb)) else {
    return true;
  };
  let start = verbs.iter().take_while(|verb| is_move(verb)).count();
  let contour = &verbs[start..=end];

  if contour[..contour.len() - 1]
    .iter()
    .any(|verb| matches!(verb, PathVerb::Move | PathVerb::Close))
  {
    return false;
  }

  let points = path.points();
  let points = &points[start.saturating_sub(1)..points.len() - (verbs.len() - 1 - end)];
  let mut first = Point::ZERO;
  let mut last = Point::ZERO;
  // `Convexicator::IsConcaveBySign`: a convex contour changes direction in x and y twice.
  let mut signs = [None; 2];
  let mut sign_changes = [0; 2];
  let mut turn = 0.0;
  let mut reversals = 0;
  let mut turns_on = |step: Point<f32>| {
    let cross = last.x * step.y - last.y * step.x;

    if !step.x.is_finite() || !step.y.is_finite() || !cross.is_finite() {
      return false;
    }
    if cross != 0.0 {
      let previous = turn;

      last = step;
      turn = cross;
      return previous * cross.signum() >= 0.0;
    }
    if last == Point::ZERO {
      last = step;
    } else if last.x * step.x + last.y * step.y < 0.0 {
      last = step;
      reversals += 1;
    }

    reversals < 3
  };
  let mut from = points[0];

  for to in points[1..].iter().chain(&points[..1]) {
    let step = *to - from;

    if step == Point::ZERO {
      continue;
    }
    from = *to;
    if first == Point::ZERO {
      first = step;
    }
    for (axis, negative) in [step.x < 0.0, step.y < 0.0].into_iter().enumerate() {
      sign_changes[axis] += i32::from(signs[axis] != Some(negative));
      signs[axis] = Some(negative);
    }
    if !turns_on(step) || (points.len() > 3 && sign_changes.iter().any(|changes| *changes > 3)) {
      return false;
    }
  }

  turns_on(first)
}
