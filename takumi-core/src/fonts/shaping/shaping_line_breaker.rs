//! Blink's [`ShapingLineBreaker`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/platform/fonts/shaping/shaping_line_breaker.cc).

use std::{ops::Range, rc::Rc};

use super::{shape_result::ShapeResult, shape_result_view::ShapeResultView};
use crate::{
  layout_unit::LayoutUnit,
  text::{
    character::{char_at, char_before, is_other_space_separator},
    line_break_iterator::{BreakSpaceType, LineBreakIterator},
  },
};

/// Blink's `ShapingLineBreaker::Result` and the line it describes.
#[derive(Debug)]
pub(crate) struct ShapedLine {
  pub(crate) view: ShapeResultView,
  pub(crate) end: usize,
  /// The line is the spaces that trail the text before it.
  pub(crate) has_trailing_spaces: bool,
  /// No break opportunity fits.
  pub(crate) is_overflow: bool,
}

impl ShapedLine {
  fn new(view: ShapeResultView, end: usize, is_overflow: bool) -> Self {
    Self {
      view,
      end,
      has_trailing_spaces: false,
      is_overflow,
    }
  }
}

/// Blink's `BreakOpportunity`: a break, and where the spaces before it that may hang start.
#[derive(Debug, Clone, Copy)]
struct BreakOpportunity {
  offset: usize,
  hang_start: Option<usize>,
}

impl BreakOpportunity {
  fn new(text: &str, offset: usize) -> Self {
    let hang_start = text[..offset].trim_end_matches(is_breakable_space).len();

    Self {
      offset,
      hang_start: (hang_start < offset).then_some(hang_start),
    }
  }
}

/// Blink's `IsBreakableSpace`, with ideographic space.
fn is_breakable_space(ch: char) -> bool {
  LineBreakIterator::is_breakable_space(ch) || is_other_space_separator(ch)
}

/// Blink's `FlipRtl`: logical advances to visual ones, and back.
fn flip_rtl(is_ltr: bool, value: LayoutUnit) -> LayoutUnit {
  if is_ltr { value } else { -value }
}

/// Blink's `ShapingLineBreaker`: cuts lines from a shaped text.
pub(crate) struct ShapingLineBreaker<'a> {
  pub(crate) result: &'a Rc<ShapeResult>,
  pub(crate) break_iterator: &'a LineBreakIterator<'a>,
  /// Shapes a range again, where a line's edge is not safe to break.
  pub(crate) shape: &'a dyn Fn(usize, usize) -> Rc<ShapeResult>,
  /// Where a line starts that a soft wrap made: its first glyphs may join the line before.
  pub(crate) wrapped_line_start: Option<usize>,
  /// Whether the end shapes again even after a space.
  pub(crate) reshape_end_at_space: bool,
  /// Whether an overflowing line is of no use.
  pub(crate) no_result_if_overflow: bool,
}

