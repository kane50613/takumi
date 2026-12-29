//! Places flex items in their lines.

use std::{ops::Range, rc::Rc};

#[cfg(feature = "fragmentation")]
use crate::layout::flex::fragmentation::{FlexBreakTokenData, Relayout};
use crate::{
  geometry::NodeId,
  layout::{
    constraint_space::{CacheSlot, ConstraintSpace},
    content_alignment::{ContentAlignment, ContentDistribution, ContentPosition},
    flex::{
      alignment::{ItemPosition, Shares},
      item::{FlexItem, FlexItems, GivenSizes},
      line::{break_into_lines, resolve_flexible_lengths},
    },
    fragmentation_layout_input::{ChildBreakToken, FragmentationLayoutInput},
    frame::LayoutFrame,
    layout_result::{
      BlockEdge, InlineEdge, LayoutResult, LayoutStatus, LogicalAlignmentDirection,
      LogicalStaticPosition, OutOfFlowCandidate,
    },
    length_utils::{
      LengthResolver, ReplacedSizeMode, child_available_size, child_percentage_size, margins_for,
    },
    logical_rect::{AvailableLogicalSize, LogicalBoxStrut, LogicalOffset, LogicalSize},
    min_max_sizes::{MinMaxSizes, MinMaxSizesResult},
    relative_utils::compute_relative_offset,
    tree::LayoutTree,
    widget::default_checkable_size,
  },
  layout_unit::LayoutUnit,
  style::{Direction, FlexDirection, FlexWrap},
};

/// Items that share a line.
pub(super) struct FlexLine {
  items: Range<usize>,
  main_free_space: LayoutUnit,
  cross_size: LayoutUnit,
  /// The ascent the baseline-aligned items share, from the line's cross-start edge, or its
  /// cross-end edge under `wrap-reverse`.
  ascent: Option<LayoutUnit>,
}

/// The baselines the first and last line give the container.
#[derive(Clone, Copy, Default)]
pub(super) struct Baselines {
  pub(super) first: Option<LayoutUnit>,
  pub(super) last: Option<LayoutUnit>,
}

impl Baselines {
  /// Blink's `AccumulateItem` for an item at `block_offset`.
  pub(super) fn add_item(
    &mut self,
    result: &LayoutResult,
    block_offset: LayoutUnit,
    (is_first_line, is_last_line): (bool, bool),
  ) {
    let block_size = result.size.block_size;

    if is_first_line {
      self
        .first
        .get_or_insert(block_offset + result.first_baseline.unwrap_or(block_size));
    }
    if is_last_line {
      self.last = Some(block_offset + result.last_baseline.unwrap_or(block_size));
    }
  }
}

/// Which part of the container an out-of-flow child sits at in one axis.
#[derive(Clone, Copy, PartialEq, Eq)]
enum AxisEdge {
  Start,
  Center,
  End,
}

impl AxisEdge {
  fn offset(self, size: LayoutUnit) -> LayoutUnit {
    match self {
      Self::Start => LayoutUnit::ZERO,
      Self::Center => size / 2,
      Self::End => size,
    }
  }
}

pub(crate) struct FlexLayoutAlgorithm<'t, 'r> {
  pub(super) frame: LayoutFrame<'t, 'r>,
  border_padding: LogicalBoxStrut,
  /// The border-box inline size, none while sizing intrinsically.
  pub(super) inline_size: Option<LayoutUnit>,
  pub(super) available_size: AvailableLogicalSize,
  pub(super) percentage_size: AvailableLogicalSize,
  pub(super) is_webkit_box: bool,
  pub(super) is_column: bool,
  is_reverse: bool,
  pub(super) is_wrap_reverse: bool,
  pub(super) is_multi_line: bool,
  pub(super) balance_min_line_count: Option<usize>,
  gap_between_items: LayoutUnit,
  pub(super) gap_between_lines: LayoutUnit,
  /// The border-box block size, as if the box did not fragment.
  pub(super) block_size: LayoutUnit,
  pub(super) baselines: Baselines,
  /// The lines and what else the next page lays its items out from.
  #[cfg(feature = "fragmentation")]
  pub(super) pages: FlexBreakTokenData,
  /// What an earlier attempt found, and what this one found for the next.
  #[cfg(feature = "fragmentation")]
  pub(super) relayout: Relayout,
  #[cfg(feature = "fragmentation")]
  pub(super) next_relayout: Relayout,
}

