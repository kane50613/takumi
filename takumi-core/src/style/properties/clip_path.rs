use std::fmt;

use cssparser::{Parser, Token, match_ignore_ascii_case, serialize_string};

#[cfg(feature = "animation")]
use crate::style::ListInterpolationStrategy;
use crate::{
  geometry::{Point, Size},
  path_data::PathData,
  style::{
    ComputedValue, FromCss, Holds, InterpolationContext, Length, NonNegative, ParseResult,
    PositionValue, Sides, SizingContext, SpacePair, SvgResource, ToCss, ValueError, ValueParser,
    discrete, impl_computed_fields, impl_css_enum, unexpected_token,
  },
};

impl_css_enum! {
  /// A `<fill-rule>`.
  #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
  pub enum FillRule {
    /// The default rule - counts the number of times a ray from the point crosses the shape's edges
    #[default]
    NonZero => "nonzero",
    /// Counts the total number of crossings - if even, the point is outside
    EvenOdd => "evenodd",
  }
}

impl_css_enum! {
  /// Represents radius values for circle() and ellipse() functions.
  #[derive(Debug, Clone, PartialEq, Default)]
  pub enum ShapeRadius {
    /// Uses the length from the center to the closest side of the reference box
    #[default]
    ClosestSide => "closest-side",
    /// Uses the length from the center to the farthest side of the reference box
    FarthestSide => "farthest-side",
    ;
    /// A specific length value
    Length(Length) => &["<length>"], Length::from_css_non_negative,
  }
  discrete
}

/// Represents a position for circle() and ellipse() functions.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ShapePosition(pub SpacePair<Length>);

impl_computed_fields!(ShapePosition => 0);

impl ShapePosition {
  /// Resolves the position to a point within `size`.
  pub(crate) fn to_point(&self, zoom: f32, size: Size<f32>) -> Point<f32> {
    Point {
      x: self.0.x.used_px(zoom, size.width),
      y: self.0.y.used_px(zoom, size.height),
    }
  }
}

impl Default for ShapePosition {
  fn default() -> Self {
    Self(SpacePair::from_single(Length::Percentage(50.0)))
  }
}

/// An `inset()` shape.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct InsetShape {
  /// Sides of the inset.
  pub inset: Sides<Length>,
  /// Optional border radius for rounded corners
  pub border_radius: Option<Sides<Length>>,
}

#[cfg(not(feature = "animation"))]
impl_computed_fields!(InsetShape => inset, border_radius);

#[cfg(feature = "animation")]
impl ComputedValue for InsetShape {
  const IS_DISCRETE: bool = false;

  fn make_computed(&mut self, sizing: &SizingContext) {
    self.inset.make_computed(sizing);
    self.border_radius.make_computed(sizing);
  }

  fn list_bytes(&self, held: &mut Holds) -> usize {
    self.inset.list_bytes(held) + self.border_radius.list_bytes(held)
  }

  fn between(from: &Self, to: &Self, at: &InterpolationContext<'_>) -> Self {
    let zero = Sides::zero();
    let mut border_radius = at.optional(&from.border_radius, &to.border_radius, &zero, &zero);
    if let Some(radius) = border_radius.as_mut() {
      radius.clamp_interpolated();
    }
    Self {
      inset: at.between(&from.inset, &to.inset),
      border_radius,
    }
  }
}

/// Represents a circle() shape.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct CircleShape {
  /// The radius
  pub radius: ShapeRadius,
  /// The center position of the circle
  pub position: ShapePosition,
}

impl_computed_fields!(CircleShape => radius, position);

/// Represents an ellipse() shape.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct EllipseShape {
  /// The horizontal radius
  pub radius_x: ShapeRadius,
  /// The vertical radius
  pub radius_y: ShapeRadius,
  /// The center position of the ellipse
  pub position: ShapePosition,
}

impl_computed_fields!(EllipseShape => radius_x, radius_y, position);

/// Represents a single coordinate pair in a polygon.
type PolygonCoordinate = SpacePair<Length>;

/// Represents a polygon() shape.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct PolygonShape {
  /// The fill rule to use
  pub fill_rule: Option<FillRule>,
  /// List of coordinate pairs defining the polygon vertices
  pub coordinates: Box<[PolygonCoordinate]>,
}

