//! A block among inline items, which takes a line of its own, and how a page breaks it.

use std::rc::Rc;

#[cfg(feature = "fragmentation")]
use super::InlineBreakToken;
use super::{
  InlineItem, LayoutResult, LineBreakState, LineBreaker, LineBreakerMode, WhitespaceState,
};
#[cfg(feature = "fragmentation")]
use crate::layout::inline::inline_item::InlineItemType;
use crate::layout::{
  fragmentation_layout_input::{ChildBreakToken, FragmentationLayoutInput},
  layout_result::{LayoutResult as BoxLayoutResult, LayoutStatus},
};

impl<'a, 'c> LineBreaker<'a, '_, 'c> {
  /// Blink's `HandleBlockInInline`: the block takes a line of its own, a forced break before and
  /// after it.
  pub(super) fn handle_block_in_inline(
    &mut self,
    item: &'a InlineItem<'c>,
    input: &FragmentationLayoutInput,
  ) {
    if !self.line.results.is_empty() {
      self.has_list_marker = false;
      self.handle_forced_line_break(None);

      return;
    }

    let Some(object) = item.layout_object else {
      self.move_to_next_of(item);

      return;
    };
    let mut move_past_block = true;

    if self.mode == LineBreakerMode::Content {
      // The block sees the floats the line placed so far.
      let mut child_space = self.constraint_space.clone();

      child_space.exclusion_space = self.exclusion_space.clone().into_rc();

      let layout = self
        .atomic_inline
        .layout_block_in_inline(object.node(), &child_space, input);
      let result = self.add_item(item);

      result.inline_size = layout.size.inline_size;
      result.should_create_line_box = !layout.is_self_collapsing;
      result.layout_result = Some(LayoutResult::of_block_in_inline(&layout, &child_space));
      result.block_in_inline_result = Some(Rc::clone(&layout));

      // Blink stops the line where the block's layout did not succeed.
      if layout.status != LayoutStatus::Success {
        self.state = LineBreakState::Done;

        return;
      }

      self.position += layout.size.inline_size;
      move_past_block = self.propagate_block_in_inline_break(&layout);
    } else {
      let inline_size = self.content_contribution(object.node());

      self.add_item(item).inline_size = inline_size;
      self.position += inline_size;
    }

    self.line.is_block_in_inline = true;
    self.line.has_forced_break = true;
    self.is_forced_break = true;
    self.trailing_whitespace = WhitespaceState::None;

    if move_past_block {
      self.move_to_next_of(item);
    }

    self.state = LineBreakState::Done;
  }
}

/// The block fragmentation of blocks-in-inline, which breaks them inside their line.
#[cfg(feature = "fragmentation")]
impl LineBreaker<'_, '_, '_> {
  /// Blink's `NextLine` for a break token in a parallel flow: the line resumes the float or the
  /// block-in-inline a page broke, and holds nothing else.
  pub(super) fn resumes_parallel_flow(&mut self) -> bool {
    let Some(block_break_token) = self
      .break_token
      .as_ref()
      .filter(|break_token| break_token.is_in_parallel_block_flow)
      .and_then(|break_token| break_token.block_break_token.clone())
    else {
      return false;
    };

    let input = FragmentationLayoutInput {
      break_token: Some(block_break_token),
      early_break: None,
    };
    let item = &self.items()[self.current.item_index];

    if item.item_type == InlineItemType::Floating {
      self.handle_float(item, &input);
    } else {
      self.handle_block_in_inline(item, &input);
    }

    self.line.is_empty_line = true;
    true
  }

  /// Blink's `FragmentationLayoutInput` for the block-in-inline the line starts at: where it
  /// resumes.
  pub(super) fn block_in_inline_layout_input(&self) -> FragmentationLayoutInput {
    FragmentationLayoutInput {
      break_token: self
        .break_token
        .as_ref()
        .and_then(|break_token| break_token.block_break_token.clone()),
      early_break: None,
    }
  }

  /// The block-in-inline part of Blink's `HandleBlockInInline`: whether the next line moves past it.
  pub(super) fn propagate_block_in_inline_break(&mut self, result: &BoxLayoutResult) -> bool {
    let Some(block_break_token) = &result.break_info.break_token else {
      return true;
    };

    if block_break_token.is_at_block_end
      || self
        .break_token
        .as_ref()
        .is_some_and(|break_token| break_token.is_in_parallel_block_flow)
    {
      self
        .line
        .parallel_flow_break_tokens
        .push(InlineBreakToken::for_parallel_block_flow(
          self.current,
          Rc::clone(block_break_token),
        ));
      return true;
    }

    self.resume_block_in_inline_in_same_flow = true;
    false
  }

  /// The block-in-inline part of Blink's `CreateBreakToken`: where the line's block-in-inline
  /// resumes when it broke inside, none for a token when its layout did not succeed.
  pub(super) fn block_in_inline_break_token_after(&self) -> Option<ChildBreakToken> {
    if !self.resume_block_in_inline_in_same_flow {
      return Some(None);
    }

    let result = self.line.block_in_inline_result()?;

    if result.status != LayoutStatus::Success {
      return None;
    }
    Some(result.break_info.break_token.clone())
  }
}

/// The block fragmentation hooks without the `fragmentation` feature, where nothing breaks.
#[cfg(not(feature = "fragmentation"))]
impl LineBreaker<'_, '_, '_> {
  pub(super) fn resumes_parallel_flow(&mut self) -> bool {
    false
  }

  pub(super) fn block_in_inline_layout_input(&self) -> FragmentationLayoutInput {
    FragmentationLayoutInput::default()
  }

  pub(super) fn propagate_block_in_inline_break(&mut self, _result: &BoxLayoutResult) -> bool {
    true
  }

  pub(super) fn block_in_inline_break_token_after(&self) -> Option<ChildBreakToken> {
    Some(())
  }
}
