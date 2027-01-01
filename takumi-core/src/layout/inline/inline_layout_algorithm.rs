//! Blink's [`InlineLayoutAlgorithm`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/inline/inline_layout_algorithm.cc).

use std::rc::Rc;

use super::{
  inline_break_token::InlineBreakToken,
  inline_child_layout_context::InlineChildLayoutContext,
  inline_item::InlineItemType,
  inline_item_result::InlineItemResult,
  inline_item_text_index::InlineItemTextIndex,
  inline_node::InlineNode,
  inline_node_data::{InlineNodeData, TextLine},
  justification_utils::apply_justification,
  leading_floats::{LeadingFloat, LeadingFloats},
  line_breaker::{AtomicInlineLayout, LineBreaker, LineBreakerMode},
  line_builder::{LineBuilder, LineEntry, LineEntryKind, LineText, apply_relative_positions},
  line_info::LineInfo,
  line_truncator::truncate_line,
  line_widths::LineWidths,
  score_line_breaker::{ScoreLineBreakContext, find_break_points},
  text_fit_utils::LineFitter,
};
use crate::{
  fonts::font_height::FontHeight,
  layout::{
    bfc_rect::BfcOffset,
    constraint_space::{AdjoiningObjectTypes, ConstraintSpace},
    exclusions::{
      exclusion_space::ExclusionSpace,
      layout_opportunity::{LayoutOpportunity, LineLayoutOpportunity},
    },
    floats_utils::{
      Clear, Float, PositionedFloat, UnpositionedFloat, adjust_to_clearance, position_float,
    },
    fragmentation_layout_input::FragmentationLayoutInput,
    layout_result::{LayoutResult as BoxLayoutResult, LayoutStatus},
    logical_rect::{LogicalOffset, LogicalSize},
    margin_strut::MarginStrut,
    tree::{BoxRef, NodeOrigin},
  },
  layout_unit::LayoutUnit,
  style::{BlockEllipsis, Direction as TextDirection, TextAlign, TextOverflow, TextWrapStyle},
};

pub(crate) struct PlacedLine<'a, 'c> {
  pub(crate) items: Vec<LineEntry<'a, 'c>>,
  pub(crate) metrics: FontHeight,
  pub(crate) bfc_line_offset: LayoutUnit,
  pub(crate) has_line_box: bool,
  pub(crate) static_top: LayoutUnit,
  pub(crate) inline_size: LayoutUnit,
  pub(crate) block_size: LayoutUnit,
  pub(crate) is_empty_line_box: bool,
  pub(crate) is_hidden_due_to_layout: bool,
  #[cfg(feature = "fragmentation")]
  pub(crate) is_line_for_parallel_flow: bool,
  #[cfg(test)]
  pub(crate) text_fit_scale: f32,
}

impl<'a, 'c> PlacedLine<'a, 'c> {
  pub(crate) fn line_top(&self) -> Option<LayoutUnit> {
    self.has_line_box.then_some(self.static_top)
  }

  fn empty() -> Self {
    Self {
      items: Vec::new(),
      metrics: FontHeight::empty(),
      bfc_line_offset: LayoutUnit::ZERO,
      has_line_box: false,
      static_top: LayoutUnit::ZERO,
      inline_size: LayoutUnit::ZERO,
      block_size: LayoutUnit::ZERO,
      is_empty_line_box: false,
      is_hidden_due_to_layout: false,
      #[cfg(feature = "fragmentation")]
      is_line_for_parallel_flow: false,
      #[cfg(test)]
      text_fit_scale: 1.0,
    }
  }

  pub(crate) fn of_measured(
    items_data: &'a InlineNodeData<'c>,
    measured: &TextLine,
    (line_left, line_top, width): (LayoutUnit, LayoutUnit, LayoutUnit),
  ) -> Self {
    let (item, object, shape_result, bidi_level) =
      if let Some((object, shape)) = items_data.items.plain() {
        (None, Some(*object), Some(Rc::clone(shape)), 0)
      } else {
        let item = &items_data.items[0];
        (
          Some(item),
          item.layout_object,
          item.shape_result.clone(),
          item.bidi_level(),
        )
      };
    let mut line = Self::empty();
    line.metrics = measured.metrics;
    line.block_size = line.line_height();
    line.bfc_line_offset = line_left;
    line.has_line_box = true;
    line.static_top = line_top;
    line.inline_size = width;
    let mut entry = LineEntry::at(
      LogicalOffset::new(LayoutUnit::ZERO, measured.top + measured.metrics.ascent),
      width,
      LineEntryKind::Text(LineText {
        item,
        object,
        shape_result,
        text_fit_scale: None,
        range: 0..items_data.text_content.len(),
        generated: None,
        line_height: measured.height,
      }),
    );
    entry.bidi_level = bidi_level;
    line.items = vec![entry];
    line
  }

  pub(crate) fn place_in_content(&mut self, top: LayoutUnit, has_line_box: bool, delta: BfcOffset) {
    self.bfc_line_offset += delta.line_offset;
    self.static_top = top;
    self.has_line_box = has_line_box;
    for item in &mut self.items {
      if let LineEntryKind::Float {
        positioned_float, ..
      } = &mut item.content
      {
        positioned_float.bfc_offset = positioned_float.bfc_offset + delta;
      }
    }
  }

  pub(crate) fn line_height(&self) -> LayoutUnit {
    if self.metrics.is_empty() {
      LayoutUnit::ZERO
    } else {
      self.metrics.line_height().clamp_negative_to_zero()
    }
  }

  pub(crate) fn baseline(&self) -> Option<LayoutUnit> {
    match self.items.iter().find_map(|c| match &c.content {
      LineEntryKind::Block { layout_result, .. } => Some(layout_result),
      _ => None,
    }) {
      Some(layout_result) => layout_result.baseline,
      None => Some(self.metrics.ascent),
    }
  }

  #[cfg(feature = "fragmentation")]
  pub(crate) fn block_in_inline(&self) -> Option<(BoxRef<'c>, &Rc<BoxLayoutResult>)> {
    self.items.iter().find_map(|c| match &c.content {
      LineEntryKind::Block { node, result, .. } => Some((*node, result)),
      _ => None,
    })
  }
}

