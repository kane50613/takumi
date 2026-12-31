//! The rows of a table section on one page and the cells placed in each row.
//! Based on Blink's table section and row layout algorithms
//! under the notice in LICENSE-CHROMIUM.

use std::rc::Rc;

use crate::{
  geometry::{ComputedLayout, Point, Rect, Size},
  layout::{
    alignment::Alignment,
    constraint_space::{CacheSlot, ConstraintSpace},
    frame::LayoutFrame,
    inline::{FragmentItems, inline_layout_algorithm::PlacedLine},
    layout_result::{CellLine, CellPlacement, FragmentContent, LayoutResult, PlacedChild},
    logical_rect::{LogicalBoxStrut, LogicalSize},
    relative_utils::compute_relative_offset,
    table::{
      columns::ColumnLocation,
      grid::{Grid, TablePart},
      rows::{CellMeasure, Content, RowBaselineTabulator},
      structure::{CellPart, RowPart},
    },
    tree::LayoutTree,
  },
  layout_unit::LayoutUnit,
  style::EmptyCells,
};
#[cfg(feature = "fragmentation")]
use crate::{
  layout::{
    break_token_algorithm_data::BreakTokenAlgorithmData, layout_style::BreakStyle, tree::BoxId,
  },
  style::BreakBetween,
};

/// One section's collapsed-border row edges on this page, always covering at least one row.
pub(crate) struct Slice {
  start_row: usize,
  edges: Vec<LayoutUnit>,
}

impl Slice {
  fn push_edge(slot: &mut Option<Self>, row: usize, end: LayoutUnit) {
    slot
      .get_or_insert_with(|| Self {
        start_row: row,
        edges: vec![LayoutUnit::ZERO],
      })
      .edges
      .push(end);
  }

  pub(crate) fn start_row(&self) -> usize {
    self.start_row
  }

  pub(crate) fn edges(&self) -> &[LayoutUnit] {
    &self.edges
  }
}

#[derive(Default)]
struct RowStack {
  end: LayoutUnit,
  has_row: bool,
}

impl RowStack {
  fn start(&self, collapsed: bool, gap: LayoutUnit) -> LayoutUnit {
    if self.has_row && !collapsed {
      self.end + gap
    } else {
      self.end
    }
  }

  fn push(&mut self, collapsed: bool, end: LayoutUnit) {
    self.has_row |= !collapsed;
    self.end = end;
  }
}

