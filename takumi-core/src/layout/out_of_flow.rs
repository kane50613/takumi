//! Blink's [`OutOfFlowLayoutPart`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/out_of_flow_layout_part.cc)
//! and [`absolute_utils`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/absolute_utils.cc):
//! absolutely and fixed positioned boxes laid out in their containing block, in its fragments as
//! `FragmentedOofInCb` does. Flex, grid and table containers go beyond Blink, whose iterators
//! cannot resume an out-of-flow break token. Without anchor positioning, `position-try`, or scroll
//! containers.
//!
//! Follows Blink under the notice in LICENSE-CHROMIUM.

use std::{mem::take, rc::Rc};

#[cfg(feature = "fragmentation")]
use crate::layout::{
  block_break_token::BlockBreakToken,
  box_fragment_builder::BoxFragmentBuilder,
  break_token::BreakToken,
  fragmentation_utils::{is_break_inside, setup_space_for_fragmentation},
};
use crate::{
  geometry::{NodeId, Point, Rect, Size},
  layout::{
    constraint_space::{AutoSizeBehavior, CacheSlot, ConstraintSpace},
    layout_result::{
      FragmentContent, LayoutResult, LogicalAlignmentDirection, OutOfFlowCandidate, PlacedChild,
      StaticEdge, StaticPosition,
    },
    layout_style::{LayoutLength, LayoutStyle},
    length_utils::{FitContentMode, LengthResolver, ReplacedSizeMode},
    tree::LayoutTree,
  },
  layout_unit::LayoutUnit,
  style::{AlignItems, ComputedStyle, Direction, Overflow, Position},
};

/// Which out-of-flow boxes a box is the containing block for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ContainingBlockClaims {
  pub(crate) absolute: bool,
  pub(crate) fixed: bool,
}

impl ContainingBlockClaims {
  /// The boxes a box styled `style` is the containing block for.
  pub(crate) fn of(style: &ComputedStyle) -> Self {
    let fixed = style.contains_fixed_descendants();

    Self {
      absolute: style.base_data.position.is_positioned() || fixed,
      fixed,
    }
  }

  /// The initial containing block's: every out-of-flow box.
  pub(crate) const ALL: Self = Self {
    absolute: true,
    fixed: true,
  };

  /// Whether a box positioned `position` takes this box as its containing block.
  pub(crate) fn claims(self, position: Position) -> bool {
    match position {
      Position::Absolute => self.absolute,
      Position::Fixed => self.fixed,
      Position::Static | Position::Relative | Position::Sticky => false,
    }
  }
}

/// Blink's `ContainingBlockInfo`: the rectangle out-of-flow boxes resolve against, in the border box
/// of the box that lays them out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ContainingBlock {
  pub(crate) origin: Point<LayoutUnit>,
  pub(crate) size: Size<LayoutUnit>,
}

impl ContainingBlock {
  /// The padding box of a box whose border box is `size` with `border`.
  pub(crate) fn padding_box(size: Size<LayoutUnit>, border: Rect<f32>) -> Self {
    let border = border.map(LayoutUnit::from_float);

    Self {
      origin: Point::new(border.left, border.top),
      size: Size {
        width: (size.width - border.left - border.right).clamp_negative_to_zero(),
        height: (size.height - border.top - border.bottom).clamp_negative_to_zero(),
      },
    }
  }
}

/// What later fragments of a container can still do to its containing block.
#[cfg(feature = "fragmentation")]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum StitchedSize {
  /// The fragments so far stitched together, which a later fragment adds to.
  Growing,
  /// A block size no later fragment changes.
  Final,
  /// This fragment alone, as an inline box's is, so no box is held for the last fragment.
  ConfinedToFragment,
}

/// Blink's `OutOfFlowLayoutPart` for the fragment `fragment_index` of the box `container`.
pub(crate) struct OutOfFlowLayoutPart<'b> {
  container: NodeId,
  fragment_index: usize,
  claims: ContainingBlockClaims,
  containing_block: ContainingBlock,
  space: &'b ConstraintSpace,
  /// The block size of the container's earlier fragments.
  previously_consumed_block_size: LayoutUnit,
  /// The container's fragment builder when its boxes break across its fragments.
  #[cfg(feature = "fragmentation")]
  builder: Option<&'b mut BoxFragmentBuilder>,
  #[cfg(feature = "fragmentation")]
  stitched_size: StitchedSize,
}

