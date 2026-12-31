//! Blink's [`ShapingLineBreaker`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/platform/fonts/shaping/shaping_line_breaker.cc).

use std::{cell::RefCell, ops::Range, rc::Rc};

use super::shape_result::ShapeResult;
use crate::{
  layout_unit::{InlineLayoutUnit, LayoutUnit},
  text::{
    character::{char_at, char_before, is_other_space_separator},
    line_break_iterator::{BreakSpaceType, LineBreakIterator},
  },
};

/// How many characters past a line the first safe break may be for the line to shape up to it, as
/// Blink does however far that is. In an unbroken run of more characters without a safe break, a
/// line may break at another place than Blink's.
const MAX_RESHAPED_CHARACTERS: usize = 4096;

/// How many characters around an offset shaping reads to place the glyph there, as many as
/// HarfBuzz's `HB_MAX_CONTEXT_LENGTH` lets a rule match.
const SHAPING_CONTEXT: usize = 64;

/// Blink's `ShapingLineBreaker::Result` and the line it describes.
#[derive(Debug)]
pub(crate) struct ShapedLine {
  pub(crate) view: ShapeResult,
  pub(crate) end: usize,
  /// The line is the spaces that trail the text before it.
  pub(crate) has_trailing_spaces: bool,
  /// No break opportunity fits.
  pub(crate) is_overflow: bool,
}

