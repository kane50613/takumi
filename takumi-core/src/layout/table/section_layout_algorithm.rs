//! Blink's [`TableSectionLayoutAlgorithm`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/table/table_section_layout_algorithm.cc),
//! under the notice in LICENSE-CHROMIUM.

use std::rc::Rc;

#[cfg(feature = "fragmentation")]
use crate::{
  geometry::NodeId, layout::fragmentation_utils::join_fragmentainer_break_values,
  style::BreakBetween,
};
use crate::{
  geometry::Point,
  layout::{
    frame::LayoutFrame,
    layout_result::LayoutResult,
    logical_rect::{LogicalBoxStrut, LogicalSize},
    table::constraint_space_data::{TableConstraintSpaceData, TablePart},
  },
  layout_unit::LayoutUnit,
};

/// Stacks the rows of the section `section_index` at the block sizes their table gave them.
pub(super) fn lay_out_section(
  mut frame: LayoutFrame<'_, '_>,
  data: &Rc<TableConstraintSpaceData>,
  section_index: usize,
) -> LayoutResult {
  let section = &data.structure.sections[section_index];
  let section_rows = &data.rows.sections[section_index];
  let rows = &data.rows.rows[section_rows.start_row..][..section_rows.row_count];

  // A first row whose baseline a percentage block size moves finds it only by laying its cells out,
  // so the measure lays the rows out too, as Blink's always does.
  if !frame.places_children() && rows.first().is_none_or(|row| row.baseline.is_some()) {
    return measure_section(&frame, data, section_index);
  }

  frame.begin(LogicalBoxStrut::default(), data.inline_size);

  let mut offset = LayoutUnit::ZERO;
  let mut intrinsic_block_size = LayoutUnit::ZERO;
  let mut has_seen_row = false;
  let mut first_baseline = None;
  let mut row_offsets = None;
  let mut entries = frame.entries(&section.rows, |row| row.node);
  let mut breaks_early = false;

  for (index, token) in entries.by_ref() {
    let node = section.rows[index].node;
    let is_collapsed = rows[index].is_collapsed;

    if frame.breaks_early_before(node) {
      breaks_early = true;
      break;
    }
    if has_seen_row && !is_collapsed {
      offset += data.spacing.1;
    }

    let mut space = data.space(
      frame.space,
      TablePart::Row {
        section: section_index,
        row: index,
      },
    );

    space.is_hidden_due_to_layout |= is_collapsed;
    frame.set_up_child_space(node, offset, &mut space);

    let result = frame.lay_out_child(node, &space, &token);

    match frame.break_before_child_if_needed(node, &result, offset, has_seen_row) {
      Ok(true) => break,
      Ok(false) => {}
      Err(status) => return frame.failed(status),
    }
    if first_baseline.is_none() {
      first_baseline = result.first_baseline.map(|baseline| offset + baseline);
    }

    let block_size = result.size.block_size;

    frame.place(node, &token, Point::new(LayoutUnit::ZERO, offset), result);
    offset += block_size;
    intrinsic_block_size = offset;
    has_seen_row |= !is_collapsed;
    if data.structure.borders.is_collapsed && !LayoutFrame::is_child_at_block_end(&token) {
      row_offsets
        .get_or_insert_with(|| (section_rows.start_row + index, vec![LayoutUnit::ZERO]))
        .1
        .push(offset);
    }
    if frame.has_inflow_child_break_inside() {
      break;
    }
  }
  if !breaks_early && entries.next().is_none() {
    frame.see_all_children();
  }

  let block_size = if rows.is_empty() {
    section_rows.block_size
  } else {
    offset + frame.previously_consumed_block_size()
  };
  let block_size = match frame.finish_fragmentation(block_size, intrinsic_block_size) {
    Ok((block_size, _)) => block_size,
    Err(status) => return frame.failed(status),
  };
  let mut result = LayoutResult::new(LogicalSize::new(data.inline_size, block_size));

  result.first_baseline = first_baseline;
  result.table_section_row_offsets = row_offsets;
  frame.finish(result)
}

/// The section's block size and baseline from the rows its table measured, as a measure that places
/// nothing reads them.
fn measure_section(
  #[cfg_attr(not(feature = "fragmentation"), allow(unused_variables))] frame: &LayoutFrame<'_, '_>,
  data: &TableConstraintSpaceData,
  section_index: usize,
) -> LayoutResult {
  let section_rows = &data.rows.sections[section_index];
  let extents = data.row_extents(section_index);
  let block_size = extents
    .last()
    .map_or(section_rows.block_size, |&(_, end)| end);
  let mut result = LayoutResult::new(LogicalSize::new(data.inline_size, block_size));

  result.first_baseline = extents.first().map(|&(start, _)| {
    start
      + data.rows.rows[section_rows.start_row]
        .baseline
        .unwrap_or(LayoutUnit::ZERO)
  });

  // The break values a layout of the rows propagates outside block fragmentation, where a cell
  // propagates none from its content: the first row's break-before and the last row's break-after,
  // each joined with its cells'.
  #[cfg(feature = "fragmentation")]
  if frame.space.should_propagate_child_break_values()
    && !frame.space.has_block_fragmentation()
    && !frame.style.applies_layout_containment()
    && let rows = &data.structure.sections[section_index].rows
    && let (Some(first), Some(last)) = (rows.first(), rows.last())
  {
    let breaks = |node: NodeId| &frame.tree.layout_style(node).breaks;

    result.break_info.initial_break_before = Some(join_fragmentainer_break_values(
      first.cells.iter().fold(BreakBetween::Auto, |joined, cell| {
        join_fragmentainer_break_values(joined, breaks(cell.node).break_before)
      }),
      breaks(first.node).break_before,
    ));
    result.break_info.final_break_after = Some(join_fragmentainer_break_values(
      last.cells.iter().fold(BreakBetween::Auto, |joined, cell| {
        join_fragmentainer_break_values(joined, breaks(cell.node).break_after)
      }),
      breaks(last.node).break_after,
    ));
  }
  result
}
