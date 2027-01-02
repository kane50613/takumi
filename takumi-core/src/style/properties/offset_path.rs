use crate::style::InterpolationContext;
use std::{cell::RefCell, fmt, rc::Rc};

use cssparser::Parser;
use rustc_hash::FxHashMap;

use crate::{
  geometry::{PathCommand, Point, Rect, Size},
  path::{Path, PathMeasure},
  path_data::PathData,
  style::{
    Angle, BasicShape, ComputedValue, FromCss, Holds, Length, ParseResult, ShapePosition,
    SizingContext, ToCss, ValueParser, impl_css_enum, parse_nested_block,
  },
};

impl_css_enum! {
  /// `<ray-size>`: how the ray's 100% length is resolved against the reference box.
  #[derive(Debug, Clone, Copy, PartialEq, Default)]
  pub enum RaySize {
    /// Distance to the closest box side.
    #[default]
    ClosestSide => "closest-side",
    /// Distance to the closest box corner.
    ClosestCorner => "closest-corner",
    /// Distance to the farthest box side.
    FarthestSide => "farthest-side",
    /// Distance to the farthest box corner.
    FarthestCorner => "farthest-corner",
    /// Distance to the box side the ray points at.
    Sides => "sides",
  }
}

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

impl_css_enum! {
  /// `<coord-box>`: which box edge a bare coord-box offset-path traces.
  #[derive(Debug, Clone, Copy, PartialEq, Default)]
  pub enum CoordBox {
    /// `content-box`
    ContentBox => "content-box",
    /// `padding-box`
    PaddingBox => "padding-box",
    /// `border-box` (the offset-path initial coord-box).
    #[default]
    BorderBox => "border-box",
    /// `margin-box`
    MarginBox => "margin-box",
    /// `fill-box`
    FillBox => "fill-box",
    /// `stroke-box`
    StrokeBox => "stroke-box",
    /// `view-box`
    ViewBox => "view-box",
  }
}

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

impl ComputedValue for OffsetPath {
  const IS_DISCRETE: bool = false;

  fn make_computed(&mut self, sizing: &SizingContext) {
    if let OffsetPath::Shape(shape) = self {
      shape.make_computed(sizing);
    }
  }

  fn list_bytes(&self, held: &mut Holds) -> usize {
    match self {
      Self::Shape(shape) => shape.list_bytes(held),
      Self::Ray(ray) => ray.position.list_bytes(held),
      Self::CoordBox(_) => 0,
    }
  }

  fn between(from: &Self, to: &Self, at: &InterpolationContext<'_>) -> Self {
    match (from, to) {
      (Self::Shape(from), Self::Shape(to)) => Self::Shape(at.between(from, to)),
      _ => at.discrete(from, to),
    }
  }
}