impl ShapedLine {
  fn new(view: ShapeResult, end: usize, is_overflow: bool) -> Self {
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

/// A fitting offset can be inside a UTF-8 scalar.
fn is_breakable_space_at(text: &str, offset: usize) -> bool {
  is_breakable_space(char_at(text, text.floor_char_boundary(offset)))
}

/// Blink's `ShapingLineBreaker`: cuts lines from a shaped text.
pub(crate) struct ShapingLineBreaker<'a> {
  pub(crate) result: &'a Rc<ShapeResult>,
  pub(crate) break_iterator: &'a LineBreakIterator<'a>,
  /// Shapes a range again, where a line's edge is not safe to break.
  pub(crate) shape: &'a dyn Fn(usize, usize) -> ShapeResult,
  /// Where a line starts that a soft wrap made: its first glyphs may join the line before.
  pub(crate) wrapped_line_start: Option<usize>,
  /// Whether the end shapes again even after a space.
  pub(crate) reshape_end_at_space: bool,
  /// Whether an overflowing line is of no use.
  pub(crate) no_result_if_overflow: bool,
  /// The last start of a line shaped again, which the next try of the line asks for again.
  pub(crate) line_start: &'a RefCell<Option<ShapeResult>>,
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
  fn reshape_start(&self, start: usize, end: usize) -> (usize, Option<ShapeResult>) {
    if self.wrapped_line_start != Some(start) {
      return (start, None);
    }

    let first_safe = self.result.next_safe_to_break(start);

    if first_safe == start {
      return (start, None);
    }

    (
      first_safe,
      Some(self.shape_line_start(start..first_safe.min(end))),
    )
  }

  /// The glyphs of `range`, which a line starts with.
  fn shape_line_start(&self, range: Range<usize>) -> ShapeResult {
    let mut known = self.line_start.borrow_mut();

    match &*known {
      Some(shape) if shape.range == range => shape.clone(),
      _ => known.insert((self.shape)(range.start, range.end)).clone(),
    }
  }

  /// The offset `count` characters after `offset`, or the end of the shape.
  fn after_characters(&self, offset: usize, count: usize) -> usize {
    let text = &self.break_iterator.text()[..self.result.range.end];
    let offset = text.ceil_char_boundary(offset);

    text[offset..]
      .char_indices()
      .nth(count)
      .map_or(text.len(), |(index, _)| offset + index)
  }

  /// Blink's `ConcatShapeResults`: the reshaped start, the glyphs between the edges, and the
  /// reshaped end.
  fn concat(
    &self,
    line_start: Option<ShapeResult>,
    middle: Range<usize>,
    line_end: Option<ShapeResult>,
  ) -> ShapeResult {
    let middle = (!middle.is_empty()).then(|| self.result.slice(middle));

    [line_start, middle, line_end]
      .into_iter()
      .flatten()
      .reduce(ShapeResult::join)
      .unwrap_or_else(|| self.result.slice(usize::MAX..usize::MAX))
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
    let range_end = result.range.end;

    debug_assert!(result.range.contains(&start));

    // No break needed.
    if start == result.range.start
      && InlineLayoutUnit::from(available_space) >= result.end_position().snap()
      && available_space >= result.snapped_width()
      && result.is_start_safe_to_break()
    {
      return Some(ShapedLine::new(
        ShapeResult::clone(result),
        range_end,
        false,
      ));
    }

    let start_position = result.inline_position(start);
    let first_safe = if self.wrapped_line_start == Some(start) {
      result.next_safe_to_break(start)
    } else {
      start
    };

    debug_assert!(first_safe <= range_end);

    // Where the line ends unless shaping its start again moves it, asked for only when it matters.
    let expected_end = if first_safe - start > MAX_RESHAPED_CHARACTERS {
      result
        .offset_at(start_position + InlineLayoutUnit::from(available_space))
        .max(start)
    } else {
      first_safe
    };
    let distance = first_safe.saturating_sub(expected_end);
    // A character takes 1 to 4 bytes, so most distances need no count.
    let is_far = distance > MAX_RESHAPED_CHARACTERS
      && (distance > 4 * MAX_RESHAPED_CHARACTERS
        || first_safe > self.after_characters(expected_end, MAX_RESHAPED_CHARACTERS));
    let line_start =
      (first_safe != start && !is_far).then(|| self.shape_line_start(start..first_safe));
    let new_width = if is_far {
      // The first glyphs shaped again, and from where the break no longer shows, those of the text.
      let settled = self.after_characters(expected_end, SHAPING_CONTEXT);
      let reshaped = self.shape_line_start(start..self.after_characters(settled, SHAPING_CONTEXT));

      (start + 1..=settled)
        .rev()
        .find_map(|offset| reshaped.snapped_width_with_rest(result, offset, first_safe))
    } else {
      line_start.as_ref().map(ShapeResult::snapped_width)
    };

    if let Some(new_width) = new_width {
      let old_width = (result.inline_position(first_safe) - start_position).ceil_to_layout();

      available_space = (available_space + (old_width - new_width)).clamp_negative_to_zero();
    }

    let shape_to_end = |line_start: Option<ShapeResult>, is_overflow| {
      let line_start = line_start.or_else(|| self.reshape_start(start, range_end).1);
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
    let end_position = start_position + InlineLayoutUnit::from(available_space);
    let candidate_break = result.offset_at(end_position);

    if candidate_break >= range_end {
      return shape_to_end(line_start, false);
    }

    // Float rounding can put the candidate before the start.
    let candidate_break = candidate_break.max(start);
    let next_opportunity =
      || self.next_break_opportunity(candidate_break.max(self.next_character(start)), range_end);
    let breaks_after_every_space =
      self.break_iterator.break_space() == BreakSpaceType::AfterEverySpace;
    let mut is_overflow = false;
    let mut opportunity;

    let candidate_is_space = is_breakable_space_at(text, candidate_break);
    // In a run of trailing spaces, UAX #14 class BA, the break is after the run:
    // https://www.unicode.org/reports/tr14/#BA
    if breaks_after_every_space || !candidate_is_space {
      opportunity = self.previous_break_opportunity(candidate_break, start);

      if opportunity.offset <= start {
        if self.no_result_if_overflow {
          return None;
        }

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
          if self.no_result_if_overflow {
            return None;
          }

          is_overflow = true;
        }
      }
    }

    if !breaks_after_every_space
      && candidate_is_space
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
        return shape_to_end(line_start, true);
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
      return Some(ShapedLine::new((self.shape)(start, end), end, is_overflow));
    }

    let mut line_start = line_start.or_else(|| self.reshape_start(start, range_end).1);
    let mut last_safe;
    let mut line_end = None;

    // From the last safe break, the line's end shapes again. When it no longer fits, the break
    // before is next.
    loop {
      last_safe = if reshapes_end {
        result.previous_safe_to_break(end)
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
        || reshaped.width() <= (end_position - result.inline_position(last_safe)).to_float()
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
            return shape_to_end(line_start, true);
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
      self.concat(line_start, middle..last_safe, line_end),
      end,
      is_overflow,
    ))
  }