impl TextAlign {
  /// Blink's `LineOffsetForTextAlign`: how far `space_left` moves a line. A line wider than its box
  /// spills out on its end side.
  pub(crate) fn line_offset_for_text_align(
    self,
    direction: TextDirection,
    space_left: LayoutUnit,
  ) -> LayoutUnit {
    let is_ltr = direction == TextDirection::Ltr;
    let text_align = match self {
      Self::Justify => Self::Start,
      text_align => text_align,
    };

    match text_align.resolve(direction) {
      Self::Left if is_ltr => LayoutUnit::ZERO,
      Self::Left => space_left.clamp_positive_to_zero(),
      // In RTL, trailing spaces sit on the line's left.
      Self::Right if !is_ltr => space_left,
      Self::Right => space_left.clamp_negative_to_zero(),
      _ if is_ltr || space_left > LayoutUnit::ZERO => (space_left / 2).clamp_negative_to_zero(),
      _ => space_left,
    }
  }
}

/// Blink's `LineBreakStrategy`: the greedy line breaker, `text-wrap: balance`, or `pretty`.
#[derive(Debug, Clone, Copy, Default)]
struct LineBreakStrategy {
  /// `balance` starts on the paragraph's first line.
  initiate_balancing: bool,
  use_score_line_break: bool,
}

impl LineBreakStrategy {
  fn new(
    context: &InlineChildLayoutContext<'_>,
    text_wrap: TextWrapStyle,
    break_token: Option<&InlineBreakToken>,
  ) -> Self {
    let score_context = context.score_line_break_context.as_ref();

    match text_wrap {
      TextWrapStyle::Balance => {
        let initiate_balancing = break_token.is_none();

        Self {
          initiate_balancing,
          use_score_line_break: initiate_balancing && score_context.is_some(),
        }
      }
      TextWrapStyle::Pretty => Self {
        initiate_balancing: false,
        use_score_line_break: score_context.is_some_and(ScoreLineBreakContext::is_active),
      },
      TextWrapStyle::Auto => Self::default(),
    }
  }

  /// Blink's `NeedsToPrepare`.
  fn needs_to_prepare(self) -> bool {
    self.initiate_balancing || self.use_score_line_break
  }
}

/// Blink's `LineClampState`: how a line shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LineClampState {
  Show,
  Hide,
  LineClampEllipsis,
  TextOverflowEllipsis,
}

/// Blink's `InlineLayoutAlgorithm`: lays out one line of an inline formatting context.
pub(crate) struct InlineLayoutAlgorithm<'s, 'a, 'c> {
  node: InlineNode<'c>,
  items_data: &'a InlineNodeData<'c>,
  constraint_space: &'s ConstraintSpace,
  break_token: Option<&'s InlineBreakToken>,
  context: &'s mut InlineChildLayoutContext<'c>,
  atomic_inline: &'s mut dyn AtomicInlineLayout<'c>,
  exclusion_space: ExclusionSpace,
  line: PlacedLine<'a, 'c>,
  apply_text_fit: bool,
  adjoining_object_types: AdjoiningObjectTypes,
}

impl<'s, 'a, 'c> InlineLayoutAlgorithm<'s, 'a, 'c> {
  pub(crate) fn new(
    node: InlineNode<'c>,
    items_data: &'a InlineNodeData<'c>,
    constraint_space: &'s ConstraintSpace,
    break_token: Option<&'s InlineBreakToken>,
    context: &'s mut InlineChildLayoutContext<'c>,
    atomic_inline: &'s mut dyn AtomicInlineLayout<'c>,
  ) -> Self {
    Self {
      node,
      items_data,
      constraint_space,
      break_token,
      context,
      atomic_inline,
      exclusion_space: constraint_space
        .exclusion_space
        .as_deref()
        .cloned()
        .unwrap_or_default(),
      line: PlacedLine::empty(),
      apply_text_fit: node.should_apply_text_fit(items_data),
      adjoining_object_types: constraint_space.adjoining_object_types,
    }
  }

  fn finish(
    self,
    status: LayoutStatus,
    (bfc_block_offset, line_box_bfc_block_offset): (Option<LayoutUnit>, Option<LayoutUnit>),
    (block_size, clearance_after_line): (LayoutUnit, LayoutUnit),
    (lines_until_clamp, line_clamp_after_layout_object): (
      Option<i32>,
      Option<crate::layout::tree::BoxId>,
    ),
    end_margin_strut: MarginStrut,
    is_pushed_by_floats: bool,
  ) -> (BoxLayoutResult, PlacedLine<'a, 'c>) {
    let space = self.constraint_space;
    let res = BoxLayoutResult {
      status,
      bfc_line_offset: space.bfc_offset.line_offset,
      bfc_block_offset,
      line_box_bfc_block_offset,
      clearance_after_line,
      lines_until_clamp,
      line_clamp_after_layout_object,
      end_margin_strut,
      exclusion_space: self.exclusion_space.into_rc(),
      adjoining_object_types: self.adjoining_object_types,
      is_self_collapsing: self.line.is_empty_line_box,
      is_pushed_by_floats,
      ..BoxLayoutResult::new(LogicalSize::new(space.inline_size(), block_size))
    };
    (res, self.line)
  }

