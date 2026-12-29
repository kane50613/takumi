//! Blink's [`ScoreLineBreaker`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/inline/score_line_breaker.cc)
//! and [`ScoreLineBreakContext`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/inline/score_line_break_context.h),
//! for `text-wrap: pretty` and `balance`, without hyphenation dictionaries, `line-clamp`, or
//! reusing the lines it breaks; layout breaks them again at the points it finds.

use super::{
  inline_break_token::{BreakTokenStyle, LineBreakPoint},
  inline_item::InlineItemType,
  inline_item_result::{HyphenResult, InlineItemResult},
  inline_item_text_index::InlineItemTextIndex,
  line_breaker::{LineBreaker, is_breakable_space, shape_text},
  line_info::LineInfo,
  line_widths::LineWidths,
};
use crate::{
  context::ResolvedStyle,
  layout::exclusions::layout_opportunity::LineLayoutOpportunity,
  layout_unit::LayoutUnit,
  style::TextAlign,
  text::character::{SOFT_HYPHEN, char_before},
};

/// Blink's `kMaxLinesForBalance`.
pub(crate) const MAX_LINES_FOR_BALANCE: usize = 6;
/// Blink's `kMaxLinesForOptimal`.
const MAX_LINES_FOR_OPTIMAL: usize = 4;

const SCORE_INFINITY: f32 = f32::MAX;
const SCORE_OVERFULL: f32 = 1e12;
const LAST_LINE_PENALTY_MULTIPLIER: f32 = 4.0;

/// Blink's `ScoreLineBreakContext`: the break points a paragraph's lines take, one per line.
#[derive(Debug, Clone, Default)]
pub(crate) struct ScoreLineBreakContext {
  pub(crate) line_break_points: Vec<LineBreakPoint>,
  line_break_points_index: usize,
  is_suspended: bool,
}

impl ScoreLineBreakContext {
  /// Blink's `CurrentLineBreakPoint`.
  pub(crate) fn current_line_break_point(&self) -> Option<&LineBreakPoint> {
    self.line_break_points.get(self.line_break_points_index)
  }

  /// Blink's `IsActive`: no break points yet, and not waiting for the paragraph's end.
  pub(crate) fn is_active(&self) -> bool {
    self.line_break_points.is_empty() && !self.is_suspended
  }

  /// Blink's `DidCreateLine`.
  pub(crate) fn did_create_line(&mut self, is_end_paragraph: bool) {
    if self.is_suspended && is_end_paragraph {
      self.is_suspended = false;
    }

    if self.line_break_points.is_empty() {
      return;
    }

    self.line_break_points_index += 1;

    if self.line_break_points_index >= self.line_break_points.len() {
      self.line_break_points.clear();
      self.line_break_points_index = 0;
    }
  }
}

/// Blink's `LineBreakScore`.
#[derive(Debug, Clone, Copy)]
struct LineBreakScore {
  /// The best score found for this break.
  score: f32,
  /// The break before it.
  prev_index: usize,
  /// The line it ends.
  line_index: usize,
}

/// Blink's `LineBreakCandidate`: a break opportunity, with the line's end position if it breaks
/// there and if it does not.
#[derive(Debug, Clone, Copy)]
struct LineBreakCandidate {
  point: LineBreakPoint,
  pos_no_break: f32,
  pos_if_break: f32,
  penalty: f32,
}

/// Blink's `LineBreakCandidateContext`: the break candidates of a paragraph, from its lines.
struct LineBreakCandidates {
  list: Vec<LineBreakCandidate>,
  position: f32,
  /// Whether the last candidate is no break, so that the next one takes its place.
  is_mid_word: bool,
  /// Where the last item ended.
  last_end_offset: Option<usize>,
  hyphen_penalty: f32,
}

impl LineBreakCandidates {
  /// The candidates of `lines`, after one at their start. None for an item of negative size, which
  /// breaks the order of their positions.
  fn new<'a, 'c>(
    lines: &mut [LineInfo<'a, 'c>],
    line_breaker: &mut LineBreaker<'a, '_, 'c>,
    hyphen_penalty: f32,
  ) -> Option<Self> {
    let start = lines.first()?.results.first()?.start();
    let mut candidates = Self {
      list: Vec::new(),
      position: 0.0,
      is_mid_word: false,
      last_end_offset: None,
      hyphen_penalty,
    };

    candidates.append(true, start, start, (0.0, 0.0), None);

    for line in lines {
      candidates.append_line(line, line_breaker)?;
    }

    Some(candidates)
  }