impl<'t, 'r> FlexLayoutAlgorithm<'t, 'r> {
  /// Lays the flex container `node` out in `space`, resumed as `input` says.
  pub(crate) fn lay_out(
    tree: &mut LayoutTree<'r>,
    node: NodeId,
    space: &ConstraintSpace,
    input: &FragmentationLayoutInput,
  ) -> LayoutResult {
    #[cfg(feature = "fragmentation")]
    let mut relayout = Relayout::default();

    LayoutFrame::lay_out(tree, node, space, input, |frame| {
      let mut flex = FlexLayoutAlgorithm::new(frame, false);

      #[cfg(feature = "fragmentation")]
      {
        flex.relayout = std::mem::take(&mut relayout);
      }

      let result = flex.layout();

      #[cfg(feature = "fragmentation")]
      {
        relayout = std::mem::take(&mut flex.next_relayout);
      }
      result.unwrap_or_else(|status| flex.frame.failed(status))
    })
  }

  /// The algorithm for the container of `frame`, with an indefinite inline size when
  /// `is_intrinsic`.
  pub(crate) fn new(frame: LayoutFrame<'t, 'r>, is_intrinsic: bool) -> Self {
    let (space, style, node) = (frame.space, frame.style, frame.node);
    let resolver = LengthResolver::new(space, style);
    let inline_size = (!is_intrinsic).then(|| {
      resolver
        .inline_size_for_fragment(&mut |size_type| frame.tree.min_max_sizes(node, space, size_type))
    });
    let available_size = child_available_size(
      AvailableLogicalSize {
        inline_size,
        block_size: resolver.initial_block_size_for_fragment(None, inline_size),
      },
      resolver.border_padding,
    );
    let percentage_size =
      child_percentage_size(space, frame.tree.is_anonymous(node), available_size);
    let is_column = matches!(
      style.flex_direction,
      FlexDirection::Column | FlexDirection::ColumnReverse
    );
    let row_gap = style.row_gap.resolve(percentage_size.block_size);
    let column_gap = style.column_gap.resolve(percentage_size.inline_size);
    let (gap_between_items, gap_between_lines) = if is_column {
      (row_gap, column_gap)
    } else {
      (column_gap, row_gap)
    };

    Self {
      border_padding: resolver.border_padding,
      inline_size,
      available_size,
      percentage_size,
      is_webkit_box: style.display.is_deprecated_webkit_box(),
      is_column,
      is_reverse: matches!(
        style.flex_direction,
        FlexDirection::RowReverse | FlexDirection::ColumnReverse
      ),
      is_wrap_reverse: matches!(
        style.flex_wrap,
        FlexWrap::WrapReverse | FlexWrap::BalanceReverse
      ),
      is_multi_line: style.flex_wrap != FlexWrap::NoWrap,
      balance_min_line_count: matches!(
        style.flex_wrap,
        FlexWrap::Balance | FlexWrap::BalanceReverse
      )
      .then_some(style.flex_line_count.max(1)),
      gap_between_items: gap_between_items.unwrap_or(LayoutUnit::ZERO),
      gap_between_lines: gap_between_lines.unwrap_or(LayoutUnit::ZERO),
      block_size: LayoutUnit::ZERO,
      baselines: Baselines::default(),
      #[cfg(feature = "fragmentation")]
      pages: FlexBreakTokenData::default(),
      #[cfg(feature = "fragmentation")]
      relayout: Relayout::default(),
      #[cfg(feature = "fragmentation")]
      next_relayout: Relayout::default(),
      frame,
    }
  }

  /// Whether the cross size is known before layout, as a column's is.
  pub(super) fn is_cross_size_definite(&self) -> bool {
    self.is_column || self.available_size.block_size.is_some()
  }

  /// Blink's `MainAxisContentExtent`, given the size of the content where a column has it.
  pub(super) fn main_size(&self, content_size: Option<LayoutUnit>) -> LayoutUnit {
    if !self.is_column {
      return self.available_size.inline_size.unwrap_or(LayoutUnit::ZERO);
    }

    let border_padding = self.border_padding.block_sum();
    let resolver = LengthResolver::new(self.frame.space, self.frame.style);
    // An indefinite block size takes the max block size.
    let block_size = resolver
      .block_size_for_fragment(
        content_size.map(|size| size + border_padding),
        self.inline_size,
        None,
      )
      .unwrap_or_else(|| resolver.initial_min_max_block_sizes(None).max_size);

    if block_size == LayoutUnit::MAX {
      return block_size;
    }
    (block_size - border_padding).clamp_negative_to_zero()
  }

