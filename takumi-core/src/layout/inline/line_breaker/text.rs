//! Breaking a text item, and the white space around the break.

use std::rc::Rc;

use icu_properties::{CodePointMapData, props::BidiClass};

use super::{
  HyphenResult, InlineItem, InlineItemResult, InlineItemType, LineBreakState, LineBreaker,
  LineBreakerMode, ShapeResult, TextItemType, WhitespaceState, char_at, char_before,
  is_breakable_space,
};
use crate::{
  fonts::shaping::{
    harfbuzz_shaper::HarfBuzzShaper,
    shape_result_spacing::ShapeResultSpacing,
    shape_result_view::ShapeResultView,
    shaping_line_breaker::{ShapedLine, ShapingLineBreaker},
  },
  layout::inline::{inline_item::CollapseType, inline_node_data::InlineNodeData},
  layout_unit::LayoutUnit,
  text::{
    character::{LINE_FEED, OBJECT_REPLACEMENT_CHARACTER, SOFT_HYPHEN, is_other_space_separator},
    line_break_iterator::LineBreakType,
  },
};

/// Blink's `BreakResult`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BreakResult {
  Success,
  Overflow,
  BreakAt,
}

/// Blink's `IsBreakableSpaceOrOtherSeparator`.
fn is_space_or_separator(c: char) -> bool {
  is_breakable_space(c) || is_other_space_separator(c)
}

/// Blink's `IsBidiTrailingSpace`: a white space neutral.
fn is_bidi_trailing_space(c: char) -> bool {
  is_breakable_space(c) || CodePointMapData::<BidiClass>::new().get(c) == BidiClass::WhiteSpace
}

/// Blink's `NeedsAccurateEndPosition`: the line's end paints, so it must not be approximate.
fn paints_end(item: &InlineItem<'_>) -> bool {
  item.layout_object.is_some_and(|object| {
    let node = object.node();

    !node.context.text_decorations.as_slice().is_empty() || node.has_box_decoration_background()
  })
}

/// A cut of `item`'s shape, and the width it takes on the line.
fn set_shape(result: &mut InlineItemResult<'_, '_>, view: ShapeResultView) {
  result.inline_size = view.snapped_width().clamp_negative_to_zero();
  result.shape_result = Some(Rc::new(view));
}

/// Blink's `ShapeText`: shapes `start..end` of the item again, with its spacing.
pub(in crate::layout::inline) fn shape_text(
  items_data: &InlineNodeData<'_>,
  item: &InlineItem<'_>,
  start: usize,
  end: usize,
) -> Rc<ShapeResult> {
  let Some(object) = item.layout_object else {
    return Rc::new(ShapeResult::new(
      start as u32,
      (end - start) as u32,
      item.direction(),
    ));
  };
  let text = &items_data.text_content;
  let shaper = HarfBuzzShaper::new(text);
  let font = object.context().inline_font();
  let mut shape_result = if let Some(segments) = &items_data.segments {
    segments.shape_text(&shaper, &font, item.direction(), start, end, item.index)
  } else {
    let mut range = item.create_run_segmenter_range();

    range.start = start;
    range.end = end;
    shaper.shape_pre_segmented(&font, item.direction(), start, end, &range)
  };
  let mut spacing = ShapeResultSpacing::new(
    text,
    object
      .style()
      .inherited_data
      .white_space_collapse
      .should_preserve_white_spaces(),
  );

  if spacing.set_spacing_from(
    font.description.letter_spacing,
    font.description.word_spacing,
  ) {
    shape_result.apply_spacing(&mut spacing, 0);
  }

  Rc::new(shape_result)
}

