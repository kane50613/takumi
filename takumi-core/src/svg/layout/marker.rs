//! Markers on the vertices of a shape, after Blink's `SVGMarkerDataBuilder` and
//! `LayoutSVGResourceMarker::MarkerTransformation`.

use super::{Bounds, Scope, Styled, SvgLayout, joined};
use crate::{
  geometry::{PathCommand, Point, Rect, Size},
  math::approx_eq,
  style::{Affine, Angle, FromCssStr, Length, Overflow, VectorEffect},
  svg::{element::SvgElementKind, length::LengthAxis},
};

/// How a marker turns: by a fixed angle, or along the path, which `auto-start-reverse` turns
/// around at the first vertex.
#[derive(Clone, Copy)]
enum Orientation {
  Path { reverses_start: bool },
  Angle(f32),
}

impl SvgLayout<'_> {
  /// Whether the shape has markers to lay out: none inside a clip path, and one at least that
  /// names an element.
  pub(super) fn has_markers(&self, styled: &Styled, scope: &Scope) -> bool {
    let data = &styled.style().svg_resources_data;

    !scope.in_clip_path
      && [&data.marker_start, &data.marker_mid, &data.marker_end]
        .into_iter()
        .flatten()
        .any(|resource| self.reference(resource).is_some())
  }

  /// Draws the markers of the shape with `commands`.
  pub(super) fn convert_markers(
    &mut self,
    styled: &Styled,
    commands: &[PathCommand],
    scope: &Scope,
  ) -> Bounds {
    let data = &styled.style().svg_resources_data;
    let vertices = vertices(commands);
    let (first, rest) = vertices.split_first()?;
    let (last, middle) = rest.split_last()?;
    let mut bounds = None;

    for (marker, vertices, starts) in [
      (&data.marker_start, std::slice::from_ref(first), true),
      (&data.marker_mid, middle, false),
      (&data.marker_end, std::slice::from_ref(last), false),
    ] {
      if let Some(link) = marker
        .as_ref()
        .and_then(|resource| self.reference(resource))
        && self.document.elements[link].kind == SvgElementKind::Marker
      {
        // A marker may not contain itself.
        let drawn = self.guarded(link, |layout| {
          layout.lay_out_marker(styled, link, vertices, starts, scope)
        });

        bounds = joined(bounds, drawn.flatten());
      }
    }

    bounds
  }

  fn lay_out_marker(
    &mut self,
    shape: &Styled,
    marker: usize,
    vertices: &[Vertex],
    starts: bool,
    scope: &Scope,
  ) -> Bounds {
    let styled = self.styled_in_place(marker);
    let stroke_scale = self.stroke_scale(shape, marker, scope)?;
    let number = |name, axis, default| self.attribute_px(&styled, scope, name, axis, default);
    let rect = Rect::positive_from_xywh(
      number("refX", LengthAxis::X, Length::zero()),
      number("refY", LengthAxis::Y, Length::zero()),
      number("markerWidth", LengthAxis::X, Length::Px(3.0)),
      number("markerHeight", LengthAxis::Y, Length::Px(3.0)),
    )?;
    let view_box = self.view_box(marker);
    let clip = if styled.style().base_data.overflow_x == Overflow::Visible {
      None
    } else {
      Some(match view_box {
        Some((view_box, _)) => view_box.rect()?,
        None => Rect::positive_from_xywh(0.0, 0.0, rect.width(), rect.height())?,
      })
    };
    let scale = match view_box {
      Some((view_box, aspect)) => {
        let size = Size::new(rect.width() * stroke_scale, rect.height() * stroke_scale);

        Rect::positive_from_xywh(0.0, 0.0, size.width, size.height)?;

        let fit = view_box.to_transform(aspect, size);

        Affine::scale(fit.a, fit.d)
      }
      None => Affine::scale(stroke_scale, stroke_scale),
    };
    let orientation = match self.attribute(marker, "orient") {
      Some("auto") => Orientation::Path {
        reverses_start: false,
      },
      Some("auto-start-reverse") => Orientation::Path {
        reverses_start: true,
      },
      text => Orientation::Angle(
        text
          .and_then(|text| Angle::from_css_str(text).ok())
          .map_or(0.0, |angle| *angle),
      ),
    };
    let mut bounds = None;

    for vertex in vertices {
      if self.budget.spend_instance().is_none() {
        break;
      }

      let angle = match orientation {
        Orientation::Path { reverses_start } if reverses_start && starts => vertex.angle + 180.0,
        Orientation::Path { .. } => vertex.angle,
        Orientation::Angle(angle) => angle,
      };
      let mut transform = Affine::translation(vertex.position.x, vertex.position.y);

      if !approx_eq(angle, 0.0) {
        transform *= Affine::rotation(Angle::new(angle));
      }

      transform *= scale;
      transform *= Affine::translation(-rect.left, -rect.top);

      let drawn = self.layer(transform, clip, scope, |layout, scope| {
        layout.convert_children(marker, &styled.context, scope)
      });

      bounds = joined(bounds, drawn);
    }

    bounds
  }

  /// The marker's scale, Blink's `StrokeWidthForMarkerUnits`.
  fn stroke_scale(&self, shape: &Styled, marker: usize, scope: &Scope) -> Option<f32> {
    if self.attribute(marker, "markerUnits") == Some("userSpaceOnUse") {
      return Some(1.0);
    }

    let style = shape.style();
    let mut width = self.px(
      shape,
      scope,
      &style.svg_stroke_data.stroke_width,
      LengthAxis::Other,
    );

    if style.svg_data.vector_effect == VectorEffect::NonScalingStroke {
      width /= self
        .non_scaling_stroke_transform(scope.to_canvas)
        .root_mean_square_scale();
    }

    (width > 0.0 && width.is_finite()).then_some(width)
  }
}

