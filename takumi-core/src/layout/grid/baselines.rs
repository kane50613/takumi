//! The baselines grid items align to and the ones the grid gives its container.
//!
//! Follows Blink under the notice in LICENSE-CHROMIUM.

use super::{Axis, item::GridItem, subgrid::GridData};
use crate::{layout::layout_result::LayoutResult, layout_unit::LayoutUnit, style::Direction};

impl GridItem {
  /// `baseline` of the item laid out as `result`, its bottom edge when it has none.
  fn block_baseline(&self, result: &LayoutResult, baseline: Option<LayoutUnit>) -> LayoutUnit {
    let height = result.size.block_size;
    let baseline = baseline.unwrap_or(height);

    if self.is_scroll_container {
      baseline.min(height).max(LayoutUnit::ZERO)
    } else {
      baseline
    }
  }

  /// The baseline the item aligns in `axis` of a grid laid out in `direction`. One between columns
  /// is always synthesized.
  pub(super) fn baseline(
    &self,
    axis: Axis,
    direction: Direction,
    result: &LayoutResult,
  ) -> LayoutUnit {
    match axis {
      Axis::Rows => self.block_baseline(result, result.first_baseline),
      Axis::Columns => column_baseline(direction, result.size.inline_size),
    }
  }
}

/// The baseline of a box `inline_size` wide between columns.
pub(super) fn column_baseline(direction: Direction, inline_size: LayoutUnit) -> LayoutUnit {
  match direction {
    Direction::Ltr => LayoutUnit::ZERO,
    Direction::Rtl => inline_size,
  }
}

/// The baseline of the item at the first or last lines of the grid.
struct Outermost {
  lines: (i32, i32),
  row_set: usize,
  baseline: LayoutUnit,
}

/// Blink's `GridBaselineAccumulator`.
#[derive(Default)]
pub(super) struct GridBaselines {
  first: Option<Outermost>,
  last: Option<Outermost>,
}

impl GridBaselines {
  /// Counts in `item` laid out as `result` at `offset`.
  pub(super) fn add(&mut self, item: &GridItem, result: &LayoutResult, offset: LayoutUnit) {
    let (rows, columns) = (&item[Axis::Rows], &item[Axis::Columns]);
    let start = (rows.span.start, columns.span.start);
    let end = (rows.span.end, columns.span.end);

    if self.first.as_ref().is_none_or(|first| start < first.lines) {
      self.first = Some(Outermost {
        lines: start,
        row_set: rows.sets.0,
        baseline: offset + item.block_baseline(result, result.first_baseline),
      });
    }
    if self.last.as_ref().is_none_or(|last| end >= last.lines) {
      self.last = Some(Outermost {
        lines: end,
        row_set: rows.sets.1 - 1,
        baseline: offset + item.block_baseline(result, result.last_baseline),
      });
    }
  }

  /// The first and last baseline, that of an item's own row set where its items share one.
  pub(super) fn finish(self, data: &GridData) -> [Option<LayoutUnit>; 2] {
    let shared = |set: usize| {
      let baseline = data.rows.baselines.as_ref()?.get(set)?;

      Some(data.rows.tracks.set_offset(set) + baseline)
    };

    [self.first, self.last]
      .map(|item| item.map(|item| shared(item.row_set).unwrap_or(item.baseline)))
  }
}
