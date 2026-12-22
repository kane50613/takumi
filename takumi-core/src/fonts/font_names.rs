//! The strings a font's [`name`](https://learn.microsoft.com/en-us/typography/opentype/spec/name)
//! table gives.

use skrifa::{
  FontRef,
  raw::{
    TableProvider,
    tables::name::{Name, NameRecord},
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

/// The string `font` gives for `id`, in English when it has one, else its first.
pub fn english_name(font: &FontRef<'_>, id: StringId) -> Option<String> {
  let table = font.name().ok()?;
  let mut best: Option<(Suitability, &NameRecord)> = None;

  for record in table.name_record() {
    if record.name_id() != id {
      continue;
    }

    let suitability = Suitability::of(&table, record);

    if best.is_none_or(|(best, _)| suitability > best) {
      best = Some((suitability, record));
    }
  }

  best.map(|(_, record)| string(&table, record))
}

/// Whether `font` gives `name` for `id` in any language, ignoring ASCII case.
#[cfg(feature = "font-face")]
pub(crate) fn has_name(font: &FontRef<'_>, id: StringId, name: &str) -> bool {
  font.name().is_ok_and(|table| {
    table
      .name_record()
      .iter()
      .any(|record| record.name_id() == id && string(&table, record).eq_ignore_ascii_case(name))
  })
}

fn string(table: &Name<'_>, record: &NameRecord) -> String {
  record
    .string(table.string_data())
    .map(|string| string.chars().collect())
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
  use skrifa::{FontRef, MetadataProvider, string::StringId};

  use super::english_name;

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