/// Stacks the rows of the section `section_index` at the block sizes their table gave them.
#[inline(never)]
pub(super) fn lay_out_section(
  mut frame: LayoutFrame<'_, '_>,
  data: &Rc<Grid>,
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

  let mut stack = RowStack::default();
  let mut slice = None;
  let mut first_baseline = None;
  let mut fragment_end = LayoutUnit::ZERO;
  let mut entries = frame.entries(&section.rows, |row| row.node);
  let mut breaks_early = false;

  for (index, token) in entries.by_ref() {
    let node = section.rows[index].node;
    let is_collapsed = rows[index].is_collapsed;

    if frame.breaks_early_before(node) {
      breaks_early = true;
      break;
    }
    let offset = stack.start(is_collapsed, data.spacing.1);

    let mut space = data.space(
      frame.space,
      TablePart::Row {
        section: section_index,
        row: index,
      },
    );

    space.is_hidden_due_to_layout |= is_collapsed;
    frame.set_up_child_space(node, offset, &mut space);

    let result = frame.lay_out_child(node, &space, token);

    match frame.break_before_child_if_needed(node, &result, offset, stack.has_row) {
      Ok(true) => {
        fragment_end = offset;
        break;
      }
      Ok(false) => {}
      Err(status) => return frame.failed(status),
    }
    if first_baseline.is_none() {
      first_baseline = result.first_baseline.map(|baseline| offset + baseline);
    }

    let block_size = result.size.block_size;

    let relative_offset = compute_relative_offset(
      frame.tree.layout_box(node),
      frame.space.direction,
      Some(data.inline_size.to_float()),
      frame
        .style
        .size
        .height
        .resolve(frame.space.percentage_resolution_block_size)
        .map(LayoutUnit::to_float),
    )
    .map(LayoutUnit::from_float);
    frame.place_moved(
      node,
      token,
      Point::new(LayoutUnit::ZERO, offset),
      relative_offset,
      result,
    );
    stack.push(is_collapsed, offset + block_size);
    fragment_end = stack.end;
    if data.structure.borders.is_collapsed && !LayoutFrame::is_child_at_block_end(token) {
      Slice::push_edge(&mut slice, section_rows.start_row + index, stack.end);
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
    fragment_end + frame.previously_consumed_block_size()
  };
  let block_size = match frame.finish_fragmentation(block_size, stack.end) {
    Ok((block_size, _)) => block_size,
    Err(status) => return frame.failed(status),
  };
  let mut result = LayoutResult::new(LogicalSize::new(data.inline_size, block_size));

  result.first_baseline = first_baseline;
  result.content = slice.map(|slice| FragmentContent::Section(Rc::new(slice)));
  frame.finish(result)
}

/// The section's block size and baseline from the rows its table measured, as a measure that places
/// nothing reads them.
fn measure_section(
  #[cfg_attr(not(feature = "fragmentation"), allow(unused_variables))] frame: &LayoutFrame<'_, '_>,
  data: &Grid,
  section_index: usize,
) -> LayoutResult {
  let section_rows = &data.rows.sections[section_index];
  let rows = &data.rows.rows[section_rows.start_row..][..section_rows.row_count];
  let mut stack = RowStack::default();
  for row in rows {
    stack.push(
      row.is_collapsed,
      stack.start(row.is_collapsed, data.spacing.1) + row.block_size,
    );
  }
  let block_size = if rows.is_empty() {
    section_rows.block_size
  } else {
    stack.end
  };
  let mut result = LayoutResult::new(LogicalSize::new(data.inline_size, block_size));
  result.first_baseline = rows.first().and_then(|row| row.baseline);

  // The break values a layout of the rows propagates outside block fragmentation, where a cell
  // propagates none from its content: the first row's break-before and the last row's break-after,
  // each joined with its cells'.
  #[cfg(feature = "fragmentation")]
  if frame.space.should_propagate_child_break_values
    && !frame.space.has_block_fragmentation()
    && !frame.style.applies_layout_containment()
    && let rows = &data.structure.sections[section_index].rows
    && let (Some(first), Some(last)) = (rows.first(), rows.last())
  {
    let breaks = |node: BoxId| &frame.tree.layout_style(node).breaks;

    let join = |row: &RowPart, value: fn(&BreakStyle) -> BreakBetween| {
      let cells = row.cells.iter().map(|cell| value(breaks(cell.node)));

      cells
        .fold(BreakBetween::Auto, BreakBetween::join)
        .join(value(breaks(row.node)))
    };

    result.break_info.initial_break_before = Some(join(first, |breaks| breaks.break_before));
    result.break_info.final_break_after = join(last, |breaks| breaks.break_after);
  }
  result
}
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
  cells: Vec<CellPlacement>,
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
#[inline(never)]
pub(super) fn lay_out_row(
  mut frame: LayoutFrame<'_, '_>,
  data: &Rc<Grid>,
  section: usize,
  row: usize,
) -> LayoutResult {
  let row_in_section = row;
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

  #[cfg(feature = "fragmentation")]
  let unbroken = LayoutResult::new(LogicalSize::new(LayoutUnit::ZERO, block_size));
  let cell_height = block_size;
  #[cfg(feature = "fragmentation")]
  let (mut before, mut after) = (BreakBetween::Auto, BreakBetween::Auto);
  for cell in &placed.cells {
    if let CellPlacement::Boxes(child) = cell {
      frame.take_in_out_of_flow(child);
    }
    #[cfg(feature = "fragmentation")]
    {
      let (node, result) = match cell {
        CellPlacement::Line(line) => (line.node, &unbroken),
        CellPlacement::Boxes(child) => (child.node, child.result.as_ref()),
      };
      let style = frame.tree.layout_style(node);
      frame.builder.add_result(style, result, LayoutUnit::ZERO);
      if frame.space.should_propagate_child_break_values {
        let (start, end) = result.break_info.joined_break_values(style);
        before = before.join(start);
        after = after.join(end);
      }
    }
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
      frame.builder.token.algorithm_data = Some(BreakTokenAlgorithmData::TableRow {
        previous_consumed_row_block_size: consumed + block_size,
      });
    }
    // Side by side, the cells join their break values instead of following one another.
    if frame.space.should_propagate_child_break_values {
      frame.builder.info.initial_break_before = Some(before);
      frame.builder.info.final_break_after = after;
    }
  }
  let mut result = LayoutResult::new(LogicalSize::new(data.inline_size, block_size));
  if frame.places_children() && !placed.cells.is_empty() {
    result.content = Some(FragmentContent::Row(Rc::new(RowSlice {
      grid: Rc::clone(data),
      section,
      row: row_in_section,
      height: cell_height,
      cells: placed.cells,
    })));
  }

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
  data: &Grid,
  (part, row_index): (&RowPart, usize),
  row_block_size: LayoutUnit,
  row_baseline: Option<LayoutUnit>,
) -> PlacedCells {
  let rows = &data.rows;
  let row = &rows.rows[row_index];
  let row_block_basis = frame
    .style
    .size
    .height
    .resolve(frame.space.percentage_resolution_block_size);
  let mut placed = PlacedCells::default();

  let whole = !frame.is_resuming();
  #[cfg(feature = "fragmentation")]
  let whole = whole
    && frame.input.early_break.is_none()
    && frame
      .builder
      .fragmentation_for_child(LayoutUnit::ZERO)
      .is_none_or(|page| {
        page.fragmentainer_offset + row_block_size <= page.fragmentainer_block_size
      });
  placed.cells.reserve_exact(part.cells.len());
  for (index, token) in frame.entries(&part.cells, |cell| cell.node) {
    let cell = &part.cells[index];
    let constraint = &rows.cells[row.start_cell_index + index];
    let (rowspan_block_size, is_initial_block_size_indefinite) = rows.cell_block_size(
      constraint,
      row_index,
      data.spacing.1,
      data.is_table_block_size_specified,
    );
    let has_rowspan = constraint.effective_rowspan > 1;
    let block_size = if has_rowspan {
      rowspan_block_size
    } else {
      // What the row gives it, less what its earlier fragments took past the row's.
      LayoutFrame::consumed_by_child(token).map_or(row_block_size, |consumed| {
        row_block_size - (frame.previously_consumed_block_size() - consumed)
      })
    };
    // Blink's `MinBlockSizeShouldEncompassIntrinsicSize`.
    let encompasses_intrinsic_size =
      frame.is_breakable(cell.node) && (!has_rowspan || rowspan_block_size == row.block_size);
    let (x, inline_size) = data.cell_inline(cell);
    let render_node = frame.tree.layout_box(cell.node);
    let has_content = render_node.has_table_cell_content();

    let hidden = row.is_collapsed
      || is_hidden_due_to_layout(&data.column_locations, cell.column, cell.colspan)
      || (!data.structure.borders.is_collapsed
        && render_node.context.style.inherited_data.empty_cells == EmptyCells::Hide
        && !has_content);
    let padding = frame
      .tree
      .layout_style(cell.node)
      .resolved_padding(Some(data.inline_size));
    let line = match constraint.content {
      Content::Line
        if !has_rowspan
          && cell.colspan == 1
          && whole
          && !hidden
          && LayoutFrame::consumed_by_child(token).is_none() =>
      {
        place_line(
          frame,
          cell,
          LogicalSize::new(inline_size, block_size),
          row_baseline,
          padding,
        )
      }
      _ => None,
    };
    let relative_offset = compute_relative_offset(
      render_node,
      frame.space.direction,
      Some(data.inline_size.to_float()),
      row_block_basis.map(LayoutUnit::to_float),
    )
    .map(LayoutUnit::from_float);
    let location = Point::new(x, LayoutUnit::ZERO) + relative_offset;
    let (placement, measure) = if let Some((items, measure)) = line {
      (
        CellPlacement::Line(CellLine {
          node: cell.node,
          index,
          items,
          relative_offset,
        }),
        measure,
      )
    } else {
      let mut space = ConstraintSpace::for_table_cell(
        frame.tree.layout_style(cell.node),
        data.is_table_block_size_specified,
        inline_size,
        Some(block_size),
        is_initial_block_size_indefinite,
        data.inline_size,
        frame.space.cache_slot,
      );
      space.is_hidden_due_to_layout = hidden;
      space.table_cell_alignment_baseline = row_baseline;
      frame.set_up_child_space(cell.node, LayoutUnit::ZERO, &mut space);
      if encompasses_intrinsic_size {
        space.encompass_intrinsic_block_size();
      }

      let result = frame.lay_out_child(cell.node, &space, token);
      #[cfg(feature = "fragmentation")]
      if !has_rowspan {
        placed.has_inflow_break_inside |= result
          .break_info
          .break_token
          .as_deref()
          .is_some_and(|token| !token.is_at_block_end);
      }
      let measure = CellMeasure {
        block_size: result.size.block_size,
        first_baseline: result.first_baseline,
      };
      (
        CellPlacement::Boxes(PlacedChild {
          node: cell.node,
          fragment_index: LayoutFrame::child_fragment_index(token),
          location,
          result,
        }),
        measure,
      )
    };
    placed.baselines.process_cell(
      measure,
      cell.borders.bottom + padding.bottom,
      Alignment::of_table_cell_content(&render_node.context.style).is_none(),
      has_content,
      has_rowspan,
      constraint.has_descendant_that_depends_on_percentage_block_size,
    );
    if encompasses_intrinsic_size {
      placed.max_cell_block_size = placed.max_cell_block_size.max(measure.block_size);
    }
    placed.cells.push(placement);
  }
  placed
}