impl_computed_fields!(PolygonShape => coordinates);

/// Represents a path() shape using an SVG path string.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct PathShape {
  /// The fill rule to use
  pub fill_rule: Option<FillRule>,
  /// SVG path data string
  pub path: Box<str>,
}

/// The CSS 2.1 `clip` property (`auto` or `rect(top, right, bottom, left)`).
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub enum Clip {
  /// No clipping region.
  #[default]
  Auto,
  /// Clips an absolutely positioned box to `[top, right, bottom, left]` offsets from the border box.
  Rect([Length; 4]),
}

impl ToCss for Clip {
  fn to_css<W: std::fmt::Write>(&self, dest: &mut W) -> std::fmt::Result {
    match self {
      Self::Auto => dest.write_str("auto"),
      Self::Rect(sides) => {
        dest.write_str("rect(")?;
        for (index, side) in sides.iter().enumerate() {
          if index > 0 {
            dest.write_str(", ")?;
          }
          side.to_css(dest)?;
        }
        dest.write_str(")")
      }
    }
  }
}

impl ComputedValue for Clip {
  fn make_computed(&mut self, sizing: &SizingContext) {
    if let Self::Rect(sides) = self {
      for side in sides {
        side.make_computed(sizing);
      }
    }
  }

  fn list_bytes(&self, held: &mut Holds) -> usize {
    match self {
      Self::Auto => 0,
      Self::Rect(sides) => sides.iter().map(|side| side.list_bytes(held)).sum(),
    }
  }

  const IS_DISCRETE: bool = false;

  fn between(from: &Self, to: &Self, at: &InterpolationContext<'_>) -> Self {
    let (Self::Rect(from_sides), Self::Rect(to_sides)) = (from, to) else {
      return discrete(from, to, at.progress);
    };

    if from_sides
      .iter()
      .zip(to_sides)
      .any(|(a, b)| (*a == Length::Auto) != (*b == Length::Auto))
    {
      return discrete(from, to, at.progress);
    }

    Self::Rect(std::array::from_fn(|index| {
      Length::between(&from_sides[index], &to_sides[index], at)
    }))
  }
}

impl<'i> FromCss<'i> for Clip {
  fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    if input
      .try_parse(|input| input.expect_ident_matching("auto"))
      .is_ok()
    {
      return Ok(Self::Auto);
    }

    let token = input.next()?;
    let Token::Function(name) = token else {
      return Err(unexpected_token!(token));
    };
    if !name.eq_ignore_ascii_case("rect") {
      return Err(unexpected_token!(token));
    }

    input.nested(|input| {
      let mut sides = [Length::Auto, Length::Auto, Length::Auto, Length::Auto];
      let mut commas = false;

      for (index, side) in sides.iter_mut().enumerate() {
        if index == 1 {
          commas = input.try_parse(Parser::expect_comma).is_ok();
        } else if index > 1 && commas {
          input.expect_comma()?;
        }

        *side = if input
          .try_parse(|input| input.expect_ident_matching("auto"))
          .is_ok()
        {
          Length::Auto
        } else {
          Length::parse_fixed(input)?
        };
      }

      Ok(Self::Rect(sides))
    })
  }

  const VALID_TOKENS: &'static [&'static str] = &["auto", "rect()"];
}

crate::style::css_functions! {
  /// Represents a basic shape function for clip-path.
  #[derive(Debug, Clone, PartialEq)]
  #[non_exhaustive]
  pub enum BasicShape {
    /// inset() function
    Inset(Box<InsetShape>) => "inset", parse_inset, @cfg(feature = "animation") |_| None;
    /// circle() function
    Circle(Box<CircleShape>) => "circle", parse_circle;
    /// ellipse() function
    Ellipse(Box<EllipseShape>) => "ellipse", parse_ellipse;
    /// polygon() function
    Polygon(PolygonShape) => "polygon", parse_polygon;
    /// path() function
    Path(PathShape) => "path", parse_path;
    ;
    url => |url| Ok(Self::Url(SvgResource::new(url))), |token| unexpected_token!(token);
    /// An SVG resource reference.
    Url(SvgResource),
  }
}

