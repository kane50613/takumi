//! Blink's [`LayoutResult`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/layout_result.h):
//! what laying out a block-level box gives its container, without columns or `text-box-trim`.

use std::rc::Rc;

use crate::{
  geometry::{ComputedLayout, NodeId, Point, Rect, Size},
  layout::{
    constraint_space::{AdjoiningObjectTypes, ConstraintSpace},
    exclusions::exclusion_space::ExclusionSpace,
    fragmentation_layout_input::FragmentationLayoutInput,
    grid::grid_layout_algorithm::GridGeometry,
    inline::FragmentItems,
    layout_style::LayoutStyle,
    logical_rect::{LogicalOffset, LogicalSize},
    margin_strut::MarginStrut,
    table::TableFragment,
  },
  layout_unit::LayoutUnit,
  style::{BaselineSource, Direction},
};
#[cfg(feature = "fragmentation")]
use crate::{
  layout::{
    block_break_token::BlockBreakToken, break_appeal::BreakAppeal, early_break::EarlyBreak,
    fragmentation_utils::fragment_index,
  },
  style::{BreakBetween, PageName},
};

/// Blink's `LayoutResult::EStatus`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum LayoutStatus {
  #[default]
  Success,
  /// The layout stopped once it resolved its block offset, which moved the floats before it.
  BfcBlockOffsetResolved,
  /// A `line-clamp: auto` container measured where it clamps, so it lays out again to clamp there.
  NeedsLineClampRelayout,
  /// The layout ran out of space where a breakpoint seen earlier is better, so it lays out again
  /// to break there.
  #[cfg(feature = "fragmentation")]
  NeedsEarlierBreak,
  /// The box ended on this page with clipped content past its end, so it lays out again without
  /// breaking.
  #[cfg(feature = "fragmentation")]
  DisableFragmentation,
  /// A flex row grew to fit its items on the page, so the container lays out again with it.
  #[cfg(feature = "fragmentation")]
  NeedsRelayoutWithRowCrossSizeChanges,
  /// The table box ended in this fragment, which its layout did not know up front, so it lays out
  /// again without a header to repeat or block-end decorations to clone.
  #[cfg(feature = "fragmentation")]
  NeedsRelayoutAsLastTableBox,
}

/// Blink's `LogicalStaticPosition::InlineEdge`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum InlineEdge {
  #[default]
  Start,
  Center,
  End,
}

/// Blink's `LogicalStaticPosition::BlockEdge`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum BlockEdge {
  #[default]
  Start,
  Center,
  End,
}

/// Blink's `PhysicalStaticPosition::HorizontalEdge`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum HorizontalEdge {
  #[default]
  Left,
  Center,
  Right,
}

/// Blink's `PhysicalStaticPosition::VerticalEdge`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum VerticalEdge {
  #[default]
  Top,
  Center,
  Bottom,
}

/// Blink's `LogicalStaticPosition::LogicalAlignmentDirection`: the direction `align-self` applies
/// in, `justify-self` applying in the other.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum LogicalAlignmentDirection {
  #[default]
  Block,
  Inline,
}

/// Blink's `LogicalStaticPosition`: where an out-of-flow box would sit in flow, and which edge of
/// its margin box sits there.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct LogicalStaticPosition {
  pub(crate) offset: LogicalOffset,
  pub(crate) inline_edge: InlineEdge,
  pub(crate) block_edge: BlockEdge,
  pub(crate) align_self_direction: LogicalAlignmentDirection,
}

impl LogicalStaticPosition {
  /// Blink's `ConvertToPhysical` in a box `inline_size` wide laid out in `direction`.
  pub(crate) fn to_physical(self, direction: Direction, inline_size: LayoutUnit) -> StaticPosition {
    let (x, horizontal_edge) = match (direction, self.inline_edge) {
      (Direction::Ltr, InlineEdge::Start) => (self.offset.inline_offset, HorizontalEdge::Left),
      (Direction::Ltr, InlineEdge::End) => (self.offset.inline_offset, HorizontalEdge::Right),
      (Direction::Rtl, InlineEdge::Start) => (
        inline_size - self.offset.inline_offset,
        HorizontalEdge::Right,
      ),
      (Direction::Rtl, InlineEdge::End) => (
        inline_size - self.offset.inline_offset,
        HorizontalEdge::Left,
      ),
      (Direction::Ltr, InlineEdge::Center) => (self.offset.inline_offset, HorizontalEdge::Center),
      (Direction::Rtl, InlineEdge::Center) => (
        inline_size - self.offset.inline_offset,
        HorizontalEdge::Center,
      ),
    };

    StaticPosition {
      offset: Point::new(x, self.offset.block_offset),
      horizontal_edge,
      vertical_edge: match self.block_edge {
        BlockEdge::Start => VerticalEdge::Top,
        BlockEdge::Center => VerticalEdge::Center,
        BlockEdge::End => VerticalEdge::Bottom,
      },
      align_self_direction: self.align_self_direction,
    }
  }
}

