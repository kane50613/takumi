//! Skia's `SkCornerPathEffect` in `src/effects/SkCornerPathEffect.cpp`.

use super::{
  Path, PathBuilder, Point,
  record::{Record, Records},
};

/// `ComputeStep`: the step from `from` toward `to` that a corner of `radius` cuts, and whether a
/// line is left between the corners. A segment no longer than two radii gives each corner half.
fn compute_step(from: Point<f32>, to: Point<f32>, radius: f32) -> (Point<f32>, bool) {
  let delta = to - from;
  let distance = delta.x.hypot(delta.y);
  let scale = if distance <= radius * 2.0 {
    0.5
  } else {
    radius / distance
  };

  (
    Point {
      x: delta.x * scale,
      y: delta.y * scale,
    },
    distance > radius * 2.0,
  )
}

impl Path {
  /// `SkCornerPathEffect::onFilterPath`: each corner between two lines cut by a quadratic that
  /// starts and ends `radius` along them, curves kept as they are. `None` for a radius that is not
  /// positive.
  pub fn round_corners(&self, radius: f32) -> Option<Path> {
    if radius <= 0.0 {
      return None;
    }

    let mut path = PathBuilder::new();
    let mut previous: Option<Record> = None;
    let mut move_to = Point::ZERO;
    let mut last_corner = Point::ZERO;
    let mut first_step = Point::ZERO;
    let mut step = Point::ZERO;
    let mut previous_is_valid = true;
    let mut records = Records::new(self);

    while let Some(record) = records.next() {
      match record {
        Record::Move(point) => {
          if let Some(Record::Line(..)) = previous {
            path.line_to(last_corner.x, last_corner.y);
          }
          if records.is_closed_contour() {
            move_to = point;
            previous_is_valid = false;
          } else {
            path.move_to(point.x, point.y);
            previous_is_valid = true;
          }
        }
        Record::Line(from, to) => {
          let draw_segment;

          (step, draw_segment) = compute_step(from, to, radius);
          if previous_is_valid {
            path.quad_to(from.x, from.y, from.x + step.x, from.y + step.y);
          } else {
            path.move_to(move_to.x + step.x, move_to.y + step.y);
            previous_is_valid = true;
          }
          if draw_segment {
            path.line_to(to.x - step.x, to.y - step.y);
          }
          last_corner = to;
        }
        Record::Quad(from, control, to) => {
          if !previous_is_valid {
            path.move_to(from.x, from.y);
            previous_is_valid = true;
          }
          path.quad_to(control.x, control.y, to.x, to.y);
          last_corner = to;
          first_step = Point::ZERO;
        }
        Record::Cubic(from, first, second, to) => {
          if !previous_is_valid {
            path.move_to(from.x, from.y);
            previous_is_valid = true;
          }
          path.cubic_to(first.x, first.y, second.x, second.y, to.x, to.y);
          last_corner = to;
          first_step = Point::ZERO;
        }
        Record::Close => {
          if first_step != Point::ZERO {
            path.quad_to(
              last_corner.x,
              last_corner.y,
              last_corner.x + first_step.x,
              last_corner.y + first_step.y,
            );
          }
          path.close();
          previous_is_valid = false;
        }
      }
      if let Some(Record::Move(_)) = previous {
        first_step = step;
      }
      previous = Some(record);
    }
    if previous_is_valid {
      path.line_to(last_corner.x, last_corner.y);
    }
    path.finish()
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::geometry::PathCommand;

  fn region(points: &[(f32, f32)]) -> Path {
    let mut path = PathBuilder::new();

    path.move_to(points[0].0, points[0].1);
    for &(x, y) in &points[1..] {
      path.line_to(x, y);
    }
    path.close();
    path.finish().unwrap()
  }

  #[test]
  fn a_square_turns_each_corner_on_a_quadratic() {
    let rounded = region(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)])
      .round_corners(2.0)
      .unwrap();
    let point = |x, y| Point { x, y };

    assert_eq!(
      rounded.segments().collect::<Vec<_>>(),
      [
        PathCommand::MoveTo(point(2.0, 0.0)),
        PathCommand::LineTo(point(8.0, 0.0)),
        PathCommand::QuadTo(point(10.0, 0.0), point(10.0, 2.0)),
        PathCommand::LineTo(point(10.0, 8.0)),
        PathCommand::QuadTo(point(10.0, 10.0), point(8.0, 10.0)),
        PathCommand::LineTo(point(2.0, 10.0)),
        PathCommand::QuadTo(point(0.0, 10.0), point(0.0, 8.0)),
        PathCommand::LineTo(point(0.0, 2.0)),
        PathCommand::QuadTo(point(0.0, 0.0), point(2.0, 0.0)),
        PathCommand::Close,
      ]
    );
  }

  #[test]
  fn a_short_edge_gives_each_corner_half() {
    let rounded = region(&[(0.0, 0.0), (3.0, 0.0), (3.0, 10.0), (0.0, 10.0)])
      .round_corners(2.0)
      .unwrap();
    let point = |x, y| Point { x, y };

    assert_eq!(
      rounded.segments().take(3).collect::<Vec<_>>(),
      [
        PathCommand::MoveTo(point(1.5, 0.0)),
        PathCommand::QuadTo(point(3.0, 0.0), point(3.0, 2.0)),
        PathCommand::LineTo(point(3.0, 8.0)),
      ]
    );
  }
}
