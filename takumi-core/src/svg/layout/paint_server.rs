//! Gradients and patterns, after Blink's `LayoutSVGResourceLinearGradient`,
//! `LayoutSVGResourceRadialGradient`, and `LayoutSVGResourcePattern`.

use std::rc::Rc;

use super::{
  Scope, SvgLayout, Units, ops::is_identity, paint::Paint, view_box::PreserveAspectRatio,
};
use crate::{
  geometry::{Point, Rect, Size},
  math::approx_eq,
  paint::SpreadMethod,
  resources::{
    image::{SvgGradient, SvgGradientStop, SvgOp, SvgOpPaint},
    svg_size::ViewBox,
  },
  style::{Affine, FromCssStr, Length, PercentageNumber},
  svg::{
    element::SvgElementKind,
    length::{LengthAxis, SvgLengthContext},
  },
};

/// What an element without it takes from the elements its `href` names.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Inherited {
  Attribute(&'static str),
  /// The stops of a gradient, the tile of a pattern or the primitives of a filter.
  Content,
}

impl Inherited {
  /// Whether an element of the kind `source` hands it on to one of the kind `target`.
  fn passes_between(self, source: SvgElementKind, target: SvgElementKind) -> bool {
    match target {
      SvgElementKind::LinearGradient | SvgElementKind::RadialGradient => match self {
        Self::Content | Self::Attribute("gradientUnits" | "spreadMethod" | "gradientTransform") => {
          source.is_gradient()
        }
        Self::Attribute("x1" | "y1" | "x2" | "y2") => {
          source == target && target == SvgElementKind::LinearGradient
        }
        Self::Attribute("cx" | "cy" | "r" | "fx" | "fy" | "fr") => {
          source == target && target == SvgElementKind::RadialGradient
        }
        Self::Attribute(_) => false,
      },
      SvgElementKind::Pattern | SvgElementKind::Filter => source == target,
      _ => false,
    }
  }
}

/// A gradient or a pattern in its own units.
pub(super) struct Server {
  units: Units,
  /// The paint in those units. A pattern's `transform` does not hold the corner of its tile yet.
  paint: SvgOpPaint,
  tile: Option<Tile>,
}

/// How a pattern sizes and fills its tile.
struct Tile {
  rect: Rect<f32>,
  content_units: Units,
  view_box: Option<(ViewBox, PreserveAspectRatio)>,
  weight: usize,
}

impl Server {
  /// What each draw of it costs beside its op.
  pub(super) fn weight(&self) -> usize {
    self.tile.as_ref().map_or(0, |tile| tile.weight)
  }

  /// Whether its geometry is in units of the bounding box.
  pub(super) fn is_placed_by_box(&self) -> bool {
    self.units == Units::ObjectBoundingBox
  }

  /// Whether it needs a bounding box at all, for its content too.
  pub(super) fn reads_box(&self) -> bool {
    self.is_placed_by_box()
      || self
        .tile
        .as_ref()
        .is_some_and(|tile| tile.content_units == Units::ObjectBoundingBox)
  }

  /// The paint in user units on content with `object_box`, none where that has no area to size it.
  pub(super) fn placed(&self, object_box: Rect<f32>) -> Option<SvgOpPaint> {
    if self.reads_box() && !object_box.has_area() {
      return None;
    }

    let mut paint = self.paint.clone();
    let Some(tile) = &self.tile else {
      return Some(if self.is_placed_by_box() {
        paint.transformed(object_box.unit_square_transform())
      } else {
        paint
      });
    };
    let SvgOpPaint::Pattern {
      ops,
      transform,
      width,
      height,
    } = &mut paint
    else {
      return None;
    };
    let rect = if self.is_placed_by_box() {
      tile.rect.in_bounding_box(&object_box)?
    } else {
      tile.rect
    };

    // A `viewBox` takes the place of the content units.
    let fit = if let Some((view_box, aspect)) = tile.view_box {
      view_box.to_transform(aspect, Size::new(rect.width(), rect.height()))
    } else if tile.content_units == Units::ObjectBoundingBox {
      Affine::scale(object_box.width(), object_box.height())
    } else {
      Affine::IDENTITY
    };

    if !is_identity(fit) {
      ops.insert(0, SvgOp::PushTransform(fit));
      ops.push(SvgOp::Pop);
    }

    *transform *= Affine::translation(rect.left, rect.top);
    *width = rect.width();
    *height = rect.height();
    Some(paint)
  }
}