impl BasicShape {
  /// The shape's fill rule, if it has one.
  pub fn fill_rule(&self) -> Option<FillRule> {
    match self {
      BasicShape::Polygon(shape) => shape.fill_rule,
      BasicShape::Path(shape) => shape.fill_rule,
      _ => None,
    }
  }
}

impl ShapePosition {
  /// Parses an optional `at <position>` clause, defaulting to the center.
  fn parse_at<'i>(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    if input
      .try_parse(|input| input.expect_ident_matching("at"))
      .is_ok()
    {
      return Self::from_css_in(input);
    }

    Ok(Self::default())
  }
}

impl FillRule {
  /// Parses an optional leading `<fill-rule>,` of `polygon()` and `path()`.
  fn parse_prefix<'i>(input: &mut Parser<'i>) -> ParseResult<'i, Option<Self>> {
    let fill_rule = input.try_parse(Self::from_css).ok();

    if fill_rule.is_some() {
      input.expect_comma()?;
    }

    Ok(fill_rule)
  }
}

impl<'i> FromCss<'i> for ShapePosition {
  /// A `<position>`, as Blink's `ConsumeBasicShapeCircle` and `ConsumeBasicShapeEllipse` read it
  /// with `ConsumePosition`.
  /// <https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/css/properties/css_parsing_utils.cc>
  fn from_css_in(parser: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    let SpacePair { x, y } = PositionValue::from_css_in(parser)?.0;

    Ok(ShapePosition(SpacePair::from_pair(x.into(), y.into())))
  }

  const VALID_TOKENS: &'static [&'static str] = PositionValue::VALID_TOKENS;
}

impl_computed_fields!(to_css ShapePosition);

fn parse_inset<'i>(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Box<InsetShape>> {
  let inset = Sides::from_css_in(input)?;
  let border_radius = if input
    .try_parse(|input| input.expect_ident_matching("round"))
    .is_ok()
  {
    Some(
      Sides::<Length>::from_css_in(input)?
        .non_negative()
        .ok_or_else(|| ValueError::invalid("a negative radius is invalid"))?,
    )
  } else {
    None
  };

  Ok(Box::new(InsetShape {
    inset,
    border_radius,
  }))
}

impl ToCss for InsetShape {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    self.inset.to_css(dest)?;
    if let Some(radius) = &self.border_radius {
      dest.write_str(" round ")?;
      radius.to_css(dest)?;
    }
    Ok(())
  }
}

fn parse_circle<'i>(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Box<CircleShape>> {
  let radius = input
    .try_value(ShapeRadius::from_css_in)
    .unwrap_or_default();

  let position = ShapePosition::parse_at(input)?;

  Ok(Box::new(CircleShape { radius, position }))
}

impl ToCss for CircleShape {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    let mut has_radius = false;
    if self.radius != ShapeRadius::ClosestSide {
      self.radius.to_css(dest)?;
      has_radius = true;
    }
    if self.position != ShapePosition::default() {
      if has_radius {
        dest.write_char(' ')?;
      }
      dest.write_str("at ")?;
      self.position.to_css(dest)?;
    }
    Ok(())
  }
}

fn parse_ellipse<'i>(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Box<EllipseShape>> {
  let radius_x = ShapeRadius::from_css_in(input)?;
  let radius_y = input
    .try_value(ShapeRadius::from_css_in)
    .unwrap_or_default();

  let position = ShapePosition::parse_at(input)?;

  Ok(Box::new(EllipseShape {
    radius_x,
    radius_y,
    position,
  }))
}

impl ToCss for EllipseShape {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    self.radius_x.to_css(dest)?;
    dest.write_char(' ')?;
    self.radius_y.to_css(dest)?;
    if self.position != ShapePosition::default() {
      dest.write_str(" at ")?;
      self.position.to_css(dest)?;
    }
    Ok(())
  }
}

fn parse_polygon<'i>(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, PolygonShape> {
  let fill_rule = FillRule::parse_prefix(input)?;

  Ok(PolygonShape {
    fill_rule,
    coordinates: input
      .comma_separated(|input| {
        Ok(PolygonCoordinate::from_pair(
          Length::from_css_in(input)?,
          Length::from_css_in(input)?,
        ))
      })?
      .into_boxed_slice(),
  })
}

