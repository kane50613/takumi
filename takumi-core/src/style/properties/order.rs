use crate::style::{
  ComputedValue, FromCss, ParseResult, ValueParser, impl_computed_fields, parse_integer_value,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
/// Represents the CSS `order` value used for flex/grid item ordering.
pub struct Order(pub i32);

impl ComputedValue for Order {}
impl<'i> FromCss<'i> for Order {
  fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    Ok(Self(parse_integer_value(input)?))
  }

  const VALID_TOKENS: &'static [&'static str] = &["<integer>"];
}

impl_computed_fields!(to_css Order);

#[cfg(test)]
mod tests {
  use super::*;
  use crate::style::{FromCssStr, ToCss};

  #[test]
  fn test_parse_order() {
    for (css, expected) in [("0", Order(0)), ("5", Order(5)), ("-3", Order(-3))] {
      assert_eq!(Order::from_css_str(css), Ok(expected), "failed for {css}");
    }
  }

  #[test]
  fn test_order_round_trip() {
    for css in ["0", "5", "-3"] {
      let parsed = Order::from_css_str(css).unwrap();
      let reparsed = Order::from_css_str(&parsed.to_css_string()).unwrap();
      assert_eq!(parsed, reparsed, "failed for {css}");
    }
  }

  #[test]
  fn test_parse_order_invalid() {
    assert!(Order::from_css_str("1.5").is_err());
    assert!(Order::from_css_str("auto").is_err());
  }
}
