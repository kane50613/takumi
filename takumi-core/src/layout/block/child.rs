//! Lays an in-flow child out: a block, a new formatting context beside the floats, or a line.

use std::rc::Rc;

use crate::{
  layout::{
    bfc_rect::BfcOffset,
    block::{
      inline_content::InlineChild,
      layout::{BlockLayoutAlgorithm, InflowPosition, apply_clearance},
    },
    constraint_space::{AdjoiningObjectTypes, AutoSizeBehavior, ConstraintSpace},
    floats_utils::{Clear, adjust_to_clearance},
    fragmentation_layout_input::ChildBreakToken,
    frame::LayoutFrame,
    inline::inline_layout_algorithm::LineBoxFragment,
    layout_result::{InlineEdge, LayoutResult, LayoutStatus},
    layout_style::LayoutStyle,
    length_utils::{LengthResolver, margins_for, resolve_inline_auto_margins},
    logical_rect::{LogicalBoxStrut, LogicalOffset},
    margin_strut::MarginStrut,
    relative_utils::compute_relative_offset,
    tree::BoxId,
  },
  layout_unit::LayoutUnit,
  style::{AlignItems, Direction, TextAlign},
};

/// Blink's `LayoutInputNode` as `HandleInflow` lays it out: a block, or the next line of the inline
/// content.
pub(super) enum InflowChild<'i, 'a, 'r> {
  Block(BoxId),
  Line(&'i mut InlineChild<'a, 'r>),
}

/// Blink's `InflowChildData`, with the child.
pub(super) struct ChildData<'t, 'r> {
  /// The block child, none for a line.
  pub(super) node: Option<BoxId>,
  /// The block child's style, or for a line the container's.
  pub(super) style: &'r LayoutStyle,
  /// Where the block child resumes.
  pub(super) token: ChildBreakToken<'t>,
  is_new_formatting_context: bool,
  pub(super) margins: LogicalBoxStrut,
  /// The margins before the child, with its own.
  margin_strut: MarginStrut,
  /// Where the child would start in the formatting context without `margin_strut`.
  bfc_offset: BfcOffset,
  is_pushed_by_floats: bool,
  /// Blink's `has_clearance_past_adjoining_floats`.
  clears_adjoining_floats: bool,
}

