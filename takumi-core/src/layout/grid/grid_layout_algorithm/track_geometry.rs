//! Where the tracks of a finished grid put an area, for the out-of-flow boxes in it.

use std::rc::Rc;

use crate::{
  geometry::{Point, Size},
  layout::{
    grid::{
      grid_data::GridLayoutData,
      grid_item::{AxisEdge, GridItemData, GridItemIndices},
      grid_placement::GridPlacementData,
      grid_track_collection::GridTrackCollection,
    },
    layout_result::{BlockEdge, InlineEdge, LogicalStaticPosition},
    logical_rect::{LogicalRect, LogicalSize},
  },
  layout_unit::LayoutUnit,
  style::Direction,
};

/// The grid tracks and item placement used by one fragment's out-of-flow boxes.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct GridGeometry {
  pub(super) placement_data: Rc<GridPlacementData>,
  pub(super) layout_data: GridLayoutData,
  pub(super) direction: Direction,
  pub(super) inline_size: LayoutUnit,
}

/// Blink's `ComputeTrackSizesInRange`: each set's size per track, as a quotient and remainder of
/// raw values.
fn track_sizes_in_range(
  track_collection: &GridTrackCollection,
  range_begin_set_index: usize,
  range_set_count: usize,
) -> Vec<(i32, i32)> {
  (range_begin_set_index..range_begin_set_index + range_set_count)
    .map(|index| {
      let set_track_count = track_collection.set_track_count(index) as i32;
      let set_size = (track_collection.set_offset(index + 1)
        - track_collection.set_offset(index)
        - track_collection.gutter_size * set_track_count)
        .clamp_negative_to_zero();

      (
        set_size.raw_value() / set_track_count,
        set_size.raw_value() % set_track_count,
      )
    })
    .collect()
}

/// Blink's `ComputeTrackOffsetInRange`.
fn track_offset_in_range(
  track_collection: &GridTrackCollection,
  range_begin_set_index: usize,
  range_set_count: usize,
  offset_in_range: usize,
) -> LayoutUnit {
  if range_set_count == 0 || offset_in_range == 0 {
    return LayoutUnit::ZERO;
  }

  let floor_set_track_count = offset_in_range / range_set_count;
  let remaining_track_count = offset_in_range % range_set_count;
  let mut index_offset = track_collection.gutter_size * offset_in_range as i32;

  for (index, (quotient, remainder)) in
    track_sizes_in_range(track_collection, range_begin_set_index, range_set_count)
      .into_iter()
      .enumerate()
  {
    let set_count = (floor_set_track_count + usize::from(remaining_track_count > index)) as i32;

    index_offset += LayoutUnit::from_raw_value(set_count.min(remainder) + set_count * quotient);
  }

  index_offset
}

/// Blink's `TrackOffset`.
fn track_offset(
  track_collection: &GridTrackCollection,
  range_index: usize,
  offset_in_range: usize,
  snap_to_end_of_track: bool,
) -> LayoutUnit {
  let range = &track_collection.ranges[range_index];
  let mut offset = if offset_in_range == range.track_count {
    track_collection.set_offset(range.begin_set_index + range.set_count)
  } else {
    track_collection.set_offset(range.begin_set_index)
      + track_offset_in_range(
        track_collection,
        range.begin_set_index,
        range.set_count,
        offset_in_range,
      )
  };

  if snap_to_end_of_track && (range.set_count > 0 || range_index > 0) {
    offset -= track_collection.gutter_size;
  }
  offset
}

/// Blink's `TrackStartOffset`.
fn track_start_offset(
  track_collection: &GridTrackCollection,
  range_index: usize,
  offset_in_range: usize,
) -> LayoutUnit {
  if track_collection.range_count() == 0 {
    return track_collection.set_offset(0);
  }

  let is_end_of_last_range = offset_in_range == track_collection.ranges[range_index].track_count
    && range_index == track_collection.range_count() - 1;

  track_offset(
    track_collection,
    range_index,
    offset_in_range,
    is_end_of_last_range,
  )
}

