//! Lays the inline content of a block container out a line at a time, and places its list marker.

#[cfg(feature = "fragmentation")]
use std::collections::VecDeque;
use std::rc::Rc;

use crate::{
  geometry::{AvailableSpace, Size},
  layout::{
    bfc_rect::BfcOffset,
    block::{
      child::{ChildData, InflowChild},
      layout::BlockLayoutAlgorithm,
    },
    constraint_space::{BaselineAlgorithmType, CacheSlot, ConstraintSpace},
    fragmentation_layout_input::{ChildBreakToken, FragmentationLayoutInput},
    frame::LayoutFrame,
    inline::{
      atomic_inline::BoxAtomicInline,
      inline_break_token::InlineBreakToken,
      inline_child_layout_context::InlineChildLayoutContext,
      inline_layout_algorithm::{InlineLayoutAlgorithm, LineBoxFragment},
      inline_node::InlineNode,
      inline_node_data::InlineNodeData,
      score_line_breaker::ScoreLineBreakContext,
      text_fit_utils::ParagraphScale,
      unpositioned_list_marker::UnpositionedListMarker,
    },
    layout_result::{LayoutResult, LayoutStatus},
    length_utils::margins_for,
    line_clamp_data::LineClampData,
    logical_rect::LogicalOffset,
    tree::{BoxId, BoxRef},
  },
  layout_unit::LayoutUnit,
  style::{Direction, TextFitMode, TextFitTarget, TextWrapStyle},
};

/// The `InlineNode` child of an inline formatting context root, laid out a line at a time.
pub(super) struct InlineChild<'a, 'r> {
  node: InlineNode<'r>,
  items_data: &'a InlineNodeData<'r>,
  pub(super) context: InlineChildLayoutContext<'r>,
  /// Blink's `previous_inline_break_token`: where the next line starts.
  pub(super) break_token: Option<InlineBreakToken>,
  /// The outside list marker the box has yet to place beside a line.
  pub(super) list_marker: Option<UnpositionedListMarker<'r>>,
  /// The lines laid out, in the content box.
  pub(super) lines: Vec<LineBoxFragment<'a, 'r>>,
  /// The break tokens the box resumed at that the lines have yet to take, after `break_token`.
  #[cfg(feature = "fragmentation")]
  pub(super) resumed_break_tokens: VecDeque<InlineBreakToken>,
}

impl<'a, 'r> InlineChild<'a, 'r> {
  /// The inline content at `scale`, or to measure its scale where there is none.
  fn new(
    node: InlineNode<'r>,
    items_data: &'a InlineNodeData<'r>,
    scale: Option<ParagraphScale>,
  ) -> Self {
    let mut context = InlineChildLayoutContext::default();

    // Blink's `LayoutWithOptimalInlineChildLayoutContext`.
    if node.block.context.style.inherited_data.text_wrap_style != TextWrapStyle::Auto
      && !items_data.is_score_line_break_disabled
    {
      context.score_line_break_context = Some(ScoreLineBreakContext::default());
    }
    context.enable_measuring_mode_if_necessary(scale);

    Self {
      node,
      items_data,
      context,
      break_token: None,
      list_marker: UnpositionedListMarker::of(items_data),
      lines: Vec::new(),
      #[cfg(feature = "fragmentation")]
      resumed_break_tokens: VecDeque::new(),
    }
  }

  /// Blink's `InlineNode::Layout`: the next line.
  pub(super) fn lay_out_line(
    &mut self,
    space: &ConstraintSpace,
    atomic_inline: &mut BoxAtomicInline<'_, 'r>,
  ) -> LineBoxFragment<'a, 'r> {
    InlineLayoutAlgorithm::new(
      self.node,
      self.items_data,
      space,
      self.break_token.as_ref(),
      &mut self.context,
      atomic_inline,
    )
    .layout()
  }
}

