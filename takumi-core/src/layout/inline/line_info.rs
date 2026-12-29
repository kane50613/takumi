//! Blink's [`LineInfo`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/inline/line_info.cc),
//! without ruby or initial letters.

use std::rc::Rc;

use super::{
  inline_break_token::InlineBreakToken,
  inline_item::{CollapseType, InlineItemType},
  inline_item_result::{InlineItemResult, LayoutResult},
  inline_item_text_index::InlineItemTextIndex,
  inline_node_data::InlineNodeData,
};
use crate::{
  context::BoxStyle,
  fonts::shaping::shape_result_run::AdjustMidCluster,
  layout::{
    bfc_rect::BfcOffset, floats_utils::PositionedFloat,
    layout_result::LayoutResult as BoxLayoutResult,
  },
  layout_unit::LayoutUnit,
  style::{ComputedStyle, Direction as TextDirection, TextAlign},
  text::character::is_other_space_separator,
};

/// Blink's `IsHangingSpace`.
pub(super) fn is_hanging_space(c: char) -> bool {
  c == ' ' || is_other_space_separator(c)
}

/// `text-align`, or on the last line and the one before a forced break `text-align-last`, per
/// css-text-3 §6.3. Written from the spec, as Blink's `ComputedStyle::GetTextAlign` is LGPL.
/// <https://drafts.csswg.org/css-text-3/#text-align-last-property>
pub(crate) fn text_align(style: &ComputedStyle, is_last_line: bool) -> TextAlign {
  let text_align = style.inherited_data.text_align;

  if is_last_line {
    style.inherited_data.text_align_last.resolve(text_align)
  } else {
    text_align
  }
}

/// Blink's `LineInfo`: the items one line holds, and how it measures.
pub(crate) struct LineInfo<'a, 'c> {
  pub(crate) items_data: &'a InlineNodeData<'c>,
  pub(crate) line_style: &'c BoxStyle,
  pub(crate) results: Vec<InlineItemResult<'a, 'c>>,
  /// The line-left and block offsets of the line opportunity.
  pub(crate) bfc_offset: BfcOffset,
  pub(crate) break_token: Option<InlineBreakToken>,
  /// Where the floats and blocks-in-inline a page broke resume.
  #[cfg(feature = "fragmentation")]
  pub(crate) parallel_flow_break_tokens: Vec<InlineBreakToken>,
  available_width: LayoutUnit,
  width: LayoutUnit,
  /// The width of the spaces that hang past the line's end.
  hang_width: LayoutUnit,
  pub(crate) text_indent: LayoutUnit,
  /// The scale `text-fit` gives the line.
  pub(crate) text_fit_scale: f32,
  pub(crate) start: InlineItemTextIndex,
  pub(crate) end_item_index: usize,
  /// Where the text ends that justification spreads.
  end_offset_for_justify: usize,
  text_align: TextAlign,
  pub(crate) base_direction: TextDirection,
  pub(crate) is_last_line: bool,
  pub(crate) has_forced_break: bool,
  /// The line holds a block-in-inline alone.
  pub(crate) is_block_in_inline: bool,
  pub(crate) is_empty_line: bool,
  pub(crate) has_overflow: bool,
  pub(crate) has_trailing_spaces: bool,
}

impl<'a, 'c> LineInfo<'a, 'c> {
  pub(crate) fn new(
    items_data: &'a InlineNodeData<'c>,
    line_style: &'c BoxStyle,
    base_direction: TextDirection,
    start: InlineItemTextIndex,
  ) -> Self {
    Self {
      items_data,
      line_style,
      results: Vec::new(),
      bfc_offset: BfcOffset::default(),
      break_token: None,
      #[cfg(feature = "fragmentation")]
      parallel_flow_break_tokens: Vec::new(),
      available_width: LayoutUnit::ZERO,
      width: LayoutUnit::ZERO,
      hang_width: LayoutUnit::ZERO,
      text_indent: LayoutUnit::ZERO,
      text_fit_scale: 1.0,
      start,
      end_item_index: 0,
      end_offset_for_justify: 0,
      text_align: TextAlign::default(),
      base_direction,
      is_last_line: false,
      has_forced_break: false,
      is_block_in_inline: false,
      is_empty_line: false,
      has_overflow: false,
      has_trailing_spaces: false,
    }
  }

