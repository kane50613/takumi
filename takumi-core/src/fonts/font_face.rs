//! Blink's [`FontFace`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/css/font_face.cc),
//! with the part of [`CSSFontFace`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/css/css_font_face.cc)
//! and its `BinaryDataFontFaceSource`; a pending face stands for a `RemoteFontFaceSource` still loading.
//! Approximate: `auto` descriptors take the face's own capabilities as CSS Fonts 4 asks, Blink's `normal` on a pending face.

use std::{
  hash::{Hash, Hasher},
  sync::Arc,
};

use harfrust::{Feature, font::Variation};
use skrifa::raw::FileRef;

use super::{
  font_custom_platform_data::{FontCustomPlatformData, FontPlatformData},
  font_description::{FontSelectionDescription, sort_by_tag},
  font_selection_types::{
    FontSelectionCapabilities, FontSelectionRange, FontSelectionValue, NORMAL_SLOPE_VALUE,
    NORMAL_WEIGHT_VALUE, NORMAL_WIDTH_VALUE, RangeType,
  },
};
use crate::resources::{
  font::{RegisteredSource, SharedBytes},
  unicode_range::UnicodeRangeSet,
};

/// The `@font-face` descriptors a face registers with; `None` is `auto`.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct FontFaceDescriptors {
  /// `font-family`, in place of the face's own family name.
  pub(crate) family: Option<Arc<str>>,
  /// `font-weight`, its start and end.
  pub(crate) weight: Option<(f32, f32)>,
  /// `font-stretch`, its start and end percentages.
  pub(crate) width: Option<(f32, f32)>,
  /// `font-style` as oblique angles: `normal` is `(0, 0)`, `italic` and bare `oblique` `(14, 14)`.
  pub(crate) slope: Option<(f32, f32)>,
  /// `unicode-range`.
  pub(crate) unicode_range: UnicodeRangeSet,
  /// `font-variation-settings`.
  pub(crate) variation_settings: Vec<Variation>,
  /// `font-feature-settings`.
  pub(crate) feature_settings: Vec<Feature>,
  /// `size-adjust`, as a fraction.
  pub(crate) size_adjust: Option<f32>,
  /// `ascent-override`, `descent-override`, and `line-gap-override`.
  pub(crate) metrics_override: FontMetricsOverride,
}

impl Hash for FontFaceDescriptors {
  fn hash<H: Hasher>(&self, state: &mut H) {
    fn pair<H: Hasher>(state: &mut H, pair: Option<(f32, f32)>) {
      pair
        .map(|(start, end)| (start.to_bits(), end.to_bits()))
        .hash(state);
    }

    self.family.hash(state);
    pair(state, self.weight);
    pair(state, self.width);
    pair(state, self.slope);
    self.unicode_range.hash(state);

    self.variation_settings.len().hash(state);

    for variation in &self.variation_settings {
      variation.tag.hash(state);
      variation.value.to_bits().hash(state);
    }

    self.feature_settings.hash(state);
    self.size_adjust.map(f32::to_bits).hash(state);
    self.metrics_override.ascent.map(f32::to_bits).hash(state);
    self.metrics_override.descent.map(f32::to_bits).hash(state);
    self.metrics_override.line_gap.map(f32::to_bits).hash(state);
  }
}

/// Blink's `FontMetricsOverride`: each metric as a fraction of the font size, none for `normal`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct FontMetricsOverride {
  pub(crate) ascent: Option<f32>,
  pub(crate) descent: Option<f32>,
  pub(crate) line_gap: Option<f32>,
}

/// Where a face's data comes from: Blink's `CSSFontFaceSource`.
#[derive(Debug)]
pub(crate) enum FontFaceSource {
  /// Blink's `BinaryDataFontFaceSource`.
  Binary(Arc<FontCustomPlatformData>),
  /// Blink's `RemoteFontFaceSource` before it loads.
  Pending(PendingSource),
}

/// What a pending face loads from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PendingSource {
  /// A face registered with [`crate::Fonts::register_pending`], by the id the caller gave it.
  Listed(usize),
  /// An `@font-face` `src` URL.
  #[cfg(feature = "font-face")]
  Url(Arc<str>),
}

/// Blink's `FontDataForRangeSet` whose `CustomFontData` is loading.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PendingFace {
  pub(crate) source: PendingSource,
  pub(crate) range_set: UnicodeRangeSet,
}

/// A face's data, or the pending face that has none yet.
#[derive(Clone, Debug)]
pub(crate) enum FaceData<T> {
  Loaded(T),
  Pending(PendingFace),
}

impl<T> FaceData<T> {
  /// The data of a loaded face.
  pub(crate) fn loaded(&self) -> Option<&T> {
    match self {
      Self::Loaded(data) => Some(data),
      Self::Pending(_) => None,
    }
  }

