use std::fmt;

use cssparser::Parser;
use kurbo::{
  Affine as KurboAffine, BezPath, Ellipse, ParamCurve, ParamCurveArclen, PathEl, PathSeg, Rect,
  Shape,
};

use crate::{
  geometry::{Point, Size, arclen_accuracy},
  style::{
    AbsoluteColor, Angle, Animatable, BasicShape, FromCss, Length, MakeComputed, ParseMode,
    ParseResult, ShapePosition, SizingContext, SpacePair, ToCss, discrete, impl_css_enum,
    parse_nested_block,
  },
};

/// Flattening tolerance (CSS px) for arc-length integration and shape sampling.
const ARCLEN_ACCURACY: f64 = 0.25;

/// `<ray-size>`: how the ray's 100% length is resolved against the reference box.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum RaySize {
  /// Distance to the closest box side.
  #[default]
  ClosestSide,
  /// Distance to the closest box corner.
  ClosestCorner,
  /// Distance to the farthest box side.
  FarthestSide,
  /// Distance to the farthest box corner.
  FarthestCorner,
  /// Distance to the box side the ray points at.
  Sides,
}

impl_css_enum!(
  RaySize,
  "closest-side" => RaySize::ClosestSide,
  "closest-corner" => RaySize::ClosestCorner,
  "farthest-side" => RaySize::FarthestSide,
  "farthest-corner" => RaySize::FarthestCorner,
  "sides" => RaySize::Sides,
);

/// The `ray()` offset-path function: a line from a start point at a given angle.
#[derive(Debug, Clone, PartialEq)]
pub struct RayShape {
  /// Direction; `0deg` points up, increasing clockwise.
  pub angle: Angle,
  /// How the ray's length (the 100% offset-distance) is resolved.
  pub size: RaySize,
  /// Whether the ray is shortened to keep the element within the box.
  pub contain: bool,
  /// Explicit `at <position>` start; falls back to offset-position then center.
  pub position: Option<ShapePosition>,
}

fn parse_ray<'i>(input: &mut Parser<'i>) -> ParseResult<'i, RayShape> {
  input.expect_function_matching("ray")?;
  parse_nested_block(input, |input| {
    let mut angle = None;
    let mut size = None;
    let mut contain = false;
    let mut position = None;

    loop {
      if angle.is_none()
        && let Ok(value) = input.try_parse(Angle::from_css)
      {
        angle = Some(value);
        continue;
      }
      if size.is_none()
        && let Ok(value) = input.try_parse(RaySize::from_css)
      {
        size = Some(value);
        continue;
      }
      if !contain
        && input
          .try_parse(|input| input.expect_ident_matching("contain"))
          .is_ok()
      {
        contain = true;
        continue;
      }
      if position.is_none()
        && input
          .try_parse(|input| input.expect_ident_matching("at"))
          .is_ok()
      {
        position = Some(ShapePosition::from_css(input)?);
        continue;
      }
      break;
    }

    let Some(angle) = angle else {
      return Err(input.new_error_for_next_token());
    };

    Ok(RayShape {
      angle,
      size: size.unwrap_or_default(),
      contain,
      position,
    })
  })
}

/// `<coord-box>`: which box edge a bare coord-box offset-path traces.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum CoordBox {
  /// `content-box`
  ContentBox,
  /// `padding-box`
  PaddingBox,
  /// `border-box` (the offset-path initial coord-box).
  #[default]
  BorderBox,
  /// `margin-box`
  MarginBox,
  /// `fill-box`
  FillBox,
  /// `stroke-box`
  StrokeBox,
  /// `view-box`
  ViewBox,
}

impl_css_enum!(
  CoordBox,
  "content-box" => CoordBox::ContentBox,
  "padding-box" => CoordBox::PaddingBox,
  "border-box" => CoordBox::BorderBox,
  "margin-box" => CoordBox::MarginBox,
  "fill-box" => CoordBox::FillBox,
  "stroke-box" => CoordBox::StrokeBox,
  "view-box" => CoordBox::ViewBox,
);

/// The non-`none` value of the CSS `offset-path` property.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum OffsetPath {
  /// `ray()`
  Ray(RayShape),
  /// A basic shape: `path()`, `polygon()`, `circle()`, `ellipse()`, `inset()`.
  Shape(BasicShape),
  /// A bare `<coord-box>` (traces that box's edge).
  CoordBox(CoordBox),
}

