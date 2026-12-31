//! Blink's [`ShapeResult`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/platform/fonts/shaping/shape_result.cc)
//! and `ShapeResultView`, as one type.

use std::{cell::OnceCell, iter::once, mem::replace, ops::Range, ptr, rc::Rc, slice};

use harfrust::{GlyphInfo, GlyphPosition, Script};
use smallvec::SmallVec;

use super::shape_result_spacing::ShapeResultSpacing;
use crate::{
  fonts::{font::Font, simple_font_data::SimpleFontData},
  geometry::Point,
  layout_unit::{InlineLayoutUnit, LayoutUnit, TextRunLayoutUnit},
  style::{Direction as TextDirection, TabSize, TextJustify},
};

/// A glyph, and the character it is for.
#[derive(Debug, Clone, Copy, Default)]
struct Glyph {
  /// The advances of the glyphs before it in its run, in logical order.
  position: InlineLayoutUnit,
  /// Where its cluster starts in the text.
  character: u32,
  id: u16,
  /// Whether a line may break before it without shaping again.
  is_safe_to_break_before: bool,
}

/// Glyphs in logical order, then one with the position they end at.
#[derive(Debug)]
struct RunGlyphs {
  font: Option<Rc<SimpleFontData>>,
  script: Script,
  glyphs: Vec<Glyph>,
  /// How far each glyph moves from its position, or nothing when none does.
  offsets: Vec<Point<f32>>,
  /// The indices of the glyphs a line may break before, once asked for.
  safe_to_break: OnceCell<Vec<u32>>,
}

/// Neighbouring glyphs of one font.
#[derive(Debug, Clone)]
struct Run {
  shared: Rc<RunGlyphs>,
  range: Range<usize>,
  /// What a glyph's position in the run adds to for its position in the shape.
  origin: InlineLayoutUnit,
}

impl Run {
  /// A run of `glyphs`, each with its advance for its position.
  fn new(
    font: Option<Rc<SimpleFontData>>,
    script: Script,
    mut glyphs: Vec<Glyph>,
    offsets: Vec<Point<f32>>,
  ) -> Self {
    let range = 0..glyphs.len();
    let mut position = InlineLayoutUnit::ZERO;

    glyphs.push(Glyph::default());

    for glyph in &mut glyphs {
      let advance = replace(&mut glyph.position, position);

      position += advance;
    }

    Self {
      shared: Rc::new(RunGlyphs {
        font,
        script,
        glyphs,
        offsets,
        safe_to_break: OnceCell::new(),
      }),
      range,
      origin: InlineLayoutUnit::ZERO,
    }
  }

  fn glyphs(&self) -> &[Glyph] {
    &self.shared.glyphs[self.range.clone()]
  }

  /// The glyphs, each with its advance for its position.
  fn advances(&self) -> Vec<Glyph> {
    self.shared.glyphs[self.range.start..=self.range.end]
      .windows(2)
      .map(|pair| Glyph {
        position: pair[1].position - pair[0].position,
        ..pair[0]
      })
      .collect()
  }

  fn first_character(&self) -> u32 {
    self.glyphs()[0].character
  }

  fn end(&self) -> InlineLayoutUnit {
    self.origin + self.shared.glyphs[self.range.end].position
  }

  /// The first glyph for `character` or later that a line may break before.
  fn next_safe_glyph(&self, character: usize) -> Option<&Glyph> {
    let shared = &self.shared;
    let first = self.range.start + self.glyphs_before(character);

    // Most lines start after a space, where a break is safe.
    if self.range.contains(&first) && shared.glyphs[first].is_safe_to_break_before {
      return Some(&shared.glyphs[first]);
    }

    let safe = shared.safe_to_break.get_or_init(|| {
      (0..shared.glyphs.len() as u32)
        .filter(|&index| shared.glyphs[index as usize].is_safe_to_break_before)
        .collect()
    });
    let index = *safe.get(safe.partition_point(|&index| (index as usize) < first))? as usize;

    self.range.contains(&index).then(|| &shared.glyphs[index])
  }

