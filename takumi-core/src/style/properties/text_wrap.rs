use typed_builder::TypedBuilder;

use crate::style::{ComputedValue, impl_css_enum, values::grammar::css_value};

/// Controls how text should be wrapped.
/// Construct with [`TextWrap::builder`].
#[derive(Debug, Clone, Copy, PartialEq, Default, TypedBuilder)]
#[builder(field_defaults(default))]
#[non_exhaustive]
pub struct TextWrap {
  /// Controls whether text should be wrapped.
  pub mode: TextWrapMode,
  /// Controls the style of text wrapping.
  pub style: TextWrapStyle,
}

impl ComputedValue for TextWrap {}

// text-wrap: <text-wrap-mode> || <text-wrap-style>
css_value! {
  TextWrap: Repeated {
    mode: TextWrapMode => "<text-wrap-mode>",
    style: TextWrapStyle => "<text-wrap-style>",
  }
}

impl_css_enum! {
  /// Controls whether text should be wrapped.
  #[derive(Debug, Clone, Copy, PartialEq, Default)]
  #[non_exhaustive]
  pub enum TextWrapMode {
    /// Text is wrapped across lines at appropriate characters to minimize overflow.
    #[default]
    Wrap => "wrap",
    /// Text does not wrap across lines. It will overflow its containing element rather than breaking onto a new line.
    NoWrap => "nowrap",
  }
}

impl TextWrapMode {
  /// Blink's `ShouldWrapLine`.
  pub(crate) fn should_wrap_line(self) -> bool {
    self != Self::NoWrap
  }
}

impl_css_enum! {
  /// Controls the style of text wrapping.
  #[derive(Debug, Clone, Copy, PartialEq, Default)]
  #[non_exhaustive]
  pub enum TextWrapStyle {
    /// Text is wrapped in the default way.
    #[default]
    Auto => "auto",
    /// Use binary search to find the minimum width that maintains the same number of lines.
    Balance => "balance",
    /// Try to avoid orphans (single short words on the last line) by adjusting line breaks.
    Pretty => "pretty",
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::style::{FromCssStr, ToCss};

  #[test]
  fn test_parse_text_wrap() {
    for (css, expected) in [
      (
        "wrap",
        TextWrap {
          mode: TextWrapMode::Wrap,
          style: TextWrapStyle::Auto,
        },
      ),
      (
        "balance",
        TextWrap {
          mode: TextWrapMode::Wrap,
          style: TextWrapStyle::Balance,
        },
      ),
      (
        "nowrap pretty",
        TextWrap {
          mode: TextWrapMode::NoWrap,
          style: TextWrapStyle::Pretty,
        },
      ),
    ] {
      assert_eq!(
        TextWrap::from_css_str(css),
        Ok(expected),
        "failed for {css}"
      );
    }
  }

  #[test]
  fn test_text_wrap_sub_enums_round_trip() {
    for css in ["wrap", "nowrap"] {
      let parsed = TextWrapMode::from_css_str(css).unwrap();
      let reparsed = TextWrapMode::from_css_str(&parsed.to_css_string()).unwrap();
      assert_eq!(parsed, reparsed, "failed for {css}");
    }
    for css in ["auto", "balance", "pretty"] {
      let parsed = TextWrapStyle::from_css_str(css).unwrap();
      let reparsed = TextWrapStyle::from_css_str(&parsed.to_css_string()).unwrap();
      assert_eq!(parsed, reparsed, "failed for {css}");
    }
  }

  #[test]
  fn test_parse_text_wrap_invalid() {
    assert!(TextWrap::from_css_str("bogus").is_err());
    assert!(TextWrap::from_css_str("123").is_err());
  }
}
