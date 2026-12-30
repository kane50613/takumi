//! What every box layout algorithm shares, as Blink's
//! [`LayoutAlgorithm`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/layout_algorithm.h)
//! with its `BoxFragmentBuilder`: the box, the children placed so far, and how the box breaks over
//! pages. An algorithm holds a frame and adds only how it places its children.
//!
//! Follows Blink under the notice in LICENSE-CHROMIUM.

#[cfg(not(feature = "fragmentation"))]
use std::{
  iter::{Repeat, Zip, repeat},
  marker::PhantomData,
  ops::Range,
};
use std::{mem::take, rc::Rc};

#[cfg(feature = "fragmentation")]
use crate::layout::{
  box_fragment_builder::BoxFragmentBuilder,
  break_appeal::BreakAppeal,
  break_token_algorithm_data::BreakTokenAlgorithmData,
  fragmentation_utils::{
    BlockChildIterator, FragmentationChild, fragment_index, fragmentation_layout_input_for_child,
    is_break_inside,
  },
};
use crate::{
  geometry::Point,
  layout::{
    constraint_space::{CacheSlot, ConstraintSpace},
    fragmentation_layout_input::{ChildBreakToken, FragmentationLayoutInput},
    layout_result::{LayoutResult, LayoutStatus, OutOfFlowCandidate, PlacedChild},
    layout_style::LayoutStyle,
    logical_rect::LogicalBoxStrut,
    tree::{BoxId, LayoutTree},
  },
  layout_unit::LayoutUnit,
};

/// The children a fragment lays out, by index, with the tokens they resume at.
#[cfg(feature = "fragmentation")]
pub(crate) type ChildEntries<'t> = BlockChildIterator<'t>;
#[cfg(not(feature = "fragmentation"))]
pub(crate) type ChildEntries<'t> = Zip<Range<usize>, Repeat<ChildBreakToken<'t>>>;

/// One layout of one box in one space.
pub(crate) struct LayoutFrame<'t, 'r> {
  pub(crate) tree: &'t mut LayoutTree<'r>,
  pub(crate) node: BoxId,
  pub(crate) space: &'t ConstraintSpace,
  pub(crate) style: &'r LayoutStyle,
  #[cfg_attr(not(feature = "fragmentation"), allow(dead_code))]
  pub(crate) input: &'t FragmentationLayoutInput<'t>,
  pub(crate) children: Vec<PlacedChild>,
  /// The out-of-flow boxes found so far, for this box or one around it to lay out.
  pub(crate) out_of_flow: Vec<OutOfFlowCandidate>,
  #[cfg(feature = "fragmentation")]
  pub(crate) builder: Box<BoxFragmentBuilder<'t>>,
}

impl<'t, 'r> LayoutFrame<'t, 'r> {
  pub(crate) fn new(
    tree: &'t mut LayoutTree<'r>,
    node: BoxId,
    space: &'t ConstraintSpace,
    input: &'t FragmentationLayoutInput<'t>,
  ) -> Self {
    let style = tree.layout_style(node);

    Self {
      #[cfg(feature = "fragmentation")]
      builder: Box::new(BoxFragmentBuilder::new(
        node,
        space,
        style,
        input.break_token,
      )),
      tree,
      node,
      space,
      style,
      input,
      children: Vec::new(),
      out_of_flow: Vec::new(),
    }
  }

  /// Lays `node` out with `attempt`, again for as long as an attempt ends in a status that asks for
  /// it, as Blink's `RelayoutAndBreakEarlier` and `RelayoutWithoutFragmentation` do.
  pub(crate) fn lay_out(
    tree: &mut LayoutTree<'r>,
    node: BoxId,
    space: &ConstraintSpace,
    input: &FragmentationLayoutInput<'_>,
    mut attempt: impl FnMut(LayoutFrame<'_, 'r>) -> LayoutResult,
  ) -> LayoutResult {
    let result = attempt(LayoutFrame::new(tree, node, space, input));

    #[cfg(feature = "fragmentation")]
    if result.status != LayoutStatus::Success {
      return Self::retry(tree, node, space, input, attempt, result);
    }
    result
  }

