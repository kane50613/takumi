//! Blink's [`ShapeResultView`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/platform/fonts/shaping/shape_result_view.cc).

use std::{ops::Range, ptr, rc::Rc, slice};

use smallvec::SmallVec;

use super::{
  glyph_data::{GlyphOffset, HarfBuzzRunGlyphData},
  glyph_data_range::GlyphDataRange,
  shape_result::ShapeResult,
  shape_result_run::ShapeResultRun,
};
use crate::{
  fonts::simple_font_data::SimpleFontData,
  layout_unit::{InlineLayoutUnit, LayoutUnit},
  style::Direction as TextDirection,
};

/// Blink's `RunInfoPart`: the glyphs a view takes from one run.
#[derive(Debug, Clone)]
struct RunPart {
  result: Rc<ShapeResult>,
  run_index: usize,
  glyphs: Range<usize>,
  /// The first character, from the run's start.
  offset: u32,
  num_characters: u32,
  width: f32,
}

impl RunPart {
  fn run(&self) -> &ShapeResultRun {
    &self.result.runs[self.run_index]
  }

  fn start(&self) -> u32 {
    self.run().start_index + self.offset
  }

  fn glyph_range(&self) -> GlyphDataRange<'_> {
    GlyphDataRange::with_range(Some(self.run()), self.glyphs.start, self.glyphs.len())
  }

  /// The part between the characters `start` and `end` of the text, none when they do not meet.
  fn slice(&self, start: u32, end: u32) -> Option<Self> {
    let part_start = self.start();
    let part_end = part_start + self.num_characters;

    if start <= part_start && part_end <= end {
      return Some(self.clone());
    }

    let (start, end) = (start.max(part_start), end.min(part_end));

    if start >= end {
      return None;
    }

    let run = self.run();
    let offset = start - run.start_index;
    let num_characters = end - start;
    let range =
      self
        .glyph_range()
        .find_glyph_data_range(run.is_rtl(), offset, offset + num_characters);
    let width = range
      .glyphs()
      .iter()
      .fold(InlineLayoutUnit::ZERO, |sum, glyph| {
        sum + glyph.advance.into()
      });

    Some(Self {
      result: Rc::clone(&self.result),
      run_index: self.run_index,
      glyphs: range.index()..range.index() + range.size(),
      offset,
      num_characters,
      width: width.to_float(),
    })
  }

  /// The last safe break up to `offset`, both from the part's start.
  fn previous_safe_to_break_offset(&self, offset: u32) -> u32 {
    if offset >= self.num_characters {
      return self.num_characters;
    }

    let offset = offset + self.offset;
    let glyphs = self.glyph_range().glyphs();
    let is_safe = |glyph: &&HarfBuzzRunGlyphData| {
      glyph.is_safe_to_break_before() && u32::from(glyph.character_index) <= offset
    };
    let found = if self.run().is_ltr() {
      glyphs.iter().rev().find(is_safe)
    } else {
      glyphs.iter().find(is_safe)
    };

    found.map_or(0, |glyph| u32::from(glyph.character_index) - self.offset)
  }
}

/// Blink's `ShapeResultView`: a range of the text, read from the results that shaped it.
#[derive(Debug, Clone)]
pub(crate) struct ShapeResultView {
  /// In visual order.
  parts: SmallVec<[RunPart; 1]>,
  start_index: u32,
  pub(crate) num_characters: u32,
  pub(crate) width: f32,
  direction: TextDirection,
  has_vertical_offsets: bool,
}

impl ShapeResultView {
  /// Blink's `Create` of a whole result.
  pub(crate) fn create_from_result(result: &Rc<ShapeResult>) -> Self {
    Self::create_from_result_range(result, 0, u32::MAX)
  }

