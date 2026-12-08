use std::{f32::consts::SQRT_2, fmt};

use cssparser::{Parser, Token, match_ignore_ascii_case};
use smallvec::SmallVec;
use typed_builder::TypedBuilder;

use super::gradient_utils::{
  parse_gradient_function, parse_gradient_stops, push_center_clause, write_gradient_css,
};
use crate::style::{
  AbsoluteColor, ColorInterpolationMethod, FromCss, GradientStop, Length, MakeComputed, ParseMode,
  ParseResult, PositionValue, ResolvedGradientStop, SizingContext, StopPosition, ToCss,
  impl_css_enum, parse_nested_block, unexpected_token,
};

/// The radii of the ellipse through `corner`, as Blink's `EllipseRadius`.
fn ellipse_radii_through((x, y): (f32, f32)) -> (f32, f32) {
  if x == 0.0 || y == 0.0 {
    return (0.0, 0.0);
  }

  (x * SQRT_2, y * SQRT_2)
}

/// Represents a radial gradient.
#[derive(Debug, Clone, PartialEq, TypedBuilder)]
#[non_exhaustive]
pub struct RadialGradient {
  /// Whether the gradient repeats beyond the last stop.
  #[builder(default)]
  pub repeating: bool,
  /// The radial gradient shape
  #[builder(default)]
  pub shape: RadialShape,
  /// The sizing mode for the gradient
  #[builder(default)]
  pub size: RadialSize,
  /// Center position
  #[builder(default = PositionValue::center())]
  pub center: PositionValue,
  /// The color interpolation method used between stops.
  #[builder(default = ColorInterpolationMethod::LEGACY)]
  pub interpolation: ColorInterpolationMethod,
  /// Gradient stops
  #[builder(setter(into))]
  pub stops: Box<[GradientStop]>,
}

impl MakeComputed for RadialGradient {
  fn make_computed(&mut self, sizing: &SizingContext) {
    self.size.make_computed(sizing);
    self.center.make_computed(sizing);
    self.stops.make_computed(sizing);
  }
}

/// Supported shapes for radial gradients
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub enum RadialShape {
  /// A circle shape where radii are equal
  Circle,
  /// An ellipse shape with independent x/y radii
  #[default]
  Ellipse,
}

impl_css_enum!(
  RadialShape,
  "circle" => RadialShape::Circle,
  "ellipse" => RadialShape::Ellipse,
);

/// Supported size keywords for radial gradients
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub enum RadialSize {
  /// The gradient end stops at the nearest side from the center
  ClosestSide,
  /// The gradient end stops at the farthest side from the center
  FarthestSide,
  /// The gradient end stops at the nearest corner from the center
  ClosestCorner,
  /// The gradient end stops at the farthest corner from the center
  #[default]
  FarthestCorner,
  /// Explicit radii.
  Explicit {
    /// Horizontal radius.
    radius_x: Length,
    /// Vertical radius.
    radius_y: Length,
  },
}
impl<'i> FromCss<'i> for RadialSize {
  fn from_css_in(input: &mut Parser<'i>, _mode: ParseMode) -> ParseResult<'i, Self> {
    let ident = input.expect_ident()?;
    match_ignore_ascii_case! { &ident,
      "closest-side" => Ok(RadialSize::ClosestSide),
      "farthest-side" => Ok(RadialSize::FarthestSide),
      "closest-corner" => Ok(RadialSize::ClosestCorner),
      "farthest-corner" => Ok(RadialSize::FarthestCorner),
      _ => Err(unexpected_token!(&Token::Ident(ident.clone()))),
    }
  }

  const VALID_TOKENS: &'static [&'static str] = &[
    "closest-side",
    "farthest-side",
    "closest-corner",
    "farthest-corner",
  ];
}

impl MakeComputed for RadialSize {
  fn make_computed(&mut self, sizing: &SizingContext) {
    if let Self::Explicit { radius_x, radius_y } = self {
      radius_x.make_computed(sizing);
      radius_y.make_computed(sizing);
    }
  }
}

/// Resolved geometry and stops shared by gradient renderers.
pub struct RadialGradientGeometry {
  /// Center X coordinate in pixels.
  pub cx: f32,
  /// Center Y coordinate in pixels.
  pub cy: f32,
  /// Horizontal radius in pixels.
  pub radius_x: f32,
  /// Vertical radius in pixels.
  pub radius_y: f32,
  /// Reciprocal horizontal radius for sampling.
  pub inv_radius_x: f32,
  /// Reciprocal vertical radius for sampling.
  pub inv_radius_y: f32,
  /// Axis length in pixels.
  pub radius_scale: f32,
  stops: SmallVec<[ResolvedGradientStop; 4]>,
}

