use std::fmt;

use crate::style::{
  ComputedValue, FromCss, Length, ParseMode, ParseResult, ToCss, impl_length_variant,
};
use cssparser::Parser;

crate::style::impl_css_enum! {
  /// Represents the `max-width`/`max-height` value: either `none` (unbounded) or a [`Length`].
  #[derive(Debug, Clone, PartialEq, Default)]
  pub enum MaxSize {
    /// No maximum; the box is unbounded on this axis.
    #[default]
    None => "none" | "auto",
    ;
    /// A concrete maximum length.
    Length(Length) => &["<length>"],
  }
}

impl MaxSize {
  /// The maximum as a [`Length`], or `None` for `none`.
  pub(crate) fn as_length(&self) -> Option<Length> {
    match self {
      Self::Length(length) => Some(length.clone()),
      Self::None => None,
    }
  }
}

impl_length_variant!(NonNegative for MaxSize);

impl From<Length> for MaxSize {
  fn from(length: Length) -> Self {
    Self::Length(length)
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::style::FromCssStr;

  #[test]
  fn parses_none() {
    assert_eq!(MaxSize::from_css_str("none"), Ok(MaxSize::None));
  }

  #[test]
  fn parses_auto_as_none() {
    assert_eq!(MaxSize::from_css_str("auto"), Ok(MaxSize::None));
  }

  #[test]
  fn parses_length() {
    assert_eq!(
      MaxSize::from_css_str("10px"),
      Ok(MaxSize::Length(Length::Px(10.0)))
    );
  }

  #[test]
  fn round_trips_to_css() {
    let mut buf = String::new();
    MaxSize::None.to_css(&mut buf).unwrap();
    assert_eq!(buf, "none");

    let mut buf = String::new();
    MaxSize::Length(Length::Px(10.0)).to_css(&mut buf).unwrap();
    assert_eq!(buf, "10px");
  }
}
