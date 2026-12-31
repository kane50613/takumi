use std::{
  fmt,
  hash::{Hash, Hasher},
  sync::Arc,
};

use cssparser::{ParseError as CssParseError, Parser, serialize_string};
use xxhash_rust::xxh3::Xxh3Default;

use crate::style::{
  ComputedValue, FromCss, Holds, ParseResult, ToCss, ValueParser, is_reserved_custom_ident,
  parse_comma_separated,
};

/// Blink's `FontDescription::GenericFamilyType`: a CSS generic font family.
/// <https://drafts.csswg.org/css-fonts/#generic-font-families>
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum GenericFamilyType {
  Serif,
  SansSerif,
  Monospace,
  Cursive,
  Fantasy,
  SystemUi,
  UiSerif,
  UiSansSerif,
  UiMonospace,
  UiRounded,
  Emoji,
  Math,
  FangSong,
}

impl GenericFamilyType {
  const ALL: [(Self, &'static str); 13] = [
    (Self::Serif, "serif"),
    (Self::SansSerif, "sans-serif"),
    (Self::Monospace, "monospace"),
    (Self::Cursive, "cursive"),
    (Self::Fantasy, "fantasy"),
    (Self::SystemUi, "system-ui"),
    (Self::UiSerif, "ui-serif"),
    (Self::UiSansSerif, "ui-sans-serif"),
    (Self::UiMonospace, "ui-monospace"),
    (Self::UiRounded, "ui-rounded"),
    (Self::Emoji, "emoji"),
    (Self::Math, "math"),
    (Self::FangSong, "fangsong"),
  ];

  /// The generic family `keyword` names, in any case.
  pub(crate) fn parse(keyword: &str) -> Option<Self> {
    Self::ALL
      .iter()
      .find(|(_, name)| name.eq_ignore_ascii_case(keyword))
      .map(|&(generic, _)| generic)
  }

  /// The CSS keyword.
  pub(crate) fn keyword(self) -> &'static str {
    Self::ALL
      .iter()
      .find(|&&(generic, _)| generic == self)
      .map_or("sans-serif", |&(_, name)| name)
  }
}

/// Represents a font family for text rendering.
/// Multi value fallback is supported.
#[derive(Debug, Clone)]
pub struct FontFamily {
  /// The tokens hashed in order, so cache keys hash one word instead of every name.
  digest: u64,
  tokens: Arc<[FontFamilyToken]>,
  /// Whether an element's default style set it, not the author.
  is_preset: bool,
}

impl PartialEq for FontFamily {
  fn eq(&self, other: &Self) -> bool {
    self.is_preset == other.is_preset && self.names_same(other)
  }
}

impl Default for FontFamily {
  fn default() -> Self {
    Self::from_generic(GenericFamilyType::SansSerif)
  }
}

/// One entry in a font-family fallback list.
#[derive(Debug, Clone, PartialEq, Hash)]
pub(crate) enum FontFamilyToken {
  /// A named family.
  Owned(String),
  /// A generic family such as `serif`.
  Generic(GenericFamilyType),
}

impl ComputedValue for FontFamily {
  fn list_bytes(&self, held: &mut Holds) -> usize {
    held.owned(&self.tokens, |tokens, _| {
      tokens
        .iter()
        .map(|token| match token {
          FontFamilyToken::Owned(name) => name.capacity(),
          FontFamilyToken::Generic(_) => 0,
        })
        .sum()
    })
  }
}

impl FontFamily {
  /// Named families ending in `sans-serif` as the last resort.
  pub fn from_names(names: impl IntoIterator<Item = String>) -> Self {
    let mut tokens = names
      .into_iter()
      .map(FontFamilyToken::Owned)
      .collect::<Vec<_>>();
    tokens.push(FontFamilyToken::Generic(GenericFamilyType::SansSerif));

    Self::new(tokens)
  }

  fn new(tokens: impl Into<Arc<[FontFamilyToken]>>) -> Self {
    let tokens = tokens.into();
    let mut hasher = Xxh3Default::new();

    tokens.hash(&mut hasher);
    Self {
      digest: hasher.finish(),
      tokens,
      is_preset: false,
    }
  }

  /// Whether an element's default style set it, not the author.
  pub(crate) fn is_preset(&self) -> bool {
    self.is_preset
  }

  /// Marks the stack as an element's default style's.
  pub(crate) fn mark_preset(&mut self) {
    self.is_preset = true;
  }

  /// The hash of the families in declaration order, whoever set them.
  pub(crate) fn digest(&self) -> u64 {
    self.digest
  }

  /// Whether `other` lists the same families, whoever set either.
  pub(crate) fn names_same(&self, other: &Self) -> bool {
    self.digest == other.digest
      && (Arc::ptr_eq(&self.tokens, &other.tokens) || self.tokens == other.tokens)
  }

  /// A copy that shares no names, for a cache to keep, so the styles stay the holders of theirs.
  pub(crate) fn detached(&self) -> Self {
    Self {
      tokens: self.tokens.iter().cloned().collect(),
      ..self.clone()
    }
  }