  /// Blink's `Append`: a candidate at `positions`, without and with a break. `hyphen_penalty` is
  /// what it costs when it ends in a hyphen.
  fn append(
    &mut self,
    can_break: bool,
    offset: InlineItemTextIndex,
    end: InlineItemTextIndex,
    (pos_no_break, pos_if_break): (f32, f32),
    hyphen_penalty: Option<f32>,
  ) {
    if self.is_mid_word {
      self.list.pop();
    }

    self.list.push(LineBreakCandidate {
      point: LineBreakPoint {
        offset,
        end,
        is_hyphenated: hyphen_penalty.is_some(),
      },
      pos_no_break,
      pos_if_break,
      penalty: hyphen_penalty.unwrap_or(0.0),
    });
    self.position = pos_no_break;
    self.is_mid_word = !can_break;
  }

  /// Blink's `AppendTrailingSpaces`: trailing spaces move the last candidate's offset and its
  /// position without a break, not its position with one.
  fn append_trailing_spaces(
    &mut self,
    can_break: bool,
    offset: InlineItemTextIndex,
    position: f32,
  ) {
    if let Some(last) = self.list.last_mut() {
      last.point.offset = offset;
      last.pos_no_break = position;
    }

    self.position = position;
    self.is_mid_word = !can_break;
  }

  /// Blink's `AppendLine`.
  fn append_line<'a, 'c>(
    &mut self,
    line: &mut LineInfo<'a, 'c>,
    line_breaker: &mut LineBreaker<'a, '_, 'c>,
  ) -> Option<()> {
    // The line breaker leaves some lines' last `can_break_after` unset, as only cutting the line
    // back reads it.
    if let Some(last) = line
      .results
      .iter_mut()
      .rfind(|result| result.item.item_type != InlineItemType::OutOfFlowPositioned)
    {
      last.can_break_after = true;
    }

    let line_end = line.end_text_offset();

    for result in &line.results {
      if result.inline_size < LayoutUnit::ZERO {
        return None;
      }

      let end = result.end_offset();
      let end_position =
        (LayoutUnit::from_float_ceil(self.position) + result.inline_size).to_float();

      match result.item.item_type {
        InlineItemType::Text => {
          self.append_text(result, line_end, line_breaker);

          continue;
        }
        InlineItemType::OutOfFlowPositioned => continue,
        InlineItemType::Control => {
          self.append_trailing_spaces(result.can_break_after, result.end(), end_position);
        }
        _ => {
          let offset = InlineItemTextIndex::new(result.item.index + 1, end);
          // Opaque items, such as tags, leave the position with a break, as trailing spaces do.
          let (end, pos_if_break) = match self.list.last() {
            Some(last) if result.item.length() == 0 => (last.point.end, last.pos_if_break),
            _ => (offset, end_position),
          };

          self.append(
            result.can_break_after,
            offset,
            end,
            (end_position, pos_if_break),
            None,
          );
        }
      }

      self.last_end_offset = Some(end);
    }

    Some(())
  }