  /// How many glyphs are for characters before `character`.
  fn glyphs_before(&self, character: usize) -> usize {
    self
      .glyphs()
      .partition_point(|glyph| (glyph.character as usize) < character)
  }
}

/// The indices below `length` from left to right.
fn visual_order(length: usize, is_rtl: bool) -> impl Iterator<Item = usize> {
  (0..length).map(move |index| if is_rtl { length - 1 - index } else { index })
}

/// A shaped range of a text. A slice shares its glyphs.
#[derive(Debug, Clone)]
pub(crate) struct ShapeResult {
  pub(crate) range: Range<usize>,
  pub(crate) direction: TextDirection,
  /// In logical order, none empty.
  runs: SmallVec<[Run; 1]>,
}

impl ShapeResult {
  pub(crate) fn new(range: Range<usize>, direction: TextDirection) -> Self {
    Self {
      range,
      direction,
      runs: SmallVec::new(),
    }
  }

  /// Space glyphs, each with the offset of its character and its width.
  pub(crate) fn of_spaces(
    font: Option<Rc<SimpleFontData>>,
    direction: TextDirection,
    range: Range<usize>,
    spaces: impl IntoIterator<Item = (usize, f32)>,
  ) -> Self {
    let id = font.as_ref().map_or(0, |font| font.space_glyph);
    let glyphs = spaces
      .into_iter()
      .map(|(character, width)| Glyph {
        position: TextRunLayoutUnit::from_float_round(width).into(),
        character: character as u32,
        id,
        is_safe_to_break_before: true,
      })
      .collect();
    let mut result = Self::new(range, direction);

    result.insert(Run::new(font, Script::COMMON, glyphs, Vec::new()));
    result
  }

  /// Tabs up to the tab stops after `position`.
  pub(crate) fn of_tabs(
    font: &Font,
    direction: TextDirection,
    tab_size: &TabSize,
    zoom: f32,
    position: f32,
    range: Range<usize>,
  ) -> Self {
    let font_data = font.primary_font_for_tab_size();
    let width = |position| font.tab_width(font_data.map(Rc::as_ref), tab_size, zoom, position);
    let (first, later) = (width(Some(position)), width(None));
    let start = range.start;
    let tabs = range
      .clone()
      .map(|character| (character, if character == start { first } else { later }));

    Self::of_spaces(font_data.cloned(), direction, range, tabs)
  }

  /// Adds the glyphs `font` shaped, in visual order as the shaper leaves them.
  pub(crate) fn insert_shaped(
    &mut self,
    font: &Rc<SimpleFontData>,
    script: Script,
    infos: &[GlyphInfo],
    positions: &[GlyphPosition],
  ) {
    let mut previous = None;
    // One more for the end of the run.
    let mut glyphs = Vec::with_capacity(infos.len() + 1);

    glyphs.extend(visual_order(infos.len(), self.is_rtl()).map(|index| {
      let (info, position) = (&infos[index], &positions[index]);
      let is_safe_to_break_before = previous
        .replace(info.cluster)
        .is_none_or(|previous| previous != info.cluster && !info.unsafe_to_break());

      Glyph {
        position: TextRunLayoutUnit::from_raw_value(position.x_advance).into(),
        character: info.cluster,
        id: info.glyph_id as u16,
        is_safe_to_break_before,
      }
    }));

    let has_offsets = positions
      .iter()
      .any(|position| (position.x_offset, position.y_offset) != (0, 0));
    let offsets = visual_order(if has_offsets { infos.len() } else { 0 }, self.is_rtl())
      .map(|index| {
        let position = &positions[index];

        Point::new(
          position.x_offset as f32 / 65536.0,
          -position.y_offset as f32 / 65536.0,
        )
      })
      .collect();

    self.insert(Run::new(Some(Rc::clone(font)), script, glyphs, offsets));
  }

