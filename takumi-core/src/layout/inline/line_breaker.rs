//! Blink's [`LineBreaker`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/inline/line_breaker.cc),
//! without ruby, SVG text, initial letters, `text-combine-upright`, hyphenation dictionaries,
//! `word-break: auto-phrase`, or `::first-line`.
//!
//! A line fills item by item. Each result keeps what a break after it needs, so when an item
//! overflows, the line is cut back to the last result that allows a break.

use std::{cell::RefCell, rc::Rc};

use super::{
  inline_break_token::{BreakTokenStyle, InlineBreakToken, LineBreakPoint},
  inline_item::{InlineItem, InlineItemType, TextItemType},
  inline_item_result::{HyphenResult, InlineItemResult, LayoutResult, LineBoxStrut},
  inline_item_text_index::InlineItemTextIndex,
  inline_node::InlineNode,
  inline_node_data::InlineNodeData,
  leading_floats::LeadingFloats,
  line_info::LineInfo,
};
use crate::{
  context::BoxStyle,
  fonts::shaping::shape_result::ShapeResult,
  layout::{
    bfc_rect::BfcOffset,
    constraint_space::ConstraintSpace,
    exclusions::{exclusion_space::ExclusionSpace, layout_opportunity::LineLayoutOpportunity},
    floats_utils::UnpositionedFloat,
    fragmentation_layout_input::FragmentationLayoutInput,
    layout_result::LayoutResult as BoxLayoutResult,
    tree::{BoxFlags, BoxRef},
  },
  layout_unit::LayoutUnit,
  style::{BoxDecorationBreak, Direction as TextDirection, UnicodeBidi},
  text::{
    character::{
      POP_DIRECTIONAL_FORMATTING, POP_DIRECTIONAL_ISOLATE, TAB, ZERO_WIDTH_SPACE, char_at,
      char_before,
    },
    line_break_iterator::{BreakOptions, LineBreakIterator},
  },
};

mod block_in_inline;
mod floats;
mod overflow;
mod style;
mod text;

pub(super) use text::shape_text;

/// Blink's `LineBreakerMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LineBreakerMode {
  Content,
  MinContent,
  MaxContent,
}

/// Lays out an atomic inline or a block-in-inline for a line: Blink's `LayoutAtomicInline`,
/// `BlockNode::Layout`, and `ComputeMinAndMaxContentContribution`.
pub(crate) trait AtomicInlineLayout<'c> {
  /// The box laid out in the line's available space.
  fn layout(&mut self, node: BoxRef<'c>) -> LayoutResult;

  /// The float laid out in `space`, which Blink's `CreateConstraintSpaceForFloat` builds, resumed
  /// as `input` says.
  fn layout_float(
    &mut self,
    node: BoxRef<'_>,
    space: &ConstraintSpace,
    input: &FragmentationLayoutInput,
  ) -> Rc<BoxLayoutResult>;

  /// Gives a float of a line laid out in `space` the pages it breaks across, resumed as `input`
  /// says. Nothing breaks by default.
  fn setup_float_for_fragmentation<'f>(
    &mut self,
    _unpositioned_float: &mut UnpositionedFloat<'f>,
    _space: &ConstraintSpace,
    _input: &FragmentationLayoutInput<'f>,
  ) where
    'c: 'f,
  {
  }

  /// The block-in-inline laid out in its line's `space`, resumed as `input` says, as Blink's
  /// `BlockNode::Layout`.
  fn layout_block_in_inline(
    &mut self,
    node: BoxRef<'c>,
    space: &ConstraintSpace,
    input: &FragmentationLayoutInput,
  ) -> Rc<BoxLayoutResult>;

  /// The box's min-content and max-content contributions, without margins.
  fn min_max_sizes(&mut self, node: BoxRef<'c>) -> (LayoutUnit, LayoutUnit);
}

/// Blink's `WhitespaceState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WhitespaceState {
  Leading,
  None,
  Unknown,
  Collapsible,
  Collapsed,
  Preserved,
}

/// Blink's `LineBreakState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LineBreakState {
  /// The line breaking is complete.
  Done,
  /// Overflow without an earlier break opportunity: break at the earliest one.
  Overflow,
  /// Only trailing spaces, `<br>`, or close tags may join the line.
  Trailing,
  /// Looking for more items to fit.
  Continue,
}