impl MakeComputed for OffsetPath {
  fn make_computed(&mut self, sizing: &SizingContext) {
    if let OffsetPath::Shape(shape) = self {
      shape.make_computed(sizing);
    }
  }
}

impl<'i> FromCss<'i> for OffsetPath {
  fn from_css_in(input: &mut Parser<'i>, mode: ParseMode) -> ParseResult<'i, Self> {
    if let Ok(ray) = input.try_parse(parse_ray) {
      return Ok(OffsetPath::Ray(ray));
    }
    if let Ok(shape) = input.try_parse(|input| BasicShape::from_css_in(input, mode)) {
      return Ok(OffsetPath::Shape(shape));
    }
    Ok(OffsetPath::CoordBox(CoordBox::from_css(input)?))
  }

  const VALID_TOKENS: &'static [&'static str] = &["ray()", "path()", "border-box"];
}

impl ToCss for OffsetPath {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    match self {
      OffsetPath::Ray(ray) => {
        dest.write_str("ray(")?;
        ray.angle.to_css(dest)?;
        if ray.size != RaySize::default() {
          dest.write_char(' ')?;
          ray.size.to_css(dest)?;
        }
        if ray.contain {
          dest.write_str(" contain")?;
        }
        if let Some(position) = &ray.position {
          dest.write_str(" at ")?;
          position.to_css(dest)?;
        }
        dest.write_char(')')
      }
      OffsetPath::Shape(shape) => shape.to_css(dest),
      OffsetPath::CoordBox(coord_box) => coord_box.to_css(dest),
    }
  }
}

/// CSS `offset-anchor`: the box point that is placed on the path.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum OffsetAnchor {
  /// `auto`: use `transform-origin`.
  #[default]
  Auto,
  /// A fixed `<position>` within the box.
  Position(ShapePosition),
}

impl MakeComputed for OffsetAnchor {
  fn make_computed(&mut self, sizing: &SizingContext) {
    if let OffsetAnchor::Position(position) = self {
      position.make_computed(sizing);
    }
  }
}

impl OffsetAnchor {
  /// The explicit anchor point, or `None` when it defaults to transform-origin.
  pub fn resolve(&self, sizing: &SizingContext, width: f32, height: f32) -> Option<(f32, f32)> {
    match self {
      OffsetAnchor::Auto => None,
      OffsetAnchor::Position(position) => {
        let point = position.to_point(sizing, Size { width, height });
        Some((point.x, point.y))
      }
    }
  }
}

impl<'i> FromCss<'i> for OffsetAnchor {
  fn from_css_in(input: &mut Parser<'i>, mode: ParseMode) -> ParseResult<'i, Self> {
    if input
      .try_parse(|input| input.expect_ident_matching("auto"))
      .is_ok()
    {
      return Ok(OffsetAnchor::Auto);
    }
    Ok(OffsetAnchor::Position(ShapePosition::from_css_in(
      input, mode,
    )?))
  }

  const VALID_TOKENS: &'static [&'static str] = &["auto", "<length>"];
}

impl ToCss for OffsetAnchor {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    match self {
      OffsetAnchor::Auto => dest.write_str("auto"),
      OffsetAnchor::Position(position) => position.to_css(dest),
    }
  }
}

/// CSS `offset-position`: the path's starting position for `ray()`/shapes.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum OffsetPosition {
  /// `normal`: behaves as `at center` for the path's start.
  #[default]
  Normal,
  /// `auto`: use the element's static position (approximated as `normal`).
  Auto,
  /// A fixed `<position>`.
  Position(ShapePosition),
}

impl MakeComputed for OffsetPosition {
  fn make_computed(&mut self, sizing: &SizingContext) {
    if let OffsetPosition::Position(position) = self {
      position.make_computed(sizing);
    }
  }
}

impl OffsetPosition {
  fn resolve(&self, sizing: &SizingContext, border_box: Size<f32>) -> Option<Point<f32>> {
    match self {
      OffsetPosition::Position(position) => Some(position.to_point(sizing, border_box)),
      _ => None,
    }
  }
}