  /// Keep the alternate space and break point off the stack during the first attempt.
  #[cfg(feature = "fragmentation")]
  #[inline(never)]
  fn retry(
    tree: &mut LayoutTree<'r>,
    node: BoxId,
    space: &ConstraintSpace,
    input: &FragmentationLayoutInput<'_>,
    mut attempt: impl FnMut(LayoutFrame<'_, 'r>) -> LayoutResult,
    mut result: LayoutResult,
  ) -> LayoutResult {
    let mut unfragmented = None;
    // What an attempt left to honor instead of the breakpoint of `input`.
    let mut early_break = None;

    loop {
      match (result.status, result.break_info.early_break.take()) {
        (LayoutStatus::NeedsEarlierBreak, Some(found)) => {
          early_break = Some(Some(found));
        }
        (LayoutStatus::DisableFragmentation, _) => {
          unfragmented = Some(space.without_fragmentation());
          early_break = Some(None);
        }
        (
          LayoutStatus::NeedsRelayoutWithRowCrossSizeChanges
          | LayoutStatus::NeedsRelayoutAsLastTableBox,
          _,
        ) => {}
        (_, found) => {
          result.break_info.early_break = found;
          return result;
        }
      }
      result = attempt(LayoutFrame::new(
        tree,
        node,
        unfragmented.as_ref().unwrap_or(space),
        &FragmentationLayoutInput {
          early_break: early_break
            .as_ref()
            .map_or(input.early_break, Option::as_deref),
          ..*input
        },
      ));
    }
  }

  /// Whether this layout places its children, rather than measuring the box.
  pub(crate) fn places_children(&self) -> bool {
    self.space.cache_slot == CacheSlot::Layout
  }

  /// Blink's `AddResult`: takes in `node` laid out as `result`, resumed at `token`, at `location`.
  pub(crate) fn place(
    &mut self,
    node: BoxId,
    token: ChildBreakToken<'_>,
    location: Point<LayoutUnit>,
    result: Rc<LayoutResult>,
  ) {
    self.place_moved(
      node,
      token,
      location,
      Point::new(LayoutUnit::ZERO, LayoutUnit::ZERO),
      result,
    );
  }

  /// [`Self::place`] for a child that `position: relative` moves by `relative_offset`, which
  /// breaking does not see.
  pub(crate) fn place_moved(
    &mut self,
    node: BoxId,
    token: ChildBreakToken<'_>,
    location: Point<LayoutUnit>,
    relative_offset: Point<LayoutUnit>,
    result: Rc<LayoutResult>,
  ) {
    let mut child = PlacedChild {
      node,
      fragment_index: Self::child_fragment_index(token),
      location,
      result,
    };

    self.take_in_breaks(&child);
    child.location = location + relative_offset;
    self.take_in_out_of_flow(&child);
    if self.places_children() {
      self.children.push(child);
    }
  }

  /// Takes in what `child` tells this box about breaking, and its out-of-flow boxes.
  pub(crate) fn take_in(&mut self, child: &PlacedChild) {
    self.take_in_breaks(child);
    self.take_in_out_of_flow(child);
  }

  #[cfg_attr(not(feature = "fragmentation"), allow(unused_variables))]
  fn take_in_breaks(&mut self, child: &PlacedChild) {
    #[cfg(feature = "fragmentation")]
    self.builder.add_result(
      self.tree.layout_style(child.node),
      &child.result,
      child.location.y,
    );
  }

  fn take_in_out_of_flow(&mut self, child: &PlacedChild) {
    self
      .out_of_flow
      .extend(child.result.out_of_flow_moved_by(child.location));
  }

  /// Lays out the out-of-flow boxes this box contains, once `result` has its size, and gives it the
  /// placed children with them after.
  pub(crate) fn lay_out_out_of_flow(&mut self, result: &mut LayoutResult) {
    self.give_children(result);
    self.out_of_flow = self.tree.lay_out_container_out_of_flow(
      (self.node, self.fragment_index()),
      self.style,
      result,
      self.space,
      take(&mut self.out_of_flow),
      #[cfg(feature = "fragmentation")]
      &mut self.builder,
    );
  }

