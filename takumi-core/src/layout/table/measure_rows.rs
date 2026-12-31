//! The block size of a table's rows, as Blink's
//! [`TableLayoutAlgorithm::ComputeRows`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/table/table_layout_algorithm.cc)
//! measures them, under the notice in LICENSE-CHROMIUM.

use std::rc::Rc;

use crate::{
  geometry::Rect,
  layout::{
    alignment::Alignment,
    constraint_space::{CacheSlot, ConstraintSpace},
    length_utils::{LengthResolver, borders},
    logical_rect::LogicalBoxStrut,
    table::{
      TableLayoutAlgorithm,
      columns::{ColumnLocation, TableLength, span_inline_size},
      parts::TableSectionKind,
      rows::{
        CellBlockConstraint, CellMeasure, Content, Row, RowBaselineTabulator, Rows, RowspanCell,
        Section, distribute_rowspan_cells_to_rows, distribute_table_block_size_to_sections,
      },
      structure::{CellPart, RowPart, SectionPart},
    },
    tree::LayoutTree,
  },
  layout_unit::LayoutUnit,
  sort_key::sort_by,
  style::{BoxSizing, Visibility},
};

impl TableLayoutAlgorithm<'_, '_> {
  /// Blink's `TableLayoutAlgorithm::ComputeRows`.
  pub(super) fn compute_rows(
    &mut self,
    grid_inline_size: LayoutUnit,
    column_locations: &[ColumnLocation],
    captions_block_size: LayoutUnit,
  ) -> (Rc<Rows>, LayoutUnit, LayoutUnit) {
    let (mut rows, total_min_block_size) = match self.resumed() {
      Some(resumed) => (Rc::clone(&resumed.rows), resumed.total_table_min_block_size),
      None => {
        let structure = self.structure;
        let mut rows = Rows::default();
        let mut total_min_block_size = LayoutUnit::ZERO;

        for section in &structure.sections {
          self.compute_section_rows(section, grid_inline_size, column_locations, &mut rows);
          total_min_block_size += rows
            .sections
            .last()
            .map_or(LayoutUnit::ZERO, |section| section.block_size);
        }
        (Rc::new(rows), total_min_block_size)
      }
    };

    let mut minimal_grid_block_size = LayoutUnit::ZERO;

    if let Some(table_block_size) = self.css_block_size(grid_inline_size, captions_block_size) {
      minimal_grid_block_size = table_block_size;
      // The block size counts the cloned decorations of every fragment so far, as Blink's
      // `ComputeRows` takes them off with the builder's `BorderPadding`.
      let border_padding = self.frame.border_padding_for_size(LogicalBoxStrut {
        block_start: self.border_padding.top,
        block_end: self.border_padding.bottom,
        ..LogicalBoxStrut::default()
      });
      let distributable = (table_block_size - border_padding.block_sum()).clamp_negative_to_zero();

      if distributable > total_min_block_size {
        let rows = Rows::make_mut(&mut rows);

        distribute_table_block_size_to_sections(
          self.spacing.1,
          distributable,
          &mut rows.sections,
          &mut rows.rows,
        );
      }
    }

    let row_count = rows.rows.len();

    if rows.has_collapsed_rows {
      let rows = Rows::make_mut(&mut rows);

      for row in rows.rows.iter_mut().filter(|row| row.is_collapsed) {
        // Collapsed rows take no block size and shrink the table's minimum.
        if minimal_grid_block_size != LayoutUnit::ZERO {
          minimal_grid_block_size -= row.block_size;
          if row_count > 1 {
            minimal_grid_block_size -= self.spacing.1;
          }
        }
        row.block_size = LayoutUnit::ZERO;
      }
    }

    (rows, minimal_grid_block_size, total_min_block_size)
  }

  /// The table's block size to share among its sections, Blink's `css_table_block_size`: none
  /// when it has none, or a flex container asks for its intrinsic block size.
  fn css_block_size(
    &self,
    grid_inline_size: LayoutUnit,
    captions_block_size: LayoutUnit,
  ) -> Option<LayoutUnit> {
    let space = self.frame.space;

    if space.is_initial_block_size_indefinite && !space.is_fixed_block_size {
      return None;
    }

    let style = &self.frame.style;
    let mut resolver = LengthResolver::new(space, style);

    resolver.border_padding = self.frame.border_padding_for_size(resolver.border_padding);

    let min_length = &style.min_size.height;
    // A definite intrinsic block size makes a resolvable `min-height` resolve.
    let intrinsic_block_size = (!min_length.is_auto()
      && resolver
        .resolve_main_block_length(min_length, &mut |_| None)
        .is_some())
    .then(|| resolver.border_padding.block_sum());

    resolver.available_block_size = space
      .available_block_size
      .map(|block_size| (block_size - captions_block_size).clamp_negative_to_zero());
    resolver.block_size_for_fragment(intrinsic_block_size, Some(grid_inline_size))
  }