fn place_line(
  frame: &mut LayoutFrame<'_, '_>,
  cell: &CellPart,
  size: LogicalSize,
  row_baseline: Option<LayoutUnit>,
  padding: Rect<LayoutUnit>,
) -> Option<(Option<Rc<FragmentItems>>, CellMeasure)> {
  let node = cell.node;
  let height = size.block_size;
  let (width, measure) = cell.line_measure(frame.tree, size.inline_size, padding)?;
  if measure.block_size > height {
    return None;
  }
  let tree = &mut *frame.tree;
  let block = tree.layout_box(node);
  let style = tree.layout_style(node);
  let data = tree.inline_node_data(node);
  let shift = Alignment::cell_content_offset(
    row_baseline,
    Alignment::of_table_cell_content(&block.context.style),
    height - measure.block_size,
    measure.first_baseline,
  );
  data.items.plain()?;
  let measured = data.line.get()?;
  let (line_width, line_offset) =
    measured.aligned_offset(block, data.base_direction, style.direction, width)?;
  let items = (frame.space.cache_slot == CacheSlot::Layout && block.has_own_inline_content())
    .then(|| {
      let layout = ComputedLayout::new(
        Point::default(),
        Size::new(size.inline_size.to_float(), height.to_float()),
        style.border,
        padding.map(LayoutUnit::to_float),
      );
      let line = PlacedLine::of_measured(&data, measured, (line_offset, shift, line_width));
      FragmentItems::of_single_line(&data, line, block, layout).map(Rc::new)
    })
    .flatten();
  Some((
    items,
    CellMeasure {
      block_size: height,
      first_baseline: measure.first_baseline.map(|baseline| baseline + shift),
    },
  ))
}

/// A whole line uses the columns and height of its row even when a header repeats.
pub(crate) struct RowSlice {
  grid: Rc<Grid>,
  section: usize,
  row: usize,
  height: LayoutUnit,
  pub(crate) cells: Vec<CellPlacement>,
}
impl RowSlice {
  pub(crate) fn layout(&self, tree: &LayoutTree<'_>, line: &CellLine) -> ComputedLayout {
    let cell = &self.grid.structure.sections[self.section].rows[self.row].cells[line.index];
    let (left, width) = self.grid.cell_inline(cell);
    let style = tree.layout_style(cell.node);
    ComputedLayout::new(
      Point::new(
        (left + line.relative_offset.x).to_float(),
        line.relative_offset.y.to_float(),
      ),
      Size::new(width.to_float(), self.height.to_float()),
      style.border,
      style
        .resolved_padding(Some(self.grid.inline_size))
        .map(LayoutUnit::to_float),
    )
  }
}