impl ToCss for PolygonShape {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    if let Some(rule) = self.fill_rule {
      rule.to_css(dest)?;
      dest.write_str(", ")?;
    }
    self.coordinates.to_css(dest)?;
    Ok(())
  }
}

fn parse_path<'i>(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, PathShape> {
  let fill_rule = FillRule::parse_prefix(input)?;

  let path: Box<str> = input.expect_string()?.as_ref().into();

  if !PathData::parse(&path).1 {
    return Err(ValueError::invalid("expected complete path data"));
  }

  Ok(PathShape { fill_rule, path })
}

impl ToCss for PathShape {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    if let Some(rule) = self.fill_rule {
      rule.to_css(dest)?;
      dest.write_str(", ")?;
    }
    serialize_string(&self.path, dest)?;
    Ok(())
  }
}

impl ComputedValue for PathShape {
  fn list_bytes(&self, _: &mut Holds) -> usize {
    self.path.len()
  }
}

#[cfg(test)]
mod tests {
  use std::assert_matches;

  use Length::*;

  use super::*;
  use crate::style::FromCssStr;
  #[cfg(feature = "animation")]
  use crate::{
    style::{AbsoluteColor, SizingContext},
    viewport::Viewport,
  };

  #[test]
  fn test_parse_inset_simple() {
    assert_eq!(
      BasicShape::from_css_str("inset(10px)"),
      Ok(BasicShape::Inset(Box::new(InsetShape {
        inset: Sides([const { Px(10.0) }; 4]),
        border_radius: None,
      })))
    );
  }

  #[test]
  fn test_parse_inset_with_border_radius() {
    assert_eq!(
      BasicShape::from_css_str("inset(10px round 5px)"),
      Ok(BasicShape::Inset(Box::new(InsetShape {
        inset: Sides::from(Px(10.0)),
        border_radius: Some(Sides::from(Px(5.0))),
      })))
    );
  }

  #[test]
  fn test_parse_inset_with_complex_border_radius() {
    assert_eq!(
      BasicShape::from_css_str("inset(10px 20px 30px 40px round 5px 10px 15px 20px)"),
      Ok(BasicShape::Inset(Box::new(InsetShape {
        inset: Sides([Px(10.0), Px(20.0), Px(30.0), Px(40.0)]),
        border_radius: Some(Sides([Px(5.0), Px(10.0), Px(15.0), Px(20.0)])),
      })))
    );
  }

  #[test]
  fn test_parse_circle_simple() {
    assert_eq!(
      BasicShape::from_css_str("circle(50px)"),
      Ok(BasicShape::Circle(Box::new(CircleShape {
        radius: ShapeRadius::Length(Px(50.0)),
        position: ShapePosition::default(),
      })))
    );
  }

  #[test]
  fn test_parse_circle_with_position() {
    assert_eq!(
      BasicShape::from_css_str("circle(50px at 25% 75%)"),
      Ok(BasicShape::Circle(Box::new(CircleShape {
        radius: ShapeRadius::Length(Px(50.0)),
        position: ShapePosition(SpacePair {
          x: Length::Percentage(25.0),
          y: Length::Percentage(75.0),
        }),
      })))
    );
  }

  #[test]
  fn test_parse_circle_default_radius() {
    assert_eq!(
      BasicShape::from_css_str("circle(at 25% 75%)"),
      Ok(BasicShape::Circle(Box::new(CircleShape {
        radius: ShapeRadius::ClosestSide,
        position: ShapePosition(SpacePair {
          x: Length::Percentage(25.0),
          y: Length::Percentage(75.0),
        }),
      })))
    );
  }

  #[test]
  fn test_parse_ellipse_simple() {
    assert_eq!(
      BasicShape::from_css_str("ellipse(50px 30px)"),
      Ok(BasicShape::Ellipse(Box::new(EllipseShape {
        radius_x: ShapeRadius::Length(Px(50.0)),
        radius_y: ShapeRadius::Length(Px(30.0)),
        position: ShapePosition::default(),
      })))
    );
  }

  #[test]
  fn test_parse_ellipse_with_position() {
    assert_eq!(
      BasicShape::from_css_str("ellipse(50px 30px at 25% 75%)"),
      Ok(BasicShape::Ellipse(Box::new(EllipseShape {
        radius_x: ShapeRadius::Length(Px(50.0)),
        radius_y: ShapeRadius::Length(Px(30.0)),
        position: ShapePosition(SpacePair {
          x: Length::Percentage(25.0),
          y: Length::Percentage(75.0),
        }),
      })))
    );
  }

