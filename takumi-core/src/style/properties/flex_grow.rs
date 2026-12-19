use std::fmt;

use crate::decimal::ParseDecimal;
use cssparser::Parser;

use crate::style::{
  AbsoluteColor, Animatable, FromCss, MakeComputed, ParseMode, ParseResult, SizingContext, ToCss,
  lerp, parse_calc_number_expression, tw::TailwindPropertyParser,
};

#[derive(Debug, Clone, Copy, PartialEq)]
/// Represents a flex grow value.
pub struct FlexGrow(pub f32);

impl MakeComputed for FlexGrow {}

impl Animatable for FlexGrow {
  fn interpolate(
    &mut self,
    from: &Self,
    to: &Self,
    progress: f32,
    _sizing: &SizingContext,
    _current_color: AbsoluteColor,
  ) {
    self.0 = lerp(from.0, to.0, progress);
  }
}

impl<'i> FromCss<'i> for FlexGrow {
  fn from_css_in(input: &mut Parser<'i>, _mode: ParseMode) -> ParseResult<'i, Self> {
    if let Ok(number) = input.try_parse(Parser::expect_number) {
      return Ok(FlexGrow(number));
    }

    // A calculation out of range clamps to it, where a negative literal stays as written.
    Ok(FlexGrow(parse_calc_number_expression(input)?.max(0.0)))
  }

  const VALID_TOKENS: &'static [&'static str] = &["<number>"];
}

impl TailwindPropertyParser for FlexGrow {
  fn parse_tw(token: &str) -> Option<Self> {
    f32::parse_decimal(token).map(FlexGrow)
  }
}

impl ToCss for FlexGrow {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    self.0.to_css(dest)
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::style::FromCssStr;

  #[test]
  fn test_parse_flex_grow() {
    for (css, expected) in [
      ("0", FlexGrow(0.0)),
      ("1.5", FlexGrow(1.5)),
      ("-2", FlexGrow(-2.0)),
    ] {
      assert_eq!(
        FlexGrow::from_css_str(css),
        Ok(expected),
        "failed for {css}"
      );
    }
  }

  #[test]
  fn test_flex_grow_round_trip() {
    for css in ["0", "1.5", "-2"] {
      let parsed = FlexGrow::from_css_str(css).unwrap();
      let reparsed = FlexGrow::from_css_str(&parsed.to_css_string()).unwrap();
      assert_eq!(parsed, reparsed, "failed for {css}");
    }
  }

  #[test]
  fn test_parse_flex_grow_invalid() {
    assert!(FlexGrow::from_css_str("auto").is_err());
    assert!(FlexGrow::from_css_str("\"foo\"").is_err());
  }
}
