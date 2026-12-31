use std::fmt;

use cssparser::{ParseError as CssParseError, Parser, Token};

use crate::style::{
  ComputedValue, FromCss, ParseResult, ToCss, ValueParser, impl_css_enum, parse_integer_value,
  unexpected_token,
};

impl_css_enum! {
  /// Represents grid track repetition keywords
  #[derive(Debug, Clone, Copy, PartialEq)]
  #[non_exhaustive]
  pub enum GridRepetitionKeyword {
    /// Automatically fills the available space with as many tracks as possible
    AutoFill => "auto-fill",
    /// Automatically fits as many tracks as possible while maintaining minimum size
    AutoFit => "auto-fit",
  }
}

impl_css_enum! {
  /// Represents a grid track repetition pattern
  #[derive(Debug, Clone, Copy, PartialEq)]
  #[non_exhaustive]
  pub enum GridRepetitionCount {
    ;
    [/// Keywords for auto-fill and auto-fit
    Keyword(GridRepetitionKeyword)]
    /// Specifies an exact number of track repetitions, at least 1
    Count(u32) => &["<integer>"], parse_positive_integer,
  }
  discrete
}

fn parse_positive_integer<'i>(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, u32> {
  if let Ok(ident) = input.try_parse(Parser::expect_ident_cloned) {
    return Err(unexpected_token!(GridRepetitionCount, &Token::Ident(ident)));
  }

  // Blink's `ConsumePositiveInteger`: an integer of at least 1, or a math function rounded to
  // an integer and clamped to at least 1, as `ComputeInteger` clamps it to `kPositiveInteger`.
  let count = match input.try_parse(Parser::expect_integer) {
    Ok(count) if count < 1 => return Err(CssParseError::unexpected_token()),
    Ok(count) => count,
    Err(_) => parse_integer_value(input)?.max(1),
  };
  Ok(count.unsigned_abs())
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::style::FromCssStr;

  #[test]
  fn test_parse_repetition_count() {
    assert_eq!(
      GridRepetitionCount::from_css_str("auto-fill"),
      Ok(GridRepetitionCount::Keyword(
        GridRepetitionKeyword::AutoFill
      ))
    );

    assert_eq!(
      GridRepetitionCount::from_css_str("auto-fit"),
      Ok(GridRepetitionCount::Keyword(GridRepetitionKeyword::AutoFit))
    );

    assert_eq!(
      GridRepetitionCount::from_css_str("3"),
      Ok(GridRepetitionCount::Count(3))
    );
  }

  #[test]
  fn unknown_repetition_keyword_lists_the_accepted_values() {
    assert_eq!(
      GridRepetitionCount::from_css_str("bogus")
        .unwrap_err()
        .to_string(),
      "Unexpected token: bogus, expected a value of 'auto-fill', 'auto-fit' or <integer>",
    );
  }

  #[test]
  fn a_repetition_count_is_a_positive_integer_or_a_math_function_clamped_to_one() {
    assert_eq!(
      GridRepetitionCount::from_css_str("calc(6 / 2)"),
      Ok(GridRepetitionCount::Count(3))
    );
    assert_eq!(
      GridRepetitionCount::from_css_str("calc(2.5)"),
      Ok(GridRepetitionCount::Count(3))
    );
    assert_eq!(
      GridRepetitionCount::from_css_str("70000"),
      Ok(GridRepetitionCount::Count(70000))
    );
    assert!(GridRepetitionCount::from_css_str("0").is_err());
    assert!(GridRepetitionCount::from_css_str("2.5").is_err());
    assert!(GridRepetitionCount::from_css_str("-1").is_err());
    assert_eq!(
      GridRepetitionCount::from_css_str("calc(0.2)"),
      Ok(GridRepetitionCount::Count(1))
    );
    assert_eq!(
      GridRepetitionCount::from_css_str("calc(-5)"),
      Ok(GridRepetitionCount::Count(1))
    );
  }
}