  fn insert(&mut self, run: Run) {
    if run.range.is_empty() {
      return;
    }

    let character = run.first_character();
    let index = self
      .runs
      .partition_point(|run| run.first_character() < character);

    self.runs.insert(index, run);
    self.place_runs(index);
  }

  /// Sets where the runs from `index` on start.
  fn place_runs(&mut self, index: usize) {
    let (placed, runs) = self.runs.split_at_mut(index);
    let mut position = placed.last().map_or(InlineLayoutUnit::ZERO, Run::end);

    for run in runs {
      run.origin = position - run.glyphs()[0].position;
      position = run.end();
    }
  }

  pub(super) fn end_position(&self) -> InlineLayoutUnit {
    self.runs.last().map_or(InlineLayoutUnit::ZERO, Run::end)
  }

  pub(crate) fn width(&self) -> f32 {
    self.end_position().to_float()
  }

  /// The width in whole layout units.
  pub(crate) fn snapped_width(&self) -> LayoutUnit {
    LayoutUnit::from_float_ceil(self.width())
  }

  pub(crate) fn is_rtl(&self) -> bool {
    self.direction == TextDirection::Rtl
  }

  /// Each run's font.
  pub(crate) fn run_fonts(&self) -> impl Iterator<Item = &SimpleFontData> {
    self
      .runs
      .iter()
      .filter_map(|run| run.shared.font.as_deref())
  }

  pub(crate) fn has_fallback_fonts(&self, primary_font: &SimpleFontData) -> bool {
    self.runs.iter().any(|run| {
      run
        .shared
        .font
        .as_deref()
        .is_none_or(|font| !ptr::eq(font, primary_font))
    })
  }

  /// The run holding `offset`, or the nearest one.
  fn run_at(&self, offset: usize) -> usize {
    self
      .runs
      .partition_point(|run| run.first_character() as usize <= offset)
      .saturating_sub(1)
  }

  /// How far the cluster holding `offset` starts from the start of the text.
  pub(crate) fn inline_position(&self, offset: usize) -> InlineLayoutUnit {
    if offset >= self.range.end {
      return self.end_position().snap();
    }

    let Some(run) = self.runs.get(self.run_at(offset)) else {
      return InlineLayoutUnit::ZERO;
    };
    let glyphs = run.glyphs();
    let mut index = run.glyphs_before(offset + 1).saturating_sub(1);

    while index > 0 && glyphs[index - 1].character == glyphs[index].character {
      index -= 1;
    }

    (run.origin + glyphs[index].position).snap()
  }

  #[cfg(test)]
  pub(crate) fn position(&self, offset: usize) -> LayoutUnit {
    if offset >= self.range.end {
      return self.snapped_width();
    }
    self.inline_position(offset).ceil_to_layout()
  }

  /// [`Self::inline_position`] for offsets asked for in order, without a search for each.
  pub(crate) fn positions_in_order(&self) -> impl FnMut(usize) -> InlineLayoutUnit {
    let mut glyphs = self
      .runs
      .iter()
      .flat_map(|run| {
        run
          .glyphs()
          .iter()
          .map(|glyph| (glyph.character as usize, run.origin + glyph.position))
      })
      .peekable();
    let mut cluster = (usize::MAX, InlineLayoutUnit::ZERO);

    move |offset| {
      if offset >= self.range.end {
        return self.end_position().snap();
      }

      while let Some(glyph) = glyphs.next_if(|glyph| glyph.0 <= offset) {
        if glyph.0 != cluster.0 {
          cluster = glyph;
        }
      }

      cluster.1.snap()
    }
  }

