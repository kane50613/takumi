//! A table's borders: the border each cell lays out with, and in the collapsing model every edge
//! of the grid resolved to the one border that wins it. Follows Blink's
//! [`table_borders.cc`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/table/table_borders.cc)
//! under the notice in LICENSE-CHROMIUM.

use crate::{
  context::{BoxStyle, ResolvedStyle},
  layout::{
    table::{
      columns::{ColumnConstraints, ColumnVisitor, visit_columns},
      parts::{MAX_ROWSPAN, TableGroupedChildren},
      rows::ColspanCellTabulator,
    },
    tree::BoxRef,
  },
  layout_unit::{BoxStrut, LayoutUnit},
  style::{AbsoluteColor, BorderCollapse, BorderStyle, Direction},
};

/// A physical side of the box a border came from, Blink's `TableBorders::EdgeSide`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EdgeSide {
  Top,
  Right,
  Bottom,
  Left,
  /// An edge inside a spanning cell, which no border may fill.
  DoNotFill,
}

impl EdgeSide {
  fn index(self) -> Option<usize> {
    match self {
      Self::Top => Some(0),
      Self::Right => Some(1),
      Self::Bottom => Some(2),
      Self::Left => Some(3),
      Self::DoNotFill => None,
    }
  }
}

/// Which box a border came from, Blink's `TableBorders::EdgeSource`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum EdgeSource {
  Cell,
  Row,
  Section,
  Column,
  Table,
}

/// One box's borders, resolved: each side's used width, the style it collapses as, and its colour.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BorderSource {
  pub(crate) widths: [LayoutUnit; 4],
  pub(crate) styles: [BorderStyle; 4],
  pub(crate) colors: [AbsoluteColor; 4],
}

impl BorderSource {
  /// The borders of the box `context` styles, clockwise from the top.
  pub(crate) fn of(context: &ResolvedStyle) -> Self {
    let style = &context.style;
    let box_data = &style.box_data;
    let surround = &style.surround_data;
    let styles = [
      box_data.border_top_style,
      box_data.border_right_style,
      box_data.border_bottom_style,
      box_data.border_left_style,
    ];
    let widths = [
      &box_data.border_top_width,
      &box_data.border_right_width,
      &box_data.border_bottom_width,
      &box_data.border_left_width,
    ];

    Self {
      widths: [0, 1, 2, 3].map(|side| {
        if styles[side].is_rendered() {
          LayoutUnit::from_float(widths[side].to_used_px(context.zoom()))
        } else {
          LayoutUnit::ZERO
        }
      }),
      styles: styles.map(collapsed_style),
      colors: [
        &surround.border_top_color,
        &surround.border_right_color,
        &surround.border_bottom_color,
        &surround.border_left_color,
      ]
      .map(|color| color.resolve(context.current_color())),
    }
  }

  fn has_border(&self) -> bool {
    self.styles.iter().any(|style| *style != BorderStyle::None)
  }

  /// The borders as a strut, Blink's `ComputeBorders` of a box that is not a table part.
  pub(crate) fn strut(&self) -> BoxStrut {
    BoxStrut {
      top: self.widths[0],
      right: self.widths[1],
      bottom: self.widths[2],
      left: self.widths[3],
    }
  }
}

/// Blink's `ComputedStyle::CollapsedBorderStyle`: an inset border collapses as the ridge it draws,
/// and an outset one as a groove.
fn collapsed_style(style: BorderStyle) -> BorderStyle {
  match style {
    BorderStyle::Inset => BorderStyle::Ridge,
    BorderStyle::Outset => BorderStyle::Groove,
    style => style,
  }
}

/// How strongly a style wins a conflict, in Blink's `EBorderStyle` order.
/// <https://www.w3.org/TR/css-tables-3/#border-specificity>
pub(crate) fn style_rank(style: BorderStyle) -> u8 {
  match style {
    BorderStyle::None => 0,
    BorderStyle::Hidden => 1,
    BorderStyle::Inset => 2,
    BorderStyle::Groove => 3,
    BorderStyle::Outset => 4,
    BorderStyle::Ridge => 5,
    BorderStyle::Dotted => 6,
    BorderStyle::Dashed => 7,
    BorderStyle::Solid => 8,
    BorderStyle::Double => 9,
  }
}

