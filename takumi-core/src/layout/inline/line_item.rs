//! What a laid-out line holds, in the order it is drawn.

use std::{ops::Range, rc::Rc};

use super::{
  inline_box_state::TextLineHeight,
  inline_item::{InlineItem, LayoutObject},
  inline_item_result::LayoutResult,
  inline_item_text_index::InlineItemTextIndex,
  text_fit_scale::TextFitScale,
};
use crate::{
  fonts::shaping::shape_result_view::ShapeResultView,
  layout::{
    constraint_space::ConstraintSpace,
    floats_utils::PositionedFloat,
    layout_result::LayoutResult as BoxLayoutResult,
    logical_rect::{LogicalOffset, LogicalSize},
    tree::RenderNode,
  },
  layout_unit::LayoutUnit,
  style::Direction as TextDirection,
};

/// A piece of text on a line.
#[derive(Clone)]
pub(crate) struct LineText<'a, 'c> {
  /// The item the text comes from, or `None` for an ellipsis.
  pub(crate) item: Option<&'a InlineItem<'c>>,
  pub(crate) object: Option<LayoutObject<'c>>,
  pub(crate) shape_result: Option<Rc<ShapeResultView>>,
  pub(crate) text_fit_scale: Option<TextFitScale>,
  /// The range in `generated`, or in the paragraph's text.
  pub(crate) range: Range<usize>,
  /// The text of a hyphen or an ellipsis, which the paragraph does not have.
  pub(crate) generated: Option<String>,
  pub(crate) line_height: TextLineHeight,
}

impl LineText<'_, '_> {
  pub(crate) fn slice<'t>(&'t self, paragraph: &'t str) -> &'t str {
    &self.generated.as_deref().unwrap_or(paragraph)[self.range.clone()]
  }

  pub(crate) fn scale(&self) -> f32 {
    self.text_fit_scale.as_ref().map_or(1.0, |fit| fit.scale)
  }
}

/// The part of an inline box on one line, or one of its parts when bidi splits it.
#[derive(Clone)]
pub(crate) struct InlineBoxFragment<'c> {
  pub(crate) node: &'c RenderNode,
  pub(crate) size: LogicalSize,
  /// The border and padding above the content.
  pub(crate) line_over_edge: LayoutUnit,
  pub(crate) has_line_left_edge: bool,
  pub(crate) has_line_right_edge: bool,
  /// Whether it starts on this line with an edge that takes room.
  pub(crate) has_visible_start: bool,
  /// Whether it only wraps a block, and draws nothing itself.
  pub(crate) is_opaque: bool,
  /// How many of the items after it are inside it.
  pub(crate) descendants: usize,
}

#[derive(Clone)]
pub(crate) enum LineContent<'a, 'c> {
  Text(LineText<'a, 'c>),
  AtomicInline {
    node: &'c RenderNode,
    layout_result: LayoutResult,
  },
  BlockInInline {
    node: &'c RenderNode,
    layout_result: LayoutResult,
    result: Rc<BoxLayoutResult>,
  },
  Float {
    node: &'c RenderNode,
    positioned_float: PositionedFloat,
  },
  /// A float that goes below the line, placed once the line's height is known.
  UnpositionedFloat {
    node: &'c RenderNode,
    start: InlineItemTextIndex,
  },
  OutOfFlow {
    node: &'c RenderNode,
    container_direction: TextDirection,
  },
  BidiControl,
  InlineBox(InlineBoxFragment<'c>),
}

#[derive(Clone)]
pub(crate) struct PlacedItem<'a, 'c> {
  pub(crate) content: LineContent<'a, 'c>,
  /// From the line's left edge and its baseline, and from its top once the line is finished.
  pub(crate) offset: LogicalOffset,
  /// The advance on the line.
  pub(crate) inline_size: LayoutUnit,
  pub(crate) block_size: LayoutUnit,
  /// The innermost inline box around it, in the line's list of boxes.
  pub(crate) parent: Option<usize>,
  pub(crate) bidi_level: u8,
  /// Whether an ellipsis or a line clamp hides it.
  pub(crate) is_hidden: bool,
}

impl<'a, 'c> PlacedItem<'a, 'c> {
  pub(crate) fn new(content: LineContent<'a, 'c>) -> Self {
    Self {
      content,
      offset: LogicalOffset::default(),
      inline_size: LayoutUnit::ZERO,
      block_size: LayoutUnit::ZERO,
      parent: None,
      bidi_level: 0,
      is_hidden: false,
    }
  }

  pub(crate) fn text(&self) -> Option<&LineText<'a, 'c>> {
    match &self.content {
      LineContent::Text(text) => Some(text),
      _ => None,
    }
  }

  pub(crate) fn inline_box(&self) -> Option<&InlineBoxFragment<'c>> {
    match &self.content {
      LineContent::InlineBox(fragment) => Some(fragment),
      _ => None,
    }
  }

  /// Whether it takes a place on the line. A box with content leaves that to the content.
  pub(crate) fn is_in_flow(&self) -> bool {
    match &self.content {
      LineContent::Text(text) => text.item.is_some(),
      LineContent::AtomicInline { .. } | LineContent::BlockInInline { .. } => true,
      LineContent::InlineBox(fragment) => fragment.descendants == 0,
      _ => false,
    }
  }
}

/// Moves relatively positioned boxes, with everything inside them.
pub(crate) fn apply_relative_positions(items: &mut [PlacedItem<'_, '_>], space: &ConstraintSpace) {
  for index in 0..items.len() {
    let (node, descendants) = match &items[index].content {
      LineContent::InlineBox(fragment) => (fragment.node, fragment.descendants),
      LineContent::AtomicInline { node, .. } | LineContent::Float { node, .. } => (*node, 0),
      _ => continue,
    };

    if !node.context.style.base_data.position.is_relative() {
      continue;
    }

    let offset = space.compute_relative_offset_for_inline(node);

    for item in &mut items[index..=index + descendants] {
      item.offset += offset;
    }
  }
}