  /// The last offset with a position up to `position`.
  pub(crate) fn offset_at(&self, position: InlineLayoutUnit) -> usize {
    if position <= InlineLayoutUnit::ZERO {
      return self.range.start;
    }

    if position >= self.end_position() {
      return self.range.end;
    }
    let index = self
      .runs
      .partition_point(|run| run.origin + run.glyphs()[0].position <= position)
      .saturating_sub(1);
    let run = &self.runs[index];
    let glyphs = run.glyphs();
    let next = glyphs
      .partition_point(|glyph| run.origin + glyph.position <= position)
      .max(1);
    let character = glyphs[next - 1].character;

    glyphs[next..]
      .iter()
      .map(|glyph| glyph.character)
      .chain(self.runs.get(index + 1).map(Run::first_character))
      .find(|&next| next > character)
      .map_or(self.range.end, |next| next as usize)
      - 1
  }

  /// Whether a line may start with the shape without shaping again.
  pub(crate) fn is_start_safe_to_break(&self) -> bool {
    self.runs.first().is_some_and(|run| {
      let glyph = &run.glyphs()[0];

      glyph.is_safe_to_break_before && glyph.character as usize == self.range.start
    })
  }

  /// The snapped width with the glyphs `whole` has from `offset` to `end` after the ones before
  /// `offset` here, if a cluster starts there in both.
  pub(crate) fn snapped_width_with_rest(
    &self,
    whole: &Self,
    offset: usize,
    end: usize,
  ) -> Option<LayoutUnit> {
    let end = whole
      .cluster_position(end)
      .unwrap_or_else(|| whole.end_position());
    let width = self.cluster_position(offset)? + (end - whole.cluster_position(offset)?);

    Some(LayoutUnit::from_float_ceil(width.to_float()))
  }

  /// Where the cluster that starts at `offset` is, if one does.
  fn cluster_position(&self, offset: usize) -> Option<InlineLayoutUnit> {
    let run = self.runs.get(self.run_at(offset))?;
    let glyph = run.glyphs().get(run.glyphs_before(offset))?;

    (glyph.character as usize == offset).then(|| run.origin + glyph.position)
  }

  /// The first offset from `offset` on where a line may break without shaping again.
  pub(crate) fn next_safe_to_break(&self, offset: usize) -> usize {
    self.runs[self.run_at(offset)..]
      .iter()
      .find_map(|run| run.next_safe_glyph(offset))
      .map_or(self.range.end, |glyph| glyph.character as usize)
  }

  /// The last offset up to `offset` where a line may break without shaping again.
  pub(crate) fn previous_safe_to_break(&self, offset: usize) -> usize {
    if offset >= self.range.end {
      return self.range.end;
    }

    self
      .runs
      .iter()
      .take(self.run_at(offset) + 1)
      .rev()
      .flat_map(|run| run.glyphs()[..run.glyphs_before(offset + 1)].iter().rev())
      .find(|glyph| glyph.is_safe_to_break_before)
      .map_or(self.range.start, |glyph| glyph.character as usize)
  }

  /// The clusters that start in `range` of the text.
  pub(crate) fn slice(&self, range: Range<usize>) -> Self {
    let start = range.start.clamp(self.range.start, self.range.end);
    let end = range.end.clamp(start, self.range.end);
    let mut result = Self::new(start..end, self.direction);

    for run in &self.runs[self.run_at(start)..] {
      if run.first_character() as usize >= end {
        break;
      }

      let first = run.range.start;

      result.insert(Run {
        shared: Rc::clone(&run.shared),
        range: first + run.glyphs_before(start)..first + run.glyphs_before(end),
        origin: InlineLayoutUnit::ZERO,
      });
    }

    result
  }

  /// The shape followed by `next`, which starts where it ends.
  pub(crate) fn join(mut self, next: Self) -> Self {
    debug_assert_eq!(self.range.end, next.range.start);

    let index = self.runs.len();

    self.range.end = next.range.end;
    self.runs.extend(next.runs);
    self.place_runs(index);
    self
  }

