//! A decoded font: its axes, its names, and the shaping tables every size of it shares.

use crate::content_key::ContentKey;
use std::{
  fmt::{self, Debug, Formatter},
  ops::RangeInclusive,
  sync::{Arc, Mutex, OnceLock, PoisonError},
};

use harfrust::{
  Direction, Feature, Language, Script, ShapePlan, ShapePlanKey, Tag,
  font::{Blob, Font as ShapingFont},
};
use skrifa::{
  FontRef, MetadataProvider,
  attribute::{Attributes, Style},
  raw::{
    TableProvider,
    tables::name::{Encoding, NameString},
  },
  string::StringId,
};

use super::{
  face_set::fold_family_name,
  selection::{BOLD, Capabilities, ITALIC, Range},
};
use crate::resources::font::{FontBlob, SharedBytes, has_color_table};

/// The `unitsPerEm` range OTS accepts, as [`head.cc`](https://github.com/khaledhosny/ots/blob/main/src/head.cc) checks it.
pub(crate) const UNITS_PER_EM_RANGE: RangeInclusive<u16> = 16..=16384;

pub(crate) const ITAL: Tag = Tag::new(b"ital");
pub(crate) const OPSZ: Tag = Tag::new(b"opsz");
pub(crate) const SLNT: Tag = Tag::new(b"slnt");
pub(crate) const WDTH: Tag = Tag::new(b"wdth");
pub(crate) const WGHT: Tag = Tag::new(b"wght");

/// Past this many shape plans a face starts over, since each `font-feature-settings` compiles its own.
const MAX_SHAPE_PLANS: usize = 64;

/// One `fvar` axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct VariationAxis {
  pub(crate) tag: Tag,
  pub(crate) minimum: f32,
  pub(crate) default: f32,
  pub(crate) maximum: f32,
}

/// The family a face names, shared by every registration of the face.
pub(crate) struct FamilyName {
  pub(crate) name: Arc<str>,
  /// The name by [`fold_family_name`].
  pub(crate) key: Arc<str>,
}

/// A font file's face at one index.
pub(crate) struct Typeface {
  pub(crate) data: SharedBytes,
  /// The id glyph caches key the bytes by.
  pub(crate) id: ContentKey,
  /// The face's index in its collection.
  pub(crate) index: u32,
  pub(crate) axes: Vec<VariationAxis>,
  /// The default instance's weight, width, and slope.
  pub(crate) attributes: Attributes,
  /// Whether the face has a color glyph table a browser accepts.
  pub(crate) is_color: bool,
  /// What [`Self::family`] read, once.
  family: OnceLock<Option<FamilyName>>,
  /// The default instance harfrust shapes with, built once, so every size, variation, and render
  /// of the face shares its layout tables.
  shaping_font: OnceLock<Option<ShapingFont>>,
  shape_plans: Mutex<Vec<Arc<ShapePlan>>>,
}

impl Typeface {
  /// The face at `index` of `data`, or none when it does not parse or its `unitsPerEm` falls
  /// outside the range OTS accepts.
  pub(crate) fn new(data: SharedBytes, id: ContentKey, index: u32) -> Option<Self> {
    let font = FontRef::from_index((*data).as_ref(), index).ok()?;

    if !UNITS_PER_EM_RANGE.contains(&font.head().ok()?.units_per_em()) {
      return None;
    }

    let axes = font
      .axes()
      .iter()
      .map(|axis| VariationAxis {
        tag: Tag::new(&axis.tag().to_be_bytes()),
        minimum: axis.min_value(),
        default: axis.default_value(),
        maximum: axis.max_value(),
      })
      .collect();
    let attributes = font.attributes();
    let is_color = has_color_table(&font);

    Some(Self {
      data,
      id,
      index,
      axes,
      attributes,
      is_color,
      family: OnceLock::new(),
      shaping_font: OnceLock::new(),
      shape_plans: Mutex::default(),
    })
  }

  /// The face's default instance as harfrust shapes with it; none when it does not parse.
  pub(crate) fn shaping_font(&self) -> Option<&ShapingFont> {
    self
      .shaping_font
      .get_or_init(|| ShapingFont::new(Blob::from(Arc::clone(&self.data)), self.index))
      .as_ref()
  }

  /// The plan `font`, an instance of this face, shapes a segment of `script` with, compiled once
  /// for every size and render, as HarfBuzz's `hb_shape_plan_create_cached` keeps plans on the face.
  pub(crate) fn shape_plan(
    &self,
    font: &ShapingFont,
    direction: Direction,
    script: Script,
    language: Option<&Language>,
    features: &[Feature],
  ) -> Arc<ShapePlan> {
    let key = ShapePlanKey::new(font, Some(script), direction)
      .language(language)
      .features(features);
    let mut plans = self
      .shape_plans
      .lock()
      .unwrap_or_else(PoisonError::into_inner);

    if let Some(plan) = plans.iter().find(|plan| key.matches(plan)) {
      return Arc::clone(plan);
    }

    if plans.len() >= MAX_SHAPE_PLANS {
      plans.clear();
    }

    let plan = Arc::new(ShapePlan::new(
      font,
      direction,
      Some(script),
      language,
      features,
    ));

    plans.push(Arc::clone(&plan));
    plan
  }