/// Blink's `PhysicalStaticPosition`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct StaticPosition {
  pub(crate) offset: Point<LayoutUnit>,
  pub(crate) horizontal_edge: HorizontalEdge,
  pub(crate) vertical_edge: VerticalEdge,
  pub(crate) align_self_direction: LogicalAlignmentDirection,
}

impl StaticPosition {
  /// Blink's `ConvertToLogical` for a box laid out in `direction` in a containing block
  /// `inline_size` wide.
  pub(crate) fn to_logical(
    self,
    direction: Direction,
    inline_size: LayoutUnit,
  ) -> LogicalStaticPosition {
    let (inline_offset, inline_edge) = match (direction, self.horizontal_edge) {
      (Direction::Ltr, HorizontalEdge::Left) => (self.offset.x, InlineEdge::Start),
      (Direction::Ltr, HorizontalEdge::Right) => (self.offset.x, InlineEdge::End),
      (Direction::Ltr, HorizontalEdge::Center) => (self.offset.x, InlineEdge::Center),
      (Direction::Rtl, HorizontalEdge::Left) => (inline_size - self.offset.x, InlineEdge::End),
      (Direction::Rtl, HorizontalEdge::Right) => (inline_size - self.offset.x, InlineEdge::Start),
      (Direction::Rtl, HorizontalEdge::Center) => (inline_size - self.offset.x, InlineEdge::Center),
    };

    LogicalStaticPosition {
      offset: LogicalOffset::new(inline_offset, self.offset.y),
      inline_edge,
      block_edge: match self.vertical_edge {
        VerticalEdge::Top => BlockEdge::Start,
        VerticalEdge::Center => BlockEdge::Center,
        VerticalEdge::Bottom => BlockEdge::End,
      },
      align_self_direction: self.align_self_direction,
    }
  }
}

/// Blink's `PhysicalOofNodeForFragmentation`: an out-of-flow box on its way up to its containing
/// block, its static position in the border box of the box it reached.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct OutOfFlowCandidate {
  pub(crate) node: NodeId,
  pub(crate) static_position: StaticPosition,
  /// Blink's `OofPositionedNode::BreakToken`: where the box resumes in a later fragment of its
  /// containing block.
  #[cfg(feature = "fragmentation")]
  pub(crate) break_token: Option<Rc<BlockBreakToken>>,
  /// Blink's `RequiresContentBeforeBreaking` of the box that found the box.
  #[cfg(feature = "fragmentation")]
  pub(crate) requires_content_before_breaking: bool,
}

impl OutOfFlowCandidate {
  /// The candidate whose static position is `static_position`, on its way to its containing block.
  pub(crate) fn new(node: NodeId, static_position: StaticPosition) -> Self {
    Self {
      node,
      static_position,
      #[cfg(feature = "fragmentation")]
      break_token: None,
      #[cfg(feature = "fragmentation")]
      requires_content_before_breaking: false,
    }
  }

