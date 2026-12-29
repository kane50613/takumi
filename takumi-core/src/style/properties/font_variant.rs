use std::fmt;

use cssparser::{Parser, Token, match_ignore_ascii_case};

use crate::style::{
  ComputedValue, FontFeature, FromCss, ParseMode, ParseResult, Tag, ToCss, impl_css_enum,
  merge_token_lists, merged_token_len, unexpected_token, write_keywords,
};

/// Tri-state for one `font-variant-ligatures` group.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
enum LigatureState {
  #[default]
  Normal,
  Enabled,
  Disabled,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
enum NumericFigure {
  #[default]
  Normal,
  Lining,
  Oldstyle,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
enum NumericSpacing {
  #[default]
  Normal,
  Proportional,
  Tabular,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
enum NumericFraction {
  #[default]
  Normal,
  Diagonal,
  Stacked,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
enum EastAsianForm {
  #[default]
  Normal,
  Jis78,
  Jis83,
  Jis90,
  Jis04,
  Simplified,
  Traditional,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
enum EastAsianWidth {
  #[default]
  Normal,
  Full,
  Proportional,
}

// Each field holds the last keyword in its group. Declaration order is also
// the order of the CSS keywords and of the features sent to shaping.
macro_rules! feature_groups {
  (
    $name:ident, $append:ident {
      $($field:ident: $ty:ty {
        $($keyword:literal => $state:expr, $setting:literal, [$($tag:literal),+];)+
      })+
    }
    $($special:literal => $replacement:expr;)?
  ) => {
    #[doc = concat!("OpenType feature groups for `", stringify!($name), "`.")]
    #[derive(Debug, Clone, Copy, PartialEq, Default)]
    pub struct $name {
      $($field: $ty,)+
    }

    impl $name {
      fn set_keyword(&mut self, ident: &str) -> bool {
        match_ignore_ascii_case! { ident,
          $($special => *self = $replacement,)?
          $($($keyword => self.$field = $state,)+)+
          _ => return false,
        }
        true
      }

      pub(crate) fn $append(&self, out: &mut Vec<FontFeature>) {
        $($(
          if self.$field == $state {
            $(out.push(FontFeature::new(Tag::new($tag), $setting));)+
          }
        )+)+
      }
    }

    impl ComputedValue for $name {}

    impl<'i> FromCss<'i> for $name {
      const VALID_TOKENS: &'static [&'static str] = &["normal", $($special,)? $($($keyword,)+)+];

      fn from_css_in(input: &mut Parser<'i>, _mode: ParseMode) -> ParseResult<'i, Self> {
        parse_keyword_set(input, Self::set_keyword)
      }
    }

    impl ToCss for $name {
      fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
        let keywords = [$($((self.$field == $state).then_some($keyword),)+)+];
        write_keywords(dest, keywords.into_iter().flatten(), "normal")
      }
    }
  };
}

feature_groups! {
  FontVariantLigatures, append_selected {
    common: LigatureState {
      "common-ligatures" => LigatureState::Enabled, 1, [b"liga", b"clig"];
      "no-common-ligatures" => LigatureState::Disabled, 0, [b"liga", b"clig"];
    }
    discretionary: LigatureState {
      "discretionary-ligatures" => LigatureState::Enabled, 1, [b"dlig"];
      "no-discretionary-ligatures" => LigatureState::Disabled, 0, [b"dlig"];
    }
    historical: LigatureState {
      "historical-ligatures" => LigatureState::Enabled, 1, [b"hlig"];
      "no-historical-ligatures" => LigatureState::Disabled, 0, [b"hlig"];
    }
    contextual: LigatureState {
      "contextual" => LigatureState::Enabled, 1, [b"calt"];
      "no-contextual" => LigatureState::Disabled, 0, [b"calt"];
    }
  }
  "none" => Self::none();
}

impl FontVariantLigatures {
  fn none() -> Self {
    Self {
      common: LigatureState::Disabled,
      discretionary: LigatureState::Disabled,
      historical: LigatureState::Disabled,
      contextual: LigatureState::Disabled,
    }
  }

