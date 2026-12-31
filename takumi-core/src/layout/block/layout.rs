//! Lays a block container out: its start, the walk over its children, and its end.

use std::mem::take;
#[cfg(feature = "fragmentation")]
use std::rc::Rc;

#[cfg(feature = "fragmentation")]
use crate::layout::{block::fragmentation::BreaksBetween, fragmentation_utils::BlockChildIterator};
use crate::{
  geometry::Point,
  layout::{
    alignment::Alignment,
    bfc_rect::BfcOffset,
    block::inline_content::InlineLines,
    block::{child::InflowChild, line_clamp::BlockLineClamp},
    constraint_space::{AdjoiningObjectTypes, BaselineAlgorithmType, CacheSlot, ConstraintSpace},
    exclusions::exclusion_space::ExclusionSpace,
    floats_utils::Clear,
    fragmentation_layout_input::FragmentationLayoutInput,
    frame::LayoutFrame,
    inline::{InlineContent, inline_node_data::InlineNodeData},
    layout_result::{LayoutResult, LayoutStatus},
    length_utils::{LengthResolver, child_percentage_size},
    line_clamp_data::LineClampData,
    logical_rect::{AvailableLogicalSize, LogicalBoxStrut, LogicalSize},
    margin_strut::MarginStrut,
    node::HtmlTag,
    text_control::{TextControl, TextControlBox, baseline_for_empty_line},
    tree::{BoxId, LayoutTree},
    widget::default_checkable_size,
  },
  layout_unit::LayoutUnit,
};

/// Blink's `PreviousInflowPosition`: where the in-flow children so far end in the border box.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct InflowPosition {
  pub(super) block_offset: LayoutUnit,
  pub(super) margin_strut: MarginStrut,
  pub(super) self_collapsing_child_had_clearance: bool,
}

/// Blink's `BlockLayoutAlgorithm`.
pub(crate) struct BlockLayoutAlgorithm<'t, 'r> {
  pub(super) frame: LayoutFrame<'t, 'r>,
  pub(super) border_padding: LogicalBoxStrut,
  pub(super) inline_size: LayoutUnit,
  pub(super) available_size: AvailableLogicalSize,
  pub(super) percentage_size: AvailableLogicalSize,
  /// Where the border box starts in the formatting context, none while margins can still move it.
  pub(super) bfc_block_offset: Option<LayoutUnit>,
  pub(super) previous: InflowPosition,
  pub(super) exclusion_space: ExclusionSpace,
  pub(super) adjoining_object_types: AdjoiningObjectTypes,
  pub(super) is_pushed_by_floats: bool,
  pub(super) abort_when_bfc_block_offset_updated: bool,
  pub(super) clamp: BlockLineClamp,
  pub(super) intrinsic_block_size: LayoutUnit,
  pub(super) first_baseline: Option<LayoutUnit>,
  pub(super) last_baseline: Option<LayoutUnit>,
  /// The outside marker child of a list item with block content, yet to place beside the first
  /// child with a baseline.
  pub(super) list_marker: Option<BoxId>,
  #[cfg(feature = "fragmentation")]
  pub(super) breaks: BreaksBetween,
}

impl<'t, 'r> BlockLayoutAlgorithm<'t, 'r> {
  /// Lays the block container `node` out in `space`, resumed as `input` says.
  #[inline(never)]
  pub(crate) fn lay_out(
    tree: &mut LayoutTree<'r>,
    node: BoxId,
    space: &ConstraintSpace,
    input: &FragmentationLayoutInput,
  ) -> LayoutResult {
    LayoutFrame::lay_out(tree, node, space, input, |frame| {
      BlockLayoutAlgorithm::new(frame, LineClampData::default()).layout()
    })
  }

