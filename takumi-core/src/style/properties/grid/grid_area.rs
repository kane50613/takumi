use cssparser::Parser;

use crate::style::{FromCss, GridPlacement, ParseMode, ParseResult, unexpected_token};

/// Represents the `grid-area` shorthand.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct GridArea {
  /// The grid row start line.
  pub row_start: GridPlacement,
  /// The grid column start line.
  pub column_start: GridPlacement,
  /// The grid row end line.
  pub row_end: GridPlacement,
  /// The grid column end line.
  pub column_end: GridPlacement,
}

impl<'i> FromCss<'i> for GridArea {
  const VALID_TOKENS: &'static [&'static str] = &["auto", "span", "<ident>", "<number>"];

  fn from_css_in(input: &mut Parser<'i>, _mode: ParseMode) -> ParseResult<'i, Self> {
    let row_start = GridPlacement::from_css(input)?;
    let column_start = row_start.following(input)?;
    let row_end = row_start.following(input)?;
    let column_end = column_start.following(input)?;
    if !input.is_exhausted() {
      return Err(unexpected_token!(input.next()?,));
    }

    Ok(Self {
      row_start,
      column_start,
      row_end,
      column_end,
    })
  }
}
