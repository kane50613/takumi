use std::fmt;

use crate::style::{
  AbsoluteColor, Animatable, CssExpectedMessage, FromCss, Length, MakeComputed, NonNegative,
  Overflow, ParseMode, ParseResult, SizingContext, ToCss,
};
use cssparser::Parser;

/// A pair of values for horizontal and vertical axes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpacePair<T> {
  /// The horizontal value.
  pub x: T,
  /// The vertical value.
  pub y: T,
}

impl<T: Default> Default for SpacePair<T> {
  fn default() -> Self {
    Self::from_pair(T::default(), T::default())
  }
}

impl<'i, T: Clone + FromCss<'i>> FromCss<'i> for SpacePair<T> {
  fn from_css_in(input: &mut Parser<'i>, mode: ParseMode) -> ParseResult<'i, Self> {
    let first = T::from_css_in(input, mode)?;
    if let Ok(second) = input.try_parse(|input| T::from_css_in(input, mode)) {
      Ok(Self::from_pair(first, second))
    } else {
      Ok(Self::from_pair(first.clone(), first))
    }
  }

  const EXPECT_MESSAGE: CssExpectedMessage = CssExpectedMessage::OneOrTwoValues;

  const VALID_TOKENS: &'static [&'static str] = T::VALID_TOKENS;
}

impl<T: Clone> SpacePair<T> {
  /// Create a new [`SpacePair`] from a single value.
  #[inline]
  pub fn from_single(value: T) -> Self {
    Self::from_pair(value.clone(), value)
  }
}

impl<T> SpacePair<T> {
  /// Create a new [`SpacePair`] from a pair of values.
  #[inline]
  pub(crate) const fn from_pair(x: T, y: T) -> Self {
    Self { x, y }
  }
}

impl<T: MakeComputed> MakeComputed for SpacePair<T> {
  fn make_computed(&mut self, sizing: &SizingContext) {
    self.x.make_computed(sizing);
    self.y.make_computed(sizing);
  }
}

impl<T: Animatable> Animatable for SpacePair<T> {
  fn missing_value() -> Option<Self> {
    Some(Self::from_pair(T::missing_value()?, T::missing_value()?))
  }

  fn interpolate(
    &mut self,
    from: &Self,
    to: &Self,
    progress: f32,
    sizing: &SizingContext,
    current_color: AbsoluteColor,
  ) {
    self
      .x
      .interpolate(&from.x, &to.x, progress, sizing, current_color);
    self
      .y
      .interpolate(&from.y, &to.y, progress, sizing, current_color);
  }
}

impl SpacePair<Overflow> {
  /// Whether either axis clips content (not `visible`).
  pub(crate) fn should_clip_content(&self) -> bool {
    self.x != Overflow::Visible || self.y != Overflow::Visible
  }
}

/// A pair of values for horizontal and vertical border radii.
type BorderRadiusPair = SpacePair<Length>;

impl BorderRadiusPair {
  /// Resolves both radii to non-negative pixels against the border box.
  pub fn to_px(self, sizing: &SizingContext, width: f32, height: f32) -> SpacePair<f32> {
    SpacePair::from_pair(
      self.x.to_px(sizing, width).max(0.0),
      self.y.to_px(sizing, height).max(0.0),
    )
  }
}

impl<T: ToCss> ToCss for SpacePair<T> {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    self.x.to_css(dest)?;
    dest.write_str(" ")?;
    self.y.to_css(dest)
  }
}

impl<T: NonNegative> NonNegative for SpacePair<T> {
  fn non_negative(self) -> Option<Self> {
    Some(Self::from_pair(
      self.x.non_negative()?,
      self.y.non_negative()?,
    ))
  }

  fn clamp_interpolated(&mut self) {
    self.x.clamp_interpolated();
    self.y.clamp_interpolated();
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::style::FromCssStr;

  #[test]
  fn test_parse_space_pair_length() {
    for (css, expected) in [
      ("10px", SpacePair::from_single(Length::Px(10.0))),
      (
        "10px 20px",
        SpacePair::from_pair(Length::Px(10.0), Length::Px(20.0)),
      ),
      ("auto", SpacePair::from_single(Length::Auto)),
    ] {
      assert_eq!(
        SpacePair::<Length>::from_css_str(css),
        Ok(expected),
        "failed for {css}"
      );
    }
  }

  #[test]
  fn test_space_pair_length_round_trip() {
    for css in ["10px", "10px 20px", "auto"] {
      let parsed = SpacePair::<Length>::from_css_str(css).unwrap();
      let reparsed = SpacePair::<Length>::from_css_str(&parsed.to_css_string()).unwrap();
      assert_eq!(parsed, reparsed, "failed for {css}");
    }
  }

  #[test]
  fn test_parse_space_pair_length_invalid() {
    assert!(SpacePair::<Length>::from_css_str("10xyz").is_err());
    assert!(SpacePair::<Length>::from_css_str("\"foo\"").is_err());
  }
}