impl SvgOpPaint {
  fn transform_mut(&mut self) -> Option<&mut Affine> {
    match self {
      Self::Color(_) => None,
      Self::Linear { gradient, .. } | Self::Radial { gradient, .. } => {
        Some(&mut gradient.transform)
      }
      Self::Pattern { transform, .. } => Some(transform),
    }
  }

  /// The paint drawn in a space that `outer` maps its user space into.
  pub(super) fn transformed(mut self, outer: Affine) -> Self {
    if let Some(transform) = self.transform_mut() {
      *transform = outer * *transform;
    }

    self
  }
}

impl SvgLayout<'_> {
  /// The paint the server element at `index` makes with its opacity, a colour where it degenerates
  /// to one, none where the element is no server.
  pub(super) fn paint_server(&mut self, index: usize, scope: &Scope) -> Option<(Paint, f32)> {
    let key = (index, scope.view_box.to_bits());

    if let Some(server) = self.servers.get(&key) {
      return Some((Paint::Server(Rc::clone(server), None), 1.0));
    }

    let kind = self.document.elements[index].kind;
    let server = match kind {
      SvgElementKind::LinearGradient | SvgElementKind::RadialGradient => {
        match self.gradient(index, kind, scope)? {
          Ok(server) => server,
          Err(stop) => return Some((Paint::Color(stop.color), stop.opacity)),
        }
      }
      SvgElementKind::Pattern => self
        .guarded(index, |layout| layout.pattern(index, scope))
        .flatten()?,
      _ => return None,
    };
    let server = Rc::new(server);

    // A pattern reads the paints of the `use` or marker it sits in, so one inside them is not shared.
    if scope.context_paints.is_none() || server.tile.is_none() {
      self.servers.insert(key, Rc::clone(&server));
    }

    Some((Paint::Server(server, None), 1.0))
  }

  /// The gradient, or the one stop it paints with everywhere.
  fn gradient(
    &mut self,
    index: usize,
    kind: SvgElementKind,
    scope: &Scope,
  ) -> Option<Result<Server, SvgGradientStop>> {
    let stops = self.gradient_stops(index)?;

    if stops.len() < 2 {
      return stops.first().cloned().map(Err);
    }

    if !self.budget.spend_painted(stops.len()) {
      return None;
    }

    let units = self.units(index, "gradientUnits", Units::ObjectBoundingBox);
    let spread_source = self.resolve_attr(index, "spreadMethod");
    let spread = match self.attribute(spread_source, "spreadMethod") {
      Some("reflect") => SpreadMethod::Reflect,
      Some("repeat") => SpreadMethod::Repeat,
      _ => SpreadMethod::Pad,
    };
    let gradient = SvgGradient {
      transform: self.own_transform(index, scope),
      spread,
      stops: stops.to_vec(),
    };
    let mut number =
      |name: &'static str, default: Length| self.resolve_number(index, name, units, scope, default);
    let paint = if kind == SvgElementKind::LinearGradient {
      SvgOpPaint::Linear {
        start: Point::new(number("x1", Length::zero()), number("y1", Length::zero())),
        end: Point::new(
          number("x2", Length::Percentage(100.0)),
          number("y2", Length::zero()),
        ),
        gradient,
      }
    } else {
      let positive = |length: f32| length > 0.0 && length.is_finite();
      let radius = number("r", Length::Percentage(50.0));

      // A radius of zero paints the area with the color and opacity of the last stop.
      // https://www.w3.org/TR/SVG11/pservers.html#RadialGradientElementRAttribute
      if !positive(radius) {
        return stops.last().cloned().map(Err);
      }

      let center = Point::new(
        number("cx", Length::Percentage(50.0)),
        number("cy", Length::Percentage(50.0)),
      );

      SvgOpPaint::Radial {
        center,
        radius,
        focal: Point::new(
          number("fx", Length::Px(center.x)),
          number("fy", Length::Px(center.y)),
        ),
        focal_radius: Some(number("fr", Length::zero()))
          .filter(|radius| positive(*radius))
          .unwrap_or(0.0),
        gradient,
      }
    };

    Some(Ok(Server {
      units,
      paint,
      tile: None,
    }))
  }

  fn pattern(&mut self, index: usize, scope: &Scope) -> Option<Server> {
    let source = self.href_source(index, Inherited::Content)?;
    let view_box_source = self.resolve_attr(index, "viewBox");
    let aspect_source = self.resolve_attr(index, "preserveAspectRatio");
    let view_box = self
      .attribute(view_box_source, "viewBox")
      .and_then(ViewBox::parse)
      .map(|view_box| (view_box, self.aspect_ratio(aspect_source)));
    let units = self.units(index, "patternUnits", Units::ObjectBoundingBox);
    let content_units = self.units(index, "patternContentUnits", Units::UserSpaceOnUse);
    let transform = self.own_transform(index, scope);
    let mut number =
      |name: &'static str| self.resolve_number(index, name, units, scope, Length::zero());
    let rect =
      Rect::positive_from_xywh(number("x"), number("y"), number("width"), number("height"))?;
    let context = self.styles.in_place(source);
    let content_scope = Scope {
      to_canvas: Affine::IDENTITY,
      ..*scope
    };
    let content = self.list(|layout| layout.convert_children(source, &context, &content_scope));

    // A pattern without content paints nothing, so its fallback does.
    content.bounds?;

    Some(Server {
      units,
      paint: SvgOpPaint::Pattern {
        ops: content.ops,
        transform,
        width: 0.0,
        height: 0.0,
      },
      tile: Some(Tile {
        rect,
        content_units,
        view_box,
        weight: content.weight,
      }),
    })
  }

  /// The nearest element of the `href` chain that has `what`, from the one at `index` itself on.
  /// None when the chain ends, comes back to where it was or meets an element that does not hand
  /// `what` on first.
  pub(super) fn href_source(&mut self, index: usize, what: Inherited) -> Option<usize> {
    let kind = self.document.elements[index].kind;
    let mut visited = Vec::new();
    let mut next = Some(index);
    let source = loop {
      let Some(link) =
        next.filter(|&link| what.passes_between(self.document.elements[link].kind, kind))
      else {
        break None;
      };

      let target = self.href_target(link);

      // Reading an attribute is as quick as looking up where the chain leads.
      match what {
        Inherited::Attribute(name) if self.has_attribute(link, name) => break Some(link),
        Inherited::Attribute(_) if target.is_none() => break None,
        _ => {}
      }

      if let Some(&source) = self.href_sources.get(&(link, what)) {
        break source;
      }

      // What a chain that comes back here finds.
      self.href_sources.insert((link, what), None);
      visited.push(link);

      if what == Inherited::Content && self.has_content(link) {
        break Some(link);
      }

      next = target;
    };

    if source.is_some() {
      for link in visited {
        self.href_sources.insert((link, what), source);
      }
    }

    source
  }

  /// Whether the element at `index` has content for the elements that name it.
  fn has_content(&self, index: usize) -> bool {
    match self.document.elements[index].kind {
      SvgElementKind::Pattern => self.document.children(index).next().is_some(),
      SvgElementKind::Filter => self.document.element_children(index).next().is_some(),
      _ => self
        .document
        .children(index)
        .any(|child| self.document.elements[child].kind == SvgElementKind::Stop),
    }
  }

  /// The element of the `href` chain that sets the attribute, or the element itself.
  fn resolve_attr(&mut self, index: usize, name: &'static str) -> usize {
    if self.has_attribute(index, name) {
      return index;
    }

    self
      .href_source(index, Inherited::Attribute(name))
      .unwrap_or(index)
  }

  pub(super) fn units(&mut self, index: usize, name: &'static str, default: Units) -> Units {
    let source = self.resolve_attr(index, name);

    match self.attribute(source, name) {
      Some("userSpaceOnUse") => Units::UserSpaceOnUse,
      Some("objectBoundingBox") => Units::ObjectBoundingBox,
      _ => default,
    }
  }

  /// The element's own `gradientTransform` or `patternTransform`, moved by its transform origin.
  fn own_transform(&mut self, index: usize, scope: &Scope) -> Affine {
    let styled = self.styled_in_place(index);
    self.resolve_transform(&styled, scope)
  }

  /// A length attribute of the server, read from the nearest element of the `href` chain that
  /// sets it, in user units or in fractions of the bounding box.
  pub(super) fn resolve_number(
    &mut self,
    index: usize,
    name: &'static str,
    units: Units,
    scope: &Scope,
    default: Length,
  ) -> f32 {
    let source = self.resolve_attr(index, name);
    let styled = self.styled_in_place(source);
    let length = self.length_attribute(source, name).unwrap_or(default);

    if units == Units::ObjectBoundingBox {
      return SvgLengthContext::resolve_in_bounding_box(&length, styled.sizing());
    }

    let axis = match name {
      "x" | "x1" | "x2" | "cx" | "fx" | "width" => LengthAxis::X,
      "y" | "y1" | "y2" | "cy" | "fy" | "height" => LengthAxis::Y,
      _ => LengthAxis::Other,
    };

    self.px(&styled, scope, &length, axis)
  }

  /// The stops the gradient at `index` paints with, its own or those its `href` chain reaches.
  fn gradient_stops(&mut self, index: usize) -> Option<Rc<[SvgGradientStop]>> {
    let holder = self.href_source(index, Inherited::Content)?;

    if let Some(stops) = self.gradient_stops.get(&holder) {
      return Some(stops.clone());
    }

    let stops: Rc<[_]> = self.resolve_stops(holder).into();

    self.gradient_stops.insert(holder, stops.clone());
    Some(stops)
  }

  fn resolve_stops(&mut self, gradient: usize) -> Vec<SvgGradientStop> {
    let mut stops: Vec<SvgGradientStop> = Vec::new();
    let mut previous_offset = 0.0_f32;

    for stop in self.document.children(gradient) {
      if self.document.elements[stop].kind != SvgElementKind::Stop {
        continue;
      }

      let offset = self
        .attribute(stop, "offset")
        .and_then(|text| PercentageNumber::from_css_str(text).ok())
        .map_or(previous_offset, |PercentageNumber(offset)| offset);

      previous_offset = offset;

      let styled = self.styled_in_place(stop);
      let data = &styled.style().svg_stop_data;
      let (color, opacity) = self.resolve_color(&styled, &data.stop_color).split_alpha();

      stops.push(SvgGradientStop {
        offset: offset.clamp(0.0, 1.0),
        color,
        opacity: opacity * data.stop_opacity.0.clamp(0.0, 1.0),
      });
    }

    spread_equal_offsets(&mut stops);
    stops
  }
}