  /// Blink's `Create` of a range of a result.
  pub(crate) fn create_from_result_range(result: &Rc<ShapeResult>, start: u32, end: u32) -> Self {
    let start = start.clamp(result.start_index, result.end_index());
    let end = end.clamp(start, result.end_index());
    let parts = result
      .runs
      .iter()
      .enumerate()
      .filter_map(|(run_index, run)| {
        if run.start_index >= end || run.start_index + run.num_characters <= start {
          return None;
        }

        RunPart {
          result: Rc::clone(result),
          run_index,
          glyphs: 0..run.glyph_data.size(),
          offset: 0,
          num_characters: run.num_characters,
          width: run.width,
        }
        .slice(start, end)
      })
      .collect();

    Self::from_parts(
      parts,
      start..end,
      result.direction,
      result.has_vertical_offsets,
    )
  }

  fn from_parts(
    parts: SmallVec<[RunPart; 1]>,
    range: Range<u32>,
    direction: TextDirection,
    has_vertical_offsets: bool,
  ) -> Self {
    Self {
      start_index: range.start,
      num_characters: range.end - range.start,
      width: parts.iter().fold(0.0, |width, part| width + part.width),
      parts,
      direction,
      has_vertical_offsets,
    }
  }

  /// The view between the characters `start` and `end` of the text.
  pub(crate) fn slice(&self, start: u32, end: u32) -> Self {
    let start = start.clamp(self.start_index, self.end_index());
    let end = end.clamp(start, self.end_index());

    Self::from_parts(
      self
        .parts
        .iter()
        .filter_map(|part| part.slice(start, end))
        .collect(),
      start..end,
      self.direction,
      self.has_vertical_offsets,
    )
  }

  /// The view followed by `next`, which starts where it ends.
  pub(crate) fn join(self, next: Self) -> Self {
    debug_assert_eq!(self.end_index(), next.start_index);

    let range = self.start_index..next.end_index();
    let direction = self.direction;
    let has_vertical_offsets = self.has_vertical_offsets || next.has_vertical_offsets;
    let (mut parts, last) = if self.is_rtl() {
      (next.parts, self.parts)
    } else {
      (self.parts, next.parts)
    };

    parts.extend(last);
    Self::from_parts(parts, range, direction, has_vertical_offsets)
  }

  /// Blink's `CreateShapeResult`.
  pub(crate) fn create_shape_result(&self) -> ShapeResult {
    let runs = self
      .parts
      .iter()
      .map(|part| {
        let run = part.run();
        let mut new_run = ShapeResultRun::new(
          run.font_data.clone(),
          run.direction,
          run.script,
          part.start(),
          0,
          part.num_characters,
        );

        new_run
          .glyph_data
          .copy_from_range(part.glyph_range(), part.offset);
        new_run.width = part.width;
        new_run
      })
      .collect();

    ShapeResult::from_runs(
      self.start_index,
      self.num_characters,
      self.direction,
      runs,
      self.width,
      self.has_vertical_offsets,
    )
  }

  pub(crate) fn start_index(&self) -> u32 {
    self.start_index
  }

  pub(crate) fn end_index(&self) -> u32 {
    self.start_index + self.num_characters
  }

  /// Blink's `SnappedWidth`.
  pub(crate) fn snapped_width(&self) -> LayoutUnit {
    LayoutUnit::from_float_ceil(self.width)
  }

  pub(crate) fn is_rtl(&self) -> bool {
    self.direction == TextDirection::Rtl
  }

  /// Each run's font. Taking the maximum ascent and descent needs no set of distinct fonts.
  pub(crate) fn run_fonts(&self) -> impl Iterator<Item = &SimpleFontData> {
    self
      .parts
      .iter()
      .filter_map(|part| part.run().font_data.as_deref())
  }

  /// Blink's `PreviousSafeToBreakOffset`.
  pub(crate) fn previous_safe_to_break_offset(&self, index: u32) -> u32 {
    self
      .parts
      .iter()
      .rev()
      .find_map(|part| {
        let offset = index.checked_sub(part.start())?;

        (offset <= part.num_characters)
          .then(|| part.start() + part.previous_safe_to_break_offset(offset))
      })
      .unwrap_or_else(|| index.clamp(self.start_index, self.end_index()))
  }

