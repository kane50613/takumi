//! Blink's [`CaseMappingHarfBuzzBufferFiller`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/platform/fonts/shaping/case_mapping_harfbuzz_buffer_filler.cc).

use harfrust::Buffer;

use crate::text::case_map::CaseMap;

/// Blink's `CaseMapIntend`: the case synthesized small capitals draw a run in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(clippy::enum_variant_names, reason = "Blink's names")]
pub(crate) enum CaseMapIntend {
  KeepSameCase,
  UpperCase,
  LowerCase,
}

/// A text in each case its shaping has asked for, mapped once for all of its runs.
#[derive(Default)]
pub(crate) struct CaseMappedTexts {
  // A cached None means that mapping changed the UTF-16 length.
  upper: Option<Option<CaseMappedText>>,
  lower: Option<Option<CaseMappedText>>,
}

/// A whole text mapped to another case.
struct CaseMappedText {
  text: String,
  /// For each character of `text`, the source byte it stands at and its own byte.
  characters: Vec<(usize, usize)>,
}

impl CaseMappedText {
  /// `mapped` against its `source`, or none when it does not keep the source's UTF-16 length.
  /// Blink adds the mapped text at its source's UTF-16 offsets; a mapped character takes the
  /// source character at its offset.
  fn new(source: &str, mapped: String) -> Option<Self> {
    if mapped.encode_utf16().count() != source.encode_utf16().count() {
      return None;
    }

    let mut sources = source
      .char_indices()
      .scan(0, |utf16_offset, (byte, character)| {
        let source = (*utf16_offset, byte);

        *utf16_offset += character.len_utf16();

        Some(source)
      })
      .peekable();
    let mut source_byte = 0;
    let mut utf16_offset = 0;
    let characters = mapped
      .char_indices()
      .map(|(byte, character)| {
        while let Some(&(source_utf16_offset, byte)) = sources.peek() {
          if source_utf16_offset > utf16_offset {
            break;
          }

          source_byte = byte;
          sources.next();
        }

        utf16_offset += character.len_utf16();

        (source_byte, byte)
      })
      .collect();

    Some(Self {
      text: mapped,
      characters,
    })
  }

  /// Adds the characters standing for the source's `start..end`, between their context.
  fn fill_buffer(&self, buffer: &mut Buffer, start: usize, end: usize) {
    let from = |offset| {
      let index = self
        .characters
        .partition_point(|&(source, _)| source < offset);

      let byte = self
        .characters
        .get(index)
        .map_or(self.text.len(), |&(_, byte)| byte);

      (index, byte)
    };
    let ((first, first_byte), (last, last_byte)) = (from(start), from(end));
    let characters = self.text[first_byte..last_byte].chars();

    for (character, &(source, _)) in characters.zip(&self.characters[first..last]) {
      buffer.push(u32::from(character), source as u32);
    }

    buffer.set_pre_context(&self.text[..first_byte]);
    buffer.set_post_context(&self.text[last_byte..]);
  }
}

impl CaseMapIntend {
  /// Blink's `CaseMappingHarfBuzzBufferFiller`, over `text` as `mapped` keeps it.
  pub(crate) fn fill_buffer(
    self,
    buffer: &mut Buffer,
    mapped: &mut CaseMappedTexts,
    locale: Option<&str>,
    text: &str,
    start: usize,
    end: usize,
  ) {
    let mapping = match self {
      Self::KeepSameCase => {
        for (offset, character) in text[start..end].char_indices() {
          buffer.push(u32::from(character), (start + offset) as u32);
        }

        buffer.set_pre_context(&text[..start]);
        buffer.set_post_context(&text[end..]);

        return;
      }
      Self::UpperCase => &mut mapped.upper,
      Self::LowerCase => &mut mapped.lower,
    };
    let case_map = CaseMap::new(locale);
    // Blink maps the whole text, which keeps contextual mappings, when that keeps its UTF-16
    // length, and each character alone otherwise.
    let mapped = mapping.get_or_insert_with(|| {
      let mapped = if self == Self::UpperCase {
        case_map.to_upper(text)
      } else {
        case_map.to_lower(text)
      };

      CaseMappedText::new(text, mapped.into())
    });

    match mapped {
      Some(mapped) => mapped.fill_buffer(buffer, start, end),
      None => self.fill_slow_case(buffer, &case_map, text, start, end),
    }
  }

  /// Blink's `FillSlowCase`: each character's mapping at its cluster.
  fn fill_slow_case(
    self,
    buffer: &mut Buffer,
    case_map: &CaseMap,
    text: &str,
    start: usize,
    end: usize,
  ) {
    let mut character_text = [0; 4];

    for (offset, character) in text[start..end].char_indices() {
      let character_text = character.encode_utf8(&mut character_text);
      let case_mapped_character = if self == Self::UpperCase {
        case_map.to_upper(character_text)
      } else {
        case_map.to_lower(character_text)
      };

      for case_mapped in case_mapped_character.chars() {
        buffer.push(u32::from(case_mapped), (start + offset) as u32);
      }
    }

    buffer.set_pre_context(&text[..start]);
    buffer.set_post_context(&text[end..]);
  }
}