  /// The sfnt bytes and the id glyph caches key them by.
  pub(crate) fn blob(&self) -> FontBlob {
    FontBlob::new(Arc::clone(&self.data), self.id)
  }

  /// What tells the face apart from every other: its file's id and its index there.
  pub(crate) fn key(&self) -> (ContentKey, u32) {
    (self.id, self.index)
  }

  pub(crate) fn font_ref(&self) -> Option<FontRef<'_>> {
    FontRef::from_index((*self.data).as_ref(), self.index).ok()
  }

  /// The typographic family name, else the family name, each in
  /// English when the face has it.
  pub(crate) fn family(&self) -> Option<&FamilyName> {
    self
      .family
      .get_or_init(|| {
        let name: Arc<str> = self.family_name()?.into();
        let key = fold_family_name(&name);

        Some(FamilyName {
          key: if *name == *key {
            Arc::clone(&name)
          } else {
            key.into()
          },
          name,
        })
      })
      .as_ref()
  }

  fn family_name(&self) -> Option<String> {
    names(&self.font_ref()?)
      .filter(|(id, ..)| {
        matches!(
          *id,
          StringId::TYPOGRAPHIC_FAMILY_NAME | StringId::FAMILY_NAME
        )
      })
      .min_by_key(|&(id, rank, _)| (id != StringId::TYPOGRAPHIC_FAMILY_NAME, rank))
      .map(|(.., name)| name.chars().collect())
  }

  /// Whether `name` is the face's full font name or PostScript name, as `local()` asks for
  /// it, ignoring ASCII case.
  #[cfg(feature = "font-face")]
  pub(crate) fn has_unique_name(&self, name: &str) -> bool {
    let Some(font) = self.font_ref() else {
      return false;
    };

    names(&font)
      .filter(|(id, ..)| matches!(*id, StringId::FULL_NAME | StringId::POSTSCRIPT_NAME))
      .any(|(.., unique_name)| {
        unique_name
          .chars()
          .map(|character| character.to_ascii_lowercase())
          .eq(name.chars().map(|character| character.to_ascii_lowercase()))
      })
  }

  pub(crate) fn is_bold(&self) -> bool {
    self.attributes.weight.value() >= BOLD
  }

  pub(crate) fn is_italic(&self) -> bool {
    self.attributes.style != Style::Normal
  }

  /// The values the axis `tag` spans, none without the axis or when its bounds are out of order.
  pub(crate) fn axis_range(&self, tag: Tag) -> Option<Range> {
    self
      .axes
      .iter()
      .find(|axis| axis.tag == tag && axis.minimum <= axis.maximum)
      .map(|axis| Range::new(axis.minimum, axis.maximum))
  }

  /// Whether the `ital` axis reaches italic.
  pub(crate) fn has_italic_axis(&self) -> bool {
    self
      .axis_range(ITAL)
      .is_some_and(|range| range.clamp(1.0) == 1.0)
  }

  /// What `auto` descriptors read from the face: the ranges of its `wght`, `wdth`, and `slnt`
  /// axes, else the default instance's own values, with an `ital` axis reaching italic.
  /// <https://drafts.csswg.org/css-fonts-4/#font-prop-desc>
  pub(crate) fn capabilities(&self) -> Capabilities {
    // `post` angles turn counter-clockwise, CSS oblique angles clockwise.
    let mut slope = Range::single(match self.attributes.style {
      Style::Normal => 0.0,
      Style::Oblique(Some(angle)) if angle != 0.0 => -angle,
      Style::Italic | Style::Oblique(_) => ITALIC,
    });

    if let Some(slant) = self.axis_range(SLNT) {
      slope = slope.union(Range::new(-slant.maximum, -slant.minimum));
    }

    if self.has_italic_axis() {
      slope = slope.union(Range::single(ITALIC));
    }

    Capabilities {
      width: self
        .axis_range(WDTH)
        .unwrap_or_else(|| Range::single(self.attributes.stretch.percentage())),
      slope,
      weight: self
        .axis_range(WGHT)
        .unwrap_or_else(|| Range::single(self.attributes.weight.value())),
    }
  }

  /// The decoded asset at `path`, from the crate root, and its id.
  #[cfg(test)]
  pub(crate) fn read_asset(path: &str) -> (SharedBytes, ContentKey) {
    use std::{fs::read, path::Path};

    use crate::resources::font::FontSource;

    let bytes = read(Path::new(env!("CARGO_MANIFEST_DIR")).join(path)).unwrap();

    FontSource::from(bytes).into_sfnt_with_id().unwrap()
  }

  /// The faces of the asset at `path`, from the crate root.
  #[cfg(test)]
  pub(crate) fn from_asset(path: &str) -> Vec<Arc<Self>> {
    use skrifa::raw::FileRef;

    let (data, id) = Self::read_asset(path);
    let count = FileRef::new((*data).as_ref()).unwrap().fonts().count();

    (0..count as u32)
      .map(|index| Arc::new(Self::new(Arc::clone(&data), id, index).unwrap()))
      .collect()
  }
}

