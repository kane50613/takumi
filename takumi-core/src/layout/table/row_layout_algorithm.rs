//! Blink's [`TableRowLayoutAlgorithm`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/table/table_row_layout_algorithm.cc),
//! under the notice in LICENSE-CHROMIUM.

use crate::{
  geometry::Point,
  layout::{
    constraint_space::ConstraintSpace,
    content_alignment::BlockContentAlignment,
    frame::LayoutFrame,
    layout_result::{LayoutResult, PlacedChild},
    logical_rect::{LogicalBoxStrut, LogicalSize},
    table::{
      columns::{ColumnLocation, span_inline_size},
      constraint_space_data::TableConstraintSpaceData,
      rows::{CellMeasure, RowBaselineTabulator, cell_block_size},
      structure::RowPart,
    },
  },
  layout_unit::LayoutUnit,
  style::EmptyCells,
};
#[cfg(feature = "fragmentation")]
use crate::{
  layout::{
    break_token_algorithm_data::BreakTokenAlgorithmData,
    fragmentation_utils::{child_break_values, join_fragmentainer_break_values},
  },
  style::BreakBetween,
};

/// Whether a cell over `colspan` columns from `column` shows nothing, as every column it spans is
/// collapsed.
fn is_hidden_due_to_layout(locations: &[ColumnLocation], column: usize, colspan: usize) -> bool {
  let Some(last) = locations.len().checked_sub(1) else {
    return false;
  };

  (column.min(last)..=(column + colspan - 1).min(last)).all(|index| locations[index].is_collapsed)
}

/// What laying a row's cells out found.
#[derive(Default)]
struct PlacedCells {
  cells: Vec<PlacedChild>,
  /// The tallest cell that grows the row past the block size its table gave it.
  max_cell_block_size: LayoutUnit,
  /// The cells' baselines, which give the row's.
  baselines: RowBaselineTabulator,
  /// Whether a cell spanning only this row broke inside.
  #[cfg(feature = "fragmentation")]
  has_inflow_break_inside: bool,
}

/// Lays the cells of the row `row` of `section` out at the block size of the rows each spans, its
/// content aligned in it.
pub(super) fn lay_out_row(
  mut frame: LayoutFrame<'_, '_>,
  data: &TableConstraintSpaceData,
  section: usize,
  row: usize,
) -> LayoutResult {
  let row_index = data.rows.sections[section].start_row + row;
  let part = &data.structure.sections[section].rows[row];
  let row = &data.rows.rows[row_index];
  let is_fragmented = frame.space.has_block_fragmentation();

  frame.begin(LogicalBoxStrut::default(), data.inline_size);

  let mut place = |row_block_size, row_baseline| {
    place_cells(
      &mut frame,
      data,
      (part, row_index),
      row_block_size,
      row_baseline,
    )
  };
  // A baseline a percentage block size moves comes from the cells laid out at the row's size. Blink
  // aligns no baselines under block fragmentation, as the alignment baseline may end up on another
  // page.
  let row_baseline = (!is_fragmented).then(|| {
    row.baseline.unwrap_or_else(|| {
      place(row.block_size, None)
        .baselines
        .baseline(row.block_size)
    })
  });
  #[cfg_attr(not(feature = "fragmentation"), allow(unused_mut))]
  let mut placed = place(row.block_size, row_baseline);
  #[cfg_attr(not(feature = "fragmentation"), allow(unused_mut))]
  let mut block_size = row.block_size;

  #[cfg(feature = "fragmentation")]
  let consumed = match frame.resumed_data() {
    Some(&BreakTokenAlgorithmData::TableRow {
      previous_consumed_row_block_size,
    }) => previous_consumed_row_block_size,
    _ => LayoutUnit::ZERO,
  };

  #[cfg(feature = "fragmentation")]
  {
    block_size = block_size.max(placed.max_cell_block_size + consumed);
    // A cell that a break pushed down grows the row, and its other cells with it.
    if is_fragmented && block_size != row.block_size {
      placed = place_cells(&mut frame, data, (part, row_index), block_size, None);
    }
  }

  for cell in &placed.cells {
    frame.take_in(cell);
  }

  #[cfg(feature = "fragmentation")]
  {
    frame.see_all_children();
    frame.builder.is_known_to_fit_in_fragmentainer = !placed.has_inflow_break_inside;
    block_size = match frame.finish_fragmentation(block_size, placed.max_cell_block_size) {
      Ok((block_size, _)) => block_size,
      Err(status) => return frame.failed(status),
    };
    if frame.involved_in_block_fragmentation() {
      frame.builder.break_token_data = Some(BreakTokenAlgorithmData::TableRow {
        previous_consumed_row_block_size: consumed + block_size,
      });
    }
    // Side by side, the cells join their break values instead of following one another.
    if frame.space.should_propagate_child_break_values() {
      let (mut before, mut after) = (BreakBetween::Auto, BreakBetween::Auto);

      for cell in &placed.cells {
        let (cell_before, cell_after) =
          child_break_values(frame.tree.layout_style(cell.node), &cell.result);

        before = join_fragmentainer_break_values(before, cell_before);
        after = join_fragmentainer_break_values(after, cell_after);
      }
      frame.builder.initial_break_before = Some(before);
      frame.builder.previous_break_after = after;
    }
  }
  if frame.places_children() {
    frame.children = placed.cells;
  }

  let mut result = LayoutResult::new(LogicalSize::new(data.inline_size, block_size));

  // Blink's `SetBaselines` from the cells as this layout placed them.
  result.first_baseline = Some(placed.baselines.baseline(block_size));
  result.last_baseline = result.first_baseline;
  frame.finish(result)
}

