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
    Alphabetic => "alphabetic",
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
    if over == TextEdge::Alphabetic {
      return Ok(Self {
        over: TextEdge::Text,
        alphabetic: true,
      });
    }
    let alphabetic = input
      .try_parse(|p| p.expect_ident_matching("alphabetic"))
      .is_ok();
    if !alphabetic {
      let _ = input.try_parse(|p| p.expect_ident_matching("text"));
    }
    Ok(Self { over, alphabetic })
  }
}

impl ToCss for TextBoxEdge {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    if !self.alphabetic {
      return self.over.to_css(dest);
    }
    if self.over != TextEdge::Text {
      self.over.to_css(dest)?;
      dest.write_char(' ')?;
    }
    dest.write_str("alphabetic")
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