/// The boxes open at the current item that `box-decoration-break: clone` gives edges on every
/// line.
#[derive(Debug, Clone, Copy, Default)]
struct ClonedEdges {
  count: usize,
  /// The start edges of the boxes the line starts in.
  start: LayoutUnit,
  end: LayoutUnit,
  /// Whether the line met such a box.
  is_on_line: bool,
}

/// Blink's `IsBreakableSpace`: CSS white space, without the newline a line never breaks before.
pub(super) fn is_breakable_space(c: char) -> bool {
  c == ' ' || c == TAB
}

/// Blink's `LineBreaker`: measures each item and decides which form a line.
pub(crate) struct LineBreaker<'a, 'b, 'c> {
  node: InlineNode<'c>,
  pub(super) items_data: &'a InlineNodeData<'c>,
  mode: LineBreakerMode,
  pub(super) constraint_space: &'b ConstraintSpace,
  atomic_inline: &'b mut dyn AtomicInlineLayout<'c>,
  break_token: Option<&'b InlineBreakToken>,
  /// The floats beside the line, with those it placed.
  pub(crate) exclusion_space: ExclusionSpace,
  /// The floats already placed ahead of the line's content.
  pub(crate) leading_floats: Option<&'b LeadingFloats>,
  /// Where the line breaks, whatever its width.
  break_at: Option<LineBreakPoint>,
  /// The width the next line breaks at, instead of the opportunity's.
  pub(crate) override_available_width: Option<LayoutUnit>,
  pub(crate) line_opportunity: LineLayoutOpportunity,

  line: LineInfo<'a, 'c>,
  /// The start of the line, shaped once for all the widths it is tried at.
  line_start: RefCell<Option<ShapeResult>>,
  state: LineBreakState,
  current: InlineItemTextIndex,
  /// The position from the inline start, in logical order, without a hyphen at the end.
  position: LayoutUnit,
  /// The result that ends the line with a hyphen, if nothing follows it.
  hyphen_index: Option<usize>,
  pub(crate) trailing_whitespace: WhitespaceState,
  applied_text_indent: LayoutUnit,
  cloned_edges: ClonedEdges,
  has_list_marker: bool,
  is_first_formatted_line: bool,
  is_forced_break: bool,
  previous_line_had_forced_break: bool,
  /// Blink's `resume_block_in_inline_in_same_flow_`: the line's block-in-inline broke inside, and
  /// the next line resumes it.
  #[cfg(feature = "fragmentation")]
  resume_block_in_inline_in_same_flow: bool,

  current_style: BreakTokenStyle,
  pub(super) auto_wrap: bool,
  break_anywhere_if_overflow: bool,
  override_break_anywhere: bool,
  pub(super) break_iterator: LineBreakIterator<'a>,

  /// Whether the line rules out breaking the paragraph by scores, or by bisection.
  pub(crate) disable_score_line_break: bool,
  pub(crate) disable_bisect_line_break: bool,
}

impl<'a, 'b, 'c> LineBreaker<'a, 'b, 'c> {
  pub(crate) fn new(
    node: InlineNode<'c>,
    items_data: &'a InlineNodeData<'c>,
    mode: LineBreakerMode,
    constraint_space: &'b ConstraintSpace,
    line_opportunity: LineLayoutOpportunity,
    break_token: Option<&'b InlineBreakToken>,
    atomic_inline: &'b mut dyn AtomicInlineLayout<'c>,
  ) -> Self {
    let current = break_token.map_or_else(InlineItemTextIndex::default, |token| token.start);
    let current_style = break_token.map_or(BreakTokenStyle::Block, |token| token.style);
    let mut line_breaker = Self {
      node,
      items_data,
      mode,
      constraint_space,
      atomic_inline,
      exclusion_space: ExclusionSpace::default(),
      leading_floats: None,
      break_at: None,
      override_available_width: None,
      line_opportunity,
      line: LineInfo::new(
        items_data,
        &node.block.get().context,
        items_data.base_direction,
        current,
      ),
      line_start: RefCell::default(),
      state: LineBreakState::Continue,
      current,
      position: LayoutUnit::ZERO,
      hyphen_index: None,
      trailing_whitespace: WhitespaceState::Unknown,
      applied_text_indent: LayoutUnit::ZERO,
      cloned_edges: ClonedEdges::default(),
      has_list_marker: false,
      is_first_formatted_line: break_token.is_none_or(|token| !token.is_past_first_formatted_line),
      is_forced_break: break_token.is_some_and(|token| token.is_forced_break),
      previous_line_had_forced_break: false,
      #[cfg(feature = "fragmentation")]
      resume_block_in_inline_in_same_flow: false,
      current_style,
      auto_wrap: false,
      break_anywhere_if_overflow: false,
      override_break_anywhere: false,
      break_iterator: items_data.break_iterator(BreakOptions::default()),
      disable_score_line_break: false,
      disable_bisect_line_break: false,
      break_token,
    };

    line_breaker.apply_style(current_style);
    line_breaker
  }