  pub(crate) fn map<U>(self, f: impl FnOnce(T) -> U) -> FaceData<U> {
    match self {
      Self::Loaded(data) => FaceData::Loaded(f(data)),
      Self::Pending(pending) => FaceData::Pending(pending),
    }
  }
}

/// Blink's `FontFace`.
#[derive(Debug)]
pub(crate) struct FontFace {
  /// Blink's `familyNameUnquoted`.
  pub(crate) family: Arc<str>,
  pub(crate) descriptors: FontFaceDescriptors,
  pub(crate) source: FontFaceSource,
  /// Whether an `@font-face` rule made the face, rather than a registration from script.
  pub(crate) css_connected: bool,
}

impl FontFace {
  pub(crate) fn new(
    family: Arc<str>,
    descriptors: FontFaceDescriptors,
    custom_platform_data: Arc<FontCustomPlatformData>,
  ) -> Self {
    Self {
      family,
      descriptors,
      source: FontFaceSource::Binary(custom_platform_data),
      css_connected: false,
    }
  }

  /// A face for each font of `data` that parses and has a family, under `descriptors`, reusing
  /// the decoded font `typeface` gives for an index.
  pub(crate) fn from_data(
    data: &SharedBytes,
    id: u64,
    descriptors: &FontFaceDescriptors,
    typeface: impl Fn(u32) -> Option<Arc<FontCustomPlatformData>>,
  ) -> Vec<Self> {
    let count = FileRef::new((**data).as_ref()).map_or(0, |file| file.fonts().count());

    (0..count)
      .filter_map(|index| u32::try_from(index).ok())
      .filter_map(|index| {
        let platform_data = typeface(index)
          .or_else(|| FontCustomPlatformData::create(Arc::clone(data), id, index).map(Arc::new))?;
        let family = descriptors
          .family
          .clone()
          .or_else(|| platform_data.family_name_for_inspector().map(Arc::from))
          .filter(|family| !family.is_empty())?;

        Some(Self::new(family, descriptors.clone(), platform_data))
      })
      .collect()
  }

  /// A face of `family` with no data yet, which matching finds loading from `source`.
  pub(crate) fn pending(
    family: Arc<str>,
    descriptors: FontFaceDescriptors,
    source: PendingSource,
  ) -> Self {
    Self {
      family,
      descriptors,
      source: FontFaceSource::Pending(source),
      css_connected: false,
    }
  }

  /// The decoded face, none while it is pending.
  pub(crate) fn custom_platform_data(&self) -> Option<&Arc<FontCustomPlatformData>> {
    match &self.source {
      FontFaceSource::Binary(custom_platform_data) => Some(custom_platform_data),
      FontFaceSource::Pending(_) => None,
    }
  }

  /// Whether registering `source` added it.
  pub(crate) fn is_from(&self, source: &RegisteredSource) -> bool {
    self.descriptors == source.descriptors
      && self
        .custom_platform_data()
        .is_some_and(|typeface| typeface.id == source.id)
  }

  /// The capabilities of an `auto` descriptor: the face's own when it was registered from script,
  /// and Blink's `normal` for an `@font-face` rule or a pending face.
  fn auto_font_selection_capabilities(&self) -> FontSelectionCapabilities {
    match &self.source {
      FontFaceSource::Binary(custom_platform_data) if !self.css_connected => {
        custom_platform_data.auto_font_selection_capabilities()
      }
      _ => FontSelectionCapabilities::new(
        FontSelectionRange::single(NORMAL_WIDTH_VALUE),
        FontSelectionRange::single(NORMAL_SLOPE_VALUE),
        FontSelectionRange::single(NORMAL_WEIGHT_VALUE),
      ),
    }
  }

  /// Blink's `GetFontSelectionCapabilities`.
  pub(crate) fn get_font_selection_capabilities(&self) -> FontSelectionCapabilities {
    let auto_capabilities = self.auto_font_selection_capabilities();
    let mut capabilities = auto_capabilities;

    if let Some(width) = self.descriptors.width {
      capabilities.width = explicit_range(width);
    }

    if let Some(slope) = self.descriptors.slope {
      capabilities.slope = explicit_range(slope);
    }

    if let Some((from, to)) = self.descriptors.weight {
      if from < 1.0 || to > 1000.0 {
        return auto_capabilities;
      }

      capabilities.weight = explicit_range((from, to));
    }

    capabilities
  }

  /// Blink's `GetFontVariationSettings`: the descriptor's axes by tag, the last of a tag winning.
  fn get_font_variation_settings(&self) -> Vec<Variation> {
    let mut settings: Vec<Variation> = Vec::new();

    for variation in &self.descriptors.variation_settings {
      match settings
        .iter_mut()
        .find(|existing| existing.tag == variation.tag)
      {
        Some(existing) => existing.value = variation.value,
        None => settings.push(*variation),
      }
    }

    sort_by_tag(&mut settings);
    settings
  }