impl<'b> OutOfFlowLayoutPart<'b> {
  pub(crate) fn new(
    (container, fragment_index): (NodeId, usize),
    claims: ContainingBlockClaims,
    containing_block: ContainingBlock,
    space: &'b ConstraintSpace,
  ) -> Self {
    Self {
      container,
      fragment_index,
      claims,
      containing_block,
      space,
      previously_consumed_block_size: LayoutUnit::ZERO,
      #[cfg(feature = "fragmentation")]
      builder: None,
      #[cfg(feature = "fragmentation")]
      stitched_size: StitchedSize::Growing,
    }
  }

  /// Breaks the boxes across the container's fragments, which `builder` builds.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn in_fragments(
    self,
    builder: &'b mut BoxFragmentBuilder,
    stitched_size: StitchedSize,
  ) -> Self {
    Self {
      builder: Some(builder),
      stitched_size,
      ..self
    }
  }

  /// Where a resumed `candidate` starts, its token counting from the top of the page.
  #[cfg(feature = "fragmentation")]
  fn resumed_offset(&self, candidate: &OutOfFlowCandidate) -> Option<Point<LayoutUnit>> {
    let start = candidate.break_token.as_ref()?.oof_start_offset;
    let container_token = self
      .builder
      .as_deref()
      .and_then(|builder| builder.previous_break_token.as_deref());
    let monolithic_overflow =
      container_token.map_or(LayoutUnit::ZERO, |token| token.monolithic_overflow);
    let fragmentation = self.space.block_fragmentation;
    let page_offset = fragmentation.map_or(LayoutUnit::ZERO, |pages| pages.fragmentainer_offset);

    Some(Point::new(
      start.x,
      monolithic_overflow.max(start.y) - page_offset,
    ))
  }

  /// Whether `candidate` lays out again after measuring its block size.
  fn lays_out_again(&self, candidate: &OutOfFlowCandidate) -> bool {
    #[cfg(feature = "fragmentation")]
    if self.builder.is_some() && self.space.has_block_fragmentation() {
      return true;
    }
    candidate.is_resumed()
  }
}

/// Blink's `OffsetInfo`.
struct OutOfFlowOffset {
  offset: Point<LayoutUnit>,
  space: ConstraintSpace,
  /// The layout that measured the box's block size, which a box that lays out once keeps.
  initial_layout_result: Option<Rc<LayoutResult>>,
}

/// Blink's `GetAlignmentInsetBias` for `justify-self` or `align-self`, and whether it is `safe`.
fn inset_bias(alignment: AlignItems) -> (StaticEdge, bool) {
  match alignment {
    AlignItems::Normal
    | AlignItems::Start
    | AlignItems::FlexStart
    | AlignItems::SelfStart
    | AlignItems::Baseline
    | AlignItems::Stretch => (StaticEdge::Start, false),
    AlignItems::Center => (StaticEdge::Center, false),
    AlignItems::End | AlignItems::FlexEnd | AlignItems::SelfEnd => (StaticEdge::End, false),
    AlignItems::SafeStart | AlignItems::SafeFlexStart | AlignItems::SafeSelfStart => {
      (StaticEdge::Start, true)
    }
    AlignItems::SafeCenter => (StaticEdge::Center, true),
    AlignItems::SafeEnd | AlignItems::SafeFlexEnd | AlignItems::SafeSelfEnd => {
      (StaticEdge::End, true)
    }
  }
}

fn resolve_unless_auto(length: &LayoutLength, basis: LayoutUnit) -> Option<LayoutUnit> {
  (!length.is_auto()).then(|| length.resolve_or_zero(Some(basis)))
}

/// Blink's `InsetModifiedContainingBlock` in one axis: the containing block less the insets.
struct Imcb {
  available_size: LayoutUnit,
  start: LayoutUnit,
  end: LayoutUnit,
  has_auto_inset: bool,
  alignment: AlignItems,
  /// Which edge stays put as the box takes less or more than the space.
  bias: StaticEdge,
  /// Whether a box that overflows stays at the start edge.
  is_safe: bool,
}