  /// The border-box block size for content `intrinsic_block_size` tall across every fragment.
  pub(super) fn block_size_for(&self, intrinsic_block_size: LayoutUnit) -> LayoutUnit {
    let mut resolver = LengthResolver::new(self.frame.space, self.frame.style);

    resolver.border_padding = self.frame.border_padding_for_size(resolver.border_padding);
    resolver
      .block_size_for_fragment(Some(intrinsic_block_size), self.inline_size, None)
      .unwrap_or(intrinsic_block_size)
  }

  /// Blink's `BaselineAscent` for an item laid out `size` in the cross axis: its own `baseline`, or
  /// one synthesized at its line-under edge, which in the vertical baseline writing mode of a
  /// left-to-right column is the left edge.
  fn ascent(&self, item: &FlexItem, size: LayoutUnit, baseline: Option<LayoutUnit>) -> LayoutUnit {
    let is_synthesized_at_end = !self.is_column || self.frame.space.direction == Direction::Rtl;
    let baseline = match baseline.filter(|_| !self.is_column) {
      Some(baseline) => baseline,
      None if is_synthesized_at_end => size,
      None => LayoutUnit::ZERO,
    };

    if self.is_wrap_reverse {
      item.margins.cross_end + size - baseline
    } else {
      item.margins.cross_start + baseline
    }
  }

  /// The cross size of an item flexed to its main size, with its first baseline where it has one.
  fn measure_cross_size(&mut self, item: &FlexItem) -> (LayoutUnit, Option<LayoutUnit>) {
    let style = self.frame.tree.layout_style(item.node);
    let space = self.space_for_layout(
      style,
      item.position,
      item.is_initial_block_size_indefinite,
      GivenSizes {
        inline: item.max_content_contribution,
        main: Some(item.flexed_border_box_size()),
        line_cross: None,
      },
    );
    let tree = &mut *self.frame.tree;

    if self.is_column {
      return (tree.item_inline_size(item.node, &space), None);
    }
    if tree.is_replaced(item.node) {
      let size = LengthResolver::new(&space, style)
        .replaced_size(tree.natural_size(item.node), ReplacedSizeMode::Normal);

      return (size.block_size, None);
    }

    let result = tree.layout(item.node, &space);

    (result.size.block_size, result.first_baseline)
  }

  /// Blink's `PlaceFlexItems`: `items` flexed in their lines, each with its cross size, and the
  /// intrinsic block size.
  fn build_lines(&mut self, items: &mut [FlexItem]) -> (Vec<FlexLine>, LayoutUnit) {
    let broken = break_into_lines(
      items,
      self.main_size(None),
      self.gap_between_items,
      self.is_multi_line,
      self.balance_min_line_count,
    );
    let longest = broken.iter().fold(LayoutUnit::ZERO, |longest, line| {
      longest.max(line.hypothetical_main_size)
    });
    // A column flexes all its lines to its intrinsic block size.
    let main_size = self.main_size(Some(longest));
    let definite_cross_size = self.definite_line_cross_size();
    let mut lines = Vec::with_capacity(broken.len());

    for line in broken {
      let line_items = &mut items[line.items.clone()];

      resolve_flexible_lengths(
        line_items,
        main_size,
        line.hypothetical_main_size,
        self.gap_between_items,
      );

      let mut main_free_space = main_size - self.gap_between_items * (line_items.len() as i32 - 1);
      let mut cross_size = LayoutUnit::ZERO;
      let mut baseline_extent: Option<(LayoutUnit, LayoutUnit)> = None;

      for item in &*line_items {
        main_free_space -= item.flexed_margin_box_size();

        let is_baseline = item.position == ItemPosition::Baseline;

        // A line with a definite cross size and no baselines needs no more.
        if !is_baseline && definite_cross_size.is_some() {
          continue;
        }

        let (size, baseline) = self.measure_cross_size(item);
        let mut outer_size = size + (item.margins.cross_start + item.margins.cross_end);

        if is_baseline {
          let ascent = self.ascent(item, size, baseline);
          let descent = outer_size - ascent;
          let (line_ascent, line_descent) = baseline_extent
            .map_or((ascent, descent), |(line_ascent, line_descent)| {
              (line_ascent.max(ascent), line_descent.max(descent))
            });

          outer_size = line_ascent + line_descent;
          baseline_extent = Some((line_ascent, line_descent));
        }
        cross_size = cross_size.max(outer_size);
      }
      lines.push(FlexLine {
        items: line.items,
        main_free_space,
        cross_size: definite_cross_size.unwrap_or(cross_size),
        ascent: baseline_extent.map(|(ascent, _)| ascent),
      });
    }

    let mut content_size = LayoutUnit::ZERO;

    // Blink's `ClampIntrinsicBlockSize`: a block-size-contained box takes none from its lines.
    if let Some(size) =
      default_checkable_size(&self.frame.tree.render_node(self.frame.node).context)
    {
      content_size = size;
    } else if !lines.is_empty() && !self.frame.style.contains_block_size() {
      content_size = if self.is_column {
        longest
      } else {
        self.cross_size_of(&lines)
      };
    }
    (lines, content_size + self.border_padding.block_sum())
  }

