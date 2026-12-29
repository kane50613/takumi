//! The baselines grid items align to and the ones the grid gives its container.

use crate::{
  layout::{
    grid::{
      grid_data::GridLayoutData,
      grid_item::{BaselineGroup, GridItemData},
      grid_style::GridTrackSizingDirection,
      grid_track_collection::GridTrackCollection,
    },
    layout_result::LayoutResult,
    logical_rect::LogicalBoxStrut,
  },
  layout_unit::LayoutUnit,
  style::Direction,
};

use GridTrackSizingDirection::{ForColumns, ForRows};

/// Blink's `BaselineCollectionPhase`: which items a baseline pass measures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BaselineCollectionPhase {
  BaselinesForTrackSizing,
  FinalBaselines,
  BaselinesForStandaloneAxes,
}

/// Blink's `GridBaselineAccumulator`.
#[derive(Default)]
pub(super) struct GridBaselineAccumulator {
  first_fallback_baseline: Option<(usize, usize, LayoutUnit)>,
  last_fallback_baseline: Option<(usize, usize, LayoutUnit)>,
  first_major_baseline: Option<(usize, LayoutUnit)>,
  last_major_baseline: Option<(usize, LayoutUnit)>,
  first_minor_baseline: Option<(usize, LayoutUnit)>,
  last_minor_baseline: Option<(usize, LayoutUnit)>,
  first_set_index: Option<usize>,
  last_set_index: Option<usize>,
}

impl GridBaselineAccumulator {
  /// Blink's `Accumulate` for an item at `block_offset` laid out as `result`. Every in-flow item
  /// has a definite area, so the fallbacks compare start and end lines.
  pub(super) fn accumulate(
    &mut self,
    item: &GridItemData,
    result: &LayoutResult,
    block_offset: LayoutUnit,
  ) {
    let area = &item.resolved_position;
    let (row_start, column_start) = (area.rows.start_line(), area.columns.start_line());
    let (row_end, column_end) = (area.rows.end_line(), area.columns.end_line());

    if self
      .first_fallback_baseline
      .is_none_or(|(row, column, _)| (row_start, column_start) < (row, column))
    {
      self.first_fallback_baseline = Some((
        row_start,
        column_start,
        block_offset + first_baseline_or_synthesize(item, result),
      ));
    }
    if self
      .last_fallback_baseline
      .is_none_or(|(row, column, _)| row_end > row || (row_end == row && column_end >= column))
    {
      self.last_fallback_baseline = Some((
        row_end,
        column_end,
        block_offset + last_baseline_or_synthesize(item, result),
      ));
    }

    let (begin, end) = item.set_indices(ForRows);

    if self.first_set_index.is_none_or(|index| begin < index) {
      self.first_set_index = Some(begin);
    }
    if self.last_set_index.is_none_or(|index| end - 1 > index) {
      self.last_set_index = Some(end - 1);
    }
  }

  /// Blink's `AccumulateRows`.
  pub(super) fn accumulate_rows(&mut self, layout_data: &GridLayoutData) {
    let rows = &layout_data.rows;

    for index in 0..rows.set_count() {
      let set_offset = rows.set_offset(index);

      if let Some(baseline) = layout_data.major_baseline(ForRows, index) {
        let baseline = set_offset + baseline;

        self.first_major_baseline.get_or_insert((index, baseline));
        self.last_major_baseline = Some((index, baseline));
      }
      if let Some(baseline) = layout_data.minor_baseline(ForRows, index) {
        let baseline = set_offset
          + rows
            .calculate_set_span_size(index, index + 1)
            .unwrap_or_default()
          - baseline;

        self.first_minor_baseline.get_or_insert((index, baseline));
        self.last_minor_baseline = Some((index, baseline));
      }
    }
  }

  pub(super) fn first_baseline(&self) -> Option<LayoutUnit> {
    [self.first_major_baseline, self.first_minor_baseline]
      .into_iter()
      .flatten()
      .find(|&(index, _)| Some(index) == self.first_set_index)
      .map(|(_, baseline)| baseline)
      .or(
        self
          .first_fallback_baseline
          .map(|(_, _, baseline)| baseline),
      )
  }

  pub(super) fn last_baseline(&self) -> Option<LayoutUnit> {
    [self.last_minor_baseline, self.last_major_baseline]
      .into_iter()
      .flatten()
      .find(|&(index, _)| Some(index) == self.last_set_index)
      .map(|(_, baseline)| baseline)
      .or(self.last_fallback_baseline.map(|(_, _, baseline)| baseline))
  }
}