  pub(crate) fn layout(mut self) -> (BoxLayoutResult, PlacedLine<'a, 'c>) {
    let space = self.constraint_space;
    let mut initial_exclusion_space = space
      .exclusion_space
      .as_deref()
      .cloned()
      .unwrap_or_default();
    let mut leading_floats = LeadingFloats::default();
    let mut end_margin_strut = space.margin_strut;
    let mut is_pushed_by_floats = false;

    #[cfg(feature = "fragmentation")]
    self.context.parallel_flow_break_tokens.clear();
    self.context.next_break_token = None;

    if self.items_data.items.plain().is_none() {
      self.position_leading_floats(&mut initial_exclusion_space, &mut leading_floats);
    }

    let mut bfc_block_offset = space
      .forced_bfc_block_offset
      .unwrap_or(space.bfc_offset.block_offset + space.margin_strut.sum());
    if space.has_clearance_offset() && bfc_block_offset < space.clearance_offset {
      bfc_block_offset = space.clearance_offset;
      is_pushed_by_floats = true;
    }

    let unbroken = if self.break_token.is_none() && !space.line_clamp_data.is_line_clamp_context() {
      self.node.unbroken_line(self.items_data)
    } else {
      None
    };
    if space.exclusion_space.is_none()
      && self.adjoining_object_types.is_empty()
      && self.context.score_line_break_context.is_none()
      && let Some(measured) = unbroken
      && let Some((width, align_offset)) = measured.aligned_offset(
        self.node.block,
        self.items_data.base_direction,
        space.direction,
        space.inline_size(),
      )
    {
      self.line = PlacedLine::of_measured(
        self.items_data,
        measured,
        (
          space.bfc_offset.line_offset + align_offset,
          bfc_block_offset,
          width,
        ),
      );
      self.exclusion_space = ExclusionSpace::default();
      self.context.item_index = 1;
      let block_size = self.line.block_size;
      return self.finish(
        LayoutStatus::Success,
        (Some(bfc_block_offset), Some(bfc_block_offset)),
        (block_size, LayoutUnit::ZERO),
        (None, None),
        MarginStrut::default(),
        is_pushed_by_floats,
      );
    }

    let opportunities = initial_exclusion_space.all_layout_opportunities(
      BfcOffset::new(space.bfc_offset.line_offset, bfc_block_offset),
      space.inline_size(),
      space.direction,
    );
    let mut lines_until_clamp = space.line_clamp_data.lines_until_clamp(true);
    let line_break_strategy = LineBreakStrategy::new(
      self.context,
      self.node.block.context.style.inherited_data.text_wrap_style,
      self.break_token,
    );
    let mut line_box = Vec::new();
    let (mut line_block_size, mut block_delta) = (LayoutUnit::ZERO, LayoutUnit::ZERO);
    let mut opportunities_index = 0;
    let (mut resolved_bfc, mut line_box_bfc) = (None, None);
    let mut clearance_after_line = LayoutUnit::ZERO;
    let mut pushed = false;

    while opportunities_index < opportunities.len() {
      let opportunity = opportunities[opportunities_index];
      self.exclusion_space = initial_exclusion_space.clone();
      self.line = PlacedLine::empty();
      (resolved_bfc, line_box_bfc) = (None, None);
      clearance_after_line = LayoutUnit::ZERO;
      pushed = false;
      #[cfg(feature = "fragmentation")]
      {
        self.line.is_line_for_parallel_flow = self
          .break_token
          .as_ref()
          .is_some_and(|t| t.is_in_parallel_block_flow);
      }

      let line_opportunity = opportunity.compute_line_layout_opportunity(
        space.bfc_offset.line_offset,
        space.inline_size(),
        space.direction,
        line_block_size,
        block_delta,
      );
      if line_break_strategy.needs_to_prepare() {
        self.prepare_line_break_strategy(
          line_break_strategy,
          &opportunities[opportunities_index..],
          &line_opportunity,
          &leading_floats,
        );
      }

      let mut line_info = if !line_break_strategy.needs_to_prepare()
        && let Some(measured) = unbroken
        && let width = measured.width.clamp_negative_to_zero()
        && width <= line_opportunity.available_inline_size()
      {
        self.measured_line_info(&line_opportunity, width)
      } else {
        let mut line_breaker = LineBreaker::new(
          self.node,
          self.items_data,
          LineBreakerMode::Content,
          space,
          line_opportunity,
          self.break_token,
          &mut *self.atomic_inline,
        );
        line_breaker.exclusion_space = initial_exclusion_space.clone();
        line_breaker.leading_floats = Some(&leading_floats);
        if let Some(w) = self.context.balanced_available_width {
          line_breaker.override_available_width = Some(w);
        } else if let Some(bp) = self
          .context
          .score_line_break_context
          .as_ref()
          .and_then(ScoreLineBreakContext::current_line_break_point)
        {
          line_breaker.set_break_at(*bp);
        }
        let line = line_breaker.next_line();
        self.exclusion_space = line_breaker.exclusion_space;
        line
      };

      let block_in_inline_result = line_info.block_in_inline_result().cloned();
      if let Some(result) = &block_in_inline_result {
        if result.status != LayoutStatus::Success {
          return self.finish(
            result.status,
            (result.bfc_block_offset, None),
            (LayoutUnit::ZERO, LayoutUnit::ZERO),
            (
              result.lines_until_clamp,
              result.line_clamp_after_layout_object,
            ),
            space.margin_strut,
            pushed,
          );
        }
        pushed |= result.is_pushed_by_floats;
      }

      if !line_info.is_empty_line {
        if let Some(offset) = block_in_inline_result
          .as_ref()
          .and_then(|r| r.bfc_block_offset)
        {
          (resolved_bfc, line_box_bfc) = (Some(offset), Some(offset));
        } else {
          (resolved_bfc, line_box_bfc) = (
            Some(bfc_block_offset),
            Some(line_info.bfc_offset.block_offset),
          );
          pushed |= is_pushed_by_floats;
        }
        if !self.adjoining_object_types.is_empty()
          && bfc_block_offset != space.expected_bfc_block_offset()
        {
          return self.finish(
            LayoutStatus::BfcBlockOffsetResolved,
            (resolved_bfc, line_box_bfc),
            (LayoutUnit::ZERO, LayoutUnit::ZERO),
            (lines_until_clamp, None),
            space.margin_strut,
            pushed,
          );
        }
      }

      if line_info.has_overflow
        && !line_opportunity.is_equal_to_available_float_inline_size(space.inline_size())
        && self
          .node
          .block
          .context
          .style
          .inherited_data
          .text_wrap_mode
          .should_wrap_line()
        && opportunities_index + 1 != opportunities.len()
      {
        (line_block_size, block_delta) = (LayoutUnit::ZERO, LayoutUnit::ZERO);
        opportunities_index += 1;
        continue;
      }

      let mut should_scale_line_height = false;
      if self.apply_text_fit && !self.context.is_measuring_scale {
        let scale = self.context.measured_scale;
        if scale.scale == 1.0 {
          should_scale_line_height =
            LineFitter::new(self.node, &mut line_info).measure_and_fit_line();
        } else {
          LineFitter::new(self.node, &mut line_info)
            .fit_line(scale.scale, Some(scale.additional_paint_time_scale));
          should_scale_line_height = true;
        }
      }

      self.prepare_boxes(&line_info, should_scale_line_height);
      line_box = self.create_line(&line_opportunity, &mut line_info, should_scale_line_height);

      if let Some(result) = &block_in_inline_result {
        end_margin_strut = result.end_margin_strut;
        self.exclusion_space = result
          .exclusion_space
          .as_deref()
          .cloned()
          .unwrap_or_default();
        self.adjoining_object_types = result.adjoining_object_types;
        lines_until_clamp = result.lines_until_clamp;
      }

      if self.line.line_height() + block_delta > opportunity.rect.block_size() {
        (block_delta, line_block_size) = (LayoutUnit::ZERO, LayoutUnit::ZERO);
        opportunities_index += 1;
        continue;
      }

      #[cfg(feature = "fragmentation")]
      self
        .context
        .parallel_flow_break_tokens
        .append(&mut line_info.parallel_flow_break_tokens);

      if line_info.is_empty_line {
        self.line.is_empty_line_box = true;
        if let Some(forced) = space.forced_bfc_block_offset {
          (resolved_bfc, line_box_bfc) = (Some(forced), Some(forced));
        }
      } else {
        clearance_after_line = self.clearance_after_line(&line_info, line_box_bfc);
        self.line.block_size = self.line.line_height();
        if !line_info.is_block_in_inline {
          end_margin_strut = MarginStrut::default();
          let step = if space.line_clamp_data.is_clamp_by_lines() {
            -1
          } else {
            1
          };
          lines_until_clamp = lines_until_clamp.map(|l| l + step);
        }
        self.adjoining_object_types = AdjoiningObjectTypes::empty();
      }

      if let Some(context) = &mut self.context.score_line_break_context {
        context.did_create_line(line_info.is_end_paragraph());
      }
      self.context.next_break_token = line_info.break_token;
      break;
    }

    self.line.items = line_box;
    let block_size = self.line.block_size;
    self.finish(
      LayoutStatus::Success,
      (resolved_bfc, line_box_bfc),
      (block_size, clearance_after_line),
      (lines_until_clamp, None),
      end_margin_strut,
      pushed,
    )
  }