  /// Blink's `HandleOutOfFlowPositioned` for a box an earlier fragment broke inside or pushed here,
  /// none after a forced break.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn resuming(
    node: NodeId,
    token: &Rc<BlockBreakToken>,
    previously_consumed_block_size: LayoutUnit,
    requires_content_before_breaking: bool,
  ) -> Option<Self> {
    if token.is_forced_break {
      return None;
    }

    Some(match token.held_static_position {
      Some(mut static_position) => {
        static_position.offset.y -= previously_consumed_block_size;

        Self {
          requires_content_before_breaking,
          ..Self::new(node, static_position)
        }
      }
      None => Self {
        break_token: Some(Rc::clone(token)),
        requires_content_before_breaking,
        ..Self::new(node, StaticPosition::default())
      },
    })
  }

  /// Whether a page found the box before, so it resumes at its break token.
  pub(crate) fn is_resumed(&self) -> bool {
    #[cfg(feature = "fragmentation")]
    return self
      .break_token
      .as_ref()
      .is_some_and(|token| !token.is_forced_break);
    #[cfg(not(feature = "fragmentation"))]
    return false;
  }

  pub(crate) fn layout_input(&self) -> FragmentationLayoutInput {
    #[cfg(feature = "fragmentation")]
    return FragmentationLayoutInput {
      break_token: self.break_token.clone(),
      ..FragmentationLayoutInput::default()
    };
    #[cfg(not(feature = "fragmentation"))]
    return FragmentationLayoutInput::default();
  }

  /// Blink's `FragmentIndex` of the box's fragment its containing block lays out.
  pub(crate) fn fragment_index(&self) -> usize {
    #[cfg(feature = "fragmentation")]
    return fragment_index(self.break_token.as_deref());
    #[cfg(not(feature = "fragmentation"))]
    return 0;
  }

  /// The candidate in the border box of a box that placed the one it came from at `offset`.
  pub(crate) fn moved_by(&self, offset: Point<LayoutUnit>) -> Self {
    Self {
      static_position: StaticPosition {
        offset: self.static_position.offset + offset,
        ..self.static_position
      },
      ..self.clone()
    }
  }
}

/// The child selected by its container, with its offset in the container's border box.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PlacedChild {
  pub(crate) node: NodeId,
  pub(crate) fragment_index: usize,
  pub(crate) location: Point<LayoutUnit>,
  pub(crate) result: Rc<LayoutResult>,
}

/// The paint data that belongs to this result alone.
#[derive(Clone)]
pub(crate) enum FragmentContent {
  Grid(Rc<GridGeometry>),
  Inline(Rc<FragmentItems>),
  Table(Rc<TableFragment>),
}

impl std::fmt::Debug for FragmentContent {
  fn fmt(&self, fmt: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    #[cfg(test)]
    if let Self::Inline(items) = self {
      return items.fmt(fmt);
    }
    fmt.write_str(match self {
      Self::Grid(_) => "Grid",
      Self::Inline(_) => "Inline",
      Self::Table(_) => "Table",
    })
  }
}

impl PartialEq for FragmentContent {
  fn eq(&self, other: &Self) -> bool {
    match (self, other) {
      (Self::Grid(a), Self::Grid(b)) => Rc::ptr_eq(a, b),
      (Self::Inline(a), Self::Inline(b)) => Rc::ptr_eq(a, b),
      (Self::Table(a), Self::Table(b)) => Rc::ptr_eq(a, b),
      _ => false,
    }
  }
}

/// Blink's `LayoutResult` with its `PhysicalBoxFragment`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LayoutResult {
  pub(crate) status: LayoutStatus,
  /// The border box.
  pub(crate) size: LogicalSize,
  /// The used physical border and padding.
  pub(crate) border: Rect<f32>,
  pub(crate) padding: Rect<f32>,
  /// Blink's `IntrinsicBlockSize`: the block size the content gave, before `height` applied.
  pub(crate) intrinsic_block_size: LayoutUnit,
  pub(crate) bfc_line_offset: LayoutUnit,
  /// Blink's `BfcBlockOffset`, `None` while the box collapses through.
  pub(crate) bfc_block_offset: Option<LayoutUnit>,
  /// Blink's `LineBoxBfcBlockOffset`: a line box's top, below any floats it moved under.
  pub(crate) line_box_bfc_block_offset: Option<LayoutUnit>,
  /// Blink's `ClearanceAfterLine`: the space a `<br clear>` adds after a line box.
  pub(crate) clearance_after_line: LayoutUnit,
  /// Blink's `LinesUntilClamp`, after a line box or a block in the same formatting context.
  pub(crate) lines_until_clamp: Option<i32>,
  /// Blink's `LineClampAfterLayoutObject`: the lineless box a `line-clamp: auto` container clamps
  /// right after.
  pub(crate) line_clamp_after_layout_object: Option<NodeId>,
  pub(crate) end_margin_strut: MarginStrut,
  /// The floats of the block formatting context after the box.
  pub(crate) exclusion_space: Option<Rc<ExclusionSpace>>,
  pub(crate) adjoining_object_types: AdjoiningObjectTypes,
  pub(crate) is_self_collapsing: bool,
  pub(crate) is_pushed_by_floats: bool,
  /// Below the border box's block start.
  pub(crate) first_baseline: Option<LayoutUnit>,
  pub(crate) last_baseline: Option<LayoutUnit>,
  /// Blink's `UseLastBaselineForInlineBaseline`.
  pub(crate) use_last_baseline_for_inline_baseline: bool,
  /// Blink's `IsLineClampClippedFloat`: a float its line-clamp container clips.
  pub(crate) is_line_clamp_clipped_float: bool,
  /// Blink's `IsHiddenDueToLayout`: the box is past its `line-clamp` point.
  pub(crate) is_hidden_due_to_layout: bool,
  /// The out-of-flow boxes inside that their containing block has yet to place.
  pub(crate) out_of_flow: Vec<OutOfFlowCandidate>,
  /// Blink's `TableSectionCollapsedBordersGeometry`: the table row a section fragment's rows start
  /// at, then each row's block-start edge and the last row's block-end edge.
  pub(crate) table_section_row_offsets: Option<(usize, Vec<LayoutUnit>)>,
  #[cfg(feature = "fragmentation")]
  pub(crate) break_info: BreakInfo,
  pub(crate) children: Vec<PlacedChild>,
  pub(crate) content: Option<FragmentContent>,
}