impl<'r> BlockLayoutAlgorithm<'_, 'r> {
  /// Blink's `ComputeChildData`.
  fn child_data<'c>(
    &mut self,
    node: Option<BoxId>,
    style: &'r LayoutStyle,
    token: ChildBreakToken<'c>,
    is_new_formatting_context: bool,
  ) -> ChildData<'c, 'r> {
    let direction = self.frame.space.direction;
    let (margins, line_offset) = match node {
      Some(node) => self.margins_of(node, style, is_new_formatting_context),
      None => Default::default(),
    };
    let mut data = ChildData {
      node,
      style,
      token,
      is_new_formatting_context,
      margins,
      margin_strut: self.previous.margin_strut,
      bfc_offset: BfcOffset::new(
        self.content_line_offset() + line_offset + margins.line_left(direction),
        self.bfc_offset().block_offset + self.previous.block_offset,
      ),
      is_pushed_by_floats: false,
      clears_adjoining_floats: false,
    };

    #[cfg(feature = "fragmentation")]
    {
      data.bfc_offset.block_offset +=
        self.resume_margins(data.token, &mut data.margins, &mut data.margin_strut);
    }
    data.margin_strut.append(data.margins.block_start);
    data
  }

  /// Blink's `CalculateMargins`: the child's margins, and how far `justify-self` or `auto` margins
  /// move it along the line.
  fn margins_of(
    &mut self,
    child: BoxId,
    style: &LayoutStyle,
    is_new_formatting_context: bool,
  ) -> (LogicalBoxStrut, LayoutUnit) {
    let direction = self.frame.space.direction;
    let mut margins = margins_for(style, self.percentage_size.inline_size, direction);

    if is_new_formatting_context {
      return (margins, LayoutUnit::ZERO);
    }

    let mut space = ConstraintSpace::new(self.available_size.inline_size, style.direction);

    self.set_sizes(&mut space, Some(child), style);

    let tree = &mut *self.frame.tree;
    let inline_size = LengthResolver::new(&space, style)
      .inline_size_for_fragment(&mut |size_type| tree.min_max_sizes(child, &space, size_type));
    let available = self.available_inline_size();
    let offset = self.align_along_line(style, (available, available), inline_size, &mut margins);
    let line_offset = match direction {
      Direction::Ltr => offset,
      Direction::Rtl => available - offset - inline_size - margins.inline_sum(),
    };

    (margins, line_offset)
  }

  /// Resolves the `auto` margins of a child `inline_size` wide in the first of the spaces, or else
  /// gives how far from the inline start its alignment moves it in the second.
  fn align_along_line(
    &self,
    style: &LayoutStyle,
    (margin_space, alignment_space): (LayoutUnit, LayoutUnit),
    inline_size: LayoutUnit,
    margins: &mut LogicalBoxStrut,
  ) -> LayoutUnit {
    let direction = self.frame.space.direction;
    let (start, end) = direction.inline_sides(&style.margin.left, &style.margin.right);

    if start.is_auto() || end.is_auto() {
      resolve_inline_auto_margins(style, direction, margin_space, inline_size, margins);
      return LayoutUnit::ZERO;
    }

    justify_self_offset(
      style,
      self.frame.style,
      alignment_space - inline_size - margins.inline_sum(),
    )
  }

  /// Sets what a child's sizes resolve against on its `space`.
  fn set_sizes(&self, space: &mut ConstraintSpace, child: Option<BoxId>, style: &LayoutStyle) {
    space.available_block_size = self.available_size.block_size;
    space.percentage_resolution_inline_size = self.percentage_size.inline_size;
    space.percentage_resolution_block_size = self.percentage_size.block_size;
    space.cache_slot = self.frame.space.cache_slot;

    let tree = &self.frame.tree;
    let is_table = child.is_some_and(|child| tree.is_table(child));

    space.inline_auto_behavior = match style.justify_self {
      _ if child.is_none_or(|child| tree.is_anonymous(child) && !is_table) => {
        AutoSizeBehavior::StretchImplicit
      }
      AlignItems::Stretch => AutoSizeBehavior::StretchExplicit,
      AlignItems::Normal if !is_table && !style.is_replaced => AutoSizeBehavior::StretchImplicit,
      _ => AutoSizeBehavior::FitContent,
    };
  }

  /// Blink's `CreateConstraintSpaceForChild`, `inline_size` wide, the child at `bfc_block_offset`
  /// where that is known.
  fn child_space(
    &self,
    data: &ChildData<'_, 'r>,
    inline_size: LayoutUnit,
    bfc_block_offset: Option<LayoutUnit>,
  ) -> ConstraintSpace {
    let parent = self.frame.space;
    let style = data.style;
    let is_new_formatting_context = data.is_new_formatting_context;
    let is_unresolved = self.bfc_block_offset.is_none();
    let mut space = ConstraintSpace::for_child(parent, Some(inline_size), style.direction);

    self.set_sizes(&mut space, data.node, style);
    space.is_restricted_block_size_table_cell_child = parent.is_restricted_block_size_table_cell
      && self.percentage_size.block_size.is_none()
      && style.size.height.has_percent()
      && style.overflow.y.is_auto_or_scroll()
      && !style.is_replaced
      && data
        .node
        .is_some_and(|child| self.frame.tree.layout_box(child).text_control.is_none());
    space.is_new_formatting_context = is_new_formatting_context;
    space.baseline_algorithm = parent.baseline_algorithm;
    space.is_pushed_by_floats = data.is_pushed_by_floats;
    space.is_hidden_due_to_layout = self.clamp.data.is_past_clamp_point();
    space.ancestor_has_clearance_past_adjoining_floats = data.clears_adjoining_floats
      || (is_unresolved && parent.ancestor_has_clearance_past_adjoining_floats);
    space.clearance_offset = if parent.is_new_formatting_context {
      LayoutUnit::MIN
    } else {
      parent.clearance_offset
    };
    if data.node.is_some() {
      space.clearance_offset = space
        .clearance_offset
        .max(self.exclusion_space.clearance_offset(style.clear));
    }
    if is_unresolved {
      space.forced_bfc_block_offset = parent.forced_bfc_block_offset;
      space.optimistic_bfc_block_offset = parent.optimistic_bfc_block_offset;
    }
    if !is_new_formatting_context {
      space.forced_bfc_block_offset = bfc_block_offset.or(space.forced_bfc_block_offset);
      space.margin_strut = data.margin_strut;
      space.bfc_offset = data.bfc_offset;
      space.exclusion_space = self.exclusion_space.clone().into_rc();
      if is_unresolved {
        space.adjoining_object_types = self.adjoining_object_types;
      }
      space.line_clamp_data = self.clamp.data;
      space.line_clamp_ancestor_chain = self.clamp.ancestor_chain.clone();
    }
    if !parent.is_new_formatting_context {
      space.ignore_block_margins_for_stretch = (
        self.border_padding.block_start == LayoutUnit::ZERO,
        self.border_padding.block_end == LayoutUnit::ZERO,
      );
    }

    #[cfg(feature = "fragmentation")]
    {
      let child_offset = if is_new_formatting_context {
        bfc_block_offset.unwrap_or_default()
      } else {
        space.expected_bfc_block_offset()
      };

      self.frame.set_up_child_space(
        data.node,
        child_offset - parent.expected_bfc_block_offset(),
        &mut space,
      );
    }
    space
  }

  /// Blink's `HandleNewFormattingContext`.
  pub(super) fn handle_new_formatting_context(
    &mut self,
    child: BoxId,
    style: &'r LayoutStyle,
    token: ChildBreakToken<'_>,
  ) -> Result<(), LayoutStatus> {
    let space = self.frame.space;
    let data = self.child_data(Some(child), style, token, true);
    let block_offset = data.bfc_offset.block_offset;
    let offset_without_margin = block_offset + self.previous.margin_strut.sum();
    let mut child_offset = block_offset + data.margin_strut.sum();
    let determines_offset = self.bfc_block_offset.is_none();
    let mut is_margin_separated = false;
    let mut has_laid_out_before = false;

    if determines_offset {
      if space.ancestor_has_clearance_past_adjoining_floats
        || clears(self.adjoining_object_types, style)
      {
        child_offset = self.next_border_edge();
        is_margin_separated = true;
      } else if let Some(forced) = space.forced_bfc_block_offset {
        is_margin_separated = forced != child_offset;
        has_laid_out_before = true;
        child_offset = forced;
      }
      has_laid_out_before |= self
        .adjoining_object_types
        .intersects(AdjoiningObjectTypes::FLOAT_BOTH);

      self.resolve_at(child_offset)?;
      // Clearance may have moved it.
      child_offset = self.bfc_offset().block_offset;
    }

    let abort_if_cleared =
      data.margins.block_start != LayoutUnit::ZERO && !is_margin_separated && determines_offset;
    let mut laid_out = self.lay_out_beside_floats(child, &data, child_offset, abort_if_cleared);

    if laid_out.is_none() {
      // Pushed down by floats, so the child's margin should not have affected them.
      if determines_offset {
        let old_offset = self.bfc_block_offset.take();

        // Only what is laid out already makes the container start over.
        let _ = self.resolve_bfc_block_offset(offset_without_margin);

        if has_laid_out_before && old_offset != self.bfc_block_offset {
          return Err(LayoutStatus::BfcBlockOffsetResolved);
        }
      }
      child_offset = offset_without_margin;
      laid_out = self.lay_out_beside_floats(child, &data, child_offset, false);
    }

    let Some((result, bfc_offset)) = laid_out else {
      return Ok(());
    };

    #[cfg(feature = "fragmentation")]
    if self.breaks_before(
      &data,
      &result,
      bfc_offset.block_offset,
      bfc_offset.block_offset > child_offset || result.is_pushed_by_floats,
    )? {
      return Ok(());
    }

    let offset = self.offset_in_box(bfc_offset, result.size.inline_size);

    self.place_block_child(
      child,
      &data,
      &result,
      offset,
      (bfc_offset.block_offset, false),
    )
  }

  /// Blink's `LayoutNewFormattingContext`: the child laid out in the first layout opportunity it
  /// fits, `None` when `abort_if_cleared` and floats push it down.
  fn lay_out_beside_floats(
    &mut self,
    child: BoxId,
    data: &ChildData<'_, 'r>,
    block_offset: LayoutUnit,
    abort_if_cleared: bool,
  ) -> Option<(Rc<LayoutResult>, BfcOffset)> {
    let direction = self.frame.space.direction;
    let mut origin = BfcOffset::new(self.content_line_offset(), block_offset);

    if LayoutFrame::consumed_by_child(data.token).is_none() {
      adjust_to_clearance(
        self.exclusion_space.clearance_offset(data.style.clear),
        &mut origin,
      );
    }

    let available = self.available_inline_size();
    let content_end = origin.line_offset + available;
    let opportunities = self
      .exclusion_space
      .all_layout_opportunities(origin, available, direction);
    let margin_left = data.margins.line_left(direction);
    let margin_right = data.margins.line_right(direction);
    // The last opportunity is unbounded, so a child that fits nowhere else fits there.
    let mut last = None;

    for opportunity in opportunities {
      let rect = opportunity.rect;

      if abort_if_cleared && origin.block_offset < rect.block_start_offset() {
        return None;
      }

      let has_floats_left = rect.line_start_offset() != origin.line_offset;
      let has_floats_right = rect.line_end_offset() != content_end;
      let has_floats = has_floats_left || has_floats_right;
      // Beside floats, margins apply from the content box, not the opportunity.
      let (left, right) = if has_floats {
        (
          rect
            .line_start_offset()
            .max(origin.line_offset + margin_left.clamp_negative_to_zero()),
          rect
            .line_end_offset()
            .min(content_end - margin_right.clamp_negative_to_zero()),
        )
      } else {
        (
          rect.line_start_offset() + margin_left,
          rect.line_end_offset() - margin_right,
        )
      };
      let margin_box_size = ((right - left).clamp_negative_to_zero() + data.margins.inline_sum())
        .clamp_negative_to_zero();
      let space = self.child_space(data, margin_box_size, Some(rect.block_start_offset()));
      let result = self.frame.lay_out_child(child, &space, data.token);
      let inline_size = result.size.inline_size;

      last = Some((
        Rc::clone(&result),
        BfcOffset::new(left, rect.block_start_offset()),
      ));
      if result.size.block_size > rect.block_size() {
        continue;
      }

      let mut margins = data.margins;
      let alignment = self.align_along_line(
        data.style,
        (margin_box_size, rect.inline_size()),
        inline_size,
        &mut margins,
      );
      let line_offset = match direction {
        Direction::Ltr => left + (margins.line_left(direction) - margin_left) + alignment,
        Direction::Rtl => {
          right - alignment - (margins.line_right(direction) - margin_right) - inline_size
        }
      };

      if (has_floats_left && line_offset < rect.line_start_offset())
        || (has_floats_right && line_offset + inline_size > rect.line_end_offset())
        || (has_floats && inline_size > rect.inline_size())
      {
        continue;
      }
      return Some((
        result,
        BfcOffset::new(line_offset, rect.block_start_offset()),
      ));
    }
    last
  }

  /// Blink's `HandleInflow` and `FinishInflow`.
  pub(super) fn handle_inflow(
    &mut self,
    mut child: InflowChild<'_, '_, 'r>,
    style: &'r LayoutStyle,
    token: ChildBreakToken<'_>,
  ) -> Result<(), LayoutStatus> {
    let parent = self.frame.space;
    let node = match child {
      InflowChild::Block(node) => Some(node),
      InflowChild::Line(_) => None,
    };
    let clears_adjoining_floats = self.bfc_block_offset.is_none()
      && node.is_some()
      && clears(self.adjoining_object_types, style);

    // Clearance past adjoining floats separates the margins before from the child, so the offset
    // resolves now and the child goes past the floats.
    if clears_adjoining_floats {
      self.resolve_here()?;
    }

    let mut data = self.child_data(node, style, token, false);

    data.is_pushed_by_floats = clears_adjoining_floats;
    data.clears_adjoining_floats = clears_adjoining_floats;

    let inline_size = self.available_inline_size();
    let space = self.child_space(
      &data,
      inline_size,
      clears_adjoining_floats.then(|| self.exclusion_space.clearance_offset(style.clear)),
    );
    let (mut result, mut line) = self.lay_out_inflow(&mut child, &data, &space);
    let mut child_offset = result.bfc_block_offset;
    let is_self_collapsing = result.is_self_collapsing;
    let child_had_clearance = result.is_pushed_by_floats && !is_self_collapsing;

    // A child that resolved its offset before this one did makes this one resolve, and start over
    // if the floats before it moved.
    if result.status == LayoutStatus::BfcBlockOffsetResolved && self.bfc_block_offset.is_none() {
      self.abort_when_bfc_block_offset_updated = true;

      let clears_like_parent = parent.clearance_offset == space.clearance_offset;
      let offset = child_offset
        .filter(|_| !child_had_clearance || clears_like_parent)
        .unwrap_or_else(|| self.next_border_edge());

      self.is_pushed_by_floats |= child_had_clearance && clears_like_parent;
      self.resolve_bfc_block_offset(offset)?;
    }

    // A self-collapsing child collapsed through: detect clearance from its hypothetical edge.
    let collapsed_past_clearance = (is_self_collapsing && clears_adjoining_floats)
      || (child_offset.is_none()
        && space.has_clearance_offset()
        && style.clear != Clear::None
        && self.bfc_offset().block_offset + result.end_margin_strut.sum() < space.clearance_offset);
    let mut needs_relayout = false;

    if collapsed_past_clearance || child_had_clearance {
      self.resolve_here()?;
    }
    if let Some(offset) = child_offset {
      if !collapsed_past_clearance && !child_had_clearance && !is_self_collapsing {
        self.resolve_at(offset)?;
      }
    } else if self.bfc_block_offset.is_some() && result.status == LayoutStatus::Success {
      let mut offset = data.bfc_offset.block_offset + result.end_margin_strut.sum();

      apply_clearance(&space, &mut offset);
      child_offset = Some(offset);
      // Out-of-flow boxes inside break by their fragmentainer offset.
      needs_relayout = offset != space.expected_bfc_block_offset()
        && (!result.adjoining_object_types.is_empty() || parent.has_block_fragmentation());
    }
    // A self-collapsing child past clearance leaves the incoming margin strut behind.
    if collapsed_past_clearance {
      let mut margin_strut = MarginStrut::default();

      margin_strut.append(data.margins.block_start);
      needs_relayout |= data.margin_strut != margin_strut;
      data.margin_strut = margin_strut;
    }

    if (result.status == LayoutStatus::BfcBlockOffsetResolved || needs_relayout)
      && child_offset.is_some()
    {
      data.is_pushed_by_floats = result.is_pushed_by_floats;
      data.clears_adjoining_floats = false;
      // The offset the child resolves can move once more.
      for _ in 0..2 {
        let space = self.child_space(&data, inline_size, child_offset);

        (result, line) = self.lay_out_inflow(&mut child, &data, &space);
        if result.status != LayoutStatus::BfcBlockOffsetResolved {
          break;
        }
        child_offset = result.bfc_block_offset;
      }
    }

    // A child that went past the clamp block offset hands the clamp point up to the container.
    if result.status == LayoutStatus::NeedsLineClampRelayout {
      self.clamp.take_from_child(&result);
    }
    if result.status != LayoutStatus::Success {
      return Err(result.status);
    }

    #[cfg(feature = "fragmentation")]
    if self.breaks_before_inflow(&data, &result, line.as_ref(), child_offset)? {
      return Ok(());
    }
    #[cfg(feature = "fragmentation")]
    if let InflowChild::Line(inline_child) = &mut child {
      self.add_parallel_flow_break_tokens(inline_child);
    }

    self.exclusion_space = result
      .exclusion_space
      .as_deref()
      .cloned()
      .unwrap_or_default();
    self.adjoining_object_types = result.adjoining_object_types;
    if self.bfc_block_offset.is_none() {
      self.abort_when_bfc_block_offset_updated |= !result.adjoining_object_types.is_empty();
      self.is_pushed_by_floats |= result.is_pushed_by_floats;
    }

    child_offset = result.line_box_bfc_block_offset.or(child_offset);

    // A child, or this box, without a block offset yet sits at the block start.
    let own_offset = self.bfc_offset().block_offset;
    let known_offset = child_offset.filter(|_| self.bfc_block_offset.is_some());
    let mut offset = self.offset_in_box(
      BfcOffset::new(result.bfc_line_offset, known_offset.unwrap_or(own_offset)),
      result.size.inline_size,
    );
    let end = (child_offset.unwrap_or_default(), collapsed_past_clearance);

    match (child, line) {
      (InflowChild::Block(node), _) => self.place_block_child(node, &data, &result, offset, end),
      (InflowChild::Line(inline_child), Some(mut line)) => {
        // Where the line box sits in the block formatting context, which `offset` places, and its
        // out-of-flow boxes with it.
        line.static_bfc_block_offset = child_offset.unwrap_or(own_offset);
        self.place_list_marker_beside_line(inline_child, &mut line, &mut offset.block_offset);

        let baseline = line.baseline().filter(|_| !line.is_empty_line_box);

        self.add_baselines(offset.block_offset, baseline, baseline);
        // The line moves from the block formatting context into the content box.
        line.move_by(BfcOffset::new(
          -data.bfc_offset.line_offset,
          offset.block_offset - line.static_bfc_block_offset - self.border_padding.block_start,
        ));
        inline_child.break_token = line.break_token.take();
        #[cfg(feature = "fragmentation")]
        self.add_line(&line, &inline_child.break_token, offset.block_offset);
        inline_child.lines.push(line);
        self.move_past(&data, &result, offset.block_offset, end)
      }
      // An inline child lays out a line, so this only skips one that did not.
      (InflowChild::Line(_), None) => {
        debug_assert!(false, "an inline child laid out no line");
        Ok(())
      }
    }
  }

  /// Blink's `LayoutInflow`: a block child, or the next line of the inline content.
  fn lay_out_inflow<'a>(
    &mut self,
    child: &mut InflowChild<'_, 'a, 'r>,
    data: &ChildData<'_, 'r>,
    space: &ConstraintSpace,
  ) -> (Rc<LayoutResult>, Option<LineBoxFragment<'a, 'r>>) {
    match child {
      InflowChild::Block(node) => (self.frame.lay_out_child(*node, space, data.token), None),
      InflowChild::Line(inline_child) => {
        let line = inline_child.lay_out_line(space, &mut self.atomic_inline());

        (Rc::new(line.layout_result(space)), Some(line))
      }
    }
  }

  /// Blink's `LogicalFromBfcOffsets`: where a child at `offset` in the formatting context sits in
  /// the border box.
  pub(super) fn offset_in_box(&self, offset: BfcOffset, inline_size: LayoutUnit) -> LogicalOffset {
    let own_offset = self.bfc_offset();
    let line_offset = offset.line_offset - own_offset.line_offset;

    LogicalOffset::new(
      match self.frame.space.direction {
        Direction::Ltr => line_offset,
        Direction::Rtl => self.inline_size - line_offset - inline_size,
      },
      offset.block_offset - own_offset.block_offset,
    )
  }

  /// Takes the block `child` laid out as `result` in at `offset`, the list marker beside it, and
  /// moves past it as [`Self::move_past`] does.
  fn place_block_child(
    &mut self,
    child: BoxId,
    data: &ChildData<'_, 'r>,
    result: &Rc<LayoutResult>,
    mut offset: LogicalOffset,
    end: (LayoutUnit, bool),
  ) -> Result<(), LayoutStatus> {
    self.place_list_marker_beside(result, &mut offset)?;
    self.add_baselines_of(child, data, result, offset.block_offset);
    self.place(child, data.token, Rc::clone(result), offset);
    self.move_past(data, result, offset.block_offset, end)
  }

  /// Blink's `AddResult`: takes in `child` at `offset` in the border box, moved by
  /// `position: relative`.
  pub(super) fn place(
    &mut self,
    child: BoxId,
    token: ChildBreakToken<'_>,
    result: Rc<LayoutResult>,
    offset: LogicalOffset,
  ) {
    let direction = self.frame.space.direction;
    let location = offset.to_physical(direction, self.inline_size, result.size.inline_size);
    let relative_offset = compute_relative_offset(
      self.frame.tree.layout_box(child),
      direction,
      self.available_size.inline_size.map(LayoutUnit::to_float),
      self.available_size.block_size.map(LayoutUnit::to_float),
    )
    .map(LayoutUnit::from_float);

    self
      .frame
      .place_moved(child, token, location, relative_offset, result);
  }

  /// Blink's `ComputeInflowPosition`, and what the clamp and the breaks after the child read of it:
  /// the child at `block_offset` in the box, `bfc_block_offset` in the formatting context,
  /// collapsed past clearance or not.
  fn move_past(
    &mut self,
    data: &ChildData<'_, 'r>,
    result: &LayoutResult,
    block_offset: LayoutUnit,
    (bfc_block_offset, collapsed_past_clearance): (LayoutUnit, bool),
  ) -> Result<(), LayoutStatus> {
    let previous = self.previous;
    let is_self_collapsing = result.is_self_collapsing;
    let mut margin_strut = result.end_margin_strut;

    margin_strut.append(data.margins.block_end);
    // A child that broke inside carries no block-end margin past the break.
    #[cfg(feature = "fragmentation")]
    if result
      .break_info
      .break_token
      .as_deref()
      .is_some_and(|token| !token.is_at_block_end)
    {
      margin_strut = MarginStrut::default();
    }

    self.previous = InflowPosition {
      block_offset: if !is_self_collapsing {
        block_offset + result.size.block_size + result.clearance_after_line
      } else if collapsed_past_clearance {
        // Past the margin before it, by what it takes to place it below the float.
        previous.block_offset + previous.margin_strut.sum() + bfc_block_offset
          - result.end_margin_strut.sum()
          - self.next_border_edge()
      } else {
        previous.block_offset
      },
      margin_strut,
      self_collapsing_child_had_clearance: collapsed_past_clearance
        || (previous.self_collapsing_child_had_clearance && is_self_collapsing),
    };
    self.clamp.update_after_layout(
      result,
      &self.previous,
      (data.node, data.is_new_formatting_context),
      self.bfc_block_offset,
    )?;
    #[cfg(feature = "fragmentation")]
    {
      self.breaks.has_opportunity |= match data.node {
        Some(_) => !LayoutFrame::is_child_at_block_end(data.token),
        None => result.size.block_size != LayoutUnit::ZERO,
      };
    }
    Ok(())
  }
}