/// One edge of the grid, Blink's `TableBorders::Edge`: the side of the source box whose border
/// fills it, and the order that box was visited in.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Edge {
  pub(crate) source: Option<u32>,
  pub(crate) side: EdgeSide,
  pub(crate) box_order: u32,
}

impl Edge {
  const EMPTY: Self = Self {
    source: None,
    side: EdgeSide::Top,
    box_order: 0,
  };

  fn is_set(self) -> bool {
    self.source.is_some() || self.side == EdgeSide::DoNotFill
  }
}

/// The most edges a table with rows over one [`BLOCK`] keeps in Blink's one array, 16 MiB of them.
const MAX_ARRAY_EDGES: usize = 1 << 20;

const BLOCK: usize = 64;
type EdgeRow = Vec<Option<Box<[Edge]>>>;

/// A table's borders, Blink's `TableBorders`.
#[derive(Clone, Debug)]
pub(crate) struct TableBorders {
  /// The edges along each row line and the column lines below it.
  edges: Vec<Edge>,
  blocks: Vec<EdgeRow>,
  row_lines: usize,
  pub(crate) sources: Vec<BorderSource>,
  /// Each section's first row and row count.
  sections: Vec<(usize, usize)>,
  pub(crate) edges_per_row: usize,
  table_border: BoxStrut,
  last_column_index: usize,
  pub(crate) is_collapsed: bool,
  /// Whether the table runs right to left, so its columns' inline-start edges are their right ones.
  rtl: bool,
  /// The widest collapsed border, how far an edge's paint reaches past its row line.
  pub(crate) max_border_width: LayoutUnit,
}

impl TableBorders {
  #[cfg(test)]
  pub(super) fn block_count(&self, row: usize) -> usize {
    self.blocks[row].iter().flatten().count()
  }

