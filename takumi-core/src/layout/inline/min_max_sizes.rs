//! Blink's [`InlineNode::ComputeMinMaxSizes`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/inline/inline_node.cc),
//! without initial letters, ruby, SVG text, or `max-content-sizing`.

use crate::{
  style::{LineBreak, WordBreak},
  text::line_break_iterator::BreakOptions,
};
use std::rc::Rc;

use super::{
  inline_box_state::InlineBoxState,
  inline_item::{InlineItemType, LayoutObject},
  inline_item_result::LineBoxStrut,
  inline_node::InlineNode,
  inline_node_data::{InlineNodeData, TextLine},
  line_breaker::{AtomicInlineLayout, LineBreaker, LineBreakerMode},
  line_info::is_hanging_space,
};
use crate::{
  fonts::shaping::shape_result::ShapeResult,
  layout::{
    constraint_space::ConstraintSpace,
    exclusions::layout_opportunity::LineLayoutOpportunity,
    floats_utils::{Clear, Float},
    min_max_sizes::MinMaxSizes,
    tree::BoxRef,
  },
  layout_unit::LayoutUnit,
  style::Direction as TextDirection,
  text::character::SOFT_HYPHEN,
};

impl<'c> InlineNode<'c> {
  /// A single text item whose unbroken width is its shape's width.
  pub(super) fn unbroken_text<'a>(
    self,
    data: &'a InlineNodeData<'c>,
  ) -> Option<&'a Rc<ShapeResult>> {
    if self
      .block
      .context
      .style
      .misc_inherited1_data
      .text_indent
      .amount
      .may_be_nonzero()
    {
      return None;
    }
    if let Some((_, shape)) = data.items.plain() {
      return shape.is_start_safe_to_break().then_some(shape);
    }
    let [item] = data.items.as_slice() else {
      return None;
    };
    if item.item_type != InlineItemType::Text
      || !item.is_normal_text()
      || !item
        .style()?
        .inherited_data
        .white_space_collapse
        .should_collapse_white_spaces()
      || data.text_content.starts_with(' ')
      || data.text_content.ends_with(is_hanging_space)
    {
      return None;
    }
    item
      .shape_result
      .as_ref()
      .filter(|shape| shape.is_start_safe_to_break() && !data.text_content.ends_with(SOFT_HYPHEN))
  }

  /// The width and metrics of the line the same text fills, when nothing resizes or clamps it.
  pub(super) fn unbroken_line<'a>(self, data: &'a InlineNodeData<'c>) -> Option<&'a TextLine> {
    let shape = self.unbroken_text(data)?;
    if self.should_apply_text_fit(data) || self.block.context.style.line_clamp().is_some() {
      return None;
    }
    Some(data.line.get_or_init(|| {
      let mut state = InlineBoxState::new(&self.block.get().context);
      state.compute_text_metrics(None);
      if state.include_used_fonts {
        state.accumulate_used_fonts(shape.run_fonts(), 1.0);
      }
      let mut metrics = state.metrics;
      if data.trim != (false, false) {
        state.trim_metrics(&state.font, &mut metrics, data.trim, 1.0);
      }
      TextLine {
        width: shape.snapped_width(),
        metrics,
        top: state.text_top,
        height: state.text_line_height(),
      }
    }))
  }

  /// Blink's `ComputeMinMaxSizes`.
  pub(crate) fn compute_min_max_sizes(
    self,
    items_data: &InlineNodeData<'c>,
    atomic_inline: &mut dyn AtomicInlineLayout<'c>,
  ) -> MinMaxSizes {
    if let Some(shape) = self.unbroken_text(items_data)
      && let Some(style) = items_data.items.plain().map_or_else(
        || items_data.items[0].style(),
        |(object, _)| Some(object.style()),
      )
    {
      let rules = &style.misc_inherited_data;
      let end = items_data.text_content.len();
      if !style.inherited_data.text_wrap_mode.should_wrap_line()
        || (rules.line_break != LineBreak::Anywhere
          && rules.word_break != WordBreak::BreakWord
          && !rules.overflow_wrap.is_anywhere()
          && items_data
            .break_iterator(BreakOptions::for_style(style, false))
            .next_break_opportunity(1, end)
            == end)
      {
        let width = shape.snapped_width().clamp_negative_to_zero();
        return MinMaxSizes {
          min_size: width,
          max_size: width,
        };
      }
    }
    let min_size =
      self.compute_content_size(items_data, LineBreakerMode::MinContent, atomic_inline);
    let max_size = match self.unbroken_text(items_data) {
      Some(shape) => shape.snapped_width(),
      None => self.compute_content_size(items_data, LineBreakerMode::MaxContent, atomic_inline),
    };
    // A negative `text-indent` can make the min-content size the larger.
    MinMaxSizes {
      min_size,
      max_size: max_size.max(min_size),
    }
  }

  /// Blink's `ComputeContentSize`: the widest line, with its floats, when the lines break as
  /// `mode` says.
  fn compute_content_size(
    self,
    items_data: &InlineNodeData<'c>,
    mode: LineBreakerMode,
    atomic_inline: &mut dyn AtomicInlineLayout<'c>,
  ) -> LayoutUnit {
    let direction = self.block.context.style.inherited_data.direction;
    let available_inline_size = match mode {
      LineBreakerMode::MinContent => LayoutUnit::ZERO,
      LineBreakerMode::MaxContent | LineBreakerMode::Content => LayoutUnit::MAX,
    };
    let space = ConstraintSpace::new(None, direction);
    let mut result = LayoutUnit::ZERO;
    // Float sizes need the layout object borrowed by the breaker.
    let mut float_lines = Vec::new();
    let mut line_breaker = LineBreaker::new(
      self,
      items_data,
      mode,
      &space,
      LineLayoutOpportunity::new(available_inline_size),
      None,
      &mut *atomic_inline,
    );

    loop {
      let line_info = line_breaker.next_line();

      if line_info.results.is_empty() {
        break;
      }

      let floats: Vec<_> = line_info
        .results
        .iter()
        .filter(|item_result| item_result.item.item_type == InlineItemType::Floating)
        .filter_map(|item_result| item_result.item.layout_object.map(LayoutObject::node))
        .collect();

      if floats.is_empty() {
        result = result.max(line_info.width());
      } else {
        float_lines.push((line_info.width(), floats));
      }

      if line_breaker.is_finished() {
        break;
      }
    }

    drop(line_breaker);

    // Blink's `FloatsMaxSize::ComputeMaxSizeForLine`. A clear starts a new group of floats.
    for (inline_size, floats) in float_lines {
      let mut previous = Float::None;
      let mut width = LayoutUnit::ZERO;
      for node in floats {
        let (min_size, max_size) = atomic_inline.min_max_sizes(node);
        let margins = float_inline_margins(node, direction);
        if mode == LineBreakerMode::MinContent {
          result = result.max(min_size + margins);
          continue;
        }

        let style = &node.context.style.base_data;
        if matches!(
          (previous, style.clear.resolve(direction)),
          (Float::Left, Clear::Both | Clear::Left) | (Float::Right, Clear::Both | Clear::Right)
        ) {
          result = result.max(inline_size + width);
          width = LayoutUnit::ZERO;
        }

        width += (max_size + margins).clamp_negative_to_zero();
        previous = style.float.resolve(direction);
      }
      result = result.max(inline_size + width);
    }

    result
  }
}

