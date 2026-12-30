//! The block fragmentation state of Blink's
//! [`BoxFragmentBuilder`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/box_fragment_builder.h),
//! for pages alone: no columns, column spanners, or repeated content.
//!
//! Follows Blink under the notice in LICENSE-CHROMIUM.

use std::{
  mem::{replace, take},
  rc::Rc,
};

use crate::{
  geometry::Point,
  layout::{
    block_break_token::{BlockBreakToken, OutOfFlowStart, PendingOutOfFlow},
    break_appeal::BreakAppeal,
    break_token::BreakToken,
    constraint_space::{BlockFragmentation, ConstraintSpace},
    fragmentation_layout_input::ChildBreakToken,
    fragmentation_utils::{fragment_index, is_break_inside},
    inline::inline_break_token::InlineBreakToken,
    layout_result::{BreakInfo, LayoutResult, LayoutStatus, StaticPosition},
    layout_style::LayoutStyle,
    logical_rect::LogicalBoxStrut,
    tree::BoxId,
  },
  layout_unit::LayoutUnit,
  style::{BoxDecorationBreak, BreakBetween, BreakInside, Overflow, PageName},
};

/// Blink's `BoxFragmentBuilder` as block fragmentation reads and writes it.
#[derive(Debug, Clone)]
pub(crate) struct BoxFragmentBuilder<'t> {
  /// The space's fragmentation fields.
  pub(crate) block_fragmentation: Option<BlockFragmentation>,
  pub(crate) propagates_break_values: bool,
  space_page_name: PageName,
  pub(crate) box_decoration_break: BoxDecorationBreak,
  break_inside: BreakInside,
  /// Whether the result keeps the break values, as Blink's `LayoutResult` does when its space
  /// propagates them and the box applies no layout containment.
  keeps_break_values: bool,
  /// Blink's `BorderScrollbarPadding`, which a resumed or broken fragment clears.
  pub(crate) border_padding: LogicalBoxStrut,
  /// Blink's `PreviousBreakToken`: where this fragment resumes the box.
  pub(crate) previous_break_token: ChildBreakToken<'t>,
  /// Where the next fragment resumes the box, once [`Self::should_break`].
  pub(crate) token: BlockBreakToken,
  /// What the box's layout result tells its container about breaking.
  pub(crate) info: BreakInfo,
  /// The break tokens of the out-of-flow boxes, which go before the others as Blink sorts them first.
  out_of_flow_break_tokens: Vec<BreakToken>,
  /// Positioned children found in this fragment that start beyond its end.
  starts: Vec<OutOfFlowStart>,
  /// Placement order for the next positioned child this containing block discovers.
  next_order: usize,
  /// The break token of the last line added, where the lines resume.
  last_inline_break_token: Option<InlineBreakToken>,
  /// Blink's `HasInflowChildBreakInside`.
  pub(crate) has_inflow_child_break_inside: bool,
  pub(crate) did_break_self: bool,
  /// Blink's `has_subsequent_children_`: a grid's items start on a later page, though it inserted
  /// no break before them.
  pub(crate) has_subsequent_children: bool,
  /// Blink's `HasNonVisibleBlockOverflow` of the builder's node.
  pub(crate) has_non_visible_block_overflow: bool,
  pub(crate) is_known_to_fit_in_fragmentainer: bool,
  pub(crate) should_clone_box_end_decorations: bool,
  pub(crate) should_prevent_break_before_block_end_decorations: bool,
  /// The fragments whose cloned block-start and block-end decorations the box's size counts,
  /// this one included: one unless they clone after a break inside.
  pub(crate) cloned_decorations_fragment_count: i32,
  pub(crate) requires_content_before_breaking: bool,
  /// Blink's `FragmentsTotalBlockSize`: the box's block size as if it did not fragment.
  pub(crate) fragments_total_block_size: LayoutUnit,
  /// Blink's `FragmentBlockSize`: this fragment's block size.
  pub(crate) fragment_block_size: LayoutUnit,
  /// How far the children reach for breaking.
  children_block_end: LayoutUnit,
  /// Blink's `LineCount`: the non-empty lines added.
  pub(crate) line_count: usize,
  /// Blink's `SidesToInclude` on the block start and end.
  pub(crate) includes_block_start: bool,
  pub(crate) includes_block_end: bool,
  /// Blink's `HasFragmentainerBreak` of a new formatting context's exclusion space: a float in it
  /// broke before or inside.
  pub(crate) has_float_break: bool,
}