  /// The cross size of `lines` with the gaps between them.
  fn cross_size_of(&self, lines: &[FlexLine]) -> LayoutUnit {
    lines
      .iter()
      .fold(LayoutUnit::ZERO, |sum, line| sum + line.cross_size)
      + self.gap_between_lines * (lines.len() as i32 - 1)
  }

  /// The cross size a single line takes when its container's is definite.
  fn definite_line_cross_size(&self) -> Option<LayoutUnit> {
    if self.is_multi_line {
      return None;
    }
    if self.is_column {
      return self.available_size.inline_size;
    }

    let style = self.frame.style;
    let (min, max) = (&style.min_size.height, &style.max_size.height);
    // The automatic minimum of an aspect ratio, or a content-based min or max block size, leaves
    // the block size indefinite. https://github.com/w3c/csswg-drafts/issues/12123
    let depends_on_content =
      style.aspect_ratio.is_some() && style.overflow.y.is_clip_or_visible() && min.is_auto()
        || min.is_content_or_intrinsic()
        || max.is_content_or_intrinsic();

    self
      .available_size
      .block_size
      .filter(|_| !depends_on_content)
  }

  /// Blink's `GiveItemsFinalPositionAndSize`: lays the items out where they sit in `lines`, or
  /// keeps where that is for a container that breaks, which lays its items out on each page.
  fn position_items(&mut self, items: &[FlexItem], lines: &mut [FlexLine]) {
    #[cfg(feature = "fragmentation")]
    self
      .pages
      .reset_row_breaks(self.frame.space, self.is_column, lines.len());

    #[cfg(feature = "fragmentation")]
    let is_fragmented = self.frame.involved_in_block_fragmentation();
    let align_content = ContentAlignment::of(self.frame.style.align_content);
    let justify_content = ContentAlignment::of(self.frame.style.justify_content);
    let (main_start, cross_start) = if self.is_column {
      (
        self.border_padding.block_start,
        self.border_padding.inline_start,
      )
    } else {
      (
        self.border_padding.inline_start,
        self.border_padding.block_start,
      )
    };
    let content_size = self.content_size();
    let cross_size = if self.is_column {
      content_size.inline_size
    } else {
      content_size.block_size
    };
    let line_count = lines.len();
    let mut cross_free_space = cross_size - self.cross_size_of(lines);

    if self.is_wrap_reverse {
      lines.reverse();
    }
    if !self.is_multi_line {
      // A single line takes the whole cross size.
      if let Some(line) = lines.last_mut() {
        line.cross_size = cross_size;
      }
      cross_free_space = LayoutUnit::ZERO;
    } else if line_count > 0
      && cross_free_space >= LayoutUnit::ZERO
      && (align_content.distribution == ContentDistribution::Stretch
        || (align_content.position == ContentPosition::Normal
          && align_content.distribution == ContentDistribution::Default))
    {
      let mut extra = Shares::new(cross_free_space, line_count);

      for line in lines.iter_mut() {
        line.cross_size += extra.next();
      }
      cross_free_space = LayoutUnit::ZERO;
    }

    let mut space_between_lines = align_content.space_between(cross_free_space, line_count);
    let mut line_offset = cross_start
      + align_content.initial_offset(cross_free_space, line_count, self.is_wrap_reverse);
    let mut line_baselines = Baselines::default();

    #[cfg(feature = "fragmentation")]
    {
      self.pages.gap_between_lines = self.gap_between_lines + space_between_lines.base_size();
    }

    for (line_index, line) in lines.iter().enumerate() {
      let edge_lines = (line_index == 0, line_index + 1 == line_count);
      let item_count = line.items.len();

      if let Some(ascent) = line.ascent.filter(|_| !self.is_column) {
        let baseline = line_offset
          + if self.is_wrap_reverse {
            line.cross_size - ascent
          } else {
            ascent
          };

        line_baselines.first = line_baselines.first.or(edge_lines.0.then_some(baseline));
        line_baselines.last = edge_lines.1.then_some(baseline);
      }
      #[cfg(feature = "fragmentation")]
      if is_fragmented {
        self
          .pages
          .add_line(line_offset, line.cross_size, item_count);
      }

      let auto_margin_count = items[line.items.clone()]
        .iter()
        .map(FlexItem::main_auto_margin_count)
        .sum();
      let takes_auto_margins = auto_margin_count > 0 && line.main_free_space > LayoutUnit::ZERO;
      let (mut auto_margins, main_free_space) = if takes_auto_margins {
        (
          Shares::new(line.main_free_space, auto_margin_count),
          LayoutUnit::ZERO,
        )
      } else {
        (Shares::default(), line.main_free_space)
      };
      let mut space_between_items = justify_content.space_between(main_free_space, item_count);
      let mut main_offset =
        main_start + justify_content.initial_offset(main_free_space, item_count, self.is_reverse);

      for index in 0..item_count {
        let item = &items[if self.is_reverse {
          line.items.end - 1 - index
        } else {
          line.items.start + index
        }];
        let style = self.frame.tree.layout_style(item.node);
        let space = self.space_for_layout(
          style,
          item.position,
          item.is_initial_block_size_indefinite,
          GivenSizes {
            main: Some(item.flexed_border_box_size()),
            line_cross: Some(line.cross_size),
            ..GivenSizes::default()
          },
        );
        let result = self.lay_out_item(item.node, &space);

        #[cfg(feature = "fragmentation")]
        self.pages.join_row_breaks(
          self.frame.space,
          self.is_column,
          (line_index, index == 0, index + 1 == item_count),
          (style, &result),
        );

        let mut margins = item.margins;
        let size = if self.is_column {
          result.size.inline_size
        } else {
          result.size.block_size
        };
        let free = line.cross_size - margins.cross_start - size - margins.cross_end;
        let auto_free = free.clamp_negative_to_zero();

        match (item.auto_margins.cross_start, item.auto_margins.cross_end) {
          (true, true) => {
            margins.cross_start = auto_free / 2;
            margins.cross_end = auto_free / 2;
          }
          (true, false) => margins.cross_start = auto_free,
          (false, true) => margins.cross_end = auto_free,
          (false, false) => {}
        }
        // Main-axis auto margins share the line's free space.
        if item.auto_margins.main_start {
          margins.main_start = auto_margins.next();
        }
        if item.auto_margins.main_end {
          margins.main_end = auto_margins.next();
        }

        let free = if self.is_align_self_safe(style) {
          auto_free
        } else {
          free
        };
        let offset_in_line = match item.position {
          ItemPosition::Center => free / 2,
          ItemPosition::FlowEnd => free,
          ItemPosition::Stretch if self.is_wrap_reverse => free,
          ItemPosition::FlowStart | ItemPosition::Stretch => LayoutUnit::ZERO,
          ItemPosition::Baseline => {
            let delta = line.ascent.unwrap_or(LayoutUnit::MIN)
              - self.ascent(item, size, result.first_baseline);

            if self.is_wrap_reverse {
              free - delta
            } else {
              delta
            }
          }
        };

        main_offset += margins.main_start;

        let cross_offset = line_offset + offset_in_line + margins.cross_start;
        let offset = if self.is_column {
          LogicalOffset::new(cross_offset, main_offset)
        } else {
          LogicalOffset::new(main_offset, cross_offset)
        };
        let gap = space_between_items.next() + self.gap_between_items;

        main_offset += item.flexed_border_box_size() + margins.main_end + gap;
        #[cfg(feature = "fragmentation")]
        if is_fragmented {
          let margin_block_end = if self.is_column {
            margins.main_end
          } else {
            margins.cross_end
          };

          self.keep_item_for_pages(item, offset, margin_block_end, gap, &result);
          continue;
        }
        self
          .baselines
          .add_item(&result, offset.block_offset, edge_lines);
        self.place(item.node, &ChildBreakToken::default(), offset, result);
      }
      line_offset += line.cross_size + space_between_lines.next() + self.gap_between_lines;
    }
    self.baselines.first = line_baselines.first.or(self.baselines.first);
    self.baselines.last = line_baselines.last.or(self.baselines.last);
  }