/// A scroll container's baseline clamped to its border box, as Blink's `LogicalBoxFragment` gives
/// it.
fn clamped_baseline(
  item: &GridItemData,
  baseline: Option<LayoutUnit>,
  block_size: LayoutUnit,
) -> Option<LayoutUnit> {
  baseline.map(|baseline| {
    if item.style.is_scroll_container() {
      baseline.min(block_size).max(LayoutUnit::ZERO)
    } else {
      baseline
    }
  })
}

/// Blink's `FirstBaselineOrSynthesize` for an alphabetic baseline: the block-end edge when the
/// item has none.
pub(super) fn first_baseline_or_synthesize(
  item: &GridItemData,
  result: &LayoutResult,
) -> LayoutUnit {
  clamped_baseline(item, result.first_baseline, result.size.block_size)
    .unwrap_or(result.size.block_size)
}

fn last_baseline_or_synthesize(item: &GridItemData, result: &LayoutResult) -> LayoutUnit {
  clamped_baseline(item, result.last_baseline, result.size.block_size)
    .unwrap_or(result.size.block_size)
}

/// Blink's `GetLogicalBaseline` in `direction`'s baseline writing mode. A column baseline lies in
/// `vertical-lr` or `vertical-rl`, which a horizontal item has no baseline in.
pub(super) fn item_baseline(
  item: &GridItemData,
  direction: GridTrackSizingDirection,
  grid_direction: Direction,
  result: &LayoutResult,
) -> LayoutUnit {
  match direction {
    ForColumns => synthesized_baseline(direction, grid_direction, result.size.inline_size),
    ForRows => first_baseline_or_synthesize(item, result),
  }
}

/// Blink's `GetSynthesizedLogicalBaseline`.
pub(super) fn synthesized_baseline(
  direction: GridTrackSizingDirection,
  grid_direction: Direction,
  block_size: LayoutUnit,
) -> LayoutUnit {
  match (direction, grid_direction) {
    (ForColumns, Direction::Ltr) => LayoutUnit::ZERO,
    _ => block_size,
  }
}

/// The margin before an item's baseline in `direction`'s baseline writing mode.
fn baseline_margin(margins: LogicalBoxStrut, direction: GridTrackSizingDirection) -> LayoutUnit {
  match direction {
    ForColumns => margins.inline_start,
    ForRows => margins.block_start,
  }
}

/// Blink's `GetTrackBaseline`: the baseline of the set `item` starts in for its major group, or
/// ends in for its minor one.
pub(super) fn track_baseline(
  item: &GridItemData,
  layout_data: &GridLayoutData,
  direction: GridTrackSizingDirection,
) -> Option<LayoutUnit> {
  let (begin_set_index, end_set_index) = item.set_indices(direction);

  match item.baseline_group(direction) {
    BaselineGroup::Major => layout_data.major_baseline(direction, begin_set_index),
    BaselineGroup::Minor => layout_data.minor_baseline(direction, end_set_index - 1),
  }
}

/// Blink's `SetTrackBaseline`.
pub(super) fn set_track_baseline(
  item: &GridItemData,
  direction: GridTrackSizingDirection,
  baseline: LayoutUnit,
  layout_data: &mut GridLayoutData,
) {
  let (begin_set_index, end_set_index) = item.set_indices(direction);

  match item.baseline_group(direction) {
    BaselineGroup::Major => layout_data.set_major_baseline(direction, begin_set_index, baseline),
    BaselineGroup::Minor => layout_data.set_minor_baseline(direction, end_set_index - 1, baseline),
  }
}

/// Blink's `GetExtraMarginForBaseline`: what the subgrids `subgridded_item` lies in add before its
/// baseline, its own margin, from the edge of its baseline-sharing group.
pub(super) fn extra_margin_for_baseline(
  margins: LogicalBoxStrut,
  subgridded_item: &GridItemData,
  track_collection: &GridTrackCollection,
) -> LayoutUnit {
  let direction = track_collection.direction;
  let (begin_set_index, end_set_index) = subgridded_item.set_indices(direction);
  let subgrid_extra_margin = match subgridded_item.baseline_group(direction) {
    BaselineGroup::Major => track_collection.start_extra_margin(begin_set_index),
    BaselineGroup::Minor => track_collection.end_extra_margin(end_set_index),
  };

  subgrid_extra_margin + baseline_margin(margins, direction)
}
