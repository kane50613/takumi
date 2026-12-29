use cssparser::{ParseError as CssParseError, Parser, match_ignore_ascii_case};

use crate::style::{
  ComputedValue, FromCss, ParseMode, ParseResult, TextWrapMode, impl_css_enum,
  tw::TailwindPropertyParser,
};

/// Controls how whitespace should be handled.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub struct WhiteSpace {
  /// Controls whether text should be wrapped.
  pub text_wrap_mode: TextWrapMode,
  /// Controls how whitespace should be collapsed.
  pub white_space_collapse: WhiteSpaceCollapse,
}

impl ComputedValue for WhiteSpace {}

impl TailwindPropertyParser for WhiteSpace {
  fn parse_tw(token: &str) -> Option<Self> {
    match_ignore_ascii_case! {token,
      "normal" => Some(WhiteSpace::normal()),
      "nowrap" => Some(WhiteSpace::no_wrap()),
      "pre" => Some(WhiteSpace::pre()),
      "pre-wrap" => Some(WhiteSpace::pre_wrap()),
      "pre-line" => Some(WhiteSpace::pre_line()),
      _ => None,
    }
  }
}

impl WhiteSpace {
  /// Creates a `WhiteSpace` instance with `nowrap` behavior.
  const fn no_wrap() -> Self {
    Self {
      text_wrap_mode: TextWrapMode::NoWrap,
      white_space_collapse: WhiteSpaceCollapse::Collapse,
    }
  }

  /// Creates a `WhiteSpace` instance with `normal` behavior.
  pub const fn normal() -> Self {
    Self {
      text_wrap_mode: TextWrapMode::Wrap,
      white_space_collapse: WhiteSpaceCollapse::Collapse,
    }
  }

  /// Creates a `WhiteSpace` instance with `pre` behavior.
  pub const fn pre() -> Self {
    Self {
      text_wrap_mode: TextWrapMode::NoWrap,
      white_space_collapse: WhiteSpaceCollapse::Preserve,
    }
  }

  /// Creates a `WhiteSpace` instance with `pre-wrap` behavior.
  pub const fn pre_wrap() -> Self {
    Self {
      text_wrap_mode: TextWrapMode::Wrap,
      white_space_collapse: WhiteSpaceCollapse::Preserve,
    }
  }

  /// Creates a `WhiteSpace` instance with `pre-line` behavior.
  pub const fn pre_line() -> Self {
    Self {
      text_wrap_mode: TextWrapMode::Wrap,
      white_space_collapse: WhiteSpaceCollapse::PreserveBreaks,
    }
  }

  fn parse_keyword<'i>(input: &mut Parser<'i>) -> ParseResult<'i, WhiteSpace> {
    let ident = input.expect_ident()?;

    match_ignore_ascii_case! {&ident,
      "normal" => Ok(WhiteSpace::normal()),
      "pre" => Ok(WhiteSpace::pre()),
      "pre-wrap" => Ok(WhiteSpace::pre_wrap()),
      "pre-line" => Ok(WhiteSpace::pre_line()),
      _ => Err(CssParseError::unexpected_token())
    }
  }
}

impl<'i> FromCss<'i> for WhiteSpace {
  fn from_css_in(input: &mut Parser<'i>, _mode: ParseMode) -> ParseResult<'i, Self> {
    if let Ok(ident) = input.try_parse(WhiteSpace::parse_keyword) {
      return Ok(ident);
    }

    let mut text_wrap_mode = TextWrapMode::default();
    let mut white_space_collapse = WhiteSpaceCollapse::default();

    while !input.is_exhausted() {
      if let Ok(value) = input.try_parse(TextWrapMode::from_css) {
        text_wrap_mode = value;
        continue;
      }

      if let Ok(value) = input.try_parse(WhiteSpaceCollapse::from_css) {
        white_space_collapse = value;
        continue;
      }

      return Err(input.new_error_for_next_token());
    }

    Ok(WhiteSpace {
      text_wrap_mode,
      white_space_collapse,
    })
  }

  const VALID_TOKENS: &'static [&'static str] = &[
    "normal",
    "pre",
    "pre-wrap",
    "pre-line",
    "<text-wrap-mode>",
    "<white-space-collapse>",
  ];
}

/// Controls how whitespace should be collapsed.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub enum WhiteSpaceCollapse {
  /// Preserve whitespace as is—spaces and tabs are not collapsed.
  Preserve,
  /// Collapse whitespace—spaces and tabs are collapsed.
  #[default]
  Collapse,
  /// Preserve spaces and remove breaks.
  PreserveSpaces,
  /// Preserve breaks and collapse spaces.
  PreserveBreaks,
  /// Preserve whitespace, with a soft wrap opportunity after every preserved space.
  BreakSpaces,
}

impl_css_enum!(
  WhiteSpaceCollapse,
  "preserve" => WhiteSpaceCollapse::Preserve,
  "collapse" => WhiteSpaceCollapse::Collapse,
  "preserve-spaces" => WhiteSpaceCollapse::PreserveSpaces,
  "preserve-breaks" => WhiteSpaceCollapse::PreserveBreaks,
  "break-spaces" => WhiteSpaceCollapse::BreakSpaces,
);

impl WhiteSpaceCollapse {
  /// Blink's `ShouldPreserveWhiteSpaces`.
  pub(crate) fn should_preserve_white_spaces(self) -> bool {
    matches!(
      self,
      Self::Preserve | Self::PreserveSpaces | Self::BreakSpaces
    )
  }

  /// Blink's `ShouldCollapseWhiteSpaces`.
  pub(crate) fn should_collapse_white_spaces(self) -> bool {
    !self.should_preserve_white_spaces()
  }

  /// Blink's `ShouldPreserveBreaks`.
  pub(crate) fn should_preserve_breaks(self) -> bool {
    matches!(
      self,
      Self::Preserve | Self::PreserveBreaks | Self::BreakSpaces
    )
  }

  /// Blink's `ShouldBreakSpaces`.
  pub(crate) fn should_break_spaces(self) -> bool {
    self == Self::BreakSpaces
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::style::FromCssStr;

  #[test]
  fn test_parse_white_space_no_wrap() {
    assert_eq!(
      WhiteSpace::from_css_str("nowrap"),
      Ok(WhiteSpace::no_wrap())
    );
  }
}