impl<'i> FromCss<'i> for OffsetPosition {
  fn from_css_in(input: &mut Parser<'i>, mode: ParseMode) -> ParseResult<'i, Self> {
    if input
      .try_parse(|input| input.expect_ident_matching("normal"))
      .is_ok()
    {
      return Ok(OffsetPosition::Normal);
    }
    if input
      .try_parse(|input| input.expect_ident_matching("auto"))
      .is_ok()
    {
      return Ok(OffsetPosition::Auto);
    }
    Ok(OffsetPosition::Position(ShapePosition::from_css_in(
      input, mode,
    )?))
  }

  const VALID_TOKENS: &'static [&'static str] = &["normal", "auto", "<length>"];
}

impl ToCss for OffsetPosition {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    match self {
      OffsetPosition::Normal => dest.write_str("normal"),
      OffsetPosition::Auto => dest.write_str("auto"),
      OffsetPosition::Position(position) => position.to_css(dest),
    }
  }
}

/// The CSS `offset-rotate` property: rotation applied as the element travels
/// along its `offset-path`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OffsetRotate {
  /// `auto [<angle>]`: face the direction of the path, plus an optional offset.
  Auto(Angle),
  /// `reverse [<angle>]`: face the reverse direction of the path, plus an optional offset.
  Reverse(Angle),
  /// `<angle>`: a fixed rotation that ignores the path direction.
  Fixed(Angle),
}

impl Default for OffsetRotate {
  fn default() -> Self {
    Self::Auto(Angle::zero())
  }
}

impl OffsetRotate {
  /// The rotation along a path whose tangent points `tangent_degrees`, summed in degrees as
  /// Blink's `ApplyMotionPathTransform` rotates by it, with `reverse` a further half turn.
  pub fn resolve(self, tangent_degrees: f32) -> Angle {
    match self {
      Self::Auto(angle) => Angle::new(tangent_degrees + *angle),
      Self::Reverse(angle) => Angle::new(tangent_degrees + (*angle + 180.0)),
      Self::Fixed(angle) => angle,
    }
  }
}

impl MakeComputed for OffsetRotate {}

impl Animatable for OffsetRotate {
  fn interpolate(
    &mut self,
    from: &Self,
    to: &Self,
    progress: f32,
    sizing: &SizingContext,
    current_color: AbsoluteColor,
  ) {
    *self = match (*from, *to) {
      (Self::Auto(from), Self::Auto(to)) => Self::Auto(Angle::interpolated(
        &from,
        &to,
        progress,
        sizing,
        current_color,
      )),
      (Self::Reverse(from), Self::Reverse(to)) => Self::Reverse(Angle::interpolated(
        &from,
        &to,
        progress,
        sizing,
        current_color,
      )),
      (Self::Fixed(from), Self::Fixed(to)) => Self::Fixed(Angle::interpolated(
        &from,
        &to,
        progress,
        sizing,
        current_color,
      )),
      _ => discrete(from, to, progress),
    };
  }
}

impl<'i> FromCss<'i> for OffsetRotate {
  fn from_css_in(input: &mut Parser<'i>, _mode: ParseMode) -> ParseResult<'i, Self> {
    if input
      .try_parse(|input| input.expect_ident_matching("auto"))
      .is_ok()
    {
      let angle = input.try_parse(Angle::from_css).unwrap_or(Angle::zero());
      return Ok(Self::Auto(angle));
    }

    if input
      .try_parse(|input| input.expect_ident_matching("reverse"))
      .is_ok()
    {
      let angle = input.try_parse(Angle::from_css).unwrap_or(Angle::zero());
      return Ok(Self::Reverse(angle));
    }

    let angle = Angle::from_css(input)?;

    if input
      .try_parse(|input| input.expect_ident_matching("auto"))
      .is_ok()
    {
      return Ok(Self::Auto(angle));
    }
    if input
      .try_parse(|input| input.expect_ident_matching("reverse"))
      .is_ok()
    {
      return Ok(Self::Reverse(angle));
    }

    Ok(Self::Fixed(angle))
  }

  const VALID_TOKENS: &'static [&'static str] = &["<angle>", "auto", "reverse"];
}

impl ToCss for OffsetRotate {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    match self {
      Self::Auto(angle) => {
        dest.write_str("auto")?;
        if *angle != Angle::zero() {
          dest.write_char(' ')?;
          angle.to_css(dest)?;
        }
        Ok(())
      }
      Self::Reverse(angle) => {
        dest.write_str("reverse")?;
        if *angle != Angle::zero() {
          dest.write_char(' ')?;
          angle.to_css(dest)?;
        }
        Ok(())
      }
      Self::Fixed(angle) => angle.to_css(dest),
    }
  }
}