  /// Non-zero letter spacing disables all groups.
  pub(crate) fn append_features(&self, letter_spacing: bool, out: &mut Vec<FontFeature>) {
    let ligatures = if letter_spacing { Self::none() } else { *self };
    ligatures.append_selected(out);
  }
}

feature_groups! {
  FontVariantNumeric, append_features {
    figure: NumericFigure {
      "lining-nums" => NumericFigure::Lining, 1, [b"lnum"];
      "oldstyle-nums" => NumericFigure::Oldstyle, 1, [b"onum"];
    }
    spacing: NumericSpacing {
      "proportional-nums" => NumericSpacing::Proportional, 1, [b"pnum"];
      "tabular-nums" => NumericSpacing::Tabular, 1, [b"tnum"];
    }
    fraction: NumericFraction {
      "diagonal-fractions" => NumericFraction::Diagonal, 1, [b"frac"];
      "stacked-fractions" => NumericFraction::Stacked, 1, [b"afrc"];
    }
    ordinal: bool { "ordinal" => true, 1, [b"ordn"]; }
    slashed_zero: bool { "slashed-zero" => true, 1, [b"zero"]; }
  }
}

feature_groups! {
  FontVariantEastAsian, append_features {
    form: EastAsianForm {
      "jis78" => EastAsianForm::Jis78, 1, [b"jp78"];
      "jis83" => EastAsianForm::Jis83, 1, [b"jp83"];
      "jis90" => EastAsianForm::Jis90, 1, [b"jp90"];
      "jis04" => EastAsianForm::Jis04, 1, [b"jp04"];
      "simplified" => EastAsianForm::Simplified, 1, [b"smpl"];
      "traditional" => EastAsianForm::Traditional, 1, [b"trad"];
    }
    width: EastAsianWidth {
      "full-width" => EastAsianWidth::Full, 1, [b"fwid"];
      "proportional-width" => EastAsianWidth::Proportional, 1, [b"pwid"];
    }
    ruby: bool { "ruby" => true, 1, [b"ruby"]; }
  }
}
impl_css_enum! {
  [ident keyword]
  /// `font-variant-caps`. Each value maps to OpenType caps features.
  #[derive(Debug, Clone, Copy, PartialEq, Default)]
  pub enum FontVariantCaps {
    /// No caps feature.
    #[default]
    Normal => "normal",
    /// Small capitals for lowercase (`smcp`).
    SmallCaps => "small-caps",
    /// Small capitals for both lower- and uppercase (`smcp`, `c2sc`).
    AllSmallCaps => "all-small-caps",
    /// Petite capitals for lowercase (`pcap`).
    PetiteCaps => "petite-caps",
    /// Petite capitals for both lower- and uppercase (`pcap`, `c2pc`).
    AllPetiteCaps => "all-petite-caps",
    /// Unicase: small caps for uppercase, normal lowercase (`unic`).
    Unicase => "unicase",
    /// Titling capitals (`titl`).
    TitlingCaps => "titling-caps",
  }
}

impl FontVariantCaps {
  pub(crate) fn append_features(&self, out: &mut Vec<FontFeature>) {
    match self {
      Self::Normal => {}
      Self::SmallCaps => out.push(FontFeature::new(Tag::new(b"smcp"), 1)),
      Self::AllSmallCaps => {
        out.push(FontFeature::new(Tag::new(b"c2sc"), 1));
        out.push(FontFeature::new(Tag::new(b"smcp"), 1));
      }
      Self::PetiteCaps => out.push(FontFeature::new(Tag::new(b"pcap"), 1)),
      Self::AllPetiteCaps => {
        out.push(FontFeature::new(Tag::new(b"c2pc"), 1));
        out.push(FontFeature::new(Tag::new(b"pcap"), 1));
      }
      Self::Unicase => out.push(FontFeature::new(Tag::new(b"unic"), 1)),
      Self::TitlingCaps => out.push(FontFeature::new(Tag::new(b"titl"), 1)),
    }
  }
}

impl_css_enum! {
  [ident keyword]
  /// `font-variant-position`.
  #[derive(Debug, Clone, Copy, PartialEq, Default)]
  pub enum FontVariantPosition {
    /// No positional feature.
    #[default]
    Normal => "normal",
    /// Subscript forms (`subs`).
    Sub => "sub",
    /// Superscript forms (`sups`).
    Super => "super",
  }
}

impl FontVariantPosition {
  pub(crate) fn append_features(&self, out: &mut Vec<FontFeature>) {
    match self {
      Self::Normal => {}
      Self::Sub => out.push(FontFeature::new(Tag::new(b"subs"), 1)),
      Self::Super => out.push(FontFeature::new(Tag::new(b"sups"), 1)),
    }
  }
}

/// Parses `normal` or a space-separated run of keywords that `set_keyword` accepts.
fn parse_keyword_set<'i, T: Default + FromCss<'i>>(
  input: &mut Parser<'i>,
  set_keyword: fn(&mut T, &str) -> bool,
) -> ParseResult<'i, T> {
  let mut value = T::default();

