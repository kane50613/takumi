//! The baselines grid items align to and the ones the grid gives its container.

use crate::{
  layout::{
    grid::{
      grid_data::GridLayoutData, grid_item::GridItemData, grid_style::GridTrackSizingDirection,
      grid_track_collection::GridTrackCollection,
    },
    layout_result::LayoutResult,
    logical_rect::LogicalBoxStrut,
  },
  layout_unit::LayoutUnit,
  style::Direction,
};

use GridTrackSizingDirection::{ForColumns, ForRows};

/// The first and last occupied grid positions supply fallback baselines. Only
/// their row sets can override those fallbacks with a shared baseline.
#[derive(Default)]
pub(super) struct GridBaselineAccumulator {
  first: Option<Edge>,
  last: Option<Edge>,
}

struct Edge {
  position: (usize, usize),
  row_set: usize,
  baseline: LayoutUnit,
}

impl GridBaselineAccumulator {
  pub(super) fn accumulate(
    &mut self,
    item: &GridItemData,
    result: &LayoutResult,
    offset: LayoutUnit,
  ) {
    let area = &item.resolved_position;
    let start = (area.rows.start_line(), area.columns.start_line());
    let end = (area.rows.end_line(), area.columns.end_line());
    let (first, past_last) = item.set_indices(ForRows);
    if self.first.as_ref().is_none_or(|edge| start < edge.position) {
      self.first = Some(Edge {
        position: start,
        row_set: first,
        baseline: offset + first_baseline_or_synthesize(item, result),
      });
    }
    if self.last.as_ref().is_none_or(|edge| end >= edge.position) {
      self.last = Some(Edge {
        position: end,
        row_set: past_last - 1,
        baseline: offset + block_baseline(item, result, result.last_baseline),
      });
    }
  }

  pub(super) fn accumulate_rows(&mut self, data: &GridLayoutData) {
    for edge in [&mut self.first, &mut self.last].into_iter().flatten() {
      if let Some(baseline) = data.major_baseline(ForRows, edge.row_set) {
        edge.baseline = data.rows.set_offset(edge.row_set) + baseline;
      }
    }
  }

  pub(super) fn first_baseline(&self) -> Option<LayoutUnit> {
    self.first.as_ref().map(|edge| edge.baseline)
  }

  pub(super) fn last_baseline(&self) -> Option<LayoutUnit> {
    self.last.as_ref().map(|edge| edge.baseline)
  }
}

fn block_baseline(
  item: &GridItemData,
  result: &LayoutResult,
  value: Option<LayoutUnit>,
) -> LayoutUnit {
  let height = result.size.block_size;
  let baseline = value.unwrap_or(height);
  if item.is_scroll_container {
    baseline.min(height).max(LayoutUnit::ZERO)
  } else {
    baseline
  }
}

pub(super) fn first_baseline_or_synthesize(
  item: &GridItemData,
  result: &LayoutResult,
) -> LayoutUnit {
  block_baseline(item, result, result.first_baseline)
}

pub(super) fn item_baseline(
  item: &GridItemData,
  axis: GridTrackSizingDirection,
  direction: Direction,
  result: &LayoutResult,
) -> LayoutUnit {
  match axis {
    ForRows => first_baseline_or_synthesize(item, result),
    ForColumns => synthesized_baseline(axis, direction, result.size.inline_size),
  }
}

pub(super) fn synthesized_baseline(
  axis: GridTrackSizingDirection,
  direction: Direction,
  size: LayoutUnit,
) -> LayoutUnit {
  if axis == ForColumns && direction == Direction::Ltr {
    LayoutUnit::ZERO
  } else {
    size
  }
}

// Horizontal items sharing their first baseline always align to the start set.
// A reversed subgrid maps inherited baselines when it takes its parent's tracks.
pub(super) fn track_baseline(
  item: &GridItemData,
  data: &GridLayoutData,
  axis: GridTrackSizingDirection,
) -> Option<LayoutUnit> {
  data.major_baseline(axis, item.set_indices(axis).0)
}

pub(super) fn set_track_baseline(
  item: &GridItemData,
  axis: GridTrackSizingDirection,
  baseline: LayoutUnit,
  data: &mut GridLayoutData,
) {
  data.set_major_baseline(axis, item.set_indices(axis).0, baseline);
}

pub(super) fn extra_margin_for_baseline(
  margins: LogicalBoxStrut,
  item: &GridItemData,
  tracks: &GridTrackCollection,
) -> LayoutUnit {
  let start = match tracks.direction {
    ForColumns => margins.inline_start,
    ForRows => margins.block_start,
  };
  start + tracks.start_extra_margin(item.set_indices(tracks.direction).0)
}
