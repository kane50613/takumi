//! Positioned PDF glyphs and its ToUnicode span mapping.

use std::{borrow::Cow, ops::Range};

use takumi_core::{
  geometry::Point,
  layout::inline::TextFragment,
  path::{Path, PathBuilder},
  resources::glyph::{ColorBudget, ResolvedBitmapGlyph, ResolvedGlyph},
  shadow::SizedShadow,
  style::{Affine, LineJoin, PaintPhase},
};

#[cfg(feature = "images")]
use crate::image::draw_blurred_silhouettes;
use crate::{
  interner::Interner,
  options::{PdfError, UncoveredText},
  paint::{fill_from_rgba, normalized, pdf_path},
  shadow::Band,
  writer::{
    num::NormalizedF32,
    paint::{Fill, Stroke},
    surface::Surface,
    text::{Font, GlyphId},
  },
};

const NO_BREAK_SPACE: char = '\u{A0}';

/// A run's colour glyphs, which a shadow fills as silhouettes, as Blink's does through `SrcIn`.
pub(crate) struct ColorGlyphs<'r> {
  /// The colour-layered outlines, placed, each with the alpha its layer paints at; the opaque
  /// layers joined into one path.
  outlines: Vec<(NormalizedF32, Path)>,
  /// The file the bitmap glyphs are in.
  #[cfg_attr(not(feature = "images"), expect(dead_code))]
  pub(crate) font: &'r [u8],
  /// The bitmap glyphs, each with its origin.
  #[cfg_attr(not(feature = "images"), expect(dead_code))]
  pub(crate) bitmaps: Vec<(&'r ResolvedBitmapGlyph, Point<f32>)>,
}

