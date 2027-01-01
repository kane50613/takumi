//! A face registered under a family, its `@font-face` descriptors, and the instance of it a style
//! draws with.

#![cfg_attr(
  not(test),
  deny(
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic
  )
)]

use crate::{
  bytes::{Bytes, Truncated},
  content_key::ContentKey,
};
use std::{
  hash::{Hash, Hasher},
  sync::Arc,
};

use harfrust::{Feature, Tag, font::Variation};
use rustc_hash::FxHashSet;
use skrifa::FontRef;

use super::{
  face_set::fold_family_name,
  selection::{BOLD, Capabilities, FontSelection, ITALIC, Range},
  typeface::{ITAL, OPSZ, SLNT, Typeface, WDTH, WGHT},
};
#[cfg(feature = "font-face")]
use crate::resources::font::PendingRule;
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

/// Each metric as a fraction of the font size, none for `normal`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct FontMetricsOverride {
  pub(crate) ascent: Option<f32>,
  pub(crate) descent: Option<f32>,
  pub(crate) line_gap: Option<f32>,
}

/// Where a face's data comes from.
#[derive(Debug)]
pub(crate) enum FaceSource {
  Loaded(Arc<Typeface>),
  Pending(PendingSource),
}

/// What a pending face loads from.
#[derive(Clone, Debug)]
pub(crate) enum PendingSource {
  /// A face registered with [`crate::Fonts::register_pending`], by the id the caller gave it.
  Listed(usize),
  /// The rule waiting on its first remaining URL.
  #[cfg(feature = "font-face")]
  Rule(Arc<PendingRule>),
}

/// The ranges the descriptors of a face set, none for `auto`.
#[derive(Clone, Copy, Debug, Default)]
struct DescriptorRanges {
  width: Option<Range>,
  slope: Option<Range>,
  weight: Option<Range>,
}

/// A face of a family.
#[derive(Debug)]
pub(crate) struct FontFace {
  pub(crate) family: Arc<str>,
  pub(crate) descriptors: FontFaceDescriptors,
  pub(crate) source: FaceSource,
  /// Whether an `@font-face` rule made the face, rather than a registration.
  pub(crate) css_connected: bool,
  /// The `@font-face` URL the host loaded its data from.
  pub(crate) url: Option<Arc<str>>,
  /// What matching compares with a request.
  pub(crate) capabilities: Capabilities,
  explicit: DescriptorRanges,
}

/// The variations and synthesis that draw a face in a style.
pub(crate) struct FaceInstance {
  /// The axes set away from their default, in the order the font lists them.
  pub(crate) variations: Vec<Variation>,
  pub(crate) synthetic_bold: bool,
  pub(crate) synthetic_italic: bool,
}

impl FontFace {
  /// An `auto` descriptor reads what the face itself covers. One of an `@font-face` rule, or of a
  /// face still loading, is `normal`, as in a browser.
  pub(crate) fn new(
    family: Arc<str>,
    descriptors: FontFaceDescriptors,
    source: FaceSource,
    css_connected: bool,
  ) -> Self {
    let auto = match &source {
      FaceSource::Loaded(typeface) if !css_connected => typeface.capabilities(),
      _ => Capabilities::NORMAL,
    };
    let range = |(from, to)| Range::new(from, to);
    // A weight out of range drops the other two with it, as in Blink.
    let explicit = match descriptors.weight {
      Some((from, to)) if from < 1.0 || to > 1000.0 => DescriptorRanges::default(),
      weight => DescriptorRanges {
        width: descriptors.width.map(range),
        slope: descriptors.slope.map(range),
        weight: weight.map(range),
      },
    };

    Self {
      family,
      descriptors,
      source,
      css_connected,
      url: None,
      capabilities: Capabilities {
        width: explicit.width.unwrap_or(auto.width),
        slope: explicit.slope.unwrap_or(auto.slope),
        weight: explicit.weight.unwrap_or(auto.weight),
      },
      explicit,
    }
  }