/// Blink's `PlaceCells`: each cell of `part`, the row `row_index` of the table, laid out at the block
/// size of the rows it spans, the row `row_block_size` tall, a baseline-aligned one aligned to
/// `row_baseline`.
fn place_cells(
  frame: &mut LayoutFrame<'_, '_>,
  data: &TableConstraintSpaceData,
  (part, row_index): (&RowPart, usize),
  row_block_size: LayoutUnit,
  row_baseline: Option<LayoutUnit>,
) -> PlacedCells {
  let rows = &data.rows;
  let row = &rows.rows[row_index];
  let mut placed = PlacedCells::default();

  placed.cells.reserve_exact(part.cells.len());
  for (index, token) in frame.entries(&part.cells, |cell| cell.node) {
    let cell = &part.cells[index];
    let constraint = &rows.cells[row.start_cell_index + index];
    let (rowspan_block_size, is_initial_block_size_indefinite) = cell_block_size(
      constraint,
      &rows.rows,
      row_index,
      data.spacing.1,
      data.is_table_block_size_specified,
    );
    let has_rowspan = constraint.effective_rowspan > 1;
    let block_size = if has_rowspan {
      rowspan_block_size
    } else {
      // What the row gives it, less what its earlier fragments took past the row's.
      LayoutFrame::consumed_by_child(&token).map_or(row_block_size, |consumed| {
        row_block_size - (frame.previously_consumed_block_size() - consumed)
      })
    };
    // Blink's `MinBlockSizeShouldEncompassIntrinsicSize`.
    let encompasses_intrinsic_size =
      frame.is_breakable(cell.node) && (!has_rowspan || rowspan_block_size == row.block_size);
    let inline_size = span_inline_size(&data.column_locations, cell.column, cell.colspan);
    let mut space = ConstraintSpace::for_table_cell(
      frame.tree.layout_style(cell.node),
      data.is_table_block_size_specified,
      inline_size,
      Some(block_size),
      is_initial_block_size_indefinite,
      data.inline_size,
      frame.space.cache_slot,
    );
    let render_node = frame.tree.render_node(cell.node);
    let has_content = render_node.has_table_cell_content();

    space.is_hidden_due_to_layout = row.is_collapsed
      || is_hidden_due_to_layout(&data.column_locations, cell.column, cell.colspan)
      || (!data.structure.borders.is_collapsed
        && render_node.context.style.inherited_data.empty_cells == EmptyCells::Hide
        && !has_content);
    space.table_cell_alignment_baseline = row_baseline;
    frame.set_up_child_space(cell.node, LayoutUnit::ZERO, &mut space);
    if encompasses_intrinsic_size {
      space.encompass_intrinsic_block_size();
    }

    let result = frame.lay_out_child(cell.node, &space, &token);
    let padding = frame.tree.padding(cell.node, Some(data.inline_size));

    placed.baselines.process_cell(
      CellMeasure {
        block_size: result.size.block_size,
        first_baseline: result.first_baseline,
      },
      cell.borders.bottom + padding.bottom,
      BlockContentAlignment::for_table_cell(&render_node.context.style),
      has_content,
      has_rowspan,
      constraint.has_descendant_that_depends_on_percentage_block_size,
    );
    if encompasses_intrinsic_size {
      placed.max_cell_block_size = placed.max_cell_block_size.max(result.size.block_size);
    }
    #[cfg(feature = "fragmentation")]
    if !has_rowspan {
      placed.has_inflow_break_inside |= result
        .break_info
        .break_token
        .as_deref()
        .is_some_and(|token| !token.is_at_block_end);
    }

    let start = data
      .column_locations
      .get(cell.column)
      .map_or(LayoutUnit::ZERO, |location| location.offset)
      - data.spacing.0;
    let x = if data.rtl {
      data.inline_size - start - inline_size
    } else {
      start
    };

    placed.cells.push(PlacedChild {
      node: cell.node,
      fragment_index: LayoutFrame::child_fragment_index(&token),
      location: Point::new(x, LayoutUnit::ZERO),
      result,
    });
  }
  placed
}