impl<'r> BlockLayoutAlgorithm<'_, 'r> {
  /// Blink's `LayoutInlineChild`: the lines it lays the inline content of `items_data` out in, at
  /// the scale a consistent `text-fit` measures.
  pub(in crate::layout) fn layout_lines<'a>(
    &mut self,
    items_data: &'a InlineNodeData<'r>,
  ) -> Result<Vec<LineBoxFragment<'a, 'r>>, LayoutStatus> {
    let node = InlineNode::new(self.frame.tree.layout_box(self.frame.node));
    let scale = self.measure_paragraph_scale(node, items_data)?;
    let mut inline_child = InlineChild::new(node, items_data, Some(scale));

    self.layout_inline_child(&mut inline_child)?;
    #[cfg(feature = "fragmentation")]
    {
      self.frame.builder.token.has_unpositioned_list_marker = inline_child.list_marker.is_some();
    }
    Ok(inline_child.lines)
  }

  /// The scale every line of a consistent `text-fit` takes, as Blink's `LayoutInlineChild`
  /// measures it with a layout of its own.
  #[inline(never)]
  fn measure_paragraph_scale(
    &mut self,
    node: InlineNode<'r>,
    items_data: &InlineNodeData<'r>,
  ) -> Result<ParagraphScale, LayoutStatus> {
    let text_fit = node.block.context.style.misc_inherited1_data.text_fit;
    let grows = text_fit.mode == TextFitMode::Grow;

    if text_fit.target != TextFitTarget::Consistent
      || (!grows && text_fit.mode != TextFitMode::Shrink)
    {
      return Ok(ParagraphScale::default());
    }

    // The scale takes every line of the paragraph into account, not this page's alone.
    let space = ConstraintSpace {
      cache_slot: CacheSlot::Measure,
      ..self.frame.space.without_fragmentation()
    };
    let input = FragmentationLayoutInput::default();
    let mut measuring = BlockLayoutAlgorithm::new(
      LayoutFrame::new(self.frame.tree, self.frame.node, &space, &input),
      LineClampData::default(),
    );
    let mut inline_child = InlineChild::new(node, items_data, None);

    measuring.clamp = self.clamp.clone();
    if let Err(status) = measuring
      .start()
      .and_then(|()| measuring.layout_inline_child(&mut inline_child))
    {
      // The container reads the offset the measuring layout resolved, or where it clamps.
      // Blink's abort drops the clamp point, which clamps before every line.
      match status {
        LayoutStatus::BfcBlockOffsetResolved => self.bfc_block_offset = measuring.bfc_block_offset,
        LayoutStatus::NeedsLineClampRelayout => self.clamp = measuring.clamp,
        _ => {}
      }
      return Err(status);
    }

    let scale = node.measure_per_block_scale(
      items_data,
      &inline_child.lines,
      self.available_inline_size(),
    );
    let is_off_limits = if grows {
      scale.scale < 1.0
    } else {
      scale.scale > 1.0
    };

    Ok(if is_off_limits {
      ParagraphScale::default()
    } else {
      scale
    })
  }

  /// The loop over the children in Blink's `Layout` for an inline formatting context: a line at a
  /// time until the content ends.
  fn layout_inline_child(
    &mut self,
    inline_child: &mut InlineChild<'_, 'r>,
  ) -> Result<(), LayoutStatus> {
    let style = self.frame.style;

    #[cfg(feature = "fragmentation")]
    if !self.resume_lines(inline_child) {
      self.frame.see_all_children();
      return Ok(());
    }

    loop {
      #[cfg(feature = "fragmentation")]
      if self.breaks_early_before(None)? {
        return Ok(());
      }
      self.handle_inflow(
        InflowChild::Line(&mut *inline_child),
        style,
        ChildBreakToken::default(),
      )?;

      // Blink's `BlockChildIterator::NextChild` in an inline formatting context.
      #[cfg(feature = "fragmentation")]
      if inline_child.break_token.is_some() {
        inline_child.resumed_break_tokens.clear();
      } else {
        inline_child.break_token = inline_child.resumed_break_tokens.pop_front();
      }

      if inline_child.break_token.is_none() {
        self.frame.see_all_children();
        return Ok(());
      }
      if self.frame.has_inflow_child_break_inside() {
        return Ok(());
      }
    }
  }

  /// The atomic inlines of the inline content laid out in the content box.
  pub(super) fn atomic_inline(&mut self) -> BoxAtomicInline<'_, 'r> {
    let available_space = self.inline_available_space();
    let mut atomic_inline = BoxAtomicInline::new(self.frame.tree, available_space);

    atomic_inline.cache_slot = self.frame.space.cache_slot;
    atomic_inline
  }

  /// The space the inline content's atomic inlines lay out in: the content box's inline size, and
  /// the block size percentages resolve against.
  pub(super) fn inline_available_space(&self) -> Size<AvailableSpace> {
    Size {
      width: AvailableSpace::Definite(self.available_inline_size().to_float()),
      height: self
        .percentage_size
        .block_size
        .map_or(AvailableSpace::MaxContent, |size| {
          AvailableSpace::Definite(size.to_float())
        }),
    }
  }

  /// Blink's `PositionOrPropagateListMarker` for a line: the outside marker goes beside the first
  /// line box, which moves down from `block_offset` when the marker reaches higher.
  pub(super) fn place_list_marker_beside_line(
    &mut self,
    inline_child: &mut InlineChild<'_, 'r>,
    line: &mut LineBoxFragment<'_, 'r>,
    block_offset: &mut LayoutUnit,
  ) {
    if line.line_box_bfc_block_offset.is_some()
      && let Some(marker) = inline_child.list_marker.take()
    {
      let marker_offset = marker.add_to_box(line, block_offset, &mut self.atomic_inline());

      line.list_marker_intruded_float_offset =
        Some(self.list_marker_intruded_float_offset(marker.node, marker_offset));
    }
  }

  /// Blink's `PositionOrPropagateListMarker` for a block child laid out as `result`, which moves
  /// down from `offset` when the marker reaches higher.
  pub(super) fn place_list_marker_beside(
    &mut self,
    result: &LayoutResult,
    offset: &mut LogicalOffset,
  ) -> Result<(), LayoutStatus> {
    let Some(content_baseline) = result.first_baseline else {
      return Ok(());
    };
    let Some(marker) = self.list_marker.take() else {
      return Ok(());
    };
    let mut atomic_inline = self.atomic_inline();
    let marker_result = atomic_inline.lay_out_node(marker);
    let line_result = atomic_inline.line_result(marker, &marker_result);

    self.resolve_for_list_marker()?;

    let block_offset = UnpositionedListMarker::block_offset_beside(
      &line_result,
      content_baseline,
      &mut offset.block_offset,
    );
    let float_offset =
      self.list_marker_intruded_float_offset(self.frame.tree.layout_box(marker), block_offset);

    self.place_list_marker(marker, marker_result, float_offset, block_offset);
    Ok(())
  }

  /// Blink's `PositionListMarkerWithoutLineBoxes`: an item without a baseline to align its outside
  /// marker to takes it at its top, and grows to hold it.
  pub(super) fn place_list_marker_at_top(&mut self) -> Result<(), LayoutStatus> {
    let Some(marker) = self.list_marker.take() else {
      return Ok(());
    };
    let result = self.atomic_inline().lay_out_node(marker);

    self.resolve_for_list_marker()?;
    // Whether the marker grows the item is not well defined, but 3 out of 4 engines do,
    // https://github.com/w3c/csswg-drafts/issues/2418.
    self.grow_to(result.size.block_size);
    self.place_list_marker(marker, result, LayoutUnit::ZERO, LayoutUnit::ZERO);
    Ok(())
  }

  fn resolve_for_list_marker(&mut self) -> Result<(), LayoutStatus> {
    if self.bfc_block_offset.is_none() {
      self.resolve_here()?;
    }
    Ok(())
  }

  fn place_list_marker(
    &mut self,
    marker: BoxId,
    result: Rc<LayoutResult>,
    float_offset: LayoutUnit,
    block_offset: LayoutUnit,
  ) {
    let node = self.frame.tree.layout_box(marker);
    let inline_offset =
      UnpositionedListMarker { node }.inline_offset(result.size.inline_size) + float_offset;

    self.place(
      marker,
      ChildBreakToken::default(),
      result,
      LogicalOffset::new(inline_offset, block_offset),
    );
  }

  /// Blink's `ComputeIntrudedFloatOffset`: how far the floats beside an outside marker at
  /// `block_offset` push it in from the item's content edge.
  fn list_marker_intruded_float_offset(
    &mut self,
    marker: BoxRef<'_>,
    block_offset: LayoutUnit,
  ) -> LayoutUnit {
    let Some(bfc_block_offset) = self.bfc_block_offset else {
      return LayoutUnit::ZERO;
    };
    let origin = BfcOffset::new(
      self.bfc_offset().line_offset + self.border_padding.inline_start,
      bfc_block_offset + block_offset,
    );
    let available = self.available_inline_size();
    let direction = marker.context.style.inherited_data.direction;
    let opportunity =
      self
        .exclusion_space
        .find_layout_opportunity(origin, available, direction, LayoutUnit::ZERO);

    match direction {
      Direction::Ltr => opportunity.rect.line_start_offset() - origin.line_offset,
      Direction::Rtl => origin.line_offset + available - opportunity.rect.line_end_offset(),
    }
    .clamp_negative_to_zero()
  }

  /// Blink's `PropagateBaselineFromBlockChild` for a child laid out as `result` at `block_offset`.
  pub(super) fn add_baselines_of(
    &mut self,
    child: BoxId,
    data: &ChildData<'_, 'r>,
    result: &LayoutResult,
    block_offset: LayoutUnit,
  ) {
    let is_inline_block = self.frame.space.baseline_algorithm == BaselineAlgorithmType::InlineBlock;

    // An inline-block takes no baselines from its tables.
    if is_inline_block && self.frame.tree.is_table(child) {
      return;
    }

    let last = if is_inline_block && result.forces_inline_baseline_synthesis(data.style) {
      // Some scroll containers force an inline-block's baseline to their block-end margin edge.
      let margins = margins_for(
        data.style,
        self.percentage_size.inline_size,
        self.frame.space.direction,
      );

      Some(result.size.block_size + margins.block_end)
    } else if !is_inline_block || result.use_last_baseline_for_inline_baseline {
      result.last_baseline
    } else {
      result.first_baseline
    };

    self.add_baselines(block_offset, result.first_baseline, last);
  }

  /// Takes the baselines of a child at `block_offset`, none from past the clamp point.
  pub(super) fn add_baselines(
    &mut self,
    block_offset: LayoutUnit,
    first: Option<LayoutUnit>,
    last: Option<LayoutUnit>,
  ) {
    if self.clamp.data.is_past_clamp_point() {
      return;
    }
    self.first_baseline = self
      .first_baseline
      .or_else(|| first.map(|first| block_offset + first));
    self.last_baseline = last.map(|last| block_offset + last).or(self.last_baseline);
  }
}