impl RadialGradient {
  /// Resolves the geometry and stops for a target viewport.
  pub fn resolve_geometry(
    &self,
    width: f32,
    height: f32,
    sizing: &SizingContext,
    current_color: AbsoluteColor,
  ) -> RadialGradientGeometry {
    let cx = Length::from(self.center.0.x.clone()).to_px(sizing, width);
    let cy = Length::from(self.center.0.y.clone()).to_px(sizing, height);
    let dx_left = cx.abs();
    let dx_right = (width - cx).abs();
    let dy_top = cy.abs();
    let dy_bottom = (height - cy).abs();
    let corner_distances = [
      (dx_left, dy_top),
      (dx_left, dy_bottom),
      (dx_right, dy_top),
      (dx_right, dy_bottom),
    ]
    .map(|(dx, dy)| (dx * dx + dy * dy).sqrt());
    let (radius_x, radius_y) = match (self.shape, &self.size) {
      (shape, RadialSize::Explicit { radius_x, radius_y }) => {
        let radius_x = radius_x.to_px(sizing, width).max(0.0);
        let radius_y = radius_y.to_px(sizing, height).max(0.0);

        match shape {
          RadialShape::Circle => {
            let radius = radius_x.max(radius_y);
            (radius, radius)
          }
          RadialShape::Ellipse => (radius_x, radius_y),
        }
      }
      (RadialShape::Ellipse, RadialSize::FarthestCorner) => {
        ellipse_radii_through((dx_left.max(dx_right), dy_top.max(dy_bottom)))
      }
      (RadialShape::Circle, RadialSize::FarthestCorner) => {
        let radius = corner_distances.into_iter().fold(0.0_f32, f32::max);
        (radius, radius)
      }
      (RadialShape::Ellipse, RadialSize::FarthestSide) => {
        (dx_left.max(dx_right), dy_top.max(dy_bottom))
      }
      (RadialShape::Ellipse, RadialSize::ClosestSide) => {
        (dx_left.min(dx_right), dy_top.min(dy_bottom))
      }
      (RadialShape::Circle, RadialSize::FarthestSide) => {
        let radius = dx_left.max(dx_right).max(dy_top.max(dy_bottom));
        (radius, radius)
      }
      (RadialShape::Circle, RadialSize::ClosestSide) => {
        let radius = dx_left.min(dx_right).min(dy_top.min(dy_bottom));
        (radius, radius)
      }
      (RadialShape::Ellipse, RadialSize::ClosestCorner) => {
        ellipse_radii_through((dx_left.min(dx_right), dy_top.min(dy_bottom)))
      }
      (RadialShape::Circle, RadialSize::ClosestCorner) => {
        let radius = corner_distances.into_iter().fold(f32::INFINITY, f32::min);
        (radius, radius)
      }
    };
    let radius_scale = radius_x.max(radius_y);

    RadialGradientGeometry {
      cx,
      cy,
      radius_x,
      radius_y,
      inv_radius_x: radius_x.max(1e-6).recip(),
      inv_radius_y: radius_y.max(1e-6).recip(),
      radius_scale,
      stops: ResolvedGradientStop::resolve(
        &self.stops,
        radius_scale.max(1e-6),
        sizing,
        current_color,
        self.interpolation,
      ),
    }
  }
}

impl RadialGradientGeometry {
  /// Resolved stops in radius pixels.
  pub fn stops(&self) -> &[ResolvedGradientStop] {
    &self.stops
  }

  /// Mutable resolved stops for backend color filtering.
  pub fn stops_mut(&mut self) -> &mut [ResolvedGradientStop] {
    &mut self.stops
  }
}

