//! The writer [`Glyph`] implementation and its ToUnicode span mapping.

use std::{borrow::Cow, ops::Range};

use indexmap::IndexSet;
use takumi_core::{
  geometry::{PathCommand, Point},
  layout::inline::{PositionedInlineRun, ShapedRun},
  path::Path,
  resources::glyph::{ResolvedBitmapGlyph, ResolvedGlyph},
};

use crate::{
  options::{PdfError, UncoveredText},
  paint::{normalized, pdf_path},
  writer::{
    num::NormalizedF32,
    surface::{Location, Surface},
    text::{Glyph, GlyphId},
  },
};

const NO_BREAK_SPACE: char = '\u{A0}';

/// A run's colour glyphs, which a shadow fills as silhouettes, as Blink's does through `SrcIn`.
pub(crate) struct ColorGlyphs<'r> {
  /// The colour-layered outlines, placed, each with the alpha its layer paints at; the opaque
  /// layers joined into one path.
  outlines: Vec<(NormalizedF32, Path)>,
  /// The bitmap glyphs, each with its origin.
  #[cfg_attr(not(feature = "images"), expect(dead_code))]
  pub(crate) bitmaps: Vec<(&'r ResolvedBitmapGlyph, Point<f32>)>,
}

impl<'r> ColorGlyphs<'r> {
  /// The colour glyphs of `run` placed from `origin`.
  pub(crate) fn of(run: &'r PositionedInlineRun, origin: Point<f32>) -> Self {
    let mut opaque: Vec<PathCommand> = Vec::new();
    let mut outlines = Vec::new();
    let mut bitmaps = Vec::new();

    for glyph in &run.glyph_run.glyphs {
      let at = Point {
        x: origin.x + glyph.x,
        y: origin.y + glyph.y,
      };

      match run.resolved_glyphs.get(&glyph.id).map(AsRef::as_ref) {
        Some(ResolvedGlyph::Outline(outline)) => {
          for (color, paths) in run.resolve_color_layers(outline, run.glyph_run.brush.color) {
            let placed = paths
              .iter()
              .map(|command| command.map_points(|point| point + at));

            match color.0[3] {
              0 => {}
              u8::MAX => opaque.extend(placed),
              alpha => outlines.extend(
                pdf_path(&placed.collect::<Vec<_>>(), Point::ZERO)
                  .map(|path| (normalized(f32::from(alpha) / 255.0), path)),
              ),
            }
          }
        }
        Some(ResolvedGlyph::Bitmap(bitmap)) => {
          bitmaps.push((bitmap, at));
        }
        None => {}
      }
    }

    outlines.extend(pdf_path(&opaque, Point::ZERO).map(|path| (NormalizedF32::ONE, path)));

    Self { outlines, bitmaps }
  }

  /// Fills and strokes the colour-layered outlines with the surface's paint, each layer at its
  /// alpha, as a shadow's `SrcIn` keeps the alpha the glyph paints with.
  pub(crate) fn draw_outlines(&self, surface: &mut Surface) {
    for (alpha, path) in &self.outlines {
      let translucent = *alpha != NormalizedF32::ONE;

      if translucent {
        surface.push_opacity(*alpha);
      }
      surface.draw_path(path);
      if translucent {
        surface.pop();
      }
    }
  }

  /// Whether `run` paints the glyph `id` in the font's own colours.
  pub(crate) fn contains(run: &PositionedInlineRun, id: GlyphId) -> bool {
    match run.resolved_glyphs.get(&id.to_u32()).map(AsRef::as_ref) {
      Some(ResolvedGlyph::Outline(outline)) => outline.color_layers().is_some(),
      Some(ResolvedGlyph::Bitmap(_)) => true,
      None => false,
    }
  }
}

