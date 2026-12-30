//! What a block container adds to how a [`LayoutFrame`] breaks over pages: its margins, its lines,
//! and the breaks between its children.
//!
//! [`LayoutFrame`]: crate::layout::frame::LayoutFrame

use std::rc::Rc;

use crate::{
  geometry::NodeId,
  layout::{
    block::{child::ChildData, inline_content::InlineChild, layout::BlockLayoutAlgorithm},
    break_appeal::BreakAppeal,
    break_token::BreakToken,
    early_break::EarlyBreak,
    fragmentation_layout_input::ChildBreakToken,
    fragmentation_utils::{
      adjust_margins_for_fragmentation, attempt_soft_break, calculate_break_appeal_before,
      calculate_break_between_value, is_break_inside, is_forced_break_value, move_past_breakpoint,
    },
    inline::inline_layout_algorithm::LineBoxFragment,
    layout_result::{LayoutResult, LayoutStatus},
    logical_rect::LogicalBoxStrut,
    margin_strut::MarginStrut,
  },
  layout_unit::LayoutUnit,
  style::BreakBetween,
};

/// Where the box may break between its children.
#[derive(Default)]
pub(super) struct BreaksBetween {
  /// Blink's `has_break_opportunity_before_next_child_`.
  pub(super) has_opportunity: bool,
  /// Blink's `first_overflowing_line_`, zero for none.
  first_overflowing_line: usize,
  /// Blink's `fit_all_lines_`.
  fit_all_lines: bool,
}