  /// The algorithm for the container of `frame`, to clamp as `clamp` says where an earlier layout
  /// found out how.
  pub(in crate::layout) fn new(mut frame: LayoutFrame<'t, 'r>, clamp: LineClampData) -> Self {
    let (node, space, style) = (frame.node, frame.space, frame.style);
    let resolver = LengthResolver::new(space, style);
    let mut border_padding = resolver.border_padding;
    let inline_size = resolver
      .inline_size_for_fragment(&mut |size_type| frame.tree.min_max_sizes(node, space, size_type));
    let available_size = AvailableLogicalSize {
      inline_size: Some(inline_size),
      block_size: resolver.initial_block_size_for_fragment(None, Some(inline_size)),
    }
    .shrink(border_padding);
    let percentage_size =
      child_percentage_size(space, frame.tree.is_anonymous(node), available_size);

    #[cfg(feature = "fragmentation")]
    {
      frame.builder.has_non_visible_block_overflow =
        frame.tree.has_non_visible_block_overflow(node);
    }
    if frame.begin(border_padding, inline_size) {
      border_padding.block_start = LayoutUnit::ZERO;
    }

    let list_marker = (!frame.tree.has_inline_children(node) && frame.has_list_marker_to_place())
      .then(|| frame.tree.child_nodes(node).first().copied())
      .flatten()
      .filter(|&child| frame.tree.layout_box(child).is_outside_list_marker());

    Self {
      frame,
      border_padding,
      inline_size,
      available_size,
      percentage_size,
      bfc_block_offset: None,
      previous: InflowPosition::default(),
      exclusion_space: space
        .exclusion_space
        .as_deref()
        .cloned()
        .unwrap_or_default(),
      adjoining_object_types: AdjoiningObjectTypes::empty(),
      is_pushed_by_floats: false,
      abort_when_bfc_block_offset_updated: false,
      clamp: BlockLineClamp::new(clamp),
      intrinsic_block_size: LayoutUnit::ZERO,
      first_baseline: None,
      last_baseline: None,
      list_marker,
      #[cfg(feature = "fragmentation")]
      breaks: BreaksBetween::default(),
    }
  }

  pub(super) fn available_inline_size(&self) -> LayoutUnit {
    self.available_size.inline_size.unwrap_or(LayoutUnit::ZERO)
  }

  /// Where the border box starts in the formatting context, as its parent estimates while unknown.
  pub(super) fn bfc_offset(&self) -> BfcOffset {
    let estimate = self.frame.space.bfc_offset;

    BfcOffset::new(
      estimate.line_offset,
      self.bfc_block_offset.unwrap_or(estimate.block_offset),
    )
  }

  /// Where the content box starts along the line in the formatting context.
  pub(super) fn content_line_offset(&self) -> LayoutUnit {
    let space = self.frame.space;

    space.bfc_offset.line_offset + self.border_padding.line_left(space.direction)
  }

  /// Blink's `NextBorderEdge`: where a child without margins would start.
  pub(super) fn next_border_edge(&self) -> LayoutUnit {
    self.bfc_offset().block_offset + self.previous.block_offset + self.previous.margin_strut.sum()
  }

  /// Blink's `ResolveBfcBlockOffset`: the box starts at `offset`, or past the floats it clears.
  /// An error where the children so far were laid out for another offset.
  pub(super) fn resolve_bfc_block_offset(
    &mut self,
    mut offset: LayoutUnit,
  ) -> Result<(), LayoutStatus> {
    let space = self.frame.space;

    self.is_pushed_by_floats |= space.is_pushed_by_floats;
    if self.bfc_block_offset.is_some() {
      return Ok(());
    }

    self.is_pushed_by_floats |= apply_clearance(space, &mut offset);
    self.bfc_block_offset = Some(offset);

    if self.abort_when_bfc_block_offset_updated && offset != space.expected_bfc_block_offset() {
      return Err(LayoutStatus::BfcBlockOffsetResolved);
    }

    self.previous.block_offset = LayoutUnit::ZERO;
    self.previous.margin_strut = MarginStrut::default();
    Ok(())
  }

  /// [`Self::resolve_bfc_block_offset`] at `offset`, or where the space forces it.
  pub(super) fn resolve_at(&mut self, offset: LayoutUnit) -> Result<(), LayoutStatus> {
    self.resolve_bfc_block_offset(self.frame.space.forced_bfc_block_offset.unwrap_or(offset))
  }

  /// [`Self::resolve_at`] the pending margins.
  pub(super) fn resolve_here(&mut self) -> Result<(), LayoutStatus> {
    self.resolve_at(self.next_border_edge())
  }