  /// Blink's `ForEachGlyph`.
  #[cfg(any(feature = "svg", test))]
  pub(crate) fn glyphs(&self) -> ViewGlyphs<'_> {
    ViewGlyphs::new(&self.parts, InlineLayoutUnit::ZERO)
  }

  /// The glyphs of `span`, which this view gave.
  pub(crate) fn span_glyphs(&self, span: &FontSpan) -> ViewGlyphs<'_> {
    ViewGlyphs::new(&self.parts[span.parts.clone()], span.pen)
  }

  /// The font `span` draws in.
  pub(crate) fn span_font(&self, span: &FontSpan) -> Option<&SimpleFontData> {
    self.parts[span.parts.start].run().font_data.as_deref()
  }

  /// The glyphs beside each other that draw in one font, left to right.
  pub(crate) fn font_spans(&self) -> SmallVec<[FontSpan; 1]> {
    let mut spans: SmallVec<[FontSpan; 1]> = SmallVec::new();
    let mut pen = InlineLayoutUnit::ZERO;

    for (index, part) in self.parts.iter().enumerate() {
      // A run's clusters follow the text one way, so its first character is at one of its ends.
      let glyphs = part.glyph_range().glyphs();
      let (Some(first), Some(last)) = (glyphs.first(), glyphs.last()) else {
        continue;
      };
      let character =
        part.run().start_index + u32::from(first.character_index.min(last.character_index));
      let start = pen;

      pen += InlineLayoutUnit::from_float_round(part.width);
      match spans.last_mut() {
        Some(span) if same_font(self.span_font(span), part.run().font_data.as_deref()) => {
          span.parts.end = index + 1;
          span.end = pen.to_float();
          span.character = span.character.min(character);
        }
        _ => spans.push(FontSpan {
          parts: index..index + 1,
          pen: start,
          start: start.to_float(),
          end: pen.to_float(),
          character,
        }),
      }
    }

    spans
  }
}

/// Whether two glyphs draw in the same font data.
fn same_font(left: Option<&SimpleFontData>, right: Option<&SimpleFontData>) -> bool {
  match (left, right) {
    (Some(left), Some(right)) => ptr::eq(left, right),
    (None, None) => true,
    _ => false,
  }
}

/// Glyphs of a [`ShapeResultView`] beside each other in one font.
#[derive(Debug, Clone)]
pub(crate) struct FontSpan {
  parts: Range<usize>,
  pen: InlineLayoutUnit,
  /// The pen before its first glyph and after its last, from the view's start.
  pub(crate) start: f32,
  pub(crate) end: f32,
  /// Its first character in the text.
  pub(crate) character: u32,
}

/// A glyph of a [`ShapeResultView`].
pub(crate) struct ViewGlyph {
  /// The first character of its cluster in the text.
  pub(crate) character: u32,
  pub(crate) glyph: u16,
  pub(crate) offset: GlyphOffset,
  /// The pen before the glyph.
  pub(crate) advance: f32,
}

/// The glyphs of some parts of a [`ShapeResultView`], left to right.
#[derive(Clone)]
pub(crate) struct ViewGlyphs<'a> {
  parts: slice::Iter<'a, RunPart>,
  start_index: u32,
  glyphs: slice::Iter<'a, HarfBuzzRunGlyphData>,
  /// Empty for a run whose glyphs all sit on the pen.
  offsets: slice::Iter<'a, GlyphOffset>,
  pen: InlineLayoutUnit,
}

impl<'a> ViewGlyphs<'a> {
  fn new(parts: &'a [RunPart], pen: InlineLayoutUnit) -> Self {
    Self {
      parts: parts.iter(),
      start_index: 0,
      glyphs: [].iter(),
      offsets: [].iter(),
      pen,
    }
  }
}