  /// Blink's `TableBorders::ComputeTableBorders`.
  pub(super) fn of(table: BoxRef<'_>, grouped: &TableGroupedChildren) -> Self {
    let boxes = table.boxes();
    let table_source = BorderSource::of(&table.context);
    let is_collapsed =
      table.context.style.inherited_data.border_collapse == BorderCollapse::Collapse;
    let mut borders = Self {
      edges: Vec::new(),
      blocks: Vec::new(),
      row_lines: 0,
      sources: Vec::new(),
      sections: Vec::new(),
      edges_per_row: 0,
      table_border: table_source.strut(),
      last_column_index: usize::MAX,
      is_collapsed,
      rtl: table.context.style.inherited_data.direction == Direction::Rtl,
      max_border_width: LayoutUnit::ZERO,
    };

    if !is_collapsed {
      return borders;
    }

    let is_fixed_layout = table.is_fixed_table_layout();
    let mut box_order = 0;
    let mut table_column_count =
      ColumnConstraints::of_column_elements(table, &grouped.columns, is_fixed_layout)
        .maximum_non_mergeable_count();
    let mut row_index = 0;
    let mut found_multispan_cells = false;

    // Marks cell borders, once the grid's size is known, unless a span needs the sections' row
    // counts first.
    for &(section, _) in &grouped.sections {
      let section_start_row = row_index;
      let mut tabulator = ColspanCellTabulator::default();

      for row in boxes.get(section).children() {
        tabulator.start_row();
        for cell in row.children() {
          tabulator.find_next_free_column();
          let colspan = cell.table_cell_colspan();
          let rowspan = cell.table_cell_rowspan();

          found_multispan_cells |= rowspan > 1 || colspan > 1;
          table_column_count = table_column_count.max(if is_fixed_layout {
            tabulator.current_column() + colspan
          } else {
            tabulator.current_column() + 1
          });
          if !found_multispan_cells {
            box_order += 1;
            borders.merge(
              row_index,
              tabulator.current_column(),
              rowspan,
              colspan,
              &cell.context,
              EdgeSource::Cell,
              box_order,
              None,
            );
          }
          tabulator.process_cell(colspan, rowspan);
        }
        tabulator.end_row();
        row_index += 1;
      }
      borders
        .sections
        .push((section_start_row, row_index - section_start_row));
    }

    borders.last_column_index = table_column_count;
    let table_row_count = row_index;

    // Marks cell borders again with each rowspan held to its section.
    if found_multispan_cells {
      let mut row_index = 0;

      for (section_index, &(section, _)) in grouped.sections.iter().enumerate() {
        let mut tabulator = ColspanCellTabulator::default();

        for row in boxes.get(section).children() {
          tabulator.start_row();
          for cell in row.children() {
            tabulator.find_next_free_column();
            box_order += 1;
            borders.merge(
              row_index,
              tabulator.current_column(),
              cell.table_cell_rowspan(),
              cell.table_cell_colspan(),
              &cell.context,
              EdgeSource::Cell,
              box_order,
              Some(section_index),
            );
            tabulator.process_cell(cell.table_cell_colspan(), cell.table_cell_rowspan());
          }
          tabulator.end_row();
          row_index += 1;
        }
      }
    }

    // Marks row borders.
    let mut row_index = 0;

    for &(section, _) in &grouped.sections {
      for row in boxes.get(section).children() {
        box_order += 1;
        borders.merge(
          row_index,
          0,
          1,
          table_column_count,
          &row.context,
          EdgeSource::Row,
          box_order,
          None,
        );
        row_index += 1;
      }
    }

    // Marks section borders, apart from rows, which would get their precedence wrong.
    for (section_index, &(section, _)) in grouped.sections.iter().enumerate() {
      let (start_row, row_count) = borders.sections[section_index];

      box_order += 1;
      borders.merge(
        start_row,
        0,
        row_count,
        table_column_count,
        &boxes.get(section).context,
        EdgeSource::Section,
        box_order,
        None,
      );
    }

    // Marks column borders, which take precedence over column group borders.
    box_order += 1;
    let mut columns = ColumnBorders {
      borders: &mut borders,
      table_row_count,
      box_order,
      groups: false,
    };
    visit_columns(table, &grouped.columns, table_column_count, &mut columns);
    box_order += 1;
    let mut groups = ColumnBorders {
      borders: &mut borders,
      table_row_count,
      box_order,
      groups: true,
    };
    visit_columns(table, &grouped.columns, table_column_count, &mut groups);

    // Marks table borders.
    box_order += 1;
    borders.merge(
      0,
      0,
      table_row_count,
      table_column_count,
      &table.context,
      EdgeSource::Table,
      box_order,
      None,
    );
    borders.update_table_border(table_row_count, table_column_count);
    borders.max_border_width = borders
      .edges
      .iter()
      .chain(
        borders
          .blocks
          .iter()
          .flatten()
          .flatten()
          .flat_map(|block| block.iter()),
      )
      .map(|&edge| borders.width_of(edge))
      .max()
      .unwrap_or(LayoutUnit::ZERO);

    borders
  }

  /// The table's own border: the half of each collapsed edge outside its grid, or its border as
  /// styled when it does not collapse.
  pub(crate) fn table_border(&self) -> BoxStrut {
    self.table_border
  }

  /// How many edges the grid has.
  pub(crate) fn edge_count(&self) -> usize {
    self.row_lines * self.edges_per_row
  }

  /// The places in row line `row` of the edges with a border source, in order.
  pub(crate) fn set_edges(&self, row: usize) -> impl Iterator<Item = usize> + '_ {
    let array = self.edges.chunks(self.edges_per_row.max(1)).nth(row);