  /// Blink's `Layout`, again for a line clamp that turned out to be elsewhere.
  fn layout(mut self) -> LayoutResult {
    let items_data = self
      .frame
      .tree
      .has_inline_children(self.frame.node)
      .then(|| self.frame.tree.inline_node_data(self.frame.node));
    let laid_out = self.start().and_then(|()| match &items_data {
      Some(items_data) => self.layout_lines(items_data).map(Some),
      None => self.layout_block_children().map(|()| None),
    });
    let clamp = match laid_out {
      Ok(_) if self.clamp_hid_nothing() => Some(LineClampData::dont_clamp()),
      Ok(lines) => {
        return self
          .finish(items_data.as_deref().zip(lines))
          .unwrap_or_else(|status| self.abort(status));
      }
      Err(LayoutStatus::NeedsLineClampRelayout) => self.measured_clamp(),
      Err(status) => return self.abort(status),
    };

    match clamp {
      Some(clamp) => self.relayout_clamped(clamp),
      None => self.abort(LayoutStatus::NeedsLineClampRelayout),
    }
  }

  #[inline(never)]
  fn relayout_clamped(self, clamp: LineClampData) -> LayoutResult {
    let LayoutFrame {
      tree,
      node,
      space,
      input,
      ..
    } = self.frame;
    Self::new(LayoutFrame::new(tree, node, space, input), clamp).layout()
  }

  /// The layout as far as it got, for the container to act on `status`.
  fn abort(&mut self, status: LayoutStatus) -> LayoutResult {
    LayoutResult {
      bfc_block_offset: self.bfc_block_offset,
      is_pushed_by_floats: self.is_pushed_by_floats,
      lines_until_clamp: self.clamp.data.lines_until_clamp(true),
      line_clamp_after_layout_object: self.clamp.last_layout_object,
      ..self.frame.failed(status)
    }
  }

  /// Blink's `Layout` up to the children: the margins coming in, the offset resolved where none
  /// collapses through the block start, and the clamp set up.
  pub(in crate::layout) fn start(&mut self) -> Result<(), LayoutStatus> {
    let space = self.frame.space;

    // Under fragmentation the offset from the page's block start is part of the space.
    self.adjoining_object_types = space.adjoining_object_types;
    self.abort_when_bfc_block_offset_updated =
      !space.adjoining_object_types.is_empty() || space.has_block_fragmentation();
    self.set_up_clamp();
    self.previous.margin_strut = space.margin_strut;

    #[cfg(feature = "fragmentation")]
    self.start_page();

    // Margins do not collapse through border or padding, into a new formatting context, or from
    // one fragment into the next.
    let content_edge = self.border_padding.block_start;

    if content_edge != LayoutUnit::ZERO
      || self.frame.is_resuming()
      || space.is_new_formatting_context
    {
      let discards_margins =
        self.previous.margin_strut.discard_margins && content_edge == LayoutUnit::ZERO;

      self.resolve_here()?;
      self.previous.block_offset = content_edge;
      self.previous.margin_strut.discard_margins |= discards_margins;
    }

    // A clamp by the block size can clamp before anything in the container.
    if space.is_new_formatting_context && self.clamp.data.is_past_clamp_point() {
      self.clamp.position = Some(self.previous);
    }
    Ok(())
  }