  /// Where each cluster starts in the text, and how far from its start.
  pub(crate) fn clusters(&self) -> impl Iterator<Item = (usize, f32)> {
    self.runs.iter().flat_map(|run| {
      run
        .glyphs()
        .chunk_by(|a, b| a.character == b.character)
        .map(|cluster| {
          let position = run.origin + cluster[0].position;

          (cluster[0].character as usize, position.to_float())
        })
    })
  }

  /// Where to cut the shape so that whole clusters fill up to `space`, from the side a line of
  /// `line_direction` starts on.
  pub(crate) fn offset_to_fit(&self, space: f32, line_direction: TextDirection) -> usize {
    let mut boundaries = self.clusters().chain(once((self.range.end, self.width())));

    if self.direction == line_direction {
      boundaries
        .take_while(|&(_, position)| position <= space)
        .last()
        .map_or(self.range.start, |(offset, _)| offset)
    } else {
      boundaries
        .find(|&(_, position)| position >= self.width() - space)
        .map_or(self.range.end, |(offset, _)| offset)
    }
  }

  /// Every glyph, left to right.
  #[cfg(test)]
  pub(crate) fn glyphs(&self) -> ShapedGlyphs<'_> {
    self.glyphs_of(0..self.runs.len())
  }

  /// The glyphs of `span`, which this shape gave.
  pub(crate) fn span_glyphs(&self, span: &FontSpan) -> ShapedGlyphs<'_> {
    self.glyphs_of(span.runs.clone())
  }

  fn glyphs_of(&self, runs: Range<usize>) -> ShapedGlyphs<'_> {
    ShapedGlyphs {
      runs: self.runs[runs].iter(),
      run: None,
      glyphs: 0..0,
      rtl_width: self.is_rtl().then(|| self.end_position()),
    }
  }

  /// The font `span` draws in.
  pub(crate) fn span_font(&self, span: &FontSpan) -> Option<&SimpleFontData> {
    self.runs[span.runs.start].shared.font.as_deref()
  }

  /// The glyphs beside each other that draw in one font, left to right.
  pub(crate) fn font_spans(&self) -> SmallVec<[FontSpan; 1]> {
    let mut spans: SmallVec<[FontSpan; 1]> = SmallVec::new();
    let is_rtl = self.is_rtl();
    let width = self.end_position();

    for index in visual_order(self.runs.len(), is_rtl) {
      let run = &self.runs[index];
      let (start, end) = (run.origin + run.glyphs()[0].position, run.end());
      let (start, end) = if is_rtl {
        (width - end, width - start)
      } else {
        (start, end)
      };
      let character = run.first_character();
      let font = run.shared.font.as_ref().map(Rc::as_ptr);

      match spans.last_mut() {
        Some(span) if self.span_font(span).map(ptr::from_ref) == font => {
          span.runs = span.runs.start.min(index)..span.runs.end.max(index + 1);
          span.end = end.to_float();
          span.character = span.character.min(character);
        }
        _ => spans.push(FontSpan {
          runs: index..index + 1,
          start: start.to_float(),
          end: end.to_float(),
          character,
        }),
      }
    }

    spans
  }

  /// Adds `letter-spacing` and `word-spacing`.
  pub(crate) fn apply_spacing(&mut self, spacing: &mut ShapeResultSpacing<'_>) {
    self.space_clusters(|character, script| {
      let after = spacing.compute_spacing(character, is_cursive_script(script));

      (TextRunLayoutUnit::ZERO, after)
    });
  }

  /// Spreads the expansion of `spacing`, and returns what follows the last glyph.
  pub(crate) fn apply_expansion(
    &mut self,
    method: TextJustify,
    spacing: &mut ShapeResultSpacing<'_>,
  ) -> TextRunLayoutUnit {
    let mut last = TextRunLayoutUnit::ZERO;

    self.space_clusters(|character, _| {
      let (before, after) = spacing.compute_expansion(method, character);

      last = after;
      (before, after)
    });
    last
  }

  /// Adds what `spacing` gives before and after each cluster, asked for from left to right.
  fn space_clusters(
    &mut self,
    mut spacing: impl FnMut(usize, Script) -> (TextRunLayoutUnit, TextRunLayoutUnit),
  ) {
    let is_rtl = self.is_rtl();

    for index in visual_order(self.runs.len(), is_rtl) {
      let run = &mut self.runs[index];
      let mut glyphs = run.advances();
      let mut offsets = run
        .shared
        .offsets
        .get(run.range.clone())
        .map_or_else(Vec::new, <[_]>::to_vec);
      let mut order = visual_order(glyphs.len(), is_rtl).peekable();

      while let Some(index) = order.next() {
        let character = glyphs[index].character;

        if order
          .peek()
          .is_some_and(|&next| glyphs[next].character == character)
        {
          continue;
        }

        let (before, after) = spacing(character as usize, run.shared.script);

        glyphs[index].position += (before + after).into();

        if before != TextRunLayoutUnit::ZERO {
          offsets.resize(glyphs.len(), Point::default());
          offsets[index].x += before.to_float();
        }
      }

      *run = Run::new(run.shared.font.clone(), run.shared.script, glyphs, offsets);
    }

    self.place_runs(0);
  }
}