/// Which flow a child is in, as Blink's `PropagateBreakInfo` tells them apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChildFlow {
  InFlow,
  Float,
  OutOfFlow,
}

impl ChildFlow {
  fn of(style: &LayoutStyle) -> Self {
    if style.is_out_of_flow() {
      Self::OutOfFlow
    } else if style.is_floating() {
      Self::Float
    } else {
      Self::InFlow
    }
  }
}

impl<'t> BoxFragmentBuilder<'t> {
  /// A builder for `node`, a box of `style` laid out in `space`, resuming at
  /// `previous_break_token`.
  pub(crate) fn new(
    node: BoxId,
    space: &ConstraintSpace,
    style: &LayoutStyle,
    previous_break_token: ChildBreakToken<'t>,
  ) -> Self {
    let propagates_break_values = space.should_propagate_child_break_values;

    Self {
      block_fragmentation: space.block_fragmentation,
      propagates_break_values,
      space_page_name: space.page_name.clone(),
      box_decoration_break: style.breaks.box_decoration_break,
      break_inside: style.breaks.break_inside,
      keeps_break_values: propagates_break_values && !style.applies_layout_containment(),
      border_padding: LogicalBoxStrut::default(),
      previous_break_token,
      token: BlockBreakToken::new(node),
      info: BreakInfo::default(),
      out_of_flow_break_tokens: Vec::new(),
      starts: Vec::new(),
      next_order: previous_break_token
        .and_then(|t| t.pending_oof.as_ref())
        .map_or(0, |p| p.next_order),
      last_inline_break_token: None,
      has_inflow_child_break_inside: false,
      did_break_self: false,
      has_subsequent_children: false,
      has_non_visible_block_overflow: false,
      is_known_to_fit_in_fragmentainer: false,
      should_clone_box_end_decorations: false,
      should_prevent_break_before_block_end_decorations: false,
      cloned_decorations_fragment_count: 1,
      requires_content_before_breaking: space
        .block_fragmentation
        .is_some_and(|fragmentation| fragmentation.requires_content_before_breaking),
      fragments_total_block_size: LayoutUnit::ZERO,
      fragment_block_size: LayoutUnit::ZERO,
      children_block_end: LayoutUnit::ZERO,
      line_count: 0,
      includes_block_start: true,
      includes_block_end: true,
      has_float_break: false,
    }
  }

  /// Blink's `HasBlockFragmentation` of the builder's space.
  pub(crate) fn has_block_fragmentation(&self) -> bool {
    self.block_fragmentation.is_some()
  }

  /// Blink's `MinBreakAppeal` of the builder's space.
  pub(crate) fn min_break_appeal(&self) -> BreakAppeal {
    self
      .block_fragmentation
      .map_or(BreakAppeal::LastResort, |fragmentation| {
        fragmentation.min_break_appeal
      })
  }

