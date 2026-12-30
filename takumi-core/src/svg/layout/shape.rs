//! The outline of a shape and the ops it draws with, after Blink's `SVGRectElement::AsPath`,
//! `SVGCircleElement::AsPath`, `SVGEllipseElement::AsPath`, `SVGLineElement::AsPath`,
//! `SVGPolyElement::AsPath`, `SVGPathElement::AsPath`, and `LayoutSVGShape`.

use super::{
  Bounds, Scope, Styled, SvgLayout, joined,
  paint::{ContextElement, ContextPaints},
};
use crate::{
  geometry::{PathBuilder, PathCommand, Point, Rect},
  math::approx_eq,
  path_data::PathData,
  resources::image::{SvgFill, SvgOp, SvgStrokeStyle},
  style::{Length, PaintPhase, ShapeRendering, Size, VectorEffect, Visibility},
  svg::{element::SvgElementKind, length::LengthAxis},
};

fn is_valid_length(length: f32) -> bool {
  length > 0.0 && length.is_finite()
}

impl SvgLayout<'_> {
  /// The outline the element draws, none when its geometry is invalid.
  pub(super) fn shape_commands(&self, styled: &Styled, scope: &Scope) -> Option<Vec<PathCommand>> {
    match styled.kind {
      SvgElementKind::Rect => self.rect_commands(styled, scope),
      SvgElementKind::Circle => self.circle_commands(styled, scope),
      SvgElementKind::Ellipse => self.ellipse_commands(styled, scope),
      SvgElementKind::Line => Some(self.line_commands(styled, scope)),
      SvgElementKind::Polyline => self.points_commands(styled.index, false),
      SvgElementKind::Polygon => self.points_commands(styled.index, true),
      SvgElementKind::Path => {
        let path = &styled.style().svg_geometry_data.d;

        (!path.is_empty()).then(|| path.commands().to_vec())
      }
      _ => None,
    }
  }

  fn size_px(&self, styled: &Styled, scope: &Scope, size: &Size, axis: LengthAxis) -> f32 {
    match size {
      Size::Length(length) => self.px(styled, scope, length, axis),
      _ => 0.0,
    }
  }

  fn rect_commands(&self, styled: &Styled, scope: &Scope) -> Option<Vec<PathCommand>> {
    let style = styled.style();
    let width = self.size_px(styled, scope, &style.box_data.width, LengthAxis::X);
    let height = self.size_px(styled, scope, &style.box_data.height, LengthAxis::Y);

    if !is_valid_length(width) || !is_valid_length(height) {
      return None;
    }

    let geometry = &style.svg_geometry_data;
    let x = self.px(styled, scope, &geometry.x, LengthAxis::X);
    let y = self.px(styled, scope, &geometry.y, LengthAxis::Y);
    let (mut rx, mut ry) = self.radii(styled, scope);

    // The radii are at most half the size, once resolved.
    rx = rx.min(width / 2.0);
    ry = ry.min(height / 2.0);

    if approx_eq(rx, 0.0) {
      Rect::from_xywh(x, y, width, height)?;

      return Some(PathCommand::rectangle(x, y, width, height));
    }

    // https://www.w3.org/TR/SVG11/shapes.html#RectElement
    let (right, bottom) = (x + width, y + height);
    let mut outline = Vec::new();

    outline.move_to((x + rx, y));

    for (from, to) in [
      ((right - rx, y), (right, y + ry)),
      ((right, bottom - ry), (right - rx, bottom)),
      ((x + rx, bottom), (x, bottom - ry)),
      ((x, y + ry), (x + rx, y)),
    ] {
      outline.line_to(from);
      outline.extend(PathData::corner_arc(from, to, rx, ry));
    }

    outline.close();
    Some(outline)
  }

  /// `rx` and `ry` in user units, where a radius that is missing takes the other.
  fn radii(&self, styled: &Styled, scope: &Scope) -> (f32, f32) {
    let geometry = &styled.style().svg_geometry_data;
    let radius = |length: Length, axis| {
      // A `calc()` below zero clamps to zero, as the properties are non-negative.
      (!matches!(length, Length::Auto)).then(|| self.px(styled, scope, &length, axis).max(0.0))
    };

    match (
      radius(geometry.rx.clone(), LengthAxis::X),
      radius(geometry.ry.clone(), LengthAxis::Y),
    ) {
      (None, None) => (0.0, 0.0),
      (Some(rx), None) => (rx, rx),
      (None, Some(ry)) => (ry, ry),
      (Some(rx), Some(ry)) => (rx, ry),
    }
  }

  fn circle_commands(&self, styled: &Styled, scope: &Scope) -> Option<Vec<PathCommand>> {
    let geometry = &styled.style().svg_geometry_data;
    let cx = self.px(styled, scope, &geometry.cx, LengthAxis::X);
    let cy = self.px(styled, scope, &geometry.cy, LengthAxis::Y);
    let r = self.px(styled, scope, &geometry.r, LengthAxis::Other);

    is_valid_length(r).then(|| ellipse_outline(cx, cy, r, r))
  }

  fn ellipse_commands(&self, styled: &Styled, scope: &Scope) -> Option<Vec<PathCommand>> {
    let geometry = &styled.style().svg_geometry_data;
    let cx = self.px(styled, scope, &geometry.cx, LengthAxis::X);
    let cy = self.px(styled, scope, &geometry.cy, LengthAxis::Y);
    let (rx, ry) = self.radii(styled, scope);

    (is_valid_length(rx) && is_valid_length(ry)).then(|| ellipse_outline(cx, cy, rx, ry))
  }

  fn line_commands(&self, styled: &Styled, scope: &Scope) -> Vec<PathCommand> {
    let coordinate = |name, axis| self.attribute_px(styled, scope, name, axis, Length::zero());

    vec![
      PathCommand::MoveTo(Point::new(
        coordinate("x1", LengthAxis::X),
        coordinate("y1", LengthAxis::Y),
      )),
      PathCommand::LineTo(Point::new(
        coordinate("x2", LengthAxis::X),
        coordinate("y2", LengthAxis::Y),
      )),
    ]
  }

  /// The outline of a `polyline` or a `polygon`, none unless it has two points.
  fn points_commands(&self, index: usize, close: bool) -> Option<Vec<PathCommand>> {
    let points = PathData::parse_points(self.attribute(index, "points")?);

    if points.len() < 2 {
      return None;
    }

    let mut commands: Vec<_> = points.into_iter().map(PathCommand::LineTo).collect();

    if let [PathCommand::LineTo(first), ..] = commands[..] {
      commands[0] = PathCommand::MoveTo(first);
    }

    if close {
      commands.push(PathCommand::Close);
    }

    Some(commands)
  }

  /// Draws a shape: its fill, its stroke, and the markers on it.
  pub(super) fn convert_shape(
    &mut self,
    styled: &Styled,
    scope: &Scope,
    commands: Vec<PathCommand>,
  ) -> Bounds {
    let mut outline = PathCommand::normalize(&commands).filter(|path| path.commands.len() >= 2)?;
    let style = styled.style();
    let bounds = outline.bounds;

    self.reach(bounds, scope);

    if style.inherited_data.visibility != Visibility::Visible {
      return Some(bounds);
    }

    let has_bbox = outline.control_bounds.width() > 0.0 && outline.control_bounds.height() > 0.0;
    let fill = self.resolve_fill(styled, has_bbox, scope);
    let stroke = self.resolve_stroke(styled, has_bbox, scope);
    let mut placed_fill = fill
      .as_ref()
      .and_then(|fill| self.place_fill(fill, bounds, scope.to_canvas));
    let mut placed_stroke = stroke
      .as_ref()
      .and_then(|stroke| self.place_stroke(stroke, bounds, scope.to_canvas));
    let has_markers = self.has_markers(styled, scope);
    let marked = ContextElement {
      to_canvas: scope.to_canvas,
      object_box: Some(Some(bounds).filter(Rect::has_area)),
    };
    let paints: ContextPaints = (
      fill.map(|mut fill| {
        fill.paint = fill.paint.within(marked);
        fill
      }),
      stroke.map(|mut stroke| {
        stroke.paint = stroke.paint.within(marked);
        stroke
      }),
    );
    let non_scaling = style.svg_data.vector_effect == VectorEffect::NonScalingStroke;
    let rect = styled.kind == SvgElementKind::Rect && self.radii(styled, scope) == (0.0, 0.0);
    let draw = |path, fill: Option<SvgFill>, stroke: Option<SvgStrokeStyle>| SvgOp::Draw {
      path,
      fill,
      stroke,
      anti_alias: !matches!(
        style.svg_inherited_data.shape_rendering,
        ShapeRendering::CrispEdges | ShapeRendering::OptimizeSpeed
      ),
      rect,
    };
    let mut ops = Vec::new();
    let mut reach = Some(bounds);
    let mut phases = style
      .svg_inherited_data
      .paint_order
      .phases()
      .into_iter()
      .filter(|phase| has_markers || *phase != PaintPhase::Markers)
      .peekable();

    // The ops of the shape, with a gap where its markers go.
    while let Some(phase) = phases.next() {
      match phase {
        PaintPhase::Markers => ops.push(None),
        PaintPhase::Fill => {
          let fill = placed_fill.take();
          let stroke = if !non_scaling && phases.next_if_eq(&PaintPhase::Stroke).is_some() {
            placed_stroke.take()
          } else {
            None
          };

          if fill.is_some() || stroke.is_some() {
            // The markers and a stroke of its own read the outline again.
            let path = if has_markers || placed_stroke.is_some() {
              outline.commands.clone()
            } else {
              std::mem::take(&mut outline.commands)
            };

            ops.push(Some(draw(path, fill, stroke)));
          }
        }
        PaintPhase::Stroke => {
          let Some(mut stroke) = placed_stroke.take() else {
            continue;
          };

          if !non_scaling {
            ops.push(Some(draw(outline.commands.clone(), None, Some(stroke))));
            continue;
          }

          // Blink's `SVGShapePainter` strokes in the space of the host, and
          // `SetupNonScalingStrokeContext` not at all where the transform has no inverse.
          let to_host = self.non_scaling_stroke_transform(scope.to_canvas);

          if let Some(inverse) = to_host.normal_inverse() {
            stroke.paint = stroke.paint.transformed(to_host);

            let path = outline
              .commands
              .iter()
              .map(|command| command.transformed(to_host))
              .collect();

            ops.push(Some(SvgOp::PushTransform(inverse)));
            ops.push(Some(draw(path, None, Some(stroke))));
            ops.push(Some(SvgOp::Pop));
          }
        }
      }
    }

    for op in ops {
      match op {
        Some(op) => self.push(op),
        None => {
          let marker_scope = Scope {
            context_paints: Some(&paints),
            ..*scope
          };
          let markers = self.convert_markers(styled, &outline.commands, &marker_scope);

          reach = joined(reach, markers.or(Some(Rect::ZERO)));
        }
      }
    }

    reach
  }
}

/// An ellipse as four arcs, after Blink's `Path::AddEllipse`.
fn ellipse_outline(cx: f32, cy: f32, rx: f32, ry: f32) -> Vec<PathCommand> {
  let mut outline = Vec::new();

  outline.move_to((cx + rx, cy));
  outline.extend(PathData::corner_arc((cx + rx, cy), (cx, cy + ry), rx, ry));
  outline.extend(PathData::corner_arc((cx, cy + ry), (cx - rx, cy), rx, ry));
  outline.extend(PathData::corner_arc((cx - rx, cy), (cx, cy - ry), rx, ry));
  outline.extend(PathData::corner_arc((cx, cy - ry), (cx + rx, cy), rx, ry));
  outline.close();
  outline
}
