//! What every box layout algorithm shares, as Blink's
//! [`LayoutAlgorithm`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/layout_algorithm.h)
//! with its `BoxFragmentBuilder`: the box, the children placed so far, and how the box breaks over
//! pages. An algorithm holds a frame and adds only how it places its children.
//!
//! Follows Blink under the notice in LICENSE-CHROMIUM.

#[cfg(not(feature = "fragmentation"))]
use std::{
  iter::{Repeat, Zip, repeat},
  ops::Range,
};
use std::{mem::take, rc::Rc};

#[cfg(feature = "fragmentation")]
use crate::layout::{
  box_fragment_builder::BoxFragmentBuilder,
  break_appeal::BreakAppeal,
  break_token_algorithm_data::BreakTokenAlgorithmData,
  fragmentation_utils::{
    BlockChildIterator, FragmentationChild, adjusted_margin_after_final_child_fragment,
    break_before_child_if_needed, finish_fragmentation, fragment_index,
    fragmentation_layout_input_for_child, is_break_inside, is_early_break_target,
    setup_fragment_builder_for_fragmentation, setup_space_builder_for_fragmentation,
  },
};
use crate::{
  geometry::{NodeId, Point},
  layout::{
    constraint_space::{CacheSlot, ConstraintSpace},
    fragmentation_layout_input::{ChildBreakToken, FragmentationLayoutInput},
    layout_result::{LayoutResult, LayoutStatus, OutOfFlowCandidate, PlacedChild},
    layout_style::LayoutStyle,
    logical_rect::LogicalBoxStrut,
    tree::LayoutTree,
  },
  layout_unit::LayoutUnit,
};

/// The children a fragment lays out, by index, with the tokens they resume at.
#[cfg(feature = "fragmentation")]
type ChildEntries = BlockChildIterator;
#[cfg(not(feature = "fragmentation"))]
type ChildEntries = Zip<Range<usize>, Repeat<ChildBreakToken>>;

/// One layout of one box in one space.
pub(crate) struct LayoutFrame<'t, 'r> {
  pub(crate) tree: &'t mut LayoutTree<'r>,
  pub(crate) node: NodeId,
  pub(crate) space: &'t ConstraintSpace,
  pub(crate) style: &'r LayoutStyle,
  #[cfg_attr(not(feature = "fragmentation"), allow(dead_code))]
  pub(crate) input: &'t FragmentationLayoutInput,
  pub(crate) children: Vec<PlacedChild>,
  /// The out-of-flow boxes found so far, for this box or one around it to lay out.
  pub(crate) out_of_flow: Vec<OutOfFlowCandidate>,
  #[cfg(feature = "fragmentation")]
  pub(crate) builder: BoxFragmentBuilder,
}

impl<'t, 'r> LayoutFrame<'t, 'r> {
  pub(crate) fn new(
    tree: &'t mut LayoutTree<'r>,
    node: NodeId,
    space: &'t ConstraintSpace,
    input: &'t FragmentationLayoutInput,
  ) -> Self {
    let style = tree.layout_style(node);

    Self {
      #[cfg(feature = "fragmentation")]
      builder: BoxFragmentBuilder::new(
        space,
        style,
        LogicalBoxStrut::default(),
        input.break_token.clone(),
      ),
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
    node: NodeId,
    space: &ConstraintSpace,
    input: &FragmentationLayoutInput,
    mut attempt: impl FnMut(LayoutFrame<'_, 'r>) -> LayoutResult,
  ) -> LayoutResult {
    let result = attempt(LayoutFrame::new(tree, node, space, input));

    #[cfg(feature = "fragmentation")]
    if result.status != LayoutStatus::Success {
      let mut result = result;
      let mut unfragmented = None;
      let mut input = input.clone();

      loop {
        match (result.status, result.break_info.early_break.take()) {
          (LayoutStatus::NeedsEarlierBreak, Some(early_break)) => {
            input.early_break = Some(early_break);
          }
          (LayoutStatus::DisableFragmentation, _) => {
            unfragmented = Some(space.without_fragmentation());
            input.early_break = None;
          }
          (
            LayoutStatus::NeedsRelayoutWithRowCrossSizeChanges
            | LayoutStatus::NeedsRelayoutAsLastTableBox,
            _,
          ) => {}
          (_, early_break) => {
            result.break_info.early_break = early_break;
            return result;
          }
        }
        result = attempt(LayoutFrame::new(
          tree,
          node,
          unfragmented.as_ref().unwrap_or(space),
          &input,
        ));
      }
    }
    result
  }

  /// Whether this layout places its children, rather than measuring the box.
  pub(crate) fn places_children(&self) -> bool {
    self.space.cache_slot == CacheSlot::Layout
  }

  /// Blink's `AddResult`: takes in `node` laid out as `result`, resumed at `token`, at `location`.
  pub(crate) fn place(
    &mut self,
    node: NodeId,
    token: &ChildBreakToken,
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
    node: NodeId,
    token: &ChildBreakToken,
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
      self.space,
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
      result.break_info = self.builder.finish_break_info(self.node);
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
      result.break_info.early_break = self.builder.early_break.take();
    }
    result
  }
}