  /// Blink's `AppendCandidates`: the breaks in the text of `result`, on a line that ends at
  /// `line_end`.
  fn append_text(
    &mut self,
    result: &InlineItemResult<'_, '_>,
    line_end: usize,
    line_breaker: &mut LineBreaker<'_, '_, '_>,
  ) {
    let item = result.item;
    let at = |offset| InlineItemTextIndex::new(item.index, offset);

    // Fully collapsed spaces have no break opportunities.
    if item.length() == 0 {
      self.append_trailing_spaces(
        result.can_break_after || !self.is_mid_word,
        at(item.end_offset()),
        self.position,
      );
      self.last_end_offset = Some(item.end_offset());

      return;
    }

    let Some(shape_result) = &item.shape_result else {
      return;
    };
    let text = line_breaker.text();
    // Up to the item's end or the line's, whichever is first, for the trailing spaces the line
    // breaker removed.
    let end = result.end_offset().max(item.end_offset().min(line_end));
    // From where the last item ended, past spaces skipped or already handled.
    let mut start = self.last_end_offset.unwrap_or(result.start_offset());

    if start >= end {
      return;
    }

    shape_result.ensure_position_data();

    // The item's positions, counted from the paragraph's start.
    let sign = if shape_result.is_ltr() { 1.0 } else { -1.0 };
    let visual_position = |offset: usize| {
      sign
        * shape_result
          .cached_position_for_offset(offset as u32 - shape_result.start_index)
          .to_float()
    };
    let base = self.position - visual_position(start);
    let position = |offset: usize| base + visual_position(offset);
    let spaces = &text[start..end];
    let spaces = spaces.len() - spaces.trim_start_matches(is_breakable_space).len();

    if self.last_end_offset.is_some() && spaces != 0 {
      start += spaces;

      let is_all_spaces = start == end;

      self.append_trailing_spaces(
        if is_all_spaces {
          result.can_break_after
        } else {
          line_breaker.auto_wrap
        },
        at(start),
        position(start),
      );

      if is_all_spaces {
        self.last_end_offset = Some(end);

        return;
      }
    }

    self.last_end_offset = Some(end);
    line_breaker.set_style(BreakTokenStyle::Item(item.index));

    let mut hyphen_advance = None;

    while start < end {
      let limit = (end + 1).min(text.len());
      let mut next = if line_breaker.auto_wrap {
        line_breaker
          .break_iterator
          .next_break_opportunity(start + 1, limit)
      } else {
        end + 1
      };

      // A break allowed after the item wins over the next opportunity.
      if next > end && result.can_break_after {
        next = end;
      }

      // The next opportunity is past this item, so it stops mid-word at its end.
      if next > end {
        self.append(
          false,
          at(end),
          at(end),
          (position(end), position(end)),
          None,
        );

        return;
      }

      // Higher level protocols forbid the break, as in `<span>1 </span>2`.
      let can_break = next < end || result.can_break_after;
      let word = text[start..next].trim_end_matches(is_breakable_space);
      let word_end = start + word.len();
      let safe_end = if can_break {
        (shape_result.cached_previous_safe_to_break_offset(word_end as u32) as usize).max(start)
      } else {
        word_end
      };
      let mut end_position = position(safe_end);

      if safe_end != word_end {
        end_position += shape_text(line_breaker.items_data, item, safe_end, word_end).width();
      }

      let is_hyphenated = if word_end == result.end_offset() {
        result.is_hyphenated
      } else {
        can_break && !word.is_empty() && char_before(text, word_end) == SOFT_HYPHEN
      };

      if is_hyphenated {
        end_position += *hyphen_advance.get_or_insert_with(|| {
          let inline_size = result.hyphen.as_ref().map_or_else(
            || HyphenResult::new(line_breaker.current_context()).inline_size(),
            HyphenResult::inline_size,
          );

          sign * inline_size.to_float()
        });
      }

      self.append(
        can_break,
        at(next),
        at(word_end),
        (position(next), end_position),
        is_hyphenated.then_some(self.hyphen_penalty),
      );
      start = next;
    }
  }
}

/// What Blink's `ScoreLineBreaker` scores the break candidates by: penalties and scores, as Knuth's
/// TeX does, after Android's `LineBreak.Strategy.HighQuality`.
/// <https://cs.android.com/android/platform/superproject/+/master:frameworks/minikin/libs/minikin/OptimalLineBreaker.cpp>
#[derive(Debug, Clone, Copy)]
struct ScoreParameters {
  line_widths: LineWidths,
  is_balanced: bool,
  first_line_indent: LayoutUnit,
  hyphen_penalty: f32,
  line_penalty: f32,
  is_justified: bool,
}

