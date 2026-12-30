//! What shaping reads of a font's style, named for Blink's `FontDescription`.

use std::rc::Rc;

use std::str::FromStr;

use harfrust::{Feature, Language, Tag};

use super::selection::FontSelection;
use crate::{
  font_style::{ExpandedFontFamily, SizedFontStyle},
  style::{FontLanguageOverride, FontSynthesic, FontVariantCaps},
};

/// The style a font is matched and shaped with.
#[derive(Clone, PartialEq)]
pub(crate) struct FontDescription {
  /// The families, matching, and sizes its fallback list reads.
  pub(crate) fallback: FontFallbackKey,
  /// Blink's `FontFeatures`.
  pub(crate) features: Vec<Feature>,
  /// The tags of Blink's `FeatureSettings`, which `font-feature-settings` sets.
  pub(crate) feature_setting_tags: Vec<Tag>,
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

  /// The description of `style`'s font, as Blink's `FontBuilder` resolves it.
  pub(crate) fn new(style: &SizedFontStyle<'_>) -> Self {
    let computed = style.parent;

    Self {
      fallback: FontFallbackKey {
        family: Rc::clone(&style.font_family),
        selection: computed.font_selection(&style.sizing),
        computed_size: style.sizing.font_size,
        specified_size: style.sizing.font_size,
      },
      features: computed
        .resolved_font_features(style.letter_spacing != 0.0, FontVariantCaps::Normal)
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
      variant_caps: style.caps,
      font_synthesis_small_caps: computed.inherited_data.font_synthesis_small_caps,
      letter_spacing: style.letter_spacing,
      word_spacing: style.word_spacing,
      is_letter_spacing_fixed: !computed.inherited_data.letter_spacing.has_percentage(),
      is_word_spacing_fixed: !computed.inherited_data.word_spacing.has_percentage(),
    }
  }
}

/// What a [`FontFallbackList`](super::font_fallback_list::FontFallbackList) reads of Blink's
/// `FontDescription`, so styles that differ only in shaping share one list.
#[derive(Clone, PartialEq)]
pub(crate) struct FontFallbackKey {
  /// The `font-family` list.
  pub(crate) family: Rc<ExpandedFontFamily>,
  /// What font matching reads of the style, apart from the families.
  pub(crate) selection: FontSelection,
  /// Blink's `ComputedSize`.
  pub(crate) computed_size: f32,
  /// Blink's `SpecifiedSize`.
  pub(crate) specified_size: f32,
}