impl ShapingLineBreaker<'_> {
  /// The offset past the character at `offset`.
  fn next_character(&self, offset: usize) -> usize {
    offset
      + char_at(self.break_iterator.text(), offset)
        .len_utf8()
        .max(1)
  }

  fn is_after_space(&self, offset: usize) -> bool {
    is_breakable_space(char_before(self.break_iterator.text(), offset))
  }

  fn position(&self, offset: usize) -> LayoutUnit {
    self
      .result
      .cached_position_for_offset(offset as u32 - self.result.start_index)
  }

  fn previous_break_opportunity(&self, offset: usize, start: usize) -> BreakOpportunity {
    BreakOpportunity::new(
      self.break_iterator.text(),
      self
        .break_iterator
        .previous_break_opportunity(offset, start),
    )
  }

  fn next_break_opportunity(&self, offset: usize, len: usize) -> BreakOpportunity {
    BreakOpportunity::new(
      self.break_iterator.text(),
      self.break_iterator.next_break_opportunity(offset, len),
    )
  }

  /// The first safe break of a line from `start`, and the glyphs up to it shaped again.
  fn reshape_start(&self, start: usize, end: usize) -> (usize, Option<Rc<ShapeResult>>) {
    if self.wrapped_line_start != Some(start) {
      return (start, None);
    }

    let first_safe = self.result.cached_next_safe_to_break_offset(start as u32) as usize;

    if first_safe == start {
      return (start, None);
    }

    (first_safe, Some((self.shape)(start, first_safe.min(end))))
  }

  /// Blink's `ConcatShapeResults`: the reshaped start, the glyphs between the edges, and the
  /// reshaped end.
  fn concat(
    &self,
    line_start: Option<&Rc<ShapeResult>>,
    middle: Range<usize>,
    line_end: Option<&Rc<ShapeResult>>,
  ) -> ShapeResultView {
    let start = line_start.map(ShapeResultView::create_from_result);
    let middle = (!middle.is_empty()).then(|| {
      ShapeResultView::create_from_result_range(self.result, middle.start as u32, middle.end as u32)
    });
    let end = line_end.map(ShapeResultView::create_from_result);

    [start, middle, end]
      .into_iter()
      .flatten()
      .reduce(ShapeResultView::join)
      .unwrap_or_else(|| ShapeResultView::create_from_result_range(self.result, u32::MAX, u32::MAX))
  }

  /// Blink's `ShapeLine`: the longest line from `start` that fits `available_space`, or one that
  /// overflows when none does.
  pub(crate) fn shape_line(
    &self,
    start: usize,
    mut available_space: LayoutUnit,
  ) -> Option<ShapedLine> {
    debug_assert!(available_space >= LayoutUnit::ZERO);

    let result = self.result;
    let text = self.break_iterator.text();
    let is_ltr = result.is_ltr();
    let range_end = result.end_index() as usize;

    debug_assert!((result.start_index as usize..range_end).contains(&start));

    // No break needed, before `ensure_position_data`.
    if start == result.start_index as usize
      && available_space >= result.snapped_width()
      && result.is_start_safe_to_break()
    {
      return Some(ShapedLine::new(
        ShapeResultView::create_from_result(result),
        range_end,
        false,
      ));
    }

    result.ensure_position_data();

    let start_position = self.position(start);
    let (first_safe, mut line_start) = self.reshape_start(start, range_end);

    if let Some(reshaped) = &line_start {
      let old_width = flip_rtl(is_ltr, self.position(first_safe) - start_position);

      available_space =
        (available_space + (old_width - reshaped.snapped_width())).clamp_negative_to_zero();
    }

    let shape_to_end = |line_start: Option<&Rc<ShapeResult>>, is_overflow| {
      let middle = if line_start.is_some() {
        first_safe
      } else {
        start
      };

      Some(ShapedLine::new(
        self.concat(line_start, middle..range_end, None),
        range_end,
        is_overflow,
      ))
    };
    // The candidate break is the last offset before the available space runs out; the break is the
    // last valid one before it.
    let end_position = start_position + flip_rtl(is_ltr, available_space);
    let candidate_break = result.cached_offset_for_position(end_position) + result.start_index;

    if candidate_break as usize >= range_end {
      return shape_to_end(line_start.as_ref(), false);
    }

    // Float rounding can put the candidate before the start.
    let candidate_break = (candidate_break as usize).max(start);
    let next_opportunity =
      || self.next_break_opportunity(candidate_break.max(self.next_character(start)), range_end);
    let breaks_after_every_space =
      self.break_iterator.break_space() == BreakSpaceType::AfterEverySpace;
    let mut is_overflow = false;
    let mut opportunity;

    // In a run of trailing spaces, UAX #14 class BA, the break is after the run:
    // https://www.unicode.org/reports/tr14/#BA
    if breaks_after_every_space || !is_breakable_space(char_at(text, candidate_break)) {
      opportunity = self.previous_break_opportunity(candidate_break, start);

      if opportunity.offset <= start {
        is_overflow = true;
        opportunity = next_opportunity();
      }
    } else {
      opportunity = next_opportunity();

      // Spaces that do not reach the candidate overflow, unless a break before it fits.
      if opportunity.offset > candidate_break
        && opportunity
          .hang_start
          .is_none_or(|hang_start| hang_start > candidate_break)
      {
        let previous = self.previous_break_opportunity(candidate_break, start);

        if previous.offset > start {
          opportunity = previous;
        } else {
          is_overflow = true;
        }
      }
    }

    if is_overflow && self.no_result_if_overflow {
      return None;
    }

    if !breaks_after_every_space
      && is_breakable_space(char_at(text, candidate_break))
      && opportunity
        .hang_start
        .is_some_and(|hang_start| hang_start <= start)
    {
      let end = range_end.min(opportunity.offset);

      return Some(ShapedLine {
        has_trailing_spaces: true,
        ..ShapedLine::new(self.concat(None, start..end, None), end, is_overflow)
      });
    }

    let mut reshapes_end = true;

    // Nothing past `range_end` can be measured, and it may end a `<span>` before the opportunity.
    if opportunity.offset >= range_end {
      if is_overflow {
        return shape_to_end(line_start.as_ref(), true);
      }

      opportunity = BreakOpportunity::new(text, range_end);
      reshapes_end = false;
    } else if !self.reshape_end_at_space {
      reshapes_end = !self.is_after_space(opportunity.offset);
    }

    // Without the spaces that hang.
    let visible_end = |opportunity: &BreakOpportunity| match opportunity.hang_start {
      Some(hang_start) if !breaks_after_every_space => hang_start.max(self.next_character(start)),
      _ => opportunity.offset,
    };
    let mut end = visible_end(&opportunity);

    // Without a safe break between the start and the break, the whole range shapes again.
    if first_safe >= end {
      return Some(ShapedLine::new(
        ShapeResultView::create_from_result(&(self.shape)(start, end)),
        end,
        is_overflow,
      ));
    }

    let mut last_safe;
    let mut line_end = None;

    // From the last safe break, the line's end shapes again. When it no longer fits, the break
    // before is next.
    loop {
      last_safe = if reshapes_end {
        result.cached_previous_safe_to_break_offset(end as u32) as usize
      } else {
        end
      };

      if last_safe == end {
        break;
      }

      // So far back, or past the break as Blink still hits in https://crbug.com/1787026, the
      // whole line shapes again.
      if last_safe < first_safe || last_safe > end {
        last_safe = start;
        line_start = None;
      }

      let reshaped = (self.shape)(last_safe, end);

      if is_overflow
        || reshaped.width() <= flip_rtl(is_ltr, end_position - self.position(last_safe)).to_float()
      {
        line_end = Some(reshaped);

        break;
      }

      opportunity = self.previous_break_opportunity(end - char_before(text, end).len_utf8(), start);

      // Nothing fits, so the line overflows. Past the candidate suits ligatures, before it
      // kerning.
      if opportunity.offset <= start {
        is_overflow = true;
        opportunity = self.previous_break_opportunity(candidate_break, start);

        if opportunity.offset <= start {
          opportunity = next_opportunity();

          if opportunity.offset >= range_end {
            return shape_to_end(line_start.as_ref(), true);
          }
        }
      }

      end = visible_end(&opportunity);
    }

    let middle = if line_start.is_some() {
      first_safe
    } else {
      start
    };

    Some(ShapedLine::new(
      self.concat(line_start.as_ref(), middle..last_safe, line_end.as_ref()),
      end,
      is_overflow,
    ))
  }

  /// Blink's `ShapeLineAt`: the line from `start` to `end`, its edges shaped again if not safe.
  pub(crate) fn shape_line_at(&self, start: usize, end: usize) -> ShapeResultView {
    debug_assert!(end > start);

    self.result.ensure_position_data();

    let (first_safe, line_start) = self.reshape_start(start, end);

    if first_safe >= end {
      return self.concat(line_start.as_ref(), end..end, None);
    }

    let last_safe = if !self.reshape_end_at_space && self.is_after_space(end) {
      end
    } else {
      self.result.cached_previous_safe_to_break_offset(end as u32) as usize
    };
    let line_end = (last_safe != end).then(|| (self.shape)(last_safe, end));

    self.concat(
      line_start.as_ref(),
      first_safe..last_safe,
      line_end.as_ref(),
    )
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::{
    fonts::{
      font::Font,
      shaping::{
        harfbuzz_shaper::HarfBuzzShaper,
        testing::{geist, geist_mono},
      },
    },
    resources::font::Fonts,
    style::Direction as TextDirection,
    text::line_break_iterator::LineBreakType,
  };

  struct Fixture<'t> {
    shaper: HarfBuzzShaper<'t>,
    font: Font,
    result: Rc<ShapeResult>,
  }

  impl<'t> Fixture<'t> {
    fn new(text: &'t str) -> (Fonts, Self) {
      Self::with_font(text, geist())
    }

    fn with_font(text: &'t str, (fonts, font): (Fonts, Font)) -> (Fonts, Self) {
      let shaper = HarfBuzzShaper::new(text);
      let result = Rc::new(shaper.shape_all(&font, TextDirection::Ltr));

      (
        fonts,
        Self {
          shaper,
          font,
          result,
        },
      )
    }

    fn shape(&self, start: usize, end: usize) -> ShapeResult {
      self
        .shaper
        .shape(&self.font, TextDirection::Ltr, start, end)
    }

    /// The break offset and the line of `result`, from `start` in `available_space`.
    fn shape_line(
      &self,
      result: &Rc<ShapeResult>,
      break_iterator: &LineBreakIterator<'_>,
      start: usize,
      available_space: LayoutUnit,
    ) -> (usize, ShapeResultView) {
      let line = ShapingLineBreaker {
        result,
        break_iterator,
        shape: &|start, end| Rc::new(self.shape(start, end)),
        wrapped_line_start: None,
        reshape_end_at_space: true,
        no_result_if_overflow: false,
      }
      .shape_line(start, available_space)
      .unwrap();

      (line.end, line.view)
    }
  }

  fn iterator(text: &str, break_type: LineBreakType) -> LineBreakIterator<'_> {
    LineBreakIterator::new(text, break_type, BreakSpaceType::AfterSpaceRun)
  }

  #[test]
  fn shape_line_latin() {
    let text = "Test run with multiple words and breaking opportunities.";
    let (_fonts, fixture) = Fixture::new(text);
    let break_iterator = iterator(text, LineBreakType::Normal);
    // "Test run with multiple", "Test run with", "Test run", "Test"
    let first4 = fixture.shape(0, 22).snapped_width();
    let first3 = fixture.shape(0, 13).snapped_width();
    let first2 = fixture.shape(0, 8).snapped_width();
    let first1 = fixture.shape(0, 4).snapped_width();
    let full = fixture.result.snapped_width();

    assert!(first4 < full && first3 < first4 && first2 < first3 && first1 < first2);

    let breaker =
      |start, available| fixture.shape_line(&fixture.result, &break_iterator, start, available);
    let one = LayoutUnit::from_int(1);
    let cases = [
      (full, 56, full),
      (first4, 22, first4),
      (first4 + LayoutUnit::from_int(10), 22, first4),
      (first4 - one, 13, first3),
      (first3, 13, first3),
      (first3 - one, 8, first2),
      (first2, 8, first2),
      (first2 - one, 4, first1),
      (first1, 4, first1),
      // No earlier break.
      (first1 - one, 4, first1),
    ];

    for (available_space, break_offset, width) in cases {
      let (offset, line) = breaker(0, available_space);

      assert_eq!((offset, line.snapped_width()), (break_offset, width));
    }
  }

  /// A line too narrow for its first character breaks after it, a whole multi-byte character.
  #[test]
  fn shape_line_breaks_after_a_whole_character() {
    let text = "\u{3000}\u{3000}a b";
    let (_fonts, fixture) = Fixture::new(text);
    let break_iterator = iterator(text, LineBreakType::Normal);
    let breaker =
      |start, available| fixture.shape_line(&fixture.result, &break_iterator, start, available);

    for available in [0, 1, 4] {
      let (offset, _) = breaker(0, LayoutUnit::from_int(available));

      assert!(text.is_char_boundary(offset), "{available}: {offset}");
    }
  }

  #[test]
  fn shape_line_latin_multi_line() {
    let text = "Line breaking test case.";
    let (_fonts, fixture) = Fixture::new(text);
    let break_iterator = iterator(text, LineBreakType::Normal);
    let first = fixture.shape(0, 4).snapped_width();
    let mid_third = fixture.shape(0, 16).snapped_width();
    let full = fixture.result.snapped_width();
    let breaker =
      |start, available| fixture.shape_line(&fixture.result, &break_iterator, start, available);

    assert_eq!(breaker(0, full - LayoutUnit::from_int(1)).0, 18);
    assert_eq!(breaker(0, first).0, 4);
    assert_eq!(breaker(0, mid_third).0, 13);
    assert_eq!(breaker(13, mid_third).0, 24);
  }

  #[test]
  fn shape_line_latin_break_all() {
    let text = "Testing break type-break all.";
    // Geist kerns "y" before "p", which Blink's test font does not.
    let (_fonts, fixture) = Fixture::with_font(text, geist_mono());
    let break_iterator = iterator(text, LineBreakType::BreakAll);
    let midpoint = fixture.shape(0, 16).snapped_width();
    let full = fixture.result.snapped_width();
    let breaker =
      |start, available| fixture.shape_line(&fixture.result, &break_iterator, start, available);
    let (offset, line) = breaker(0, midpoint);

    assert_eq!((offset, line.snapped_width()), (16, midpoint));

    let (offset, line) = breaker(16, full);

    assert_eq!(offset, 29);
    assert!(midpoint >= line.snapped_width());
  }

  #[test]
  fn shape_line_zero_available_width() {
    let text = "Testing overflow line break.";
    let (_fonts, fixture) = Fixture::new(text);
    let break_iterator = iterator(text, LineBreakType::Normal);
    let breaker =
      |start, available| fixture.shape_line(&fixture.result, &break_iterator, start, available);

    for (start, break_offset) in [(0, 7), (8, 16), (17, 21), (22, 28)] {
      assert_eq!(breaker(start, LayoutUnit::ZERO).0, break_offset);
    }
  }

  #[test]
  fn shape_line_range_end_mid_word() {
    let text = "Mid word";
    let (_fonts, fixture) = Fixture::new(text);
    let break_iterator = iterator(text, LineBreakType::Normal);
    let result = Rc::new(fixture.shape(0, 2));
    let breaker = |start, available| fixture.shape_line(&result, &break_iterator, start, available);
    let (offset, line) = breaker(0, LayoutUnit::MAX);

    assert_eq!((offset, line.width), (2, result.width()));
  }

  #[test]
  fn break_opportunities() {
    // Blink's positions in UTF-16 code units, here in bytes: U+00AD takes two.
    let cases: [(&str, &[usize]); 5] = [
      ("x y z", &[2, 4, 5]),
      ("y\u{AD}z", &[3, 4]),
      ("\u{AD}z", &[2, 3]),
      ("y\u{AD}", &[3]),
      ("\u{AD}\u{AD}z", &[4, 5]),
    ];

    for (text, expected) in cases {
      let (_fonts, fixture) = Fixture::new(text);
      let break_iterator = iterator(text, LineBreakType::Normal);
      let breaker = ShapingLineBreaker {
        result: &fixture.result,
        break_iterator: &break_iterator,
        shape: &|start, end| Rc::new(fixture.shape(start, end)),
        wrapped_line_start: None,
        reshape_end_at_space: true,
        no_result_if_overflow: false,
      };
      let mut next = Vec::new();

      for i in 0..=text.len() {
        let offset = breaker.next_break_opportunity(i, text.len()).offset;

        if next.last() != Some(&offset) {
          next.push(offset);
        }
      }

      let mut previous = Vec::new();

      for i in (1..=text.len()).rev() {
        let offset = breaker.previous_break_opportunity(i, 0).offset;

        if offset != 0 && previous.last() != Some(&offset) {
          previous.push(offset);
        }
      }

      previous.reverse();

      assert_eq!(next, expected, "next {text:?}");
      assert_eq!(previous, expected, "previous {text:?}");
    }
  }
}