  /// Blink's `ComputeSectionMinimumRowBlockSizes`.
  fn compute_section_rows(
    &mut self,
    section: &SectionPart,
    grid_inline_size: LayoutUnit,
    column_locations: &[ColumnLocation],
    rows: &mut Rows,
  ) {
    let section_node = self.frame.tree.layout_box(section.node);
    let section_style = &section_node.context.style;
    let is_section_collapsed = section_style.inherited_data.visibility == Visibility::Collapse;
    let start_row = rows.rows.len();
    let row_count = section.rows.len();
    let mut rowspan_cells = Vec::new();
    let mut total_row_percent = 0.0_f32;

    for (index, row) in section.rows.iter().enumerate() {
      let mut row_constraint = self.compute_minimum_row_block_size(
        row,
        start_row + index,
        row_count - index,
        grid_inline_size,
        column_locations,
        is_section_collapsed,
        rows,
        &mut rowspan_cells,
      );

      if let Some(percent) = row_constraint.percent.as_mut() {
        *percent = (100.0 - total_row_percent).min(*percent);
        total_row_percent += *percent;
      }
      rows.has_collapsed_rows |= row_constraint.is_collapsed;
      rows.rows.push(row_constraint);
    }

    sort_by(&mut rowspan_cells, RowspanCell::distribution_order);
    distribute_rowspan_cells_to_rows(&rowspan_cells, self.spacing.1, &mut rows.rows);

    let mut section_block_size = rows.rows[start_row..]
      .iter()
      .fold(LayoutUnit::ZERO, |total, row| total + row.block_size);
    section_block_size += self.spacing.1 * row_count.saturating_sub(1) as i32;

    let zoom = section_node.context.zoom();
    let section_length = TableLength::of(section_style.box_data.height.as_length(), zoom);
    let mut measured = Section {
      start_row,
      row_count,
      block_size: section_block_size,
      percent: section_length.percent(),
      is_constrained: !matches!(section_length, TableLength::Other),
      is_tbody: section.kind == TableSectionKind::Body,
    };

    if let Some(fixed) = section_length.fixed()
      && fixed > section_block_size
    {
      measured.block_size = fixed;
      measured.distribute_to_rows(self.spacing.1, &mut rows.rows);
    }
    rows.sections.push(measured);
  }