/// What Blink's `LayoutResult` and its fragment tell the container about breaking.
#[cfg(feature = "fragmentation")]
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct BreakInfo {
  /// Blink's `PhysicalBoxFragment::GetBreakToken`: where the box resumes, none once it ended.
  pub(crate) break_token: Option<Rc<BlockBreakToken>>,
  /// Blink's `GetBreakAppeal`: how good the break inside is.
  pub(crate) break_appeal: BreakAppeal,
  /// Blink's `HasForcedBreak`.
  pub(crate) has_forced_break: bool,
  /// Blink's `InitialBreakBefore`: the joined `break-before` of the first children.
  pub(crate) initial_break_before: Option<BreakBetween>,
  /// Blink's `FinalBreakAfter`: the joined `break-after` of the last children.
  pub(crate) final_break_after: Option<BreakBetween>,
  /// Blink's `GetEarlyBreak`: the best breakpoint inside to go back to.
  pub(crate) early_break: Option<Rc<EarlyBreak>>,
  /// Blink's `BlockSizeForFragmentation`, none to take the border box.
  pub(crate) block_size_for_fragmentation: Option<LayoutUnit>,
  /// Blink's `IsBlockSizeForFragmentationClamped`.
  pub(crate) is_block_size_for_fragmentation_clamped: bool,
  /// Blink's `IsFirstForNode`: the box's first fragment.
  pub(crate) is_first_for_node: bool,
  /// Blink's `FragmentIndex` of the break token the layout resumed at: which fragment of the box
  /// this is.
  pub(crate) fragment_index: usize,
  /// Whether the layout repeats the box's first, as a table header's does on each later page.
  pub(crate) is_repeated: bool,
  /// Whether the layout resumes the box only for out-of-flow boxes that run on past its content.
  pub(crate) resumes_out_of_flow_alone: bool,
  /// Whether the box's `break-inside` avoids a page break, which Blink reads off the fragment's
  /// style, and the box breaks for more than the out-of-flow boxes it resumes.
  pub(crate) avoids_break_inside: bool,
  /// Blink's `PropagatedPageName`: the named page of the box's first child, none to take its own.
  pub(crate) propagated_page_name: PageName,
}

#[cfg(feature = "fragmentation")]
impl Default for BreakInfo {
  /// A layout that did not break: a perfect break appeal, the box's first fragment.
  fn default() -> Self {
    Self {
      break_token: None,
      break_appeal: BreakAppeal::Perfect,
      has_forced_break: false,
      initial_break_before: None,
      final_break_after: None,
      early_break: None,
      block_size_for_fragmentation: None,
      is_block_size_for_fragmentation_clamped: false,
      is_first_for_node: true,
      fragment_index: 0,
      is_repeated: false,
      resumes_out_of_flow_alone: false,
      avoids_break_inside: false,
      propagated_page_name: PageName::default(),
    }
  }
}