  /// Blink's `LineBreakStrategy::Prepare`: the break points or width that balance or optimize the
  /// paragraph's lines.
  fn prepare_line_break_strategy(
    &mut self,
    strategy: LineBreakStrategy,
    opportunities: &[LayoutOpportunity],
    line_opportunity: &LineLayoutOpportunity,
    leading_floats: &LeadingFloats,
  ) {
    let break_token = if strategy.initiate_balancing {
      None
    } else {
      self.break_token
    };
    let Some(score_context) = self.context.score_line_break_context.as_mut() else {
      if strategy.initiate_balancing {
        self.balance_by_bisection(opportunities, line_opportunity);
      }

      return;
    };

    if strategy.use_score_line_break
      && score_context.is_active()
      && let Some(line_widths) =
        LineWidths::new(self.node, self.items_data, opportunities, break_token)
    {
      let mut line_breaker = LineBreaker::new(
        self.node,
        self.items_data,
        LineBreakerMode::Content,
        self.constraint_space,
        LineLayoutOpportunity::default(),
        break_token,
        &mut *self.atomic_inline,
      );

      line_breaker.exclusion_space = self.exclusion_space.clone();
      line_breaker.leading_floats = Some(leading_floats);
      find_break_points(
        &mut line_breaker,
        line_widths,
        strategy.initiate_balancing,
        score_context,
      );

      if !score_context.line_break_points.is_empty() {
        return;
      }
    }

    // The bisection when the scores do not apply.
    if strategy.initiate_balancing {
      self.balance_by_bisection(opportunities, line_opportunity);
    }
  }

  /// Blink's bisection in `LineBreakStrategy::Balance`, for one opportunity of positive width.
  fn balance_by_bisection(
    &mut self,
    opportunities: &[LayoutOpportunity],
    line_opportunity: &LineLayoutOpportunity,
  ) {
    if opportunities.len() != 1 || line_opportunity.available_inline_size() <= LayoutUnit::ZERO {
      return;
    }

    self.context.balanced_available_width = self.node.attempt_paragraph_balancing(
      self.items_data,
      self.constraint_space,
      line_opportunity,
      &mut *self.atomic_inline,
    );
  }

  /// The line of the box's only text item when it fits `opportunity` unbroken.
  fn measured_line_info(
    &self,
    opportunity: &LineLayoutOpportunity,
    width: LayoutUnit,
  ) -> LineInfo<'a, 'c> {
    let available = opportunity.available_inline_size();
    let item = &self.items_data.items[0];
    let mut line = LineInfo::new(
      self.items_data,
      &self.node.block.get().context,
      self.items_data.base_direction,
      InlineItemTextIndex::default(),
    );
    line.results.push(InlineItemResult {
      inline_size: width,
      shape_result: item.shape_result.clone(),
      should_create_line_box: true,
      ..InlineItemResult::new(item, 0..item.end_offset())
    });
    line.is_last_line = true;
    line.end_item_index = 1;
    line.bfc_offset = BfcOffset::new(opportunity.line_left_offset, opportunity.bfc_block_offset);
    line.set_width(available, width);
    line.update_text_align();
    line
  }

  /// Opens the boxes the line starts inside, unless the line before left them open.
  #[inline(never)]
  fn prepare_boxes(&mut self, line_info: &LineInfo<'a, 'c>, scales_line_height: bool) {
    let Some(break_token) = &self.break_token else {
      self.context.open_boxes.clear();
      return;
    };
    let start_item_index = break_token.start.item_index;

    if !self.apply_text_fit && self.context.has_open_boxes_at(start_item_index) {
      return;
    }

    self.context.open_boxes.clear();
    LineBuilder::new(
      self.constraint_space,
      line_info,
      &mut self.context.open_boxes,
      scales_line_height,
    )
    .open_boxes_before(start_item_index);
  }