  /// Blink's `ComputeMinimumRowBlockSize`: measures each cell of `row` at the width of its
  /// columns.
  #[allow(clippy::too_many_arguments)]
  fn compute_minimum_row_block_size(
    &mut self,
    row: &RowPart,
    row_index: usize,
    rows_left_in_section: usize,
    grid_inline_size: LayoutUnit,
    column_locations: &[ColumnLocation],
    is_section_collapsed: bool,
    rows: &mut Rows,
    rowspan_cells: &mut Vec<RowspanCell>,
  ) -> Row {
    let start_cell_index = rows.cells.len();
    let mut max_cell_block_size = LayoutUnit::ZERO;
    let mut row_percent: Option<f32> = None;
    let mut is_constrained = false;
    let mut has_rowspan_start = false;
    let mut tabulator = RowBaselineTabulator::default();

    for cell in &row.cells {
      let effective_rowspan = cell.rowspan.min(rows_left_in_section).max(1);
      let has_effective_rowspan = effective_rowspan > 1;
      let render_node = self.frame.tree.layout_box(cell.node);
      let style = &render_node.context.style;
      let zoom = render_node.context.zoom();
      let aligns_baseline = Alignment::of_table_cell_content(style).is_none();
      let inline_size = span_inline_size(column_locations, cell.column, cell.colspan);
      let padding = self
        .frame
        .tree
        .layout_style(cell.node)
        .resolved_padding(Some(grid_inline_size));
      let (content, measure) = self.measure_cell(cell, inline_size, grid_inline_size, padding);
      let height = TableLength::of(style.box_data.height.as_length(), zoom);

      let border_padding = cell.borders.top + cell.borders.bottom + padding.top + padding.bottom;
      let constraint = CellBlockConstraint {
        content,
        min_block_size: measure.block_size,
        effective_rowspan,
        is_constrained: height.fixed().is_some(),
        has_descendant_that_depends_on_percentage_block_size: render_node
          .has_descendant_that_depends_on_percentage_block_size(),
      };

      is_constrained |= constraint.is_constrained && !has_effective_rowspan;
      tabulator.process_cell(
        measure,
        cell.borders.bottom + padding.bottom,
        aligns_baseline,
        render_node.has_table_cell_content(),
        has_effective_rowspan,
        constraint.has_descendant_that_depends_on_percentage_block_size,
      );
      rows.cells.push(constraint);

      // https://quirks.spec.whatwg.org/#the-table-cell-height-box-zoom-quirk does not apply,
      // as takumi renders in no-quirks mode.
      let css_block_size = height.fixed().map(|size| {
        if style.box_data.box_sizing == BoxSizing::BorderBox {
          size.max(border_padding)
        } else {
          size + border_padding
        }
      });
      let css_percent = height.percent();

      if has_effective_rowspan {
        has_rowspan_start = true;
        let mut min_block_size = measure.block_size;

        if let Some(size) = css_block_size {
          min_block_size = min_block_size.max(size);
        }
        rowspan_cells.push(RowspanCell {
          start_row: row_index,
          effective_rowspan,
          min_block_size,
        });
      } else {
        if css_block_size.is_some() || css_percent.is_some() {
          is_constrained = true;
        }
        if let Some(percent) = css_percent {
          row_percent = Some(row_percent.unwrap_or(0.0).max(percent));
        }
        max_cell_block_size = max_cell_block_size
          .max(measure.block_size)
          .max(css_block_size.unwrap_or(LayoutUnit::ZERO));
      }
    }

    let row_node = self.frame.tree.layout_box(row.node);
    let row_height = TableLength::of(
      row_node.context.style.box_data.height.as_length(),
      row_node.context.zoom(),
    );

    match row_height {
      TableLength::Percent(percent) => {
        is_constrained = true;
        row_percent = Some(row_percent.unwrap_or(0.0).max(percent));
      }
      TableLength::Fixed(size) => {
        is_constrained = true;
        max_cell_block_size = max_cell_block_size.max(size);
      }
      TableLength::Other => {}
    }

    let block_size = tabulator.row_block_size(max_cell_block_size);

    Row {
      block_size,
      start_cell_index,
      // A baseline a percentage block size may move is found again as the row lays out.
      baseline: (!tabulator.baseline_depends_on_percentage_block_descendant())
        .then(|| tabulator.baseline(block_size)),
      percent: row_percent,
      is_constrained,
      has_rowspan_start,
      is_collapsed: is_section_collapsed
        || row_node.context.style.inherited_data.visibility == Visibility::Collapse,
    }
  }

  /// Measures a cell at `inline_size` with an indefinite block size.
  fn measure_cell(
    &mut self,
    cell: &CellPart,
    inline_size: LayoutUnit,
    percentage_inline_size: LayoutUnit,
    padding: Rect<LayoutUnit>,
  ) -> (Content, CellMeasure) {
    if let Some((_, measure)) = cell.line_measure(self.frame.tree, inline_size, padding) {
      return (Content::Line, measure);
    }
    let space = ConstraintSpace::for_table_cell(
      self.frame.tree.layout_style(cell.node),
      !self.frame.style.size.height.is_auto(),
      inline_size,
      None,
      false,
      percentage_inline_size,
      CacheSlot::Measure,
    );
    let result = self.frame.tree.layout(cell.node, &space);
    (
      Content::Boxes,
      CellMeasure {
        block_size: result.size.block_size,
        first_baseline: result.first_baseline,
      },
    )
  }
}

impl CellPart {
  /// A later page or collapsed column can change the available width and percentage padding.
  pub(super) fn line_measure(
    &self,
    tree: &LayoutTree<'_>,
    inline_size: LayoutUnit,
    padding: Rect<LayoutUnit>,
  ) -> Option<(LayoutUnit, CellMeasure)> {
    let (width, metrics) = tree.node_state(self.node).inline_data.unbroken_line()?;
    let style = tree.layout_style(self.node);
    let edges = borders(style) + LogicalBoxStrut::from_physical(padding, style.direction);
    let available = inline_size - edges.inline_sum();
    (width <= available).then(|| {
      (
        available,
        CellMeasure {
          block_size: edges.block_start
            + metrics.line_height().clamp_negative_to_zero()
            + edges.block_end,
          first_baseline: Some(edges.block_start + metrics.ascent),
        },
      )
    })
  }
}