impl Imcb {
  /// Blink's `ComputeInsetModifiedContainingBlock`. An axis with two auto insets hangs on the edge
  /// `static_position` names, aligned as `static_alignment`.
  fn new(
    available_size: LayoutUnit,
    (inset_start, inset_end): (&LayoutLength, &LayoutLength),
    (static_offset, static_edge): (LayoutUnit, StaticEdge),
    (alignment, static_alignment): (AlignItems, AlignItems),
    is_table: bool,
  ) -> Self {
    let (zero, static_end) = (LayoutUnit::ZERO, available_size - static_offset);
    let insets = (
      resolve_unless_auto(inset_start, available_size),
      resolve_unless_auto(inset_end, available_size),
    );
    let (start, end, (bias, is_safe)) = match insets {
      (Some(start), Some(end)) => (start, end, inset_bias(alignment)),
      (Some(start), None) => (start, zero, (StaticEdge::Start, false)),
      (None, Some(end)) => (zero, end, (StaticEdge::End, false)),
      (None, None) => {
        let (start, end) = match static_edge {
          StaticEdge::Start => (static_offset, zero),
          StaticEdge::Center => {
            let half_size = static_offset.min(static_end);

            (static_offset - half_size, static_end - half_size)
          }
          StaticEdge::End => (zero, static_end),
        };

        (start, end, (static_edge, inset_bias(static_alignment).1))
      }
    };
    let has_auto_inset = insets.0.is_none() || insets.1.is_none();
    let mut imcb = Self {
      available_size,
      start,
      end,
      has_auto_inset,
      alignment,
      bias,
      is_safe,
    };
    let resize_bias = if has_auto_inset {
      bias
    } else {
      StaticEdge::Start
    };

    if imcb.size() < zero {
      imcb.resize(resize_bias, imcb.size());
    }
    // Tables should not be larger than the container.
    if is_table && imcb.size() > available_size {
      imcb.resize(resize_bias, imcb.size() - available_size);
    }
    imcb
  }

  fn size(&self) -> LayoutUnit {
    self.available_size - self.start - self.end
  }

  /// Blink's `ResizeIMCBInOneAxis`: moves the edges in by `amount`, all but the one `bias` holds.
  fn resize(&mut self, bias: StaticEdge, amount: LayoutUnit) {
    match bias {
      StaticEdge::Start => self.end += amount,
      StaticEdge::End => self.start += amount,
      StaticEdge::Center => {
        self.start += amount / 2;
        self.end += amount / 2;
      }
    }
  }

  /// What an `auto` size of a box in it resolves to.
  fn auto_size_behavior(&self, fits_content: bool) -> AutoSizeBehavior {
    match self.alignment {
      _ if self.has_auto_inset => AutoSizeBehavior::FitContent,
      AlignItems::Stretch => AutoSizeBehavior::StretchExplicit,
      AlignItems::Normal if !fits_content => AutoSizeBehavior::StretchImplicit,
      _ => AutoSizeBehavior::FitContent,
    }
  }

  /// Blink's `ComputeMargins` and `ComputeInsets`: the start edge of a border box of `size`, from
  /// the containing block's. Auto margins take the free space when both insets are set.
  fn border_box_start(
    mut self,
    (margin_start, margin_end): (Option<LayoutUnit>, Option<LayoutUnit>),
    size: LayoutUnit,
    is_block_direction: bool,
  ) -> LayoutUnit {
    let zero = LayoutUnit::ZERO;
    let start = margin_start.unwrap_or(zero);
    let free_space = self.size() - (start + size + margin_end.unwrap_or(zero));

    if !self.has_auto_inset && (margin_start.is_none() || margin_end.is_none()) {
      return self.start
        + match (margin_start, margin_end) {
          (Some(start), _) => start,
          (None, Some(_)) => free_space,
          // Negative free space goes to the end margin, as the start side dominates.
          (None, None) if free_space < zero && !is_block_direction => zero,
          (None, None) => free_space / 2,
        };
    }
    if free_space >= zero || !self.is_safe {
      let (imcb_start, imcb_end) = (self.start, self.end);

      self.resize(self.bias, free_space);
      // The default overflow alignment shifts the box back inside the containing block.
      if free_space < zero && !self.has_auto_inset && self.alignment != AlignItems::Normal {
        self.start += (self.end - imcb_end.min(zero)).min(zero);
        self.start = self.start.max(imcb_start.min(zero));
      }
    }
    self.start + start
  }
}