  /// The loop over the children in Blink's `Layout`.
  #[inline(never)]
  fn layout_block_children(&mut self) -> Result<(), LayoutStatus> {
    let children = self.frame.tree.child_nodes(self.frame.node);
    #[cfg(feature = "fragmentation")]
    let mut entries = BlockChildIterator::new(
      children,
      |&child| child,
      self.frame.input.break_token.map(Rc::as_ref),
      |_| true,
    );
    #[cfg(not(feature = "fragmentation"))]
    let mut entries = self.frame.entries(children, |&child| child);

    for (index, token) in entries.by_ref() {
      let child = children[index];
      let style = self.frame.tree.layout_style(child);

      // The item places its outside marker beside a child's baseline instead.
      if self.frame.tree.layout_box(child).is_outside_list_marker() {
        continue;
      }
      if style.is_out_of_flow() {
        self.handle_out_of_flow(child, style, token);
        continue;
      }
      if style.is_floating() {
        self.handle_float(child, token);
        continue;
      }
      #[cfg(feature = "fragmentation")]
      if self.breaks_early_before(Some(child))?
        || (token.is_none()
          && self.bfc_block_offset.is_some()
          && self.breaks.has_opportunity
          && self.forces_break_before(
            Some(child),
            self
              .frame
              .builder
              .joined_break_between_value(style.breaks.break_before),
          ))
      {
        break;
      }
      if self.frame.tree.creates_new_formatting_context(child) {
        self.handle_new_formatting_context(child, style, token)?;
      } else {
        self.handle_inflow(InflowChild::Block(child), style, token)?;
      }
      if self.frame.has_inflow_child_break_inside() {
        break;
      }
    }
    if entries.next().is_none() {
      self.frame.see_all_children();
    }
    Ok(())
  }