/// How the box breaks over pages.
#[cfg(feature = "fragmentation")]
impl LayoutFrame<'_, '_> {
  /// Starts the fragment of a box `inline_size` wide: whether it leaves its block-start border and
  /// padding out.
  pub(crate) fn begin(&mut self, border_padding: LogicalBoxStrut, inline_size: LayoutUnit) -> bool {
    self.builder.border_padding = border_padding;

    let leaves_block_start_out = setup_fragment_builder_for_fragmentation(
      self.space,
      self.style,
      inline_size,
      &mut self.builder,
    );

    self.out_of_flow = self.tree.resumed_out_of_flow(&self.builder);
    leaves_block_start_out
  }

  pub(crate) fn involved_in_block_fragmentation(&self) -> bool {
    self.builder.involved_in_block_fragmentation()
  }

  /// Whether an earlier fragment of the box broke inside it.
  pub(crate) fn is_resuming(&self) -> bool {
    is_break_inside(self.input.break_token.as_deref())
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
      .as_deref()
      .is_none_or(|token| !is_break_inside(Some(token)) || token.has_unpositioned_list_marker)
  }

  pub(crate) fn fragment_index(&self) -> usize {
    Self::child_fragment_index(&self.input.break_token)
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

  /// Blink's `AdjustedMarginAfterFinalChildFragment` for a last child that ends at `block_offset`.
  pub(crate) fn margin_after_last_child(
    &self,
    block_offset: LayoutUnit,
    margin: LayoutUnit,
  ) -> LayoutUnit {
    adjusted_margin_after_final_child_fragment(self.space, &self.builder, block_offset, margin)
  }

  /// The space left on the page for the box's children, none where nothing breaks.
  pub(crate) fn fragmentainer_space_left(&self) -> Option<LayoutUnit> {
    self
      .space
      .has_block_fragmentation()
      .then(|| self.builder.fragmentainer_space_left(true))
  }

  /// What the algorithm kept in an earlier fragment for this one.
  pub(crate) fn resumed_data(&self) -> Option<&BreakTokenAlgorithmData> {
    let token = self.input.break_token.as_deref()?;

    is_break_inside(Some(token)).then_some(token.algorithm_data.as_ref()?)
  }

  /// Blink's `BlockChildIterator` over the box's in-flow `children`.
  pub(crate) fn entries<T>(&self, children: &[T], node: impl Fn(&T) -> NodeId) -> ChildEntries {
    let token = self
      .tree
      .without_out_of_flow_tokens(self.input.break_token.as_ref());

    BlockChildIterator::new(children, node, token.as_deref())
  }

  pub(crate) fn child_fragment_index(token: &ChildBreakToken) -> usize {
    fragment_index(token.as_deref())
  }

  /// The block size a child resumed at `token` took on earlier pages, none for one that starts.
  pub(crate) fn consumed_by_child(token: &ChildBreakToken) -> Option<LayoutUnit> {
    token
      .as_deref()
      .filter(|token| is_break_inside(Some(token)))
      .map(|token| token.consumed_block_size)
  }

  /// Whether a child resumed at `token` ended on an earlier page and only overflows into this one.
  pub(crate) fn is_child_at_block_end(token: &ChildBreakToken) -> bool {
    token.as_deref().is_some_and(|token| token.is_at_block_end)
  }

  /// Whether the breakpoint to honor is the one before `child`, or before the next line as `None`,
  /// which breaks there.
  pub(crate) fn breaks_early_before(&mut self, child: impl Into<Option<NodeId>>) -> bool {
    let child = child.into();
    let is_target = self
      .input
      .early_break
      .as_deref()
      .is_some_and(|early_break| is_early_break_target(early_break, &self.builder, child));

    if is_target {
      self
        .builder
        .add_break_before_child(child, BreakAppeal::Perfect, false);
    }
    is_target
  }

  /// Whether `child` may break inside here.
  pub(crate) fn is_breakable(&self, child: NodeId) -> bool {
    self.space.has_block_fragmentation() && !self.tree.is_monolithic(child)
  }

  /// Blink's `SetupSpaceBuilderForFragmentation` for `child`, or a line as `None`, at `offset` in
  /// the box.
  pub(crate) fn set_up_child_space(
    &self,
    child: impl Into<Option<NodeId>>,
    offset: LayoutUnit,
    space: &mut ConstraintSpace,
  ) {
    if self.space.has_block_fragmentation() {
      setup_space_builder_for_fragmentation(
        self.space,
        &self.builder,
        child
          .into()
          .map_or_else(FragmentationChild::default, |child| {
            self.tree.fragmentation_child(child)
          }),
        offset,
        space,
      );
    }
  }

  /// Lays `child` out where it resumes, at the breakpoint inside it if the box has one to honor.
  pub(crate) fn lay_out_child(
    &mut self,
    child: NodeId,
    space: &ConstraintSpace,
    token: &ChildBreakToken,
  ) -> Rc<LayoutResult> {
    let input =
      fragmentation_layout_input_for_child(child, token.clone(), self.input.early_break.as_deref());

    self.tree.layout_fragment(child, space, &input)
  }

  /// Blink's `BreakBeforeChildIfNeeded` for `child` laid out as `result` at `offset` in the box:
  /// whether the box broke before it.
  pub(crate) fn break_before_child_if_needed(
    &mut self,
    child: NodeId,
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
    child: NodeId,
    result: &LayoutResult,
    offset: LayoutUnit,
    has_container_separation: bool,
    is_row_item: bool,
  ) -> Result<bool, LayoutStatus> {
    if !self.space.has_block_fragmentation() {
      return Ok(false);
    }

    let fragmentainer_block_offset = self.builder.fragmentainer_offset(true) + offset;

    break_before_child_if_needed(
      self.space,
      &mut self.builder,
      (child, self.tree.layout_style(child)),
      result,
      fragmentainer_block_offset,
      has_container_separation,
      is_row_item,
    )
  }

  pub(crate) fn has_inflow_child_break_inside(&self) -> bool {
    self.space.has_block_fragmentation() && self.builder.has_inflow_child_break_inside
  }

  /// Records that no child is left for a later fragment.
  pub(crate) fn see_all_children(&mut self) {
    self.builder.has_seen_all_children = true;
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

    self.builder.fragments_total_block_size = block_size;
    self.builder.intrinsic_block_size = intrinsic_block_size;
    finish_fragmentation(&mut self.builder)?;
    Ok((
      self.builder.fragment_block_size,
      self.builder.intrinsic_block_size,
    ))
  }
}

/// The same frame where nothing breaks.
#[cfg(not(feature = "fragmentation"))]
impl LayoutFrame<'_, '_> {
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

  pub(crate) fn entries<T>(&self, children: &[T], _: impl Fn(&T) -> NodeId) -> ChildEntries {
    (0..children.len()).zip(repeat(()))
  }

  pub(crate) fn child_fragment_index((): &ChildBreakToken) -> usize {
    0
  }

  pub(crate) fn consumed_by_child((): &ChildBreakToken) -> Option<LayoutUnit> {
    None
  }

  pub(crate) fn is_child_at_block_end((): &ChildBreakToken) -> bool {
    false
  }

  pub(crate) fn breaks_early_before(&mut self, _: NodeId) -> bool {
    false
  }

  pub(crate) fn is_breakable(&self, _: NodeId) -> bool {
    false
  }

  pub(crate) fn set_up_child_space(
    &self,
    _: impl Into<Option<NodeId>>,
    _: LayoutUnit,
    _: &mut ConstraintSpace,
  ) {
  }

  pub(crate) fn lay_out_child(
    &mut self,
    child: NodeId,
    space: &ConstraintSpace,
    (): &ChildBreakToken,
  ) -> Rc<LayoutResult> {
    self.tree.layout(child, space)
  }

  pub(crate) fn break_before_child_if_needed(
    &mut self,
    _: NodeId,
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