  /// Blink's `PropagateParallelFlowBreakToken` for a float the page broke, whose item starts at
  /// `start`.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn propagate_float_break(
    &mut self,
    positioned_float: &PositionedFloat,
    start: InlineItemTextIndex,
  ) {
    self
      .parallel_flow_break_tokens
      .extend(positioned_float.parallel_flow_break_token(start));
  }

  #[cfg(not(feature = "fragmentation"))]
  pub(crate) fn propagate_float_break(
    &mut self,
    _positioned_float: &PositionedFloat,
    _start: InlineItemTextIndex,
  ) {
  }

  /// What the line's block-in-inline gives the line.
  pub(crate) fn block_in_inline_layout_result(&self) -> Option<LayoutResult> {
    self
      .results
      .iter()
      .find(|result| result.item.item_type == InlineItemType::BlockInInline)
      .and_then(|result| result.layout_result)
  }

  /// The layout of the line's block-in-inline.
  pub(crate) fn block_in_inline_result(&self) -> Option<&Rc<BoxLayoutResult>> {
    self
      .results
      .iter()
      .find_map(|result| result.block_in_inline_result.as_ref())
  }

  /// Blink's `IsEndParagraph`.
  pub(crate) fn is_end_paragraph(&self) -> bool {
    self.break_token.is_none() || self.has_forced_break
  }

  pub(crate) fn text_align(&self) -> TextAlign {
    self.text_align
  }

  /// Blink's `UpdateTextAlign`: how the line aligns, and which of its spaces hang.
  pub(crate) fn update_text_align(&mut self) {
    self.text_align = text_align(&self.line_style.style, self.is_last_line);

    if self.has_trailing_spaces {
      (self.hang_width, self.end_offset_for_justify) = self.compute_trailing_space_width();
    } else if self.text_align == TextAlign::Justify {
      self.end_offset_for_justify = self.inflow_end_offset();
    }
  }

  /// Blink's `ComputeNeedsAccurateEndPosition`: whether the line's end is where it aligns.
  pub(crate) fn needs_accurate_end_position(&self) -> bool {
    match text_align(&self.line_style.style, false) {
      TextAlign::Start => false,
      TextAlign::End
      | TextAlign::Center
      | TextAlign::InternalCenter
      | TextAlign::WebkitCenter
      | TextAlign::Justify => true,
      TextAlign::Left | TextAlign::WebkitLeft => self.base_direction == TextDirection::Rtl,
      TextAlign::Right | TextAlign::WebkitRight => self.base_direction == TextDirection::Ltr,
    }
  }

  pub(crate) fn available_width(&self) -> LayoutUnit {
    self.available_width
  }

  pub(crate) fn width(&self) -> LayoutUnit {
    self.width.clamp_negative_to_zero()
  }

  /// Blink's `WidthForAlignment`.
  pub(crate) fn width_for_alignment(&self) -> LayoutUnit {
    self.width - self.hang_width
  }

  pub(crate) fn hang_width(&self) -> LayoutUnit {
    self.hang_width
  }

  pub(crate) fn set_width(&mut self, available_width: LayoutUnit, width: LayoutUnit) {
    self.available_width = available_width;
    self.width = width;
  }

  /// The indent and the items' widths.
  pub(crate) fn compute_width(&self) -> LayoutUnit {
    self
      .results
      .iter()
      .fold(self.text_indent, |width, result| width + result.inline_size)
  }

  pub(crate) fn start_offset(&self) -> usize {
    self.start.text_offset
  }

  pub(crate) fn end_offset_for_justify(&self) -> usize {
    debug_assert_eq!(self.text_align, TextAlign::Justify);

    self.end_offset_for_justify
  }

  /// Blink's `EndTextOffset`: where the next line starts.
  pub(crate) fn end_text_offset(&self) -> usize {
    match (
      &self.break_token,
      self.items_data.items.get(self.end_item_index),
    ) {
      (Some(break_token), _) => break_token.start.text_offset,
      (None, Some(item)) if self.end_item_index != 0 => item.start_offset(),
      _ => self.items_data.text_content.len(),
    }
  }

  /// Blink's `IsHyphenated`.
  pub(crate) fn is_hyphenated(&self) -> bool {
    self
      .results
      .iter()
      .rfind(|result| result.length() > 0)
      .is_some_and(|result| result.is_hyphenated)
  }

  /// Blink's `InflowEndOffset`: where the last item that takes space ends.
  fn inflow_end_offset(&self) -> usize {
    self
      .results
      .iter()
      .rev()
      .find(|result| {
        matches!(
          result.item.item_type,
          InlineItemType::Text | InlineItemType::Control | InlineItemType::AtomicInline
        )
      })
      .map_or(self.start_offset(), InlineItemResult::end_offset)
  }

  /// Blink's `ComputeTrailingSpaceWidth`: the width trailing spaces hang, and where the line
  /// ends without them.
  fn compute_trailing_space_width(&self) -> (LayoutUnit, usize) {
    let mut hang_width = LayoutUnit::ZERO;

    for result in self.results.iter().rev() {
      let item = result.item;

      if item.end_collapse_type == CollapseType::OpaqueToCollapsing || result.is_empty_text() {
        continue;
      }

      let (mut width, mut end_offset, mut is_all_spaces) = self.trailing_space_of(result);

      if width != LayoutUnit::ZERO {
        let style = item.style().map(|style| &style.inherited_data);
        let collapses =
          style.is_some_and(|style| style.white_space_collapse.should_collapse_white_spaces());
        let hangs = style.is_some_and(|style| {
          style.text_wrap_mode.should_wrap_line()
            && !style.white_space_collapse.should_break_spaces()
        });

        if !collapses && !hangs {
          if is_all_spaces {
            end_offset = item.end_offset();
          }

          return (hang_width, end_offset);
        }

        // Before a forced break only the part that overflows hangs.
        // <https://drafts.csswg.org/css-text-4/#conditionally-hang>
        if !collapses
          && hang_width == LayoutUnit::ZERO
          && (self.has_forced_break || self.is_last_line)
        {
          let overflow = width
            .min(self.width - self.available_width)
            .clamp_negative_to_zero();

          is_all_spaces &= overflow == width;
          width = overflow;
        }

        hang_width += width;
      }

      if !is_all_spaces {
        return (hang_width, end_offset);
      }
    }

    (hang_width, self.start_offset())
  }

  /// The width of the spaces `result` ends with, where the rest of it ends, and whether the spaces
  /// are all of it.
  fn trailing_space_of(&self, result: &InlineItemResult<'_, '_>) -> (LayoutUnit, usize, bool) {
    let end = result.end_offset();

    if result.item.item_type == InlineItemType::Control || result.has_only_pre_wrap_trailing_spaces
    {
      return (result.inline_size, end, true);
    }

    if result.item.item_type != InlineItemType::Text {
      return (LayoutUnit::ZERO, end, false);
    }

    let text = &self.items_data.text_content[result.text_offset.clone()];
    let length = text.trim_end_matches(is_hanging_space).len();

    let space_start = result.start_offset() + length;

    if length == 0 {
      return (result.inline_size, space_start, true);
    }

    let Some(view) = result.shape_result.as_ref().filter(|_| space_start < end) else {
      return (LayoutUnit::ZERO, space_start, false);
    };
    // Positions are visual, so the result's own direction tells which side the spaces are on,
    // where Blink takes the base direction and an RTL item ending in U+200A U+3000 breaks it.
    let shape_result = view.create_shape_result();
    let position = shape_result.position_for_offset(
      space_start as u32 - shape_result.start_index,
      AdjustMidCluster::ToEnd,
    );
    let width = if shape_result.is_rtl() {
      position
    } else {
      shape_result.width() - position
    };

    (LayoutUnit::from_float(width), space_start, false)
  }
}
