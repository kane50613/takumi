use std::fmt;

use crate::style::{
  ComputedValue, FromCss, ParseResult, ToCss, impl_css_enum, parse_integer_value,
};

impl_css_enum! {
  /// Represents the CSS `z-index` value for stacking order.
  #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
  pub enum ZIndex {
    /// Uses the default stacking level.
    #[default]
    Auto => "auto",
    ;
    /// Uses an explicit stacking level.
    Integer(i32) => &["<integer>"], parse_integer_value,
  }
  discrete
}

impl ZIndex {
  /// Returns the integer used to sort painting order.
  pub(crate) const fn painting_order_value(self) -> i32 {
    match self {
      Self::Auto => 0,
      Self::Integer(value) => value,
    }
  }
}

#[cfg(test)]
mod tests {
  use crate::style::{FromCssStr, ZIndex};

  #[test]
  fn parses_auto() {
    assert_eq!(ZIndex::from_css_str("auto"), Ok(ZIndex::Auto));
  }

  #[test]
  fn parses_integer() {
    assert_eq!(ZIndex::from_css_str("-3"), Ok(ZIndex::Integer(-3)));
  }
}