  pub(super) fn block_context(&self) -> &'c BoxStyle {
    &self.node.block.get().context
  }

  pub(super) fn text(&self) -> &'a str {
    &self.items_data.text_content
  }

  fn items(&self) -> &'a [InlineItem<'c>] {
    &self.items_data.items
  }

  /// Blink's `IsFinished`.
  pub(crate) fn is_finished(&self) -> bool {
    self.current.item_index >= self.items().len()
  }

  /// Blink's `SetBreakAt`: breaks at `point` rather than at the available width.
  pub(crate) fn set_break_at(&mut self, point: LineBreakPoint) {
    self.break_at = (point.offset.text_offset != 0).then_some(point);
    self.override_available_width = Some(LayoutUnit::NEARLY_MAX);
  }

  /// Blink's `UpdateAvailableWidth`: the line's width before the cloned end edges take theirs.
  fn base_available_width(&self) -> LayoutUnit {
    self
      .override_available_width
      .unwrap_or_else(|| self.line_opportunity.available_inline_size())
      .max(self.cloned_edges.start)
      // Smaller than the maximum, so the position can be larger.
      .min(LayoutUnit::NEARLY_MAX)
  }

  fn available_width_to_fit(&self) -> LayoutUnit {
    (self.base_available_width() - self.cloned_edges.end)
      .clamp_negative_to_zero()
      .add_epsilon()
  }

  /// The position with the hyphen the line would end with.
  fn end_position(&self) -> LayoutUnit {
    self.position + self.hyphen_inline_size()
  }

  fn hyphen_inline_size(&self) -> LayoutUnit {
    self
      .hyphen_index
      .and_then(|index| self.line.results[index].hyphen.as_ref())
      .map_or(LayoutUnit::ZERO, HyphenResult::inline_size)
  }

  fn can_fit_on_line(&self) -> bool {
    self.end_position() <= self.available_width_to_fit()
  }

  /// Blink's `AddItem`: the item from the current offset to `end_offset`.
  fn add_item_to(
    &mut self,
    item: &'a InlineItem<'c>,
    end_offset: usize,
  ) -> &mut InlineItemResult<'a, 'c> {
    debug_assert_eq!(item.index, self.current.item_index);

    let last = self.line.results.last();
    let result = InlineItemResult {
      style: self.current_style,
      break_anywhere_if_overflow: self.break_anywhere_if_overflow,
      should_create_line_box: last.is_some_and(|last| last.should_create_line_box),
      has_unpositioned_floats: last.is_some_and(|last| last.has_unpositioned_floats),
      ..InlineItemResult::new(item, self.current.text_offset..end_offset)
    };

    self.line.results.push(result);

    let last = self.line.results.len() - 1;

    &mut self.line.results[last]
  }

  fn add_item(&mut self, item: &'a InlineItem<'c>) -> &mut InlineItemResult<'a, 'c> {
    self.add_item_to(item, item.end_offset())
  }

  /// The last two results.
  fn last_two(&mut self) -> Option<&mut [InlineItemResult<'a, 'c>; 2]> {
    self.line.results.last_chunk_mut()
  }

  /// Moves a break allowed before the last result to after it.
  fn move_break_after_last(&mut self) -> bool {
    match self.last_two() {
      Some([previous, last]) if previous.can_break_after => {
        previous.can_break_after = false;
        last.can_break_after = true;
        true
      }
      _ => false,
    }
  }

  /// Blink's `MoveToNextOf` an item.
  fn move_to_next_of(&mut self, item: &InlineItem<'_>) {
    self.current = InlineItemTextIndex::new(item.index + 1, item.end_offset());
  }

  fn is_breakable_at(&self, offset: usize) -> bool {
    self.auto_wrap && self.break_iterator.is_breakable(offset)
  }

  /// Blink's `RecalcClonedBoxDecorations`: the cloned edges of the boxes open at the current item.
  fn recalc_cloned_edges(&mut self) {
    let mut edges = ClonedEdges::default();

    for item in self
      .items_data
      .open_tag_items_before(self.current.item_index)
    {
      if !Self::clones_box_decorations(item) {
        continue;
      }

      let mut result = InlineItemResult::new(item, 0..0);

      result.compute_open_tag(self.constraint_space.percentage_basis());
      edges.count += 1;
      edges.start += result.inline_size;
      edges.end += result.inline_end_edge();
      edges.is_on_line = true;
      self.disable_score_line_break = true;
    }

    self.cloned_edges = edges;
    // Tab stops start after the cloned decorations.
    self.position += edges.start;
  }

  fn clones_box_decorations(item: &InlineItem<'_>) -> bool {
    item
      .style()
      .is_some_and(|style| style.box_data.box_decoration_break == BoxDecorationBreak::Clone)
  }

  fn prepare_next_line(&mut self) {
    if !self.current.is_zero() {
      self.previous_line_had_forced_break = self.is_forced_break;
      self.is_forced_break = false;

      // Past the line the break token resumed at, this is past the first formatted line.
      if self
        .break_token
        .is_none_or(|break_token| self.current != break_token.start)
      {
        self.is_first_formatted_line = false;
      }
    }

    let block = &self.node.block.get().context;
    let is_plaintext = block.style.misc_data.unicode_bidi == UnicodeBidi::Plaintext;
    let base_direction = is_plaintext
      .then(|| {
        self
          .items_data
          .plaintext_paragraph_direction(self.current.text_offset)
      })
      .flatten()
      .unwrap_or(self.line.base_direction);

    self.line = LineInfo::new(self.items_data, block, base_direction, self.current);
    self.line.text_indent = self.text_indent();
    self.applied_text_indent = self.line.text_indent;
    self.position = self.line.text_indent;
    self.trailing_whitespace = WhitespaceState::Leading;
    self.hyphen_index = None;
    // Min-content breaks anywhere from the start.
    self.override_break_anywhere &= self.mode == LineBreakerMode::MinContent;
    self.disable_score_line_break = self.auto_wrap
      && self
        .current_context()
        .style
        .inherited_data
        .white_space_collapse
        .should_break_spaces();
    self.disable_bisect_line_break = false;
    self.cloned_edges.is_on_line = false;

    if self.cloned_edges.count != 0
      || self
        .break_token
        .is_some_and(|break_token| break_token.has_cloned_box_decorations)
    {
      self.recalc_cloned_edges();
    }

    #[cfg(feature = "fragmentation")]
    {
      self.resume_block_in_inline_in_same_flow = false;
    }
  }

  /// The indent `text-indent` gives the line.
  fn text_indent(&self) -> LayoutUnit {
    let block = &self.node.block.get().context;
    let text_indent = &block.style.misc_inherited1_data.text_indent;
    let is_first_line = (self.is_first_formatted_line
      && !self
        .node
        .block
        .flags
        .contains(BoxFlags::TEXT_INDENT_CONTINUATION))
      || (self.previous_line_had_forced_break && text_indent.each_line);

    if is_first_line == text_indent.hanging || !text_indent.amount.may_be_nonzero() {
      return LayoutUnit::ZERO;
    }

    // Percentages resolve against nothing while computing intrinsic sizes.
    let maximum_value = self
      .constraint_space
      .available_inline_size
      .filter(|_| self.mode == LineBreakerMode::Content && text_indent.amount.has_percentage())
      .unwrap_or(LayoutUnit::ZERO);

    text_indent
      .amount
      .minimum_value_for(block.zoom(), maximum_value)
  }

  /// Blink's `NextLine`.
  #[inline(never)]
  pub(crate) fn next_line(&mut self) -> LineInfo<'a, 'c> {
    self.prepare_next_line();

    if !self.resumes_parallel_flow() {
      self.break_line();

      // A line takes at least one item, so every line moves past where it started.
      if self.line.results.is_empty()
        && self.current == self.line.start
        && let Some(item) = self.items().get(self.current.item_index)
      {
        self.handle_empty_text(item);
      }

      self.finish_line();
    }

    let block = &self.node.block.get().context;
    let next = LineInfo::new(
      self.items_data,
      block,
      self.line.base_direction,
      self.current,
    );

    std::mem::replace(&mut self.line, next)
  }

  /// Trims and measures the line once its break is known.
  fn finish_line(&mut self) {
    self.remove_trailing_collapsible_space();
    self.split_trailing_bidi_preserved_space();

    if let Some(index) = self.hyphen_index {
      let inline_size = self.hyphen_inline_size();
      let result = &mut self.line.results[index];

      result.is_hyphenated = true;
      result.inline_size += inline_size;
      self.position += inline_size;
    }

    // The original available width aligns the line.
    self.override_available_width = None;

    let available_width = self.base_available_width();
    let line = &mut self.line;

    // A line box holds text, a list marker on the last line, or anything while measuring.
    line.is_empty_line = self.mode == LineBreakerMode::Content
      && !(self.has_list_marker && line.is_last_line)
      && !line
        .results
        .last()
        .is_some_and(|last| last.should_create_line_box);
    line.end_item_index = self.current.item_index;
    line.has_trailing_spaces = self.trailing_whitespace == WhitespaceState::Preserved;
    line.bfc_offset = BfcOffset::new(
      self.line_opportunity.line_left_offset,
      self.line_opportunity.bfc_block_offset,
    );
    line.set_width(available_width, self.position + self.cloned_edges.end);

    if self.mode == LineBreakerMode::Content {
      line.update_text_align();
      self.line.break_token = self.create_break_token();
    }
  }

  /// Blink's `BreakLine`.
  #[inline(never)]
  fn break_line(&mut self) {
    // A min-content line overflows anyway, so it skips `handle_overflow`.
    self.state = if self.mode == LineBreakerMode::MinContent {
      LineBreakState::Overflow
    } else {
      LineBreakState::Continue
    };

    while self.state != LineBreakState::Done {
      if self.is_finished() {
        // The last item may have overflowed.
        if self.handle_overflow_if_needed() && !self.is_finished() {
          continue;
        }

        self.hyphen_index = None;
        self.line.is_last_line = true;

        return;
      }

      if self
        .break_at
        .is_some_and(|break_at| self.current.is_at_least(break_at.offset))
      {
        return;
      }

      // Overflowing, break at the earliest opportunity.
      if self.state == LineBreakState::Overflow
        && self
          .line
          .results
          .last()
          .is_some_and(|last| last.can_break_after)
      {
        self.state = LineBreakState::Trailing;
      }

      let item = &self.items()[self.current.item_index];

      match item.item_type {
        InlineItemType::Text => match &item.shape_result {
          Some(shape_result) if item.length() > 0 => self.handle_text(item, shape_result),
          _ => self.handle_empty_text(item),
        },
        InlineItemType::OpenTag => self.handle_open_tag(item),
        InlineItemType::CloseTag => self.handle_close_tag(item),
        InlineItemType::Control => self.handle_control_item(item),
        InlineItemType::Floating => self.handle_float(item, &FragmentationLayoutInput::default()),
        InlineItemType::BidiControl => self.handle_bidi_control_item(item),
        InlineItemType::BlockInInline => {
          self.handle_block_in_inline(item, &self.block_in_inline_layout_input());
        }
        // The rest does not trail a line, so a trailing line breaks before it.
        _ if self.state == LineBreakState::Trailing => return,
        InlineItemType::AtomicInline => self.handle_atomic_inline(item),
        InlineItemType::OutOfFlowPositioned => self.handle_out_of_flow_positioned(item),
        InlineItemType::ListMarker => {
          self.add_item(item);
          self.has_list_marker = true;
          self.move_to_next_of(item);
        }
      }
    }
  }

  /// Blink's `HandleEmptyText`: empty and fully collapsed text still gets a result, so every item
  /// shows up in the line. A break before it moves after it.
  fn handle_empty_text(&mut self, item: &'a InlineItem<'c>) {
    self.add_item_to(item, self.current.text_offset);
    self.move_break_after_last();
    self.move_to_next_of(item);
  }

  /// Blink's `HandleForcedLineBreak`, at a forced break, or before a block-in-inline without one.
  fn handle_forced_line_break(&mut self, item: Option<&'a InlineItem<'c>>) {
    // The last item may have overflowed.
    if self.handle_overflow_if_needed() {
      return;
    }

    if let Some(item) = item {
      let result = self.add_item(item);

      result.should_create_line_box = true;
      result.has_only_pre_wrap_trailing_spaces = true;
      result.has_only_bidi_trailing_spaces = true;
      result.can_break_after = true;
      self.move_to_next_of(item);

      // Close tags after the break join this line, which their edges show.
      while let Some(next) = self.items().get(self.current.item_index) {
        match next.item_type {
          InlineItemType::CloseTag => self.handle_close_tag(next),
          InlineItemType::Text if next.length() == 0 => self.handle_empty_text(next),
          _ => break,
        }
      }
    }

    self.hyphen_index = None;
    self.is_forced_break = true;
    self.line.has_forced_break = true;
    self.line.is_last_line = true;
    self.state = LineBreakState::Done;
  }

  /// Blink's `HandleControlItem`: newlines and tabs affect layout like text, without shaping.
  fn handle_control_item(&mut self, item: &'a InlineItem<'c>) {
    if item.text_type == TextItemType::ForcedLineBreak {
      self.handle_forced_line_break(Some(item));

      return;
    }

    match char_at(self.text(), item.start_offset()) {
      // The item's font must have a primary font.
      TAB
        if item
          .layout_object
          .is_some_and(|object| object.context().inline_font().primary_font().is_some()) =>
      {
        self.handle_text(item, &self.shape_tabs(item));
      }
      // `<wbr>` breaks whatever the wrapping. A generated opportunity makes no fragment, but
      // cutting the line back finds it.
      ZERO_WIDTH_SPACE => {
        let result = self.add_item(item);

        result.should_create_line_box |= !item.is_generated_for_line_break;
        result.can_break_after = true;
        self.move_to_next_of(item);
      }
      // <https://drafts.csswg.org/css-text-3/#white-space-processing>: a carriage return or form
      // feed renders nothing, and so does a control item for any other character.
      _ => self.handle_empty_text(item),
    }
  }

  /// The tabs of `item`, up to the next tab stops. Those come from the block's font, as Blink's
  /// `InlineNode::FontForTab`, and count from the container's edge, not from the floats beside the
  /// line. Only the first tab depends on where the line stands, so the lines that resume the item
  /// after it share one shape.
  fn shape_tabs(&self, item: &InlineItem<'_>) -> Rc<ShapeResult> {
    let is_resumed = self.current.text_offset > item.start_offset();
    let resumed_tabs = &mut self.items_data.breaks().resumed_tabs;

    if is_resumed
      && let Some((index, shape_result)) = resumed_tabs
      && *index == item.index
    {
      return Rc::clone(shape_result);
    }

    let block = &self.node.block.get().context;
    let style = item.style().unwrap_or(&block.style);

    let shape_result = Rc::new(ShapeResult::of_tabs(
      &block.inline_font(),
      item.direction(),
      &style.misc_inherited1_data.tab_size,
      block.zoom(),
      (self.end_position() + self.float_offset()).to_float(),
      item.start_offset()..item.end_offset(),
    ));

    if is_resumed {
      *resumed_tabs = Some((item.index, Rc::clone(&shape_result)));
    }
    shape_result
  }

  /// Blink's `HandleBidiControlItem`: entering characters act as open tags, popping ones as close
  /// tags.
  fn handle_bidi_control_item(&mut self, item: &'a InlineItem<'c>) {
    let character = char_at(self.text(), item.start_offset());
    let is_pop = matches!(
      character,
      POP_DIRECTIONAL_ISOLATE | POP_DIRECTIONAL_FORMATTING
    );

    if !is_pop
      && self.state == LineBreakState::Trailing
      && self
        .line
        .results
        .last()
        .is_some_and(|last| last.can_break_after)
    {
      self.move_to_next_of(item);
      self.state = LineBreakState::Done;

      return;
    }

    let can_break_after = !self.line.results.is_empty() && self.is_breakable_at(item.end_offset());

    self.add_item(item);

    if !(is_pop && self.move_break_after_last())
      && let Some(last) = self.line.results.last_mut()
    {
      last.can_break_after = can_break_after;
    }

    self.move_to_next_of(item);
  }

  /// Blink's `ComputeMinMaxContentSizeForBlockChild`.
  fn content_contribution(&mut self, node: BoxRef<'c>) -> LayoutUnit {
    let (min_size, max_size) = self.atomic_inline.min_max_sizes(node);

    if self.mode == LineBreakerMode::MinContent {
      min_size
    } else {
      max_size
    }
  }

  /// Blink's `HandleAtomicInline`.
  fn handle_atomic_inline(&mut self, item: &'a InlineItem<'c>) {
    let Some(object) = item.layout_object else {
      self.move_to_next_of(item);

      return;
    };
    let remaining_width = self.available_width_to_fit() - self.end_position();
    // Blink's `ComputeLineMarginsForVisualContainer`.
    let margins = LineBoxStrut::from_physical(
      object
        .node()
        .margin_px(self.constraint_space.percentage_basis()),
      TextDirection::Ltr,
    );

    if self.state == LineBreakState::Continue && remaining_width < LayoutUnit::ZERO {
      self.handle_overflow();

      // A negative margin may bring the box back onto the line that overflowed.
      if !self.line.has_overflow
        || item.index != self.current.item_index
        || margins.inline_sum() >= remaining_width
      {
        return;
      }

      self.state = LineBreakState::Continue;
      self.line.has_overflow = false;
    }

    // The last item may have ended with a hyphen, but more items follow.
    self.hyphen_index = None;

    let (inline_size, layout_result) = if self.mode == LineBreakerMode::Content
      && self.constraint_space.available_inline_size.is_some()
    {
      let result = self.atomic_inline.layout(object.node());

      (result.inline_size, Some(result))
    } else {
      (self.content_contribution(object.node()), None)
    };
    let inline_size = inline_size + margins.inline_sum();
    let can_break_after = self.auto_wrap;
    let result = self.add_item(item);

    result.margins = margins;
    result.layout_result = layout_result;
    result.inline_size = inline_size;
    result.should_create_line_box = true;
    result.can_break_after = can_break_after;
    self.position += inline_size;
    self.trailing_whitespace = WhitespaceState::None;
    self.move_to_next_of(item);
  }

  /// Blink's `ComputeInlineEndSize`.
  fn close_tag_inline_size(&self, item: &InlineItem<'_>) -> LayoutUnit {
    let Some(object) = item.layout_object else {
      return LayoutUnit::ZERO;
    };
    let node = object.node();
    let basis = self.constraint_space.percentage_basis();
    let direction = node.context.style.inherited_data.direction;

    [
      node.margin_px(basis),
      node.border_px(),
      node.padding_px(basis),
    ]
    .into_iter()
    .fold(LayoutUnit::ZERO, |size, edges| {
      size + LineBoxStrut::from_physical(edges, direction).inline_end
    })
  }

  /// Blink's `HandleOutOfFlowPositioned`.
  fn handle_out_of_flow_positioned(&mut self, item: &'a InlineItem<'c>) {
    let is_breakable = self.is_breakable_at(item.end_offset());

    self.add_item(item);

    // Which side of a break an out-of-flow box takes is not defined. "Text+SP OP Empty OOF Text"
    // breaks after it, "Text+SP OP OOF Text" does not.
    if let Some([previous, last]) = self.last_two() {
      last.can_break_after = previous.can_break_after || (previous.is_empty_text() && is_breakable);
    }

    self.move_to_next_of(item);
  }

  /// Blink's `HandleOpenTag`.
  fn handle_open_tag(&mut self, item: &'a InlineItem<'c>) {
    let basis = self.constraint_space.percentage_basis();
    let result = self.add_item(item);

    result.compute_open_tag(basis);

    // Inline edges keep a line box from being empty, since they affect line heights.
    if result.has_edges() && !item.is_empty_item {
      result.should_create_line_box = true;
    }

    let inline_size = result.inline_size;
    let end_edge = result.inline_end_edge();

    // A negative margin may bring the position back.
    if inline_size < LayoutUnit::ZERO
      && self.state == LineBreakState::Trailing
      && !self.can_fit_on_line()
      && self.end_position() + inline_size <= self.available_width_to_fit()
    {
      self.state = LineBreakState::Continue;
    }

    self.position += inline_size;

    if Self::clones_box_decorations(item) {
      self.cloned_edges.count += 1;
      self.cloned_edges.end += end_edge;
      self.cloned_edges.is_on_line = true;
      self.disable_score_line_break = true;
    }

    let was_auto_wrap = self.auto_wrap;

    if item.layout_object.is_some() {
      self.set_style(BreakTokenStyle::Item(item.index));
    }

    self.move_to_next_of(item);

    let can_break_before = self.is_breakable_at(item.start_offset());

    if !was_auto_wrap
      && self.auto_wrap
      && let Some([previous, _]) = self.last_two()
      && previous.item.item_type == InlineItemType::Text
    {
      previous.can_break_after = can_break_before;
    }
  }

  /// Blink's `HandleCloseTag`.
  fn handle_close_tag(&mut self, item: &'a InlineItem<'c>) {
    let inline_size = self.close_tag_inline_size(item);
    let result = self.add_item(item);

    result.inline_size = inline_size;
    result.should_create_line_box |= !item.is_empty_item;
    self.position += inline_size;

    if Self::clones_box_decorations(item) {
      self.cloned_edges.count = self.cloned_edges.count.saturating_sub(1);
      self.cloned_edges.end -= inline_size;
    }

    let was_auto_wrap = self.auto_wrap;

    let parent = item
      .parent_tag
      .and_then(|open| self.items_data.items[open as usize].parent_tag);
    self.set_style(parent.map_or(BreakTokenStyle::Block, |index| {
      BreakTokenStyle::Item(index as usize)
    }));
    self.move_to_next_of(item);

    // A break before a close tag moves after it, even when the tag is `nowrap`.
    if self.line.results.len() < 2 || self.move_break_after_last() {
      return;
    }

    let text = self.text();
    let offset = item.end_offset();
    let is_after_space = is_breakable_space(char_before(text, offset));
    let can_break_after = if was_auto_wrap {
      // Breaking before a breakable space when breaking before white space is allowed, or when
      // another breakable space precedes it.
      is_breakable_space(char_at(text, offset))
        && (is_after_space || !self.breaks_only_after_white_space())
        && !self.is_next_non_bidi_control_item_open_tag()
    } else {
      !is_after_space && self.is_breakable_at(offset)
    };

    if let Some(last) = self.line.results.last_mut() {
      last.can_break_after = can_break_after;
    }
  }

  /// Blink's `IsNextNonBidiControlItemOpenTag`.
  fn is_next_non_bidi_control_item_open_tag(&self) -> bool {
    self.items()[self.current.item_index..]
      .iter()
      .map(|item| item.item_type)
      .find(|&item_type| item_type != InlineItemType::BidiControl)
      == Some(InlineItemType::OpenTag)
  }

  /// Blink's `CreateBreakToken`: where the next line starts, none at the end.
  fn create_break_token(&self) -> Option<InlineBreakToken> {
    if self.is_finished() {
      return None;
    }

    Some(InlineBreakToken {
      style: self.current_style,
      start: self.current,
      is_forced_break: self.is_forced_break,
      has_cloned_box_decorations: self.cloned_edges.count != 0,
      is_past_first_formatted_line: !self.is_first_formatted_line || !self.line.is_empty_line,
      is_in_parallel_block_flow: false,
      block_break_token: self.block_in_inline_break_token_after()?,
    })
  }
}

#[cfg(test)]
mod tests;
