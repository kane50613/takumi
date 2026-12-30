//! The fill and stroke of a shape, after Blink's `SVGLayoutSupport::ResolveSVGPaint` and
//! `ApplyStrokeStyleToStrokeData`.

use std::rc::Rc;

use super::{Bounds, Scope, Styled, SvgLayout, paint_server::Server};
use crate::{
  geometry::Rect,
  resources::image::{SvgFill, SvgOpPaint, SvgStrokeStyle},
  style::{Affine, Color, FillRule, LineCap, LineJoin, SvgPaint},
  svg::length::LengthAxis,
};

/// A paint before the shape it covers is known.
#[derive(Clone)]
pub(super) enum Paint {
  Color(Color),
  /// A server, and the element whose geometry it keeps when it came through `context-fill` or
  /// `context-stroke`.
  Server(Rc<Server>, Option<ContextElement>),
}

/// The `use` element or marked shape that `context-fill` and `context-stroke` paint as.
#[derive(Clone, Copy)]
pub(super) struct ContextElement {
  pub(super) to_canvas: Affine,
  /// Its bounding box, none on the first pass over a `use`, whose content gives it.
  pub(super) object_box: Option<Bounds>,
}

#[derive(Clone)]
pub(super) struct Fill {
  pub(super) paint: Paint,
  pub(super) opacity: f32,
  pub(super) evenodd: bool,
}

#[derive(Clone)]
pub(super) struct Stroke {
  pub(super) paint: Paint,
  pub(super) opacity: f32,
  pub(super) width: f32,
  pub(super) miter_limit: f32,
  pub(super) cap: LineCap,
  pub(super) join: LineJoin,
  pub(super) dash: Option<Rc<(Vec<f32>, f32)>>,
}

/// The fill and stroke of the element that `context-fill` and `context-stroke` name.
pub(super) type ContextPaints = (Option<Fill>, Option<Stroke>);

impl Paint {
  /// The paint as content inside `element` takes it. One that `element` took from its own context
  /// stays with the element that set it.
  pub(super) fn within(self, element: ContextElement) -> Self {
    match self {
      Self::Server(server, outer) => Self::Server(server, outer.or(Some(element))),
      color => color,
    }
  }

  /// The paint as the content of the `use` that is `element` takes it. As in Blink's
  /// `SVGContainerPainter`, each `use` makes a coordinate space of its own for a paint from its
  /// context, which keeps the bounding box of the element that set it.
  pub(super) fn within_use(self, element: ContextElement) -> Self {
    match self {
      Self::Server(server, outer) => {
        let object_box = outer.map_or(element.object_box, |outer| outer.object_box);

        Self::Server(
          server,
          Some(ContextElement {
            object_box,
            ..element
          }),
        )
      }
      color => color,
    }
  }
}

fn split_alpha(color: Color) -> (Paint, f32) {
  let (color, opacity) = color.split_alpha();

  (Paint::Color(color), opacity)
}

impl Color {
  /// The colour made opaque, and the opacity it had.
  pub(super) fn split_alpha(self) -> (Self, f32) {
    let [red, green, blue, alpha] = self.0;

    (Self([red, green, blue, 255]), f32::from(alpha) / 255.0)
  }
}