/// The inline sum of `node`'s margins in a container of `direction`, whose width is not known yet.
fn float_inline_margins(node: BoxRef<'_>, direction: TextDirection) -> LayoutUnit {
  LineBoxStrut::from_physical(node.margin_px(0.0), direction).inline_sum()
}

#[cfg(test)]
mod tests {
  use crate::layout::{
    inline::{
      inline_node::InlineNode,
      testing::{TestAtomicInline, render_tree, span},
    },
    min_max_sizes::MinMaxSizes,
    node::Node,
  };

  /// Blink's `MinMaxTest`, at 6px a character where Ahem has 10px; lengths in px stay.
  fn min_max(children: impl Into<Vec<Node>>, css: &str) -> (f32, f32) {
    let block = render_tree(children, css);
    let node = InlineNode::new(block.root());
    let data = node.prepare_layout();
    let MinMaxSizes { min_size, max_size } =
      node.compute_min_max_sizes(&data, &mut TestAtomicInline);

    (min_size.to_float(), max_size.to_float())
  }

  #[test]
  fn words() {
    assert_eq!(min_max([Node::text("AB CDEF")], ""), (24.0, 42.0));
  }

  /// The element boundary is in the middle of a word.
  #[test]
  fn word_across_elements() {
    assert_eq!(min_max([Node::text("A B"), span("C D")], ""), (12.0, 36.0));
  }

  #[test]
  fn pre_wrap_trailing_spaces() {
    assert_eq!(
      min_max(
        [Node::text("12345 6789 ")],
        ".container { white-space: pre-wrap }"
      ),
      (30.0, 66.0)
    );
  }

  #[test]
  fn text_indent() {
    assert_eq!(
      min_max(
        [Node::text("6 12345 12")],
        ".container { text-indent: 50px }"
      ),
      (56.0, 110.0)
    );
  }

  #[test]
  fn negative_text_indent() {
    assert_eq!(
      min_max(
        [Node::text("43210123 1234 12")],
        ".container { text-indent: -50px }"
      ),
      (24.0, 46.0)
    );
  }

  #[test]
  fn floats() {
    assert_eq!(
      min_max(
        [
          Node::text("XXX "),
          Node::container([]).with_class_name("left"),
          Node::text(" XXXX"),
        ],
        ".left { float: left; width: 50px }",
      ),
      (50.0, 98.0)
    );
  }

  /// A float that clears the one before it starts another line of floats.
  #[test]
  fn floats_with_clearance() {
    assert_eq!(
      min_max(
        [
          Node::text("XXX "),
          Node::container([]).with_class_name("left"),
          Node::container([]).with_class_name("right"),
          Node::container([]).with_class_name("left"),
          Node::text(" XXX"),
        ],
        ".left { float: left; width: 40px } .right { float: right; clear: left; width: 50px }",
      ),
      (50.0, 132.0)
    );
  }
}