/// The characters no registered font covers, and what the render does with them.
pub(crate) struct Uncovered {
  policy: UncoveredText,
  /// The standard that forbids [`UncoveredText::Placeholder`], if one applies.
  forbidden_by: Option<&'static str>,
  /// In the order the render met them.
  characters: IndexSet<char>,
}

impl Uncovered {
  pub(crate) fn new(policy: UncoveredText, forbidden_by: Option<&'static str>) -> Self {
    Self {
      policy,
      forbidden_by,
      characters: IndexSet::new(),
    }
  }

  fn draws_placeholder(&self) -> bool {
    self.policy != UncoveredText::Blank && self.forbidden_by.is_none()
  }

  /// Fonts leave control characters out, so one is no sign of a missing font.
  fn record(&mut self, character: char) {
    if !character.is_control() {
      self.characters.insert(character);
    }
  }

  pub(crate) fn into_error(self) -> Option<PdfError> {
    if self.characters.is_empty() {
      return None;
    }
    let named = self
      .characters
      .iter()
      .map(|&character| format!("{character} (U+{:04X})", character as u32))
      .collect::<Vec<_>>()
      .join(", ");

    match (self.policy, self.forbidden_by) {
      (UncoveredText::Error, _) => Some(PdfError::UncoveredCharacters(named)),
      (UncoveredText::Placeholder, Some(standard)) => Some(PdfError::PlaceholderForbidden {
        characters: named,
        standard,
      }),
      _ => None,
    }
  }
}

/// `text` as a reader copies it, with a space for each control character, as Chrome prints it. One
/// past ASCII becomes a no-break space, which keeps the byte offsets of the text after it.
pub(crate) fn readable(text: &str) -> Cow<'_, str> {
  let is_unreadable =
    |character: char| character.is_control() && !matches!(character, '\t' | '\n' | '\r');

  if !text.contains(is_unreadable) {
    return Cow::Borrowed(text);
  }

  text
    .chars()
    .map(|character| match character {
      _ if !is_unreadable(character) => character,
      _ if character.is_ascii() => ' ',
      _ => NO_BREAK_SPACE,
    })
    .collect()
}

/// The run's glyphs, each with the source text it maps to.
pub(crate) fn run_glyphs(
  shaped: &ShapedRun,
  run_text: &str,
  uncovered: &mut Uncovered,
) -> Vec<PdfGlyph> {
  let clusters = cluster_spans(shaped, run_text);

  if let Some(clusters) = &clusters {
    collect_uncovered(shaped, run_text, clusters, uncovered);
  }

  let mut spans = clusters
    // Alignment unknown: map every glyph to the whole run.
    .unwrap_or_else(|| vec![0..run_text.len(); shaped.glyphs.len()]);

  merge_overlapping_spans(&mut spans);
  shaped
    .glyphs
    .iter()
    .zip(spans)
    .filter(|(glyph, _)| glyph.id != 0 || uncovered.draws_placeholder())
    .map(|(glyph, range)| PdfGlyph {
      id: GlyphId::new(glyph.id),
      x_offset: glyph.x / shaped.font_size,
      y_offset: -glyph.y / shaped.font_size,
      range,
    })
    .collect()
}

/// Adds the characters that came out as `.notdef`, from the shaper's unmerged clusters.
fn collect_uncovered(
  shaped: &ShapedRun,
  run_text: &str,
  clusters: &[Range<usize>],
  uncovered: &mut Uncovered,
) {
  for (glyph, cluster) in shaped.glyphs.iter().zip(clusters) {
    if glyph.id != 0 {
      continue;
    }
    for character in run_text.get(cluster.clone()).unwrap_or_default().chars() {
      uncovered.record(character);
    }
  }
}

/// Each glyph's bytes in `run_text`, `None` when the clusters do not line up.
fn cluster_spans(shaped: &ShapedRun, run_text: &str) -> Option<Vec<Range<usize>>> {
  if shaped.cluster_ranges.len() != shaped.glyphs.len() {
    return None;
  }

  run_cluster_spans(&shaped.cluster_ranges, shaped.text_range.start, run_text)
}

