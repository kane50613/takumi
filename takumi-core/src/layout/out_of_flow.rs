//! Blink's [`OutOfFlowLayoutPart`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/out_of_flow_layout_part.cc)
//! and [`absolute_utils`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/absolute_utils.cc):
//! absolutely and fixed positioned boxes laid out in their containing block, in its fragments as
//! `FragmentedOofInCb` does. Flex, grid and table containers go beyond Blink, whose iterators
//! cannot resume an out-of-flow break token. Without anchor positioning, `position-try`, or scroll
//! containers.
//!
//! Follows Blink under the notice in LICENSE-CHROMIUM.

#[cfg(not(feature = "fragmentation"))]
use std::marker::PhantomData;
use std::{mem::take, rc::Rc};

#[cfg(feature = "fragmentation")]
use crate::layout::{
  block_break_token::BlockBreakToken, box_fragment_builder::BoxFragmentBuilder,
  break_token::BreakToken, constraint_space::BlockFragmentation,
  fragmentation_layout_input::ChildBreakToken, fragmentation_utils::is_break_inside,
};
use crate::{
  geometry::{Point, Rect, Size},
  layout::{
    alignment::{Alignment, Edge},
    constraint_space::{AutoSizeBehavior, CacheSlot, ConstraintSpace},
    layout_result::{
      FragmentContent, LayoutResult, OutOfFlowCandidate, PlacedChild, StaticPosition,
    },
    layout_style::{LayoutLength, LayoutStyle},
    length_utils::{LengthResolver, ReplacedSizeMode},
    tree::{BoxId, LayoutTree},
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
pub(crate) struct OutOfFlowLayoutPart<'b, 't> {
  container: BoxId,
  fragment_index: usize,
  claims: ContainingBlockClaims,
  containing_block: ContainingBlock,
  space: &'b ConstraintSpace,
  /// The block size of the container's earlier fragments.
  previously_consumed_block_size: LayoutUnit,
  /// The container's fragment builder when its boxes break across its fragments.
  #[cfg(feature = "fragmentation")]
  builder: Option<&'b mut BoxFragmentBuilder<'t>>,
  #[cfg(not(feature = "fragmentation"))]
  builder: PhantomData<&'t ()>,
  #[cfg(feature = "fragmentation")]
  stitched_size: StitchedSize,
}

impl<'b, 't> OutOfFlowLayoutPart<'b, 't> {
  pub(crate) fn new(
    (container, fragment_index): (BoxId, usize),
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
      #[cfg(not(feature = "fragmentation"))]
      builder: PhantomData,
      #[cfg(feature = "fragmentation")]
      stitched_size: StitchedSize::Growing,
    }
  }

  /// Breaks the boxes across the container's fragments, which `builder` builds.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn in_fragments(
    self,
    builder: &'b mut BoxFragmentBuilder<'t>,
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
      .and_then(BoxFragmentBuilder::previous);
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
  #[cfg(feature = "fragmentation")]
  fits_bleed: bool,
  offset: Point<LayoutUnit>,
  space: ConstraintSpace,
  /// The layout that measured the box's block size, which a box that lays out once keeps.
  initial_layout_result: Option<Rc<LayoutResult>>,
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
  /// Blink's `InsetBias`: which edge stays put as the box takes less or more than the space.
  bias: Alignment,
}

impl Imcb {
  /// Blink's `ComputeInsetModifiedContainingBlock`. An axis with two auto insets hangs on the edge
  /// `static_position` names, aligned as `static_alignment`.
  fn new(
    available_size: LayoutUnit,
    (inset_start, inset_end): (&LayoutLength, &LayoutLength),
    (static_offset, static_edge): (LayoutUnit, Edge),
    (alignment, static_alignment): (AlignItems, AlignItems),
    is_table: bool,
  ) -> Self {
    let (zero, static_end) = (LayoutUnit::ZERO, available_size - static_offset);
    let insets = (
      resolve_unless_auto(inset_start, available_size),
      resolve_unless_auto(inset_end, available_size),
    );
    let (start, end, bias) = match insets {
      (Some(start), Some(end)) => (start, end, alignment.alignment(false)),
      (Some(start), None) => (start, zero, Alignment::default()),
      (None, Some(end)) => (zero, end, AlignItems::End.alignment(false)),
      (None, None) => {
        let (start, end) = match static_edge {
          Edge::Start => (static_offset, zero),
          Edge::Center => {
            let half_size = static_offset.min(static_end);

            (static_offset - half_size, static_end - half_size)
          }
          Edge::End => (zero, static_end),
        };

        let bias = Alignment {
          edge: static_edge,
          ..static_alignment.alignment(false)
        };

        (start, end, bias)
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
    };
    let resize_bias = if has_auto_inset {
      bias.edge
    } else {
      Edge::Start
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
  fn resize(&mut self, bias: Edge, amount: LayoutUnit) {
    match bias {
      Edge::Start => self.end += amount,
      Edge::End => self.start += amount,
      Edge::Center => {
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
    if free_space >= zero || !self.bias.is_safe {
      let (imcb_start, imcb_end) = (self.start, self.end);

      self.resize(self.bias.edge, free_space);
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
    mut part: OutOfFlowLayoutPart<'_, '_>,
    mut candidates: Vec<OutOfFlowCandidate>,
    mut parent: Option<&mut LayoutResult>,
  ) -> Vec<OutOfFlowCandidate> {
    let mut unclaimed = Vec::new();
    #[cfg(feature = "fragmentation")]
    let breaks_after = part
      .builder
      .as_deref()
      .is_some_and(BoxFragmentBuilder::breaks_in_flow);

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
        let order = part
          .builder
          .as_deref_mut()
          .map_or(0, |builder| builder.out_of_flow_order(candidate.order));
        #[cfg(feature = "fragmentation")]
        if breaks_after
          && part.stitched_size == StitchedSize::Growing
          && !candidate.is_resumed()
          && depends_on_containing_block_block_size(self.layout_style(candidate.node))
          && let Some(builder) = part.builder.as_deref_mut()
        {
          builder.holds_out_of_flow(candidate.node, candidate.static_position, order);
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
            candidate.node,
            part.containing_block,
            part.previously_consumed_block_size,
          ),
          _ => part.containing_block,
        };
        #[cfg(all(test, feature = "fragmentation"))]
        {
          self.positioned_offsets += 1;
        }
        let offset_info = self.calculate_out_of_flow_offset(&candidate, containing_block, &part);
        let offset = offset_info.offset;

        #[cfg(feature = "fragmentation")]
        if let Some(builder) = part.builder.as_deref_mut()
          && !is_break_inside(candidate.break_token.as_deref())
          && !offset_info.fits_bleed
          && builder.breaks_before_out_of_flow(candidate.node, offset, order)
        {
          continue;
        }

        let result = self.generate_out_of_flow_fragment(&candidate, offset_info, &part);

        #[cfg(feature = "fragmentation")]
        if let Some(builder) = part.builder.as_deref_mut() {
          builder.add_out_of_flow_result(&result, offset, order);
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
    (node, fragment_index): (BoxId, usize),
    style: &LayoutStyle,
    result: &mut LayoutResult,
    space: &ConstraintSpace,
    candidates: Vec<OutOfFlowCandidate>,
    #[cfg(feature = "fragmentation")] builder: &mut BoxFragmentBuilder<'_>,
  ) -> Vec<OutOfFlowCandidate> {
    #[cfg(feature = "fragmentation")]
    let candidates = builder.resume_starts(candidates, builder.breaks_out_of_flow_children(style));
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
      ContainingBlockClaims::of(&self.layout_box(node).context.style),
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
    builder: &BoxFragmentBuilder<'_>,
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

  /// The in-flow children `token` resumes, for flex and grid, which place the out-of-flow ones on
  /// their own.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn in_flow_break_tokens<'t>(
    &self,
    token: ChildBreakToken<'t>,
  ) -> impl Iterator<Item = &'t Rc<BlockBreakToken>> {
    token
      .into_iter()
      .flat_map(|token| &token.child_break_tokens)
      .filter_map(|child| match child {
        BreakToken::Block(child) if !self.layout_style(child.node).is_out_of_flow() => Some(child),
        _ => None,
      })
  }

  /// Blink's `CalculateOffset` and `GenerateFragment` for a box laid out without fragments.
  pub(crate) fn lay_out_out_of_flow_box(
    &mut self,
    candidate: &OutOfFlowCandidate,
    containing_block: ContainingBlock,
    space: &ConstraintSpace,
  ) -> (Point<LayoutUnit>, Rc<LayoutResult>) {
    let part = OutOfFlowLayoutPart::new(
      (BoxId::ROOT, 0),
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
    part: &OutOfFlowLayoutPart<'_, '_>,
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
    .converted(direction, width);
    let alignments = (style.justify_self, style.align_self);
    let (justify, align) = alignments;
    let (static_justify, static_align) = if static_position.swaps_alignments {
      (align, justify)
    } else {
      alignments
    };
    let inline_imcb = Imcb::new(
      width,
      direction.inline_sides(&style.inset.left, &style.inset.right),
      (static_position.offset.x, static_position.inline_edge),
      (justify, static_justify),
      is_table,
    );
    let block_imcb = Imcb::new(
      height,
      (&style.inset.top, &style.inset.bottom),
      (static_position.offset.y, static_position.block_edge),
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
            style.size.height.or_auto(&LayoutLength::Stretch),
            &mut |_| None,
          );

          resolver
            .initial_min_max_block_sizes()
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
      #[cfg(feature = "fragmentation")]
      fits_bleed: part.space.block_fragmentation.is_some_and(|page| {
        let overflow =
          page.fragmentainer_offset + offset.y + block_size - page.fragmentainer_block_size;
        overflow > LayoutUnit::ZERO && overflow <= page.bleed && !candidate.is_resumed()
      }),
      offset,
      space,
      initial_layout_result,
    }
  }

  /// Blink's `ComputeOofInlineDimensions` for a box that is not replaced, in the inset-modified
  /// containing block `space`.
  fn out_of_flow_inline_size(
    &mut self,
    node: BoxId,
    space: &ConstraintSpace,
    inline_auto_behavior: AutoSizeBehavior,
  ) -> LayoutUnit {
    let style = self.layout_style(node);
    let resolver = LengthResolver::new(space, style);
    let height = &style.size.height;
    let auto_height = space.block_auto_behavior.auto_length(false);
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
        .resolve_main_block_length(height.or_auto(auto_height), &mut |_| None)
        .is_some();
    let auto_width = inline_auto_behavior.auto_length(applies_aspect_ratio);
    let mut min_max_sizes = |size_type| self.min_max_sizes(node, space, size_type);
    let main =
      resolver.resolve_main_inline_length(&mut min_max_sizes, style.size.width.or_auto(auto_width));

    resolver
      .min_max_inline_sizes(
        (applies_aspect_ratio && style.overflow.x == Overflow::Visible)
          .then_some(&LayoutLength::MinIntrinsic),
        &mut min_max_sizes,
        true,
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
    part: &OutOfFlowLayoutPart<'_, '_>,
  ) -> Rc<LayoutResult> {
    if let Some(result) = offset_info.initial_layout_result {
      return result;
    }

    let mut space = offset_info.space;

    #[cfg(feature = "fragmentation")]
    if part.builder.is_some()
      && let Some(mut fragmentation) = part.space.block_fragmentation
      && let page_offset = fragmentation.fragmentainer_offset + offset_info.offset.y
      && (fragmentation.bleed > LayoutUnit::ZERO
        || page_offset >= LayoutUnit::ZERO
        || part.stitched_size == StitchedSize::ConfinedToFragment)
    {
      // A positioned box may use the bleed once. Its children still need a fragmentainer for forced breaks.
      if offset_info.fits_bleed {
        fragmentation.fragmentainer_block_size += take(&mut fragmentation.bleed);
      }
      self.fragmentation_child(candidate.node).set_up_space(
        part.space,
        BlockFragmentation {
          fragmentainer_offset: page_offset,
          requires_content_before_breaking: candidate.requires_content_before_breaking,
          ..fragmentation
        },
        &mut space,
      );
    }
    self.layout_fragment(candidate.node, &space, &candidate.layout_input())
  }
}

#[cfg(feature = "fragmentation")]
impl BoxFragmentBuilder<'_> {
  pub(crate) fn resume_starts(
    &mut self,
    mut candidates: Vec<OutOfFlowCandidate>,
    breaks: bool,
  ) -> Vec<OutOfFlowCandidate> {
    let Some(previous) = self.previous() else {
      return candidates;
    };
    let Some(pending) = &previous.pending_oof else {
      return candidates;
    };
    let page_offset = self
      .block_fragmentation
      .map_or(LayoutUnit::ZERO, |page| page.fragmentainer_offset);
    let space = if breaks {
      self.fragmentainer_space_left(true)
    } else {
      LayoutUnit::MAX
    };
    let mut pending = (**pending).clone();
    let more = pending.advance(page_offset, space, previous.monolithic_overflow, |start| {
      let token = Rc::new(BlockBreakToken {
        oof_start_offset: start.offset,
        oof_order: Some(start.order),
        ..BlockBreakToken::break_before(start.node, false)
      });
      candidates.extend(OutOfFlowCandidate::resuming(
        start.node,
        &token,
        self.previously_consumed_block_size(),
        self.requires_content_before_breaking,
      ));
    });
    if more {
      self.token.pending_oof = Some(Rc::new(pending));
    }
    // Resume earlier placements in order before the children discovered on this page.
    candidates.sort_by_key(|candidate| (candidate.order.is_none(), candidate.order));
    candidates
  }
}
