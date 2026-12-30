//! What shaping reads of a font's style, named for Blink's `FontDescription`.

use std::str::FromStr;

use harfrust::{Feature, Language, Tag};

use super::{selection::FontSelection, settings_list::SettingsList};
use crate::style::{
  ComputedStyle, FontFamily, FontLanguageOverride, FontSynthesic, FontVariantCaps, Length,
};

/// The style a font is matched and shaped with.
#[derive(Clone, PartialEq)]
pub(crate) struct FontDescription {
  /// The families, matching, and sizes its fallback list reads.
  pub(crate) fallback: FontFallbackKey,
  /// Blink's `FontFeatures`.
  pub(crate) features: SettingsList<Feature>,
  /// The tags of Blink's `FeatureSettings`, which `font-feature-settings` sets.
  pub(crate) feature_setting_tags: SettingsList<Tag>,
  /// Blink's `LocaleOrDefault` as a HarfBuzz language.
  pub(crate) locale: Option<Language>,
  /// `font-language-override`, which Blink lacks.
  pub(crate) language_override: FontLanguageOverride,
  /// Blink's `VariantCaps`, whose features the shaper adds.
  pub(crate) variant_caps: FontVariantCaps,
  /// Blink's `GetFontSynthesisSmallCaps`.
  pub(crate) font_synthesis_small_caps: FontSynthesic,
  /// Blink's `LetterSpacing`, in pixels.
  pub(crate) letter_spacing: f32,
  /// Blink's `WordSpacing`, in pixels.
  pub(crate) word_spacing: f32,
  /// Whether `letter-spacing` is a length, which Blink's `ComputedLetterSpacing` keeps fixed.
  pub(crate) is_letter_spacing_fixed: bool,
  /// Whether `word-spacing` is a length, which Blink's `ComputedWordSpacing` keeps fixed.
  pub(crate) is_word_spacing_fixed: bool,
}

impl FontDescription {
  /// The language HarfBuzz shapes in: the locale, with `font-language-override`'s language
  /// system as a private-use `x-hbot` subtag, which HarfBuzz reads in place of the locale's.
  pub(crate) fn shaping_language(&self) -> Option<Language> {
    let FontLanguageOverride::Tag(tag) = self.language_override else {
      return self.locale.clone();
    };
    let ot_language = format!("x-hbot-{:08x}", u32::from_be_bytes(tag));
    let language = match &self.locale {
      Some(locale) => format!("{}-{ot_language}", locale.as_str()),
      None => ot_language,
    };

    Language::from_str(&language).ok()
  }

  /// The description of the font of `computed` at `font_size` in device pixels, `zoom` of them to
  /// a CSS px, as Blink's `FontBuilder` resolves it.
  pub(crate) fn new(computed: &ComputedStyle, font_size: f32, zoom: f32) -> Self {
    let spacing = |length: &Length| length.used_px(zoom, font_size);
    let letter_spacing = spacing(&computed.inherited_data.letter_spacing);

    Self {
      fallback: FontFallbackKey {
        family: computed.inherited_data.font_family.clone(),
        selection: computed.font_selection(font_size, zoom),
        computed_size: font_size,
        specified_size: font_size,
      },
      features: computed
        .resolved_font_features(letter_spacing != 0.0, FontVariantCaps::Normal)
        .iter()
        .map(|feature| feature.into_harfrust())
        .collect(),
      feature_setting_tags: computed
        .inherited_data
        .font_feature_settings
        .iter()
        .map(|feature| feature.tag.into_harfrust())
        .collect(),
      locale: computed
        .lang
        .as_ref()
        .and_then(|lang| Language::from_str(lang.as_str()).ok()),
      language_override: computed.inherited_data.font_language_override,
      variant_caps: computed.inherited_data.font_variant_caps,
      font_synthesis_small_caps: computed.inherited_data.font_synthesis_small_caps,
      letter_spacing,
      word_spacing: spacing(&computed.inherited_data.word_spacing),
      is_letter_spacing_fixed: !computed.inherited_data.letter_spacing.has_percentage(),
      is_word_spacing_fixed: !computed.inherited_data.word_spacing.has_percentage(),
    }
  }
}

/// What a [`FontFallbackList`](super::font_fallback_list::FontFallbackList) reads of Blink's
/// `FontDescription`, so styles that differ only in shaping share one list.
#[derive(Clone)]
pub(crate) struct FontFallbackKey {
  /// The `font-family` list.
  pub(crate) family: FontFamily,
  /// What font matching reads of the style, apart from the families.
  pub(crate) selection: FontSelection,
  /// Blink's `ComputedSize`.
  pub(crate) computed_size: f32,
  /// Blink's `SpecifiedSize`.
  pub(crate) specified_size: f32,
}

/// A preset and an author that name the same families share one list.
impl PartialEq for FontFallbackKey {
  fn eq(&self, other: &Self) -> bool {
    self.family.names_same(&other.family)
      && self.selection == other.selection
      && self.computed_size == other.computed_size
      && self.specified_size == other.specified_size
  }
}
