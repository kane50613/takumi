//! The strings a font's [`name`](https://learn.microsoft.com/en-us/typography/opentype/spec/name)
//! table gives.

use skrifa::{
  FontRef,
  raw::{
    TableProvider,
    tables::name::{Encoding, Name, NameRecord},
  },
  string::StringId,
};

/// The first language id that indexes the table's own language tags.
const FIRST_LANGUAGE_TAG_ID: u16 = 0x8000;
const MACINTOSH: u16 = 1;
const WINDOWS: u16 = 3;
const MACINTOSH_ENGLISH: u16 = 0;
const WINDOWS_ENGLISH_UNITED_STATES: u16 = 0x0409;

/// How well a string's language suits an English reader, from worst to best.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Suitability {
  Foreign,
  Unspecified,
  English,
  AmericanEnglish,
}

impl Suitability {
  fn of(table: &Name<'_>, record: &NameRecord) -> Self {
    let id = record.language_id();

    if table.version() == 1 && id >= FIRST_LANGUAGE_TAG_ID {
      let tag = table
        .lang_tag_record()
        .and_then(|tags| tags.get(usize::from(id - FIRST_LANGUAGE_TAG_ID)))
        .and_then(|tag| tag.lang_tag(table.string_data()).ok());

      return match tag {
        Some(tag) if tag.chars().eq("en-US".chars()) => Self::AmericanEnglish,
        Some(tag) if tag.chars().eq("en".chars()) => Self::English,
        Some(_) => Self::Foreign,
        None => Self::Unspecified,
      };
    }

    match (record.platform_id(), id) {
      (MACINTOSH | WINDOWS, WINDOWS_ENGLISH_UNITED_STATES) => Self::AmericanEnglish,
      (MACINTOSH | WINDOWS, MACINTOSH_ENGLISH) => Self::English,
      (MACINTOSH | WINDOWS, _) => Self::Foreign,
      _ => Self::Unspecified,
    }
  }
}

/// The string `font` gives for `id`, in English when it has one, else its first that can be read.
pub fn english_name(font: &FontRef<'_>, id: StringId) -> Option<String> {
  let table = font.name().ok()?;
  let mut best = None;

  for record in table.name_record() {
    if record.name_id() != id {
      continue;
    }

    let suitability = Suitability::of(&table, record);

    if best.as_ref().is_none_or(|(best, _)| suitability > *best)
      && let Some(name) = string(&table, record)
    {
      best = Some((suitability, name));
    }
  }

  best.map(|(_, name)| name)
}

/// Whether `font` gives `name` for `id` in any language, ignoring ASCII case.
#[cfg(feature = "font-face")]
pub(crate) fn has_name(font: &FontRef<'_>, id: StringId, name: &str) -> bool {
  font.name().is_ok_and(|table| {
    table.name_record().iter().any(|record| {
      record.name_id() == id
        && string(&table, record).is_some_and(|string| string.eq_ignore_ascii_case(name))
    })
  })
}

/// The string of a record, `None` when it lies outside the table or in an unknown encoding.
fn string(table: &Name<'_>, record: &NameRecord) -> Option<String> {
  if Encoding::new(record.platform_id(), record.encoding_id()) == Encoding::Unknown {
    return None;
  }

  Some(record.string(table.string_data()).ok()?.chars().collect())
}

#[cfg(test)]
mod tests {
  use skrifa::{FontRef, MetadataProvider, string::StringId};

  use super::{MACINTOSH, WINDOWS, WINDOWS_ENGLISH_UNITED_STATES, english_name};

  /// A font of only a `name` table, with a family name for each platform, encoding and language.
  fn font_named(names: &[([u16; 3], &[u8])]) -> Vec<u8> {
    let count = u16::try_from(names.len()).unwrap();
    let mut records = Vec::new();
    let mut strings = Vec::<u8>::new();

    for (ids, string) in names {
      let length = u16::try_from(string.len()).unwrap();
      let offset = u16::try_from(strings.len()).unwrap();

      for field in ids.iter().chain(&[1, length, offset]) {
        records.extend(field.to_be_bytes());
      }
      strings.extend_from_slice(string);
    }

    let mut table = [0, count, 6 + 12 * count].map(u16::to_be_bytes).concat();

    table.extend(records);
    table.extend(strings);

    let mut font = vec![0, 1, 0, 0, 0, 1, 0, 16, 0, 0, 0, 0];

    font.extend(b"name");
    font.extend(
      [0, 28, u32::try_from(table.len()).unwrap()]
        .map(u32::to_be_bytes)
        .concat(),
    );
    font.extend(table);
    font
  }

  #[test]
  fn a_name_that_cannot_be_read_is_passed_over() {
    const MACINTOSH_CHINESE: [u16; 3] = [MACINTOSH, 2, 19];
    const WINDOWS_JAPANESE: [u16; 3] = [WINDOWS, 1, 0x0411];
    const WINDOWS_ENGLISH: [u16; 3] = [WINDOWS, 1, WINDOWS_ENGLISH_UNITED_STATES];

    let data = font_named(&[
      (MACINTOSH_CHINESE, b"\xa4\xa4"),
      (WINDOWS_JAPANESE, b"\0A\0b"),
    ]);
    let font = FontRef::new(&data).unwrap();

    assert_eq!(
      english_name(&font, StringId::FAMILY_NAME).as_deref(),
      Some("Ab")
    );

    let mut data = font_named(&[(WINDOWS_JAPANESE, b"\0A"), (WINDOWS_ENGLISH, b"\0E\0n")]);
    let font = FontRef::new(&data).unwrap();

    assert_eq!(
      english_name(&font, StringId::FAMILY_NAME).as_deref(),
      Some("En")
    );

    // Without its last bytes, the table no longer holds the English string.
    data[27] -= 4;
    data.truncate(data.len() - 4);

    let font = FontRef::new(&data).unwrap();

    assert_eq!(
      english_name(&font, StringId::FAMILY_NAME).as_deref(),
      Some("A")
    );

    let data = font_named(&[(MACINTOSH_CHINESE, b"\xa4\xa4")]);
    let font = FontRef::new(&data).unwrap();

    assert_eq!(english_name(&font, StringId::FAMILY_NAME), None);
  }

  /// skrifa ranks languages from its own table of every id, which these fonts must agree with.
  #[test]
  fn english_names_match_skrifa() {
    for data in [
      &include_bytes!("../../../assets/fonts/archivo/Archivo-VariableFont_wdth,wght.ttf")[..],
      &include_bytes!("../../../assets/fonts/geist/geist-latin-wght-300-800.ttf")[..],
    ] {
      let font = FontRef::new(data).unwrap();

      for id in 0..=25 {
        let id = StringId::new(id);

        assert_eq!(
          english_name(&font, id),
          font
            .localized_strings(id)
            .english_or_first()
            .map(|name| name.chars().collect()),
        );
      }
    }
  }
}