impl Debug for Typeface {
  fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
    f.debug_struct("Typeface")
      .field("id", &self.id)
      .field("index", &self.index)
      .field("axes", &self.axes)
      .field("attributes", &self.attributes)
      .finish_non_exhaustive()
  }
}

/// The names `font` gives, each with the rank of its language: American English, English, none, and
/// any other.
fn names<'f>(font: &FontRef<'f>) -> impl Iterator<Item = (StringId, u8, NameString<'f>)> + use<'f> {
  const MACINTOSH: u16 = 1;
  const WINDOWS: u16 = 3;
  /// The first language id that counts the tags of a version 1 table.
  /// <https://learn.microsoft.com/en-us/typography/opentype/spec/name#naming-table-version-1>
  const FIRST_TAG: u16 = 0x8000;
  /// The strings start at a 16-bit offset, after a 6-byte header and 12 bytes for each record.
  const MAX_RECORDS: usize = (u16::MAX as usize - 6) / 12;

  font.name().into_iter().flat_map(|table| {
    let records = table.name_record().iter().take(MAX_RECORDS);

    records.filter_map(move |record| {
      if Encoding::new(record.platform_id(), record.encoding_id()) == Encoding::Unknown {
        return None;
      }

      let rank = match (record.platform_id(), record.language_id()) {
        (MACINTOSH | WINDOWS, 0x0409) => 0,
        (MACINTOSH | WINDOWS, 0) => 1,
        (_, language @ FIRST_TAG..) => {
          let tag = table
            .lang_tag_record()
            .and_then(|tags| tags.get(usize::from(language - FIRST_TAG)))
            .and_then(|tag| tag.lang_tag(table.string_data()).ok());

          match tag {
            Some(tag) if tag.chars().eq("en-US".chars()) => 0,
            Some(tag) if tag.chars().eq("en".chars()) => 1,
            None => 2,
            Some(_) => 3,
          }
        }
        (MACINTOSH | WINDOWS, _) => 3,
        _ => 2,
      };

      Some((
        record.name_id(),
        rank,
        record.string(table.string_data()).ok()?,
      ))
    })
  })
}

#[cfg(test)]
mod tests {
  use super::*;

  /// A font of one `name` table of version 1, with a family name for each language `tag`.
  fn tagged_font(names: &[(&str, &str)]) -> Vec<u8> {
    let count = names.len() as u16;
    let (mut records, mut tags, mut strings) = (Vec::new(), Vec::new(), Vec::new());
    let mut store = |text: &str| {
      let offset = strings.len() as u16;

      strings.extend(text.encode_utf16().flat_map(u16::to_be_bytes));
      [strings.len() as u16 - offset, offset]
    };

    for (index, (tag, name)) in (0..).zip(names) {
      records.extend([3, 1, 0x8000 + index, 1]);
      records.extend(store(name));
      tags.extend(store(tag));
    }

    let table = [1, count, 8 + 16 * count]
      .into_iter()
      .chain(records)
      .chain([count])
      .chain(tags)
      .flat_map(u16::to_be_bytes)
      .chain(strings)
      .collect::<Vec<_>>();
    let mut font = Vec::from(*b"\0\x01\0\0\0\x01\0\0\0\0\0\0name\0\0\0\0\0\0\0\x1c");

    font.extend((table.len() as u32).to_be_bytes());
    font.extend(table);
    font
  }

  #[test]
  fn a_family_name_marked_english_by_its_tag_comes_first() {
    let family = |names: &[(&str, &str)]| {
      let font = tagged_font(names);

      self::names(&FontRef::new(&font).unwrap())
        .min_by_key(|&(_, rank, _)| rank)
        .map(|(.., name)| name.to_string())
    };

    assert_eq!(
      family(&[("zh-TW", "宋體"), ("en", "Song"), ("en-US", "Song US")]).as_deref(),
      Some("Song US")
    );
    assert_eq!(
      family(&[("zh-TW", "宋體"), ("en", "Song")]).as_deref(),
      Some("Song")
    );
    assert_eq!(
      family(&[("zh-TW", "宋體"), ("ja", "宋体")]).as_deref(),
      Some("宋體")
    );
  }
}