/// The CSS `offset` shorthand.
#[derive(Debug, Clone, PartialEq)]
pub struct OffsetShorthand {
  /// `offset-position`
  pub position: OffsetPosition,
  /// `offset-path` (`None` = `none`).
  pub path: Option<OffsetPath>,
  /// `offset-distance`
  pub distance: Length,
  /// `offset-rotate`
  pub rotate: OffsetRotate,
  /// `offset-anchor`
  pub anchor: OffsetAnchor,
}

impl<'i> FromCss<'i> for OffsetShorthand {
  fn from_css_in(input: &mut Parser<'i>, mode: ParseMode) -> ParseResult<'i, Self> {
    let position = input
      .try_parse(|input| OffsetPosition::from_css_in(input, mode))
      .unwrap_or_default();

    let path = input
      .try_parse(<Option<OffsetPath>>::from_css)
      .ok()
      .flatten();

    let mut distance = None;
    let mut rotate = None;

    if path.is_some() {
      loop {
        if distance.is_none()
          && let Ok(value) = input.try_parse(|input| Length::from_css_in(input, mode))
        {
          distance = Some(value);
          continue;
        }

        if rotate.is_none()
          && let Ok(value) = input.try_parse(OffsetRotate::from_css)
        {
          rotate = Some(value);
          continue;
        }

        break;
      }
    }

    let anchor = if input.try_parse(|input| input.expect_delim('/')).is_ok() {
      OffsetAnchor::from_css_in(input, mode)?
    } else {
      OffsetAnchor::default()
    };

    Ok(OffsetShorthand {
      position,
      path,
      distance: distance.unwrap_or_default(),
      rotate: rotate.unwrap_or_default(),
      anchor,
    })
  }

  const VALID_TOKENS: &'static [&'static str] = OffsetPath::VALID_TOKENS;
}

/// An axis-aligned ellipse as a path.
fn ellipse_path(center: Point<f32>, radius: SpacePair<f32>) -> BezPath {
  Ellipse::new(
    (f64::from(center.x), f64::from(center.y)),
    (f64::from(radius.x), f64::from(radius.y)),
    0.0,
  )
  .to_path(ARCLEN_ACCURACY)
}

/// Converts an `offset-path` basic shape into a flattened path in the element's
/// box-local coordinate space. Mirrors the geometry used by clip-path masking.
fn basic_shape_to_bezpath(
  shape: &BasicShape,
  sizing: &SizingContext,
  size: Size<f32>,
) -> Option<BezPath> {
  let px = |length: &Length, full: f32| f64::from(length.to_px(sizing, full));

  match shape {
    BasicShape::Path(path_shape) => {
      // path() coords are CSS px; scale to device space like the to_px shapes.
      let mut path = BezPath::from_svg(&path_shape.path).ok()?;
      path.apply_affine(KurboAffine::scale(f64::from(sizing.to_device(1.0))));
      Some(path)
    }
    BasicShape::Polygon(polygon) => {
      let mut coordinates = polygon.coordinates.iter();
      let first = coordinates.next()?;
      let mut path = BezPath::new();
      path.move_to((px(&first.x, size.width), px(&first.y, size.height)));
      for coordinate in coordinates {
        path.line_to((
          px(&coordinate.x, size.width),
          px(&coordinate.y, size.height),
        ));
      }
      path.close_path();
      Some(path)
    }
    BasicShape::Circle(circle) => {
      let (center, radius) = circle.resolve(sizing, size);

      Some(ellipse_path(center, SpacePair::from_single(radius)))
    }
    BasicShape::Ellipse(ellipse) => {
      let (center, radius) = ellipse.resolve(sizing, size);

      Some(ellipse_path(center, radius))
    }
    BasicShape::Url(_) => None,
    BasicShape::Inset(inset) => {
      // ponytail: rounded-inset corners ignored for offset-path sampling.
      let [top, right, bottom, left] = &inset.inset.0;
      let rect = Rect::new(
        px(left, size.width),
        px(top, size.height),
        f64::from(size.width) - px(right, size.width),
        f64::from(size.height) - px(bottom, size.height),
      );
      Some(rect.to_path(ARCLEN_ACCURACY))
    }
  }
}

