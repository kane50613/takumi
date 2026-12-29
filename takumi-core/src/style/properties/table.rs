use std::fmt;

use cssparser::ParseError as CssParseError;
use cssparser::Parser;

use crate::style::{
  AbsoluteColor, Animatable, CssExpectedMessage, FromCss, Length, MakeComputed, NonNegative,
  ParseMode, ParseResult, SizingContext, SpacePair, ToCss, impl_css_enum,
};

/// Defines which side of the table a caption renders on.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub enum CaptionSide {
  /// The caption box renders above the table.
  #[default]
  Top,
  /// The caption box renders below the table.
  Bottom,
}

impl_css_enum!(
  CaptionSide,
  "top" => CaptionSide::Top,
  "bottom" => CaptionSide::Bottom
);

/// Defines whether adjacent table cell borders collapse onto one grid line.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub enum BorderCollapse {
  /// Every cell paints its own borders, kept apart by `border-spacing`.
  #[default]
  Separate,
  /// Adjacent borders resolve into a single shared border.
  Collapse,
}

impl_css_enum!(
  BorderCollapse,
  "separate" => BorderCollapse::Separate,
  "collapse" => BorderCollapse::Collapse
);

/// Defines whether a table cell with no content paints its borders and background.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub enum EmptyCells {
  /// Empty cells paint as any other.
  #[default]
  Show,
  /// Empty cells paint nothing, unless the table collapses its borders.
  Hide,
}

impl_css_enum!(
  EmptyCells,
  "show" => EmptyCells::Show,
  "hide" => EmptyCells::Hide
);

/// Defines how a table distributes its column widths.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub enum TableLayout {
  /// Column widths follow the content.
  #[default]
  Auto,
  /// Column widths come from the first row, and the rest share the space.
  Fixed,
}

impl_css_enum!(
  TableLayout,
  "auto" => TableLayout::Auto,
  "fixed" => TableLayout::Fixed
);

/// A `border-spacing` value of one or two non-negative lengths.
#[derive(Debug, Clone, PartialEq)]
pub struct BorderSpacing(pub SpacePair<Length>);

impl Default for BorderSpacing {
  fn default() -> Self {
    Self(SpacePair::from_single(Length::zero()))
  }
}

impl MakeComputed for BorderSpacing {
  fn make_computed(&mut self, sizing: &SizingContext) {
    self.0.make_computed(sizing);
  }
}

impl Animatable for BorderSpacing {
  fn interpolate(
    &mut self,
    from: &Self,
    to: &Self,
    progress: f32,
    sizing: &SizingContext,
    current_color: AbsoluteColor,
  ) {
    self
      .0
      .interpolate(&from.0, &to.0, progress, sizing, current_color);
  }
}

impl<'i> FromCss<'i> for BorderSpacing {
  const VALID_TOKENS: &'static [&'static str] = SpacePair::<Length>::VALID_TOKENS;
  const EXPECT_MESSAGE: CssExpectedMessage = CssExpectedMessage::OneOrTwoValues;

  fn from_css_in(input: &mut Parser<'i>, mode: ParseMode) -> ParseResult<'i, Self> {
    let SpacePair { x, y } = SpacePair::<Length>::from_css_in(input, mode)?;
    let spacing = |length: Length| {
      length
        .non_negative()
        .filter(|length| !matches!(length, Length::Auto | Length::Percentage(_)))
    };

    spacing(x)
      .zip(spacing(y))
      .map(|(x, y)| Self(SpacePair::from_pair(x, y)))
      .ok_or_else(CssParseError::unexpected_token)
  }
}

impl ToCss for BorderSpacing {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    self.0.to_css(dest)
  }
}

#[cfg(test)]
mod tests {
  use crate::style::{BorderSpacing, Length, SpacePair, values::traits::FromCssStr};

  #[test]
  fn border_spacing_takes_one_or_two_lengths() {
    assert_eq!(
      BorderSpacing::from_css_str("4px"),
      Ok(BorderSpacing(SpacePair::from_single(Length::Px(4.0))))
    );
    assert_eq!(
      BorderSpacing::from_css_str("4px 8px"),
      Ok(BorderSpacing(SpacePair::from_pair(
        Length::Px(4.0),
        Length::Px(8.0)
      )))
    );
  }

  #[test]
  fn border_spacing_rejects_what_its_grammar_forbids() {
    assert!(BorderSpacing::from_css_str("auto").is_err());
    assert!(BorderSpacing::from_css_str("5%").is_err());
    assert!(BorderSpacing::from_css_str("4px 5%").is_err());
    assert!(BorderSpacing::from_css_str("-4px").is_err());
    assert!(BorderSpacing::from_css_str("4px -8px").is_err());
  }
}