  /// Lays an item out at its final size. A container that breaks lays its items out again on each
  /// page and places none of these, so a measure of the same size serves.
  fn lay_out_item(&mut self, node: NodeId, space: &ConstraintSpace) -> Rc<LayoutResult> {
    let is_fragmented = self.frame.involved_in_block_fragmentation();
    let tree = &mut *self.frame.tree;

    if is_fragmented && let Some(result) = tree.measure_for_layout(node, space) {
      return result;
    }
    tree.layout(node, space)
  }

  /// Places an item at `offset`, moved by `position: relative`.
  pub(super) fn place(
    &mut self,
    node: NodeId,
    token: &ChildBreakToken,
    offset: LogicalOffset,
    result: Rc<LayoutResult>,
  ) {
    let direction = self.frame.space.direction;
    let relative_offset = compute_relative_offset(
      self.frame.tree.render_node(node),
      direction,
      self.available_size.inline_size.map(LayoutUnit::to_float),
      self.available_size.block_size.map(LayoutUnit::to_float),
    )
    .map(LayoutUnit::from_float);
    let location = offset.to_physical(
      direction,
      self.inline_size.unwrap_or_default(),
      result.size.inline_size,
    );

    self
      .frame
      .place_moved(node, token, location, relative_offset, result);
  }