  /// Blink's `FinishLayout`.
  #[inline(never)]
  fn finish(
    &mut self,
    lines: Option<(&InlineNodeData<'r>, InlineLines<'_, 'r>)>,
  ) -> Result<LayoutResult, LayoutStatus> {
    let (space, style) = (self.frame.space, self.frame.style);

    self.intrinsic_block_size = self.border_padding.block_start;
    // A clamp sizes the box as if nothing followed the clamp point.
    if let Some(position) = self.clamp.position {
      self.previous = position;
    }
    self.add_line_if_empty();

    let mut end_margin_strut = self.previous.margin_strut;

    if self.border_padding.block_end != LayoutUnit::ZERO
      || self.previous.self_collapsing_child_had_clearance
      || space.is_new_formatting_context
    {
      // A new formatting context encloses its floats, unless it is a line-clamp context.
      if space.is_new_formatting_context && !self.clamp.data.is_line_clamp_context() {
        self.grow_to(self.exclusion_space.clearance_offset(Clear::Both));
      }
      if self.bfc_block_offset.is_none() {
        self.resolve_here()?;
      } else {
        // The trailing margins are part of the block size only past something that separates them
        // from the incoming ones.
        let block_offset = self.previous.block_offset;

        self.grow_to(
          block_offset
            + self
              .frame
              .margin_after_last_child(block_offset, end_margin_strut.sum()),
        );
      }
      if !self.frame.includes_block_end() {
        self.border_padding.block_end = LayoutUnit::ZERO;
        #[cfg(feature = "fragmentation")]
        {
          self.frame.builder.border_padding.block_end = LayoutUnit::ZERO;
        }
      }
      self.intrinsic_block_size += self.border_padding.block_end;
      end_margin_strut = MarginStrut::default();
    } else {
      self.grow_to(self.previous.block_offset);
    }

    // A marker with no baseline to sit beside goes at the top, unless a later page holds one.
    if !self.frame.has_inflow_child_break_inside() {
      self.place_list_marker_at_top()?;
    }

    let mut resolver = LengthResolver::new(space, style);

    resolver.border_padding = self.frame.border_padding_for_size(resolver.border_padding);

    let content_block_size = self.intrinsic_block_size;

    if let Some(block_size) = self.default_intrinsic_block_size() {
      self.intrinsic_block_size = block_size;
    }

    let stitched_block_size =
      self.frame.previously_consumed_block_size() + self.intrinsic_block_size;
    let block_size = resolver
      .block_size_for_fragment(Some(stitched_block_size), Some(self.inline_size))
      .unwrap_or(stitched_block_size);

    // Something solid to hang on to: a block size, a fragment before, or no way through.
    if self.bfc_block_offset.is_none()
      && (block_size != LayoutUnit::ZERO || self.frame.is_resuming())
    {
      self.resolve_here()?;
    }

    let is_self_collapsing = self.bfc_block_offset.is_none();

    if is_self_collapsing {
      self.is_pushed_by_floats |=
        space.forced_bfc_block_offset.is_some() && space.is_pushed_by_floats;
    } else {
      self.adjoining_object_types = AdjoiningObjectTypes::empty();
      // The last child's margins do not collapse through a block size that differs from the
      // content, or one the style fixes.
      if block_size != stitched_block_size
        || resolver
          .initial_block_size_for_fragment(None, Some(self.inline_size))
          .is_some()
      {
        end_margin_strut = MarginStrut::default();
      }
    }

    #[cfg(feature = "fragmentation")]
    self.end_page()?;

    let (block_size, intrinsic_block_size) = self
      .frame
      .finish_fragmentation(block_size, self.intrinsic_block_size)?;

    self.intrinsic_block_size = intrinsic_block_size;

    let content_offset = self.align_content(block_size, content_block_size);
    let mut result =
      LayoutResult::of_box(LogicalSize::new(self.inline_size, block_size), style, space);
    let inline_content = lines.map(|(items_data, (mut lines, marker))| {
      let mut layout = result.computed_layout(Point::default());
      layout.size.height = 0.0;
      let block = self.frame.tree.layout_box(self.frame.node);
      let containers = self
        .frame
        .tree
        .inline_containers_of(self.frame.tree.child_nodes(self.frame.node));
      let paints = space.cache_slot == CacheSlot::Layout && block.has_own_inline_content();
      InlineContent::from_lines(
        (items_data, &mut lines),
        marker,
        block,
        (layout, content_offset),
        (&containers, paints, self.inline_available_space()),
      )
    });

    #[cfg(feature = "fragmentation")]
    self.frame.builder.exclude_broken_sides(&mut result);

    if let Some(inline_content) = inline_content {
      // The out-of-flow boxes on no line go with the fragment that holds every line.
      let holds_every_line = !self.frame.is_resuming() && !self.frame.should_break();

      self.frame.give_children(&mut result);
      let candidates = self.frame.tree.finish_inline_content(
        self.frame.node,
        inline_content,
        (self.frame.fragment_index(), holds_every_line),
        &mut result,
        space,
        #[cfg(feature = "fragmentation")]
        self
          .frame
          .builder
          .breaks_out_of_flow_children(style)
          .then_some(&mut self.frame.builder),
      );

      self.frame.out_of_flow.extend(candidates);
    }
    self.frame.lay_out_out_of_flow(&mut result);

    if !space.is_new_formatting_context {
      result.exclusion_space = take(&mut self.exclusion_space).into_rc();
      result.lines_until_clamp = self.clamp.data.lines_until_clamp(true);
      result.line_clamp_after_layout_object = self.clamp.last_layout_object;
    }
    #[cfg(feature = "fragmentation")]
    {
      self.frame.builder.token.has_unpositioned_list_marker |= self.list_marker.is_some();
    }

    Ok(self.frame.finish(LayoutResult {
      intrinsic_block_size,
      bfc_line_offset: space.bfc_offset.line_offset,
      bfc_block_offset: self.bfc_block_offset.or(space.forced_bfc_block_offset),
      end_margin_strut,
      adjoining_object_types: self.adjoining_object_types,
      is_self_collapsing,
      is_pushed_by_floats: self.is_pushed_by_floats,
      first_baseline: self.first_baseline,
      last_baseline: self.last_baseline,
      use_last_baseline_for_inline_baseline: space.baseline_algorithm
        == BaselineAlgorithmType::InlineBlock,
      ..result
    }))
  }

  pub(super) fn grow_to(&mut self, block_end: LayoutUnit) {
    self.intrinsic_block_size = self.intrinsic_block_size.max(block_end);
  }

  /// Blink's `AlignBlockContent`, or `FinalizeTableCellLayout` for a cell: how far the content
  /// moves down in the box.
  fn align_content(
    &mut self,
    block_size: LayoutUnit,
    content_block_size: LayoutUnit,
  ) -> LayoutUnit {
    let free_space = block_size - content_block_size;
    let offset = if self.frame.is_resuming() {
      // A fragment after the first aligns nothing.
      LayoutUnit::ZERO
    } else if self.frame.space.is_table_cell {
      self.table_cell_content_offset(block_size)
    } else if self.centers_content() {
      free_space / 2
    } else if !self.frame.includes_block_end() {
      // Nor does a fragment before the block end.
      LayoutUnit::ZERO
    } else {
      Alignment::of_block_content(self.frame.style.align_content).offset(free_space)
    };

    if offset == LayoutUnit::ZERO {
      return offset;
    }

    let shift = Point::new(LayoutUnit::ZERO, offset);

    for child in &mut self.frame.children {
      child.location = child.location + shift;
    }
    for candidate in &mut self.frame.out_of_flow {
      *candidate = candidate.moved_by(shift);
    }
    self.first_baseline = self.first_baseline.map(|baseline| baseline + offset);
    self.last_baseline = self.last_baseline.map(|baseline| baseline + offset);
    offset
  }

  /// Blink's `AlignContentBlockCenter`, which `html.css` sets on a text field and a `<button>` as
  /// `-internal-align-content-block: center`: its content centers without regard to overflow.
  fn centers_content(&self) -> bool {
    let render_node = self.frame.tree.layout_box(self.frame.node);

    matches!(
      render_node.text_control,
      Some(TextControlBox::Host(TextControl::SingleLine { .. }))
    ) || render_node
      .node
      .as_ref()
      .is_some_and(|node| node.is_element(HtmlTag::Button))
  }

  /// Blink's `ClampIntrinsicBlockSize`: for a checkbox or radio button its theme's size, for a text
  /// control the content block size its attributes give, one line of its inner editor for a text
  /// field, and otherwise none from the content of a block-size-contained box.
  fn default_intrinsic_block_size(&self) -> Option<LayoutUnit> {
    let render_node = self.frame.tree.layout_box(self.frame.node);
    let content_size = if let Some(size) = default_checkable_size(&render_node.context) {
      size
    } else if let Some(TextControlBox::Host(control)) = render_node.text_control {
      control.default_block_size(&render_node.children().next()?.context)
    } else if self.frame.style.contains_block_size() {
      LayoutUnit::ZERO
    } else {
      return None;
    };

    Some(content_size + self.border_padding.block_sum())
  }

  /// Blink's `HasLineEvenIfEmpty`: a text field's inner editor with no value still takes a line,
  /// and a baseline on it.
  fn add_line_if_empty(&mut self) {
    let render_node = self.frame.tree.layout_box(self.frame.node);
    let Some(TextControlBox::InnerEditor(control @ TextControl::SingleLine { .. })) =
      render_node.text_control
    else {
      return;
    };

    if render_node.own_text().is_some_and(|text| !text.is_empty()) || self.frame.is_resuming() {
      return;
    }

    let context = &render_node.context;
    let block_start = self.border_padding.block_start;

    self.grow_to(block_start + control.default_block_size(context));
    if let Some(baseline) = baseline_for_empty_line(context, block_start) {
      self.first_baseline = Some(baseline);
      self.last_baseline = Some(baseline);
    }
  }

  /// The alignment part of Blink's `FinalizeTableCellLayout`.
  fn table_cell_content_offset(&mut self, block_size: LayoutUnit) -> LayoutUnit {
    let render_node = self.frame.tree.layout_box(self.frame.node);

    let alignment = Alignment::of_table_cell_content(&render_node.context.style);
    if alignment.is_none()
      && (self.first_baseline.is_none() || self.frame.style.applies_layout_containment())
    {
      self.first_baseline = Some(self.intrinsic_block_size - self.border_padding.block_end);
      self.last_baseline = self.first_baseline;
    }

    // Only in-flow content aligns: a cell holding out-of-flow boxes alone keeps them in place.
    Alignment::cell_content_offset(
      self.frame.space.table_cell_alignment_baseline,
      alignment,
      block_size - self.intrinsic_block_size,
      self
        .first_baseline
        .filter(|_| render_node.has_table_cell_content()),
    )
  }
}

/// Blink's `ApplyClearance`: whether what `space` clears moves `bfc_block_offset`.
pub(super) fn apply_clearance(space: &ConstraintSpace, bfc_block_offset: &mut LayoutUnit) -> bool {
  let moves = space.has_clearance_offset() && *bfc_block_offset < space.clearance_offset;

  if moves {
    *bfc_block_offset = space.clearance_offset;
  }
  moves
}