    array
      .into_iter()
      .flatten()
      .enumerate()
      .filter(|(_, edge)| edge.source.is_some())
      .map(|(column, _)| column)
      .chain(
        self
          .blocks
          .get(row)
          .into_iter()
          .flatten()
          .enumerate()
          .filter_map(|(i, block)| Some((i, block.as_ref()?)))
          .flat_map(|(i, block)| {
            block
              .iter()
              .enumerate()
              .filter(|(_, e)| e.source.is_some())
              .map(move |(j, _)| i * BLOCK + j)
          }),
      )
  }

  fn get(&self, index: usize) -> Option<&Edge> {
    self.edges.get(index).or_else(|| self.far_edge(index))
  }

  #[cold]
  fn far_edge(&self, index: usize) -> Option<&Edge> {
    let row = index.checked_div(self.edges_per_row)?;

    let column = index % self.edges_per_row;
    let block = self.blocks.get(row)?.get(column / BLOCK)?.as_ref()?;
    block.get(column % BLOCK)
  }

  pub(crate) fn edge(&self, index: usize) -> Edge {
    self.get(index).copied().unwrap_or(Edge::EMPTY)
  }

  #[inline]
  fn set_edge(&mut self, index: usize, edge: Edge) {
    match self.edges.get_mut(index) {
      Some(slot) => *slot = edge,
      None => {
        self.write_block(index / self.edges_per_row, index % self.edges_per_row, edge);
      }
    }
  }

  fn write_block(&mut self, row: usize, column: usize, edge: Edge) {
    let blocks = &mut self.blocks[row];
    let i = column / BLOCK;
    let length = BLOCK.min(self.edges_per_row - i * BLOCK);

    if blocks.len() <= i {
      blocks.resize_with(i + 1, || None);
    }

    let block = blocks[i].get_or_insert_default();

    // The row may have been narrower when the block was made.
    if block.len() < length {
      let mut edges = std::mem::take(block).into_vec();

      edges.resize(length, Edge::EMPTY);
      *block = edges.into_boxed_slice();
    }
    block[column % BLOCK] = edge;
  }

  fn width_of(&self, edge: Edge) -> LayoutUnit {
    match (self.source(edge), edge.side.index()) {
      (Some(source), Some(side)) => source.widths[side],
      _ => LayoutUnit::ZERO,
    }
  }

  pub(crate) fn source(&self, edge: Edge) -> Option<&BorderSource> {
    self.sources.get(edge.source? as usize)
  }

  /// Blink's `TableBorders::BorderWidth` of the edge at `index`.
  pub(crate) fn border_width(&self, index: usize) -> LayoutUnit {
    self
      .get(index)
      .map_or(LayoutUnit::ZERO, |&edge| self.width_of(edge))
  }

  #[inline]
  pub(crate) fn border_metrics(&self, index: usize) -> (LayoutUnit, BorderStyle) {
    if let Some(&edge) = self.get(index)
      && let Some(source) = self.source(edge)
      && let Some(side) = edge.side.index()
    {
      (source.widths[side], source.styles[side])
    } else {
      (LayoutUnit::ZERO, BorderStyle::None)
    }
  }

  /// Blink's `TableBorders::BorderColor` of the edge at `index`.
  pub(crate) fn border_color(&self, index: usize) -> AbsoluteColor {
    self.get(index).map_or(AbsoluteColor::TRANSPARENT, |edge| {
      match (self.source(*edge), edge.side.index()) {
        (Some(source), Some(side)) => source.colors[side],
        _ => AbsoluteColor::TRANSPARENT,
      }
    })
  }

  /// Blink's `TableBorders::CanPaint`.
  #[inline(always)]
  pub(crate) fn can_paint(&self, index: usize) -> bool {
    let (width, style) = self.border_metrics(index);

    style.is_rendered() && width != LayoutUnit::ZERO
  }

  /// The border a cell lays out with: in the collapsing model half of each edge it shares, the
  /// widest along each side, as Blink's `TableBorders::CellBorder` gives it.
  pub(crate) fn cell_border(
    &self,
    cell: BoxRef<'_>,
    row: usize,
    column: usize,
    section: usize,
  ) -> BoxStrut {
    if !self.is_collapsed {
      return BorderSource::of(&cell.context).strut();
    }

    self.cell_borders(
      row,
      column,
      self.clamp_rowspan(section, row, cell.table_cell_rowspan()),
      self.clamp_colspan(column, cell.table_cell_colspan()),
    )
  }

  fn clamp_colspan(&self, column: usize, colspan: usize) -> usize {
    colspan.min(self.last_column_index.saturating_sub(column))
  }

  fn clamp_rowspan(&self, section: usize, row: usize, rowspan: usize) -> usize {
    if rowspan <= 1 {
      return rowspan;
    }

    let Some(&(start_row, row_count)) = self.sections.get(section) else {
      return rowspan;
    };

    rowspan.min(row_count - (row - start_row))
  }

  /// Blink's `TableBorders::GetCellBorders`.
  fn cell_borders(&self, row: usize, column: usize, rowspan: usize, colspan: usize) -> BoxStrut {
    let mut strut = BoxStrut::default();

    if self.edges_per_row == 0 || column * 2 >= self.edges_per_row || row >= self.row_lines {
      return strut;
    }

    let paint_width = |index: usize| {
      if self.can_paint(index) {
        self.border_width(index)
      } else {
        LayoutUnit::ZERO
      }
    };
    let first_inline_start_edge = row * self.edges_per_row + column * 2;
    let first_inline_end_edge = first_inline_start_edge + colspan * 2;

    for offset in 0..rowspan {
      let start = first_inline_start_edge + offset * self.edges_per_row;

      strut.left = strut.left.max(paint_width(start));
      if start >= self.edge_count() {
        break;
      }
      let end = first_inline_end_edge + offset * self.edges_per_row;

      strut.right = strut.right.max(paint_width(end));
    }

    let start_column_edge = column * 2 + 1;

    for offset in 0..colspan {
      let column_edge = start_column_edge + offset * 2;

      if column_edge >= self.edges_per_row {
        break;
      }
      let start = row * self.edges_per_row + column_edge;

      strut.top = strut.top.max(paint_width(start));
      strut.bottom = strut
        .bottom
        .max(paint_width(start + rowspan * self.edges_per_row));
    }

    // Two halves of an odd border lose 1/64px, which pixel snapping hides.
    let (inline_start, inline_end) = (strut.left / 2, strut.right / 2);

    BoxStrut {
      top: strut.top / 2,
      right: if self.rtl { inline_start } else { inline_end },
      bottom: strut.bottom / 2,
      left: if self.rtl { inline_end } else { inline_start },
    }
  }

  /// The physical sides a column's inline-start and inline-end edges take their borders from.
  fn inline_sides(&self) -> (EdgeSide, EdgeSide) {
    if self.rtl {
      (EdgeSide::Right, EdgeSide::Left)
    } else {
      (EdgeSide::Left, EdgeSide::Right)
    }
  }

  /// Blink's `TableBorders::UpdateTableBorder`.
  fn update_table_border(&mut self, table_row_count: usize, table_column_count: usize) {
    self.table_border = if self.edges_per_row == 0 {
      BoxStrut::default()
    } else {
      self.cell_borders(0, 0, table_row_count, table_column_count)
    };
  }

  /// Blink's `TableBorders::MergeBorders`.
  #[allow(clippy::too_many_arguments)]
  fn merge(
    &mut self,
    start_row: usize,
    start_column: usize,
    rowspan: usize,
    colspan: usize,
    context: &BoxStyle,
    source: EdgeSource,
    box_order: u32,
    section: Option<usize>,
  ) {
    // Empty table parts span nothing.
    if rowspan == 0 || colspan == 0 {
      return;
    }

    let colspan = self.clamp_colspan(start_column, colspan);
    let rowspan = match (source, section) {
      (EdgeSource::Cell, Some(section)) => self.clamp_rowspan(section, start_row, rowspan),
      (EdgeSource::Cell, None) => rowspan.min(MAX_ROWSPAN as usize),
      _ => rowspan,
    };
    let borders = BorderSource::of(context);
    let mark_inner_borders = source == EdgeSource::Cell && (rowspan > 1 || colspan > 1);
    let (inline_start_side, inline_end_side) = self.inline_sides();
    let has = |side: EdgeSide| {
      side
        .index()
        .is_some_and(|index| borders.styles[index] != BorderStyle::None)
    };
    let (top, bottom) = (has(EdgeSide::Top), has(EdgeSide::Bottom));
    let (inline_start, inline_end) = (has(inline_start_side), has(inline_end_side));

    if mark_inner_borders {
      self.ensure_cell_column_fits(start_column + colspan - 1);
      self.ensure_cell_row_fits(start_row + rowspan - 1);
    } else {
      if !borders.has_border() {
        return;
      }
      // Only the edges a border fills need to exist.
      self.ensure_cell_column_fits(if !inline_end && !top && !bottom {
        start_column
      } else {
        start_column + colspan - 1
      });
      self.ensure_cell_row_fits(if !inline_start && !inline_end && !bottom {
        start_row
      } else {
        start_row + rowspan - 1
      });
    }

    let source_index = self.sources.len() as u32;

    self.sources.push(borders);
    self.merge_row_axis(
      start_row,
      start_column,
      colspan,
      source_index,
      box_order,
      EdgeSide::Top,
    );
    self.merge_row_axis(
      start_row + rowspan,
      start_column,
      colspan,
      source_index,
      box_order,
      EdgeSide::Bottom,
    );
    self.merge_column_axis(
      start_row,
      start_column,
      rowspan,
      source_index,
      box_order,
      inline_start_side,
    );
    self.merge_column_axis(
      start_row,
      start_column + colspan,
      rowspan,
      source_index,
      box_order,
      inline_end_side,
    );
    if mark_inner_borders {
      self.mark_inner_borders_as_do_not_fill(start_row, start_column, rowspan, colspan);
    }
  }

  /// Blink's `IsSourceMoreSpecificThanEdge`.
  fn is_more_specific(&self, style: BorderStyle, width: LayoutUnit, edge: Edge) -> bool {
    if edge.side == EdgeSide::DoNotFill {
      return false;
    }
    let (Some(existing), Some(side)) = (self.source(edge), edge.side.index()) else {
      return true;
    };

    if style == BorderStyle::Hidden {
      return true;
    }
    if existing.styles[side] == BorderStyle::Hidden {
      return false;
    }

    let existing_width = existing.widths[side];

    if width != existing_width {
      return width > existing_width;
    }
    style_rank(style) > style_rank(existing.styles[side])
  }

  /// Blink's `MergeRowAxisBorder`: the border along `side` into the edges along row line `row`.
  fn merge_row_axis(
    &mut self,
    row: usize,
    start_column: usize,
    colspan: usize,
    source: u32,
    box_order: u32,
    side: EdgeSide,
  ) {
    let Some(index) = side.index() else {
      return;
    };
    let borders = self.sources[source as usize];
    let style = borders.styles[index];

    if style == BorderStyle::None {
      return;
    }
    let start = self.edges_per_row * row + start_column * 2 + 1;

    for edge in (start..start + colspan * 2).step_by(2) {
      if self.is_more_specific(style, borders.widths[index], self.edge(edge)) {
        self.set_edge(
          edge,
          Edge {
            source: Some(source),
            side,
            box_order,
          },
        );
      }
    }
  }

  /// Blink's `MergeColumnAxisBorder`: the border along `side` into the edges along column line
  /// `column`.
  fn merge_column_axis(
    &mut self,
    start_row: usize,
    column: usize,
    rowspan: usize,
    source: u32,
    box_order: u32,
    side: EdgeSide,
  ) {
    let Some(index) = side.index() else {
      return;
    };
    let borders = self.sources[source as usize];
    let style = borders.styles[index];

    if style == BorderStyle::None {
      return;
    }
    let start = self.edges_per_row * start_row + column * 2;

    for edge in (start..start + rowspan * self.edges_per_row).step_by(self.edges_per_row) {
      if self.is_more_specific(style, borders.widths[index], self.edge(edge)) {
        self.set_edge(
          edge,
          Edge {
            source: Some(source),
            side,
            box_order,
          },
        );
      }
    }
  }

  fn mark_do_not_fill(&mut self, index: usize) {
    let mut edge = self.edge(index);

    // Two cells that overlap, which is an error, may have filled it already.
    if edge.source.is_none() {
      edge.side = EdgeSide::DoNotFill;
      self.set_edge(index, edge);
    }
  }

  /// Blink's `MarkInnerBordersAsDoNotFill`: keeps the parts of a table from drawing inside a
  /// spanning cell.
  fn mark_inner_borders_as_do_not_fill(
    &mut self,
    start_row: usize,
    start_column: usize,
    rowspan: usize,
    colspan: usize,
  ) {
    let start = start_column * 2 + 2;
    let end = start + (colspan - 1) * 2;

    if start != end {
      for row in start_row..start_row + rowspan {
        let row_offset = row * self.edges_per_row;

        for edge in (row_offset + start..row_offset + end).step_by(2) {
          self.mark_do_not_fill(edge);
        }
      }
    }

    let start = start_column * 2 + 1;
    let end = start + colspan * 2;

    for row in start_row + 1..start_row + rowspan {
      let row_offset = row * self.edges_per_row;

      for edge in (row_offset + start..row_offset + end).step_by(2) {
        self.mark_do_not_fill(edge);
      }
    }
  }

  /// Blink's `EnsureCellColumnFits`: widens every row to hold the edges of `column`.
  fn ensure_cell_column_fits(&mut self, column: usize) {
    self.grow(
      self.row_lines.max(1),
      self.edges_per_row.max((column + 2) * 2),
    );
  }

  /// Blink's `EnsureCellRowFits`: adds rows of edges down to the ones below `row`.
  fn ensure_cell_row_fits(&mut self, row: usize) {
    self.grow(self.row_lines.max(row + 2), self.edges_per_row);
  }

  /// Makes room for `row_lines` rows of `edges_per_row` edges, moving the edges to their places.
  fn grow(&mut self, row_lines: usize, edges_per_row: usize) {
    let (old_rows, old_width) = (self.row_lines, self.edges_per_row);

    if (row_lines, edges_per_row) == (old_rows, old_width) {
      return;
    }
    self.row_lines = row_lines;
    self.edges_per_row = edges_per_row;
    if edges_per_row > BLOCK && row_lines.saturating_mul(edges_per_row) > MAX_ARRAY_EDGES {
      self.blocks.resize_with(row_lines, Vec::new);
      for (index, edge) in std::mem::take(&mut self.edges).into_iter().enumerate() {
        if edge.is_set() {
          self.write_block(index / old_width, index % old_width, edge);
        }
      }
      return;
    }
    self.edges.resize(row_lines * edges_per_row, Edge::EMPTY);
    if edges_per_row != old_width {
      // From the last edge down, so that each one moves into an empty place.
      for row in (1..old_rows).rev() {
        for column in (0..old_width).rev() {
          self
            .edges
            .swap(row * old_width + column, row * edges_per_row + column);
        }
      }
    }
  }
}