  /// The size inside the border and padding, as if the box did not fragment.
  fn content_size(&self) -> LogicalSize {
    LogicalSize::new(
      (self.inline_size.unwrap_or_default() - self.border_padding.inline_sum())
        .clamp_negative_to_zero(),
      (self.block_size - self.border_padding.block_sum()).clamp_negative_to_zero(),
    )
  }

  /// Blink's `HandleOutOfFlowPositionedItems`, returning the `children` a later page places, given
  /// whether this one has the container's block center and end.
  fn add_out_of_flow(
    &mut self,
    mut children: Vec<NodeId>,
    (has_center, has_end): (bool, bool),
  ) -> Vec<NodeId> {
    let content_size = self.content_size();
    let justify = ContentAlignment::of(self.frame.style.justify_content);
    let is_spread = matches!(
      justify.distribution,
      ContentDistribution::SpaceAround | ContentDistribution::SpaceEvenly
    );
    // Blink's `MainAxisStaticPositionEdge`.
    let main_edge = match justify.position {
      ContentPosition::FlowEnd if self.is_reverse => AxisEdge::Start,
      ContentPosition::FlowEnd => AxisEdge::End,
      ContentPosition::Center => AxisEdge::Center,
      _ if is_spread => AxisEdge::Center,
      ContentPosition::Start => AxisEdge::Start,
      ContentPosition::End => AxisEdge::End,
      _ if self.is_reverse => AxisEdge::End,
      _ => AxisEdge::Start,
    };
    let consumed_block_size = self.frame.previously_consumed_block_size();

    children.retain(|&child| {
      let style = self.frame.tree.layout_style(child);
      // Blink's `CrossAxisStaticPositionEdge`: `stretch` stays at the start, which `wrap-reverse`
      // moves to the end.
      let cross_edge = match self.item_position(style) {
        ItemPosition::Stretch if self.is_wrap_reverse => AxisEdge::End,
        ItemPosition::FlowEnd => AxisEdge::End,
        ItemPosition::Center => AxisEdge::Center,
        _ => AxisEdge::Start,
      };
      let (inline_edge, block_edge, align_self_direction) = if self.is_column {
        (cross_edge, main_edge, LogicalAlignmentDirection::Inline)
      } else {
        (main_edge, cross_edge, LogicalAlignmentDirection::Block)
      };

      if (block_edge == AxisEdge::Center && !has_center)
        || (block_edge == AxisEdge::End && !has_end)
      {
        return true;
      }

      let position = LogicalStaticPosition {
        offset: LogicalOffset::new(
          self.border_padding.inline_start + inline_edge.offset(content_size.inline_size),
          self.border_padding.block_start + block_edge.offset(content_size.block_size)
            - consumed_block_size,
        ),
        inline_edge: match inline_edge {
          AxisEdge::Start => InlineEdge::Start,
          AxisEdge::Center => InlineEdge::Center,
          AxisEdge::End => InlineEdge::End,
        },
        block_edge: match block_edge {
          AxisEdge::Start => BlockEdge::Start,
          AxisEdge::Center => BlockEdge::Center,
          AxisEdge::End => BlockEdge::End,
        },
        align_self_direction,
      };

      self.frame.out_of_flow.push(OutOfFlowCandidate::new(
        child,
        position.to_physical(
          self.frame.space.direction,
          self.inline_size.unwrap_or_default(),
        ),
      ));
      false
    });
    children
  }

