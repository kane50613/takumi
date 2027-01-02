use std::{fmt, sync::Arc};

use cssparser::{Parser, Token};

use crate::style::{
  ComputedValue, FromCss, Holds, InterpolationContext, ParseResult, ToCss, ValueParser, lerp,
  parse_comma_separated, unexpected_token,
};

/// A 4-byte OpenType tag (for example `wght`, `liga`).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Tag([u8; 4]);

impl Tag {
  /// Creates a tag from a 4-byte array.
  pub const fn new(bytes: &[u8; 4]) -> Self {
    Self(*bytes)
  }

  /// Returns this tag as 4 bytes.
  pub const fn to_bytes(self) -> [u8; 4] {
    self.0
  }

  /// Parses a tag from a 4-character ASCII string, matching the OpenType tag grammar
  /// (printable ASCII or space in every position).
  fn parse(s: &str) -> Option<Self> {
    let bytes = s.as_bytes();
    if bytes.len() != 4 || !bytes.iter().all(|b| b.is_ascii_graphic() || *b == b' ') {
      return None;
    }
    Some(Self([bytes[0], bytes[1], bytes[2], bytes[3]]))
  }

  pub(crate) fn into_harfrust(self) -> harfrust::Tag {
    harfrust::Tag::new(&self.0)
  }
}

impl fmt::Display for Tag {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    let s = std::str::from_utf8(&self.0).unwrap_or("????");
    f.write_str(s)
  }
}

/// An OpenType feature or variation axis and its CSS value.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct FontSetting<T> {
  /// The four-byte OpenType tag.
  pub tag: Tag,
  /// The feature selector or variation coordinate.
  pub value: T,
}

impl<T> FontSetting<T> {
  /// Creates a setting for the given tag.
  pub const fn new(tag: Tag, value: T) -> Self {
    Self { tag, value }
  }
}

/// A setting in `font-feature-settings`.
pub type FontFeature = FontSetting<u16>;
/// A setting in `font-variation-settings`.
pub type FontVariation = FontSetting<f32>;

pub(crate) type FontFeatureSettings = Arc<[FontFeature]>;
pub(crate) type FontVariationSettings = Arc<[FontVariation]>;

impl FontFeature {
  pub(crate) fn into_harfrust(self) -> harfrust::Feature {
    harfrust::Feature::new(self.tag.into_harfrust(), u32::from(self.value), ..)
  }
}

impl<T: SettingValue> ComputedValue for Arc<[FontSetting<T>]> {
  const IS_DISCRETE: bool = T::IS_DISCRETE;

  fn list_bytes(&self, held: &mut Holds) -> usize {
    held.owned(self, |_, _| 0)
  }

  fn between(from: &Self, to: &Self, at: &InterpolationContext<'_>) -> Self {
    T::interpolate_settings(from, to, at)
  }
}

pub(crate) trait SettingValue: Sized + Copy {
  const IS_DISCRETE: bool = true;

  fn parse<'i>(input: &mut Parser<'i>) -> ParseResult<'i, Self>;

  fn interpolate_settings(
    from: &Arc<[FontSetting<Self>]>,
    to: &Arc<[FontSetting<Self>]>,
    at: &InterpolationContext<'_>,
  ) -> Arc<[FontSetting<Self>]> {
    at.discrete(from, to)
  }
}

impl SettingValue for f32 {
  const IS_DISCRETE: bool = false;

  fn parse<'i>(input: &mut Parser<'i>) -> ParseResult<'i, Self> {
    Ok(input.expect_number()?)
  }

  fn interpolate_settings(
    from: &Arc<[FontSetting<Self>]>,
    to: &Arc<[FontSetting<Self>]>,
    at: &InterpolationContext<'_>,
  ) -> Arc<[FontSetting<Self>]> {
    if from.len() != to.len() || !to.iter().all(|b| from.iter().any(|a| a.tag == b.tag)) {
      return at.discrete(from, to);
    }
    let mut out = Vec::with_capacity(from.len());
    for a in from.iter() {
      let Some(b) = to.iter().find(|b| b.tag == a.tag) else {
        return at.discrete(from, to);
      };
      out.push(FontSetting::new(a.tag, lerp(a.value, b.value, at.progress)));
    }
    out.into()
  }
}

impl SettingValue for u16 {
  fn parse<'i>(input: &mut Parser<'i>) -> ParseResult<'i, Self> {
    if input.is_exhausted() {
      return Ok(1);
    }
    match input.next()? {
      Token::Ident(st) if st.as_ref() == "on" => Ok(1),
      Token::Ident(st) if st.as_ref() == "off" => Ok(0),
      Token::Number {
        value, int_value, ..
      } => Ok(int_value.map(|v| v as u16).unwrap_or(*value as u16)),
      token => Err(unexpected_token!(FontFeatureSettings, token)),
    }
  }
}

impl<'i, T: SettingValue> FromCss<'i> for Arc<[FontSetting<T>]> {
  const VALID_TOKENS: &'static [&'static str] = &["normal", "<string>"];

  fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    if input
      .try_parse(|input| input.expect_ident_matching("normal"))
      .is_ok()
    {
      return Ok(Arc::new([]));
    }
    parse_comma_separated(input, |input| {
      let token = input.next()?;
      let Token::QuotedString(name) = token else {
        return Err(unexpected_token!(token));
      };
      let tag = Tag::parse(name).ok_or_else(|| unexpected_token!(token))?;
      Ok(FontSetting::new(tag, T::parse(input)?))
    })
    .map(Into::into)
  }
}

impl<T: fmt::Display> ToCss for FontSetting<T> {
  const EMPTY_LIST_KEYWORD: Option<&'static str> = Some("normal");

  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    write!(dest, "\"{}\" {}", self.tag, self.value)
  }
}
#[cfg(test)]
mod features {
  use super::*;
  use crate::style::FromCssStr;

  #[test]
  fn empty_settings_serialize_as_normal() {
    assert_eq!(FontFeatureSettings::default().to_css_string(), "normal");
    assert_eq!(
      FontFeatureSettings::from_css_str("normal")
        .unwrap()
        .to_css_string(),
      "normal"
    );
  }
}
#[cfg(test)]
mod variations {
  use super::*;
  use crate::style::FromCssStr;

  #[test]
  fn test_parse_font_variation_settings() {
    for (css, expected) in [
      ("normal", Arc::new([]) as FontVariationSettings),
      (
        "\"wght\" 400",
        Arc::new([FontVariation::new(Tag::new(b"wght"), 400.0)]),
      ),
      (
        "\"wght\" 400, \"slnt\" -10",
        Arc::new([
          FontVariation::new(Tag::new(b"wght"), 400.0),
          FontVariation::new(Tag::new(b"slnt"), -10.0),
        ]),
      ),
    ] {
      assert_eq!(
        FontVariationSettings::from_css_str(css),
        Ok(expected),
        "failed for {css}"
      );
    }
  }

  #[test]
  fn test_font_variation_settings_round_trip() {
    for css in ["normal", "\"wght\" 400", "\"wght\" 400, \"slnt\" -10"] {
      let parsed = FontVariationSettings::from_css_str(css).unwrap();
      let reparsed = FontVariationSettings::from_css_str(&parsed.to_css_string()).unwrap();
      assert_eq!(parsed, reparsed, "failed for {css}");
    }
  }

  #[test]
  fn test_parse_font_variation_settings_invalid() {
    assert!(FontVariationSettings::from_css_str("123").is_err());
    assert!(FontVariationSettings::from_css_str("wght 400").is_err());
  }
}
