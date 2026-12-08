//! The path a `textPath` sets characters along, after Blink's `PathPositionMapper`.

use crate::{geometry::PathCommand, path::PathMeasure};

/// The outline of the shape a `textPath` names, with the transform of the shape applied.
pub(in crate::svg::layout) struct TextPathShape {
  pub(super) commands: Vec<PathCommand>,
  /// The commands measured once, none where they draw nothing.
  measure: Option<PathMeasure>,
}

/// A point of a `textPath` a character sits on, and the direction of the path there in degrees.
pub(super) struct PathNormal {
  pub(super) x: f32,
  pub(super) y: f32,
  pub(super) angle: f32,
}

impl TextPathShape {
  /// The path the commands make, measured as Blink's `Path::length` measures it.
  pub(super) fn new(commands: Vec<PathCommand>) -> Self {
    let measure = PathCommand::build_path(&commands).map(|path| PathMeasure::new(&path));

    Self { commands, measure }
  }

  /// How long the path is.
  pub(super) fn length(&self) -> f32 {
    self.measure.as_ref().map_or(0.0, PathMeasure::length)
  }

  /// Blink's `PathPositionMapper::PointAndNormalAtLength`: the point and direction of the path at
  /// `offset` along it, none beyond its ends.
  pub(super) fn normal_at(&self, offset: f32) -> Option<PathNormal> {
    let measure = self.measure.as_ref()?;

    if !(0.0..=measure.length()).contains(&offset) {
      return None;
    }

    let (point, angle) = measure.point_and_tangent_at_length(offset);

    Some(PathNormal {
      x: point.x,
      y: point.y,
      angle,
    })
  }

  /// Where the path ends.
  pub(super) fn end(&self) -> Option<(f32, f32)> {
    self
      .normal_at(self.length())
      .map(|normal| (normal.x, normal.y))
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::geometry::Point;

  #[test]
  fn segments_of_no_length_leave_the_path_measurable() {
    let at = |x: f32| Point::new(x, 10.0);
    let shape = TextPathShape::new(vec![
      PathCommand::MoveTo(at(0.0)),
      PathCommand::LineTo(at(0.0)),
      PathCommand::QuadTo(at(0.0), at(0.0)),
      PathCommand::LineTo(at(100.0)),
    ]);
    let Some(start) = shape.normal_at(0.0) else {
      unreachable!("the path has a point at its start");
    };

    assert_eq!(shape.length(), 100.0);
    assert_eq!((start.x, start.y, start.angle), (0.0, 10.0, 0.0));
  }
}