  /// Gives `result` the children placed since the last time.
  pub(crate) fn give_children(&mut self, result: &mut LayoutResult) {
    if !self.children.is_empty() {
      result.children = take(&mut self.children);
    }
  }

  /// Gives `result` the placed children, the out-of-flow boxes left over, and how the box broke.
  pub(crate) fn finish(&mut self, mut result: LayoutResult) -> LayoutResult {
    self.give_children(&mut result);
    result.out_of_flow = take(&mut self.out_of_flow);
    #[cfg(feature = "fragmentation")]
    {
      result.break_info = self.builder.finish_break_info();
      self.builder.exclude_broken_sides(&mut result);
    }
    result
  }

  /// A layout that ended with `status`, and the breakpoint it found to go back to.
  pub(crate) fn failed(&mut self, status: LayoutStatus) -> LayoutResult {
    #[cfg_attr(not(feature = "fragmentation"), allow(unused_mut))]
    let mut result = LayoutResult::failed(status);

    #[cfg(feature = "fragmentation")]
    {
      result.break_info.early_break = self.builder.info.early_break.take();
    }
    result
  }
}

/// How the box breaks over pages.
#[cfg(feature = "fragmentation")]
impl<'t> LayoutFrame<'t, '_> {
  /// Starts the fragment of a box `inline_size` wide: whether it leaves its block-start border and
  /// padding out.
  pub(crate) fn begin(&mut self, border_padding: LogicalBoxStrut, inline_size: LayoutUnit) -> bool {
    self.builder.border_padding = border_padding;

    let leaves_block_start_out = self.builder.set_up(self.space, self.style, inline_size);

    self.out_of_flow = self.tree.resumed_out_of_flow(&self.builder);
    leaves_block_start_out
  }

  pub(crate) fn involved_in_block_fragmentation(&self) -> bool {
    self.builder.involved_in_block_fragmentation()
  }

  /// Whether an earlier fragment of the box broke inside it.
  pub(crate) fn is_resuming(&self) -> bool {
    is_break_inside(self.input.break_token.map(Rc::as_ref))
  }

  /// Whether the box goes on in a later fragment.
  pub(crate) fn should_break(&self) -> bool {
    self.builder.should_break()
  }

  /// Whether a list item has its outside marker to place, as it does until a fragment did.
  pub(crate) fn has_list_marker_to_place(&self) -> bool {
    self
      .input
      .break_token
      .is_none_or(|token| !is_break_inside(Some(token)) || token.has_unpositioned_list_marker)
  }

  pub(crate) fn fragment_index(&self) -> usize {
    Self::child_fragment_index(self.input.break_token)
  }

  pub(crate) fn previously_consumed_block_size(&self) -> LayoutUnit {
    self.builder.previously_consumed_block_size()
  }

  /// `border_padding` with the cloned decorations of every fragment so far, as Blink's
  /// `BorderPadding` counts them.
  pub(crate) fn border_padding_for_size(&self, border_padding: LogicalBoxStrut) -> LogicalBoxStrut {
    self.builder.border_padding_for_size(border_padding)
  }

  /// Blink's `ShouldIncludeBlockEndBorderPadding`.
  pub(crate) fn includes_block_end(&self) -> bool {
    self
      .builder
      .should_include_block_end_border_padding(self.space.is_new_formatting_context)
  }

  /// Blink's `AdjustedMarginAfterFinalChildFragment`: the block-end `margin` of a last child that
  /// ends at `block_offset`, cut where the page ends.
  pub(crate) fn margin_after_last_child(
    &self,
    block_offset: LayoutUnit,
    margin: LayoutUnit,
  ) -> LayoutUnit {
    self
      .fragmentainer_space_left()
      .map_or(margin, |space_left| {
        margin.min((space_left - block_offset).clamp_negative_to_zero())
      })
  }

  /// The space left on the page for the box's children, none where nothing breaks.
  pub(crate) fn fragmentainer_space_left(&self) -> Option<LayoutUnit> {
    self
      .space
      .has_block_fragmentation()
      .then(|| self.builder.fragmentainer_space_left(true))
  }

  /// What the algorithm kept in an earlier fragment for this one.
  pub(crate) fn resumed_data(&self) -> Option<&'t BreakTokenAlgorithmData> {
    let token = self.input.break_token?;

    is_break_inside(Some(token)).then_some(token.algorithm_data.as_ref()?)
  }

  /// Blink's `BlockChildIterator` over the box's in-flow `children`.
  pub(crate) fn entries<T>(&self, children: &[T], node: impl Fn(&T) -> BoxId) -> ChildEntries<'t> {
    BlockChildIterator::new(
      children,
      node,
      self.input.break_token.map(Rc::as_ref),
      |child| !self.tree.layout_style(child).is_out_of_flow(),
    )
  }

  pub(crate) fn child_fragment_index(token: ChildBreakToken<'_>) -> usize {
    fragment_index(token.map(Rc::as_ref))
  }

  /// The block size a child resumed at `token` took on earlier pages, none for one that starts.
  pub(crate) fn consumed_by_child(token: ChildBreakToken<'_>) -> Option<LayoutUnit> {
    token
      .filter(|token| is_break_inside(Some(token)))
      .map(|token| token.consumed_block_size)
  }

  /// Whether a child resumed at `token` ended on an earlier page and only overflows into this one.
  pub(crate) fn is_child_at_block_end(token: ChildBreakToken<'_>) -> bool {
    token.is_some_and(|token| token.is_at_block_end)
  }

  /// Whether the breakpoint to honor is the one before `child`, or before the next line as `None`,
  /// which breaks there.
  pub(crate) fn breaks_early_before(&mut self, child: impl Into<Option<BoxId>>) -> bool {
    let child = child.into();
    let is_target = self
      .input
      .early_break
      .is_some_and(|early_break| self.builder.is_early_break_target(early_break, child));

    if is_target {
      self
        .builder
        .add_break_before_child(child, BreakAppeal::Perfect, false);
    }
    is_target
  }

  /// Whether `child` may break inside here.
  pub(crate) fn is_breakable(&self, child: BoxId) -> bool {
    self.space.has_block_fragmentation() && !self.tree.is_monolithic(child)
  }

  /// Blink's `SetupSpaceBuilderForFragmentation` for `child`, or a line as `None`, at `offset` in
  /// the box.
  pub(crate) fn set_up_child_space(
    &self,
    child: impl Into<Option<BoxId>>,
    offset: LayoutUnit,
    space: &mut ConstraintSpace,
  ) {
    if let Some(fragmentation) = self.builder.fragmentation_for_child(offset) {
      child
        .into()
        .map_or_else(FragmentationChild::default, |child| {
          self.tree.fragmentation_child(child)
        })
        .set_up_space(self.space, fragmentation, space);
    }
  }

  /// Lays `child` out where it resumes, at the breakpoint inside it if the box has one to honor.
  pub(crate) fn lay_out_child(
    &mut self,
    child: BoxId,
    space: &ConstraintSpace,
    token: ChildBreakToken<'_>,
  ) -> Rc<LayoutResult> {
    let input = fragmentation_layout_input_for_child(child, token, self.input.early_break);

    self.tree.layout_fragment(child, space, &input)
  }

  /// Blink's `BreakBeforeChildIfNeeded` for `child` laid out as `result` at `offset` in the box:
  /// whether the box broke before it.
  pub(crate) fn break_before_child_if_needed(
    &mut self,
    child: BoxId,
    result: &LayoutResult,
    offset: LayoutUnit,
    has_container_separation: bool,
  ) -> Result<bool, LayoutStatus> {
    self.break_before_child(child, result, offset, has_container_separation, false)
  }

  /// [`Self::break_before_child_if_needed`], where the row a child `is_row_item` of keeps the
  /// breakpoint before it.
  pub(crate) fn break_before_child(
    &mut self,
    child: BoxId,
    result: &LayoutResult,
    offset: LayoutUnit,
    has_container_separation: bool,
    is_row_item: bool,
  ) -> Result<bool, LayoutStatus> {
    if !self.space.has_block_fragmentation() {
      return Ok(false);
    }

    self.builder.break_before_child_if_needed(
      (child, self.tree.layout_style(child)),
      result,
      offset,
      has_container_separation,
      is_row_item,
    )
  }

  pub(crate) fn has_inflow_child_break_inside(&self) -> bool {
    self.space.has_block_fragmentation() && self.builder.has_inflow_child_break_inside
  }

  /// Records that no child is left for a later fragment.
  pub(crate) fn see_all_children(&mut self) {
    self.builder.token.has_seen_all_children = true;
  }

  /// Blink's `FinishFragmentation` for a box `block_size` tall across its fragments: the block size
  /// and the intrinsic block size of this one.
  pub(crate) fn finish_fragmentation(
    &mut self,
    block_size: LayoutUnit,
    intrinsic_block_size: LayoutUnit,
  ) -> Result<(LayoutUnit, LayoutUnit), LayoutStatus> {
    if !self.builder.involved_in_block_fragmentation() {
      return Ok((block_size, intrinsic_block_size));
    }

    self
      .builder
      .finish_fragmentation(block_size, intrinsic_block_size)
  }
}