/// Whether an out-of-flow box's block position or size depends on its containing block's.
#[cfg(feature = "fragmentation")]
pub(crate) fn depends_on_containing_block_block_size(style: &LayoutStyle) -> bool {
  !style.inset.bottom.is_auto()
    || style.inset.top.has_percent()
    || style
      .block_lengths()
      .into_iter()
      .any(LayoutLength::has_percent_or_stretch)
}

/// Blink's `CanComputeBlockSizeWithoutLayout`.
fn can_compute_block_size_without_layout(
  style: &LayoutStyle,
  block_auto_behavior: AutoSizeBehavior,
) -> bool {
  let depends_on_content = style.display.is_table()
    || style
      .block_lengths()
      .into_iter()
      .any(LayoutLength::is_content_or_intrinsic);

  !depends_on_content
    && (!style.size.height.is_auto()
      || match block_auto_behavior {
        AutoSizeBehavior::FitContent => false,
        AutoSizeBehavior::StretchExplicit => true,
        // An aspect-ratio will trigger fit-content.
        AutoSizeBehavior::StretchImplicit => style.aspect_ratio.is_none(),
      })
}

impl<'r> LayoutTree<'r> {
  /// Blink's `OutOfFlowLayoutPart::Run`: returns the candidates the part's container does not claim.
  #[cfg_attr(not(feature = "fragmentation"), allow(unused_mut))]
  pub(crate) fn lay_out_out_of_flow(
    &mut self,
    mut part: OutOfFlowLayoutPart<'_>,
    mut candidates: Vec<OutOfFlowCandidate>,
    mut parent: Option<&mut LayoutResult>,
  ) -> Vec<OutOfFlowCandidate> {
    let mut unclaimed = Vec::new();
    #[cfg(feature = "fragmentation")]
    let breaks_after = part
      .builder
      .as_deref()
      .is_some_and(BoxFragmentBuilder::should_break);

    while !candidates.is_empty() {
      for candidate in take(&mut candidates) {
        if !candidate.is_resumed()
          && !part
            .claims
            .claims(self.layout_style(candidate.node).position)
        {
          unclaimed.push(candidate);
          continue;
        }

        #[cfg(feature = "fragmentation")]
        if breaks_after
          && part.stitched_size == StitchedSize::Growing
          && !candidate.is_resumed()
          && depends_on_containing_block_block_size(self.layout_style(candidate.node))
          && let Some(builder) = part.builder.as_deref_mut()
        {
          builder.holds_out_of_flow(candidate.node, candidate.static_position);
          continue;
        }

        let content = match &parent {
          Some(result) => result.content.as_ref(),
          None => self
            .output(part.container)
            .fragments
            .get(part.fragment_index)
            .and_then(|fragment| fragment.content.as_ref()),
        };
        let containing_block = match content {
          Some(FragmentContent::Grid(grid)) => self.grid_area(
            grid,
            part.container,
            candidate.node,
            part.containing_block,
            part.previously_consumed_block_size,
          ),
          _ => part.containing_block,
        };
        let offset_info = self.calculate_out_of_flow_offset(&candidate, containing_block, &part);
        let offset = offset_info.offset;

        #[cfg(feature = "fragmentation")]
        if let Some(builder) = part.builder.as_deref_mut()
          && !is_break_inside(candidate.break_token.as_deref())
          && builder.breaks_before_out_of_flow(candidate.node, offset)
        {
          continue;
        }

        let result = self.generate_out_of_flow_fragment(&candidate, offset_info, &part);

        #[cfg(feature = "fragmentation")]
        if let Some(builder) = part.builder.as_deref_mut() {
          builder.add_out_of_flow_result(&result, offset);
        }
        candidates.extend(result.out_of_flow_moved_by(offset));
        if part.space.cache_slot == CacheSlot::Layout {
          if let Some(parent) = &mut parent {
            parent.children.push(PlacedChild {
              node: candidate.node,
              fragment_index: candidate.fragment_index(),
              location: offset,
              result,
            });
          } else {
            self.place_child(
              candidate.node,
              candidate.fragment_index(),
              part.fragment_index,
              offset,
              &result,
            );
            self.add_hoisted_child(part.container, candidate.node, candidate.fragment_index());
          }
        }
      }
    }

    unclaimed
  }