/// Glyphs of a [`ShapeResult`] beside each other in one font.
#[derive(Debug, Clone)]
pub(crate) struct FontSpan {
  runs: Range<usize>,
  /// The pen before its first glyph and after its last, from the shape's left.
  pub(crate) start: f32,
  pub(crate) end: f32,
  /// Its first character in the text.
  pub(crate) character: u32,
}

/// A glyph of a [`ShapeResult`], placed.
pub(crate) struct ShapedGlyph {
  /// The first character of its cluster in the text.
  pub(crate) character: u32,
  pub(crate) glyph: u16,
  pub(crate) offset: Point<f32>,
  /// The pen before the glyph.
  pub(crate) advance: f32,
}

/// The glyphs of some runs of a [`ShapeResult`], left to right.
#[derive(Clone)]
pub(crate) struct ShapedGlyphs<'a> {
  runs: slice::Iter<'a, Run>,
  run: Option<&'a Run>,
  /// What is left of `run`.
  glyphs: Range<usize>,
  /// The width of a right-to-left shape, whose glyphs come last to first.
  rtl_width: Option<InlineLayoutUnit>,
}

impl Iterator for ShapedGlyphs<'_> {
  type Item = ShapedGlyph;

  #[inline]
  fn next(&mut self) -> Option<Self::Item> {
    loop {
      let index = match self.rtl_width {
        Some(_) => self.glyphs.next_back(),
        None => self.glyphs.next(),
      };

      if let (Some(index), Some(run)) = (index, self.run) {
        let glyph = &run.shared.glyphs[index];
        let pen = match self.rtl_width {
          Some(width) => width - (run.origin + run.shared.glyphs[index + 1].position),
          None => run.origin + glyph.position,
        };

        return Some(ShapedGlyph {
          character: glyph.character,
          glyph: glyph.id,
          offset: run.shared.offsets.get(index).copied().unwrap_or_default(),
          advance: pen.to_float(),
        });
      }

      let run = match self.rtl_width {
        Some(_) => self.runs.next_back(),
        None => self.runs.next(),
      }?;

      self.glyphs = run.range.clone();
      self.run = Some(run);
    }
  }

  fn size_hint(&self) -> (usize, Option<usize>) {
    let runs = self.runs.clone().map(|run| run.range.len());
    let remaining = self.glyphs.len() + runs.sum::<usize>();

    (remaining, Some(remaining))
  }
}

impl ExactSizeIterator for ShapedGlyphs<'_> {}

/// Blink's `IsCursiveScript` for a run's script: scripts without gaps between letters.
fn is_cursive_script(script: Script) -> bool {
  [
    Script::ARABIC,
    Script::HANIFI_ROHINGYA,
    Script::MANDAIC,
    Script::MONGOLIAN,
    Script::NKO,
    Script::PHAGS_PA,
    Script::SYRIAC,
  ]
  .contains(&script)
}