fn point_and_tangent(segment: PathSeg, t: f64) -> (Point<f32>, f32) {
  let point = segment.eval(t);
  let before = segment.eval((t - 1e-3).max(0.0));
  let after = segment.eval((t + 1e-3).min(1.0));
  let tangent = (after.y - before.y).atan2(after.x - before.x).to_degrees() as f32;

  (
    Point {
      x: point.x as f32,
      y: point.y as f32,
    },
    tangent,
  )
}

fn sample_bezpath(
  path: &BezPath,
  distance: Length,
  sizing: &SizingContext,
) -> Option<(Point<f32>, f32)> {
  let closed = path.elements().contains(&PathEl::ClosePath);
  let segments: Vec<PathSeg> = path.segments().collect();
  if segments.is_empty() {
    return None;
  }

  let lengths: Vec<f64> = segments
    .iter()
    .map(|segment| segment.arclen(arclen_accuracy(*segment, ARCLEN_ACCURACY, 0.0)))
    .collect();
  let total: f64 = lengths.iter().sum();
  if total <= 0.0 {
    return None;
  }

  // Blink's `ComputedStyle::CalculatePointAndTangentOnPath`: the distance resolves against the
  // `float` path length, without layout's clamp, and wraps or clamps to that same length.
  let length = total as f32;
  let distance = distance.to_px_unclamped(sizing, length);
  let mut remaining = f64::from(if closed {
    distance.rem_euclid(length)
  } else {
    distance.clamp(0.0, length)
  });

  for (segment, length) in segments.iter().zip(&lengths) {
    if *length <= 0.0 {
      continue;
    }
    if remaining <= *length {
      let t = segment.inv_arclen(remaining, arclen_accuracy(*segment, ARCLEN_ACCURACY, 0.0));
      return Some(point_and_tangent(*segment, t));
    }
    remaining -= *length;
  }

  segments
    .last()
    .map(|segment| point_and_tangent(*segment, 1.0))
}

/// The ray's 100% length, resolved against the box (Blink `CalculateRayPathLength`).
fn ray_length(start: Point<f32>, ray: &RayShape, size: Size<f32>) -> f32 {
  let perpendicular = |reduce: fn(f32, f32) -> f32| {
    reduce(
      reduce(start.x.abs(), (start.x - size.width).abs()),
      reduce(start.y.abs(), (start.y - size.height).abs()),
    )
  };
  let corner = |reduce: fn(f32, f32) -> f32| {
    let distance = |x: f32, y: f32| ((start.x - x).powi(2) + (start.y - y).powi(2)).sqrt();
    reduce(
      reduce(distance(0.0, 0.0), distance(size.width, 0.0)),
      reduce(
        distance(size.width, size.height),
        distance(0.0, size.height),
      ),
    )
  };

  match ray.size {
    RaySize::ClosestSide => perpendicular(f32::min),
    RaySize::FarthestSide => perpendicular(f32::max),
    RaySize::ClosestCorner => corner(f32::min),
    RaySize::FarthestCorner => corner(f32::max),
    RaySize::Sides => {
      if start.x < 0.0 || start.x > size.width || start.y < 0.0 || start.y > size.height {
        return 0.0;
      }
      let theta = ray.angle.to_radians();
      let (mut sin_t, mut cos_t) = (theta.sin(), theta.cos());
      let vertical = if cos_t >= 0.0 {
        start.y
      } else {
        size.height - start.y
      };
      let horizontal = if sin_t >= 0.0 {
        size.width - start.x
      } else {
        start.x
      };
      cos_t = cos_t.abs();
      sin_t = sin_t.abs();
      if vertical * sin_t > horizontal * cos_t {
        horizontal / sin_t
      } else {
        vertical / cos_t
      }
    }
  }
}