/// Blink's `OptimalBreakPoints` and `BalanceBreakPoints`: breaks the paragraph greedily with
/// `line_breaker`, then, to balance it or when its last line is short, gives `context` the break
/// points with the best score.
pub(crate) fn find_break_points<'a, 'c>(
  line_breaker: &mut LineBreaker<'a, '_, 'c>,
  line_widths: LineWidths,
  is_balanced: bool,
  context: &mut ScoreLineBreakContext,
) {
  debug_assert!(context.is_active());

  let max_lines = if is_balanced {
    MAX_LINES_FOR_BALANCE
  } else {
    MAX_LINES_FOR_OPTIMAL
  };
  // The clamp ends the paragraph too.
  let lines_until_clamp = line_breaker
    .constraint_space
    .line_clamp_data
    .lines_until_clamp(false)
    .and_then(|lines| usize::try_from(lines).ok())
    .filter(|&lines| lines > 0);
  let mut lines = Vec::new();

  loop {
    line_breaker.line_opportunity = LineLayoutOpportunity::new(line_widths[lines.len()]);
    lines.push(line_breaker.next_line());

    let is_end = lines.last().is_some_and(LineInfo::is_end_paragraph)
      || lines_until_clamp == Some(lines.len());

    if line_breaker.disable_score_line_break || is_end {
      context.is_suspended = true;
    }

    if line_breaker.disable_score_line_break {
      return;
    }

    if is_end {
      break;
    }

    if lines.len() >= max_lines {
      return;
    }
  }

  // Now `lines` holds a paragraph, the block or a part of it a forced break ends.
  if lines.len() > 1 && (is_balanced || should_optimize(&lines, line_breaker)) {
    context.line_break_points =
      ScoreParameters::new(line_widths, is_balanced, line_breaker.block_context())
        .optimize(&mut lines, line_breaker)
        .unwrap_or_default();
  }
}

impl ScoreParameters {
  /// Blink's `SetupParameters`: Minikin's `computePenalties` heuristics. Justified text
  /// hyphenates more and has no line penalty.
  fn new(line_widths: LineWidths, is_balanced: bool, block: &ResolvedStyle) -> Self {
    let available_width = line_widths.default_width.clamp_negative_to_zero();
    let area = available_width.to_float() * block.sizing.font_size;
    let is_justified = block.style.inherited_data.text_align == TextAlign::Justify;

    Self {
      line_widths,
      is_balanced,
      first_line_indent: LayoutUnit::ZERO,
      hyphen_penalty: if is_justified { area / 2.0 } else { area * 2.0 },
      line_penalty: if is_justified { 0.0 } else { area * 4.0 },
      is_justified,
    }
  }

  /// Blink's `Optimize`: the break points with the best score, when there are enough candidates.
  fn optimize<'a, 'c>(
    mut self,
    lines: &mut [LineInfo<'a, 'c>],
    line_breaker: &mut LineBreaker<'a, '_, 'c>,
  ) -> Option<Vec<LineBreakPoint>> {
    // Sentinels at the front and the back leave fewer than three break opportunities nothing to
    // optimize.
    const MIN_CANDIDATES: usize = 3;
    // Typographic orphans cost more: the last opportunity, and the hyphenated ones before it.
    const ORPHANS_PENALTY: f32 = 10000.0;

    let mut candidates = LineBreakCandidates::new(lines, line_breaker, self.hyphen_penalty)?.list;

    if candidates.len() < MIN_CANDIDATES + 2 {
      return None;
    }

    for candidate in candidates.iter_mut().rev().skip(1) {
      candidate.penalty += ORPHANS_PENALTY;

      if !candidate.point.is_hyphenated {
        break;
      }
    }

    self.first_line_indent = lines[0].text_indent;

    // The best breaks, from the paragraph's end back.
    let scores = self.compute_scores(&candidates);
    let mut index = scores.len() - 1;
    let mut break_points = Vec::with_capacity(lines.len());

    while index > 0 {
      break_points.push(candidates[index].point);
      index = scores[index].prev_index;
    }

    break_points.reverse();

    // css-text-4 allows another number of lines for `pretty`, and for `balance` past five lines,
    // but layout takes the greedy number. <https://drafts.csswg.org/css-text-4/#text-wrap-style>
    (break_points.len() == lines.len()).then_some(break_points)
  }

  /// Blink's `AvailableWidth`.
  fn available_width(&self, line_index: usize) -> LayoutUnit {
    let mut available_width = self.line_widths[line_index];

    if line_index == 0 {
      available_width -= self.first_line_indent;
    }

    available_width.clamp_negative_to_zero()
  }

  /// Blink's `AvailableWidthToFit`, with the epsilon `LineBreaker` allows.
  fn available_width_to_fit(&self, line_index: usize) -> LayoutUnit {
    self.available_width(line_index).add_epsilon()
  }