  /// The break token this fragment starts at.
  pub(crate) fn previous(&self) -> Option<&'t BlockBreakToken> {
    self.previous_break_token.map(Rc::as_ref)
  }

  /// [`Self::previous`] of a box that made a fragment before.
  pub(crate) fn resumed(&self) -> Option<&'t BlockBreakToken> {
    self.previous().filter(|token| !token.is_break_before)
  }

  /// Whether an earlier fragment ended the box, so only what overflows it resumes.
  pub(crate) fn is_past_block_end(&self) -> bool {
    self.previous().is_some_and(|token| token.is_at_block_end)
  }

  /// Blink's `InvolvedInBlockFragmentation`.
  pub(crate) fn involved_in_block_fragmentation(&self) -> bool {
    self.has_block_fragmentation() || self.previous_break_token.is_some()
  }

  /// Blink's `ClampBreakAppeal`.
  pub(crate) fn clamp_break_appeal(&mut self, appeal: BreakAppeal) {
    self.info.break_appeal = self.info.break_appeal.min(appeal);
  }

  /// Blink's `JoinedBreakBetweenValue`.
  pub(crate) fn joined_break_between_value(&self, break_before: BreakBetween) -> BreakBetween {
    self.info.final_break_after.join(break_before)
  }

  /// Blink's `AddBreakBeforeChild`, for an inflow block child or, as `None`, the inline content.
  pub(crate) fn add_break_before_child(
    &mut self,
    child: Option<BoxId>,
    appeal: BreakAppeal,
    is_forced_break: bool,
  ) {
    self.has_inflow_child_break_inside = true;
    if !is_forced_break {
      self.clamp_break_appeal(appeal);
    }
    if let Some(child) = child {
      self.add_break_token_before(child, is_forced_break);
      return;
    }

    self.info.has_forced_break |= is_forced_break;
    // The lines resume where the last one added broke, or where this fragment resumed them.
    if self.last_inline_break_token.is_none() {
      let resumed = self
        .previous()
        .and_then(|token| match token.child_break_tokens.last() {
          Some(BreakToken::Inline(token)) => Some(token.clone()),
          _ => None,
        });

      self.last_inline_break_token = Some(resumed.unwrap_or_default());
    }
  }

  /// Blink's `AddBreakToken`: a break before `node`, which the next fragment resumes at.
  pub(crate) fn add_break_token_before(&mut self, node: BoxId, is_forced_break: bool) {
    self.info.has_forced_break |= is_forced_break;
    self
      .token
      .child_break_tokens
      .push(BlockBreakToken::break_before(node, is_forced_break).into());
  }

  /// The box's block size from its first fragment to the end of this one, `block_size` tall.
  pub(crate) fn stitched_block_size(&self, block_size: LayoutUnit) -> LayoutUnit {
    if self.involved_in_block_fragmentation() {
      self.fragments_total_block_size
    } else {
      block_size
    }
  }

  /// Whether the out-of-flow boxes of a box styled `style` break across its fragments, which a
  /// clipped box that ends here avoids, as Blink's `DisableFurtherFragmentation` does.
  pub(crate) fn breaks_out_of_flow_children(&self, style: &LayoutStyle) -> bool {
    self.involved_in_block_fragmentation()
      && (style.overflow.y == Overflow::Visible || self.should_break())
  }

  /// The breaking part of Blink's `AddResult` for a child of `child_style` laid out as `result` at
  /// `block_offset`.
  pub(crate) fn add_result(
    &mut self,
    child_style: &LayoutStyle,
    result: &LayoutResult,
    block_offset: LayoutUnit,
  ) {
    if self.has_block_fragmentation()
      && let Some(token) = &result.break_info.break_token
    {
      self.resume_child(token);
    }
    self.propagate_result(child_style, result, block_offset);
  }

  /// The break data Blink's `AddResult` propagates from a child of `child_style` laid out as
  /// `result` at `block_offset`, and its break values wherever the space propagates them.
  pub(crate) fn propagate_result(
    &mut self,
    child_style: &LayoutStyle,
    result: &LayoutResult,
    block_offset: LayoutUnit,
  ) {
    if self.has_block_fragmentation() {
      self.propagate_break_info(result, block_offset, ChildFlow::of(child_style));
    }
    if self.propagates_break_values {
      self.propagate_child_break_values(result, child_style);
    }
  }

  /// Blink's `AddBreakToken` for a line's block-in-inline that resumes in a parallel flow.
  pub(crate) fn add_parallel_flow_break_token(&mut self, token: InlineBreakToken) {
    self
      .token
      .child_break_tokens
      .push(BreakToken::Inline(token));
  }

  pub(crate) fn resume_child(&mut self, token: &Rc<BlockBreakToken>) {
    self
      .token
      .child_break_tokens
      .push(BreakToken::Block(Rc::clone(token)));
  }

  /// Blink's `FragmentBuilder::PropagateFromFragment` collecting a line's break token: the lines
  /// resume after `break_token`, none after the last line.
  pub(crate) fn add_line(&mut self, break_token: Option<InlineBreakToken>, is_empty: bool) {
    self.last_inline_break_token = break_token;
    self.line_count += usize::from(!is_empty);
  }

  /// Blink's `PropagateBreakInfo` for a child `result` at `block_offset`.
  fn propagate_break_info(
    &mut self,
    result: &LayoutResult,
    block_offset: LayoutUnit,
    flow: ChildFlow,
  ) {
    let info = &result.break_info;
    let token = info.break_token.as_deref();

    self.children_block_end = self
      .children_block_end
      .max(block_offset + result.block_size_for_fragmentation());
    self.info.is_block_size_for_fragmentation_clamped |= info
      .is_block_size_for_fragmentation_clamped
      && self
        .block_fragmentation
        .is_some_and(|fragmentation| fragmentation.requires_content_before_breaking);
    self.info.has_forced_break |= info.has_forced_break;

    if is_break_inside(token) && flow != ChildFlow::OutOfFlow {
      self.clamp_break_appeal(info.appeal_inside());
    }
    if flow == ChildFlow::InFlow {
      self.requires_content_before_breaking = false;
      if token.is_none_or(|token| !token.is_at_block_end) {
        self.reserve_space_past_child(block_offset + result.size.block_size);
        self.has_inflow_child_break_inside |= is_break_inside(token);
      }
    }
  }

  /// Blink's `PropagateChildBreakValues` for a block child of `style` laid out as `result`.
  pub(crate) fn propagate_child_break_values(
    &mut self,
    result: &LayoutResult,
    style: &LayoutStyle,
  ) {
    let info = &result.break_info;

    // Blink's `FragmentedOofInCb` resumes a box only for the out-of-flow boxes that run on past
    // its content, and applies its break values there again. Chrome lays those boxes out in the
    // pages themselves, which leaves no such layout.
    if result.status != LayoutStatus::Success
      || ChildFlow::of(style) != ChildFlow::InFlow
      || info.resumes_out_of_flow_alone
    {
      return;
    }

    let break_before = info
      .initial_break_before
      .unwrap_or_default()
      .join(style.breaks.break_before);

    self.info.initial_break_before.get_or_insert(break_before);
    self.info.final_break_after = info.final_break_after.join(style.breaks.break_after);

    // Blink's `SetPageNameIfNeeded`.
    if !self.info.propagated_page_name.is_named() {
      self.info.propagated_page_name = self.page_name_for_child_fragment(result, style).clone();
    }
  }

  /// Blink's `PageNameForChildFragment`: the named page of a child of `style` laid out as
  /// `result`.
  pub(crate) fn page_name_for_child_fragment<'a>(
    &'a self,
    result: &'a LayoutResult,
    style: &'a LayoutStyle,
  ) -> &'a PageName {
    [&result.break_info.propagated_page_name, &style.breaks.page]
      .into_iter()
      .find(|name| name.is_named())
      .unwrap_or(&self.space_page_name)
  }

  /// Blink's `PageName` of the builder, or of its space before a child names one.
  pub(crate) fn current_page_name(&self) -> &PageName {
    if self.info.propagated_page_name.is_named() {
      &self.info.propagated_page_name
    } else {
      &self.space_page_name
    }
  }

  /// Blink's check in `AddChild` that a child in the same flow ending at `block_end` reaches past
  /// the page, which moves the content after it below. Like Blink's, it checks only the offset, so
  /// any line that overflows counts, not just one with monolithic content.
  pub(crate) fn reserve_space_past_child(&mut self, block_end: LayoutUnit) {
    self.reserve_space_for_monolithic_overflow(block_end - self.fragmentainer_space_left(false));
  }

  /// Blink's `ReserveSpaceForMonolithicOverflow`, for an `overflow` above zero.
  pub(crate) fn reserve_space_for_monolithic_overflow(&mut self, overflow: LayoutUnit) {
    self.token.monolithic_overflow = self.token.monolithic_overflow.max(overflow);
  }

  fn has_out_of_flow_break(&self) -> bool {
    !self.out_of_flow_break_tokens.is_empty()
      || !self.starts.is_empty()
      || self.token.pending_oof.is_some()
  }

  pub(crate) fn out_of_flow_order(&mut self, order: Option<usize>) -> usize {
    let order = order.unwrap_or(self.next_order);
    self.next_order = self.next_order.max(order + 1);
    order
  }

  /// Blink's `HasInsertedChildBreak`.
  pub(crate) fn has_inserted_child_break(&self) -> bool {
    !self.token.child_break_tokens.is_empty() || self.has_out_of_flow_break()
  }

  /// Blink's check in `LayoutCandidates` that an out-of-flow `node` at `offset` starts past the end
  /// of this fragment: it breaks before the box.
  pub(crate) fn breaks_before_out_of_flow(
    &mut self,
    node: BoxId,
    offset: Point<LayoutUnit>,
    order: usize,
  ) -> bool {
    let block_overflow = offset.y - self.fragmentainer_space_left(true);
    let breaks = self.has_block_fragmentation() && block_overflow > LayoutUnit::ZERO;

    if breaks {
      self.starts.push(OutOfFlowStart {
        node,
        offset: Point::new(offset.x, block_overflow),
        order,
      });
    }
    breaks
  }

  /// Holds the out-of-flow box `node` back to this box's last fragment with a break before it.
  pub(crate) fn holds_out_of_flow(
    &mut self,
    node: BoxId,
    mut static_position: StaticPosition,
    order: usize,
  ) {
    static_position.offset.y += self.previously_consumed_block_size();
    self.out_of_flow_break_tokens.push(
      BlockBreakToken {
        held_static_position: Some(static_position),
        oof_order: Some(order),
        ..BlockBreakToken::break_before(node, false)
      }
      .into(),
    );
  }

  /// The block fragmentation part of Blink's `AddResult` for an out-of-flow box laid out as
  /// `result` at `offset`, and the clamp `LayoutCandidates` makes after it.
  pub(crate) fn add_out_of_flow_result(
    &mut self,
    result: &LayoutResult,
    offset: Point<LayoutUnit>,
    order: usize,
  ) {
    if self.has_block_fragmentation() {
      // The next fragment cannot work out the inline offset again from a static position.
      if let Some(token) = &result.break_info.break_token {
        self.out_of_flow_break_tokens.push(
          BlockBreakToken {
            oof_start_offset: Point::new(offset.x, LayoutUnit::ZERO),
            oof_order: Some(order),
            ..(**token).clone()
          }
          .into(),
        );
      }
      self.propagate_break_info(result, offset.y, ChildFlow::OutOfFlow);
    }
    // The box overflows the page, but stays on it with a container whose block size fits.
    self.info.is_block_size_for_fragmentation_clamped |= self.requires_content_before_breaking
      && result.block_size_for_fragmentation() > self.fragmentainer_space_left(true);
  }

  /// Blink's `ShouldBreakInsideForContent`.
  pub(crate) fn should_break_inside_for_content(&self) -> bool {
    self.has_out_of_flow_break() || self.should_break_inside_for_inflow_content()
  }

  fn should_break_inside_for_inflow_content(&self) -> bool {
    !self.token.child_break_tokens.is_empty()
      || self.last_inline_break_token.is_some()
      || self.token.monolithic_overflow > LayoutUnit::ZERO
      || self.has_subsequent_children
  }

  /// Whether the containing block continues before considering its positioned descendants.
  pub(crate) fn breaks_in_flow(&self) -> bool {
    self.did_break_self || self.should_break_inside_for_inflow_content()
  }

  /// Blink's `ShouldBreak`.
  pub(crate) fn should_break(&self) -> bool {
    self.did_break_self || self.should_break_inside_for_content()
  }

  fn clones_decorations(&self) -> bool {
    self.box_decoration_break == BoxDecorationBreak::Clone
  }

  /// Blink's `FragmentainerCapacity`, clamped as css-break-3 §4.4 makes a page take at least one
  /// pixel of content.
  pub(crate) fn fragmentainer_capacity(&self, is_for_children: bool) -> Option<LayoutUnit> {
    let mut size = self.block_fragmentation?.fragmentainer_block_size;
    let mut minimum = LayoutUnit::from_int(1);

    if is_for_children && self.clones_decorations() {
      size -= self.border_padding.block_start;
      if self.should_clone_box_end_decorations {
        size -= self.border_padding.block_end;
      }
    } else if !is_for_children && self.should_clone_box_end_decorations {
      minimum += self.border_padding.block_sum();
    }
    Some(size.max(minimum))
  }

  /// Blink's `FragmentainerOffset`.
  pub(crate) fn fragmentainer_offset(&self, is_for_children: bool) -> LayoutUnit {
    let Some(fragmentation) = self.block_fragmentation else {
      return LayoutUnit::ZERO;
    };
    let mut offset = fragmentation.fragmentainer_offset;

    // A child at the content edge of a cloned box starts the page, as far as breaking goes.
    if is_for_children && self.clones_decorations() && !self.is_past_block_end() {
      offset -= self.border_padding.block_start;
    }
    offset
  }

  /// Blink's `FragmentainerSpaceLeft`, the page's block size outside a fragmentation context.
  pub(crate) fn fragmentainer_space_left(&self, is_for_children: bool) -> LayoutUnit {
    self
      .fragmentainer_capacity(is_for_children)
      .map_or(LayoutUnit::MAX, |capacity| {
        (capacity - self.fragmentainer_offset(is_for_children)).clamp_negative_to_zero()
      })
  }

  /// Blink's `BlockBreakToken::Create`: where the box resumes, once [`Self::should_break`].
  pub(crate) fn create_break_token(&mut self) -> BlockBreakToken {
    let breaks_for_out_of_flow_alone = self.breaks_for_out_of_flow_alone();
    let node = self.token.node;
    let mut token = replace(&mut self.token, BlockBreakToken::new(node));
    let mut child_break_tokens = take(&mut self.out_of_flow_break_tokens);

    if !self.starts.is_empty() || token.pending_oof.is_some() {
      let pending = Rc::make_mut(
        token
          .pending_oof
          .get_or_insert_with(|| Rc::new(PendingOutOfFlow::default())),
      );
      pending.next_order = self.next_order;
      pending.add(take(&mut self.starts));
    }
    child_break_tokens.append(&mut token.child_break_tokens);
    child_break_tokens.extend(self.last_inline_break_token.take().map(BreakToken::Inline));
    token.child_break_tokens = child_break_tokens;
    token.breaks_for_out_of_flow_alone = breaks_for_out_of_flow_alone;
    token
  }

  /// Blink's `BorderPadding` from the box's `border_padding`: the block size resolves with the
  /// block-start and block-end decorations of every fragment so far when they clone.
  pub(crate) fn border_padding_for_size(
    &self,
    mut border_padding: LogicalBoxStrut,
  ) -> LogicalBoxStrut {
    border_padding.block_start =
      border_padding.block_start * self.cloned_decorations_fragment_count;
    border_padding.block_end = border_padding.block_end * self.cloned_decorations_fragment_count;
    border_padding
  }

  /// Blink's `LastChildBreakToken`: the break token of the last child that broke.
  pub(crate) fn last_child_break_token(&self) -> Option<&BlockBreakToken> {
    match self.token.child_break_tokens.last()? {
      BreakToken::Block(token) => Some(token),
      BreakToken::Inline(_) => None,
    }
  }

  /// Blink's `ClonedBlockStartDecoration`: the block-start border and padding a resumed fragment
  /// repeats when its decorations clone.
  pub(crate) fn cloned_block_start_decoration(&self) -> LayoutUnit {
    if self.clones_decorations() && is_break_inside(self.previous()) && !self.is_past_block_end() {
      self.border_padding.block_start
    } else {
      LayoutUnit::ZERO
    }
  }

  /// Blink's `ShouldCloneBlockStartBorderPadding`.
  pub(crate) fn should_clone_block_start_border_padding(&self) -> bool {
    self.clones_decorations()
      && self.previous().is_none_or(|token| {
        !token.is_at_block_end
          && (token.monolithic_overflow <= LayoutUnit::ZERO
            || self.fragmentainer_space_left(false) >= self.border_padding.block_sum())
      })
  }

  /// Blink's `ConsumedBlockSize` of the incoming break token.
  pub(crate) fn previously_consumed_block_size(&self) -> LayoutUnit {
    self
      .resumed()
      .map_or(LayoutUnit::ZERO, |token| token.consumed_block_size)
  }

  /// Blink's `ShouldIncludeBlockEndBorderPadding`, for a box that establishes a new formatting
  /// context when `is_new_formatting_context`.
  pub(crate) fn should_include_block_end_border_padding(
    &self,
    is_new_formatting_context: bool,
  ) -> bool {
    !self.is_past_block_end()
      && (!self.should_break_inside_for_content()
        || self.is_known_to_fit_in_fragmentainer
        || self.should_clone_box_end_decorations
        || !(is_new_formatting_context || self.has_inflow_child_break_inside))
  }

  /// Blink's `SidesToInclude`: a fragment's border and padding on the side a break cut, which
  /// layout left out, are none in `result` either, so they paint nowhere.
  pub(crate) fn exclude_broken_sides(&self, result: &mut LayoutResult) {
    if !self.includes_block_start {
      result.border.top = 0.0;
      result.padding.top = 0.0;
    }
    if !self.includes_block_end {
      result.border.bottom = 0.0;
      result.padding.bottom = 0.0;
    }
  }

  /// What the box's layout result tells its container about breaking: the break token where it
  /// resumes, once it breaks.
  pub(crate) fn finish_break_info(&mut self) -> BreakInfo {
    let mut info = take(&mut self.info);

    if !self.keeps_break_values {
      info.initial_break_before = None;
      info.final_break_after = BreakBetween::Auto;
    }
    info.fragment_index = fragment_index(self.previous());

    if !self.has_block_fragmentation() {
      return BreakInfo {
        initial_break_before: info.initial_break_before,
        final_break_after: info.final_break_after,
        is_first_for_node: info.is_first_for_node,
        fragment_index: info.fragment_index,
        ..BreakInfo::default()
      };
    }

    // Breaking early inside a box that fits starts a parallel flow, which honors no break
    // avoidance after it.
    if self.is_known_to_fit_in_fragmentainer {
      info.early_break = None;
    }
    // Blink's adjustments in `ToBoxFragment`: the fragment's border box alone where the box clips
    // its block overflow or must stay on this page, else it and the children's reach.
    info.block_size_for_fragmentation = Some(
      if self.has_non_visible_block_overflow || info.is_block_size_for_fragmentation_clamped {
        self.fragment_block_size
      } else {
        self.children_block_end.max(self.fragment_block_size)
      },
    );
    info.resumes_out_of_flow_alone = self
      .previous()
      .is_some_and(|token| token.breaks_for_out_of_flow_alone);
    info.avoids_break_inside =
      self.break_inside.avoids_page_break() && !self.breaks_for_out_of_flow_alone();
    info.break_token = self
      .should_break()
      .then(|| Rc::new(self.create_break_token()));
    info
  }

  /// Whether the box breaks only to resume out-of-flow boxes past its in-flow content. Chrome lays
  /// those out in the pages themselves, which leaves no break inside the box to avoid. Blink's
  /// `FragmentedOofInCb`, which this layout follows otherwise, still counts that break.
  fn breaks_for_out_of_flow_alone(&self) -> bool {
    self.has_out_of_flow_break()
      && !self.did_break_self
      && !self.should_break_inside_for_inflow_content()
  }
}