  #[test]
  fn test_parse_polygon_triangle() {
    assert_matches!(
      BasicShape::from_css_str("polygon(50% 0%, 0% 100%, 100% 100%)"),
      Ok(BasicShape::Polygon(PolygonShape {
        fill_rule: None,
        coordinates: coords,
      })) if coords.len() == 3 &&
            coords[0] == SpacePair { x: Length::Percentage(50.0), y: Length::Percentage(0.0) } &&
            coords[1] == SpacePair { x: Length::Percentage(0.0), y: Length::Percentage(100.0) } &&
            coords[2] == SpacePair { x: Length::Percentage(100.0), y: Length::Percentage(100.0) }
    );
  }

  #[test]
  fn test_parse_polygon_with_fill_rule() {
    assert_matches!(
      BasicShape::from_css_str("polygon(evenodd, 50% 0%, 0% 100%, 100% 100%)"),
      Ok(BasicShape::Polygon(PolygonShape {
        fill_rule: Some(FillRule::EvenOdd),
        coordinates: coords,
      })) if coords.len() == 3
    );
  }

  #[test]
  fn test_parse_path() {
    assert_eq!(
      BasicShape::from_css_str("path('M 10 10 L 90 90')"),
      Ok(BasicShape::Path(PathShape {
        fill_rule: None,
        path: "M 10 10 L 90 90".into(),
      }))
    );
  }

  #[test]
  fn test_parse_url_reference() {
    assert_eq!(
      BasicShape::from_css_str("url(#clip)"),
      Ok(BasicShape::Url(SvgResource::new("#clip")))
    );
    assert_eq!(
      BasicShape::from_css_str("url('#clip')").map(|shape| shape.to_css_string()),
      Ok("url(\"#clip\")".to_owned())
    );
  }

  #[test]
  fn an_incomplete_path_is_invalid() {
    assert!(BasicShape::from_css_str("path('M 0 0 X')").is_err());
    assert!(BasicShape::from_css_str("path('L 10 10')").is_err());
  }

  #[test]
  fn test_parse_path_with_fill_rule() {
    assert_eq!(
      BasicShape::from_css_str("path(evenodd, 'M 10 10 L 90 90')"),
      Ok(BasicShape::Path(PathShape {
        fill_rule: Some(FillRule::EvenOdd),
        path: "M 10 10 L 90 90".into(),
      }))
    );
  }

  #[test]
  fn test_parse_circle_percentage_radius() {
    assert_eq!(
      BasicShape::from_css_str("circle(50%)"),
      Ok(BasicShape::Circle(Box::new(CircleShape {
        radius: ShapeRadius::Length(Length::Percentage(50.0)),
        position: ShapePosition::default(),
      })))
    );
  }

  #[test]
  fn test_parse_circle_closest_side() {
    assert_eq!(
      BasicShape::from_css_str("circle(closest-side)"),
      Ok(BasicShape::Circle(Box::new(CircleShape {
        radius: ShapeRadius::ClosestSide,
        position: ShapePosition::default(),
      })))
    );
  }

  #[test]
  fn test_ellipse_with_equal_radii_stays_an_ellipse() {
    let shape = BasicShape::from_css_str("ellipse(50% 50%)").unwrap();

    assert!(matches!(shape, BasicShape::Ellipse(_)));
    assert_eq!(shape.to_css_string(), "ellipse(50% 50%)");
    assert_eq!(
      BasicShape::from_css_str("circle(50%)")
        .unwrap()
        .to_css_string(),
      "circle(50%)"
    );
  }

  #[test]
  fn test_parse_circle_farthest_side() {
    assert_eq!(
      BasicShape::from_css_str("circle(farthest-side)"),
      Ok(BasicShape::Circle(Box::new(CircleShape {
        radius: ShapeRadius::FarthestSide,
        position: ShapePosition::default(),
      })))
    );
  }