impl RadialGradient {
  const FUNCTION_NAMES: [&'static str; 2] = ["radial-gradient", "repeating-radial-gradient"];
}

impl<'i> FromCss<'i> for RadialGradient {
  fn from_css_in(input: &mut Parser<'i>, mode: ParseMode) -> ParseResult<'i, RadialGradient> {
    let repeating = parse_gradient_function::<Self>(input, Self::FUNCTION_NAMES)?;

    parse_nested_block(input, |input| {
      let mut shape = RadialShape::Ellipse;
      let mut size = RadialSize::FarthestCorner;
      let mut center = PositionValue::center();
      let mut interpolation = None;

      loop {
        if let Ok(s) = input.try_parse(RadialShape::from_css) {
          shape = s;
          continue;
        }

        if let Ok(s) = input.try_parse(RadialSize::from_css) {
          size = s;
          continue;
        }

        if let Ok(radius_x) = input.try_parse(|input| Length::from_css_in(input, mode)) {
          let radius_y = input
            .try_parse(|input| Length::from_css_in(input, mode))
            .unwrap_or_else(|_| radius_x.clone());
          size = RadialSize::Explicit { radius_x, radius_y };
          continue;
        }

        if input.try_parse(|i| i.expect_ident_matching("at")).is_ok() {
          center = PositionValue::from_css_in(input, mode)?;
          continue;
        }

        if let Ok(parsed_interpolation) = input.try_parse(ColorInterpolationMethod::from_css) {
          interpolation = Some(parsed_interpolation);
          continue;
        }

        input.try_parse(Parser::expect_comma).ok();

        break;
      }

      let (stops, modern) =
        parse_gradient_stops(input, |input| StopPosition::from_css_in(input, mode))?;

      Ok(RadialGradient {
        repeating,
        shape,
        size,
        center,
        interpolation: interpolation.unwrap_or(ColorInterpolationMethod::gradient_default(modern)),
        stops: stops.into_boxed_slice(),
      })
    })
  }

  const VALID_TOKENS: &'static [&'static str] = &["<radial-gradient()>"];
}

impl ToCss for RadialSize {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    match self {
      Self::ClosestSide => dest.write_str("closest-side"),
      Self::FarthestSide => dest.write_str("farthest-side"),
      Self::ClosestCorner => dest.write_str("closest-corner"),
      Self::FarthestCorner => dest.write_str("farthest-corner"),
      Self::Explicit { radius_x, radius_y } => {
        radius_x.to_css(dest)?;
        if radius_x != radius_y {
          dest.write_char(' ')?;
          radius_y.to_css(dest)?;
        }
        Ok(())
      }
    }
  }
}

impl ToCss for RadialGradient {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    let name = Self::FUNCTION_NAMES[usize::from(self.repeating)];

    let mut shape_size_buf = String::new();
    if self.shape != RadialShape::Ellipse {
      self.shape.to_css(&mut shape_size_buf)?;
    }
    if self.size != RadialSize::FarthestCorner {
      if !shape_size_buf.is_empty() {
        shape_size_buf.push(' ');
      }
      self.size.to_css(&mut shape_size_buf)?;
    }

    push_center_clause(&mut shape_size_buf, &self.center)?;

    write_gradient_css(
      dest,
      name,
      &shape_size_buf,
      &self.interpolation,
      &self.stops,
    )
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::{
    style::{
      Color, ColorInput, ColorSpace, FromCssStr, HueDirection, Length, PositionComponent,
      PositionKeywordX, PositionKeywordY, PositionValue, SpacePair, StopPosition,
      properties::gradient_utils::red_blue_stops,
    },
    viewport::Viewport,
  };
  #[test]
  fn test_parse_radial_gradient_basic() {
    let gradient = RadialGradient::from_css_str("radial-gradient(#ff0000, #0000ff)");

    assert_eq!(
      gradient,
      Ok(
        RadialGradient::builder()
          .stops(red_blue_stops(None, None))
          .build()
      )
    );
  }

  #[test]
  fn test_parse_radial_gradient_with_interpolation_color_space() {
    assert_eq!(
      RadialGradient::from_css_str("radial-gradient(in oklab, red, blue)"),
      Ok(
        RadialGradient::builder()
          .interpolation(ColorInterpolationMethod {
            color_space: ColorSpace::Oklab,
            hue_direction: HueDirection::Shorter,
            specified: true,
          })
          .stops([
            GradientStop::ColorHint {
              color: ColorInput::named("red"),
              hint: None,
            },
            GradientStop::ColorHint {
              color: ColorInput::named("blue"),
              hint: None,
            },
          ])
          .build()
      )
    );
  }

  #[test]
  fn test_parse_radial_gradient_circle_farthest_side() {
    let gradient =
      RadialGradient::from_css_str("radial-gradient(circle farthest-side, #ff0000, #0000ff)");

    assert_eq!(
      gradient,
      Ok(
        RadialGradient::builder()
          .shape(RadialShape::Circle)
          .size(RadialSize::FarthestSide)
          .stops(red_blue_stops(None, None))
          .build()
      )
    );
  }