  /// A face for each font of `data` that parses and has a family, under `descriptors`, reusing
  /// the decoded font `typeface` gives for an index.
  pub(crate) fn from_data(
    data: &SharedBytes,
    id: ContentKey,
    descriptors: &FontFaceDescriptors,
    typeface: impl Fn(u32) -> Option<Arc<Typeface>>,
  ) -> Vec<Self> {
    face_indices((**data).as_ref())
      .filter_map(|index| {
        let typeface =
          typeface(index).or_else(|| Typeface::new(Arc::clone(data), id, index).map(Arc::new))?;
        let family = descriptors
          .family
          .clone()
          .or_else(|| typeface.family().map(|family| Arc::clone(&family.name)))
          .filter(|family| !family.is_empty())?;

        Some(Self::new(
          family,
          descriptors.clone(),
          FaceSource::Loaded(typeface),
          false,
        ))
      })
      .collect()
  }

  /// The decoded face, none while it is pending.
  pub(crate) fn typeface(&self) -> Option<&Arc<Typeface>> {
    match &self.source {
      FaceSource::Loaded(typeface) => Some(typeface),
      FaceSource::Pending(_) => None,
    }
  }

  /// The key its family looks up under.
  pub(crate) fn family_key(&self) -> Arc<str> {
    let own = match self.descriptors.family {
      Some(_) => None,
      None => self.typeface().and_then(|typeface| typeface.family()),
    };

    own.map_or_else(
      || fold_family_name(&self.family).into(),
      |family| Arc::clone(&family.key),
    )
  }

  /// The codepoints the face may serve.
  pub(crate) fn range(&self) -> &UnicodeRangeSet {
    &self.descriptors.unicode_range
  }

  /// Whether registering `source` added it.
  pub(crate) fn is_from(&self, source: &RegisteredSource) -> bool {
    self.descriptors == source.descriptors
      && self
        .typeface()
        .is_some_and(|typeface| typeface.id == source.id)
  }

  /// Whether `other`, a face of the same family, has the same data under the same descriptors.
  pub(crate) fn is_same(&self, other: &Self) -> bool {
    let data = |face: &Self| {
      face
        .typeface()
        .map(|typeface| (typeface.id, typeface.index))
    };

    data(self).is_some()
      && data(self) == data(other)
      && self.css_connected == other.css_connected
      && self.descriptors == other.descriptors
  }

  /// How `typeface`, this face's data, draws `selection`: each axis at the style's setting, else
  /// the descriptor's, else the value the request asks for within what the face covers, and bold
  /// and italic synthesized where neither the face nor an axis gives them.
  pub(crate) fn instance(&self, typeface: &Typeface, selection: &FontSelection) -> FaceInstance {
    let Self {
      capabilities,
      explicit,
      ..
    } = self;
    let setting = |tag: Tag| {
      let last = |settings: &[Variation]| {
        settings
          .iter()
          .rev()
          .find(|setting| setting.tag == tag)
          .map(|setting| setting.value)
      };

      last(&selection.variation_settings).or_else(|| last(&self.descriptors.variation_settings))
    };
    // An `auto` descriptor of a rule covers `normal` alone, but its axis still follows the request.
    let auto_axis = |explicit: Option<Range>, tag| match explicit {
      Some(_) => None,
      None => typeface.axis_range(tag),
    };
    let weights = auto_axis(explicit.weight, WGHT);
    let widths = auto_axis(explicit.width, WDTH);
    let slants = auto_axis(explicit.slope, SLNT);
    let uses_italic_axis = selection.is_italic_keyword && typeface.has_italic_axis();
    let variations = typeface
      .axes
      .iter()
      .filter_map(|axis| {
        let value = setting(axis.tag).or_else(|| match axis.tag {
          ITAL => Some(f32::from(u8::from(uses_italic_axis))),
          OPSZ => selection.optical_size,
          WDTH => Some(
            widths
              .unwrap_or(capabilities.width)
              .clamp(selection.width()),
          ),
          WGHT => Some(
            weights
              .unwrap_or(capabilities.weight)
              .clamp(selection.weight()),
          ),
          // CSS and OpenType slant in opposite directions.
          SLNT if !uses_italic_axis => Some(match slants {
            Some(slants) => slants.clamp(-selection.slope()),
            None => -capabilities.slope.clamp(selection.slope()),
          }),
          _ => None,
        })?;

        (value != axis.default).then_some(Variation {
          tag: axis.tag,
          value,
        })
      })
      .collect();

    FaceInstance {
      variations,
      synthetic_bold: selection.synthetic_bold_allowed
        && selection.weight() >= BOLD
        && capabilities.weight.maximum < BOLD
        && weights.is_none_or(|weights| weights.maximum <= 400.0)
        && !typeface.is_bold(),
      synthetic_italic: selection.synthetic_italic_allowed
        && selection.slope() >= ITALIC
        && capabilities.slope.maximum < ITALIC
        && slants.is_none_or(|slants| slants.minimum >= 0.0)
        && !uses_italic_axis
        && !typeface.is_italic(),
    }
  }
}