impl<'r> ColorGlyphs<'r> {
  /// The colour glyphs of `run` placed from `origin`, their outlines while `budget` lasts.
  pub(crate) fn of(run: &'r TextFragment<'_>, origin: Point<f32>, budget: &ColorBudget) -> Self {
    let mut opaque = PathBuilder::new();
    let mut outlines = Vec::new();
    let mut bitmaps = Vec::new();

    for glyph in run.glyphs() {
      let at = Point {
        x: origin.x + glyph.x,
        y: origin.y + glyph.y,
      };

      match run.resolved_glyph(glyph.id).map(AsRef::as_ref) {
        Some(ResolvedGlyph::Outline(outline)) => {
          for (color, paths) in run.resolve_color_layers(outline, run.style.color, budget) {
            let placed = paths
              .iter()
              .map(|command| command.map_points(|point| point + at));

            match color.0[3] {
              0 => {}
              u8::MAX => placed.for_each(|command| opaque.push(command)),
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

    outlines.extend(opaque.finish().map(|path| (NormalizedF32::ONE, path)));

    Self {
      outlines,
      font: run.font_data(),
      bitmaps,
    }
  }

  /// Fills and strokes the colour-layered outlines with `fill` and `stroke`, each layer at its
  /// alpha, as a shadow's `SrcIn` keeps the alpha the glyph paints with.
  pub(crate) fn draw_outlines(
    &self,
    fill: Option<&Fill>,
    stroke: Option<&Stroke>,
    surface: &mut Surface,
  ) {
    for (alpha, path) in &self.outlines {
      let translucent = *alpha != NormalizedF32::ONE;

      if translucent {
        surface.push_opacity(*alpha);
      }
      surface.draw_path(path, fill, stroke);
      if translucent {
        surface.pop();
      }
    }
  }

  /// Whether `run` paints the glyph `id` in the font's own colours.
  pub(crate) fn contains(run: &TextFragment<'_>, id: GlyphId) -> bool {
    match run.resolved_glyph(id.to_u32()).map(AsRef::as_ref) {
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
  characters: Interner<char>,
}

impl Uncovered {
  pub(crate) fn new(policy: UncoveredText, forbidden_by: Option<&'static str>) -> Self {
    Self {
      policy,
      forbidden_by,
      characters: Interner::default(),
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
    if self.characters.values().is_empty() {
      return None;
    }
    let named = self
      .characters
      .values()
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

/// Clamps `cluster` to `run_text`, returning `None` when either endpoint splits a UTF-8 character.
#[inline]
fn clamped_cluster_span(cluster: &Range<usize>, run_text: &str) -> Option<Range<usize>> {
  let text_len = run_text.len();
  let start = cluster.start.min(text_len);
  let end = cluster.end.min(text_len);
  let range = if start <= end { start..end } else { 0..0 };

  (run_text.is_char_boundary(range.start) && run_text.is_char_boundary(range.end)).then_some(range)
}

/// Fills `out` with the run's glyphs, each with the source text it maps to.
pub(crate) fn run_glyphs_into(
  shaped: &TextFragment<'_>,
  font: &Font,
  run_text: &str,
  uncovered: &mut Uncovered,
  out: &mut Vec<PdfGlyph>,
) {
  out.clear();
  let text_len = run_text.len();
  let font_size = shaped.font_size;
  let mut aligned = true;
  let mut has_notdef = false;

  for (glyph, cluster) in shaped.glyphs().zip(shaped.clusters()) {
    let range = match clamped_cluster_span(&cluster, run_text) {
      Some(range) => range,
      None => {
        aligned = false;
        0..0
      }
    };
    if glyph.id == 0 {
      has_notdef = true;
    }

    out.push(PdfGlyph {
      id: GlyphId::new(glyph.id),
      x_offset: glyph.x / font_size,
      y_offset: -glyph.y / font_size,
      range,
    });
  }

  if aligned {
    if has_notdef || font.has_bitmap_strikes() {
      collect_uncovered(out, font, run_text, uncovered);
    }
  } else {
    // Alignment unknown: map every glyph to the whole run.
    for glyph in out.iter_mut() {
      glyph.range = 0..text_len;
    }
  }

  merge_overlapping_spans(out);

  if has_notdef && !uncovered.draws_placeholder() {
    out.retain(|glyph| glyph.id.to_u32() != 0);
  }
}

/// Adds the characters that came out as `.notdef` or whose picture is damaged with no outline behind
/// it, from the shaper's unmerged clusters.
fn collect_uncovered(glyphs: &[PdfGlyph], font: &Font, run_text: &str, uncovered: &mut Uncovered) {
  for glyph in glyphs {
    if glyph.id.to_u32() != 0 && !font.lost_glyph(glyph.id) {
      continue;
    }
    for character in run_text
      .get(glyph.range.start..glyph.range.end)
      .unwrap_or_default()
      .chars()
    {
      uncovered.record(character);
    }
  }
}

/// Merges overlapping glyph ranges, so the writer emits them under one `/ActualText`.
fn merge_overlapping_spans(glyphs: &mut [PdfGlyph]) {
  let mut remaining = glyphs;
  while let Some(first) = remaining.first() {
    let mut union = first.range.start..first.range.end;
    let mut count = 1;
    for next in &remaining[1..] {
      if !spans_overlap(&union, &next.range) {
        break;
      }
      union.start = union.start.min(next.range.start);
      union.end = union.end.max(next.range.end);
      count += 1;
    }
    let (group, tail) = remaining.split_at_mut(count);
    if count > 1 {
      for glyph in group {
        glyph.range = union.clone();
      }
    }
    remaining = tail;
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

/// A run ready to draw: its font, the text its glyphs map to, and where it
/// starts.
pub(crate) struct GlyphRun<'r> {
  pub(crate) font: Font,
  pub(crate) text: Cow<'r, str>,
  pub(crate) glyphs: Vec<PdfGlyph>,
  pub(crate) font_size: f32,
  pub(crate) origin: Point<f32>,
  /// Whether this page owns the run's line and shows its text, not just its outlines.
  pub(crate) owned: bool,
}

impl GlyphRun<'_> {
  pub(crate) fn draw(
    &self,
    outlined: bool,
    fill: Option<&Fill>,
    stroke: Option<&Stroke>,
    surface: &mut Surface,
  ) {
    surface.draw_glyphs(
      self.origin,
      fill,
      stroke,
      &self.glyphs,
      &self.font,
      &self.text,
      self.font_size,
      outlined,
    );
  }

  /// Draws the run in `paint`, and its `-webkit-text-stroke` as a pass of its own.
  pub(crate) fn draw_painted(
    &self,
    run: &TextFragment<'_>,
    paint: &Fill,
    text_stroke: Option<&Stroke>,
    surface: &mut Surface,
  ) {
    let bold = synthetic_stroke(run, paint);
    let Some(text_stroke) = text_stroke else {
      return self.draw(!self.owned, Some(paint), bold.as_ref(), surface);
    };
    let mut painted_fill = false;
    let mut painted_stroke = false;
    let phases = run
      .style
      .parent
      .svg_inherited_data
      .paint_order
      .text_phases();

    for phase in phases {
      match phase {
        PaintPhase::Fill if !painted_fill => {
          painted_fill = true;
          self.draw(!self.owned, Some(paint), bold.as_ref(), surface);
        }
        // Outlined, so the text layer holds the text once.
        PaintPhase::Stroke if !painted_stroke => {
          painted_stroke = true;
          // An outlined color or bitmap glyph would paint its layers or image again.
          let outlines: Vec<_> = self
            .glyphs
            .iter()
            .filter(|glyph| !ColorGlyphs::contains(run, glyph.id))
            .cloned()
            .collect();

          surface.draw_glyphs(
            self.origin,
            None,
            Some(text_stroke),
            &outlines,
            &self.font,
            &self.text,
            self.font_size,
            true,
          );
        }
        _ => {}
      }
    }
  }

  /// Separates the color glyphs, whose shadows use their alpha alone.
  pub(crate) fn silhouettes<'r>(
    &mut self,
    run: &'r TextFragment<'_>,
    surface: &Surface,
  ) -> ColorGlyphs<'r> {
    self
      .glyphs
      .retain(|glyph| !ColorGlyphs::contains(run, glyph.id));
    ColorGlyphs::of(run, self.origin, &surface.sc.color_budget)
  }

  /// Draws the run as a blurred shadow. Each band spreads the glyphs by stroking them, `spread`
  /// wider, inside a group of the band's opacity so the fill and stroke, and neighbouring glyphs,
  /// don't stack where they overlap.
  pub(crate) fn draw_blurred(
    &self,
    colors: &ColorGlyphs<'_>,
    shadow: &SizedShadow,
    rgba: [u8; 4],
    spread: f32,
    surface: &mut Surface,
  ) {
    let opaque = [rgba[0], rgba[1], rgba[2], u8::MAX];
    // The shadow colour's alpha applies once, over bands drawn opaque.
    let translucent = rgba[3] != u8::MAX;

    if translucent {
      surface.push_opacity(normalized(f32::from(rgba[3]) / 255.0));
    }
    for band in Band::of(shadow.blur_radius) {
      let width = 2.0 * band.spread + spread;
      let fill = fill_from_rgba(opaque, 1.0);

      let stroke = (width > 0.0).then(|| {
        let mut stroke = Stroke::solid(fill.paint.clone(), NormalizedF32::ONE, width);

        stroke.outline.line_join = LineJoin::Round;
        stroke
      });
      surface.push_opacity(normalized(band.alpha));
      self.draw(true, Some(&fill), stroke.as_ref(), surface);
      colors.draw_outlines(Some(&fill), stroke.as_ref(), surface);
      surface.pop();
    }
    #[cfg(feature = "images")]
    draw_blurred_silhouettes(
      &colors.bitmaps,
      colors.font,
      shadow.blur_radius,
      opaque,
      surface,
    );
    if translucent {
      surface.pop();
    }
  }
}

/// Shears the text about the run's baseline for faux oblique. Approximate: raster shears each
/// glyph about its own origin.
pub(crate) fn push_oblique(
  shaped: &TextFragment<'_>,
  origin: Point<f32>,
  surface: &mut Surface,
) -> bool {
  let Some(degrees) = shaped.synthetic_skew else {
    return false;
  };
  let tangent = degrees.to_radians().tan();

  surface.push_transform(&Affine {
    a: 1.0,
    b: 0.0,
    c: tangent,
    d: 1.0,
    x: -tangent * (origin.y + shaped.baseline),
    y: 0.0,
  });
  true
}

/// The stroke that fakes bold for a face with no weight of its own to reach, at the width the
/// raster renderer emboldens with.
pub(crate) fn background_stroke(shaped: &TextFragment<'_>, fill: &Fill) -> Option<Stroke> {
  let width = shaped
    .synthetic_bold
    .unwrap_or(0.0)
    .max(shaped.style.stroke_width);

  (width > 0.0).then(|| Stroke::solid(fill.paint.clone(), fill.opacity, width))
}

pub(crate) fn synthetic_stroke(shaped: &TextFragment<'_>, fill: &Fill) -> Option<Stroke> {
  // A colour's alpha lives in the fill's opacity, not its paint, so a stroke
  // built from the paint alone comes out fully opaque.
  Some(Stroke::solid(
    fill.paint.clone(),
    fill.opacity,
    shaped.synthetic_bold?,
  ))
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn a_control_character_reads_as_a_space_of_its_length() {
    assert_eq!(readable("a\u{B}b\u{85}c\td"), "a b\u{A0}c\td");
    assert!(matches!(readable("a\tb"), Cow::Borrowed(_)));
  }

  fn glyph_at(range: Range<usize>) -> PdfGlyph {
    PdfGlyph {
      id: GlyphId::new(1),
      x_offset: 0.0,
      y_offset: 0.0,
      range,
    }
  }

  #[test]
  fn overlapping_spans_share_one_range() {
    // A consonant and its matra, twice, around a space.
    let mut glyphs: Vec<_> = [0..3, 0..6, 6..9, 6..12, 12..13]
      .into_iter()
      .map(glyph_at)
      .collect();

    merge_overlapping_spans(&mut glyphs);
    let ranges: Vec<_> = glyphs.into_iter().map(|g| g.range).collect();
    assert_eq!(ranges, vec![0..6, 0..6, 6..12, 6..12, 12..13]);
  }

  #[test]
  fn clusters_inside_a_character_do_not_line_up() {
    let run_text = "يحب الناس القهوة";
    let skewed = [5..7, 3..5, 1..3, 0..1, 28..30];

    assert!(
      !skewed
        .iter()
        .all(|cluster| clamped_cluster_span(cluster, run_text).is_some())
    );
  }

  #[test]
  fn clusters_on_character_boundaries_line_up() {
    let run_text = "الو";
    let clusters = [4..6, 2..4, 0..2];

    assert!(
      clusters
        .iter()
        .all(|cluster| clamped_cluster_span(cluster, run_text).is_some())
    );
  }

  #[test]
  fn disjoint_spans_stay_apart() {
    let ascending = vec![0..1, 1..2, 2..3];
    let descending = vec![4..6, 2..4, 0..2];

    for original in [ascending, descending] {
      let mut glyphs: Vec<_> = original.iter().cloned().map(glyph_at).collect();

      merge_overlapping_spans(&mut glyphs);
      let ranges: Vec<_> = glyphs.into_iter().map(|g| g.range).collect();
      assert_eq!(ranges, original);
    }
  }
}