fn sample_ray(
  ray: &RayShape,
  distance: Length,
  offset_position: &OffsetPosition,
  sizing: &SizingContext,
  border_box: Size<f32>,
) -> (Point<f32>, f32) {
  let start = ray
    .position
    .as_ref()
    .map(|position| position.to_point(sizing, border_box))
    .or_else(|| offset_position.resolve(sizing, border_box))
    .unwrap_or_else(|| ShapePosition::default().to_point(sizing, border_box));

  let length = ray_length(start, ray, border_box);
  let traveled = distance.to_px(sizing, length);
  // 0deg points up; the direction (and tangent) is the angle minus a quarter turn.
  let tangent = *ray.angle - 90.0;
  let direction = tangent.to_radians();

  (
    Point {
      x: start.x + traveled * direction.cos(),
      y: start.y + traveled * direction.sin(),
    },
    tangent,
  )
}

impl OffsetPath {
  /// Samples the path at `distance`, returning the point (box-local px) and
  /// tangent direction (degrees).
  pub(crate) fn sample(
    &self,
    distance: Length,
    offset_position: &OffsetPosition,
    sizing: &SizingContext,
    border_box: Size<f32>,
  ) -> Option<(Point<f32>, f32)> {
    match self {
      OffsetPath::Ray(ray) => Some(sample_ray(
        ray,
        distance,
        offset_position,
        sizing,
        border_box,
      )),
      OffsetPath::Shape(shape) => sample_bezpath(
        &basic_shape_to_bezpath(shape, sizing, border_box)?,
        distance,
        sizing,
      ),
      OffsetPath::CoordBox(_) => {
        // Every coord box falls back to the available border box.
        let rect = Rect::new(
          0.0,
          0.0,
          f64::from(border_box.width),
          f64::from(border_box.height),
        );
        sample_bezpath(&rect.to_path(ARCLEN_ACCURACY), distance, sizing)
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::{style::FromCssStr, viewport::Viewport};

  fn test_sizing() -> SizingContext {
    SizingContext::builder()
      .viewport(Viewport::new((200, 200)))
      .build()
  }

  #[test]
  fn parses_keywords_and_angles() {
    assert_eq!(
      OffsetRotate::from_css_str("auto"),
      Ok(OffsetRotate::Auto(Angle::zero()))
    );
    assert_eq!(
      OffsetRotate::from_css_str("reverse"),
      Ok(OffsetRotate::Reverse(Angle::zero()))
    );
    assert_eq!(
      OffsetRotate::from_css_str("45deg"),
      Ok(OffsetRotate::Fixed(Angle::new(45.0)))
    );
    assert_eq!(
      OffsetRotate::from_css_str("auto 90deg"),
      Ok(OffsetRotate::Auto(Angle::new(90.0)))
    );
    assert_eq!(
      OffsetRotate::from_css_str("90deg auto"),
      Ok(OffsetRotate::Auto(Angle::new(90.0)))
    );
  }

  #[test]
  fn resolve_uses_tangent() {
    assert_eq!(
      OffsetRotate::Auto(Angle::new(400.0)).resolve(30.0),
      Angle::new(430.0)
    );
    assert_eq!(
      OffsetRotate::Reverse(Angle::new(10.0)).resolve(30.0),
      Angle::new(220.0)
    );
    assert_eq!(
      OffsetRotate::Fixed(Angle::new(400.0)).resolve(30.0),
      Angle::new(400.0)
    );
  }

  /// The point `distance` along `path` within a 200 px box.
  fn sample_at(path: &str, distance: Length) -> Point<f32> {
    let size = Size {
      width: 200.0,
      height: 200.0,
    };

    OffsetPath::from_css_str(path)
      .unwrap()
      .sample(distance, &OffsetPosition::Normal, &test_sizing(), size)
      .unwrap()
      .0
  }

  /// A path whose length overflowed kurbo's root search at a fixed accuracy, as a fuzzer found.
  #[test]
  fn samples_a_path_whose_coordinates_are_huge() {
    let point = sample_at(
      "path('M 80 489999999999999999990 C 360 60, 840 60, 1120 480')",
      Length::Percentage(50.0),
    );

    assert!(point.y.is_finite() && point.y > 1e19, "y = {}", point.y);
  }

  /// A percentage of a path longer than layout lengths reach resolves against its whole length.
  #[test]
  fn samples_the_middle_of_a_huge_line() {
    let point = sample_at(
      "path('M 0 0 L 100000000000000000000 0')",
      Length::Percentage(50.0),
    );

    assert!((point.x / 5e19 - 1.0).abs() < 1e-3, "x = {}", point.x);
  }

  /// A `calc()` with a percentage resolves against a huge path's whole length too.
  #[test]
  fn samples_a_calc_percentage_of_a_huge_line() {
    let point = sample_at(
      "path('M 0 0 L 100000000000000000000 0')",
      Length::from_css_str("calc(50% + 0px)").unwrap(),
    );

    assert!((point.x / 5e19 - 1.0).abs() < 1e-3, "x = {}", point.x);
  }

  /// A closed path wraps a full-length percentage back to its start, against the length it resolved
  /// the percentage from.
  #[test]
  fn wraps_a_full_closed_loop_to_its_start() {
    let point = sample_at("path('M 0 0 L 10000000001 0 Z')", Length::Percentage(100.0));

    assert!(point.x.abs() < 1.0, "x = {}", point.x);
  }

  /// A long segment still finds a point a pixel along it to within a pixel.
  #[test]
  fn samples_a_pixel_along_a_long_segment() {
    let point = sample_at(
      "path('M 0 0 C 100000000 0 100000000 0 100000000 0')",
      Length::Px(1.0),
    );

    assert!((point.x - 1.0).abs() < 0.5, "x = {}", point.x);
  }

  #[test]
  fn samples_horizontal_line_midpoint() {
    let path = OffsetPath::from_css_str("path('M 0 0 L 100 0')").unwrap();
    let size = Size {
      width: 200.0,
      height: 200.0,
    };

    let (point, tangent) = path
      .sample(
        Length::Percentage(50.0),
        &OffsetPosition::Normal,
        &test_sizing(),
        size,
      )
      .unwrap();

    assert!((point.x - 50.0).abs() < 0.5, "x = {}", point.x);
    assert!(point.y.abs() < 0.5, "y = {}", point.y);
    assert!(tangent.abs() < 1e-3, "tangent = {tangent}");
  }

  #[test]
  fn open_path_clamps_distance() {
    let path = OffsetPath::from_css_str("path('M 0 0 L 100 0')").unwrap();
    let size = Size {
      width: 200.0,
      height: 200.0,
    };

    let (point, _) = path
      .sample(
        Length::Percentage(150.0),
        &OffsetPosition::Normal,
        &test_sizing(),
        size,
      )
      .unwrap();
    assert!((point.x - 100.0).abs() < 0.5, "x = {}", point.x);
  }

  #[test]
  fn path_coordinates_scale_with_device_pixel_ratio() {
    let path = OffsetPath::from_css_str("path('M 0 0 L 100 0')").unwrap();
    let size = Size {
      width: 400.0,
      height: 400.0,
    };
    let sizing = SizingContext::builder()
      .viewport(Viewport::new((400, 400)).with_device_pixel_ratio(2.0))
      .build();

    let (point, _) = path
      .sample(
        Length::Percentage(50.0),
        &OffsetPosition::Normal,
        &sizing,
        size,
      )
      .unwrap();

    // The authored 100px line is CSS px; at dpr 2 its midpoint sits at 100 device px.
    assert!((point.x - 100.0).abs() < 0.5, "x = {}", point.x);
  }

  #[test]
  fn ray_points_up_at_zero_degrees() {
    let path = OffsetPath::from_css_str("ray(0deg)").unwrap();
    let size = Size {
      width: 200.0,
      height: 200.0,
    };

    // Start at center (100, 100); 0deg points up, so distance moves -y.
    let (point, _) = path
      .sample(
        Length::Px(50.0),
        &OffsetPosition::Normal,
        &test_sizing(),
        size,
      )
      .unwrap();

    assert!((point.x - 100.0).abs() < 0.5, "x = {}", point.x);
    assert!((point.y - 50.0).abs() < 0.5, "y = {}", point.y);
  }

  #[test]
  fn ray_at_position_overrides_start() {
    let path = OffsetPath::from_css_str("ray(90deg at 0% 0%)").unwrap();
    let size = Size {
      width: 200.0,
      height: 200.0,
    };

    // Start at (0,0); 90deg points right, so distance moves +x.
    let (point, _) = path
      .sample(
        Length::Px(30.0),
        &OffsetPosition::Normal,
        &test_sizing(),
        size,
      )
      .unwrap();

    assert!((point.x - 30.0).abs() < 0.5, "x = {}", point.x);
    assert!(point.y.abs() < 0.5, "y = {}", point.y);
  }
}