  /// The families, in declaration order.
  pub(crate) fn tokens(&self) -> &[FontFamilyToken] {
    &self.tokens
  }

  fn from_generic(generic: GenericFamilyType) -> Self {
    Self::new([FontFamilyToken::Generic(generic)])
  }
}

impl<'i> FromCss<'i> for FontFamilyToken {
  fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    if let Ok(name) = input.try_parse(|input| input.expect_string().map(ToString::to_string)) {
      return Ok(Self::Owned(name));
    }

    let first = input.expect_ident_cloned()?;

    // Blink's `ConsumeFontFamily` takes a generic family before it concatenates a name.
    if let Some(generic) = GenericFamilyType::parse(&first) {
      return Ok(Self::Generic(generic));
    }

    let mut family_name = first.to_string();

    while let Ok(ident) = input.try_parse(Parser::expect_ident_cloned) {
      family_name.push(' ');
      family_name.push_str(&ident);
    }

    // Blink's `ConcatenateFamilyName`: only a lone CSS-wide keyword or `default` names no family.
    if family_name.len() == first.len() && is_reserved_custom_ident(&first) {
      return Err(CssParseError::unexpected_token());
    }

    Ok(Self::Owned(family_name))
  }

  const VALID_TOKENS: &'static [&'static str] = &["<family-name>", "<generic-name>"];
}

impl<'i> FromCss<'i> for FontFamily {
  fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    let list = parse_comma_separated(input, FontFamilyToken::from_css)?;

    Ok(Self::new(list))
  }

  const VALID_TOKENS: &'static [&'static str] = FontFamilyToken::VALID_TOKENS;
}

/// Blink's `FontFamilyNeedsQuoting`: a name that is a reserved ident, a generic family, or not an
/// ident, as `IsCSSTokenizerIdentifier` reads one.
fn font_family_needs_quoting(name: &str) -> bool {
  let ident = name.strip_prefix('-').unwrap_or(name);
  let mut characters = ident.chars();
  let is_ident = characters
    .next()
    .is_some_and(|first| first.is_ascii_alphabetic() || first == '_' || !first.is_ascii())
    && characters.all(|character| {
      character.is_ascii_alphanumeric() || matches!(character, '_' | '-') || !character.is_ascii()
    });

  !is_ident || is_reserved_custom_ident(name) || GenericFamilyType::parse(name).is_some()
}

impl ToCss for FontFamilyToken {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    match self {
      Self::Owned(name) => {
        if font_family_needs_quoting(name) {
          serialize_string(name, dest)
        } else {
          dest.write_str(name)
        }
      }
      Self::Generic(generic) => dest.write_str(generic.keyword()),
    }
  }
}

impl ToCss for FontFamily {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    self.tokens.to_css(dest)
  }
}

#[cfg(test)]
mod tests {
  use super::{FontFamily, FontFamilyToken, GenericFamilyType as GenericFamily};
  use crate::style::{FromCssStr, ToCss};

  #[test]
  fn quotes_the_names_blink_quotes() {
    for (name, expected) in [
      ("Inter", "Inter"),
      ("-Inter_2", "-Inter_2"),
      ("serif", "\"serif\""),
      ("Inherit", "\"Inherit\""),
      ("default", "\"default\""),
      ("A,B", "\"A,B\""),
      ("Noto Sans", "\"Noto Sans\""),
      ("2Fast", "\"2Fast\""),
      ("-", "\"-\""),
    ] {
      assert_eq!(
        FontFamilyToken::Owned(name.to_owned()).to_css_string(),
        expected
      );
    }
  }

  #[test]
  fn parses_single_generic_family() {
    assert_eq!(
      FontFamily::from_css_str("serif"),
      Ok(FontFamily::new([FontFamilyToken::Generic(
        GenericFamily::Serif,
      )]))
    );
  }

  #[test]
  fn parses_fallback_family_list() {
    assert_eq!(
      FontFamily::from_css_str("\"Inter\", Arial, serif"),
      Ok(FontFamily::new([
        FontFamilyToken::Owned(String::from("Inter")),
        FontFamilyToken::Owned(String::from("Arial")),
        FontFamilyToken::Generic(GenericFamily::Serif),
      ]))
    );
  }

  #[test]
  fn parses_unquoted_multi_word_family_name() {
    assert_eq!(
      FontFamily::from_css_str("Noto Sans TC"),
      Ok(FontFamily::new([FontFamilyToken::Owned(
        "Noto Sans TC".to_string()
      )]))
    );
  }

  #[test]
  fn from_names_appends_sans_serif_last_resort() {
    assert_eq!(
      FontFamily::from_names(["Geist".to_string(), "Inter".to_string()]),
      FontFamily::new([
        FontFamilyToken::Owned(String::from("Geist")),
        FontFamilyToken::Owned(String::from("Inter")),
        FontFamilyToken::Generic(GenericFamily::SansSerif),
      ])
    );
  }
}