  /// Blink's `CreateLine`.
  #[inline(never)]
  fn create_line(
    &mut self,
    opportunity: &LineLayoutOpportunity,
    line_info: &mut LineInfo<'a, 'c>,
    should_scale_line_height: bool,
  ) -> Vec<LineEntry<'a, 'c>> {
    let space = self.constraint_space;

    // Justification changes the items' sizes, which the inline static positions need.
    let line_offset_for_text_align = line_info.apply_text_align();

    let hang_width = line_info.hang_width();
    let position = line_info.adjust_line_offset_for_hanging();
    let (mut line_box, mut inline_size, has_out_of_flow, has_floats) = LineBuilder::new(
      space,
      line_info,
      &mut self.context.open_boxes,
      should_scale_line_height,
    )
    .place(position);

    if hang_width != LayoutUnit::ZERO && position == LayoutUnit::ZERO {
      inline_size -= hang_width;
    }

    let line_box_metrics = self.context.open_boxes[0].metrics;

    let line_clamp_state = self.line_clamp_state(line_info);

    // Approximate: Blink also truncates the layout that measures a consistent `text-fit`, so the
    // ellipsized text it then measures fits no line. takumi fits the text first, and only a line
    // that still overflows at its fitted size takes an ellipsis.
    if matches!(
      line_clamp_state,
      LineClampState::LineClampEllipsis | LineClampState::TextOverflowEllipsis
    ) && !self.context.is_measuring_scale
    {
      inline_size = truncate_line(
        self.node.block,
        line_info,
        line_clamp_state == LineClampState::LineClampEllipsis,
        self.context.open_boxes[0].text_line_height(),
        inline_size,
        &mut line_box,
      );
    }

    if line_clamp_state == LineClampState::Hide {
      self.line.is_hidden_due_to_layout = true;

      for child in &mut line_box {
        child.is_hidden = true;
      }
    }

    // Negative margins can move the position before zero, but not shrink the size below it.
    inline_size = inline_size.clamp_negative_to_zero();

    if line_info.is_block_in_inline {
      self.line.bfc_line_offset = space.bfc_offset.line_offset;
    } else {
      // Other `text-align` values than `justify` move the line box as a whole.
      let mut bfc_line_offset = line_info.bfc_offset.line_offset + line_offset_for_text_align;

      if line_info.base_direction == TextDirection::Ltr {
        bfc_line_offset += line_info.text_indent;
      }

      self.line.bfc_line_offset = bfc_line_offset;
    }

    if has_out_of_flow {
      self.place_out_of_flow_objects(line_info, &line_box_metrics, &mut line_box);
    }

    if has_floats {
      self.place_floating_objects(&line_box_metrics, opportunity, line_info, &mut line_box);
    }

    // `position: relative` moves atomic inlines and floats by themselves, and boxes with what
    // they hold.
    apply_relative_positions(&mut line_box, space);
    self.context.item_index = line_info.end_item_index;

    // Empty items may still leave no line.
    if line_info.is_empty_line {
      return line_box;
    }

    if !line_box_metrics.is_empty() {
      self.line.metrics = line_box_metrics;
    }

    // Blink's `PlaceBlockInInline` sizes the line to the block, which sits at its top.
    if line_info.is_block_in_inline {
      self.line.inline_size = line_info
        .block_in_inline_layout_result()
        .map_or(LayoutUnit::ZERO, |result| result.inline_size);

      return line_box;
    }

    let (start, end) = self.items_data.trim;
    if start || end {
      let root = &self.context.open_boxes[0];
      root.trim_metrics(
        &root.font,
        &mut self.line.metrics,
        (
          start
            && self
              .break_token
              .is_none_or(|token| !token.is_past_first_formatted_line),
          end
            && (line_info.break_token.is_none()
              || (line_info.has_forced_break
                && self.items_data.items[line_info.end_item_index..]
                  .iter()
                  .all(|item| {
                    item.is_empty_item
                      || item.is_collapsible_space_only()
                      || item.length() == 0 && item.is_normal_text()
                  }))
              || self.constraint_space.line_clamp_data.is_at_clamp_point()),
        ),
        line_info.text_fit_scale,
      );
    }

    // The items sat on a baseline at zero; the line box's top is zero from here.
    for item in &mut line_box {
      item.offset.block_offset += self.line.metrics.ascent;
    }

    #[cfg(test)]
    {
      self.line.text_fit_scale = line_info.text_fit_scale;
    }
    self.line.inline_size = inline_size;
    line_box
  }

  /// Blink's `GetLineClampState`.
  fn line_clamp_state(&self, line_info: &LineInfo<'a, 'c>) -> LineClampState {
    let style = &self.node.block.get().context.style;

    // Blink's `IsHidden`, which the standard `line-clamp` takumi parses turns on.
    if self.constraint_space.line_clamp_data.is_past_clamp_point() {
      return LineClampState::Hide;
    }

    if !line_info.is_block_in_inline
      && self.constraint_space.line_clamp_data.is_at_clamp_point()
      && style.misc_inherited1_data.block_ellipsis != BlockEllipsis::None
    {
      return LineClampState::LineClampEllipsis;
    }

    // Blink's `ShouldTruncateOverflowingText`, an anonymous block taking the `text-overflow` of the
    // box it stands in for when that box clips.
    let should_truncate_overflowing_text = style.misc4_data.text_overflow != TextOverflow::Clip
      && (style.clips_overflow() || self.node.block.origin == NodeOrigin::Anonymous);

    // Approximate: Blink truncates a line that overflowed before `text-fit` fitted it.
    let has_overflow = !line_info.is_block_in_inline
      && line_info.has_overflow
      && (line_info.text_fit_scale == 1.0 || line_info.width() > line_info.available_width());

    if has_overflow && should_truncate_overflowing_text {
      return LineClampState::TextOverflowEllipsis;
    }

    LineClampState::Show
  }