impl SvgLayout<'_> {
  /// The fill of the shape, none when it has none to paint.
  pub(super) fn resolve_fill(
    &mut self,
    styled: &Styled,
    has_bbox: bool,
    scope: &Scope,
  ) -> Option<Fill> {
    let style = styled.style();

    if scope.in_clip_path {
      // A `clipPath` child can be filled only with a black color.
      return Some(Fill {
        paint: Paint::Color(Color::black()),
        opacity: 1.0,
        evenodd: style.misc_inherited_data.clip_rule == FillRule::EvenOdd,
      });
    }

    let (paint, opacity) =
      self.resolve_paint(&style.svg_fill_data.fill, styled, has_bbox, scope)?;

    Some(Fill {
      paint,
      opacity: opacity * style.svg_fill_data.fill_opacity.0.clamp(0.0, 1.0),
      evenodd: style.svg_inherited_data.fill_rule == FillRule::EvenOdd,
    })
  }

  /// The stroke of the shape, none when it has none to paint or is a `clipPath` child.
  pub(super) fn resolve_stroke(
    &mut self,
    styled: &Styled,
    has_bbox: bool,
    scope: &Scope,
  ) -> Option<Stroke> {
    if scope.in_clip_path {
      return None;
    }

    let style = styled.style();
    let data = &style.svg_stroke_data;
    let (paint, opacity) = self.resolve_paint(&data.stroke, styled, has_bbox, scope)?;
    let width = self.px(styled, scope, &data.stroke_width, LengthAxis::Other);

    if !(width > 0.0 && width.is_finite()) {
      return None;
    }

    Some(Stroke {
      paint,
      opacity: opacity * data.stroke_opacity.0.clamp(0.0, 1.0),
      width,
      miter_limit: data.stroke_miterlimit.get(),
      cap: data.stroke_linecap,
      join: style.misc_inherited_data.stroke_linejoin,
      dash: self.dash_pattern(styled, scope).map(|dashes| {
        Rc::new((
          dashes,
          self.px(styled, scope, &data.stroke_dashoffset, LengthAxis::Other),
        ))
      }),
    })
  }

  /// The paint a `fill` or `stroke` value names, with the opacity its color carries.
  fn resolve_paint(
    &mut self,
    paint: &SvgPaint,
    styled: &Styled,
    has_bbox: bool,
    scope: &Scope,
  ) -> Option<(Paint, f32)> {
    match paint {
      SvgPaint::None => None,
      SvgPaint::ContextFill => {
        let (fill, _) = scope.context_paints?;

        fill.as_ref().map(|fill| (fill.paint.clone(), 1.0))
      }
      SvgPaint::ContextStroke => {
        let (_, stroke) = scope.context_paints?;

        stroke.as_ref().map(|stroke| (stroke.paint.clone(), 1.0))
      }
      SvgPaint::Color(color) => Some(split_alpha(self.resolve_color(styled, color))),
      SvgPaint::Url(resource, fallback) => self
        .reference(resource)
        .and_then(|link| self.paint_server(link, scope))
        // A server in bounding box units paints only a shape that has a bounding box.
        // https://www.w3.org/TR/SVG11/painting.html#SpecifyingPaint
        .filter(|(paint, _)| match paint {
          Paint::Server(server, _) => has_bbox || !server.is_placed_by_box(),
          Paint::Color(_) => true,
        })
        .or_else(|| Some(split_alpha(self.resolve_color(styled, fallback.as_ref()?)))),
    }
  }

  /// The paint on a shape with `bounds` in the space that `to_canvas` maps to the canvas, none
  /// when it has no bounding box to size itself by.
  fn place_paint(
    &mut self,
    paint: &Paint,
    bounds: Rect<f32>,
    to_canvas: Affine,
  ) -> Option<SvgOpPaint> {
    let (server, element) = match paint {
      Paint::Color(color) => return Some(SvgOpPaint::Color(*color)),
      Paint::Server(server, element) => (server, element),
    };
    let object_box = match element {
      Some(element) if server.reads_box() => {
        self.awaits_use_box |= element.object_box.is_none();
        element.object_box??
      }
      _ => bounds,
    };

    if !self.budget.spend_painted(server.weight()) {
      return None;
    }

    let placed = server.placed(object_box)?;

    // The paint lands as it does on the context element.
    Some(
      match element.and_then(|element| (element.to_canvas.invert()? * to_canvas).invert()) {
        Some(from_element) => placed.transformed(from_element),
        None => placed,
      },
    )
  }

  pub(super) fn place_fill(
    &mut self,
    fill: &Fill,
    bounds: Rect<f32>,
    to_canvas: Affine,
  ) -> Option<SvgFill> {
    Some(SvgFill {
      paint: self.place_paint(&fill.paint, bounds, to_canvas)?,
      opacity: fill.opacity,
      evenodd: fill.evenodd,
    })
  }

  pub(super) fn place_stroke(
    &mut self,
    stroke: &Stroke,
    bounds: Rect<f32>,
    to_canvas: Affine,
  ) -> Option<SvgStrokeStyle> {
    Some(SvgStrokeStyle {
      paint: self.place_paint(&stroke.paint, bounds, to_canvas)?,
      opacity: stroke.opacity,
      width: stroke.width,
      miter_limit: stroke.miter_limit,
      cap: stroke.cap,
      join: stroke.join,
      dash: stroke.dash.as_deref().cloned(),
    })
  }

  /// `stroke-dasharray` as an even list of user units, none where it paints a solid line.
  /// https://www.w3.org/TR/SVG11/painting.html#StrokeDasharrayProperty
  fn dash_pattern(&mut self, styled: &Styled, scope: &Scope) -> Option<Vec<f32>> {
    let lengths = styled.style().svg_stroke_data.stroke_dasharray.as_ref()?;
    let lengths = lengths.lengths();

    // Blink caps nothing, so the pattern costs the document as much as it paints.
    if !self.budget.spend_painted(lengths.len()) {
      return None;
    }

    let mut list: Vec<f32> = lengths
      .iter()
      .map(|length| self.px(styled, scope, length, LengthAxis::Other))
      .collect();

    // A negative value is an error, and a sum of zero renders as if there were none.
    if list.iter().any(|dash| dash.is_sign_negative()) || list.iter().sum::<f32>().to_bits() <= 4 {
      return None;
    }

    // An odd list repeats to an even one.
    if !list.len().is_multiple_of(2) {
      list.extend_from_within(..);
    }

    Some(list)
  }
}
