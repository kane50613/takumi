use std::fmt;

use cssparser::{Parser, Token, match_ignore_ascii_case};
use typed_builder::TypedBuilder;

use super::gradient_utils::{
  parse_gradient_function, parse_gradient_stops, push_center_clause, write_gradient_css,
};
use crate::style::{
  Angle, ColorInterpolationMethod, ComputedValue, FromCss, GradientStop, Holds, Length,
  ParseResult, PositionValue, SizingContext, StopPosition, ToCss, ValueParser, unexpected_token,
};

/// Represents a CSS conic-gradient.
#[derive(Debug, Clone, PartialEq, TypedBuilder)]
pub struct ConicGradient {
  /// Whether the gradient repeats beyond the last stop.
  #[builder(default)]
  pub repeating: bool,
  /// The starting angle of the gradient (default 0deg = from top).
  #[builder(default)]
  pub from_angle: Angle,
  /// Center position (default 50% 50%).
  #[builder(default = PositionValue::center())]
  pub center: PositionValue,
  /// The color interpolation method used between stops.
  #[builder(default = ColorInterpolationMethod::LEGACY)]
  pub interpolation: ColorInterpolationMethod,
  /// Gradient color stops.
  #[builder(setter(into))]
  pub stops: Box<[GradientStop]>,
}

impl ComputedValue for ConicGradient {
  fn make_computed(&mut self, sizing: &SizingContext) {
    self.center.make_computed(sizing);
    self.stops.make_computed(sizing);
  }

  fn list_bytes(&self, held: &mut Holds) -> usize {
    self.center.list_bytes(held) + self.stops.list_bytes(held)
  }
}

impl ConicGradient {
  /// Parses a conic gradient stop position: a percentage, an angle, or a unitless zero.
  fn parse_stop_position<'i>(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, StopPosition> {
    let token = input.next()?;

    match token {
      Token::Percentage { unit_value, .. } => {
        Ok(StopPosition(Length::Percentage(*unit_value * 100.0)))
      }
      Token::Number { value, .. } if *value == 0.0 => Ok(StopPosition(Length::Percentage(0.0))),
      Token::Dimension { value, unit, .. } => {
        let degrees = match_ignore_ascii_case! { unit,
          "deg" => *value,
          "grad" => *value * 0.9,
          "rad" => value.to_degrees(),
          "turn" => *value * 360.0,
          _ => return Err(unexpected_token!(StopPosition, token)),
        };

        Ok(StopPosition(Length::Percentage(degrees / 360.0 * 100.0)))
      }
      _ => Err(unexpected_token!(StopPosition, token)),
    }
  }
}

impl ConicGradient {
  const FUNCTION_NAMES: [&'static str; 2] = ["conic-gradient", "repeating-conic-gradient"];

  /// The centre in a `width` × `height` box.
  pub fn resolve_center(&self, width: f32, height: f32, zoom: f32) -> (f32, f32) {
    (
      self.center.0.x.as_length().used_px(zoom, width),
      self.center.0.y.as_length().used_px(zoom, height),
    )
  }
}

impl<'i> FromCss<'i> for ConicGradient {
  fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, ConicGradient> {
    let repeating = parse_gradient_function::<Self>(input, Self::FUNCTION_NAMES)?;

    input.nested(|input| {
      let mut from_angle: Option<Angle> = None;
      let mut center: Option<PositionValue> = None;
      let mut interpolation = None;

      loop {
        if input.try_parse(|i| i.expect_ident_matching("from")).is_ok() {
          from_angle = Some(Angle::from_css(input)?);
          continue;
        }

        if input.try_parse(|i| i.expect_ident_matching("at")).is_ok() {
          center = Some(PositionValue::from_css_in(input)?);
          continue;
        }

        if let Ok(parsed_interpolation) = input.try_parse(ColorInterpolationMethod::from_css) {
          interpolation = Some(parsed_interpolation);
          continue;
        }

        input.try_parse(Parser::expect_comma).ok();
        break;
      }

      let (stops, modern) = parse_gradient_stops(input, ConicGradient::parse_stop_position)?;

      Ok(ConicGradient {
        repeating,
        from_angle: from_angle.unwrap_or(Angle::zero()),
        center: center.unwrap_or_else(PositionValue::center),
        interpolation: interpolation.unwrap_or(ColorInterpolationMethod::gradient_default(modern)),
        stops: stops.into_boxed_slice(),
      })
    })
  }