  /// Blink's `LayoutInternal`.
  fn layout(&mut self) -> Result<LayoutResult, LayoutStatus> {
    let space = self.frame.space;
    let inline_size = self.inline_size.unwrap_or_default();

    #[cfg(feature = "fragmentation")]
    {
      self.frame.builder.has_non_visible_block_overflow = self
        .frame
        .tree
        .has_non_visible_block_overflow(self.frame.node);
    }
    self.frame.begin(self.border_padding, inline_size);

    let is_fragmented = self.frame.involved_in_block_fragmentation();
    #[cfg(feature = "fragmentation")]
    let resumed = self.resume();
    #[cfg(not(feature = "fragmentation"))]
    let resumed = None;
    #[cfg_attr(not(feature = "fragmentation"), allow(unused_mut))]
    let (out_of_flow, mut intrinsic_block_size) = match resumed {
      Some((out_of_flow, intrinsic_block_size)) => {
        self.block_size = self.block_size_for(intrinsic_block_size);
        (out_of_flow, intrinsic_block_size)
      }
      None => {
        let FlexItems {
          mut items,
          out_of_flow,
          ..
        } = self.collect_items();
        let (mut lines, intrinsic_block_size) = self.build_lines(&mut items);

        self.block_size = self.block_size_for(intrinsic_block_size);
        if space.cache_slot == CacheSlot::Measure
          && space.skip_measure_baselines
          && !is_fragmented
          && !space.should_propagate_child_break_values
        {
          return Ok(self.result(self.block_size, intrinsic_block_size));
        }
        self.position_items(&items, &mut lines);
        (out_of_flow, intrinsic_block_size)
      }
    };
    #[cfg_attr(not(feature = "fragmentation"), allow(unused_mut))]
    let (mut block_size, mut fragment_intrinsic_block_size) =
      (self.block_size, intrinsic_block_size);
    #[cfg_attr(not(feature = "fragmentation"), allow(unused_mut))]
    let mut block_edges = (true, true);

    #[cfg(feature = "fragmentation")]
    if is_fragmented {
      (block_size, fragment_intrinsic_block_size) = self.lay_out_page(&mut intrinsic_block_size)?;
      block_edges = self.block_edges_on_page(intrinsic_block_size);
    }

    #[cfg_attr(not(feature = "fragmentation"), allow(unused_variables))]
    let held_out_of_flow = self.add_out_of_flow(out_of_flow, block_edges);

    #[cfg(feature = "fragmentation")]
    self.end_page(held_out_of_flow, intrinsic_block_size);

    let mut result = self.result(block_size, fragment_intrinsic_block_size);

    result.first_baseline = self.baselines.first;
    result.last_baseline = self.baselines.last;
    self.frame.lay_out_out_of_flow(&mut result);
    Ok(self.frame.finish(result))
  }

  fn result(&self, block_size: LayoutUnit, intrinsic_block_size: LayoutUnit) -> LayoutResult {
    let space = self.frame.space;
    let size = LogicalSize::new(self.inline_size.unwrap_or_default(), block_size);

    LayoutResult {
      intrinsic_block_size,
      bfc_line_offset: space.bfc_offset.line_offset,
      bfc_block_offset: Some(space.bfc_offset.block_offset),
      ..LayoutResult::of_box(size, self.frame.style, space)
    }
  }