impl<'r> BlockLayoutAlgorithm<'_, 'r> {
  /// The part of Blink's `Layout` that sets the margins up for a resumed fragment.
  pub(super) fn start_page(&mut self) {
    let Some(token) = self.frame.input.break_token.as_deref() else {
      return;
    };

    // Margins inside a box resumed after an unforced break adjoin the page boundary.
    if is_break_inside(Some(token)) && !token.is_forced_break {
      self.previous.margin_strut.discard_margins = true;
    }
    // Pushed past monolithic overflow on an earlier page, as if after a perfect breakpoint.
    self.breaks.has_opportunity = token.monolithic_overflow > LayoutUnit::ZERO;
  }

  /// Whether the breakpoint to honor is the one before `child`, or before the next line as `None`.
  pub(super) fn breaks_early_before(
    &mut self,
    child: Option<NodeId>,
  ) -> Result<bool, LayoutStatus> {
    let breaks = self.frame.breaks_early_before(child);

    if breaks {
      // The breakpoint may be where the block offset resolves.
      self.resolve_here()?;
      self.fill_page();
    }
    Ok(breaks)
  }

  /// A forced break between siblings cannot be cancelled by the next child's descendants. A break
  /// propagated from them is known only after layout.
  pub(super) fn forces_break_before(&mut self, child: Option<NodeId>, value: BreakBetween) -> bool {
    let forces = is_forced_break_value(self.frame.space, value);

    if forces {
      self
        .frame
        .builder
        .add_break_before_child(child, BreakAppeal::Perfect, true);
      self.fill_page();
    }
    forces
  }

  /// The forced break check of Blink's `HandleFloat` and `HandleOutOfFlowPositioned` for `child`.
  pub(super) fn forces_break_before_out_of_line(&mut self, child: NodeId) -> bool {
    let builder = &mut self.frame.builder;
    let forces = is_forced_break_value(
      self.frame.space,
      builder.joined_break_between_value(BreakBetween::Auto),
    );

    if forces {
      builder.add_break_before_float_or_out_of_flow(child);
    }
    forces
  }

  /// The fragmentation part of Blink's `ComputeChildData` for a child resumed at `token`: how far
  /// monolithic overflow pushes it down.
  pub(super) fn resume_margins(
    &self,
    token: &ChildBreakToken,
    margins: &mut LogicalBoxStrut,
    margin_strut: &mut MarginStrut,
  ) -> LayoutUnit {
    let Some(token) = token.as_deref() else {
      return LayoutUnit::ZERO;
    };

    adjust_margins_for_fragmentation(Some(token), false, margins);
    // Margins after a forced break stay, where a break otherwise discards them.
    if token.is_forced_break {
      *margin_strut = MarginStrut::default();
    }
    // Only the outermost container that recorded monolithic overflow steers clear of it.
    if self.monolithic_overflow() == LayoutUnit::ZERO {
      token.monolithic_overflow.max(LayoutUnit::ZERO)
    } else {
      LayoutUnit::ZERO
    }
  }

  /// The monolithic overflow an earlier page pushed into this fragment.
  pub(super) fn monolithic_overflow(&self) -> LayoutUnit {
    self
      .frame
      .input
      .break_token
      .as_deref()
      .map_or(LayoutUnit::ZERO, |token| token.monolithic_overflow)
  }

  /// What Blink's `FragmentBuilder::PropagateFromFragment` reads off a line.
  pub(super) fn add_line(&mut self, line: &LineBoxFragment<'_, 'r>, block_offset: LayoutUnit) {
    if !self.frame.space.has_block_fragmentation() {
      return;
    }
    if let Some((render_node, result)) = line.block_in_inline() {
      let node = self.frame.tree.atomic_inline_node(render_node);
      let style = self.frame.tree.layout_style(node);

      self
        .frame
        .builder
        .propagate_result(self.frame.space, style, result, block_offset);
    }
    // A line that resumes a block-in-inline in a parallel flow counts for neither `orphans` nor
    // `widows`, nor where the lines resume.
    if !line.is_line_for_parallel_flow {
      self
        .frame
        .builder
        .reserve_space_past_child(block_offset + line.block_size);
      self
        .frame
        .builder
        .add_line(line.break_token.clone(), line.is_empty_line_box);
    }
  }

  /// Where a resumed box's lines start, or `false` when they ended on an earlier page.
  pub(super) fn resume_lines(&self, inline_child: &mut InlineChild<'_, 'r>) -> bool {
    let Some(token) = self.frame.input.break_token.as_deref() else {
      return true;
    };

    if !self.frame.has_list_marker_to_place() {
      inline_child.list_marker = None;
    }
    inline_child.resumed_break_tokens = token
      .child_break_tokens
      .iter()
      .filter_map(|token| match token {
        BreakToken::Inline(token) => Some(token.clone()),
        BreakToken::Block(_) => None,
      })
      .collect();
    inline_child.break_token = inline_child.resumed_break_tokens.pop_front();
    inline_child.break_token.is_some() || !token.has_seen_all_children
  }

  /// The break tokens of the blocks-in-inline the last line resumes in parallel flows, which
  /// Blink's `HandleInflow` adds to the fragment from the inline child layout context.
  pub(super) fn add_parallel_flow_break_tokens(&mut self, inline_child: &mut InlineChild<'_, 'r>) {
    if self.frame.space.has_block_fragmentation() {
      for token in inline_child.context.parallel_flow_break_tokens.drain(..) {
        self.frame.builder.add_parallel_flow_break_token(token);
      }
    }
  }

  /// Blink's `ConsumeRemainingFragmentainerSpace`: the box fills the rest of the page after a
  /// break.
  fn fill_page(&mut self) {
    if let Some(space_left) = self.frame.fragmentainer_space_left() {
      self.previous.block_offset = self.previous.block_offset.max(space_left);
    }
  }

  /// Blink's `FragmentainerOffsetAtBfc` of the builder.
  pub(super) fn fragmentainer_offset_at_bfc(&self) -> LayoutUnit {
    self.frame.builder.fragmentainer_offset(true) - self.frame.space.expected_bfc_block_offset()
  }

  /// [`Self::breaks_before`] for a child in this formatting context at `bfc_block_offset`, `line`
  /// where it is one.
  pub(super) fn breaks_before_inflow(
    &mut self,
    data: &ChildData<'r>,
    result: &LayoutResult,
    line: Option<&LineBoxFragment<'_, 'r>>,
    bfc_block_offset: Option<LayoutUnit>,
  ) -> Result<bool, LayoutStatus> {
    let Some(bfc_block_offset) = bfc_block_offset else {
      return Ok(false);
    };

    // A line that resumes a block-in-inline in a parallel flow cannot break before.
    if self.bfc_block_offset.is_none() || line.is_some_and(|line| line.is_line_for_parallel_flow) {
      return Ok(false);
    }

    let line_offset = result.line_box_bfc_block_offset;
    let is_pushed_by_floats = !self.is_pushed_by_floats
      && (result.is_pushed_by_floats
        || line_offset.is_some_and(|line_offset| line_offset > bfc_block_offset));
    // A line holding a block-in-inline breaks as the block does.
    let result = line
      .and_then(LineBoxFragment::block_in_inline)
      .map_or(result, |(_, block_in_inline)| block_in_inline);

    self.breaks_before(
      data,
      result,
      line_offset.unwrap_or(bfc_block_offset),
      is_pushed_by_floats,
    )
  }

  /// Blink's `BreakBeforeChildIfNeeded`: whether the layout broke before the child of `data` laid
  /// out as `result` at `bfc_block_offset`.
  pub(super) fn breaks_before(
    &mut self,
    data: &ChildData<'r>,
    result: &LayoutResult,
    bfc_block_offset: LayoutUnit,
    is_separated_by_floats: bool,
  ) -> Result<bool, LayoutStatus> {
    let space = self.frame.space;

    if !space.has_block_fragmentation() {
      return Ok(false);
    }

    let style = data.node.map(|_| data.style);
    let child = data.node.zip(style);
    let has_separation = self.breaks.has_opportunity || is_separated_by_floats;

    if has_separation {
      let break_between = calculate_break_between_value(style, result, &self.frame.builder);

      if self.forces_break_before(data.node, break_between) {
        return Ok(true);
      }
    }

    let mut appeal =
      calculate_break_appeal_before(space, style, result, &self.frame.builder, has_separation);
    // Blink's clearance check in `MovePastBreakpoint`: a child that clears a float a page broke
    // before or inside goes to the next page too.
    let clears_broken_float = style.is_some_and(|style| {
      result.status == LayoutStatus::Success
        && result.break_info.is_first_for_node
        && self
          .exclusion_space
          .needs_clearance_past_fragmentainer(style.clear)
    });
    let fragmentainer_offset = self.fragmentainer_offset_at_bfc() + bfc_block_offset;

    if !clears_broken_float
      && move_past_breakpoint(
        space,
        &mut self.frame.builder,
        child,
        result,
        fragmentainer_offset,
        appeal,
        false,
      )
    {
      return Ok(false);
    }

    // A line honors `orphans` and `widows` where it can.
    let line_count = self.frame.builder.line_count;

    if child.is_none() && line_count != 0 {
      let (orphans, widows) = self.orphans_and_widows();
      // Widows before an earlier break are orphans after it.
      let minimum_line_count = if self.frame.input.break_token.is_some() {
        orphans.max(widows)
      } else {
        orphans
      };

      if self.breaks.first_overflowing_line == 0 {
        self.breaks.first_overflowing_line = line_count;
      }
      if line_count < minimum_line_count {
        appeal = appeal.min(BreakAppeal::ViolatingOrphansAndWidows);
      } else if line_count - self.breaks.first_overflowing_line + 1 < widows
        || result.size.block_size == LayoutUnit::ZERO
      {
        // Lay out on to find where to break so the next page gets its widows.
        return Ok(false);
      }
      self.breaks.fit_all_lines = true;
    }

    if !attempt_soft_break(space, &mut self.frame.builder, child, Some(result), appeal) {
      return Err(LayoutStatus::NeedsEarlierBreak);
    }
    self.fill_page();
    Ok(true)
  }

  fn orphans_and_widows(&self) -> (usize, usize) {
    let render_node = self.frame.tree.render_node(self.frame.node);
    let inherited = &render_node.context.style.misc_inherited1_data;

    (inherited.orphans.get(), inherited.widows.get())
  }

  /// The block container's part of Blink's `FinishFragmentation`.
  pub(super) fn end_page(&mut self) -> Result<(), LayoutStatus> {
    let space = self.frame.space;

    if !self.frame.involved_in_block_fragmentation() {
      return Ok(());
    }
    if space.is_table_cell {
      // Breaking before a cell's trailing decorations would disturb the row's stretching.
      self
        .frame
        .builder
        .should_prevent_break_before_block_end_decorations = true;
    }
    if space.has_block_fragmentation()
      && self.frame.input.early_break.is_none()
      && self.frame.tree.has_inline_children(self.frame.node)
    {
      self.find_break_between_lines()?;
    }
    // A float in this formatting context that broke takes its content past the page, as a child
    // breaking inside would.
    self.frame.builder.has_float_break =
      space.is_new_formatting_context && self.exclusion_space.has_fragmentainer_break();
    Ok(())
  }

  /// Goes back to the breakpoint that leaves enough widows where the lines went past the page, or
  /// else keeps the best one for a later sibling that does not fit, as Blink's
  /// `UpdateEarlyBreakBetweenLines` does.
  fn find_break_between_lines(&mut self) -> Result<(), LayoutStatus> {
    let builder = &self.frame.builder;
    let line_count = builder.line_count;
    let first_overflowing_line = self.breaks.first_overflowing_line;
    let (orphans, widows) = self.orphans_and_widows();

    if builder.has_inflow_child_break_inside || first_overflowing_line != 0 {
      if first_overflowing_line == 0 || first_overflowing_line >= line_count {
        return Ok(());
      }

      let line_number = if self.breaks.fit_all_lines {
        first_overflowing_line
      } else {
        // Every line fit, so the widows only come from breaking earlier than the overflow.
        line_count
          .saturating_sub(widows)
          .max(line_count.min(orphans))
      };

      self.frame.builder.early_break =
        Some(Rc::new(EarlyBreak::line(line_number, BreakAppeal::Perfect)));
      return Err(LayoutStatus::NeedsEarlierBreak);
    }
    if line_count < 2 {
      return Ok(());
    }

    let mut line_number = line_count
      .saturating_sub(widows)
      .max((line_count - 1).min(orphans));
    let mut appeal = BreakAppeal::Perfect;

    // Too few lines for `orphans` and `widows`: breaking before the last line fits the most.
    if line_number < orphans || line_count - line_number < widows {
      line_number = line_count - 1;
      appeal = BreakAppeal::ViolatingOrphansAndWidows;
    }
    if builder
      .early_break_appeal()
      .is_none_or(|early_appeal| early_appeal <= appeal)
    {
      self.frame.builder.early_break = Some(Rc::new(EarlyBreak::line(line_number, appeal)));
    }
    Ok(())
  }
}
