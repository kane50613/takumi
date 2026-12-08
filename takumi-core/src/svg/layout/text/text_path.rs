//! The path a `textPath` sets characters along, after Blink's `PathPositionMapper`.

use kurbo::{
  CubicBez, Line, ParamCurve, ParamCurveArclen, ParamCurveDeriv, PathSeg, Point as KurboPoint,
  QuadBez, Vec2,
};

use crate::geometry::{PathCommand, Point, arclen_accuracy};

/// The outline of the shape a `textPath` names, with the transform of the shape applied.
pub(in crate::svg::layout) struct TextPathShape {
  pub(super) commands: Vec<PathCommand>,
  /// The segments of the commands.
  curves: Vec<PathSeg>,
  /// Where each curve ends along the path.
  ends: Vec<f64>,
}

/// How closely the curves of a `textPath` are measured, in user units.
const ARCLEN_ACCURACY: f64 = 0.1;

/// How much of a `textPath` curve's control polygon its measuring may be off by, so that the cost
/// stays bounded by the ratio rather than by its size.
const ARCLEN_RELATIVE_ACCURACY: f64 = 1e-4;

/// How closely `curve` is measured.
fn curve_accuracy(curve: PathSeg) -> f64 {
  arclen_accuracy(curve, ARCLEN_ACCURACY, ARCLEN_RELATIVE_ACCURACY)
}

/// A point of a `textPath` a character sits on, and the direction of the path there in degrees.
pub(super) struct PathNormal {
  pub(super) x: f32,
  pub(super) y: f32,
  pub(super) angle: f32,
}

impl TextPathShape {
  /// The path with the curves its commands make and where each ends along it.
  pub(super) fn new(commands: Vec<PathCommand>) -> Self {
    let mut length = 0.0;
    // `SkContourMeasure` keeps only segments that advance the distance.
    let (curves, ends) = path_curves(&commands)
      .into_iter()
      .filter_map(|curve| {
        let curve_length = curve.arclen(curve_accuracy(curve));

        (curve_length > 0.0).then(|| {
          length += curve_length;
          (curve, length)
        })
      })
      .unzip();

    Self {
      commands,
      curves,
      ends,
    }
  }

  /// How long the path is.
  pub(super) fn length(&self) -> f64 {
    self.ends.last().copied().unwrap_or(0.0)
  }

  /// The point and direction of the path at `offset` along it, none beyond its ends.
  pub(super) fn normal_at(&self, offset: f64) -> Option<PathNormal> {
    if offset < 0.0 {
      return None;
    }

    let index = self.ends.partition_point(|end| *end < offset);
    let curve = *self.curves.get(index)?;
    let start = index
      .checked_sub(1)
      .map_or(0.0, |previous| self.ends[previous]);
    let position = curve
      .inv_arclen(offset - start, curve_accuracy(curve))
      .clamp(0.0, 1.0);
    let point = curve.eval(position);
    let derivative = match curve {
      PathSeg::Line(line) => line.p1 - line.p0,
      PathSeg::Quad(quad) => quad.deriv().eval(position).to_vec2(),
      PathSeg::Cubic(cubic) => cubic.deriv().eval(position).to_vec2(),
    };
    let tangent = Vec2::new(-derivative.y, derivative.x);

    Some(PathNormal {
      x: point.x as f32,
      y: point.y as f32,
      angle: (tangent.atan2().to_degrees() - 90.0) as f32,
    })
  }

  /// Where the path ends.
  pub(super) fn end(&self) -> Option<(f32, f32)> {
    self
      .normal_at(self.length())
      .map(|normal| (normal.x, normal.y))
  }
}

/// The segments of a path, each measured exactly where it is a line, as `SkContourMeasure` is.
fn path_curves(commands: &[PathCommand]) -> Vec<PathSeg> {
  let point = |point: Point<f32>| KurboPoint::new(f64::from(point.x), f64::from(point.y));
  let line = |from: KurboPoint, to: KurboPoint| PathSeg::Line(Line::new(from, to));
  let first = commands.iter().find_map(|command| match command {
    PathCommand::MoveTo(to) => Some(point(*to)),
    _ => None,
  });
  let Some(first) = first else {
    return Vec::new();
  };
  let mut curves = Vec::new();
  let (mut subpath_start, mut current) = (first, first);

  for command in commands {
    let curve = match *command {
      PathCommand::MoveTo(to) => {
        subpath_start = point(to);
        current = subpath_start;
        continue;
      }
      PathCommand::LineTo(to) => line(current, point(to)),
      PathCommand::QuadTo(control, to) => {
        PathSeg::Quad(QuadBez::new(current, point(control), point(to)))
      }
      PathCommand::CubicTo(first, second, to) => PathSeg::Cubic(CubicBez::new(
        current,
        point(first),
        point(second),
        point(to),
      )),
      PathCommand::Close => line(current, subpath_start),
    };

    current = curve.end();
    curves.push(curve);
  }

  curves
}

#[cfg(test)]
mod tests {
  use super::*;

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