/// `clusters` rebased onto `run_text`, or `None` when one falls inside a character.
fn run_cluster_spans(
  clusters: &[Range<usize>],
  base: usize,
  run_text: &str,
) -> Option<Vec<Range<usize>>> {
  let spans: Vec<Range<usize>> = clusters
    .iter()
    .map(|range| {
      let start = range.start.saturating_sub(base).min(run_text.len());
      let end = range.end.saturating_sub(base).min(run_text.len());

      if start <= end { start..end } else { 0..0 }
    })
    .collect();

  spans
    .iter()
    .all(|span| run_text.is_char_boundary(span.start) && run_text.is_char_boundary(span.end))
    .then_some(spans)
}

/// Merges overlapping glyph ranges, so the writer emits them under one `/ActualText`.
fn merge_overlapping_spans(spans: &mut [Range<usize>]) {
  let mut group = 0;

  for index in 1..spans.len() {
    if !spans_overlap(&spans[group], &spans[index]) {
      group = index;
      continue;
    }
    let union = spans[group].start.min(spans[index].start)..spans[group].end.max(spans[index].end);

    for span in &mut spans[group..=index] {
      *span = union.clone();
    }
  }
}

fn spans_overlap(left: &Range<usize>, right: &Range<usize>) -> bool {
  left.start < right.end && right.start < left.end
}

/// A positioned glyph with em-normalized offsets, which the writer scales by the size it asks with.
#[derive(Clone)]
pub(crate) struct PdfGlyph {
  pub(crate) id: GlyphId,
  pub(crate) x_offset: f32,
  pub(crate) y_offset: f32,
  pub(crate) range: Range<usize>,
}

impl Glyph for PdfGlyph {
  fn glyph_id(&self) -> GlyphId {
    self.id
  }

  fn text_range(&self) -> Range<usize> {
    self.range.clone()
  }

  fn x_advance(&self, _size: f32) -> f32 {
    0.0
  }

  fn x_offset(&self, size: f32) -> f32 {
    self.x_offset * size
  }

  fn y_offset(&self, size: f32) -> f32 {
    self.y_offset * size
  }

  fn y_advance(&self, _size: f32) -> f32 {
    0.0
  }

  fn location(&self) -> Option<Location> {
    None
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn a_control_character_reads_as_a_space_of_its_length() {
    assert_eq!(readable("a\u{B}b\u{85}c\td"), "a b\u{A0}c\td");
    assert!(matches!(readable("a\tb"), Cow::Borrowed(_)));
  }

  #[test]
  fn overlapping_spans_share_one_range() {
    // A consonant and its matra, twice, around a space.
    let mut spans = vec![0..3, 0..6, 6..9, 6..12, 12..13];

    merge_overlapping_spans(&mut spans);
    assert_eq!(spans, vec![0..6, 0..6, 6..12, 6..12, 12..13]);
  }

  #[test]
  fn clusters_inside_a_character_do_not_line_up() {
    let run_text = "يحب الناس القهوة";
    let skewed = [26..28, 24..26, 22..24, 21..22, 49..51];

    assert_eq!(run_cluster_spans(&skewed, 21, run_text), None);
  }

  #[test]
  fn clusters_on_character_boundaries_are_rebased() {
    let run_text = "الو";
    let clusters = [25..27, 23..25, 21..23];

    assert_eq!(
      run_cluster_spans(&clusters, 21, run_text),
      Some(vec![4..6, 2..4, 0..2])
    );
  }

  #[test]
  fn disjoint_spans_stay_apart() {
    let ascending = vec![0..1, 1..2, 2..3];
    let descending = vec![4..6, 2..4, 0..2];

    for original in [ascending, descending] {
      let mut spans = original.clone();

      merge_overlapping_spans(&mut spans);
      assert_eq!(spans, original);
    }
  }
}
