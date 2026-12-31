//! Lays the inline content of a block container out a line at a time, and places its list marker.

#[cfg(feature = "fragmentation")]
use std::collections::VecDeque;
use std::rc::Rc;

use crate::{
  geometry::{AvailableSpace, Size},
  layout::{
    bfc_rect::BfcOffset,
    block::{
      child::{ChildData, InflowChild},
      layout::BlockLayoutAlgorithm,
    },
    constraint_space::{BaselineAlgorithmType, CacheSlot, ConstraintSpace},
    fragmentation_layout_input::{ChildBreakToken, FragmentationLayoutInput},
    frame::LayoutFrame,
    inline::{
      atomic_inline::BoxAtomicInline,
      inline_break_token::InlineBreakToken,
      inline_child_layout_context::InlineChildLayoutContext,
      inline_item_result::{LayoutResult as ItemLayoutResult, LineBoxStrut},
      inline_layout_algorithm::{InlineLayoutAlgorithm, PlacedLine},
      inline_node::InlineNode,
      inline_node_data::InlineNodeData,
      line_breaker::AtomicInlineLayout,
      score_line_breaker::ScoreLineBreakContext,
      text_fit_utils::ParagraphScale,
    },
    layout_result::{LayoutResult, LayoutStatus},
    length_utils::margins_for,
    line_clamp_data::LineClampData,
    list_marker::inline_margins_for_outside,
    logical_rect::LogicalOffset,
    tree::{BoxId, BoxRef},
  },
  layout_unit::LayoutUnit,
  style::{Direction, TextFitMode, TextFitTarget, TextWrapStyle},
};