  #[test]
  fn test_parse_radial_gradient_ellipse_at_left_top() {
    let gradient =
      RadialGradient::from_css_str("radial-gradient(ellipse at left top, #ff0000, #0000ff)");

    assert_eq!(
      gradient,
      Ok(
        RadialGradient::builder()
          .center(PositionValue(SpacePair::from_pair(
            PositionComponent::KeywordX(PositionKeywordX::Left),
            PositionComponent::KeywordY(PositionKeywordY::Top),
          )))
          .stops(red_blue_stops(None, None))
          .build()
      )
    );
  }

  #[test]
  fn test_parse_radial_gradient_size_then_position() {
    let gradient =
      RadialGradient::from_css_str("radial-gradient(farthest-corner at 25% 70%, #ffffff, #000000)");

    assert_eq!(
      gradient,
      Ok(
        RadialGradient::builder()
          .center(PositionValue(SpacePair::from_pair(
            Length::Percentage(25.0).into(),
            Length::Percentage(70.0).into(),
          )))
          .stops([
            GradientStop::ColorHint {
              color: Color::white().into(),
              hint: None,
            },
            GradientStop::ColorHint {
              color: Color::black().into(),
              hint: None,
            },
          ])
          .build()
      )
    );
  }

  #[test]
  fn test_parse_radial_gradient_circle_farthest_side_with_stops() {
    let gradient = RadialGradient::from_css_str(
      "radial-gradient(circle at 25px 25px, lightgray 2%, transparent 0%)",
    );

    assert_eq!(
      gradient,
      Ok(
        RadialGradient::builder()
          .shape(RadialShape::Circle)
          .center(PositionValue(SpacePair::from_single(
            PositionComponent::Length(Length::Px(25.0),)
          )))
          .stops([
            GradientStop::ColorHint {
              color: ColorInput::named("lightgray"),
              hint: Some(StopPosition(Length::Percentage(2.0))),
            },
            GradientStop::ColorHint {
              color: ColorInput::named("transparent"),
              hint: Some(StopPosition(Length::Percentage(0.0))),
            },
          ])
          .build()
      )
    );
  }

  #[test]
  fn test_parse_radial_gradient_circle_stops() {
    for (input, stops) in [
      (
        "radial-gradient(circle, #ff0000 0%, #00ff00 50%, #0000ff 100%)",
        vec![
          GradientStop::ColorHint {
            color: Color([255, 0, 0, 255]).into(),
            hint: Some(StopPosition(Length::Percentage(0.0))),
          },
          GradientStop::ColorHint {
            color: Color([0, 255, 0, 255]).into(),
            hint: Some(StopPosition(Length::Percentage(50.0))),
          },
          GradientStop::ColorHint {
            color: Color([0, 0, 255, 255]).into(),
            hint: Some(StopPosition(Length::Percentage(100.0))),
          },
        ],
      ),
      (
        "radial-gradient(circle, red 10% 20%, blue)",
        vec![
          GradientStop::ColorHint {
            color: ColorInput::named("red"),
            hint: Some(StopPosition(Length::Percentage(10.0))),
          },
          GradientStop::ColorHint {
            color: ColorInput::named("red"),
            hint: Some(StopPosition(Length::Percentage(20.0))),
          },
          GradientStop::ColorHint {
            color: ColorInput::named("blue"),
            hint: None,
          },
        ],
      ),
    ] {
      assert_eq!(
        RadialGradient::from_css_str(input),
        Ok(
          RadialGradient::builder()
            .shape(RadialShape::Circle)
            .stops(stops)
            .build()
        ),
        "input: {input}",
      );
    }
  }

  #[test]
  fn test_parse_radial_gradient_with_explicit_ellipse_radii() {
    let gradient = RadialGradient::from_css_str(
      "radial-gradient(ellipse 60% 60% at 50% 50%, rgba(255, 53, 53, 0.10) 0%, transparent 70%)",
    );

    assert!(match gradient {
      Ok(RadialGradient {
        shape: RadialShape::Ellipse,
        size:
          RadialSize::Explicit {
            radius_x: Length::Percentage(radius_x),
            radius_y: Length::Percentage(radius_y),
          },
        center:
          PositionValue(SpacePair {
            x: PositionComponent::Length(Length::Percentage(center_x)),
            y: PositionComponent::Length(Length::Percentage(center_y)),
          }),
        stops,
        ..
      }) => {
        (radius_x - 60.0).abs() < 1e-3
          && (radius_y - 60.0).abs() < 1e-3
          && (center_x - 50.0).abs() < 1e-3
          && (center_y - 50.0).abs() < 1e-3
          && stops.len() == 2
      }
      _ => false,
    });
  }

