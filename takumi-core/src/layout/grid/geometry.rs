//! Where a finished grid puts the out-of-flow boxes in it.
//!
//! Follows Blink under the notice in LICENSE-CHROMIUM.

use std::rc::Rc;

use super::{
  Axes, Axis, GridPosition,
  item::{Alignment, AxisEdge, subgridded_axes},
  lines::GridLineResolver,
  placement::GridPlacementData,
  subgrid::GridData,
};
use crate::{
  geometry::{NodeId, Point, Size},
  layout::{
    layout_result::{BlockEdge, InlineEdge, LogicalStaticPosition},
    layout_style::LayoutStyle,
    logical_rect::LogicalRect,
    out_of_flow::ContainingBlock,
    tree::LayoutTree,
  },
  layout_unit::LayoutUnit,
  style::Direction,
};

/// The tracks of a grid laid out in one piece, and the lines its style names.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct GridGeometry {
  pub(super) placement: Rc<GridPlacementData>,
  pub(super) data: GridData,
  pub(super) direction: Direction,
  pub(super) inline_size: LayoutUnit,
}

impl GridGeometry {
  /// Blink's `ComputeOutOfFlowItemContainingRect`: the grid area a box styled `style` resolves its
  /// insets against, an edge its style leaves `auto` that of `padding_box`.
  pub(super) fn out_of_flow_area(
    &self,
    padding_box: LogicalRect,
    style: &LayoutStyle,
  ) -> LogicalRect {
    let (offset, size) = (padding_box.offset, padding_box.size);
    let columns = self.clip(Axis::Columns, style, offset.inline_offset, size.inline_size);
    let rows = self.clip(Axis::Rows, style, offset.block_offset, size.block_size);

    LogicalRect::new(columns.0, rows.0, columns.1, rows.1)
  }

  /// The offset and size of the area of a box styled `style` in `axis`, in a padding box `size`
  /// large at `offset`.
  fn clip(
    &self,
    axis: Axis,
    style: &LayoutStyle,
    mut offset: LayoutUnit,
    mut size: LayoutUnit,
  ) -> (LayoutUnit, LayoutUnit) {
    let tracks = &self.data[axis].tracks;
    let span = self.placement.lines.resolve(style, axis);
    let (start, end) = GridLineResolver::positions(style, axis);
    // Blink's `ResolveOutOfFlowItemGridLines`: the lines in the implicit grid.
    let line = |line: i32, position: &GridPosition| {
      usize::try_from(line + self.placement.start_offset[axis] as i32)
        .ok()
        .filter(|&line| {
          span.is_definite && *position != GridPosition::Auto && line <= tracks.end_line()
        })
    };

    if let Some(line) = line(span.start, start) {
      let is_last = line == tracks.end_line();
      let range = tracks.range_at(line) - usize::from(is_last && line > 0);
      let start = tracks.line_offset(line, range, is_last);

      size = (offset + size - start).clamp_negative_to_zero();
      offset = start;
    }
    if let Some(line) = line(span.end, end) {
      let range = tracks.range_at(line.saturating_sub(1));

      size = (tracks.line_offset(line, range, line > 0) - offset).clamp_negative_to_zero();
    }
    (offset, size)
  }
}

/// Blink's `AlignmentOffsetForOutOfFlow`: the static position in `area` of a box styled `style` in
/// the grid styled `grid`.
pub(super) fn static_position(
  area: LogicalRect,
  style: &LayoutStyle,
  grid: &LayoutStyle,
  is_replaced: bool,
) -> LogicalStaticPosition {
  let subgridded = subgridded_axes(style, is_replaced);
  let edges =
    Axes::of(|axis| Alignment::new(axis, style, grid, is_replaced, subgridded[axis]).edge);
  let mut offset = area.offset;

  offset.inline_offset += edges.columns.offset(area.size.inline_size);
  offset.block_offset += edges.rows.offset(area.size.block_size);
  LogicalStaticPosition {
    offset,
    inline_edge: match edges.columns {
      AxisEdge::Start | AxisEdge::FirstBaseline => InlineEdge::Start,
      AxisEdge::Center => InlineEdge::Center,
      AxisEdge::End => InlineEdge::End,
    },
    block_edge: match edges.rows {
      AxisEdge::Start | AxisEdge::FirstBaseline => BlockEdge::Start,
      AxisEdge::Center => BlockEdge::Center,
      AxisEdge::End => BlockEdge::End,
    },
    ..LogicalStaticPosition::default()
  }
}

impl LayoutTree<'_> {
  /// The grid area an out-of-flow `node` resolves its insets against.
  pub(crate) fn grid_area(
    &self,
    geometry: &GridGeometry,
    node: NodeId,
    containing_block: ContainingBlock,
    previously_consumed_block_size: LayoutUnit,
  ) -> ContainingBlock {
    let ContainingBlock { origin, size } = containing_block;
    let mirror = |x: LayoutUnit, width: LayoutUnit| match geometry.direction {
      Direction::Ltr => x,
      Direction::Rtl => geometry.inline_size - x - width,
    };
    let area = geometry.out_of_flow_area(
      LogicalRect::new(
        mirror(origin.x, size.width),
        origin.y + previously_consumed_block_size,
        size.width,
        size.height,
      ),
      self.layout_style(node),
    );

    ContainingBlock {
      origin: Point::new(
        mirror(area.offset.inline_offset, area.size.inline_size),
        area.offset.block_offset - previously_consumed_block_size,
      ),
      size: Size {
        width: area.size.inline_size,
        height: area.size.block_size,
      },
    }
  }
}