impl<'i> FromCss<'i> for OffsetPath {
  fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    if let Ok(ray) = input.try_parse(parse_ray) {
      return Ok(OffsetPath::Ray(ray));
    }
    if let Ok(shape) = input.try_value(BasicShape::from_css_in) {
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

crate::style::impl_css_enum! {
  /// CSS `offset-anchor`: the box point that is placed on the path.
  #[derive(Debug, Clone, PartialEq, Default)]
  pub enum OffsetAnchor {
    /// `auto`: use `transform-origin`.
    #[default]
    Auto => "auto",
    ;
    /// A fixed `<position>` within the box.
    Position(ShapePosition) => &["<length>"],
  }
}

impl OffsetAnchor {
  /// The explicit anchor point, or `None` when it defaults to transform-origin.
  pub fn resolve(&self, zoom: f32, width: f32, height: f32) -> Option<(f32, f32)> {
    match self {
      OffsetAnchor::Auto => None,
      OffsetAnchor::Position(position) => {
        let point = position.to_point(zoom, Size { width, height });
        Some((point.x, point.y))
      }
    }
  }
}

crate::style::impl_css_enum! {
  /// CSS `offset-position`: the path's starting position for `ray()`/shapes.
  #[derive(Debug, Clone, PartialEq, Default)]
  pub enum OffsetPosition {
    /// `normal`: behaves as `at center` for the path's start.
    #[default]
    Normal => "normal",
    /// `auto`: use the element's static position (approximated as `normal`).
    Auto => "auto",
    ;
    /// A fixed `<position>`.
    Position(ShapePosition) => &["<length>"],
  }
}

impl OffsetPosition {
  fn resolve(&self, zoom: f32, border_box: Size<f32>) -> Option<Point<f32>> {
    match self {
      OffsetPosition::Position(position) => Some(position.to_point(zoom, border_box)),
      _ => None,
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

impl ComputedValue for OffsetRotate {
  const IS_DISCRETE: bool = false;

  fn between(from: &Self, to: &Self, at: &InterpolationContext<'_>) -> Self {
    match (*from, *to) {
      (Self::Auto(from), Self::Auto(to)) => Self::Auto(at.between(&from, &to)),
      (Self::Reverse(from), Self::Reverse(to)) => Self::Reverse(at.between(&from, &to)),
      (Self::Fixed(from), Self::Fixed(to)) => Self::Fixed(at.between(&from, &to)),
      _ => at.discrete(from, to),
    }
  }
}

impl<'i> FromCss<'i> for OffsetRotate {
  fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    let parse_dir = |input: &mut Parser<'i>| -> Option<fn(Angle) -> Self> {
      input
        .try_parse(|input| {
          let ident = input.expect_ident().map_err(|_| ())?;
          if ident.eq_ignore_ascii_case("auto") {
            Ok(Self::Auto as fn(Angle) -> Self)
          } else if ident.eq_ignore_ascii_case("reverse") {
            Ok(Self::Reverse as fn(Angle) -> Self)
          } else {
            Err(())
          }
        })
        .ok()
    };

    if let Some(ctor) = parse_dir(input) {
      return Ok(ctor(
        input.try_parse(Angle::from_css).unwrap_or(Angle::zero()),
      ));
    }

    let angle = Angle::from_css(input)?;
    Ok(parse_dir(input).map_or(Self::Fixed(angle), |ctor| ctor(angle)))
  }

  const VALID_TOKENS: &'static [&'static str] = &["<angle>", "auto", "reverse"];
}

impl ToCss for OffsetRotate {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    let (keyword, angle) = match self {
      Self::Auto(angle) => ("auto", angle),
      Self::Reverse(angle) => ("reverse", angle),
      Self::Fixed(angle) => return angle.to_css(dest),
    };
    dest.write_str(keyword)?;
    if *angle != Angle::zero() {
      dest.write_char(' ')?;
      angle.to_css(dest)?;
    }
    Ok(())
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
  fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    let position = input
      .try_value(OffsetPosition::from_css_in)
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
          && let Ok(value) = input.try_value(Length::from_css_in)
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
      OffsetAnchor::from_css_in(input)?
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

/// The `path()` values the boxes of a render move along, each parsed and measured once.
#[derive(Default)]
pub(crate) struct MotionPaths(RefCell<FxHashMap<Box<str>, Option<Rc<MotionPath>>>>);

impl MotionPaths {
  /// The path `data` spells, none when it draws nothing.
  fn measured(&self, data: &str) -> Option<Rc<MotionPath>> {
    if let Some(path) = self.0.borrow().get(data) {
      return path.clone();
    }

    let path =
      PathCommand::build_path(&PathData::parse(data).0).map(|path| Rc::new(MotionPath::new(&path)));

    self.0.borrow_mut().insert(data.into(), path.clone());
    path
  }
}

/// A path measured to sample points along it.
struct MotionPath {
  measure: PathMeasure,
  closed: bool,
}

impl MotionPath {
  fn new(path: &Path) -> Self {
    Self {
      measure: PathMeasure::new(path),
      closed: path.is_last_contour_closed(),
    }
  }

  /// Blink's `ComputedStyle::CalculatePointAndTangentOnPath`: the point `distance` along the path
  /// and the direction there, wrapping around a closed path and clamped to an open one. `scale`
  /// takes the path into the box.
  fn sample(&self, scale: f32, distance: &Length, zoom: f32) -> (Point<f32>, f32) {
    let length = self.measure.length();
    let distance = distance.used_px_unclamped(zoom, length * scale) / scale;
    let distance = if self.closed && length > 0.0 {
      distance.rem_euclid(length)
    } else {
      distance.clamp(0.0, length)
    };
    let (point, tangent) = self.measure.point_and_tangent_at_length(distance);

    (point.scale(scale), tangent)
  }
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
  distance: &Length,
  offset_position: &OffsetPosition,
  zoom: f32,
  border_box: Size<f32>,
) -> (Point<f32>, f32) {
  let start = ray
    .position
    .as_ref()
    .map(|position| position.to_point(zoom, border_box))
    .or_else(|| offset_position.resolve(zoom, border_box))
    .unwrap_or_else(|| ShapePosition::default().to_point(zoom, border_box));

  let length = ray_length(start, ray, border_box);
  let traveled = distance.used_px(zoom, length);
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
    distance: &Length,
    offset_position: &OffsetPosition,
    zoom: f32,
    border_box: Size<f32>,
    paths: &MotionPaths,
  ) -> Option<(Point<f32>, f32)> {
    match self {
      OffsetPath::Ray(ray) => Some(sample_ray(ray, distance, offset_position, zoom, border_box)),
      OffsetPath::Shape(BasicShape::Path(shape)) => {
        Some(paths.measured(&shape.path)?.sample(zoom, distance, zoom))
      }
      OffsetPath::Shape(shape) => {
        let path = PathCommand::build_path(&shape.path_commands(zoom, border_box))?;

        Some(MotionPath::new(&path).sample(1.0, distance, zoom))
      }
      // Every coord box falls back to the available border box.
      OffsetPath::CoordBox(_) => {
        let path = Path::from_rect(Rect::from_xywh(
          0.0,
          0.0,
          border_box.width,
          border_box.height,
        )?);

        Some(MotionPath::new(&path).sample(1.0, distance, zoom))
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::{style::FromCssStr, viewport::Viewport};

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
      .sample(
        &distance,
        &OffsetPosition::Normal,
        1.0,
        size,
        &MotionPaths::default(),
      )
      .unwrap()
      .0
  }

  /// A path whose coordinates are huge, as a fuzzer found.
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
    let mut distance = Length::from_css_str("calc(50% + 0px)").unwrap();

    distance.make_computed(
      &SizingContext::builder()
        .viewport(Viewport::new((200, 200)))
        .build(),
    );

    let point = sample_at("path('M 0 0 L 100000000000000000000 0')", distance);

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
        &Length::Percentage(50.0),
        &OffsetPosition::Normal,
        1.0,
        size,
        &MotionPaths::default(),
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
        &Length::Percentage(150.0),
        &OffsetPosition::Normal,
        1.0,
        size,
        &MotionPaths::default(),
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

    let (point, _) = path
      .sample(
        &Length::Percentage(50.0),
        &OffsetPosition::Normal,
        2.0,
        size,
        &MotionPaths::default(),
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
        &Length::Px(50.0),
        &OffsetPosition::Normal,
        1.0,
        size,
        &MotionPaths::default(),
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
        &Length::Px(30.0),
        &OffsetPosition::Normal,
        1.0,
        size,
        &MotionPaths::default(),
      )
      .unwrap();

    assert!((point.x - 30.0).abs() < 0.5, "x = {}", point.x);
    assert!(point.y.abs() < 0.5, "y = {}", point.y);
  }

  /// Boxes that name the same path measure it once.
  #[test]
  fn boxes_on_one_path_share_its_measure() {
    let paths = MotionPaths::default();
    let first = paths.measured("M0 0L10 0").unwrap();

    assert!(Rc::ptr_eq(&first, &paths.measured("M0 0L10 0").unwrap()));
    assert!(!Rc::ptr_eq(&first, &paths.measured("M0 0L20 0").unwrap()));
    assert!(paths.measured("").is_none());
  }
}