  #[test]
  fn test_radial_gradient_ellipse_closest_corner() {
    let gradient = RadialGradient::builder()
      .center(PositionValue(SpacePair::from_pair(
        Length::Px(20.0).into(),
        Length::Px(20.0).into(),
      )))
      .size(RadialSize::ClosestCorner)
      .stops([
        GradientStop::ColorHint {
          color: Color::black().into(),
          hint: Some(StopPosition(Length::Percentage(0.0))),
        },
        GradientStop::ColorHint {
          color: Color::white().into(),
          hint: Some(StopPosition(Length::Percentage(100.0))),
        },
      ])
      .build();

    let sizing = SizingContext::builder()
      .viewport(Viewport::new((100, 100)))
      .build();
    let geometry = gradient.resolve_geometry(100.0, 100.0, &sizing, Color::black().into());

    // Closest corner (20, 20) with the closest-side aspect ratio 20/20 = 1:
    // the ellipse through the corner is the circle of radius 20 * sqrt(2).
    let expected = 20.0 * 2.0_f32.sqrt();
    assert!((geometry.inv_radius_x - expected.recip()).abs() < 1e-3);
    assert!((geometry.inv_radius_y - expected.recip()).abs() < 1e-3);
  }

  #[test]
  fn closest_corner_with_center_outside_the_box_keeps_positive_radii() {
    let gradient = RadialGradient::builder()
      .size(RadialSize::ClosestCorner)
      .center(PositionValue(SpacePair::from_pair(
        Length::Percentage(-50.0).into(),
        Length::Percentage(50.0).into(),
      )))
      .stops([
        GradientStop::ColorHint {
          color: Color::black().into(),
          hint: Some(StopPosition(Length::Percentage(0.0))),
        },
        GradientStop::ColorHint {
          color: Color::white().into(),
          hint: Some(StopPosition(Length::Percentage(100.0))),
        },
      ])
      .build();

    let sizing = SizingContext::builder()
      .viewport(Viewport::new((100, 100)))
      .build();
    let geometry = gradient.resolve_geometry(100.0, 100.0, &sizing, Color::black().into());

    // Center (-50, 50): closest corner offset (50, 50), side aspect 50/50 = 1
    // (Blink RadiusToSide takes absolute distances): rx = ry = 50 * sqrt(2).
    let r = 50.0 * 2.0_f32.sqrt();
    assert!((geometry.inv_radius_x - r.recip()).abs() < 1e-6);
    assert!((geometry.inv_radius_y - r.recip()).abs() < 1e-6);
  }

  #[test]
  fn test_radial_gradient_ellipse_farthest_corner_passes_through_corner() {
    let gradient = RadialGradient::builder()
      .center(PositionValue(SpacePair::from_pair(
        Length::Percentage(50.0).into(),
        Length::Percentage(0.0).into(),
      )))
      .stops([
        GradientStop::ColorHint {
          color: Color::black().into(),
          hint: Some(StopPosition(Length::Percentage(0.0))),
        },
        GradientStop::ColorHint {
          color: Color::white().into(),
          hint: Some(StopPosition(Length::Percentage(100.0))),
        },
      ])
      .build();

    let sizing = SizingContext::builder()
      .viewport(Viewport::new((1200, 630)))
      .build();
    let geometry = gradient.resolve_geometry(1200.0, 630.0, &sizing, Color::black().into());

    // Farthest corner offset (600, 630), farthest-side aspect 600/630
    // (Blink `EllipseRadius`): rx = sqrt(600^2 + 630^2 * (600/630)^2) = 600 * sqrt(2).
    let rx = 600.0 * 2.0_f32.sqrt();
    let ry = rx * 630.0 / 600.0;
    assert!((geometry.inv_radius_x - rx.recip()).abs() < 1e-6);
    assert!((geometry.inv_radius_y - ry.recip()).abs() < 1e-6);

    // The corner sits on the ellipse: normalized distance 1.
    let dx = 600.0 * geometry.inv_radius_x;
    let dy = 630.0 * geometry.inv_radius_y;
    assert!(((dx * dx + dy * dy).sqrt() - 1.0_f32).abs() < 1e-3);
  }
}