pub(in crate::layout) type PlacedMarker<'r> = (BoxRef<'r>, ItemLayoutResult, usize, LayoutUnit);
pub(super) type InlineLines<'a, 'r> = (Vec<PlacedLine<'a, 'r>>, Option<PlacedMarker<'r>>);

pub(super) struct InlineChild<'a, 'r> {
  node: InlineNode<'r>,
  items_data: &'a InlineNodeData<'r>,
  pub(super) context: InlineChildLayoutContext<'r>,
  pub(super) break_token: Option<InlineBreakToken>,
  pub(super) list_marker: Option<BoxRef<'r>>,
  pub(super) placed_marker: Option<PlacedMarker<'r>>,
  pub(super) lines: Vec<PlacedLine<'a, 'r>>,
  #[cfg(feature = "fragmentation")]
  pub(super) resumed_break_tokens: VecDeque<InlineBreakToken>,
}

impl<'a, 'r> InlineChild<'a, 'r> {
  fn new(
    node: InlineNode<'r>,
    items_data: &'a InlineNodeData<'r>,
    scale: Option<ParagraphScale>,
  ) -> Self {
    let mut context = InlineChildLayoutContext::default();
    if node.block.context.style.inherited_data.text_wrap_style != TextWrapStyle::Auto
      && !items_data.is_score_line_break_disabled
    {
      context.score_line_break_context = Some(ScoreLineBreakContext::default());
    }
    context.enable_measuring_mode_if_necessary(scale);
    Self {
      node,
      items_data,
      context,
      break_token: None,
      list_marker: items_data.list_marker(),
      placed_marker: None,
      lines: Vec::new(),
      #[cfg(feature = "fragmentation")]
      resumed_break_tokens: VecDeque::new(),
    }
  }

  pub(super) fn lay_out_line(
    &mut self,
    space: &ConstraintSpace,
    atomic_inline: &mut BoxAtomicInline<'_, 'r>,
  ) -> (LayoutResult, PlacedLine<'a, 'r>) {
    InlineLayoutAlgorithm::new(
      self.node,
      self.items_data,
      space,
      self.break_token.as_ref(),
      &mut self.context,
      atomic_inline,
    )
    .layout()
  }
}

fn block_offset_beside(
  result: &ItemLayoutResult,
  content_baseline: LayoutUnit,
  block_offset: &mut LayoutUnit,
) -> LayoutUnit {
  let marker_offset = *block_offset;
  let adjust = content_baseline - result.baseline_metrics(&LineBoxStrut::default()).ascent;
  if adjust >= LayoutUnit::ZERO {
    return marker_offset + adjust;
  }
  *block_offset -= adjust;
  marker_offset
}

impl<'r> BlockLayoutAlgorithm<'_, 'r> {
  pub(in crate::layout) fn layout_lines<'a>(
    &mut self,
    items_data: &'a InlineNodeData<'r>,
  ) -> Result<InlineLines<'a, 'r>, LayoutStatus> {
    let node = InlineNode::new(self.frame.tree.layout_box(self.frame.node));
    let scale = self.measure_paragraph_scale(node, items_data)?;
    let mut inline_child = InlineChild::new(node, items_data, Some(scale));
    self.layout_inline_child(&mut inline_child)?;
    #[cfg(feature = "fragmentation")]
    {
      self.frame.builder.token.has_unpositioned_list_marker = inline_child.list_marker.is_some();
    }
    Ok((inline_child.lines, inline_child.placed_marker))
  }

  #[inline(never)]
  fn measure_paragraph_scale(
    &mut self,
    node: InlineNode<'r>,
    items_data: &InlineNodeData<'r>,
  ) -> Result<ParagraphScale, LayoutStatus> {
    let text_fit = node.block.context.style.misc_inherited1_data.text_fit;
    let grows = text_fit.mode == TextFitMode::Grow;
    if text_fit.target != TextFitTarget::Consistent
      || (!grows && text_fit.mode != TextFitMode::Shrink)
    {
      return Ok(ParagraphScale::default());
    }
    let space = ConstraintSpace {
      cache_slot: CacheSlot::Measure,
      ..self.frame.space.without_fragmentation()
    };
    let input = FragmentationLayoutInput::default();
    let mut measuring = BlockLayoutAlgorithm::new(
      LayoutFrame::new(self.frame.tree, self.frame.node, &space, &input),
      LineClampData::default(),
    );
    let mut inline_child = InlineChild::new(node, items_data, None);
    measuring.clamp = self.clamp.clone();
    if let Err(status) = measuring
      .start()
      .and_then(|()| measuring.layout_inline_child(&mut inline_child))
    {
      match status {
        LayoutStatus::BfcBlockOffsetResolved => self.bfc_block_offset = measuring.bfc_block_offset,
        LayoutStatus::NeedsLineClampRelayout => self.clamp = measuring.clamp,
        _ => {}
      }
      return Err(status);
    }
    let scale = node.measure_per_block_scale(
      items_data,
      &inline_child.lines,
      self.available_inline_size(),
    );
    let off = if grows {
      scale.scale < 1.0
    } else {
      scale.scale > 1.0
    };
    Ok(if off {
      ParagraphScale::default()
    } else {
      scale
    })
  }

  fn layout_inline_child(
    &mut self,
    inline_child: &mut InlineChild<'_, 'r>,
  ) -> Result<(), LayoutStatus> {
    let style = self.frame.style;
    #[cfg(feature = "fragmentation")]
    if !self.resume_lines(inline_child) {
      self.frame.see_all_children();
      return Ok(());
    }
    loop {
      #[cfg(feature = "fragmentation")]
      if self.breaks_early_before(None)? {
        return Ok(());
      }
      self.handle_inflow(
        InflowChild::Line(&mut *inline_child),
        style,
        ChildBreakToken::default(),
      )?;
      #[cfg(feature = "fragmentation")]
      if inline_child.break_token.is_some() {
        inline_child.resumed_break_tokens.clear();
      } else {
        inline_child.break_token = inline_child.resumed_break_tokens.pop_front();
      }
      if inline_child.break_token.is_none() {
        self.frame.see_all_children();
        return Ok(());
      }
      if self.frame.has_inflow_child_break_inside() {
        return Ok(());
      }
    }
  }

  pub(super) fn atomic_inline(&mut self) -> BoxAtomicInline<'_, 'r> {
    let mut atomic_inline = BoxAtomicInline::new(self.frame.tree, self.inline_available_space());
    atomic_inline.cache_slot = self.frame.space.cache_slot;
    atomic_inline
  }

  pub(super) fn inline_available_space(&self) -> Size<AvailableSpace> {
    Size {
      width: AvailableSpace::Definite(self.available_inline_size().to_float()),
      height: self
        .percentage_size
        .block_size
        .map_or(AvailableSpace::MaxContent, |s| {
          AvailableSpace::Definite(s.to_float())
        }),
    }
  }

  pub(super) fn place_list_marker_beside_line(
    &mut self,
    inline_child: &mut InlineChild<'_, 'r>,
    line_ascent: LayoutUnit,
    has_line_box: bool,
    block_offset: &mut LayoutUnit,
  ) {
    if has_line_box && let Some(marker) = inline_child.list_marker.take() {
      let result = self.atomic_inline().layout(marker);
      let marker_offset = block_offset_beside(&result, line_ascent, block_offset);
      let float_offset = self.list_marker_intruded_float_offset(marker, marker_offset);
      inline_child.placed_marker = Some((marker, result, inline_child.lines.len(), float_offset));
    }
  }

  pub(super) fn place_list_marker_beside(
    &mut self,
    result: &LayoutResult,
    offset: &mut LogicalOffset,
  ) -> Result<(), LayoutStatus> {
    let Some(content_baseline) = result.first_baseline else {
      return Ok(());
    };
    let Some(marker) = self.list_marker.take() else {
      return Ok(());
    };
    let mut atomic_inline = self.atomic_inline();
    let marker_result = atomic_inline.lay_out_node(marker);
    let line_result = atomic_inline.line_result(marker, &marker_result);
    self.resolve_for_list_marker()?;
    let block_offset =
      block_offset_beside(&line_result, content_baseline, &mut offset.block_offset);
    let float_offset =
      self.list_marker_intruded_float_offset(self.frame.tree.layout_box(marker), block_offset);
    self.place_list_marker(marker, marker_result, float_offset, block_offset);
    Ok(())
  }

  pub(super) fn place_list_marker_at_top(&mut self) -> Result<(), LayoutStatus> {
    let Some(marker) = self.list_marker.take() else {
      return Ok(());
    };
    let result = self.atomic_inline().lay_out_node(marker);
    self.resolve_for_list_marker()?;
    self.grow_to(result.size.block_size);
    self.place_list_marker(marker, result, LayoutUnit::ZERO, LayoutUnit::ZERO);
    Ok(())
  }

  fn resolve_for_list_marker(&mut self) -> Result<(), LayoutStatus> {
    if self.bfc_block_offset.is_none() {
      self.resolve_here()?;
    }
    Ok(())
  }

  fn place_list_marker(
    &mut self,
    marker: BoxId,
    result: Rc<LayoutResult>,
    float_offset: LayoutUnit,
    block_offset: LayoutUnit,
  ) {
    let node = self.frame.tree.layout_box(marker);
    let inline_offset =
      inline_margins_for_outside(&node.context, result.size.inline_size).0 + float_offset;
    self.place(
      marker,
      ChildBreakToken::default(),
      result,
      LogicalOffset::new(inline_offset, block_offset),
    );
  }

  fn list_marker_intruded_float_offset(
    &mut self,
    marker: BoxRef<'_>,
    block_offset: LayoutUnit,
  ) -> LayoutUnit {
    let Some(bfc_block_offset) = self.bfc_block_offset else {
      return LayoutUnit::ZERO;
    };
    let origin = BfcOffset::new(
      self.bfc_offset().line_offset + self.border_padding.inline_start,
      bfc_block_offset + block_offset,
    );
    let available = self.available_inline_size();
    let direction = marker.context.style.inherited_data.direction;
    let opp =
      self
        .exclusion_space
        .find_layout_opportunity(origin, available, direction, LayoutUnit::ZERO);
    match direction {
      Direction::Ltr => opp.rect.line_start_offset() - origin.line_offset,
      Direction::Rtl => origin.line_offset + available - opp.rect.line_end_offset(),
    }
    .clamp_negative_to_zero()
  }

  pub(super) fn add_baselines_of(
    &mut self,
    child: BoxId,
    data: &ChildData<'_, 'r>,
    result: &LayoutResult,
    block_offset: LayoutUnit,
  ) {
    let is_inline_block = self.frame.space.baseline_algorithm == BaselineAlgorithmType::InlineBlock;
    if is_inline_block && self.frame.tree.is_table(child) {
      return;
    }
    let last = if is_inline_block && result.forces_inline_baseline_synthesis(data.style) {
      let margins = margins_for(
        data.style,
        self.percentage_size.inline_size,
        self.frame.space.direction,
      );
      Some(result.size.block_size + margins.block_end)
    } else if !is_inline_block || result.use_last_baseline_for_inline_baseline {
      result.last_baseline
    } else {
      result.first_baseline
    };
    self.add_baselines(block_offset, result.first_baseline, last);
  }

  pub(super) fn add_baselines(
    &mut self,
    block_offset: LayoutUnit,
    first: Option<LayoutUnit>,
    last: Option<LayoutUnit>,
  ) {
    if self.clamp.data.is_past_clamp_point() {
      return;
    }
    self.first_baseline = self
      .first_baseline
      .or_else(|| first.map(|f| block_offset + f));
    self.last_baseline = last.map(|l| block_offset + l).or(self.last_baseline);
  }
}