  /// Blink's `CSSFontFace::Ranges`.
  pub(crate) fn ranges(&self) -> &UnicodeRangeSet {
    &self.descriptors.unicode_range
  }

  /// Blink's `CSSFontFace::GetFontData`, or the pending face while its source loads.
  pub(crate) fn get_font_data(
    &self,
    font_description: &FontSelectionDescription,
  ) -> FaceData<FontPlatformData> {
    let custom_platform_data = match &self.source {
      FontFaceSource::Binary(custom_platform_data) => custom_platform_data,
      FontFaceSource::Pending(source) => {
        return FaceData::Pending(PendingFace {
          source: source.clone(),
          range_set: self.ranges().clone(),
        });
      }
    };
    let mut description = font_description.clone();

    description.merge_font_variation_settings_with_descriptor(&self.get_font_variation_settings());

    let mut platform_data = custom_platform_data
      .get_font_platform_data(&description, &self.get_font_selection_capabilities());

    platform_data.feature_settings = self.descriptors.feature_settings.clone();
    platform_data.size_adjust = self.descriptors.size_adjust;
    platform_data.metrics_override = self.descriptors.metrics_override;

    FaceData::Loaded(platform_data)
  }
}

/// A descriptor's start and end as a range, swapped so it never decreases.
/// <https://drafts.csswg.org/css-fonts/#font-prop-desc>
fn explicit_range((from, to): (f32, f32)) -> FontSelectionRange {
  let (minimum, maximum) = if from < to { (from, to) } else { (to, from) };

  FontSelectionRange::with_type(
    FontSelectionValue::new(minimum),
    FontSelectionValue::new(maximum),
    RangeType::SetExplicitly,
  )
}

#[cfg(test)]
mod tests {
  use harfrust::Tag;

  use super::*;
  use crate::fonts::font_selection_types::{
    BOLD_WEIGHT_VALUE, ITALIC_SLOPE_VALUE, NORMAL_WEIGHT_VALUE,
  };

  const GEIST: &str = "../assets/fonts/geist/Geist[wght].woff2";

  fn geist(descriptors: FontFaceDescriptors) -> FontFace {
    FontFace::new(
      "Geist".into(),
      descriptors,
      FontCustomPlatformData::from_asset(GEIST).remove(0),
    )
  }

  #[test]
  fn auto_descriptors_take_the_face_s_own_capabilities() {
    let face = geist(FontFaceDescriptors::default());

    assert_eq!(
      face.get_font_selection_capabilities(),
      face.auto_font_selection_capabilities()
    );
  }

  #[test]
  fn descriptors_override_and_swap_decreasing_ranges() {
    let face = geist(FontFaceDescriptors {
      weight: Some((700.0, 400.0)),
      slope: Some((14.0, 14.0)),
      ..Default::default()
    });
    let capabilities = face.get_font_selection_capabilities();

    assert_eq!(
      capabilities.weight,
      FontSelectionRange::new(NORMAL_WEIGHT_VALUE, BOLD_WEIGHT_VALUE)
    );
    assert!(!capabilities.weight.is_range_set_from_auto());
    assert_eq!(
      capabilities.slope,
      FontSelectionRange::single(ITALIC_SLOPE_VALUE)
    );
  }

  #[test]
  fn an_out_of_range_weight_drops_every_descriptor() {
    let face = geist(FontFaceDescriptors {
      weight: Some((0.0, 400.0)),
      slope: Some((14.0, 14.0)),
      ..Default::default()
    });

    assert_eq!(
      face.get_font_selection_capabilities(),
      face.auto_font_selection_capabilities()
    );
  }

  #[test]
  fn descriptor_variations_yield_to_the_style_s() {
    let wght = Tag::new(b"wght");
    let grad = Tag::new(b"GRAD");
    let face = geist(FontFaceDescriptors {
      variation_settings: vec![
        Variation {
          tag: wght,
          value: 300.0,
        },
        Variation {
          tag: wght,
          value: 350.0,
        },
        Variation {
          tag: grad,
          value: 1.0,
        },
      ],
      ..Default::default()
    });

    assert_eq!(
      face.get_font_variation_settings(),
      [
        Variation {
          tag: grad,
          value: 1.0
        },
        Variation {
          tag: wght,
          value: 350.0
        },
      ]
    );

    let mut description = FontSelectionDescription::for_request(Default::default());

    assert_eq!(
      face
        .get_font_data(&description)
        .loaded()
        .unwrap()
        .variation(b"wght"),
      Some(350.0)
    );

    description.variation_settings = vec![Variation {
      tag: wght,
      value: 800.0,
    }];

    assert_eq!(
      face
        .get_font_data(&description)
        .loaded()
        .unwrap()
        .variation(b"wght"),
      Some(800.0)
    );
  }
}
