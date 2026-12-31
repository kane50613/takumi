use std::fmt;

use cssparser::{Parser, Token};

use crate::style::{
  ComputedValue, FromCss, InterpolationContext, ParseResult, ToCss, ValueParser, lerp,
  unexpected_token,
};

/// Controls the width/stretch of text rendering.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FontStretch(f32);

impl Default for FontStretch {
  fn default() -> Self {
    Self::NORMAL
  }
}

impl ComputedValue for FontStretch {
  const IS_DISCRETE: bool = false;

  fn between(from: &Self, to: &Self, at: &InterpolationContext<'_>) -> Self {
    FontStretch::from_percentage(lerp(from.percentage(), to.percentage(), at.progress))
  }
}

impl FontStretch {
  const NORMAL: Self = Self(1.0);
  #[cfg(test)]
  const CONDENSED: Self = Self(0.75);
  #[cfg(test)]
  const EXPANDED: Self = Self(1.25);
  const KEYWORDS: &[(&str, Self)] = &[
    ("normal", Self::NORMAL),
    ("ultra-condensed", Self(0.5)),
    ("extra-condensed", Self(0.625)),
    ("condensed", Self(0.75)),
    ("semi-condensed", Self(0.875)),
    ("semi-expanded", Self(1.125)),
    ("expanded", Self(1.25)),
    ("extra-expanded", Self(1.5)),
    ("ultra-expanded", Self(2.0)),
  ];

  /// The stretch as a fraction where `1.0` is normal.
  pub fn percentage(self) -> f32 {
    self.0
  }

  /// Builds from a fraction where `1.0` is normal.
  pub(crate) fn from_percentage(value: f32) -> Self {
    Self(value.max(0.0))
  }
}

impl<'i> FromCss<'i> for FontStretch {
  fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    if let Ok(value) = input.try_parse(Parser::expect_percentage) {
      return Ok(Self::from_percentage(value));
    }
    let ident = input.expect_ident()?;
    Self::KEYWORDS
      .iter()
      .find_map(|&(kw, val)| ident.eq_ignore_ascii_case(kw).then_some(val))
      .ok_or_else(|| unexpected_token!(&Token::Ident(ident.to_owned())))
  }

  const VALID_TOKENS: &'static [&'static str] = &[
    "normal",
    "ultra-condensed",
    "extra-condensed",
    "condensed",
    "semi-condensed",
    "semi-expanded",
    "expanded",
    "extra-expanded",
    "ultra-expanded",
    "<percentage>",
  ];
}

impl ToCss for FontStretch {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    if let Some((kw, _)) = Self::KEYWORDS.iter().find(|(_, val)| val == self) {
      return dest.write_str(kw);
    }
    write!(dest, "{percentage}%", percentage = self.0 * 100.0)
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::style::FromCssStr;

  #[test]
  fn test_parse_font_stretch_keywords() {
    assert_eq!(
      FontStretch::from_css_str("condensed"),
      Ok(FontStretch::CONDENSED)
    );
    assert_eq!(
      FontStretch::from_css_str("expanded"),
      Ok(FontStretch::EXPANDED)
    );
    assert_eq!(FontStretch::from_css_str("normal"), Ok(FontStretch::NORMAL));
  }

  #[test]
  fn test_parse_font_stretch_percentage() {
    assert_eq!(FontStretch::from_css_str("75%"), Ok(FontStretch::CONDENSED));
  }
}
