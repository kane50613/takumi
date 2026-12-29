//! What happens when an item does not fit: the line is cut back to an earlier break.

use super::{
  InlineItem, InlineItemResult, InlineItemType, LineBreakState, LineBreaker, WhitespaceState,
  char_at, is_breakable_space,
};
use crate::layout_unit::LayoutUnit;

/// Blink's `ShouldWrapLine() && !ShouldBreakSpaces()`: whether the item's white space trails a line.
fn has_trailable_spaces(item: &InlineItem<'_>) -> bool {
  item.style().is_some_and(|style| {
    let style = &style.inherited_data;

    style.text_wrap_mode.should_wrap_line() && !style.white_space_collapse.should_break_spaces()
  })
}

impl<'a, 'c> LineBreaker<'a, '_, 'c> {
  /// Blink's `HandleOverflowIfNeeded`.
  pub(super) fn handle_overflow_if_needed(&mut self) -> bool {
    let overflows = self.state == LineBreakState::Continue && !self.can_fit_on_line();

    if overflows {
      self.handle_overflow();
    }

    overflows
  }

  /// Blink's `HandleOverflow`: the last item does not fit, so the line ends at the last break that
  /// does, or else at the first one.
  pub(super) fn handle_overflow(&mut self) {
    let available_width = self.available_width_to_fit();
    // A hyphen at the end counts only where the line ends with it.
    let hyphen_index = self.hyphen_index.take();
    // The items before fit once this goes negative.
    let mut width_to_rewind = self.position - available_width;
    let mut first_break = None;
    let mut can_break_anywhere = self.break_anywhere_if_overflow;
    let count = self.line.results.len();

    for index in (0..count).rev() {
      let result = &self.line.results[index];

      can_break_anywhere |= result.break_anywhere_if_overflow;

      if index + 1 < count && result.can_break_after {
        if width_to_rewind <= LayoutUnit::ZERO {
          self.rewind_overflow(index + 1);

          return;
        }

        first_break = Some(index + 1);
      }

      width_to_rewind -= result.inline_size;

      // Part of a text may fit.
      if width_to_rewind < LayoutUnit::ZERO
        && result.may_break_inside
        && result.item.item_type == InlineItemType::Text
        && result.length() != 0
        && self.break_inside(index, -width_to_rewind)
      {
        return;
      }
    }

    // With only leading floats, the indent goes too, so it alone does not overflow.
    if self.applied_text_indent != LayoutUnit::ZERO
      && width_to_rewind > LayoutUnit::ZERO
      && self.is_first_formatted_line
      && self
        .leading_floats
        .is_some_and(|leading_floats| !leading_floats.floats.is_empty())
    {
      self.position -= self.applied_text_indent;
      width_to_rewind -= self.applied_text_indent;
      self.applied_text_indent = LayoutUnit::ZERO;

      if width_to_rewind <= LayoutUnit::ZERO {
        self.state = LineBreakState::Done;

        return;
      }
    }

    self.disable_score_line_break = true;
    self.disable_bisect_line_break = true;

    // `overflow-wrap` breaks the line again, anywhere.
    if can_break_anywhere && !self.override_break_anywhere {
      self.override_break_anywhere = true;
      self.state = LineBreakState::Continue;

      // The style applies again, as the line now breaks under other conditions.
      let style = self
        .line
        .results
        .first()
        .map_or(self.current_style, |result| result.style);

      self.apply_style(style);

      if !self.line.results.is_empty() {
        self.rewind(0);
      }

      return;
    }

    self.line.has_overflow = true;
    self.hyphen_index = hyphen_index.filter(|&index| index < self.line.results.len());

    if let Some(first_break) = first_break {
      self.rewind_overflow(first_break);
    } else if self
      .line
      .results
      .last()
      .is_some_and(|last| last.can_break_after)
    {
      self.state = LineBreakState::Trailing;
    } else {
      self.state = LineBreakState::Overflow;
    }
  }

  /// Breaks the text at `index` where it fits `available_width`. Returns false, with the line as it
  /// was, when no break in it does.
  fn break_inside(&mut self, index: usize, available_width: LayoutUnit) -> bool {
    let result = &self.line.results[index];
    let item = result.item;
    // Narrower than now, so the break is not at the end when the text fits but what follows does
    // not.
    let narrower = result.inline_size - LayoutUnit::from_int(1);

    // `font-size: 0` cannot narrow, so the previous opportunity.
    if narrower <= LayoutUnit::ZERO {
      let breaks = index + 1 < self.line.results.len() && self.break_text_before_end(index);

      if breaks {
        self.rewind_overflow(index + 1);
      }

      return breaks;
    }

    let Some(shape_result) = &item.shape_result else {
      return false;
    };
    let before = result.clone();
    let style_before = self.current_style;

    self.set_style(before.style);
    self.break_text(
      index,
      shape_result,
      available_width.min(narrower),
      available_width,
    );

    let result = &self.line.results[index];

    if result.can_break_after
      && result.inline_size + self.hyphen_inline_size() <= available_width
      && result.end_offset() < before.end_offset()
    {
      if index + 1 == self.line.results.len() {
        self.position += result.inline_size - before.inline_size;
        self.current = result.end();
        self.handle_trailing_spaces(item, shape_result);
      } else {
        self.state = LineBreakState::Trailing;
        self.rewind(index + 1);
      }

      return true;
    }

    // Shaping again or rounding may even have moved the end later.
    self.hyphen_index = None;
    self.line.results[index] = before;
    self.set_style(style_before);
    false
  }

  /// Blink's `RewindOverflow`: cuts the line back to `new_end`, keeping the items there that trail
  /// it.
  fn rewind_overflow(&mut self, mut new_end: usize) {
    let text = self.text();
    let mut open_tag_count = 0_usize;
    let mut end = new_end;

    while let Some(result) = self.line.results.get(end) {
      let item = result.item;

      match item.item_type {
        InlineItemType::Text if result.length() > 0 => {
          let is_unshaped = self.break_anywhere_if_overflow && !self.override_break_anywhere;
          let has_shape = result.shape_result.is_some();

          if !(has_shape || is_unshaped)
            || !has_trailable_spaces(item)
            || !is_breakable_space(char_at(text, result.start_offset()))
          {
            break;
          }

          // Spaces and then other characters: the spaces join the line from the text again.
          if !has_shape
            || !text[result.text_offset.clone()]
              .chars()
              .all(is_breakable_space)
          {
            self.state = LineBreakState::Trailing;
            self.rewind(end);

            return;
          }
        }
        InlineItemType::Control if !has_trailable_spaces(item) => break,
        InlineItemType::AtomicInline
        | InlineItemType::OutOfFlowPositioned
        | InlineItemType::ListMarker => break,
        // "<span>text" does not trail, "<span> text" does, so where the outermost tag opened is
        // kept.
        InlineItemType::OpenTag => {
          if open_tag_count == 0 {
            new_end = end;
          }

          open_tag_count += 1;
        }
        InlineItemType::CloseTag => open_tag_count = open_tag_count.saturating_sub(1),
        _ => {}
      }

      end += 1;
    }

    if open_tag_count != 0 {
      end = new_end;
    }

    self.state = LineBreakState::Done;

    if end < self.line.results.len() {
      self.rewind(end);

      return;
    }

    // Everything trails.
    self.trailing_whitespace = WhitespaceState::Unknown;
    self.position = self.line.compute_width();
    self.line.is_last_line = self.is_finished();
  }

  /// Blink's `Rewind`: takes the results from `new_end` on off the line.
  pub(super) fn rewind(&mut self, new_end: usize) {
    self.rewind_floats(new_end);

    if let Some(last) = new_end
      .checked_sub(1)
      .map(|index| &self.line.results[index])
    {
      // The last result's end, which a cut may have moved before the next one's start.
      self.current = last.end();

      if self.current.text_offset == last.item.end_offset() {
        self.current.item_index += 1;
      }

      self.trailing_whitespace = WhitespaceState::Unknown;

      // Empty text after a space breaks there. <http://crbug.com/1104534>
      while self
        .items()
        .get(self.current.item_index)
        .is_some_and(|item| item.item_type == InlineItemType::Text && item.length() == 0)
      {
        self.current.item_index += 1;
      }
    } else {
      self.current = self.line.start;
      self.trailing_whitespace = WhitespaceState::Leading;
    }

    self.set_style(self.line.results[new_end].style);
    self.line.results.truncate(new_end);
    self.hyphen_index = self
      .hyphen_index
      .filter(|&index| index < new_end)
      .or_else(|| self.last_hyphen());
    self.position = self.line.compute_width();

    if self.cloned_edges.is_on_line {
      self.recalc_cloned_edges();
    }
  }

  /// Blink's `RestoreLastHyphen`: the hyphen of the last item, if it has one.
  fn last_hyphen(&self) -> Option<usize> {
    let index = self.line.results.iter().rposition(|result| {
      result.hyphen.is_some()
        || matches!(
          result.item.item_type,
          InlineItemType::Text | InlineItemType::AtomicInline
        )
    })?;

    self.line.results[index].hyphen.is_some().then_some(index)
  }

  /// Blink's `RewindTrailingOpenTags`: the line wraps before the tags open at its end.
  pub(super) fn rewind_trailing_open_tags(&mut self) {
    let results = &self.line.results;
    let is_tag =
      |result: &InlineItemResult<'a, 'c>| result.item.item_type == InlineItemType::OpenTag;

    if let Some(last) = results.iter().rposition(|result| !is_tag(result))
      && let Some(start) = results.get(last + 1).map(InlineItemResult::start)
    {
      self.rewind(last + 1);
      self.current = start;
    }
  }
}