  /// Blink's `ComputeScores`: each candidate's best score as a line's end, and the line start it
  /// takes.
  fn compute_scores(&self, candidates: &[LineBreakCandidate]) -> Vec<LineBreakScore> {
    debug_assert!(candidates.len() >= 2);

    let mut scores = Vec::with_capacity(candidates.len());
    let mut active = 0;

    scores.push(LineBreakScore {
      score: 0.0,
      prev_index: 0,
      line_index: 0,
    });

    for (end, end_candidate) in candidates.iter().enumerate().skip(1) {
      let is_end_last_candidate = end == candidates.len() - 1;
      let mut best = SCORE_INFINITY;
      let mut best_prev_index = 0;
      let scores_so_far: &[LineBreakScore] = &scores;
      let mut last_line_index = scores_so_far[active].line_index;
      let mut available_width = self.available_width_to_fit(last_line_index);
      let mut start_edge = end_candidate.pos_if_break - available_width.to_float();
      let mut best_hope = 0.0;

      for (start, start_score) in scores_so_far.iter().enumerate().take(end).skip(active) {
        let line_index = start_score.line_index;

        if line_index != last_line_index {
          last_line_index = line_index;

          let new_available_width = self.available_width_to_fit(line_index);

          if new_available_width != available_width {
            available_width = new_available_width;
            start_edge = end_candidate.pos_if_break - available_width.to_float();
            best_hope = 0.0;
          }
        }

        let start_score_value = start_score.score;

        if start_score_value + best_hope >= best {
          continue;
        }

        let delta = candidates[start].pos_no_break - start_edge;
        // `best_hope` assumes a non-negative `delta`'s width score grows with each later break.
        let mut width_score = 0.0;
        let mut additional_penalty = 0.0;

        if (is_end_last_candidate || !self.is_justified) && delta < 0.0 {
          width_score = SCORE_OVERFULL;
        } else if is_end_last_candidate && !self.is_balanced {
          // A hyphen on the last line costs more.
          additional_penalty = LAST_LINE_PENALTY_MULTIPLIER * candidates[start].penalty;
        } else if delta < 0.0 {
          width_score = SCORE_OVERFULL;
        } else {
          width_score = delta * delta;
        }

        if delta < 0.0 {
          active = start + 1;
        } else {
          best_hope = width_score;
        }

        let score = start_score_value + width_score + additional_penalty;

        if score <= best {
          best = score;
          best_prev_index = start;
        }
      }

      let line_index = scores[best_prev_index].line_index + 1;

      scores.push(LineBreakScore {
        score: best + end_candidate.penalty + self.line_penalty,
        prev_index: best_prev_index,
        line_index,
      });
    }

    scores
  }
}

/// Blink's `ShouldOptimize`: the score is worth its cost when the greedy last line is short and
/// one word, or when the two lines before it both end hyphenated.
fn should_optimize<'a, 'c>(
  line_info_list: &[LineInfo<'a, 'c>],
  line_breaker: &mut LineBreaker<'a, '_, 'c>,
) -> bool {
  const SHORT_LINE_DENOMINATOR: i32 = 3;
  const NUM_LAST_HYPHENATED_LINES: usize = 2;

  let Some(last_line) = line_info_list.last() else {
    return false;
  };

  if last_line.width() < last_line.available_width() / SHORT_LINE_DENOMINATOR
    && !can_break_inside(last_line, line_breaker)
  {
    return true;
  }

  let num_lines = line_info_list.len();

  num_lines > NUM_LAST_HYPHENATED_LINES
    && line_info_list[num_lines - 2].is_hyphenated()
    && line_info_list[num_lines - 3].is_hyphenated()
}

/// Blink's `CanBreakInside`: whether `line` has a break opportunity before its end.
fn can_break_inside(line: &LineInfo<'_, '_>, line_breaker: &mut LineBreaker<'_, '_, '_>) -> bool {
  let results = &line.results;

  if let Some(index) = results.iter().position(|result| result.can_break_after)
    && results[index + 1..]
      .iter()
      .any(|result| !result.item.is_floating_or_out_of_flow_positioned())
  {
    return true;
  }

  results.iter().any(|result| {
    if result.item.item_type != InlineItemType::Text || !result.may_break_inside {
      return false;
    }

    line_breaker.set_style(BreakTokenStyle::Item(result.item.index));
    line_breaker.auto_wrap
      && line_breaker
        .break_iterator
        .next_break_opportunity(result.start_offset() + 1, line_breaker.text().len())
        < result.end_offset()
  })
}
