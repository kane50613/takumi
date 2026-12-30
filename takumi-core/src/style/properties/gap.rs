use std::{borrow::Cow, fmt};

use crate::style::{
  ComputedValue, FromCss, InterpolationContext, Length, ParseResult, ToCss, impl_css_enum,
};

impl_css_enum! {
  /// Represents the `column-gap`/`row-gap` value: either `normal` (computes to `0`) or a [`Length`].
  #[derive(Debug, Clone, PartialEq, Default)]
  pub enum Gap {
    /// No explicit gap; computes to `0`.
    #[default]
    Normal => "normal",
    ;
    /// A concrete gap length.
    Length(Length) => &["<length>"], Length::from_css_non_negative,
  }
  {
    fn between(from: &Self, to: &Self, at: &InterpolationContext<'_>) -> Self {
      match (from, to) {
        (Self::Normal, Self::Normal) => Self::Normal,
        _ => Self::Length(at.between(&*from.to_length(), &*to.to_length())),
      }
    }
  }
}

impl From<Length> for Gap {
  fn from(length: Length) -> Self {
    Self::Length(length)
  }
}

impl Gap {
  /// The gap as a length, with `normal` as `0`.
  fn to_length(&self) -> Cow<'_, Length> {
    match self {
      Self::Normal => Cow::Owned(Length::zero()),
      Self::Length(length) => Cow::Borrowed(length),
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::style::FromCssStr;

  #[test]
  fn parses_normal() {
    assert_eq!(Gap::from_css_str("normal"), Ok(Gap::Normal));
  }

  #[test]
  fn parses_length() {
    assert_eq!(Gap::from_css_str("10px"), Ok(Gap::Length(Length::Px(10.0))));
  }

  #[test]
  fn round_trips_to_css() {
    let mut buf = String::new();
    Gap::Normal.to_css(&mut buf).unwrap();
    assert_eq!(buf, "normal");

    let mut buf = String::new();
    Gap::Length(Length::Px(10.0)).to_css(&mut buf).unwrap();
    assert_eq!(buf, "10px");
  }
}
