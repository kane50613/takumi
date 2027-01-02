use std::fmt;

use cssparser::Parser;

use crate::style::{
  ComputedValue, FromCss, Holds, InterpolationContext, Length, NonNegative, ParseResult,
  SizingContext, ToCss, ValueParser, lerp, parse_calc_number_expression,
};

/// Represents a line height value.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub enum LineHeight {
  /// Normal line height.
  #[default]
  Normal,
  /// A unitless line height which is relative to the font size.
  Unitless(f32),
  /// A specific line height.
  Length(Length),
}

impl From<Length> for LineHeight {
  fn from(value: Length) -> Self {
    Self::Length(value)
  }
}

impl<'i> FromCss<'i> for LineHeight {
  fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    if input
      .try_parse(|input| input.expect_ident_matching("normal"))
      .is_ok()
    {
      return Ok(Self::Normal);
    }

    // A calculation clamps to the property's non-negative range.
    // <https://drafts.csswg.org/css-values-4/#calc-range>
    if let Ok(number) = input.try_parse(parse_calc_number_expression) {
      return Ok(LineHeight::Unitless(number.max(0.0)));
    }

    if let Ok(percent) = input.try_parse(Parser::expect_percentage) {
      return Ok(LineHeight::Length(Length::Percentage(percent * 100.0)));
    }

    input
      .try_parse(Parser::expect_number)
      .map(LineHeight::Unitless)
      .or_else(|_| Length::from_css_in(input).map(Into::into))
  }

  const VALID_TOKENS: &'static [&'static str] = &["<number>", "<length>", "<percentage>"];
}

fn clamp_line_height(value: f32) -> f32 {
  if value.is_nan() {
    0.0
  } else {
    value.clamp(0.0, f32::MAX)
  }
}

impl LineHeight {
  /// Resolves to pixels, using `normal_basis` for `normal`, a negative calculation clamped to zero.
  pub fn to_px(&self, sizing: &SizingContext, normal_basis: f32) -> f32 {
    clamp_line_height(match self {
      Self::Normal => normal_basis,
      Self::Unitless(value) => value * sizing.font_size,
      Self::Length(length) => length.to_px(sizing, sizing.font_size),
    })
  }
}

impl NonNegative for LineHeight {
  /// Blink's `ConsumeLineHeight`, which takes a non-negative number or length.
  fn restrict(&mut self) -> bool {
    match self {
      Self::Unitless(value) if *value < 0.0 => false,
      Self::Length(length) => length.restrict(),
      _ => true,
    }
  }

  fn clamp_interpolated(&mut self) {
    match self {
      Self::Unitless(value) => *value = value.max(0.0),
      Self::Length(length) => length.clamp_interpolated(),
      _ => {}
    }
  }
}

impl ComputedValue for LineHeight {
  fn make_computed(&mut self, sizing: &SizingContext) {
    // Blink's `StyleBuilderConverter::ConvertLineHeight` computes a length, a percentage, or a
    // calculation to pixels against the element's own font size.
    match self {
      Self::Normal => {}
      Self::Unitless(value) => *value = clamp_line_height(*value),
      Self::Length(length) => {
        *length = Length::Px(clamp_line_height(
          sizing.to_css(length.to_px(sizing, sizing.font_size)),
        ));
      }
    }
  }

  const IS_DISCRETE: bool = false;

  fn list_bytes(&self, held: &mut Holds) -> usize {
    match self {
      Self::Length(length) => length.list_bytes(held),
      Self::Normal | Self::Unitless(_) => 0,
    }
  }

  fn between(from: &Self, to: &Self, at: &InterpolationContext<'_>) -> Self {
    match (from, to) {
      (Self::Normal, Self::Normal) => Self::Normal,
      (Self::Unitless(from), Self::Unitless(to)) => Self::Unitless(lerp(*from, *to, at.progress)),
      (Self::Length(from), Self::Length(to)) => Self::Length(at.between(from, to)),
      _ => at.discrete(from, to),
    }
  }
}

impl ToCss for LineHeight {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    match self {
      Self::Normal => dest.write_str("normal"),
      Self::Unitless(v) => write!(dest, "{v}"),
      Self::Length(l) => l.to_css(dest),
    }
  }
}

#[cfg(test)]
mod tests {
  use crate::{
    style::{ComputedValue, FromCssStr, Length, LineHeight, SizingContext},
    viewport::Viewport,
  };

  #[test]
  fn parses_unitless_calc_expression() {
    assert_eq!(
      LineHeight::from_css_str("calc(1.75 / 1.125)"),
      Ok(LineHeight::Unitless(1.75 / 1.125))
    );
  }

  #[test]
  fn parses_percentage_as_font_size_relative() {
    assert_eq!(
      LineHeight::from_css_str("90%"),
      Ok(LineHeight::Length(Length::Percentage(90.0)))
    );
  }

  #[test]
  fn computes_a_percentage_calculation_against_the_font_size() {
    let sizing = SizingContext::builder()
      .viewport(Viewport::new((1200, 630)))
      .font_size(20.0)
      .line_height(0.0)
      .ch(10.0)
      .ex(10.0)
      .build();
    let mut line_height = LineHeight::from_css_str("calc(100% + 4px)").unwrap();

    line_height.make_computed(&sizing);
    assert_eq!(line_height, LineHeight::Length(Length::Px(24.0)));
  }

  #[test]
  fn line_height_is_finite_when_computed_and_resolved() {
    let mut sizing = SizingContext::for_media(Viewport::new((1, 1)));
    sizing.font_size = 0.0;
    let mut line_height = LineHeight::Unitless(f32::INFINITY);
    assert_eq!(line_height.to_px(&sizing, 0.0), 0.0);
    line_height.make_computed(&sizing);
    assert_eq!(line_height, LineHeight::Unitless(f32::MAX));
    sizing.font_size = 16.0;
    assert_eq!(line_height.to_px(&sizing, 0.0), f32::MAX);
  }
}
