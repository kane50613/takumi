use std::fmt;

use crate::style::{
  ComputedValue, FromCss, Length, ParseMode, ParseResult, ToCss, impl_length_variant,
  tw::{Namespace, TailwindPropertyParser},
};
use cssparser::{Parser, match_ignore_ascii_case};

crate::style::impl_css_enum! {
  [value_first]
  /// Represents a `width`/`height` value: a `<length-percentage>`, `auto`, or a CSS Sizing Level 3
  /// keyword. `fit-content(<length-percentage>)` is invalid here, as Chrome leaves it to grid tracks.
  #[derive(Debug, Clone, PartialEq)]
  #[non_exhaustive]
  pub enum Size {
    /// `min-content`: the largest minimum content contribution.
    MinContent => "min-content",
    /// `max-content`: the size that takes no soft wrap opportunity.
    MaxContent => "max-content",
    /// `fit-content`: `max(min-content, min(max-content, stretch))`.
    FitContent => "fit-content",
    /// `stretch`: the size the box takes when it fills the available space.
    Stretch => "stretch",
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
  pub fn as_length(&self) -> Option<Length> {
    match self {
      Self::Length(length) => Some(length.clone()),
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

impl TailwindPropertyParser for Size {
  const NAMESPACES: &'static [Namespace] = Length::NAMESPACES;

  fn parse_tw(token: &str) -> Option<Self> {
    match_ignore_ascii_case! {token,
      "min" => return Some(Self::MinContent),
      "max" => return Some(Self::MaxContent),
      "fit" => return Some(Self::FitContent),
      _ => {}
    }

    Length::parse_tw(token).map(Self::Length)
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

    // Chrome leaves `fit-content()` to grid tracks.
    assert!(Size::from_css_str("fit-content(20rem)").is_err());
    assert!(Size::from_css_str("fit-content(50%)").is_err());
    assert!(Size::from_css_str("content").is_err());
  }

  #[test]
  fn parses_the_tailwind_keywords() {
    assert_eq!(Size::parse_tw("min"), Some(Size::MinContent));
    assert_eq!(Size::parse_tw("max"), Some(Size::MaxContent));
    assert_eq!(Size::parse_tw("fit"), Some(Size::FitContent));
    assert_eq!(
      Size::parse_tw("full"),
      Some(Size::Length(Length::Percentage(100.0)))
    );
  }
}