impl LayoutResult {
  /// The out-of-flow boxes inside, in the border box of a box that placed this one at `offset`.
  pub(crate) fn out_of_flow_moved_by(
    &self,
    offset: Point<LayoutUnit>,
  ) -> impl Iterator<Item = OutOfFlowCandidate> + '_ {
    self
      .out_of_flow
      .iter()
      .map(move |candidate| candidate.moved_by(offset))
  }

  /// Which fragment of its box the layout is.
  pub(crate) fn fragment_index(&self) -> usize {
    #[cfg(feature = "fragmentation")]
    return self.break_info.fragment_index;
    #[cfg(not(feature = "fragmentation"))]
    return 0;
  }

  /// Whether the layout repeats its box's first, as a table header's does on each later page.
  pub(crate) fn is_repeated(&self) -> bool {
    #[cfg(feature = "fragmentation")]
    return self.break_info.is_repeated;
    #[cfg(not(feature = "fragmentation"))]
    return false;
  }

  /// A layout that ended with `status` before it had a size.
  pub(crate) fn failed(status: LayoutStatus) -> Self {
    Self {
      status,
      ..Self::new(LogicalSize::default())
    }
  }

  /// A successful layout of a border box `size`.
  pub(crate) fn new(size: LogicalSize) -> Self {
    Self {
      status: LayoutStatus::Success,
      size,
      border: Rect::default(),
      padding: Rect::default(),
      intrinsic_block_size: size.block_size,
      bfc_line_offset: LayoutUnit::ZERO,
      bfc_block_offset: None,
      line_box_bfc_block_offset: None,
      clearance_after_line: LayoutUnit::ZERO,
      lines_until_clamp: None,
      line_clamp_after_layout_object: None,
      end_margin_strut: MarginStrut::default(),
      exclusion_space: None,
      adjoining_object_types: AdjoiningObjectTypes::empty(),
      is_self_collapsing: false,
      is_pushed_by_floats: false,
      first_baseline: None,
      last_baseline: None,
      use_last_baseline_for_inline_baseline: false,
      is_line_clamp_clipped_float: false,
      is_hidden_due_to_layout: false,
      out_of_flow: Vec::new(),
      table_section_row_offsets: None,
      #[cfg(feature = "fragmentation")]
      break_info: BreakInfo::default(),
      children: Vec::new(),
      content: None,
    }
  }

  /// A successful layout of `style`'s border box `size` under `space`.
  pub(crate) fn of_box(size: LogicalSize, style: &LayoutStyle, space: &ConstraintSpace) -> Self {
    let percentage_inline_size = space.percentage_resolution_inline_size;

    Self {
      border: style.border,
      padding: style.padding.as_ref().map(|padding| {
        padding
          .resolve_or_zero(percentage_inline_size)
          .max(LayoutUnit::ZERO)
          .to_float()
      }),
      ..Self::new(size)
    }
  }

  /// The box's layout with its border box at `location`.
  pub(crate) fn computed_layout(&self, location: Point<LayoutUnit>) -> ComputedLayout {
    ComputedLayout::new(
      location.map(LayoutUnit::to_float),
      Size {
        width: self.size.inline_size.to_float(),
        height: self.size.block_size.to_float(),
      },
      self.border,
      self.padding,
    )
  }

  /// Blink's `ForceInlineBaselineSynthesis`: an inline-block's scroll container that scrolls in
  /// the block axis takes its block-end margin edge for a baseline.
  pub(crate) fn forces_inline_baseline_synthesis(&self, style: &LayoutStyle) -> bool {
    self.use_last_baseline_for_inline_baseline
      && !style.overflow.y.is_clip_or_visible()
      && !style.ignores_overflow_for_inline_block_baseline
  }

  /// Blink's `LogicalBoxFragment::BaselineMetrics` baseline, none where the line synthesizes one.
  pub(crate) fn inline_baseline(&self, style: &LayoutStyle) -> Option<LayoutUnit> {
    match style.baseline_source {
      BaselineSource::Auto if style.takes_border_box_baseline => Some(self.size.block_size),
      BaselineSource::Auto if self.forces_inline_baseline_synthesis(style) => None,
      BaselineSource::Auto if self.use_last_baseline_for_inline_baseline => self.last_baseline,
      BaselineSource::Auto | BaselineSource::First => self.first_baseline,
      BaselineSource::Last => self.last_baseline,
    }
  }

  /// A layout that stopped at `bfc_block_offset`, which its container resolves and lays it out at
  /// again.
  pub(crate) fn aborted(
    status: LayoutStatus,
    bfc_block_offset: Option<LayoutUnit>,
    is_pushed_by_floats: bool,
  ) -> Self {
    Self {
      status,
      bfc_block_offset,
      is_pushed_by_floats,
      ..Self::new(LogicalSize::default())
    }
  }
}