/// The index of each face of the font file `data`, the first index of a face its collection lists
/// at several.
fn face_indices(data: &[u8]) -> impl Iterator<Item = u32> + '_ {
  let collection = data.starts_with(b"ttcf");
  let single = (!collection && FontRef::new(data).is_ok()).then_some(0);
  let offsets = if collection {
    collection_offsets(data).unwrap_or_default()
  } else {
    &[]
  };
  let mut seen = FxHashSet::default();
  single.into_iter().chain(
    offsets
      .iter()
      .enumerate()
      .filter_map(move |(index, offset)| seen.insert(*offset).then_some(index as u32)),
  )
}

/// TTC 1.1 and 2.1 put the extended directory list after the legacy list and any DSIG fields.
fn collection_offsets(data: &[u8]) -> Result<&[[u8; 4]], Truncated> {
  let mut header = Bytes::new(data).at(4)?;
  let major = header.u16_be()?;
  let minor = header.u16_be()?;
  let count = header.u32_be()?;
  let legacy = header.list::<4>(count)?;
  if matches!(major, 1 | 2) && minor >= 1 {
    if major == 2 {
      header.skip(12)?;
    }
    let count = header.u32_be()?;
    header.list(count)
  } else {
    Ok(legacy)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  const GEIST: &str = "../assets/fonts/geist/Geist[wght].woff2";
  const ARCHIVO: &str = "../assets/fonts/archivo/Archivo-VariableFont_wdth,wght.ttf";
  const INTER: &str = "../assets/fonts/inter/inter-latin-opsz-wght-normal.woff2";
  const POPPINS: &str = "../assets/fonts/poppins/poppins-v24-devanagari_latin-regular.woff2";
  const POPPINS_BOLD: &str = "../assets/fonts/poppins/poppins-v24-devanagari_latin-700.woff2";

  fn face(path: &str, descriptors: FontFaceDescriptors, css_connected: bool) -> FontFace {
    let typeface = Typeface::from_asset(path).remove(0);

    FontFace::new(
      "Face".into(),
      descriptors,
      FaceSource::Loaded(typeface),
      css_connected,
    )
  }

  fn plain(path: &str) -> FontFace {
    face(path, FontFaceDescriptors::default(), false)
  }

  fn instance(face: &FontFace, selection: &FontSelection) -> FaceInstance {
    face.instance(face.typeface().unwrap(), selection)
  }

  /// The value `face` sets the axis `tag` to, none at its default.
  fn axis(face: &FontFace, selection: &FontSelection, tag: Tag) -> Option<f32> {
    instance(face, selection)
      .variations
      .iter()
      .find(|variation| variation.tag == tag)
      .map(|variation| variation.value)
  }

  fn weight(weight: f32) -> FontSelection {
    FontSelection::new(weight, 100.0, 0.0)
  }

  #[test]
  fn auto_descriptors_read_the_face() {
    let geist = plain(GEIST).capabilities;

    assert_eq!(geist.weight, Range::new(100.0, 900.0));
    assert_eq!(geist.width, Range::single(100.0));
    assert_eq!(geist.slope, Range::single(0.0));
    assert_eq!(
      plain(POPPINS_BOLD).capabilities.weight,
      Range::single(700.0)
    );
    assert_ne!(plain(ARCHIVO).capabilities.width, Range::single(100.0));
    assert_eq!(
      face(GEIST, FontFaceDescriptors::default(), true).capabilities,
      Capabilities::NORMAL
    );
  }

  #[test]
  fn descriptors_set_ranges_in_either_order() {
    let described = |weight| {
      face(
        GEIST,
        FontFaceDescriptors {
          weight: Some(weight),
          slope: Some((14.0, 14.0)),
          ..Default::default()
        },
        false,
      )
      .capabilities
    };
    let set = described((700.0, 400.0));

    assert_eq!(set.weight, Range::new(400.0, 700.0));
    assert_eq!(set.slope, Range::single(ITALIC));
    assert_eq!(described((0.0, 400.0)), plain(GEIST).capabilities);
  }

  #[test]
  fn a_variable_face_follows_the_requested_weight() {
    for css_connected in [false, true] {
      let geist = face(GEIST, FontFaceDescriptors::default(), css_connected);

      assert_eq!(axis(&geist, &weight(350.0), WGHT), Some(350.0));
      assert_eq!(axis(&geist, &weight(1000.0), WGHT), Some(900.0));
      assert!(!instance(&geist, &weight(700.0)).synthetic_bold);
    }

    let light = face(
      GEIST,
      FontFaceDescriptors {
        weight: Some((300.0, 500.0)),
        ..Default::default()
      },
      false,
    );

    assert_eq!(axis(&light, &weight(800.0), WGHT), Some(500.0));
    assert!(instance(&light, &weight(800.0)).synthetic_bold);
  }

  #[test]
  fn a_missing_bold_or_italic_is_synthesized() {
    let poppins = plain(POPPINS);
    let mut both = FontSelection::new(700.0, 100.0, ITALIC);
    let drawn = instance(&poppins, &both);

    assert!(drawn.synthetic_bold && drawn.synthetic_italic);
    assert!(drawn.variations.is_empty());
    assert!(!instance(&poppins, &FontSelection::new(400.0, 100.0, 10.0)).synthetic_italic);

    let bold = instance(&plain(POPPINS_BOLD), &both);

    assert!(!bold.synthetic_bold && bold.synthetic_italic);

    both.synthetic_bold_allowed = false;
    both.synthetic_italic_allowed = false;

    let drawn = instance(&poppins, &both);

    assert!(!drawn.synthetic_bold && !drawn.synthetic_italic);
  }

  #[test]
  fn a_style_s_axis_settings_win_over_the_descriptor_s() {
    let set = |tag, value| Variation { tag, value };
    let geist = face(
      GEIST,
      FontFaceDescriptors {
        variation_settings: vec![set(WGHT, 300.0), set(WGHT, 350.0)],
        ..Default::default()
      },
      false,
    );
    let mut selection = weight(700.0);

    assert_eq!(axis(&geist, &selection, WGHT), Some(350.0));

    selection.variation_settings = [set(WGHT, 800.0)].into_iter().collect();

    assert_eq!(axis(&geist, &selection, WGHT), Some(800.0));
  }

  #[test]
  fn optical_sizing_follows_the_size_unless_set() {
    let inter = plain(INTER);
    let mut selection = weight(400.0);

    assert_eq!(axis(&inter, &selection, OPSZ), None);

    selection.optical_size = Some(24.0);

    assert_eq!(axis(&inter, &selection, OPSZ), Some(24.0));

    selection.variation_settings = [Variation {
      tag: OPSZ,
      value: 18.0,
    }]
    .into_iter()
    .collect();

    assert_eq!(axis(&inter, &selection, OPSZ), Some(18.0));
  }

  #[test]
  fn a_face_its_collection_lists_twice_counts_once() {
    let (data, _) = Typeface::read_asset("../assets/fonts/geist/GeistDuo.ttc");
    let mut bytes = (*data).as_ref().to_vec();

    assert_eq!(face_indices(&bytes).collect::<Vec<_>>(), [0, 1]);

    bytes.copy_within(12..16, 16);
    assert_eq!(face_indices(&bytes).collect::<Vec<_>>(), [0]);
  }

  #[test]
  fn an_extended_collection_uses_the_extended_list() {
    for major in [1u16, 2] {
      let mut data = b"ttcf".to_vec();
      data.extend(major.to_be_bytes());
      data.extend(1u16.to_be_bytes());
      data.extend([1u32, 44].map(u32::to_be_bytes).concat());
      if major == 2 {
        data.extend([0; 12]);
      }
      data.extend([3u32, 48, 48, 44].map(u32::to_be_bytes).concat());
      assert_eq!(face_indices(&data).collect::<Vec<_>>(), [0, 2]);
      data.pop();
      assert_eq!(face_indices(&data).count(), 0);
    }
  }

  #[test]
  fn an_incomplete_collection_has_no_faces() {
    let (data, _) = Typeface::read_asset("../assets/fonts/geist/GeistDuo.ttc");
    let header = &(*data).as_ref()[..12];

    for length in 0..=header.len() {
      assert_eq!(face_indices(&header[..length]).count(), 0);
    }
  }
}
