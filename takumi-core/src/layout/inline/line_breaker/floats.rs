//! The floats on a line, which narrow it or go below it.

use super::{InlineItem, InlineItemType, LineBreaker, LineBreakerMode};
use crate::{
  layout::{
    bfc_rect::BfcOffset,
    floats_utils::{
      UnpositionedFloat, compute_margin_box_inline_size_for_unpositioned_float, position_float,
    },
    fragmentation_layout_input::FragmentationLayoutInput,
  },
  layout_unit::LayoutUnit,
  style::Direction as TextDirection,
};

impl<'a, 'c> LineBreaker<'a, '_, 'c> {
  /// Blink's `ComputeFloatOffset`: how far the floats on the line's start side move it from the
  /// container's edge.
  pub(super) fn float_offset(&self) -> LayoutUnit {
    let Some(available_inline_size) = self.constraint_space.available_inline_size else {
      return LayoutUnit::ZERO;
    };
    let bfc_left = self.constraint_space.bfc_offset.line_offset;
    let offset = match self.line.base_direction {
      TextDirection::Ltr => self.line_opportunity.line_left_offset - bfc_left,
      TextDirection::Rtl => {
        bfc_left + available_inline_size - self.line_opportunity.line_right_offset
      }
    };

    offset.clamp_negative_to_zero()
  }

  /// Blink's `HandleFloat`: places the float on this line when it fits, and narrows the line by
  /// it. Otherwise it goes below the line.
  pub(super) fn handle_float(
    &mut self,
    item: &'a InlineItem<'c>,
    input: &FragmentationLayoutInput,
  ) {
    let start = self.current;
    let can_break_after_leading_float = self.auto_wrap;
    let result = self.add_item(item);

    // Breaking after leading floats is historical behavior, compatible with WebKit.
    if !result.should_create_line_box {
      result.can_break_after = can_break_after_leading_float;
    }

    let index = self.line.results.len() - 1;

    self.move_to_next_of(item);

    // Intrinsic sizes only collect the floats.
    if self.constraint_space.available_inline_size.is_none()
      || self.mode != LineBreakerMode::Content
    {
      return;
    }

    if let Some(leading_float) = self.leading_floats.and_then(|leading_floats| {
      leading_floats
        .floats
        .iter()
        .find(|leading_float| leading_float.item_index == item.index)
    }) {
      #[cfg(feature = "fragmentation")]
      self
        .line
        .parallel_flow_break_tokens
        .extend(leading_float.parallel_flow_break_token.clone());

      let result = &mut self.line.results[index];

      result.positioned_float = Some(leading_float.positioned_float.clone());
      result.exclusion_space_before_position_float = Some(self.exclusion_space.clone());

      return;
    }

    let Some(object) = item.layout_object else {
      return;
    };
    let mut unpositioned_float = UnpositionedFloat::in_line(
      object.node(),
      self.constraint_space,
      self.line_opportunity.bfc_block_offset,
      input,
      &mut *self.atomic_inline,
    );

    // A float sits no higher than one before it.
    if self.should_push_float_after_line(&mut unpositioned_float, input)
      || self.line.results[index].has_unpositioned_floats
    {
      self.line.results[index].has_unpositioned_floats = true;

      return;
    }

    let exclusion_space_before = self.exclusion_space.clone();
    let positioned_float = position_float(
      &mut unpositioned_float,
      &mut self.exclusion_space,
      &mut |node, space| self.atomic_inline.layout_float(node, space, input),
    );
    let is_pushed_to_next_page = positioned_float.is_pushed_to_next_page();

    self.line.propagate_float_break(&positioned_float, start);

    let result = &mut self.line.results[index];

    result.exclusion_space_before_position_float = Some(exclusion_space_before);
    result.positioned_float = Some(positioned_float);

    // A float the page pushed to the next one leaves this line as wide as it was.
    if !is_pushed_to_next_page {
      self.update_line_opportunity();
    }
  }

  /// Blink's `ShouldPushFloatAfterLine`: whether the float goes below this line.
  fn should_push_float_after_line(
    &mut self,
    unpositioned_float: &mut UnpositionedFloat<'_>,
    input: &FragmentationLayoutInput,
  ) -> bool {
    // A float resumed after a break goes where its line starts.
    if !input.is_fresh() {
      return false;
    }

    let inline_margin_size = compute_margin_box_inline_size_for_unpositioned_float(
      unpositioned_float,
      &mut |node, space| self.atomic_inline.layout_float(node, space, input),
    );
    let used_size = self.end_position() + inline_margin_size + self.float_ancestor_end_edges();
    let available_size = self
      .line_opportunity
      .available_float_inline_size()
      .add_epsilon();
    // Trailing spaces collapse across floats when the line breaks here.
    let can_fit = used_size <= available_size
      || used_size - self.trailing_collapsible_space_width() <= available_size;
    let bfc_block_offset = unpositioned_float.origin_bfc_offset.block_offset;

    // Below the line when it does not fit, or the top edge alignment rule or clearance moves it
    // down.
    !can_fit
      || self.exclusion_space.last_float_block_start() > bfc_block_offset
      || self
        .exclusion_space
        .clearance_offset(unpositioned_float.clear_type())
        > bfc_block_offset
  }

  /// Blink's `ComputeFloatAncestorInlineEndSize`: the inline end edges of the boxes that close
  /// after a float before anything else, which count against its line.
  fn float_ancestor_end_edges(&self) -> LayoutUnit {
    self.items()[self.current.item_index..]
      .iter()
      .take_while(|item| {
        item.item_type == InlineItemType::CloseTag
          || (item.item_type != InlineItemType::OpenTag && item.is_empty_item)
      })
      .filter(|item| item.item_type == InlineItemType::CloseTag)
      .fold(LayoutUnit::ZERO, |size, item| {
        size + self.close_tag_inline_size(item)
      })
  }

  /// Blink's `UpdateLineOpportunity`: the line's extent beside the floats placed so far.
  fn update_line_opportunity(&mut self) {
    let space = self.constraint_space;

    self.line_opportunity = self
      .exclusion_space
      .find_layout_opportunity(
        BfcOffset::new(
          space.bfc_offset.line_offset,
          self.line_opportunity.bfc_block_offset,
        ),
        space.inline_size(),
        space.direction,
        LayoutUnit::ZERO,
      )
      .compute_line_layout_opportunity(
        space.bfc_offset.line_offset,
        space.inline_size(),
        space.direction,
        self.line_opportunity.line_block_size,
        LayoutUnit::ZERO,
      );
  }

  /// Blink's `RewindFloats`: takes the floats placed from `new_end` on out of the exclusion space.
  pub(super) fn rewind_floats(&mut self, new_end: usize) {
    let Some(result) = self.line.results[new_end..]
      .iter_mut()
      .find(|result| result.positioned_float.is_some())
    else {
      return;
    };

    // The floats taken off resume nowhere.
    #[cfg(feature = "fragmentation")]
    self
      .line
      .parallel_flow_break_tokens
      .retain(|token| token.start.item_index < result.item.index);

    if let Some(exclusion_space) = result.exclusion_space_before_position_float.take() {
      self.exclusion_space = exclusion_space;
      self.update_line_opportunity();
    }
  }
}