/// Blink's `TrackEndOffset`.
fn track_end_offset(
  track_collection: &GridTrackCollection,
  range_index: usize,
  offset_in_range: usize,
) -> LayoutUnit {
  if track_collection.range_count() == 0 {
    return track_collection.set_offset(0);
  }

  track_offset(
    track_collection,
    range_index,
    offset_in_range,
    offset_in_range != 0 || range_index != 0,
  )
}

/// Blink's `ComputeOutOfFlowItemContainingRect`: the grid area `item` resolves its insets against,
/// within `padding_box_rect`.
pub(super) fn compute_out_of_flow_item_containing_rect(
  placement_data: &GridPlacementData,
  layout_data: &GridLayoutData,
  padding_box_rect: LogicalRect,
  item: &mut GridItemData,
  style: &crate::layout::layout_style::LayoutStyle,
) -> LogicalRect {
  item.compute_out_of_flow_item_placement(&layout_data.columns, placement_data, style);
  item.compute_out_of_flow_item_placement(&layout_data.rows, placement_data, style);

  let mut rect = padding_box_rect;
  let edges = |placement: GridItemIndices,
               offsets: GridItemIndices,
               track_collection: &GridTrackCollection| {
    (
      placement
        .begin
        .zip(offsets.begin)
        .map(|(range, offset)| track_start_offset(track_collection, range, offset)),
      placement
        .end
        .zip(offsets.end)
        .map(|(range, offset)| track_end_offset(track_collection, range, offset)),
    )
  };
  let (inline_start, inline_end) = edges(
    item.column_placement.range_index,
    item.column_placement.offset_in_range,
    &layout_data.columns,
  );
  let (block_start, block_end) = edges(
    item.row_placement.range_index,
    item.row_placement.offset_in_range,
    &layout_data.rows,
  );

  // Blink's `ShiftInlineStartEdgeTo` and the rest.
  if let Some(edge) = inline_start {
    rect.size.inline_size =
      (rect.offset.inline_offset + rect.size.inline_size - edge).clamp_negative_to_zero();
    rect.offset.inline_offset = edge;
  }
  if let Some(edge) = inline_end {
    rect.size.inline_size = (edge - rect.offset.inline_offset).clamp_negative_to_zero();
  }
  if let Some(edge) = block_start {
    rect.size.block_size =
      (rect.offset.block_offset + rect.size.block_size - edge).clamp_negative_to_zero();
    rect.offset.block_offset = edge;
  }
  if let Some(edge) = block_end {
    rect.size.block_size = (edge - rect.offset.block_offset).clamp_negative_to_zero();
  }
  rect
}

/// Blink's `AlignmentOffsetForOutOfFlow`.
pub(super) fn alignment_offset_for_out_of_flow(
  inline_axis_edge: AxisEdge,
  block_axis_edge: AxisEdge,
  container_size: LogicalSize,
  static_position: &mut LogicalStaticPosition,
) {
  match inline_axis_edge {
    AxisEdge::Start | AxisEdge::FirstBaseline => static_position.inline_edge = InlineEdge::Start,
    AxisEdge::Center => {
      static_position.inline_edge = InlineEdge::Center;
      static_position.offset.inline_offset += container_size.inline_size / 2;
    }
    AxisEdge::End => {
      static_position.inline_edge = InlineEdge::End;
      static_position.offset.inline_offset += container_size.inline_size;
    }
  }

  match block_axis_edge {
    AxisEdge::Start | AxisEdge::FirstBaseline => static_position.block_edge = BlockEdge::Start,
    AxisEdge::Center => {
      static_position.block_edge = BlockEdge::Center;
      static_position.offset.block_offset += container_size.block_size / 2;
    }
    AxisEdge::End => {
      static_position.block_edge = BlockEdge::End;
      static_position.offset.block_offset += container_size.block_size;
    }
  }
}

/// A physical rectangle in a box `inline_size` wide as a logical one in `direction`.
pub(super) fn logical_rect(
  origin: Point<LayoutUnit>,
  size: Size<LayoutUnit>,
  direction: Direction,
  inline_size: LayoutUnit,
) -> LogicalRect {
  let inline_offset = match direction {
    Direction::Ltr => origin.x,
    Direction::Rtl => inline_size - origin.x - size.width,
  };

  LogicalRect::new(inline_offset, origin.y, size.width, size.height)
}
