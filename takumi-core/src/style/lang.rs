use crate::Error;
use std::{borrow::Cow, sync::Arc};

use serde::{Deserialize, de::Error as DeError};

/// An element's `lang` attribute: the language it names, and its text where that is not the
/// language's canonical form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LangAttribute {
  pub(crate) lang: Option<Lang>,
  pub(crate) text: Option<Arc<str>>,
}

impl LangAttribute {
  /// The attribute of `text`, which names `lang`.
  pub(crate) fn new(lang: Option<Lang>, text: &str) -> Self {
    Self {
      lang,
      text: (lang.as_ref().map(Lang::as_str) != Some(text)).then(|| text.into()),
    }
  }
}

/// A BCP-47 `language[-Script][-REGION]` tag from the `lang` attribute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lang {
  /// The canonical form, ASCII.
  bytes: [u8; Lang::MAX_LEN],
  len: u8,
}

impl<'de> Deserialize<'de> for Lang {
  fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
  where
    D: serde::Deserializer<'de>,
  {
    let tag = Cow::<str>::deserialize(deserializer)?;
    Lang::parse(&tag).map_err(|_| {
      D::Error::custom(format!(
        "expected a valid BCP-47 language tag, but got \"{}\"",
        crate::style::Quoted(&tag)
      ))
    })
  }
}

impl Lang {
  /// The longest canonical form: an eight-letter language, a script, and a region.
  const MAX_LEN: usize = 17;

  /// Parses a BCP-47 tag string, canonicalizing language/script/region casing and dropping the
  /// subtags after them.
  pub fn parse(tag: &str) -> crate::Result<Self> {
    let invalid = || Error::InvalidLanguageTag(tag.to_string());
    let mut subtags = tag.split(['-', '_']).peekable();
    let language = subtags
      .next()
      .filter(|language| {
        matches!(language.len(), 2..=3 | 5..=8)
          && language.bytes().all(|byte| byte.is_ascii_alphabetic())
      })
      .ok_or_else(invalid)?;
    let mut canonical = language.to_ascii_lowercase();

    if let Some(script) = subtags
      .next_if(|script| script.len() == 4 && script.bytes().all(|byte| byte.is_ascii_alphabetic()))
    {
      canonical.push('-');
      canonical.push_str(&script[..1].to_ascii_uppercase());
      canonical.push_str(&script[1..].to_ascii_lowercase());
    }

    if let Some(region) = subtags.next_if(|region| {
      (region.len() == 2 && region.bytes().all(|byte| byte.is_ascii_alphabetic()))
        || (region.len() == 3 && region.bytes().all(|byte| byte.is_ascii_digit()))
    }) {
      canonical.push('-');
      canonical.push_str(&region.to_ascii_uppercase());
    }

    let mut bytes = [0; Self::MAX_LEN];

    bytes
      .get_mut(..canonical.len())
      .ok_or_else(invalid)?
      .copy_from_slice(canonical.as_bytes());

    Ok(Self {
      bytes,
      len: canonical.len() as u8,
    })
  }

  /// The canonical string form (`language[-Script][-REGION]`).
  pub fn as_str(&self) -> &str {
    str::from_utf8(&self.bytes[..usize::from(self.len)]).unwrap_or_default()
  }

  /// The language a `lang` attribute of `text` gives, and whether its element keeps `text` as an
  /// attribute, which it does unless the language spells `text` as written.
  pub(crate) fn from_attribute(text: &str) -> (Option<Self>, bool) {
    let lang = Self::parse(text).ok();

    (lang, lang.is_none_or(|lang| lang.as_str() != text))
  }
}