  /// Blink's `HandleOofsAndSpecialDescendants`: returns the candidates the box `node` does not claim.
  pub(crate) fn lay_out_container_out_of_flow(
    &mut self,
    (node, fragment_index): (NodeId, usize),
    style: &LayoutStyle,
    result: &mut LayoutResult,
    space: &ConstraintSpace,
    candidates: Vec<OutOfFlowCandidate>,
    #[cfg(feature = "fragmentation")] builder: &mut BoxFragmentBuilder,
  ) -> Vec<OutOfFlowCandidate> {
    if candidates.is_empty() {
      return candidates;
    }

    let size = result.size;
    // The boxes resolve against this fragment and those before it stitched together.
    #[cfg(feature = "fragmentation")]
    let block_size = builder.stitched_block_size(size.block_size);
    #[cfg(not(feature = "fragmentation"))]
    let block_size = size.block_size;
    let part = OutOfFlowLayoutPart::new(
      (node, fragment_index),
      self.claims(node),
      ContainingBlock::padding_box(
        Size {
          width: size.inline_size,
          height: block_size,
        },
        style.border,
      ),
      space,
    );

    #[cfg(feature = "fragmentation")]
    let part = {
      let mut part = part;

      // The containing block starts above, at the container's first fragment.
      part.previously_consumed_block_size = builder.previously_consumed_block_size();
      part.containing_block.origin.y -= part.previously_consumed_block_size;
      if builder.breaks_out_of_flow_children(style) {
        part = part.in_fragments(builder, StitchedSize::Growing);
      }
      part
    };
    self.lay_out_out_of_flow(part, candidates, Some(result))
  }