#[cfg(test)]
impl ShapeResult {
  /// Each run's characters, glyph ids, font and script.
  pub(crate) fn test_runs(&self) -> Vec<(Range<usize>, Vec<u16>, &SimpleFontData, Script)> {
    let ends = self.runs[1.min(self.runs.len())..]
      .iter()
      .map(|run| run.first_character() as usize)
      .chain(once(self.range.end));

    self
      .runs
      .iter()
      .zip(ends)
      .map(|(run, end)| {
        (
          run.first_character() as usize..end,
          run.glyphs().iter().map(|glyph| glyph.id).collect(),
          run.shared.font.as_deref().unwrap(),
          run.shared.script,
        )
      })
      .collect()
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::{
    fonts::shaping::{
      harfbuzz_shaper::HarfBuzzShaper,
      testing::{GEIST, NOTO_SANS_TC, font, geist, register},
    },
    resources::font::Fonts,
  };

  const SCHEHERAZADE: &str = "../assets/fonts/sil/scheherazade-new-v17-arabic-regular.woff2";
  /// Hebrew with points, between Latin punctuation.
  const HEBREW: &str = "(\u{5E9}\u{5B0}\u{5C1}\u{5DB}\u{5B8}\u{5D1}\u{5B0}\u{5DA}\u{5B8} \
    \u{5DE}\u{5B5}\u{5D7}\u{5B2}\u{5D3}\u{5B7}\u{5E8}, \u{5D6}\u{5F3}:\u{5DB}\u{5F4}\u{5D7})";

  /// Clusters `advances` wide, one byte each. The breaks at `unsafe_offsets` are not safe.
  fn clusters(direction: TextDirection, advances: &[f32], unsafe_offsets: &[usize]) -> ShapeResult {
    let mut result = ShapeResult::new(0..advances.len(), direction);
    let glyphs = advances
      .iter()
      .enumerate()
      .map(|(character, &advance)| Glyph {
        position: InlineLayoutUnit::from_float(advance),
        character: character as u32,
        id: 0,
        is_safe_to_break_before: !unsafe_offsets.contains(&character),
      })
      .collect();

    result.insert(Run::new(None, Script::COMMON, glyphs, Vec::new()));
    result
  }

  /// Each glyph's character, id and position, from left to right.
  fn glyphs(shape: &ShapeResult) -> Vec<(u32, u16, f32)> {
    shape
      .glyphs()
      .map(|glyph| (glyph.character, glyph.glyph, glyph.advance))
      .collect()
  }

  #[test]
  fn positions_and_offsets_agree() {
    for direction in [TextDirection::Ltr, TextDirection::Rtl] {
      let first = clusters(direction, &[10.0; 8], &[]).slice(0..4);
      let shape = first.join(clusters(direction, &[10.0; 8], &[]).slice(4..8));

      assert_eq!(shape.position(5), LayoutUnit::from_int(50));
      assert_eq!(shape.position(8), LayoutUnit::from_int(80));

      let mut in_order = shape.positions_in_order();

      for offset in [0, 0, 3, 5, 8] {
        assert_eq!(in_order(offset), shape.inline_position(offset));
      }

      assert_eq!(shape.offset_at(InlineLayoutUnit::from_int(45)), 4);
      assert_eq!(shape.offset_at(InlineLayoutUnit::from_int(50)), 5);
      assert_eq!(shape.offset_at(InlineLayoutUnit::from_int(80)), 8);
      assert_eq!(shape.slice(2..6).width(), 40.0);
      assert_eq!(shape.slice(9..12).width(), 0.0);
    }
  }

  #[test]
  fn a_line_fits_whole_clusters_from_its_start() {
    use TextDirection::{Ltr, Rtl};

    for (direction, line, space, offset) in [
      (Ltr, Ltr, 45.0, 2),
      (Ltr, Ltr, 100.0, 4),
      (Ltr, Ltr, -1.0, 0),
      (Rtl, Rtl, 45.0, 2),
      (Ltr, Rtl, 45.0, 3),
      (Rtl, Ltr, 70.0, 2),
      (Rtl, Ltr, -1.0, 4),
    ] {
      let shape = clusters(direction, &[10.0, 20.0, 30.0, 40.0], &[]);

      assert_eq!(
        shape.offset_to_fit(space, line),
        offset,
        "{direction:?} {line:?} {space}"
      );
    }
  }

  #[test]
  fn safe_breaks_cross_runs() {
    let shape = clusters(TextDirection::Ltr, &[1.0; 8], &[1, 2, 3, 5, 7]);
    let shape = shape.slice(0..4).join(shape.slice(4..8));

    assert_eq!(shape.next_safe_to_break(1), 4);
    assert_eq!(shape.next_safe_to_break(7), 8);
    assert_eq!(shape.previous_safe_to_break(3), 0);
    assert_eq!(shape.previous_safe_to_break(5), 4);
    assert_eq!(shape.previous_safe_to_break(8), 8);
    assert!(shape.is_start_safe_to_break());
    assert!(!shape.slice(1..8).is_start_safe_to_break());
  }

  /// A slice keeps the glyphs of its characters and the distances between them.
  #[test]
  fn slices_keep_their_glyphs() {
    let mut fonts = Fonts::default();

    register(&mut fonts, SCHEHERAZADE, "Scheherazade");
    register(&mut fonts, GEIST, "Geist");
    register(&mut fonts, NOTO_SANS_TC, "Noto Sans TC");

    let font = font(&fonts, "Geist, Scheherazade, 'Noto Sans TC'");
    let arabic = "\u{639}\u{631}\u{628}\u{649} \u{646}\u{635}";

    for (text, direction, ranges) in [
      (
        "Test run with multiple words and breaking opportunities.",
        TextDirection::Ltr,
        [0..22, 14..41, 33..56],
      ),
      (arabic, TextDirection::Rtl, [0..8, 8..13, 9..13]),
      (HEBREW, TextDirection::Rtl, [0..1, 1..17, 17..HEBREW.len()]),
      (
        "with \u{5B57}\u{4F53} and \u{672C}\u{66F8}.",
        TextDirection::Ltr,
        [0..8, 5..12, 8..23],
      ),
    ] {
      let whole = HarfBuzzShaper::new(text).shape_all(&font, direction);
      let all = glyphs(&whole);

      for range in ranges {
        let slice = whole.slice(range.clone());
        let part = glyphs(&slice);
        let first = all
          .iter()
          .position(|glyph| range.contains(&(glyph.0 as usize)))
          .unwrap();

        assert_eq!(slice.range, range);
        assert_eq!(part.len(), slice.glyphs().len());

        for (glyph, expected) in part.iter().zip(&all[first..]) {
          assert_eq!((glyph.0, glyph.1), (expected.0, expected.1));
          assert!((glyph.2 - (expected.2 - all[first].2)).abs() < 1e-3);
        }

        let joined = whole
          .slice(0..range.start)
          .join(slice)
          .join(whole.slice(range.end..text.len()));

        assert_eq!(glyphs(&joined), all);
        assert_eq!(joined.width(), whole.width());
      }
    }
  }

  /// A long text takes one run, however far its characters are from its start.
  #[test]
  fn a_long_text_is_one_run() {
    let (_fonts, font) = geist();
    let text = "X".repeat(70_000);

    for direction in [TextDirection::Ltr, TextDirection::Rtl] {
      let shape = HarfBuzzShaper::new(&text).shape_all(&font, direction);

      assert_eq!((shape.runs.len(), shape.glyphs().len()), (1, text.len()));
      assert_eq!(
        shape.position(69_999),
        shape.slice(0..69_999).snapped_width()
      );
    }
  }
}
