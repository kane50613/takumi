//! Places the children out of the flow of a block container: its floats, and where its out-of-flow
//! boxes would sit.

#[cfg(feature = "fragmentation")]
use crate::layout::floats_utils::FloatFragmentation;
use crate::{
  context::ResolvedStyle,
  layout::{
    bfc_rect::BfcOffset,
    block::layout::BlockLayoutAlgorithm,
    constraint_space::AdjoiningObjectTypes,
    exclusions::exclusion_space::ExclusionSpace,
    floats_utils::{Float, UnpositionedFloat, position_float},
    fragmentation_layout_input::ChildBreakToken,
    inline::line_info::text_align,
    layout_result::{InlineEdge, LogicalStaticPosition, OutOfFlowCandidate},
    layout_style::LayoutStyle,
    logical_rect::LogicalOffset,
    tree::BoxId,
  },
  layout_unit::LayoutUnit,
  style::{AlignItems, Direction},
};

impl BlockLayoutAlgorithm<'_, '_> {
  /// Blink's `HandleOutOfFlowPositioned`.
  #[cfg_attr(not(feature = "fragmentation"), allow(unused_variables))]
  pub(super) fn handle_out_of_flow(
    &mut self,
    child: BoxId,
    style: &LayoutStyle,
    token: &ChildBreakToken,
  ) {
    // A break the content before forces goes before the box, which takes its static position on
    // the next page. The frame resumes one that broke otherwise.
    #[cfg(feature = "fragmentation")]
    if self.forces_break_before_out_of_line(child)
      || token.as_ref().is_some_and(|token| !token.is_forced_break)
    {
      return;
    }

    let space = self.frame.space;
    let available = self.available_inline_size();
    let mut position = LogicalStaticPosition {
      offset: LogicalOffset::new(self.border_padding.inline_start, self.previous.block_offset),
      ..LogicalStaticPosition::default()
    };

    // The margin strut joins the static position only once the box is known not to collapse.
    if self.bfc_block_offset.is_some() {
      position.offset.block_offset += self.previous.margin_strut.sum();
    }

    if self
      .frame
      .tree
      .layout_box(child)
      .is_original_display_inline_type()
    {
      // An inline-level box's static position follows the floats before it.
      if self.bfc_block_offset.is_none() {
        self.adjoining_object_types |= AdjoiningObjectTypes::INLINE_OUT_OF_FLOW;
        self.abort_when_bfc_block_offset_updated = true;
      }

      let origin = BfcOffset::new(
        self.content_line_offset(),
        self.expected_bfc_block_offset() + position.offset.block_offset,
      );

      position.offset.inline_offset += static_inline_offset(
        &self.frame.tree.layout_box(self.frame.node).context,
        origin,
        &mut self.exclusion_space,
        available,
      );
    } else {
      // The alignment container for a block-level out-of-flow box is a zero-thickness line in the
      // inline direction. https://drafts.csswg.org/css-position-3/#staticpos-rect
      let (edge, offset) = match style.justify_self {
        AlignItems::Center | AlignItems::SafeCenter => (InlineEdge::Center, available / 2),
        AlignItems::End | AlignItems::SafeEnd | AlignItems::FlexEnd | AlignItems::SafeFlexEnd => {
          (InlineEdge::End, available)
        }
        _ => (InlineEdge::Start, LayoutUnit::ZERO),
      };

      position.inline_edge = edge;
      position.offset.inline_offset += offset;
    }

    self.frame.out_of_flow.push(OutOfFlowCandidate {
      // The box stays on its page when the content before must.
      #[cfg(feature = "fragmentation")]
      requires_content_before_breaking: self.frame.builder.requires_content_before_breaking,
      ..OutOfFlowCandidate::new(
        child,
        position.to_physical(space.direction, self.inline_size),
      )
    });
  }

  /// Where the box starts in the formatting context, as this layout expects while unknown.
  fn expected_bfc_block_offset(&self) -> LayoutUnit {
    self
      .bfc_block_offset
      .unwrap_or_else(|| self.frame.space.expected_bfc_block_offset())
  }