  while !input.is_exhausted() {
    let ident = input.expect_ident()?;

    if !ident.eq_ignore_ascii_case("normal") && !set_keyword(&mut value, ident) {
      return Err(unexpected_token!(T, &Token::Ident(ident.to_owned())));
    }
  }

  Ok(value)
}

/// The `font-variant` shorthand. Only the subset of values takumi maps to OpenType features is
/// supported; `font-variant-alternates` and `font-variant-emoji` are out of scope.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FontVariant {
  /// `font-variant-ligatures` component.
  pub ligatures: FontVariantLigatures,
  /// `font-variant-numeric` component.
  pub numeric: FontVariantNumeric,
  /// `font-variant-east-asian` component.
  pub east_asian: FontVariantEastAsian,
  /// `font-variant-caps` component.
  pub caps: FontVariantCaps,
  /// `font-variant-position` component.
  pub position: FontVariantPosition,
}

impl<'i> FromCss<'i> for FontVariant {
  fn from_css_in(input: &mut Parser<'i>, _mode: ParseMode) -> ParseResult<'i, Self> {
    let mut value = Self::default();
    while !input.is_exhausted() {
      let ident = input.expect_ident()?;

      if ident.eq_ignore_ascii_case("normal") {
        continue;
      }
      if value.ligatures.set_keyword(ident)
        || value.numeric.set_keyword(ident)
        || value.east_asian.set_keyword(ident)
      {
        continue;
      }
      if let Some(caps) = FontVariantCaps::from_keyword(ident) {
        value.caps = caps;
        continue;
      }
      if let Some(position) = FontVariantPosition::from_keyword(ident) {
        value.position = position;
        continue;
      }
      return Err(unexpected_token!(&Token::Ident(ident.to_owned())));
    }
    Ok(value)
  }

  const VALID_TOKENS: &'static [&'static str] = &VARIANT_TOKENS;
}

const VARIANT_TOKEN_LISTS: &[&[&str]] = &[
  FontVariantLigatures::VALID_TOKENS,
  FontVariantNumeric::VALID_TOKENS,
  FontVariantEastAsian::VALID_TOKENS,
  FontVariantCaps::VALID_TOKENS,
  FontVariantPosition::VALID_TOKENS,
];

const VARIANT_TOKENS: [&str; merged_token_len(VARIANT_TOKEN_LISTS)] =
  merge_token_lists(VARIANT_TOKEN_LISTS);

#[cfg(test)]
mod tests {
  use super::*;
  use crate::style::FromCssStr;

  #[test]
  fn test_parse_font_variant_ligatures() {
    for (css, expected) in [
      ("normal", FontVariantLigatures::default()),
      ("none", FontVariantLigatures::none()),
      (
        "common-ligatures no-discretionary-ligatures",
        FontVariantLigatures {
          common: LigatureState::Enabled,
          discretionary: LigatureState::Disabled,
          historical: LigatureState::Normal,
          contextual: LigatureState::Normal,
        },
      ),
    ] {
      assert_eq!(
        FontVariantLigatures::from_css_str(css),
        Ok(expected),
        "failed for {css}"
      );
    }
  }

  #[test]
  fn test_font_variant_ligatures_round_trip() {
    for css in [
      "normal",
      "none",
      "common-ligatures no-discretionary-ligatures",
    ] {
      let parsed = FontVariantLigatures::from_css_str(css).unwrap();
      let reparsed = FontVariantLigatures::from_css_str(&parsed.to_css_string()).unwrap();
      assert_eq!(parsed, reparsed, "failed for {css}");
    }
  }

