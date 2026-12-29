//! Blink's [`ParagraphLineBreaker`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/inline/paragraph_line_breaker.cc),
//! the bisection `text-wrap: balance` falls back to.

use super::{
  inline_item_text_index::InlineItemTextIndex,
  inline_node::InlineNode,
  inline_node_data::InlineNodeData,
  line_breaker::{AtomicInlineLayout, LineBreaker, LineBreakerMode},
  score_line_breaker::MAX_LINES_FOR_BALANCE,
};
use crate::{
  layout::{
    constraint_space::ConstraintSpace, exclusions::layout_opportunity::LineLayoutOpportunity,
  },
  layout_unit::LayoutUnit,
};

/// Blink's `LineBreakResults`: a paragraph's lines at one available width.
struct LineBreakResults {
  num_lines: usize,
  width_sum: LayoutUnit,
  /// Where the line after them starts, none at the paragraph's end.
  next_start: Option<InlineItemTextIndex>,
}

/// Blink's `EstimateNumLines`: lines of space-wide characters, zero when it cannot tell, and the
/// most there can be when no character fits.
fn estimate_num_lines(text_content: &str, space_width: f32, available_width: LayoutUnit) -> usize {
  if space_width <= 0.0 {
    return 0;
  }

  let num_line_chars = (available_width.to_float() / space_width) as usize;

  if num_line_chars == 0 {
    return usize::MAX;
  }

  // Blink counts UTF-16 code units.
  text_content.encode_utf16().count().div_ceil(num_line_chars)
}

impl<'c> InlineNode<'c> {
  /// Blink's `BreakLines`: the lines at `available_width`, up to `max_lines`. None when the
  /// paragraph cannot bisect.
  fn break_lines(
    self,
    items_data: &InlineNodeData<'c>,
    space: &ConstraintSpace,
    atomic_inline: &mut dyn AtomicInlineLayout<'c>,
    available_width: LayoutUnit,
    max_lines: usize,
  ) -> Option<LineBreakResults> {
    let mut lines = LineBreakResults {
      num_lines: 0,
      width_sum: LayoutUnit::ZERO,
      next_start: None,
    };
    let mut line_breaker = LineBreaker::new(
      self,
      items_data,
      LineBreakerMode::Content,
      space,
      LineLayoutOpportunity::new(available_width),
      None,
      atomic_inline,
    );

    loop {
      // Each line sees the opportunity as it was before the floats of the last one.
      line_breaker.line_opportunity = LineLayoutOpportunity::new(available_width);

      let line = line_breaker.next_line();

      if line_breaker.disable_bisect_line_break {
        return None;
      }

      lines.num_lines += 1;
      lines.width_sum += line.width();
      lines.next_start = line.break_token.map(|break_token| break_token.start);

      if lines.next_start.is_none() || lines.num_lines == max_lines {
        return Some(lines);
      }
    }
  }

  /// Blink's `AttemptParagraphBalancing`: the available width that balances the paragraph's
  /// lines, or none when it needs no balancing or cannot have it.
  pub(crate) fn attempt_paragraph_balancing(
    self,
    items_data: &InlineNodeData<'c>,
    space: &ConstraintSpace,
    line_opportunity: &LineLayoutOpportunity,
    atomic_inline: &mut dyn AtomicInlineLayout<'c>,
  ) -> Option<LayoutUnit> {
    if items_data.is_bisect_line_break_disabled {
      return None;
    }

    let available_width = line_opportunity.available_inline_size();
    let lines_until_clamp = space
      .line_clamp_data
      .lines_until_clamp(false)
      .and_then(|lines| usize::try_from(lines).ok())
      .filter(|&lines| lines > 0 && lines <= MAX_LINES_FOR_BALANCE);

    if lines_until_clamp.is_none() {
      // An estimate, so it may be twice the most lines.
      let space_width = self
        .block
        .context
        .inline_font()
        .primary_font()
        .map_or(0.0, |font_data| font_data.space_width());

      if estimate_num_lines(&items_data.text_content, space_width, available_width)
        > MAX_LINES_FOR_BALANCE * 2
      {
        return None;
      }
    }

    let mut break_lines =
      |width, max_lines| self.break_lines(items_data, space, &mut *atomic_inline, width, max_lines);
    let normal = break_lines(
      available_width,
      lines_until_clamp.unwrap_or(MAX_LINES_FOR_BALANCE),
    )?;

    // The lines past a clamp do not count.
    if normal.num_lines <= 1 || (lines_until_clamp.is_none() && normal.next_start.is_some()) {
      return None;
    }

    // Bisecting below a CSS pixel is worthless.
    let epsilon = LayoutUnit::from_float_ceil(1.0);
    // From the average line width, less a fifth for edge cases.
    let average = normal.width_sum / normal.num_lines as i32;
    let mut lower = LayoutUnit::from_float_round(average.to_float() * 0.8);
    let mut upper = available_width;

    // Blink's `BisectAvailableWidth`: the narrowest width that keeps the number of lines.
    while lower + epsilon < upper {
      let middle = (upper + lower) / 2;
      let fits = break_lines(middle, normal.num_lines).is_some_and(|lines| {
        match (lines.next_start, normal.next_start) {
          (None, _) => true,
          (Some(start), Some(stop_at)) => start.is_at_least(stop_at),
          (Some(_), None) => false,
        }
      });

      if fits {
        upper = middle;
      } else {
        lower = middle;
      }
    }

    Some(upper)
  }
}