impl Iterator for ViewGlyphs<'_> {
  type Item = ViewGlyph;

  #[inline]
  fn next(&mut self) -> Option<Self::Item> {
    loop {
      if let Some(glyph) = self.glyphs.next() {
        let advance = self.pen.to_float();

        self.pen += glyph.advance.into();

        return Some(ViewGlyph {
          character: u32::from(glyph.character_index) + self.start_index,
          glyph: glyph.glyph,
          offset: self.offsets.next().copied().unwrap_or_default(),
          advance,
        });
      }

      let part = self.parts.next()?;

      self.start_index = part.run().start_index;
      self.glyphs = part.glyph_range().glyphs().iter();
      self.offsets = part.glyph_range().offsets().iter();
    }
  }

  fn size_hint(&self) -> (usize, Option<usize>) {
    let parts = self.parts.clone().map(|part| part.glyphs.len());
    let remaining = self.glyphs.len() + parts.sum::<usize>();

    (remaining, Some(remaining))
  }
}

impl ExactSizeIterator for ViewGlyphs<'_> {}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::{
    fonts::{
      font::Font,
      shaping::{
        harfbuzz_shaper::HarfBuzzShaper,
        testing::{GEIST, NOTO_SANS_TC, font, geist, register},
      },
    },
    resources::font::Fonts,
  };

  const SCHEHERAZADE: &str = "../assets/fonts/sil/scheherazade-new-v17-arabic-regular.woff2";

  /// Blink's `PreviousSafeToBreak` text: Hebrew with points, between Latin punctuation.
  const HEBREW: &str = concat!(
    "(\u{5D1}) \u{5D4}\u{5D1}\u{5DC} \u{5D0}\u{5DE}\u{5E8} \u{5E2}\u{5DC} \u{5D3}",
    "\u{5D1}\u{5E8}\u{5D9} \u{5D4}\u{5D1}\u{5DC}\u{5D9} \u{5D4}\u{5E2}\u{5D5}",
    "\u{5DC}\u{5DD}, \u{5D5}\u{5E1}\u{5DE}\u{5DA} \u{5D4}\u{5B2}\u{5D1}\u{5B5}",
    "\u{5DC} \u{5D0}\u{5DC} \u{5D4}\u{5D1}\u{5DC}\u{5D9}\u{5DD} \u{5D5}\u{5D0}",
    "\u{5DD} \u{5DC}\u{5D0} \u{5D9}\u{5DE}\u{5E6}\u{5D0} \u{5DE}\u{5D4}\u{5E9}",
    "\u{5DE}\u{5D5}\u{5EA} \u{5E9}\u{5D4}\u{5DD} \u{5E2}\u{5DC} \u{5DE}\u{5E9}",
    "\u{5E7}\u{5DC} \u{5D0}\u{5E8}\u{5E5} \u{5E9}\u{5D9}\u{5E9}\u{5EA}\u{5E0}",
    "\u{5D4} \u{5D7}\u{5D5}\u{5E5} \u{5DE}\u{5B5}\u{5D7}\u{5B2}\u{5D3}\u{5B7}",
    "\u{5E8} \u{5DE}\u{5B4}\u{5E9}\u{5B0}\u{5C1}\u{5DB}\u{5B8}\u{5D1}\u{5B0}\u{5DA}",
    "\u{5B8} (\u{5E9}\u{5DE}\u{5D5}\u{5EA} \u{5D6}\u{5F3}:\u{5DB}\u{5F4}\u{5D7})"
  );

  /// Blink's `ShapeResultTestGlyphInfo`.
  type GlyphInfo = (u32, u16, f32);

  fn shape(font: &Font, text: &str) -> Rc<ShapeResult> {
    Rc::new(HarfBuzzShaper::new(text).shape_all(font, TextDirection::Ltr))
  }

  /// Blink's `AddGlyphInfo` over every glyph.
  fn glyphs(view: &ShapeResultView) -> Vec<GlyphInfo> {
    view
      .glyphs()
      .map(|glyph| (glyph.character, glyph.glyph, glyph.advance))
      .collect()
  }

  /// Blink's `CompareResultGlyphs`.
  fn assert_glyphs_match(test: &[GlyphInfo], reference: &[GlyphInfo], reference_start: usize) {
    let advance_offset = reference[reference_start].2;
    let expected = &reference[reference_start..reference_start + test.len()];

    for (&(index, glyph, advance), &(expected_index, expected_glyph, expected_advance)) in
      test.iter().zip(expected)
    {
      assert_eq!((index, glyph), (expected_index, expected_glyph));
      assert!((advance - (expected_advance - advance_offset)).abs() < 1e-3);
    }
  }

  #[test]
  fn latin_single_view() {
    let (_fonts, font) = geist();
    let result = shape(
      &font,
      "Test run with multiple words and breaking opportunities.",
    );
    let all = glyphs(&ShapeResultView::create_from_result(&result));

    for (start, end) in [(0, 22), (14, 41), (33, 56)] {
      let view = ShapeResultView::create_from_result_range(&result, start, end);
      let view_glyphs = glyphs(&view);

      assert_eq!(view.start_index(), start);
      assert_eq!(view.num_characters, end - start);
      assert_eq!(view.glyphs().len(), (end - start) as usize);
      assert_glyphs_match(&view_glyphs, &all, start as usize);
    }
  }

  /// A line with its edges shaped again reads as the text shaped at once.
  #[test]
  fn joined_views_read_as_one() {
    let mut fonts = Fonts::default();

    register(&mut fonts, GEIST, "Geist");
    register(&mut fonts, NOTO_SANS_TC, "Noto Sans TC");

    let font = font(&fonts, "Geist, 'Noto Sans TC'");
    let text = "Test with multiple \u{5B57}\u{4F53} and \u{672C}\u{66F8}.";
    let result = shape(&font, text);
    let shape_range = |start: usize, end: usize| {
      ShapeResultView::create_from_result(&Rc::new(HarfBuzzShaper::new(text).shape(
        &font,
        TextDirection::Ltr,
        start,
        end,
      )))
    };
    let view = shape_range(0, 5)
      .join(ShapeResultView::create_from_result_range(&result, 5, 26))
      .join(shape_range(26, text.len()));

    assert_eq!(view.start_index(), 0);
    assert_eq!(view.end_index() as usize, text.len());
    assert_glyphs_match(
      &glyphs(&view),
      &glyphs(&ShapeResultView::create_from_result(&result)),
      0,
    );
    assert_eq!(view.width, result.width());
  }

  #[test]
  fn trim_end_of_view() {
    let (_fonts, font) = geist();
    let result = shape(&font, "12345678901234567890");
    let view1 = ShapeResultView::create_from_result_range(&result, 5, 20);

    assert_eq!((view1.num_characters, view1.glyphs().len()), (15, 15));

    let view2 = view1.slice(5, 19);

    assert_eq!((view2.num_characters, view2.glyphs().len()), (14, 14));
  }

  #[test]
  fn previous_safe_offset_inside_view() {
    let (_fonts, font) = geist();
    let result = shape(&font, "Blah bla test something. ");

    let view1 = ShapeResultView::create_from_result_range(&result, 9, 14);

    assert_eq!(view1.previous_safe_to_break_offset(14), 14);

    let view2 = ShapeResultView::create_from_result_range(&result, 9, 25);

    assert_eq!(view2.previous_safe_to_break_offset(24), 24);
  }

  /// Blink's `ArabicSingleView`, in UTF-8 bytes: each Arabic letter takes two.
  #[test]
  fn arabic_single_view() {
    let mut fonts = Fonts::default();

    register(&mut fonts, SCHEHERAZADE, "Scheherazade");

    let font = font(&fonts, "Scheherazade");
    let shape_rtl =
      |text: &str| Rc::new(HarfBuzzShaper::new(text).shape_all(&font, TextDirection::Rtl));
    let result = shape_rtl("\u{639}\u{631}\u{628}\u{649} \u{646}\u{635}");
    let all = glyphs(&ShapeResultView::create_from_result(&result));
    let first_word = ShapeResultView::create_from_result_range(&result, 0, 8);
    let first_glyphs = glyphs(&first_word);
    let reference = glyphs(&ShapeResultView::create_from_result(&shape_rtl(
      "\u{639}\u{631}\u{628}\u{649}",
    )));

    assert_eq!(
      (first_word.start_index(), first_word.num_characters),
      (0, 8)
    );
    assert_eq!((first_word.glyphs().len(), first_glyphs.len()), (4, 4));
    assert_glyphs_match(&first_glyphs, &reference, 0);
    assert_glyphs_match(&first_glyphs, &all, 3);

    let last_word = ShapeResultView::create_from_result_range(&result, 8, 13);

    assert_eq!((last_word.start_index(), last_word.num_characters), (8, 5));
    assert_eq!((last_word.glyphs().len(), glyphs(&last_word).len()), (3, 3));
  }

  #[test]
  fn rtl_composite_view_indexes_the_source_string() {
    let mut fonts = Fonts::default();

    register(&mut fonts, SCHEHERAZADE, "Scheherazade");

    let font = font(&fonts, "Scheherazade");
    let shape_rtl =
      |text: &str| Rc::new(HarfBuzzShaper::new(text).shape_all(&font, TextDirection::Rtl));
    let text = "\u{639}\u{631}\u{628}\u{649} \u{646}\u{635}";
    let line_start = shape_rtl("\u{639}\u{631}\u{628}\u{649} ");
    let result = shape_rtl(text);
    let indexed = |view: &ShapeResultView| {
      glyphs(view)
        .into_iter()
        .map(|(character_index, glyph, _)| (character_index, glyph))
        .collect::<Vec<_>>()
    };
    let expected = indexed(&ShapeResultView::create_from_result(&result));
    let view = ShapeResultView::create_from_result(&line_start)
      .join(ShapeResultView::create_from_result_range(&result, 9, 13));
    let rebuilt_result = view.create_shape_result();
    let rebuilt = ShapeResultView::create_from_result(&Rc::new(rebuilt_result.clone()));
    let last_word = view.slice(9, 13);

    assert_eq!(
      indexed(&last_word),
      indexed(&ShapeResultView::create_from_result_range(&result, 9, 13))
    );

    for offset in (1..=13).filter(|&offset| text.is_char_boundary(offset as usize)) {
      assert_eq!(
        view.previous_safe_to_break_offset(offset),
        rebuilt_result.previous_safe_to_break_offset(offset),
        "previous safe break before {offset}"
      );
    }

    assert_eq!(indexed(&view), expected);
    assert_eq!(indexed(&rebuilt), expected);
  }

  /// Blink's `PreviousSafeToBreak`: a view of Hebrew with points finds the safe offsets the
  /// result it creates caches. Blink's offsets are characters; these are their UTF-8 bytes.
  #[test]
  fn previous_safe_to_break() {
    let (_fonts, font) = geist();
    let byte_of = |character: usize| {
      HEBREW
        .char_indices()
        .nth(character)
        .map_or(HEBREW.len(), |(byte, _)| byte)
    };
    let shaper = HarfBuzzShaper::new(HEBREW);
    let shape_result = Rc::new(shaper.shape(&font, TextDirection::Rtl, byte_of(51), byte_of(131)));
    let (start_offset, end_offset) = (byte_of(59) as u32, byte_of(118) as u32);
    let view = ShapeResultView::create_from_result_range(&shape_result, start_offset, end_offset);
    let result = view.create_shape_result();
    let offsets =
      (start_offset + 1..=end_offset).filter(|&offset| HEBREW.is_char_boundary(offset as usize));

    for offset in offsets {
      assert_eq!(
        view.previous_safe_to_break_offset(offset),
        result.previous_safe_to_break_offset(offset)
      );
    }
  }

  #[test]
  fn create_shape_result_matches_the_view() {
    let (_fonts, font) = geist();
    let result = shape(&font, "Test run with multiple words.");
    let view = ShapeResultView::create_from_result_range(&result, 5, 22);
    let copy = Rc::new(view.create_shape_result());

    assert_eq!(copy.start_index, view.start_index());
    assert_eq!(copy.num_characters, view.num_characters);
    assert_eq!(copy.width(), view.width);
    assert_eq!(
      glyphs(&ShapeResultView::create_from_result(&copy)),
      glyphs(&view)
    );
  }
}