/// Gives the stops that share an offset distinct ones, as usvg does.
fn spread_equal_offsets(stops: &mut Vec<SvgGradientStop>) {
  // Of three stops at one offset, the middle one goes.
  let mut kept: Vec<SvgGradientStop> = Vec::with_capacity(stops.len());

  for stop in stops.drain(..) {
    if let [.., first, second] = kept.as_slice()
      && approx_eq(first.offset, second.offset)
      && approx_eq(second.offset, stop.offset)
    {
      kept.pop();
    }

    kept.push(stop);
  }

  *stops = kept;

  // Two stops at zero become zero and a hair above it.
  if stops.len() >= 2 {
    for index in 0..stops.len() - 1 {
      let first = stops[index].offset;
      let second = stops[index + 1].offset;

      if approx_eq(first, 0.0) && approx_eq(second, 0.0) {
        stops[index + 1].offset = (first + f32::EPSILON).clamp(0.0, 1.0);
      }
    }
  }

  // An offset below the one before it takes the previous one, which moves back a hair.
  for index in 1..stops.len() {
    let previous = stops[index - 1].offset;
    let current = stops[index].offset;

    if previous > current || approx_eq(previous, current) {
      stops[index - 1].offset = (previous - f32::EPSILON).clamp(0.0, 1.0);
      stops[index].offset = previous.clamp(0.0, 1.0);
    }
  }
}
