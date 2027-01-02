use std::fmt;

use crate::style::{ComputedValue, FromCss, Length, ParseResult, ToCss, impl_length_variant};

crate::style::impl_css_enum! {
  [value_first]
  /// Represents a `width`/`height` value: a `<length-percentage>`, `auto`, or a CSS Sizing Level 3
  /// keyword. `fit-content(<length-percentage>)` is invalid here, as Chrome leaves it to grid tracks.
  #[derive(Debug, Clone, PartialEq)]
  #[non_exhaustive]
  pub enum Size {
    /// `min-content`: the largest minimum content contribution.
    MinContent => "min-content" | "-webkit-min-content" | "-moz-min-content",
    /// `max-content`: the size that takes no soft wrap opportunity.
    MaxContent => "max-content" | "-webkit-max-content" | "-moz-max-content",
    /// `fit-content`: `max(min-content, min(max-content, stretch))`.
    FitContent => "fit-content" | "-webkit-fit-content" | "-moz-fit-content",
    /// `stretch`: the size the box takes when it fills the available space.
    Stretch => "stretch" | "-webkit-fill-available" | "-moz-available",
    ;
    /// A `<length-percentage>` or `auto`.
    Length(Length) => &["<length>"],
  }
}

impl Default for Size {
  fn default() -> Self {
    Self::auto()
  }
}

impl Size {
  /// An automatic size.
  pub const fn auto() -> Self {
    Self::Length(Length::Auto)
  }

  /// A zero length.
  pub const fn zero() -> Self {
    Self::Length(Length::zero())
  }

  /// Whether the value leaves the size to the layout algorithm.
  pub fn is_auto(&self) -> bool {
    matches!(self, Self::Length(Length::Auto))
  }

  /// The length this value carries, if it is one.
  pub fn as_length(&self) -> Option<&Length> {
    match self {
      Self::Length(length) => Some(length),
      _ => None,
    }
  }
}

impl_length_variant!(NonNegative for Size);

impl From<Length> for Size {
  fn from(length: Length) -> Self {
    Self::Length(length)
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::style::FromCssStr;

  #[test]
  fn parses_lengths_and_auto() {
    for (css, expected) in [
      ("auto", Size::Length(Length::Auto)),
      ("100px", Size::Length(Length::Px(100.0))),
      ("50%", Size::Length(Length::Percentage(50.0))),
    ] {
      let parsed = Size::from_css_str(css).unwrap();

      assert_eq!(parsed, expected, "{css}");
      assert_eq!(parsed.to_css_string(), css);
    }
  }

  #[test]
  fn parses_the_sizing_keywords() {
    for (css, expected) in [
      ("min-content", Size::MinContent),
      ("max-content", Size::MaxContent),
      ("fit-content", Size::FitContent),
      ("stretch", Size::Stretch),
    ] {
      let parsed = Size::from_css_str(css).unwrap();

      assert_eq!(parsed, expected, "{css}");
      assert_eq!(parsed.to_css_string(), css);
    }

    for (css, expected) in [
      ("-webkit-min-content", Size::MinContent),
      ("-moz-min-content", Size::MinContent),
      ("-webkit-max-content", Size::MaxContent),
      ("-moz-max-content", Size::MaxContent),
      ("-webkit-fit-content", Size::FitContent),
      ("-moz-fit-content", Size::FitContent),
      ("-webkit-fill-available", Size::Stretch),
      ("-moz-available", Size::Stretch),
    ] {
      assert_eq!(Size::from_css_str(css), Ok(expected), "{css}");
    }

    // Chrome leaves `fit-content()` to grid tracks.
    assert!(Size::from_css_str("fit-content(20rem)").is_err());
    assert!(Size::from_css_str("fit-content(50%)").is_err());
    assert!(Size::from_css_str("content").is_err());
  }
}