  #[test]
  fn test_parse_font_variant_ligatures_invalid() {
    assert!(FontVariantLigatures::from_css_str("bogus").is_err());
    assert!(FontVariantLigatures::from_css_str("123").is_err());
  }

  #[test]
  fn test_parse_font_variant_numeric() {
    for (css, expected) in [
      ("normal", FontVariantNumeric::default()),
      (
        "lining-nums tabular-nums ordinal",
        FontVariantNumeric {
          figure: NumericFigure::Lining,
          spacing: NumericSpacing::Tabular,
          fraction: NumericFraction::Normal,
          ordinal: true,
          slashed_zero: false,
        },
      ),
      (
        "oldstyle-nums diagonal-fractions slashed-zero",
        FontVariantNumeric {
          figure: NumericFigure::Oldstyle,
          spacing: NumericSpacing::Normal,
          fraction: NumericFraction::Diagonal,
          ordinal: false,
          slashed_zero: true,
        },
      ),
    ] {
      assert_eq!(
        FontVariantNumeric::from_css_str(css),
        Ok(expected),
        "failed for {css}"
      );
    }
  }

  #[test]
  fn test_font_variant_numeric_round_trip() {
    for css in ["normal", "lining-nums tabular-nums ordinal"] {
      let parsed = FontVariantNumeric::from_css_str(css).unwrap();
      let reparsed = FontVariantNumeric::from_css_str(&parsed.to_css_string()).unwrap();
      assert_eq!(parsed, reparsed, "failed for {css}");
    }
  }

  #[test]
  fn test_parse_font_variant_numeric_invalid() {
    assert!(FontVariantNumeric::from_css_str("bogus").is_err());
  }

  #[test]
  fn test_parse_font_variant_east_asian() {
    for (css, expected) in [
      ("normal", FontVariantEastAsian::default()),
      (
        "jis78 full-width ruby",
        FontVariantEastAsian {
          form: EastAsianForm::Jis78,
          width: EastAsianWidth::Full,
          ruby: true,
        },
      ),
    ] {
      assert_eq!(
        FontVariantEastAsian::from_css_str(css),
        Ok(expected),
        "failed for {css}"
      );
    }
  }

  #[test]
  fn test_font_variant_east_asian_round_trip() {
    for css in ["normal", "jis78 full-width ruby"] {
      let parsed = FontVariantEastAsian::from_css_str(css).unwrap();
      let reparsed = FontVariantEastAsian::from_css_str(&parsed.to_css_string()).unwrap();
      assert_eq!(parsed, reparsed, "failed for {css}");
    }
  }

  #[test]
  fn test_parse_font_variant_east_asian_invalid() {
    assert!(FontVariantEastAsian::from_css_str("bogus").is_err());
  }

  #[test]
  fn test_parse_font_variant_caps() {
    for (css, expected) in [
      ("normal", FontVariantCaps::Normal),
      ("small-caps", FontVariantCaps::SmallCaps),
      ("all-small-caps", FontVariantCaps::AllSmallCaps),
      ("titling-caps", FontVariantCaps::TitlingCaps),
    ] {
      assert_eq!(
        FontVariantCaps::from_css_str(css),
        Ok(expected),
        "failed for {css}"
      );
    }
  }

  #[test]
  fn test_parse_font_variant_position() {
    for (css, expected) in [
      ("normal", FontVariantPosition::Normal),
      ("sub", FontVariantPosition::Sub),
      ("super", FontVariantPosition::Super),
    ] {
      assert_eq!(
        FontVariantPosition::from_css_str(css),
        Ok(expected),
        "failed for {css}"
      );
    }
  }

  #[test]
  fn test_parse_font_variant_shorthand() {
    let value = FontVariant::from_css_str("small-caps sub common-ligatures").unwrap();
    assert_eq!(value.caps, FontVariantCaps::SmallCaps);
    assert_eq!(value.position, FontVariantPosition::Sub);
    assert_eq!(value.ligatures.common, LigatureState::Enabled);
  }

  #[test]
  fn test_parse_font_variant_shorthand_invalid() {
    assert!(FontVariant::from_css_str("bogus").is_err());
  }
}