/// A point a marker may sit at, and the direction of the path there.
struct Vertex {
  position: Point<f32>,
  /// In degrees.
  angle: f32,
}

/// The vertices of a path in order, after Blink's `SVGMarkerDataBuilder::UpdateFromPathElement`.
/// The angle of one halves the directions of the segments that meet there, and a closing line
/// turns into the first segment of its subpath, whose first vertex takes the same angle.
/// <https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/svg/svg_marker_data.cc>
fn vertices(path: &[PathCommand]) -> Vec<Vertex> {
  let mut vertices: Vec<Vertex> = Vec::with_capacity(path.len());
  let mut pen = Point::ZERO;
  let mut incoming = Point::ZERO;
  // Where the subpath starts, the direction it leaves in and its first vertex.
  let mut start = Point::ZERO;
  let mut start_direction = Point::ZERO;
  let mut first = 0;

  for (index, command) in path.iter().enumerate() {
    let (leaving, arriving, position) = match *command {
      PathCommand::MoveTo(point) | PathCommand::LineTo(point) => (point - pen, point - pen, point),
      PathCommand::QuadTo(control, point) => {
        let (leaving, arriving) = tangents(pen, control, point);

        (leaving, arriving, point)
      }
      PathCommand::CubicTo(near, far, point) => {
        let (leaving, arriving) = if near == pen {
          tangents(near, far, point)
        } else if far == point {
          tangents(pen, near, far)
        } else {
          (near - pen, point - far)
        };

        (leaving, arriving, point)
      }
      PathCommand::Close => {
        let after_move = index > 0 && matches!(path[index - 1], PathCommand::MoveTo(_));
        let line = if start == pen && !after_move {
          start_direction
        } else {
          start - pen
        };

        (line, line, start)
      }
    };

    if let Some(last) = vertices.last_mut() {
      match path[index - 1] {
        PathCommand::MoveTo(_) => {
          start_direction = leaving;
          last.angle = degrees(leaving);
        }
        PathCommand::Close => {
          let angle = bisector(incoming, start_direction);

          last.angle = angle;
          vertices[first].angle = angle;
        }
        _ if matches!(command, PathCommand::MoveTo(_)) => last.angle = degrees(incoming),
        _ => last.angle = bisector(incoming, leaving),
      }
    }

    if matches!(command, PathCommand::MoveTo(_)) {
      start = position;
      first = vertices.len();
    }

    incoming = arriving;
    pen = position;
    vertices.push(Vertex {
      position,
      angle: 0.0,
    });
  }

  let end = if matches!(path.last(), Some(PathCommand::Close)) {
    let angle = bisector(incoming, start_direction);

    vertices[first].angle = angle;
    angle
  } else {
    degrees(incoming)
  };

  if let Some(last) = vertices.last_mut() {
    last.angle = end;
  }

  vertices
}

/// The directions a quadratic curve leaves its start in and reaches its end in.
fn tangents(start: Point<f32>, control: Point<f32>, end: Point<f32>) -> (Point<f32>, Point<f32>) {
  let (leaving, arriving) = (control - start, end - control);

  if leaving == Point::ZERO {
    (arriving, arriving)
  } else if arriving == Point::ZERO {
    (leaving, leaving)
  } else {
    (leaving, arriving)
  }
}

fn degrees(direction: Point<f32>) -> f32 {
  direction.y.atan2(direction.x).to_degrees()
}

/// Halfway between two directions, after Blink's `BisectingAngle`.
fn bisector(incoming: Point<f32>, outgoing: Point<f32>) -> f32 {
  let (mut incoming, outgoing) = (degrees(incoming), degrees(outgoing));
  let difference = incoming - outgoing;

  if difference > 180.0 || difference <= -180.0 {
    incoming += 360.0;
  }

  (incoming + outgoing) / 2.0
}