  const VALID_TOKENS: &'static [&'static str] = &["<conic-gradient()>"];
}

impl ToCss for ConicGradient {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    let name = Self::FUNCTION_NAMES[usize::from(self.repeating)];

    let mut params_buf = String::new();
    if self.from_angle != Angle::zero() {
      params_buf.push_str("from ");
      self.from_angle.to_css(&mut params_buf)?;
    }
    push_center_clause(&mut params_buf, &self.center)?;

    write_gradient_css(dest, name, &params_buf, &self.interpolation, &self.stops)
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::style::{
    Color, ColorInput, ColorSpace, FromCssStr, HueDirection, Length, SpacePair, StopPosition,
    values::gradient_utils::{named_red_blue_stops, red_blue_stops},
  };

  #[test]
  fn test_parse_conic_gradient_basic_variants() {
    fn stop(color: impl Into<ColorInput>, pct: Option<f32>) -> GradientStop {
      GradientStop::ColorHint {
        color: color.into(),
        hint: pct.map(|p| StopPosition(Length::Percentage(p))),
      }
    }
    let red = Color::from_rgb(0xff0000);
    let green = Color::from_rgb(0x00ff00);
    let blue = Color::from_rgb(0x0000ff);
    let [named_red, named_lime, named_blue] = ["red", "lime", "blue"].map(ColorInput::named);

    for (input, stops) in [
      (
        "conic-gradient(#ff0000, #0000ff)",
        red_blue_stops(None, None).to_vec(),
      ),
      (
        "conic-gradient(#ff0000 0%, #00ff00 50%, #0000ff 100%)",
        vec![
          stop(red, Some(0.0)),
          stop(green, Some(50.0)),
          stop(blue, Some(100.0)),
        ],
      ),
      (
        "conic-gradient(red 0deg, lime 180deg, blue 1turn)",
        vec![
          stop(named_red.clone(), Some(0.0)),
          stop(named_lime, Some(50.0)),
          stop(named_blue.clone(), Some(100.0)),
        ],
      ),
      (
        "conic-gradient(red 10% 20%, blue)",
        vec![
          stop(named_red.clone(), Some(10.0)),
          stop(named_red.clone(), Some(20.0)),
          stop(named_blue.clone(), None),
        ],
      ),
      (
        "conic-gradient(red 0deg 90deg, blue)",
        vec![
          stop(named_red.clone(), Some(0.0)),
          stop(named_red, Some(25.0)),
          stop(named_blue, None),
        ],
      ),
    ] {
      assert_eq!(
        ConicGradient::from_css_str(input),
        Ok(ConicGradient {
          repeating: false,
          from_angle: Angle::zero(),
          center: PositionValue::center(),
          interpolation: ColorInterpolationMethod::LEGACY,
          stops: stops.into(),
        }),
        "input: {input}",
      );
    }
  }

  #[test]
  fn test_parse_conic_gradient_with_interpolation_color_space() {
    assert_eq!(
      ConicGradient::from_css_str("conic-gradient(in oklab, red, blue)"),
      Ok(ConicGradient {
        repeating: false,
        from_angle: Angle::zero(),
        center: PositionValue::center(),
        interpolation: ColorInterpolationMethod {
          color_space: ColorSpace::Oklab,
          hue_direction: HueDirection::Shorter,
          specified: true,
        },
        stops: [
          GradientStop::ColorHint {
            color: ColorInput::named("red"),
            hint: None,
          },
          GradientStop::ColorHint {
            color: ColorInput::named("blue"),
            hint: None,
          },
        ]
        .into(),
      })
    );
  }

  #[test]
  fn test_parse_conic_gradient_complex() {
    let gradient = ConicGradient::from_css_str("conic-gradient(from 90deg at 25% 75%, red, blue)");

    assert_eq!(
      gradient,
      Ok(ConicGradient {
        repeating: false,
        from_angle: Angle::new(90.0),
        center: PositionValue(SpacePair::from_pair(
          Length::Percentage(25.0).into(),
          Length::Percentage(75.0).into()
        )),
        interpolation: ColorInterpolationMethod::LEGACY,
        stops: named_red_blue_stops(None, None).into(),
      })
    );
  }
}