#[cfg(test)]
mod tests {
  use crate::{
    geometry::{AvailableSpace, Size},
    layout::{
      inline::testing::{read_lines, render_tree},
      node::Node,
      tree::LayoutResults,
    },
    layout_unit::LayoutUnit,
  };

  const SQUARE_DATA_URI: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABgAAAAYCAYAAADgdz34AAAAJUlEQVR42mNQTX79n5aYYdSCUQtGLRi1YNSCUQtGLRi1YGhYAABNdoDMrNJeUAAAAABJRU5ErkJggg==";
  const ITEM_CSS: &str = ".item { display: list-item; list-style-type: decimal; width: 100px; padding-left: 6px; border-left: 2px solid }";

  fn marker_layout_x(css: &str) -> (f32, f32) {
    let boxes = render_tree(
      [Node::container([Node::text("item")]).with_class_name("item")],
      css,
    );
    let results = LayoutResults::compute_document(
      &boxes,
      Size {
        width: AvailableSpace::Definite(200.0),
        height: AvailableSpace::MaxContent,
      },
    );
    let item = boxes.root().child(0);
    let marker = item.marker().expect("marker box");
    let layout = results
      .fragment_layout(marker.id, 0)
      .expect("marker layout");
    (layout.location.x, layout.size.width)
  }

  #[test]
  fn a_marker_hangs_outside_the_item_border_box() {
    let (x, width) = marker_layout_x(ITEM_CSS);
    assert_eq!(x, -width);
  }

  #[test]
  fn a_right_to_left_marker_hangs_past_the_right_edge() {
    let (x, _) = marker_layout_x(&format!("{ITEM_CSS} .item {{ direction: rtl }}"));
    assert_eq!(x, 100.0);
  }

  #[test]
  fn a_taller_marker_pushes_the_line_down() {
    let tree = render_tree(
      [Node::container([Node::text("item")]).with_class_name("item")],
      &format!(".item {{ display: list-item; list-style-image: url({SQUARE_DATA_URI}) }}"),
    );
    let item = tree.root().child(0);
    let (top, ascent) = read_lines(item, 100.0, |_, lines| {
      (lines[0].line_top(), lines[0].metrics.ascent)
    });
    assert_eq!(top, Some(LayoutUnit::from_int(24) - ascent));
  }
}
