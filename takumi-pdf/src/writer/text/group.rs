use crate::{
  glyph::PdfGlyph,
  writer::{
    color::rgb,
    text::{Font, FontContainer, PDFGlyph, cid::Cid, type3::ColoredGlyph},
  },
};
use icu_normalizer::DecomposingNormalizerBorrowed;
use smallvec::SmallVec;

pub(crate) struct Mapped<'a> {
  pub glyph: &'a PdfGlyph,

  pub code: PDFGlyph,
  pub actual: bool,
}
impl FontContainer {
  fn map<'a>(&mut self, glyph: &'a PdfGlyph, color: rgb::Color, text: &str) -> Mapped<'a> {
    let key = ColoredGlyph::new(glyph.id, color);
    let (code, actual) = if let Some(cid) = self.cached_cid(glyph.id) {
      self.cid_font.map(cid, text)
    } else if let Some(index) = self.colors.lookup(&key) {
      (PDFGlyph::Type3(index), self.colors.text(index) != text)
    } else if super::should_outline(self.cid_font.font(), glyph.id) {
      let cid = self.cid_font.add_glyph(glyph.id);
      self.cid_font.map(cid, text)
    } else {
      (PDFGlyph::Type3(self.colors.insert(key, text)), false)
    };
    Mapped {
      glyph,

      code,
      actual,
    }
  }
  /// Keep the order in which the subset assigns codes. At the first ambiguous cluster,
  /// reserve the aliases for reordered characters before assigning the remaining codes.
  pub(crate) fn map_run<'a>(
    &mut self,
    glyphs: &'a [PdfGlyph],
    text: &str,
    color: rgb::Color,
    reversed: bool,
  ) -> SmallVec<[Mapped<'a>; 16]> {
    let mut mapped = SmallVec::new();
    if !reversed {
      for (i, g) in glyphs.iter().enumerate() {
        if glyphs.get(i + 1).is_some_and(|next| next.range == g.range) {
          break;
        }
        let item = self.map(g, color, &text[g.range.start..g.range.end]);
        let actual = item.actual;
        mapped.push(item);
        if actual {
          break;
        }
      }
      if mapped.len() == glyphs.len() {
        return mapped;
      }
    }
    let (unicode, reordered) = cluster_unicode(glyphs, text, self.cid_font.font());
    let aliases = cluster_aliases(glyphs, &unicode, &reordered, self);
    for (i, g) in glyphs.iter().enumerate().skip(mapped.len()) {
      let mut item = if let Some(&Some(cid)) = aliases.get(i) {
        Mapped {
          glyph: g,

          code: PDFGlyph::Cid(cid),
          actual: false,
        }
      } else {
        let chars = unicode
          .get(i)
          .and_then(Option::as_deref)
          .unwrap_or(&text[g.range.start..g.range.end]);
        self.map(g, color, chars)
      };
      item.actual |= glyphs.get(i + 1).is_some_and(|next| next.range == g.range)
        || i > 0 && glyphs[i - 1].range == g.range;
      mapped.push(item);
    }
    mapped
  }
}