/// The same frame where nothing breaks.
#[cfg(not(feature = "fragmentation"))]
impl<'t> LayoutFrame<'t, '_> {
  pub(crate) fn begin(&mut self, _: LogicalBoxStrut, _: LayoutUnit) -> bool {
    false
  }

  pub(crate) fn involved_in_block_fragmentation(&self) -> bool {
    false
  }

  pub(crate) fn is_resuming(&self) -> bool {
    false
  }

  pub(crate) fn should_break(&self) -> bool {
    false
  }

  pub(crate) fn has_list_marker_to_place(&self) -> bool {
    true
  }

  pub(crate) fn fragment_index(&self) -> usize {
    0
  }

  pub(crate) fn previously_consumed_block_size(&self) -> LayoutUnit {
    LayoutUnit::ZERO
  }

  pub(crate) fn border_padding_for_size(&self, border_padding: LogicalBoxStrut) -> LogicalBoxStrut {
    border_padding
  }

  pub(crate) fn includes_block_end(&self) -> bool {
    true
  }

  pub(crate) fn margin_after_last_child(&self, _: LayoutUnit, margin: LayoutUnit) -> LayoutUnit {
    margin
  }

  pub(crate) fn fragmentainer_space_left(&self) -> Option<LayoutUnit> {
    None
  }

  pub(crate) fn entries<T>(&self, children: &[T], _: impl Fn(&T) -> BoxId) -> ChildEntries<'t> {
    (0..children.len()).zip(repeat(PhantomData))
  }

  pub(crate) fn child_fragment_index(_: ChildBreakToken<'_>) -> usize {
    0
  }

  pub(crate) fn consumed_by_child(_: ChildBreakToken<'_>) -> Option<LayoutUnit> {
    None
  }

  pub(crate) fn is_child_at_block_end(_: ChildBreakToken<'_>) -> bool {
    false
  }

  pub(crate) fn breaks_early_before(&mut self, _: BoxId) -> bool {
    false
  }

  pub(crate) fn is_breakable(&self, _: BoxId) -> bool {
    false
  }

  pub(crate) fn set_up_child_space(
    &self,
    _: impl Into<Option<BoxId>>,
    _: LayoutUnit,
    _: &mut ConstraintSpace,
  ) {
  }

  pub(crate) fn lay_out_child(
    &mut self,
    child: BoxId,
    space: &ConstraintSpace,
    _: ChildBreakToken<'_>,
  ) -> Rc<LayoutResult> {
    self.tree.layout(child, space)
  }

  pub(crate) fn break_before_child_if_needed(
    &mut self,
    _: BoxId,
    _: &LayoutResult,
    _: LayoutUnit,
    _: bool,
  ) -> Result<bool, LayoutStatus> {
    Ok(false)
  }

  pub(crate) fn has_inflow_child_break_inside(&self) -> bool {
    false
  }

  pub(crate) fn see_all_children(&mut self) {}

  pub(crate) fn finish_fragmentation(
    &mut self,
    block_size: LayoutUnit,
    intrinsic_block_size: LayoutUnit,
  ) -> Result<(LayoutUnit, LayoutUnit), LayoutStatus> {
    Ok((block_size, intrinsic_block_size))
  }
}