/// Blink's `HasClearancePastAdjoiningFloats`: whether a child of `style` clears a float of `types`.
fn clears(types: AdjoiningObjectTypes, style: &LayoutStyle) -> bool {
  types.intersects(match style.clear {
    Clear::None => AdjoiningObjectTypes::empty(),
    Clear::Left => AdjoiningObjectTypes::FLOAT_LEFT,
    Clear::Right => AdjoiningObjectTypes::FLOAT_RIGHT,
    Clear::Both => AdjoiningObjectTypes::FLOAT_BOTH,
  })
}

/// Blink's `WebkitTextAlignAndJustifySelfOffset`: how far from the inline start `justify-self`, or
/// else the container's `-webkit-` `text-align`, puts a box with no `auto` margin and `free_space`
/// beside it.
fn justify_self_offset(
  style: &LayoutStyle,
  container_style: &LayoutStyle,
  free_space: LayoutUnit,
) -> LayoutUnit {
  let is_rtl = container_style.direction == Direction::Rtl;
  // `normal` alignment is safe; a stated one is unsafe unless it says otherwise.
  let (edge, is_safe) = match style.justify_self {
    AlignItems::Center => (InlineEdge::Center, false),
    AlignItems::SafeCenter => (InlineEdge::Center, true),
    AlignItems::End | AlignItems::FlexEnd => (InlineEdge::End, false),
    AlignItems::SafeEnd | AlignItems::SafeFlexEnd => (InlineEdge::End, true),
    AlignItems::Normal => match container_style.text_align {
      TextAlign::WebkitCenter => (InlineEdge::Center, true),
      TextAlign::WebkitLeft if is_rtl => (InlineEdge::End, true),
      TextAlign::WebkitRight if !is_rtl => (InlineEdge::End, true),
      _ => return LayoutUnit::ZERO,
    },
    _ => return LayoutUnit::ZERO,
  };
  let free_space = if is_safe {
    free_space.clamp_negative_to_zero()
  } else {
    free_space
  };

  match edge {
    InlineEdge::Center => free_space / 2,
    InlineEdge::End => free_space,
    InlineEdge::Start => LayoutUnit::ZERO,
  }
}