  #[test]
  fn circle_and_ellipse_positions_take_keywords() {
    for (keywords, lengths) in [
      ("circle(40px at center)", "circle(40px at 50% 50%)"),
      ("circle(at left top)", "circle(at 0% 0%)"),
      ("circle(at top left)", "circle(at 0% 0%)"),
      ("circle(at bottom)", "circle(at 50% 100%)"),
      ("ellipse(4px 5px at right)", "ellipse(4px 5px at 100% 50%)"),
      (
        "ellipse(4px 5px at left 2px bottom 25%)",
        "ellipse(4px 5px at 2px 75%)",
      ),
    ] {
      assert_eq!(
        BasicShape::from_css_str(keywords),
        BasicShape::from_css_str(lengths),
        "{keywords}"
      );
      assert!(BasicShape::from_css_str(keywords).is_ok(), "{keywords}");
    }
    for css in ["circle(at left right)", "circle(at top 10px)"] {
      assert!(BasicShape::from_css_str(css).is_err(), "{css}");
    }
  }

  #[test]
  fn clip_parses_auto_and_rect_syntax() {
    assert_eq!(Clip::from_css_str("auto"), Ok(Clip::Auto));
    assert_eq!(
      Clip::from_css_str("rect(0, 0, 0, 0)"),
      Ok(Clip::Rect([
        Length::zero(),
        Length::zero(),
        Length::zero(),
        Length::zero()
      ]))
    );
    assert_eq!(
      Clip::from_css_str("rect(1px auto 2px 3px)"),
      Ok(Clip::Rect([
        Length::Px(1.0),
        Length::Auto,
        Length::Px(2.0),
        Length::Px(3.0),
      ]))
    );
    // Reject mixed separators and percentages.
    assert!(Clip::from_css_str("rect(0, 0 0 0)").is_err());
    assert!(Clip::from_css_str("rect(0, 10%, 0, 0)").is_err());
    assert!(Clip::from_css_str("rect(0, 0, 0)").is_err());
  }

  #[test]
  fn clip_interpolates_matching_auto_sides_and_falls_back_to_discrete() {
    use crate::style::Color;

    let sizing = SizingContext::for_media(crate::viewport::Viewport::new((100, 100)));
    let interp = |from: &Clip, to: &Clip, progress: f32| {
      Clip::interpolated(from, to, progress, &sizing, Color::black().into())
    };

    let from = Clip::from_css_str("rect(0, 40px, 40px, 0)").unwrap();
    let to = Clip::from_css_str("rect(0, 80px, 40px, 0)").unwrap();
    assert_eq!(
      interp(&from, &to, 0.25),
      Clip::from_css_str("rect(0, 50px, 40px, 0)").unwrap()
    );

    let from_auto = Clip::from_css_str("rect(auto, 40px, 40px, 0)").unwrap();
    let to_auto = Clip::from_css_str("rect(auto, 80px, 40px, 0)").unwrap();
    assert_eq!(
      interp(&from_auto, &to_auto, 0.25),
      Clip::from_css_str("rect(auto, 50px, 40px, 0)").unwrap()
    );

    // Mismatched `auto` sides and `auto` vs `rect(...)` step discretely at 50%.
    assert_eq!(interp(&from_auto, &to, 0.25), from_auto);
    assert_eq!(interp(&from_auto, &to, 0.5), to);
    assert_eq!(interp(&Clip::Auto, &from, 0.25), Clip::Auto);
    assert_eq!(interp(&Clip::Auto, &from, 0.5), from);
  }

  #[cfg(feature = "animation")]
  #[test]
  fn inset_interpolates_sides_and_border_radius() {
    let sizing = SizingContext::for_media(Viewport::new((100, 100)));
    let from = BasicShape::from_css_str("inset(0% 0% 0% 100%)").unwrap();
    let to = BasicShape::from_css_str("inset(0% 0% 0% 0% round 20px)").unwrap();
    let mid = BasicShape::interpolated(&from, &to, 0.5, &sizing, AbsoluteColor::BLACK);
    assert_eq!(
      mid.to_css_string(),
      "inset(0% 0% 0% 50% round 10px 10px 10px 10px)"
    );

    let overshoot = BasicShape::interpolated(&from, &to, -0.5, &sizing, AbsoluteColor::BLACK);
    assert_eq!(
      overshoot.to_css_string(),
      "inset(0% 0% 0% 150% round 0px 0px 0px 0px)"
    );
  }
}