impl<'a, 'c> LineBreaker<'a, '_, 'c> {
  /// Blink's `HandleText`.
  pub(super) fn handle_text(&mut self, item: &'a InlineItem<'c>, shape_result: &Rc<ShapeResult>) {
    let text = self.text();

    if self.state == LineBreakState::Trailing {
      self.handle_trailing_spaces(item, shape_result);

      return;
    }

    // Leading collapsible spaces go. The builder collapsed them to one.
    if self.trailing_whitespace == WhitespaceState::Leading
      && item.style().is_some_and(|style| {
        style
          .inherited_data
          .white_space_collapse
          .should_collapse_white_spaces()
      })
      && char_at(text, self.current.text_offset) == ' '
    {
      self.current.text_offset += 1;

      if self.current.text_offset == item.end_offset() {
        self.handle_empty_text(item);

        return;
      }
    }

    // The last item overflowed and text follows. The spaces this one starts with may trail.
    if self.state == LineBreakState::Continue && !self.can_fit_on_line() {
      if self.auto_wrap && is_breakable_space(char_at(text, self.current.text_offset)) {
        self.handle_trailing_spaces(item, shape_result);

        if self.state != LineBreakState::Done {
          self.state = LineBreakState::Continue;

          return;
        }
      }

      self.handle_overflow();

      return;
    }

    self.hyphen_index = None;
    self.add_item(item).should_create_line_box = true;

    if self.auto_wrap {
      if self.mode != LineBreakerMode::MinContent || !self.add_widest_word(item, shape_result) {
        self.add_wrapped_text(item, shape_result);
      }

      return;
    }

    // Without wrapping, the item joins the line whole, or from where `<wbr>` broke it.
    let index = self.line.results.len() - 1;
    let result = &mut self.line.results[index];

    set_shape(
      result,
      ShapeResultView::create_from_result_range(
        shape_result,
        result.start_offset() as u32,
        result.end_offset() as u32,
      ),
    );
    self.position += result.inline_size;
    self.trailing_whitespace = WhitespaceState::Unknown;
    self.move_to_next_of(item);
  }

  /// Breaks the last result, of a text that wraps, where it fits the line.
  fn add_wrapped_text(&mut self, item: &'a InlineItem<'c>, shape_result: &Rc<ShapeResult>) {
    let index = self.line.results.len() - 1;
    let available_width = self.available_width_to_fit() - self.position;
    let break_result = self.break_text(index, shape_result, available_width, available_width);
    let result = &self.line.results[index];
    let is_whole = result.end_offset() == item.end_offset();

    self.position += result.inline_size;
    self.current = result.end();

    if is_whole {
      self.current.item_index += 1;
    }

    match break_result {
      // A break inside the item leaves only trailable spaces after it.
      BreakResult::Success | BreakResult::BreakAt if !is_whole => {
        self.handle_trailing_spaces(item, shape_result);
      }
      // A trailable item may follow, or one that prevents breaking before it.
      BreakResult::Success => {}
      BreakResult::BreakAt => self.state = LineBreakState::Trailing,
      // `overflow-wrap` breaks this overflowing text.
      BreakResult::Overflow if result.shape_result.is_none() => self.handle_overflow(),
      // Hanging trailing spaces may resolve the overflow.
      BreakResult::Overflow if result.has_only_pre_wrap_trailing_spaces => {
        let is_preserved = item.style().is_some_and(|style| {
          style
            .inherited_data
            .white_space_collapse
            .should_preserve_white_spaces()
        });
        let ends_with_space = is_breakable_space(char_before(self.text(), result.end_offset()));

        self.state = LineBreakState::Trailing;

        if is_preserved && ends_with_space {
          self.rewind(index);
        }
      }
      // Seeking the first break opportunity.
      BreakResult::Overflow if self.state == LineBreakState::Overflow => {
        if result.can_break_after {
          self.state = LineBreakState::Trailing;
        }
      }
      // After trailable spaces alone, the next item may be trailable too.
      BreakResult::Overflow => {
        if !self.text()[result.text_offset.clone()]
          .chars()
          .all(is_breakable_space)
        {
          self.handle_overflow();
        }
      }
    }
  }

  /// Runs `cut` with what cuts lines from `item`'s shape.
  fn with_shaping_breaker<R>(
    &self,
    item: &InlineItem<'c>,
    shape_result: &Rc<ShapeResult>,
    cut: impl FnOnce(&ShapingLineBreaker<'_>) -> R,
  ) -> R {
    let line_start = self.line.start_offset();

    cut(&ShapingLineBreaker {
      result: shape_result,
      break_iterator: &self.break_iterator,
      shape: &|start, end| shape_text(self.items_data, item, start, end),
      wrapped_line_start: (line_start != 0 && !self.previous_line_had_forced_break)
        .then_some(line_start),
      // Kerning between the last character and trailing spaces shows only where the end does.
      reshape_end_at_space: self.line.needs_accurate_end_position() || paints_end(item),
      // Under `break-word` an overflowing item breaks the line again.
      no_result_if_overflow: self.break_anywhere_if_overflow && !self.override_break_anywhere,
    })
  }

  /// Blink's `BreakText`: cuts the result at `index` where it fits `available_width`, or with a
  /// hyphen `available_width_with_hyphens`.
  pub(super) fn break_text(
    &mut self,
    index: usize,
    shape_result: &Rc<ShapeResult>,
    mut available_width: LayoutUnit,
    available_width_with_hyphens: LayoutUnit,
  ) -> BreakResult {
    debug_assert!(self.hyphen_index.is_none());

    if self.break_at.is_some() {
      return self.break_text_at(index, shape_result);
    }

    let item = self.line.results[index].item;
    let start = self.line.results[index].start_offset();
    let line = loop {
      let Some(line) = self.with_shaping_breaker(item, shape_result, |breaker| {
        breaker.shape_line(start, available_width.clamp_negative_to_zero())
      }) else {
        // Wide enough to overflow, as this line breaks again.
        let result = &mut self.line.results[index];

        result.inline_size = available_width_with_hyphens + LayoutUnit::from_int(1);
        result.text_offset.end = item.end_offset();
        result.shape_result = None;

        return BreakResult::Overflow;
      };

      // Moving forward keeps the line breaker from adding results forever.
      assert!(line.end > start);

      if char_before(self.text(), line.end) != SOFT_HYPHEN {
        break line;
      }

      self.add_hyphen(index);

      let hyphen_inline_size = self.hyphen_inline_size();
      let inline_size = line.view.snapped_width().clamp_negative_to_zero();
      let space_for_hyphen = available_width_with_hyphens - inline_size;

      if line.is_overflow
        || inline_size > available_width
        || space_for_hyphen < LayoutUnit::ZERO
        || hyphen_inline_size <= space_for_hyphen
      {
        break line;
      }

      // A hyphen that overflows leaves less width for the text.
      available_width -= hyphen_inline_size;
      self.hyphen_index = None;
    };
    let ShapedLine {
      view,
      end,
      has_trailing_spaces,
      is_overflow,
    } = line;
    let is_whole = end == item.end_offset();
    let can_break_after = !is_whole || self.can_break_after(item);

    self.trailing_whitespace =
      if is_whole || self.break_iterator.break_type() == LineBreakType::BreakCharacter {
        WhitespaceState::Unknown
      } else {
        WhitespaceState::None
      };

    let result = &mut self.line.results[index];

    set_shape(result, view);
    result.text_offset.end = end;
    result.has_only_pre_wrap_trailing_spaces = has_trailing_spaces;
    result.has_only_bidi_trailing_spaces = has_trailing_spaces;
    result.can_break_after = can_break_after;
    // An overflowing result breaks no further.
    result.may_break_inside = !is_overflow;

    let inline_size = result.inline_size + self.hyphen_inline_size();

    if inline_size <= available_width_with_hyphens {
      BreakResult::Success
    } else {
      BreakResult::Overflow
    }
  }

  /// Blink's `AddHyphen`: the line would end with a hyphen after the result at `index`.
  fn add_hyphen(&mut self, index: usize) {
    let result = &mut self.line.results[index];

    if result.hyphen.is_none() {
      result.hyphen = result
        .item
        .layout_object
        .map(|object| HyphenResult::new(&object.node().context));
    }

    self.hyphen_index = Some(index);
  }

  /// Blink's `BreakTextAt`: cuts the result at `index` at the line's given break.
  fn break_text_at(&mut self, index: usize, shape_result: &Rc<ShapeResult>) -> BreakResult {
    let Some(break_at) = self.break_at else {
      return BreakResult::Success;
    };
    let should_break = self.current.item_index >= break_at.end.item_index;
    let result = &mut self.line.results[index];

    if should_break {
      result.text_offset.end = break_at.end.text_offset;
    }

    result.can_break_after = true;
    self.trailing_whitespace = WhitespaceState::None;

    if result.length() > 0 {
      let item = result.item;
      let range = result.text_offset.clone();
      let view = self.with_shaping_breaker(item, shape_result, |breaker| {
        breaker.shape_line_at(range.start, range.end)
      });

      set_shape(&mut self.line.results[index], view);

      if break_at.is_hyphenated {
        self.add_hyphen(index);
      }
    }

    if should_break {
      BreakResult::BreakAt
    } else {
      BreakResult::Success
    }
  }

  /// Blink's `BreakTextAtPreviousBreakOpportunity`: false without an earlier opportunity.
  pub(super) fn break_text_before_end(&mut self, index: usize) -> bool {
    let result = &self.line.results[index];
    let (start, end) = (result.start_offset(), result.end_offset());
    let previous = end - char_before(self.text(), end).len_utf8();
    let break_offset = self
      .break_iterator
      .previous_break_opportunity(previous, start);
    let Some(shape_result) = result
      .item
      .shape_result
      .as_ref()
      .filter(|_| break_offset > start)
    else {
      return false;
    };
    let view =
      ShapeResultView::create_from_result_range(shape_result, start as u32, break_offset as u32);
    let result = &mut self.line.results[index];

    set_shape(result, view);
    result.text_offset.end = break_offset;
    result.can_break_after = true;
    true
  }

  /// Blink's `CanBreakAfter`: whether a break may follow the text of `item`, which wraps. One always
  /// may before an atomic inline.
  fn can_break_after(&self, item: &InlineItem<'c>) -> bool {
    let end = item.end_offset();

    self.break_iterator.is_breakable(end)
      || (item.item_type == InlineItemType::Text
        && char_at(self.text(), end) == OBJECT_REPLACEMENT_CHARACTER
        && self.items()[item.index + 1..]
          .iter()
          .find(|next| next.item_type == InlineItemType::AtomicInline || next.end_offset() > end)
          .is_some_and(|next| next.item_type == InlineItemType::AtomicInline))
  }

  /// Blink's `HandleTextForFastMinContent`: makes the last result as wide as the widest word of
  /// `item`. Returns false where the item needs breaking.
  fn add_widest_word(&mut self, item: &'a InlineItem<'c>, shape_result: &Rc<ShapeResult>) -> bool {
    let indent = self.line.text_indent;

    // A word at a negative position may not wrap at the first opportunity.
    if indent < LayoutUnit::ZERO || (indent == LayoutUnit::ZERO && self.position < indent) {
      return false;
    }

    let text = self.text();
    let item_end = item.end_offset();
    let first = self.current.text_offset;
    // An indent, or the items before, make this break at the first opportunity.
    let end = if indent != LayoutUnit::ZERO || self.position != LayoutUnit::ZERO {
      first + char_at(text, first).len_utf8()
    } else {
      item_end
    };
    let white_space = item
      .style()
      .map(|style| style.inherited_data.white_space_collapse)
      .unwrap_or_default();
    let limit = (item_end + 1).min(text.len());
    let mut widest = LayoutUnit::ZERO;
    let mut hyphen_inline_size = None;
    let mut start = first;
    let mut next_break = first;
    let mut word_end = first;
    let mut can_break_after = false;

    while start < end {
      next_break = self
        .break_iterator
        .next_break_opportunity(start + char_at(text, start).len_utf8(), limit);

      if next_break <= item_end {
        can_break_after = true;
      } else if start == first || char_at(text, item_end) == LINE_FEED {
        // The line's only word joins the items after it. A forced break ends the line here.
        next_break = item_end;
        can_break_after = false;
      } else {
        // The last word joins the items after it.
        next_break = start;

        break;
      }

      word_end = if white_space.should_break_spaces() {
        next_break
      } else {
        start
          + text[start..next_break]
            .trim_end_matches(is_breakable_space)
            .len()
      };

      if word_end > start {
        let is_whole = shape_result.is_ltr()
          && shape_result.is_start_safe_to_break()
          && start == item.start_offset()
          && word_end == item_end;
        let mut width = if is_whole {
          shape_result.snapped_width()
        } else {
          shape_result.ensure_position_data();
          shape_result.cached_width(start as u32, word_end as u32)
        };

        if can_break_after
          && char_before(text, word_end) == SOFT_HYPHEN
          && let Some(object) = item.layout_object
        {
          width += *hyphen_inline_size
            .get_or_insert_with(|| HyphenResult::new(&object.node().context).inline_size());
        }

        widest = widest.max(width);
      }

      start = next_break;
    }

    let has_trailing_spaces = word_end != next_break;
    let collapses = white_space.should_collapse_white_spaces();

    if let Some(result) = self.line.results.last_mut() {
      result.text_offset.end = if collapses { word_end } else { next_break };
      result.inline_size = widest;
      result.can_break_after = can_break_after;
    }

    self.trailing_whitespace = match (has_trailing_spaces, collapses) {
      (false, _) => WhitespaceState::None,
      (true, true) => WhitespaceState::Collapsed,
      (true, false) => WhitespaceState::Preserved,
    };
    self.position += widest;
    self.state = if can_break_after {
      LineBreakState::Trailing
    } else {
      LineBreakState::Overflow
    };

    if next_break >= item_end {
      self.move_to_next_of(item);
    } else {
      // Moving forward keeps the loop finite.
      assert!(next_break > self.current.text_offset);

      self.current.text_offset = next_break;
    }

    true
  }

  /// Blink's `TruncateLineEndResult`: `view` from `result`'s start to `end`, shaped again there
  /// where it is not safe to break.
  fn cut_line_end(
    &self,
    result: &InlineItemResult<'a, 'c>,
    view: &ShapeResultView,
    end: usize,
  ) -> Rc<ShapeResultView> {
    let start = result.start_offset();
    let last_safe = if self.line.needs_accurate_end_position() || paints_end(result.item) {
      view.previous_safe_to_break_offset(end as u32) as usize
    } else {
      end
    };

    if last_safe == end || last_safe <= start {
      return Rc::new(view.slice(start as u32, end as u32));
    }

    Rc::new(
      view
        .slice(start as u32, last_safe as u32)
        .join(ShapeResultView::create_from_result(&shape_text(
          self.items_data,
          result.item,
          last_safe,
          end,
        ))),
    )
  }

  /// Blink's `HandleTrailingSpaces`: takes the spaces `item` goes on with, which trail the line.
  pub(super) fn handle_trailing_spaces(
    &mut self,
    item: &'a InlineItem<'c>,
    shape_result: &Rc<ShapeResult>,
  ) {
    let text = self.text();
    let start = self.current.text_offset;
    let Some(white_space) = item
      .style()
      .filter(|_| self.auto_wrap)
      .map(|style| style.inherited_data.white_space_collapse)
    else {
      self.state = LineBreakState::Done;

      return;
    };
    let current_char = char_at(text, start);

    if white_space.should_collapse_white_spaces() && !is_other_space_separator(current_char) {
      if current_char != ' ' {
        if is_breakable_space(char_before(text, start)) {
          self.trailing_whitespace = WhitespaceState::Collapsible;
        }

        self.state = LineBreakState::Done;

        return;
      }

      // One collapsible space stands for all of them. After preserved spaces, they stay preserved.
      self.current.text_offset += 1;

      if self.trailing_whitespace != WhitespaceState::Preserved {
        self.trailing_whitespace = WhitespaceState::Collapsed;
      }

      // Breakable after the last item, even if it was `nowrap`.
      if let Some(last) = self.line.results.last_mut() {
        last.can_break_after = true;
      }
    } else if !white_space.should_break_spaces() {
      let rest = &text[start..item.end_offset()];
      let end = item.end_offset() - rest.trim_start_matches(is_space_or_separator).len();

      if end == start {
        if is_space_or_separator(char_before(text, end)) {
          self.trailing_whitespace = WhitespaceState::Preserved;
        }

        self.state = LineBreakState::Done;

        return;
      }

      let hangs = self.mode == LineBreakerMode::MinContent;
      let can_break_after = end < text.len() && !is_space_or_separator(char_at(text, end));
      let result = self.add_item_to(item, end);

      result.should_create_line_box = true;
      result.has_only_pre_wrap_trailing_spaces = true;
      result.has_only_bidi_trailing_spaces = true;
      result.can_break_after = can_break_after;

      let index = self.line.results.len() - 1;
      let whole = ShapeResultView::create_from_result(shape_result);
      let view = if start == item.start_offset() && end == item.end_offset() {
        Rc::new(whole)
      } else {
        self.cut_line_end(&self.line.results[index], &whole, end)
      };
      let result = &mut self.line.results[index];

      if !hangs {
        result.inline_size = view.snapped_width();
        self.position += result.inline_size;
      }

      result.shape_result = Some(view);
      self.current.text_offset = end;
      self.trailing_whitespace = WhitespaceState::Preserved;
    }

    // Characters other than spaces follow, so the line is done.
    if self.current.text_offset < item.end_offset() {
      self.state = LineBreakState::Done;

      return;
    }

    // At the end of the item, which needs a result even when empty.
    if self
      .line
      .results
      .last()
      .is_none_or(|result| result.item.index != item.index)
    {
      self.handle_empty_text(item);
    } else {
      self.current.item_index += 1;
    }

    self.state = LineBreakState::Trailing;
  }

  /// Blink's `ComputeTrailingCollapsibleSpace`: the result a trailing collapsible space ends, and
  /// its shape without the space, or none when nothing else is left.
  fn trailing_collapsible_space(&mut self) -> Option<(usize, Option<Rc<ShapeResultView>>)> {
    if !matches!(
      self.trailing_whitespace,
      WhitespaceState::Unknown | WhitespaceState::Collapsible
    ) {
      return None;
    }

    self.trailing_whitespace = WhitespaceState::None;

    let (index, result) = self.line.results.iter().enumerate().rfind(|(_, result)| {
      result.item.end_collapse_type != CollapseType::OpaqueToCollapsing
        && !result.is_empty_text()
        && result.item.text_type != TextItemType::ForcedLineBreak
    })?;

    match result.item.item_type {
      InlineItemType::Text => {}
      InlineItemType::Control => {
        self.trailing_whitespace = WhitespaceState::Preserved;

        return None;
      }
      _ => return None,
    }

    let end = result.end_offset();
    let last = char_before(self.text(), end);
    let is_preserved = result.item.style().is_some_and(|style| {
      style
        .inherited_data
        .white_space_collapse
        .should_preserve_white_spaces()
    });

    if is_other_space_separator(last) || (is_breakable_space(last) && is_preserved) {
      self.trailing_whitespace = WhitespaceState::Preserved;

      return None;
    }

    // An overflow under `break-word` has no shape.
    let view = result
      .shape_result
      .as_ref()
      .filter(|_| is_breakable_space(last))?;
    let rest = (end - 1 > result.start_offset()).then(|| self.cut_line_end(result, view, end - 1));

    self.trailing_whitespace = WhitespaceState::Collapsible;
    Some((index, rest))
  }

  /// Blink's `TrailingCollapsibleSpaceWidth`: how much narrower the line is without the space.
  pub(super) fn trailing_collapsible_space_width(&mut self) -> LayoutUnit {
    self
      .trailing_collapsible_space()
      .map_or(LayoutUnit::ZERO, |(index, rest)| {
        self.line.results[index].inline_size
          - rest.map_or(LayoutUnit::ZERO, |rest| rest.snapped_width())
      })
  }

  /// Blink's `RemoveTrailingCollapsibleSpace`.
  /// <https://drafts.csswg.org/css-text-3/#white-space-phase-2>
  pub(super) fn remove_trailing_collapsible_space(&mut self) {
    // Wrap before trailing open tags, unless the line ends with a forced break.
    if !self.is_forced_break {
      self.rewind_trailing_open_tags();
    }

    let Some((index, rest)) = self.trailing_collapsible_space() else {
      return;
    };
    let was_saturated = self.position == LayoutUnit::MAX;
    let result = &mut self.line.results[index];
    let inline_size = rest
      .as_ref()
      .map_or(LayoutUnit::ZERO, |rest| rest.snapped_width());

    // Empty text keeps its result, as `handle_empty_text` says.
    result.text_offset.end = if rest.is_some() {
      result.text_offset.end - 1
    } else {
      result.text_offset.start
    };
    self.position = self.position - result.inline_size + inline_size;
    result.inline_size = inline_size;
    result.shape_result = rest;

    if was_saturated {
      self.position = self.line.compute_width();
    }

    self.trailing_whitespace = WhitespaceState::Collapsed;
  }

  /// Blink's `SplitTrailingBidiPreservedSpace`: per UAX #9 rule L1, spaces at a line's end take the
  /// paragraph's level, so they split into results of their own, marked as only trailing spaces.
  pub(super) fn split_trailing_bidi_preserved_space(&mut self) {
    if matches!(
      self.trailing_whitespace,
      WhitespaceState::Leading | WhitespaceState::None
    ) || !self.items_data.is_bidi_enabled
      || self.mode == LineBreakerMode::MinContent
    {
      return;
    }

    let text = self.text();
    let base_level = self.line.base_direction.bidi_level();

    for index in (0..self.line.results.len()).rev() {
      let result = &mut self.line.results[index];
      let item = result.item;

      if result.has_only_bidi_trailing_spaces
        || item.end_collapse_type == CollapseType::OpaqueToCollapsing
        || item.text_type == TextItemType::ForcedLineBreak
      {
        continue;
      }

      if !matches!(
        item.item_type,
        InlineItemType::Text | InlineItemType::Control
      ) {
        return;
      }

      let content = &text[result.text_offset.clone()];
      let space_start =
        result.start_offset() + content.trim_end_matches(is_bidi_trailing_space).len();

      if space_start == result.start_offset() {
        result.has_only_bidi_trailing_spaces = true;

        continue;
      }

      // Another level of the paragraph's direction needs the split too.
      if space_start < result.end_offset()
        && item.bidi_level() != base_level
        && let Some(view) = result.shape_result.take()
      {
        let mut spaces = result.clone();

        spaces.text_offset.start = space_start;
        spaces.has_only_bidi_trailing_spaces = true;
        spaces.can_break_after = false;
        spaces.shape_result = Some(Rc::new(view.slice(space_start as u32, view.end_index())));

        let content = view.slice(view.start_index(), space_start as u32);

        result.text_offset.end = space_start;
        result.inline_size = content.snapped_width();
        result.shape_result = Some(Rc::new(content));
        spaces.inline_size -= result.inline_size;
        self.line.results.insert(index + 1, spaces);
      }

      return;
    }
  }
}