/// Blink's `ColBordersMarker` and `ColgroupBordersMarker`.
struct ColumnBorders<'b> {
  borders: &'b mut TableBorders,
  table_row_count: usize,
  box_order: u32,
  groups: bool,
}

impl ColumnVisitor for ColumnBorders<'_> {
  fn visit_column(&mut self, column: BoxRef<'_>, start: usize, span: usize) {
    if self.groups {
      return;
    }
    for index in start..start + span {
      self.borders.merge(
        0,
        index,
        self.table_row_count,
        1,
        &column.context,
        EdgeSource::Column,
        self.box_order,
        None,
      );
    }
  }

  fn leave_group(&mut self, group: BoxRef<'_>, start: usize, span: usize) {
    if self.groups {
      self.borders.merge(
        0,
        start,
        self.table_row_count,
        span,
        &group.context,
        EdgeSource::Column,
        self.box_order,
        None,
      );
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn borders() -> TableBorders {
    TableBorders {
      edges: Vec::new(),
      blocks: Vec::new(),
      row_lines: 0,
      sources: Vec::new(),
      sections: Vec::new(),
      edges_per_row: 0,
      table_border: BoxStrut::default(),
      last_column_index: usize::MAX,
      is_collapsed: true,
      rtl: false,
      max_border_width: LayoutUnit::ZERO,
    }
  }

  #[test]
  fn a_long_narrow_table_keeps_its_edges_in_the_array() {
    let mut borders = borders();

    borders.grow(MAX_ARRAY_EDGES, 4);
    assert_eq!(borders.edges.len(), 4 * MAX_ARRAY_EDGES);
    assert!(borders.blocks.is_empty());
  }

  #[test]
  fn a_block_is_no_longer_than_its_row() {
    let mut borders = borders();
    let edge = Edge {
      source: Some(0),
      ..Edge::EMPTY
    };
    let rows = MAX_ARRAY_EDGES / BLOCK;
    let lengths = |borders: &TableBorders| -> Vec<usize> {
      borders.blocks[1]
        .iter()
        .map(|block| block.as_ref().map_or(0, |block| block.len()))
        .collect()
    };

    borders.grow(rows, BLOCK + 2);
    borders.set_edge(borders.edges_per_row + BLOCK + 1, edge);
    assert_eq!(lengths(&borders), [0, 2]);

    borders.grow(rows, BLOCK + 10);
    assert_eq!(borders.set_edges(1).collect::<Vec<_>>(), [BLOCK + 1]);
    assert!(
      borders
        .edge(borders.edges_per_row + BLOCK + 9)
        .source
        .is_none()
    );
    borders.set_edge(borders.edges_per_row + BLOCK + 9, edge);
    assert_eq!(lengths(&borders), [0, 10]);
    assert_eq!(
      borders.set_edges(1).collect::<Vec<_>>(),
      [BLOCK + 1, BLOCK + 9]
    );
  }
}