  /// Blink's `PlaceOutOfFlowObjects`: the static positions of the out-of-flow boxes on the line.
  fn place_out_of_flow_objects(
    &mut self,
    line_info: &LineInfo<'a, 'c>,
    line_box_metrics: &FontHeight,
    line_box: &mut [LineEntry<'a, 'c>],
  ) {
    debug_assert!(line_info.is_empty_line || !line_box_metrics.is_empty());

    let space = self.constraint_space;
    let metrics = if line_info.is_empty_line {
      FontHeight::default()
    } else {
      *line_box_metrics
    };

    // A block-level box sits on the next line, at the container's start edge, past floats or not.
    let block_level_line_location = match space.direction {
      TextDirection::Ltr => LayoutUnit::ZERO,
      TextDirection::Rtl => space.inline_size(),
    };
    let block_level_inline_offset =
      block_level_line_location - (self.line.bfc_line_offset - space.bfc_offset.line_offset);
    let is_ltr = line_info.base_direction == TextDirection::Ltr;
    // RTL sees the in-flow content to the right and the start edges of enclosing boxes.
    let last_in_flow = (!is_ltr)
      .then(|| line_box.iter().rposition(LineEntry::is_in_flow))
      .flatten();
    let mut visible_end = 0;
    let mut preceding = false;
    for (index, child) in line_box.iter_mut().enumerate() {
      if let Some(fragment) = child
        .inline_box()
        .filter(|fragment| fragment.has_visible_start)
      {
        visible_end = visible_end.max(index + 1 + fragment.descendants);
        preceding = true;
      }
      preceding |= child.is_in_flow();

      let LineEntryKind::OutOfFlow { node, .. } = &child.content else {
        continue;
      };
      let mut static_offset = LogicalOffset::new(LayoutUnit::ZERO, -metrics.ascent);

      if node.is_original_display_inline_type() {
        static_offset.inline_offset = child.offset.inline_offset;
        self.adjoining_object_types |= AdjoiningObjectTypes::INLINE_OUT_OF_FLOW;
      } else {
        static_offset.inline_offset = block_level_inline_offset;

        let follows_content = if is_ltr {
          preceding
        } else {
          index < visible_end || last_in_flow.is_some_and(|last| index < last)
        };
        if follows_content {
          static_offset.block_offset += metrics.line_height();
        }
      }

      child.offset = static_offset;
    }
  }

  /// Blink's `PlaceFloatingObjects`: places the floats left for the next line, and moves every
  /// float to its place from the line box.
  fn place_floating_objects(
    &mut self,
    line_box_metrics: &FontHeight,
    opportunity: &LineLayoutOpportunity,
    line_info: &mut LineInfo<'a, 'c>,
    line_box: &mut [LineEntry<'a, 'c>],
  ) {
    debug_assert!(line_info.is_empty_line || !line_box_metrics.is_empty());

    let space = self.constraint_space;
    let metrics = if line_info.is_empty_line {
      FontHeight::default()
    } else {
      *line_box_metrics
    };
    // Floats placed after the line start on the next one.
    let origin_bfc_block_offset = opportunity.bfc_block_offset + metrics.line_height();
    let bfc_line_offset = self.line.bfc_line_offset;
    let bfc_block_offset = if line_info.is_empty_line {
      space.expected_bfc_block_offset()
    } else {
      line_info.bfc_offset.block_offset
    };

    for child in line_box.iter_mut() {
      if let LineEntryKind::UnpositionedFloat { node, start } = child.content {
        let positioned_float = Self::position_float(
          space,
          origin_bfc_block_offset,
          node,
          &mut self.exclusion_space,
          &mut *self.atomic_inline,
        );

        line_info.propagate_float_break(&positioned_float, start);

        if !positioned_float.is_pushed_to_next_page() {
          child.content = LineEntryKind::Float {
            node,
            positioned_float,
          };
        }
      }

      if let LineEntryKind::Float {
        positioned_float, ..
      } = &child.content
      {
        let position = positioned_float.bfc_offset;

        child.offset = LogicalOffset::new(
          position.line_offset - bfc_line_offset,
          position.block_offset - bfc_block_offset - metrics.ascent,
        );
      }
    }
  }

  fn clearance_after_line(
    &self,
    line_info: &LineInfo<'a, 'c>,
    line_box_bfc: Option<LayoutUnit>,
  ) -> LayoutUnit {
    if !line_info.has_forced_break {
      return LayoutUnit::ZERO;
    }
    let Some(object) = line_info
      .results
      .iter()
      .rev()
      .find(|r| r.item.is_forced_line_break())
      .and_then(|r| r.item.layout_object)
    else {
      return LayoutUnit::ZERO;
    };
    if !object.is_br() {
      return LayoutUnit::ZERO;
    }
    let clear_type = object
      .style()
      .base_data
      .clear
      .resolve(self.constraint_space.direction);
    if clear_type == Clear::None {
      return LayoutUnit::ZERO;
    }
    let end_without = line_box_bfc.unwrap_or(LayoutUnit::ZERO) + self.line.line_height();
    let mut bfc_offset = BfcOffset::new(LayoutUnit::ZERO, end_without);
    adjust_to_clearance(
      self.exclusion_space.clearance_offset(clear_type),
      &mut bfc_offset,
    );
    bfc_offset.block_offset - end_without
  }

  /// Blink's `PositionLeadingFloats`: places the floats ahead of the line's content, before it
  /// breaks.
  fn position_leading_floats(
    &mut self,
    exclusion_space: &mut ExclusionSpace,
    leading_floats: &mut LeadingFloats,
  ) {
    // The line breaker resumes a float in a parallel flow.
    #[cfg(feature = "fragmentation")]
    if self
      .break_token
      .as_ref()
      .is_some_and(|break_token| break_token.is_in_parallel_block_flow)
    {
      return;
    }

    let items = &self.items_data.items;
    let mut index = self
      .break_token
      .as_ref()
      .map_or(0, |break_token| break_token.start.item_index);

    while index < items.len() {
      let item = &items[index];

      if !item.is_empty_item {
        break;
      }

      if item.item_type == InlineItemType::Floating
        && let Some(object) = item.layout_object
      {
        self.adjoining_object_types |= match object
          .style()
          .base_data
          .float
          .resolve(self.constraint_space.direction)
        {
          Float::Right => AdjoiningObjectTypes::FLOAT_RIGHT,
          _ => AdjoiningObjectTypes::FLOAT_LEFT,
        };

        // An empty line's block offset is the expected one.
        let positioned_float = Self::position_float(
          self.constraint_space,
          self.constraint_space.expected_bfc_block_offset(),
          object.node(),
          exclusion_space,
          &mut *self.atomic_inline,
        );

        leading_floats.floats.push(LeadingFloat {
          item_index: index,
          #[cfg(feature = "fragmentation")]
          parallel_flow_break_token: positioned_float
            .parallel_flow_break_token(InlineItemTextIndex::new(index, item.start_offset())),
          positioned_float,
        });
      }

      index += 1;
    }
  }