  /// Blink's `HandleFloat`.
  pub(super) fn handle_float(&mut self, child: BoxId, token: &ChildBreakToken) {
    #[cfg(feature = "fragmentation")]
    if self.forces_break_before_out_of_line(child) {
      return;
    }

    let space = self.frame.space;
    #[cfg_attr(not(feature = "fragmentation"), allow(unused_mut))]
    let mut origin = BfcOffset::new(
      self.content_line_offset(),
      if self.bfc_block_offset.is_some() {
        self.next_border_edge()
      } else {
        space.expected_bfc_block_offset()
      },
    );

    // The overflow an earlier page pushed into this one, less this container's own, as floats
    // establish a parallel flow.
    #[cfg(feature = "fragmentation")]
    if let Some(token) = token {
      origin.block_offset += token.monolithic_overflow - self.monolithic_overflow();
    }

    let mut float = UnpositionedFloat::new(
      self.frame.tree.layout_box(child),
      (self.available_size, self.percentage_size),
      origin,
      space,
      self.clamp.data.float_state(),
    );

    #[cfg(feature = "fragmentation")]
    if space.has_block_fragmentation() {
      float.fragmentation = Some(FloatFragmentation {
        node: child,
        style: self.frame.tree.layout_style(child),
        break_token: token.clone(),
        fragmentainer_block_size: self
          .frame
          .builder
          .fragmentainer_capacity(true)
          .unwrap_or(LayoutUnit::MAX),
        fragmentainer_offset_at_bfc: self.fragmentainer_offset_at_bfc(),
        min_break_appeal: space.min_break_appeal(),
        is_monolithic: self.frame.tree.is_monolithic(child),
      });
    }

    if self.bfc_block_offset.is_none() {
      self.adjoining_object_types |= if float.float_type() == Float::Left {
        AdjoiningObjectTypes::FLOAT_LEFT
      } else {
        AdjoiningObjectTypes::FLOAT_RIGHT
      };
      // Floats placed at the expected offset move once the offset resolves elsewhere.
      self.abort_when_bfc_block_offset_updated |= space.forced_bfc_block_offset.is_none();
    }

    let frame = &mut self.frame;
    let positioned = position_float(
      &mut float,
      &mut self.exclusion_space,
      &mut |_, float_space| frame.lay_out_child(child, float_space, token),
    );

    // The layout goes on with this container, as the float establishes a parallel flow.
    #[cfg(feature = "fragmentation")]
    if positioned.is_pushed_to_next_page() {
      self.frame.builder.add_break_token_before(child, false);
      return;
    }

    let result = positioned.layout_result;
    let mut offset = self.offset_in_box(positioned.bfc_offset, result.size.inline_size);

    offset.block_offset = positioned.bfc_offset.block_offset - self.expected_bfc_block_offset();
    self.place(child, token, result, offset);
  }
}

/// Blink's `CalculateOutOfFlowStaticInlineLevelOffset`: where a zero-sized line from `origin`
/// would start beside the floats, aligned and indented as the lines of `container` are.
fn static_inline_offset(
  container: &ResolvedStyle,
  origin: BfcOffset,
  exclusion_space: &mut ExclusionSpace,
  available: LayoutUnit,
) -> LayoutUnit {
  let style = &container.style;
  let direction = style.inherited_data.direction;
  let rect = exclusion_space
    .find_layout_opportunity(origin, available, direction, LayoutUnit::ZERO)
    .rect;
  let line_offset =
    text_align(style, false).line_offset_for_text_align(direction, rect.inline_size());
  let offset = match direction {
    Direction::Ltr => rect.line_start_offset() - origin.line_offset + line_offset,
    Direction::Rtl => {
      available - (rect.line_end_offset() - origin.line_offset) + rect.inline_size() - line_offset
    }
  };
  let text_indent = &style.misc_inherited1_data.text_indent;

  if text_indent.hanging {
    return offset;
  }
  offset
    + text_indent
      .amount
      .minimum_value_for(container.zoom(), available)
}