  /// Blink's `HandleOutOfFlowPositioned` for the out-of-flow children an earlier fragment broke
  /// inside or pushed here, resuming at their break tokens.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn resumed_out_of_flow(
    &self,
    builder: &BoxFragmentBuilder,
  ) -> Vec<OutOfFlowCandidate> {
    builder
      .previous_break_token
      .iter()
      .flat_map(|token| &token.child_break_tokens)
      .filter_map(|token| match token {
        BreakToken::Block(token) if self.layout_style(token.node).is_out_of_flow() => {
          OutOfFlowCandidate::resuming(
            token.node,
            token,
            builder.previously_consumed_block_size(),
            builder.requires_content_before_breaking,
          )
        }
        _ => None,
      })
      .collect()
  }

  /// `token` without the break tokens of its out-of-flow children, which flex, grid and table
  /// iterators would take for in-flow ones.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn without_out_of_flow_tokens(
    &self,
    token: Option<&Rc<BlockBreakToken>>,
  ) -> Option<Rc<BlockBreakToken>> {
    let token = token?;
    let is_out_of_flow = |child: &BreakToken| matches!(child, BreakToken::Block(child) if self.layout_style(child.node).is_out_of_flow());

    if !token.child_break_tokens.iter().any(is_out_of_flow) {
      return Some(Rc::clone(token));
    }

    Some(Rc::new(BlockBreakToken {
      child_break_tokens: token
        .child_break_tokens
        .iter()
        .filter(|child| !is_out_of_flow(child))
        .cloned()
        .collect(),
      ..(**token).clone()
    }))
  }

  /// Blink's `CalculateOffset` and `GenerateFragment` for a box laid out without fragments.
  pub(crate) fn lay_out_out_of_flow_box(
    &mut self,
    candidate: &OutOfFlowCandidate,
    containing_block: ContainingBlock,
    space: &ConstraintSpace,
  ) -> (Point<LayoutUnit>, Rc<LayoutResult>) {
    let part = OutOfFlowLayoutPart::new(
      (NodeId::ROOT, 0),
      ContainingBlockClaims::ALL,
      containing_block,
      space,
    );
    let offset_info = self.calculate_out_of_flow_offset(candidate, containing_block, &part);

    (
      offset_info.offset,
      self.generate_out_of_flow_fragment(candidate, offset_info, &part),
    )
  }

  /// Blink's `CalculateOffset` for `candidate`, which `part` lays out in `containing_block`.
  fn calculate_out_of_flow_offset(
    &mut self,
    candidate: &OutOfFlowCandidate,
    containing_block: ContainingBlock,
    part: &OutOfFlowLayoutPart<'_>,
  ) -> OutOfFlowOffset {
    let node = candidate.node;
    let style = self.layout_style(node);
    let (direction, is_table) = (style.direction, style.display.is_table());
    let Size { width, height } = containing_block.size;
    // The static position, relative to the containing block in the box's own direction.
    let static_position = StaticPosition {
      offset: candidate.static_position.offset - containing_block.origin,
      ..candidate.static_position
    }
    .to_logical(direction, width);
    let alignments = (style.justify_self, style.align_self);
    let (justify, align) = alignments;
    let (static_justify, static_align) = match static_position.align_self_direction {
      LogicalAlignmentDirection::Block => alignments,
      LogicalAlignmentDirection::Inline => (align, justify),
    };
    let inline_imcb = Imcb::new(
      width,
      direction.inline_sides(&style.inset.left, &style.inset.right),
      (
        static_position.offset.inline_offset,
        static_position.inline_edge,
      ),
      (justify, static_justify),
      is_table,
    );
    let block_imcb = Imcb::new(
      height,
      (&style.inset.top, &style.inset.bottom),
      (
        static_position.offset.block_offset,
        static_position.block_edge,
      ),
      (align, static_align),
      is_table,
    );
    let fits_content = is_table || style.is_replaced;
    let inline_auto_behavior = inline_imcb.auto_size_behavior(fits_content);
    let mut space = ConstraintSpace {
      available_inline_size: Some(inline_imcb.size()),
      available_block_size: Some(block_imcb.size()),
      percentage_resolution_block_size: Some(height),
      block_auto_behavior: block_imcb.auto_size_behavior(fits_content),
      is_new_formatting_context: true,
      cache_slot: CacheSlot::Measure,
      ..ConstraintSpace::new(Some(width), direction)
    };
    let (inline_size, block_size) = if style.is_replaced {
      let replaced_space = ConstraintSpace {
        inline_auto_behavior,
        ..space.clone()
      };
      let size = LengthResolver::new(&replaced_space, style)
        .replaced_size(self.natural_size(node), ReplacedSizeMode::Normal);

      space.available_block_size = Some(size.block_size);
      space.is_fixed_block_size = true;
      (size.inline_size, Some(size.block_size))
    } else {
      (
        self.out_of_flow_inline_size(node, &space, inline_auto_behavior),
        can_compute_block_size_without_layout(style, space.block_auto_behavior).then(|| {
          let resolver = LengthResolver::new(&space, style);
          let main = resolver.resolve_main_block_length(
            &style.size.height,
            Some(&LayoutLength::Stretch),
            &mut |_| None,
            None,
          );

          resolver
            .initial_min_max_block_sizes(None)
            .clamp_size_to_min_and_max(main.unwrap_or(resolver.border_padding.block_sum()))
        }),
      )
    };

    space.available_inline_size = Some(inline_size);
    space.is_fixed_inline_size = true;

    // Blink's `ComputeOofBlockDimensions`.
    let mut initial_layout_result = None;
    let block_size = block_size.unwrap_or_else(|| {
      let lays_out_again = part.lays_out_again(candidate);

      // Blink's `DisableLayoutSideEffectsScope`: the layout to come writes the box's fragment.
      if !lays_out_again {
        space.cache_slot = part.space.cache_slot;
      }

      let result = self.layout(node, &space);
      let block_size = result.size.block_size;

      initial_layout_result = (!lays_out_again).then_some(result);
      block_size
    });

    space.cache_slot = part.space.cache_slot;

    let margin = |length| resolve_unless_auto(length, width);
    let (margin_start, margin_end) =
      direction.inline_sides(margin(&style.margin.left), margin(&style.margin.right));
    let inline_start = inline_imcb.border_box_start((margin_start, margin_end), inline_size, false);
    let block_margins = (margin(&style.margin.top), margin(&style.margin.bottom));
    let block_start = block_imcb.border_box_start(block_margins, block_size, true);
    // The inset is from the containing block's edge on the box's inline-start side.
    let x = match direction {
      Direction::Ltr => inline_start,
      Direction::Rtl => width - inline_start - inline_size,
    };
    let offset = containing_block.origin + Point::new(x, block_start);
    #[cfg(feature = "fragmentation")]
    let offset = part.resumed_offset(candidate).unwrap_or(offset);

    OutOfFlowOffset {
      offset,
      space,
      initial_layout_result,
    }
  }

  /// Blink's `ComputeOofInlineDimensions` for a box that is not replaced, in the inset-modified
  /// containing block `space`.
  fn out_of_flow_inline_size(
    &mut self,
    node: NodeId,
    space: &ConstraintSpace,
    inline_auto_behavior: AutoSizeBehavior,
  ) -> LayoutUnit {
    let style = self.layout_style(node);
    let resolver = LengthResolver::new(space, style);
    let height = &style.size.height;
    let auto_height = if space.is_block_auto_behavior_stretch() {
      LayoutLength::Stretch
    } else {
      LayoutLength::FitContent
    };
    let may_apply_aspect_ratio = match inline_auto_behavior {
      AutoSizeBehavior::FitContent => true,
      AutoSizeBehavior::StretchExplicit => false,
      AutoSizeBehavior::StretchImplicit => {
        !height.is_auto() || space.block_auto_behavior == AutoSizeBehavior::StretchExplicit
      }
    };
    let applies_aspect_ratio = may_apply_aspect_ratio
      && style.aspect_ratio.is_some()
      && resolver
        .resolve_main_block_length(height, Some(&auto_height), &mut |_| None, None)
        .is_some();
    let auto_width = if applies_aspect_ratio || inline_auto_behavior == AutoSizeBehavior::FitContent
    {
      LayoutLength::FitContent
    } else {
      LayoutLength::Stretch
    };
    let mut min_max_sizes = |size_type| self.min_max_sizes(node, space, size_type);
    let main = resolver.resolve_main_inline_length(
      &mut min_max_sizes,
      &style.size.width,
      Some(&auto_width),
      None,
    );

    resolver
      .min_max_inline_sizes(
        (applies_aspect_ratio && style.overflow.x == Overflow::Visible)
          .then_some(&LayoutLength::MinIntrinsic),
        &mut min_max_sizes,
        true,
        FitContentMode::Normal,
        None,
      )
      .clamp_size_to_min_and_max(main.unwrap_or(resolver.border_padding.inline_sum()))
  }

  /// Blink's `GenerateFragment` for `candidate`, unless measuring its block size laid it out.
  // Blink passes the page's own size, which leaves cloned borders of the containing blocks out.
  // https://github.com/w3c/csswg-drafts/issues/10553
  #[cfg_attr(not(feature = "fragmentation"), allow(unused_mut, unused_variables))]
  fn generate_out_of_flow_fragment(
    &mut self,
    candidate: &OutOfFlowCandidate,
    offset_info: OutOfFlowOffset,
    part: &OutOfFlowLayoutPart<'_>,
  ) -> Rc<LayoutResult> {
    if let Some(result) = offset_info.initial_layout_result {
      return result;
    }

    let mut space = offset_info.space;

    #[cfg(feature = "fragmentation")]
    if part.builder.is_some()
      && let Some(fragmentation) = part.space.block_fragmentation
      && let page_offset = fragmentation.fragmentainer_offset + offset_info.offset.y
      && (page_offset >= LayoutUnit::ZERO || part.stitched_size == StitchedSize::ConfinedToFragment)
    {
      setup_space_for_fragmentation(
        part.space,
        self.fragmentation_child(candidate.node),
        page_offset,
        fragmentation.fragmentainer_block_size,
        candidate.requires_content_before_breaking,
        &mut space,
      );
    }
    self.layout_fragment(candidate.node, &space, &candidate.layout_input())
  }
}