  /// Blink's `PositionFloat`.
  fn position_float(
    space: &ConstraintSpace,
    origin_bfc_block_offset: LayoutUnit,
    node: BoxRef<'c>,
    exclusion_space: &mut ExclusionSpace,
    atomic_inline: &mut dyn AtomicInlineLayout<'c>,
  ) -> PositionedFloat {
    let input = FragmentationLayoutInput::default();
    let mut unpositioned_float =
      UnpositionedFloat::in_line(node, space, origin_bfc_block_offset, &input, atomic_inline);

    position_float(
      &mut unpositioned_float,
      exclusion_space,
      &mut |node, space| atomic_inline.layout_float(node, space, &input),
    )
  }
}

impl LineInfo<'_, '_> {
  /// Blink's `ApplyTextAlign`: justifies the line, or returns how far `text-align` moves it.
  fn apply_text_align(&mut self) -> LayoutUnit {
    // `text-indent` can make the width negative; alignment takes it as it is.
    let space = self.available_width() - self.width_for_alignment();
    let mut text_align = self.text_align();

    if text_align == TextAlign::Justify {
      if let Some(offset) = apply_justification(space, self) {
        return offset;
      }

      text_align = TextAlign::Start;
    }

    text_align.line_offset_for_text_align(self.base_direction, space)
  }

  /// Blink's `AdjustLineOffsetForHanging`: an RTL line starts past its hanging spaces.
  fn adjust_line_offset_for_hanging(&self) -> LayoutUnit {
    if self.base_direction == TextDirection::Ltr {
      return LayoutUnit::ZERO;
    }

    -self.hang_width()
  }
}

#[cfg(test)]
mod tests {
  #[cfg(feature = "html")]
  use crate::{
    geometry::{AvailableSpace, Size},
    html::{FromHtmlOptions, from_html},
    layout::tree::LayoutResults,
  };
  use crate::{
    layout::{
      inline::{
        line_builder::LineEntry,
        testing::{read_lines, render_tree, span},
      },
      node::Node,
      tree::BoxRef,
    },
    layout_unit::LayoutUnit,
  };

  #[cfg(feature = "html")]
  fn height_of(html: &str, css: &str) -> f32 {
    let tree = crate::layout::inline::testing::render_root(
      crate::fonts::shaping::testing::GEIST,
      "Geist",
      from_html(html, FromHtmlOptions::default()).unwrap(),
      css,
    );
    let results = LayoutResults::compute_document(
      &tree,
      Size {
        width: AvailableSpace::Definite(400.0),
        height: AvailableSpace::MaxContent,
      },
    );
    results.layout(tree.root().id).size.height
  }

  #[cfg(feature = "html")]
  #[test]
  fn text_box_cap_alphabetic() {
    let height = height_of(
      r#"<p class="title">Title</p>"#,
      ".title {display:block; margin:0; font:40px/60px Geist; text-box:trim-both cap alphabetic}",
    );
    assert_eq!(height, 28.40625);
  }

  #[cfg(feature = "html")]
  #[test]
  fn text_box_trims_only_the_last_block() {
    let css =
      "main, p, .spacer {display:block; margin:0; font:40px/60px Geist} .spacer {height:20px}
      main {text-box:trim-end cap alphabetic}";
    let spaced = height_of(
      r#"<main><p>Title</p><div class="spacer"> </div></main>"#,
      css,
    );
    let positioned = height_of(
      r#"<main><p>One</p><p>Two</p><p style="position:absolute">Three</p></main>"#,
      css,
    );

    assert_eq!(spaced, 80.0);
    assert!(positioned < 120.0);
  }

