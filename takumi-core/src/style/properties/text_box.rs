use crate::style::{ComputedValue, FromCss, ParseResult, ToCss, ValueParser, impl_css_enum};
use std::fmt;

impl_css_enum! {
  /// Which edges of the first and last formatted lines to trim.
  #[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
  pub enum TextBoxTrim {
    /// Keep the full line height.
    #[default]
    None => "none",
    /// Trim above the first line.
    Start => "trim-start",
    /// Trim below the last line.
    End => "trim-end",
    /// Trim both edges.
    Both => "trim-both",
  }
}

impl_css_enum! {
  #[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
  pub(crate) enum TextEdge {
    #[default]
    Auto => "auto",
    Text => "text",
    Cap => "cap",
    Ex => "ex",
  }
}

/// The font metrics used at the two edges of a horizontal text box.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct TextBoxEdge {
  pub(crate) over: TextEdge,
  pub(crate) alphabetic: bool,
}

impl ComputedValue for TextBoxEdge {}
impl<'i> FromCss<'i> for TextBoxEdge {
  const VALID_TOKENS: &'static [&'static str] = TextEdge::VALID_TOKENS;

  fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    let over = TextEdge::from_css_in(input)?;
    if over == TextEdge::Auto {
      return Ok(Self::default());
    }
    let alphabetic = input
      .try_parse(|p| p.expect_ident_matching("alphabetic"))
      .is_ok();
    if !alphabetic {
      let text = input.try_parse(|p| p.expect_ident_matching("text"));
      if over != TextEdge::Text {
        text?;
      }
    }
    Ok(Self { over, alphabetic })
  }
}

impl ToCss for TextBoxEdge {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    self.over.to_css(dest)?;
    match (self.over, self.alphabetic) {
      (_, true) => dest.write_str(" alphabetic"),
      (TextEdge::Cap | TextEdge::Ex, false) => dest.write_str(" text"),
      (TextEdge::Auto | TextEdge::Text, false) => Ok(()),
    }
  }
}

/// The `text-box` shorthand.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct TextBox {
  /// The sides to trim.
  pub trim: TextBoxTrim,
  /// The edges to trim to.
  pub edge: TextBoxEdge,
}

impl ComputedValue for TextBox {}
impl<'i> FromCss<'i> for TextBox {
  const VALID_TOKENS: &'static [&'static str] = &["normal", "<text-box-trim>", "<text-box-edge>"];

  fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    if input
      .try_parse(|p| p.expect_ident_matching("normal"))
      .is_ok()
    {
      return Ok(Self::default());
    }
    if let Ok(trim) = input.try_value(TextBoxTrim::from_css_in) {
      return Ok(Self {
        trim,
        edge: input
          .try_value(TextBoxEdge::from_css_in)
          .unwrap_or_default(),
      });
    }
    Ok(Self {
      edge: TextBoxEdge::from_css_in(input)?,
      trim: input
        .try_value(TextBoxTrim::from_css_in)
        .unwrap_or(TextBoxTrim::Both),
    })
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::style::FromCssStr;

  #[test]
  fn reads_and_writes_edges_as_browsers_do() {
    for (css, written) in [
      ("auto", "auto"),
      ("text", "text"),
      ("text text", "text"),
      ("cap text", "cap text"),
      ("text alphabetic", "text alphabetic"),
      ("ex alphabetic", "ex alphabetic"),
    ] {
      let edge = TextBoxEdge::from_css_str(css).unwrap();
      assert_eq!(edge.to_css_string(), written);
    }
    for css in ["cap", "ex", "alphabetic", "cap ex"] {
      assert!(TextBoxEdge::from_css_str(css).is_err(), "{css}");
    }
  }
}
