use cssparser::Parser;

use crate::style::{
  ColorInput, ComputedValue, FromCss, Length, ParseMode, ParseResult, SizingContext,
};

/// A `text-stroke` value, its `color` the element's when absent.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct TextStroke {
  /// Stroke width.
  pub width: Length,
  /// Optional stroke color.
  pub color: Option<ColorInput>,
}

impl<'i> FromCss<'i> for TextStroke {
  fn from_css_in(input: &mut Parser<'i>, mode: ParseMode) -> ParseResult<'i, Self> {
    let width = Length::from_css_in(input, mode)?;
    let color = input.try_parse(ColorInput::from_css).ok();

    Ok(TextStroke { width, color })
  }

  const VALID_TOKENS: &'static [&'static str] = &["<length>", "<color>"];
}

impl ComputedValue for TextStroke {
  fn make_computed(&mut self, sizing: &SizingContext) {
    self.width.make_computed(sizing);
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::style::FromCssStr;

  #[test]
  fn test_parse_text_stroke() {
    for (css, expected) in [
      (
        "2px",
        TextStroke {
          width: Length::Px(2.0),
          color: None,
        },
      ),
      (
        "2px red",
        TextStroke {
          width: Length::Px(2.0),
          color: Some(ColorInput::named("red")),
        },
      ),
      (
        "1em",
        TextStroke {
          width: Length::Em(1.0),
          color: None,
        },
      ),
    ] {
      assert_eq!(
        TextStroke::from_css_str(css),
        Ok(expected),
        "failed for {css}"
      );
    }
  }

  #[test]
  fn test_parse_text_stroke_invalid() {
    assert!(TextStroke::from_css_str("bogus").is_err());
    assert!(TextStroke::from_css_str("\"2px\"").is_err());
  }
}