/// What each glyph of a multi-glyph cluster maps to in ToUnicode, so a viewer that ignores
/// `/ActualText` reads each of the cluster's characters once, in order.
///
/// A glyph takes its own `cmap` codepoint, as Skia's PDF backend writes it. The glyphs without
/// one split what those leave of the cluster's decomposed text evenly, in glyph order.
/// `None` leaves a glyph to the cluster's whole text: one outside a cluster, or one the leftover
/// characters run out before.
///
/// Where that does not read as the cluster's text, the shaper reordered it, as it does a
/// Devanagari pre-base matra. Such a cluster's text is split over its glyphs as they are shown,
/// whichever draws which character, and the second return value marks them.
fn cluster_unicode(
  glyphs: &[PdfGlyph],
  text: &str,
  font: &Font,
) -> (Vec<Option<String>>, Vec<bool>) {
  if !glyphs.windows(2).any(|pair| pair[0].range == pair[1].range) {
    return (Vec::new(), Vec::new());
  }

  let nfd = DecomposingNormalizerBorrowed::new_nfd();
  let mut unicode = vec![None; glyphs.len()];
  let mut reordered = Vec::new();
  let mut start = 0;

  while let Some(first) = glyphs.get(start) {
    let range = &first.range;
    let end = start
      + glyphs[start..]
        .iter()
        .take_while(|glyph| &glyph.range == range)
        .count();

    if end - start > 1 {
      let cluster = &text[range.start..range.end];
      let mut rest = nfd.normalize(cluster).chars().collect::<Vec<_>>();
      let mut uncovered = Vec::new();

      for (index, glyph) in (start..end).zip(&glyphs[start..end]) {
        let Some(character) = font.codepoint(glyph.id) else {
          uncovered.push(index);
          continue;
        };

        for decomposed in nfd.normalize(character.encode_utf8(&mut [0; 4])).chars() {
          if let Some(at) = rest.iter().position(|&left| left == decomposed) {
            rest.remove(at);
          }
        }

        unicode[index] = Some(character.to_string());
      }

      for (share, &index) in uncovered.iter().enumerate() {
        let from = share * rest.len() / uncovered.len();
        let to = (share + 1) * rest.len() / uncovered.len();

        if from < to {
          unicode[index] = Some(rest[from..to].iter().collect());
        }
      }

      let shown = &unicode[start..end];
      let read = shown
        .iter()
        .flatten()
        .map(String::as_str)
        .collect::<String>();
      // A glyph left to the whole cluster's text reads it a second time.
      let reads_as_cluster =
        shown.iter().all(Option::is_some) && nfd.normalize(&read) == nfd.normalize(cluster);

      // A right-to-left cluster shows its glyphs backwards, which a viewer undoes itself.
      if !reads_as_cluster && !cluster.chars().any(is_right_to_left) {
        split_over(cluster, &mut unicode[start..end]);
        reordered.resize(glyphs.len(), false);
        reordered[start..end].fill(true);
      }
    }

    start = end;
  }

  (unicode, reordered)
}

/// Gives each of `glyphs` its share of `text`, so that in order they read as `text`. With more
/// glyphs than characters the text is taken decomposed, as for a vowel sign drawn on both sides
/// of its base, and a glyph still left without one reads as a word joiner: ToUnicode has no
/// empty entry.
fn split_over(text: &str, glyphs: &mut [Option<String>]) {
  let mut characters = text.chars().collect::<Vec<_>>();

  if characters.len() < glyphs.len() {
    characters = DecomposingNormalizerBorrowed::new_nfd()
      .normalize(text)
      .chars()
      .collect();
  }

  let shares = characters.len().min(glyphs.len());

  for (index, unicode) in glyphs.iter_mut().enumerate() {
    *unicode = Some(if index < shares {
      let from = index * characters.len() / shares;
      let to = (index + 1) * characters.len() / shares;

      characters[from..to].iter().collect()
    } else {
      "\u{2060}".to_string()
    });
  }
}

/// Whether `character` belongs to a script written from right to left.
fn is_right_to_left(character: char) -> bool {
  matches!(character, '\u{0590}'..='\u{08FF}' | '\u{FB1D}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFF}' | '\u{10800}'..='\u{10FFF}' | '\u{1E800}'..='\u{1EFFF}')
}

/// The CID each glyph of a reordered cluster shows under, where its share of the cluster's text
/// is not what the glyph's own CID reads as. Empty when no cluster was reordered.
fn cluster_aliases(
  glyphs: &[PdfGlyph],
  unicode: &[Option<String>],
  reordered: &[bool],
  font_container: &mut FontContainer,
) -> Vec<Option<Cid>> {
  glyphs
    .iter()
    .zip(unicode)
    .zip(reordered)
    .map(|((glyph, text), &reordered)| {
      let text = text.as_deref().filter(|_| reordered)?;

      font_container.alias(glyph.id, text)
    })
    .collect()
}
