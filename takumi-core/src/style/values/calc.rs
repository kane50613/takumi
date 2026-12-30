//! Values a math function computes to while it parses: a number, a percentage and an integer.

use cssparser::{ParseError as CssParseError, Parser, Token};

use crate::style::{MathFunction, ParseResult, parse_number, parse_percentage};

/// Parses a `calc(...)` that must reduce to a unitless number.
pub(crate) fn parse_calc_number_expression<'i>(input: &mut Parser<'i>) -> ParseResult<'i, f32> {
  match input.next()? {
    Token::Function(name) if let Some(function) = MathFunction::from_name(name) => {
      parse_number(function, input)
    }
    _ => Err(CssParseError::unexpected_token()),
  }
}

/// A `<number>`, or a math function that reduces to one.
pub(crate) fn parse_number_value<'i>(input: &mut Parser<'i>) -> ParseResult<'i, f32> {
  match input.try_parse(Parser::expect_number) {
    Ok(number) => Ok(number),
    Err(_) => parse_calc_number_expression(input),
  }
}

/// A `<percentage>`, or a math function that reduces to one, as a fraction.
pub(crate) fn parse_percentage_value<'i>(input: &mut Parser<'i>) -> ParseResult<'i, f32> {
  match input.next()? {
    Token::Percentage { unit_value, .. } => Ok(*unit_value),
    Token::Function(name) if let Some(function) = MathFunction::from_name(name) => {
      parse_percentage(function, input)
    }
    _ => Err(CssParseError::unexpected_token()),
  }
}

/// An `<integer>`, or a math function that reduces to a number, rounded as CSS rounds one: a
/// half toward positive infinity.
/// <https://drafts.csswg.org/css-values-4/#calc-type-checking>
pub(crate) fn parse_integer_value<'i>(input: &mut Parser<'i>) -> ParseResult<'i, i32> {
  match input.try_parse(Parser::expect_integer) {
    Ok(integer) => Ok(integer),
    Err(_) => {
      parse_calc_number_expression(input).map(|number| (f64::from(number) + 0.5).floor() as i32)
    }
  }
}