  #[cfg(feature = "html")]
  #[test]
  fn text_box_trims_the_clamped_line() {
    let height = |clamp: &str| {
      height_of(
        "<p>Many words that wrap onto a second line here</p>",
        &format!(
          "p {{display:block; margin:0; width:200px; font:40px/60px Geist;
          text-box:trim-end cap alphabetic; line-clamp:{clamp}}}"
        ),
      )
    };

    assert_eq!(height("1 no-ellipsis"), height("1"));
    assert!(height("1") < 60.0);
  }

  #[cfg(feature = "html")]
  #[test]
  fn text_box_trims_repeated_table_cells() {
    let css = "table {display:table; border-spacing:0; width:80px; font:20px/40px Geist}
      tr {display:table-row} td {display:table-cell; padding:0; text-box:trim-both cap alphabetic}";
    let rows = |n: usize| {
      height_of(
        &format!(
          "<table>{}</table>",
          "<tr><td>Two words wrap</td></tr>".repeat(n)
        ),
        css,
      )
    };

    assert_eq!(rows(6), rows(1) * 6.0);
  }

  /// Each line's line-left offset, top, and inline size, then the text of its items.
  fn layout_lines(block: BoxRef<'_>, available_width: f32) -> Vec<String> {
    read_lines(block, available_width, |data, lines| {
      lines
        .iter()
        .map(|line| {
          let text: String = line
            .items
            .iter()
            .filter_map(LineEntry::text)
            .filter(|text| text.shape_result.is_some())
            .map(|text| text.slice(&data.text_content))
            .collect();

          format!(
            "{:?} {}@{}+{}",
            text,
            line.bfc_line_offset.to_float(),
            line.line_top().map_or(-1.0, LayoutUnit::to_float),
            line.inline_size.to_float(),
          )
        })
        .collect()
    })
  }

  /// A span holding an empty block of class `class`.
  fn span_with_block(class: &str) -> Node {
    Node::container([Node::container([]).with_class_name(class)]).with_class_name("span")
  }

  /// The tops of `block`'s line boxes, laid out 60px wide.
  fn line_tops(block: BoxRef<'_>) -> Vec<f32> {
    read_lines(block, 60.0, |_, lines| {
      lines
        .iter()
        .filter_map(super::PlacedLine::line_top)
        .map(LayoutUnit::to_float)
        .collect()
    })
  }

  /// WPT's `block-in-inline-after-block-in-inline-with-margin-collapse`: the margins of blocks in
  /// two spans collapse through the empty lines between them.
  #[test]
  fn margins_of_blocks_in_inline_collapse_across_empty_lines() {
    let block = render_tree(
      [span_with_block("first"), span_with_block("second")],
      ".first, .second { display: block; height: 10px } .first { margin-bottom: 50px } \
       .second { margin-top: 20px }",
    );

    assert_eq!(line_tops(block.root()), [0.0, 60.0]);
  }

  /// The margins before the first line box stay inside a new formatting context.
  #[test]
  fn start_margins_stay_inside_a_new_formatting_context() {
    let block = render_tree(
      [span_with_block("first"), Node::text("a")],
      ".first { display: block; height: 10px; margin-top: 20px }",
    );

    assert_eq!(line_tops(block.root()), [20.0, 30.0]);
  }

  /// Blink's `PlaceBlockInInline`: the block fills its line from the container's line-left edge,
  /// whatever `text-align` says, and the line takes its height.
  #[test]
  fn a_block_in_inline_fills_its_line() {
    let block = render_tree(
      [Node::container([
        span("ab"),
        Node::container([]).with_class_name("block"),
        span("cd"),
      ])
      .with_class_name("span")],
      ".container { text-align: center } .block { display: block; height: 20px }",
    );

    assert_eq!(
      layout_lines(block.root(), 60.0),
      ["\"ab\" 24@0+12", "\"\" 0@10+60", "\"cd\" 24@30+12"]
    );
  }

  /// An empty span beside the text takes it through the line breaker.
  #[test]
  fn a_trailing_space_separator_hangs_past_the_aligned_text() {
    for css in [
      "",
      "text-align: right",
      "text-align: center",
      "direction: rtl",
    ] {
      for text in ["a\u{2002}", "a\u{3000}", "a\u{3000}\u{3000}"] {
        let lines = |children: Vec<Node>| {
          layout_lines(
            render_tree(children, &format!(".container {{ {css} }}")).root(),
            60.0,
          )
        };

        assert_eq!(
          lines(vec![Node::text(text)]),
          lines(vec![Node::text(text), span("")]),
          "{css} {text:?}"
        );
      }
    }
  }

  #[test]
  fn lines_stack_below_each_other() {
    let block = render_tree([Node::text("abc def")], "");

    assert_eq!(
      layout_lines(block.root(), 30.0),
      ["\"abc\" 0@0+18", "\"def\" 0@10+18"]
    );
  }

  #[test]
  fn text_align_moves_the_line_box() {
    let center = render_tree([Node::text("abc")], ".container { text-align: center }");
    let end = render_tree([Node::text("abc")], ".container { text-align: end }");

    assert_eq!(layout_lines(center.root(), 60.0), ["\"abc\" 21@0+18"]);
    assert_eq!(layout_lines(end.root(), 60.0), ["\"abc\" 42@0+18"]);
  }

  /// The two spaces of the first line take its 6px left; the last line aligns to the start.
  #[test]
  fn justify_spreads_the_space_left() {
    let block = render_tree(
      [Node::text("ab cd ef gh")],
      ".container { text-align: justify }",
    );

    assert_eq!(
      layout_lines(block.root(), 54.0),
      ["\"ab cd ef\" 0@0+54", "\"gh\" 0@10+12"]
    );
  }

  #[test]
  fn text_indent_moves_the_first_line() {
    let block = render_tree([Node::text("abc def")], ".container { text-indent: 12px }");

    assert_eq!(
      layout_lines(block.root(), 36.0),
      ["\"abc\" 12@0+18", "\"def\" 0@10+18"]
    );
  }

  /// A leading float takes the first lines' start; the line below it starts at the edge.
  #[test]
  fn a_leading_float_narrows_the_lines_beside_it() {
    let block = render_tree(
      [
        Node::container([]).with_class_name("atomic floated"),
        span("abc def ghi"),
      ],
      ".floated { float: left; height: 15px }",
    );

    assert_eq!(
      layout_lines(block.root(), 42.0),
      ["\"abc\" 18@0+18", "\"def\" 18@10+18", "\"ghi\" 0@20+18"]
    );
  }

  /// A word too wide for the space beside a leading float moves below it, where the line spans
  /// the container.
  #[test]
  fn a_word_too_wide_beside_a_leading_float_moves_below_it() {
    let block = render_tree(
      [
        Node::container([]).with_class_name("atomic floated"),
        span("abcdefg"),
      ],
      ".floated { float: left; height: 15px }",
    );

    assert_eq!(
      layout_lines(block.root(), 48.0),
      ["\"\" 18@-1+0", "\"abcdefg\" 0@15+42"]
    );
  }

  /// `pretty` moves a word down so the last line is not one short word.
  #[test]
  fn pretty_avoids_a_short_last_word() {
    let greedy = render_tree([Node::text("aaa bbb ccc d")], "");
    let pretty = render_tree(
      [Node::text("aaa bbb ccc d")],
      ".container { text-wrap: pretty }",
    );

    assert_eq!(
      layout_lines(greedy.root(), 66.0),
      ["\"aaa bbb ccc\" 0@0+66", "\"d\" 0@10+6"]
    );
    assert_eq!(
      layout_lines(pretty.root(), 66.0),
      ["\"aaa bbb\" 0@0+42", "\"ccc d\" 0@10+30"]
    );
  }

  /// `balance` evens the lines by their scores.
  #[test]
  fn balance_evens_the_lines() {
    let block = render_tree(
      [Node::text("aaa bbb ccc d")],
      ".container { text-wrap: balance }",
    );

    assert_eq!(
      layout_lines(block.root(), 66.0),
      ["\"aaa bbb\" 0@0+42", "\"ccc d\" 0@10+30"]
    );
  }

  /// Cloned box decorations take scoring away, so `balance` bisects the width instead.
  #[test]
  fn balance_bisects_without_scores() {
    let block = render_tree(
      [span("aaa bbb ccc d").with_class_name("span cloned")],
      ".container { text-wrap: balance } .cloned { box-decoration-break: clone }",
    );

    assert_eq!(
      layout_lines(block.root(), 66.0),
      ["\"aaa bbb\" 0@0+42", "\"ccc d\" 0@10+30"]
    );
  }

  /// Each positioned box finds its inline containing block among 20,000.
  #[cfg(feature = "html")]
  #[test]
  fn many_inline_containing_blocks_are_found_without_a_search_of_all() {
    let spans = r#"<span style="position:relative"><br style="position:absolute"></span>"#;
    let html = format!("<div>{}</div>", spans.repeat(20_000));
    let tree = render_tree([from_html(&html, FromHtmlOptions::default()).unwrap()], "");

    LayoutResults::compute_document(&tree, Size::all(AvailableSpace::Definite(128.0)));
  }
}