  /// Blink's `ComputeMinMaxSizes`.
  pub(crate) fn compute_min_max_sizes(mut self) -> MinMaxSizesResult {
    let (mut sizes, depends_on_block_constraints) = match (self.is_column, self.is_multi_line) {
      (false, _) => self.row_min_max_sizes(),
      (true, false) => self.column_min_max_sizes(),
      // Block constraints may change how many columns it has.
      (true, true) => (self.columns_min_max_sizes(), true),
    };

    sizes.max_size = sizes.max_size.max(sizes.min_size);
    sizes.encompass(LayoutUnit::ZERO);
    sizes += self.border_padding.inline_sum();
    MinMaxSizesResult::new(sizes, depends_on_block_constraints)
  }

  /// A single column takes its widest item.
  fn column_min_max_sizes(&mut self) -> (MinMaxSizes, bool) {
    let mut sizes = MinMaxSizes::default();
    let mut depends_on_block_constraints = false;

    for (child, style) in self.shown_children() {
      if style.is_out_of_flow() {
        continue;
      }

      let position = self.in_flow_position(style, self.auto_margins(style));
      let space = self.space_for_contribution(style, position);
      let contribution = self
        .frame
        .tree
        .min_and_max_content_contribution(child, &space);
      let margins = margins_for(style, None, self.frame.space.direction).inline_sum();

      depends_on_block_constraints |= contribution.depends_on_block_constraints;
      sizes.min_size = sizes.min_size.max(contribution.sizes.min_size + margins);
      sizes.max_size = sizes.max_size.max(contribution.sizes.max_size + margins);
    }
    (sizes, depends_on_block_constraints)
  }

  /// Blink's `ComputeMinMaxSizeOfMultilineColumnContainer`: the items laid out at the widest
  /// max-content width of any of them, as wide as their lines reach.
  fn columns_min_max_sizes(&mut self) -> MinMaxSizes {
    let mut found = self.collect_items();
    let (lines, _) = self.build_lines(&mut found.items);

    MinMaxSizes {
      min_size: found.widest_min_content,
      max_size: if lines.is_empty() {
        LayoutUnit::ZERO
      } else {
        self.cross_size_of(&lines)
      },
    }
  }

  /// Blink's `ComputeMinMaxSizeOfRowContainer`.
  fn row_min_max_sizes(&mut self) -> (MinMaxSizes, bool) {
    let items = self.collect_items().items;
    let mut sizes = MinMaxSizes::default();
    let mut depends_on_block_constraints = false;

    // Only balancing breaks lines here, otherwise every item shares one.
    for line in break_into_lines(
      &items,
      LayoutUnit::MAX,
      self.gap_between_items,
      false,
      self.balance_min_line_count,
    ) {
      let mut line_sizes = MinMaxSizes::default();

      line_sizes += self.gap_between_items * (line.items.len() as i32 - 1);
      for item in &items[line.items] {
        let style = self.frame.tree.layout_style(item.node);
        let space = self.space_for_contribution(style, item.position);
        let contribution = self
          .frame
          .tree
          .min_and_max_content_contribution(item.node, &space);
        let base_size = item.base_size + item.main_border_padding;
        let margins = item.margins.main_start + item.margins.main_end;
        // An item that cannot grow or shrink toward its contribution keeps its hypothetical size.
        let outer_size = |size: LayoutUnit| {
          let is_stuck = (size > base_size && item.flex_grow == 0.0)
            || (size < base_size && item.flex_shrink == 0.0);

          if is_stuck && !item.is_basis_indefinite {
            item.hypothetical_margin_box_size()
          } else {
            size + margins
          }
        };

        depends_on_block_constraints |= contribution.depends_on_block_constraints;
        line_sizes.max_size += outer_size(contribution.sizes.max_size);
        if self.is_multi_line {
          // A wrapping container puts each item on a line of its own.
          sizes.min_size = sizes.min_size.max(contribution.sizes.min_size + margins);
        } else {
          line_sizes.min_size += outer_size(contribution.sizes.min_size);
        }
      }
      if !self.is_multi_line {
        sizes.min_size = sizes.min_size.max(line_sizes.min_size);
      }
      sizes.max_size = sizes.max_size.max(line_sizes.max_size);
    }
    (sizes, depends_on_block_constraints)
  }
}