  /// Blink's `ShapeLineAt`: the line from `start` to `end`, its edges shaped again if not safe.
  pub(crate) fn shape_line_at(&self, start: usize, end: usize) -> ShapeResult {
    debug_assert!(end > start);

    let (first_safe, line_start) = self.reshape_start(start, end);

    if first_safe >= end {
      return self.concat(line_start, end..end, None);
    }

    let last_safe = if !self.reshape_end_at_space && self.is_after_space(end) {
      end
    } else {
      self.result.previous_safe_to_break(end)
    };
    let line_end = (last_safe != end).then(|| (self.shape)(last_safe, end));

    self.concat(line_start, first_safe..last_safe, line_end)
  }
}

#[cfg(test)]
mod tests {
  use std::cell::Cell;

  use super::*;
  use crate::{
    fonts::{
      font::Font,
      shaping::{
        harfbuzz_shaper::HarfBuzzShaper,
        testing::{geist, geist_mono, pair_state},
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
    ) -> (usize, ShapeResult) {
      let line = ShapingLineBreaker {
        result,
        break_iterator,
        shape: &|start, end| self.shape(start, end),
        wrapped_line_start: None,
        reshape_end_at_space: true,
        no_result_if_overflow: false,
        line_start: &RefCell::default(),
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
  fn a_breakable_space_is_recognized_at_each_byte_of_its_scalar() {
    let text = "あ\u{3000}い";
    let start = "あ".len();
    let end = "あ\u{3000}".len();
    assert!(!is_breakable_space_at(text, start - 1));
    assert!((start..end).all(|offset| is_breakable_space_at(text, offset)));
    assert!(!is_breakable_space_at(text, end));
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

  /// A text kerned all along has no safe break, and each line shapes only what is near it.
  #[test]
  fn lines_of_a_text_without_safe_breaks_shape_little_of_it() {
    let text = "AV".repeat(16_384);
    let (_fonts, fixture) = Fixture::new(&text);

    assert_eq!(fixture.result.next_safe_to_break(1), text.len());

    let break_iterator = iterator(&text, LineBreakType::BreakCharacter);
    let available_space = LayoutUnit::from_int(128);
    let shaped = Cell::new(0);
    let mut start = 0;

    while start < text.len() {
      let line = ShapingLineBreaker {
        result: &fixture.result,
        break_iterator: &break_iterator,
        shape: &|start, end| {
          shaped.set(shaped.get() + end - start);
          fixture.shape(start, end)
        },
        wrapped_line_start: (start > 0).then_some(start),
        reshape_end_at_space: true,
        no_result_if_overflow: false,
        line_start: &RefCell::default(),
      }
      .shape_line(start, available_space)
      .unwrap();

      assert!(line.end > start);
      assert!(line.view.snapped_width() <= available_space);
      if line.end < text.len() {
        assert!(fixture.shape(start, line.end + 1).snapped_width() > available_space);
      }
      start = line.end;
    }

    assert!(shaped.get() < 64 * text.len(), "{}", shaped.get());
  }

  /// A line tried with less room, as for a hyphen, does not shape its start again.
  #[test]
  fn tries_of_a_line_share_its_start() {
    let text = "AV".repeat(300);
    let (_fonts, fixture) = Fixture::new(&text);
    let break_iterator = iterator(&text, LineBreakType::BreakCharacter);
    let shaped = Cell::new(0);
    let line_start = RefCell::default();
    let mut start = 0;

    while start < text.len() {
      let breaker = ShapingLineBreaker {
        result: &fixture.result,
        break_iterator: &break_iterator,
        shape: &|start, end| {
          shaped.set(shaped.get() + end - start);
          fixture.shape(start, end)
        },
        wrapped_line_start: (start > 0).then_some(start),
        reshape_end_at_space: true,
        no_result_if_overflow: false,
        line_start: &line_start,
      };

      breaker.shape_line(start, LayoutUnit::from_int(1));
      start = breaker.shape_line(start, LayoutUnit::ZERO).unwrap().end;
    }

    // Half the square of the text, and the lines themselves.
    assert!(
      shaped.get() < text.len() * (text.len() / 2 + 8),
      "{}",
      shaped.get()
    );
  }

  /// A font may take letters two by two, so that a break changes a glyph thousands of letters on
  /// and none before it. The width of a line counts that glyph too, as in Blink.
  #[test]
  fn a_line_counts_what_its_break_changes_far_on() {
    for count in [100, 101, 1_000, 1_001, 4_000, 4_001] {
      let text = format!("{}T", "n".repeat(count));
      let (_fonts, fixture) = Fixture::with_font(&text, pair_state());
      let result = &fixture.result;
      let break_iterator = iterator(&text, LineBreakType::BreakCharacter);

      assert_eq!(result.next_safe_to_break(1), text.len());

      for start in [1, 2, count / 2, count / 2 + 1] {
        for width in (1..60).step_by(7) {
          let available_space = LayoutUnit::from_int(width);
          let line = ShapingLineBreaker {
            result,
            break_iterator: &break_iterator,
            shape: &|start, end| fixture.shape(start, end),
            wrapped_line_start: Some(start),
            reshape_end_at_space: true,
            no_result_if_overflow: false,
            line_start: &RefCell::default(),
          }
          .shape_line(start, available_space)
          .unwrap();
          let start_position = result.position(start);
          let rest = fixture.shape(start, text.len());
          let narrowing = result.snapped_width() - start_position - rest.snapped_width();
          let space = (available_space + narrowing).clamp_negative_to_zero();
          let fitting = result.offset_at(InlineLayoutUnit::from(start_position + space));

          assert_eq!(
            line.end,
            fitting.clamp(start + 1, text.len()),
            "{count} {start} {width}"
          );
        }
      }
    }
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

  /// A line exactly as wide as its words holds them all, also from right to left.
  #[test]
  fn shape_line_rtl_exact_fit() {
    let text = "\u{5D0}\u{5D1} \u{5D2}\u{5D3} \u{5D4}\u{5D5}";
    let (_fonts, fixture) = Fixture::new(text);
    let break_iterator = iterator(text, LineBreakType::Normal);
    let result = Rc::new(fixture.shaper.shape_all(&fixture.font, TextDirection::Rtl));
    let words = result.position(9);
    let (offset, line) = fixture.shape_line(&result, &break_iterator, 0, words);

    assert_eq!((offset, line.snapped_width()), (9, words));
  }

  #[test]
  fn shape_line_range_end_mid_word() {
    let text = "Mid word";
    let (_fonts, fixture) = Fixture::new(text);
    let break_iterator = iterator(text, LineBreakType::Normal);
    let result = Rc::new(fixture.shape(0, 2));
    let breaker = |start, available| fixture.shape_line(&result, &break_iterator, start, available);
    let (offset, line) = breaker(0, LayoutUnit::MAX);

    assert_eq!((offset, line.width()), (2, result.width()));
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
        shape: &|start, end| fixture.shape(start, end),
        wrapped_line_start: None,
        reshape_end_at_space: true,
        no_result_if_overflow: false,
        line_start: &RefCell::default(),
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

  /// Line breaking keeps positions in 64-bit inline units past `LayoutUnit::MAX`.
  #[test]
  fn shape_line_past_layout_unit_max() {
    let text = "a bbb ccc";
    let (_fonts, fixture) = Fixture::new(text);
    let break_iterator = iterator(text, LineBreakType::Normal);
    let wide = Rc::new(ShapeResult::of_spaces(
      fixture.font.primary_font().cloned(),
      TextDirection::Ltr,
      0..text.len(),
      (0..2000)
        .map(|_| (0, 20_000.0))
        .chain([(2, 30.0), (6, 30.0)]),
    ));
    assert_eq!(
      fixture
        .shape_line(&wide, &break_iterator, 2, LayoutUnit::from_int(45))
        .0,
      5
    );
    assert_eq!(
      fixture
        .shape_line(&wide, &break_iterator, 2, LayoutUnit::from_int(70))
        .0,
      9
    );
  }
}
