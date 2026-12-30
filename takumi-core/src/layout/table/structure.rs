//! A table's captions, sections, rows and cells as its layout reads them, after Blink's
//! [`TableNode`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/table/table_node.cc),
//! under the notice in LICENSE-CHROMIUM.

use crate::layout::table::parts::TableSectionKind;

use rustc_hash::FxHashMap;

use crate::{
  layout::{
    table::{borders::TableBorders, parts::TableGroupedChildren, rows::ColspanCellTabulator},
    tree::{BoxId, BoxRef},
  },
  layout_unit::BoxStrut,
  style::CaptionSide,
};

/// One cell, where the table's grid puts it.
#[derive(Clone)]
pub(crate) struct CellPart {
  pub(crate) node: BoxId,
  pub(crate) column: usize,
  pub(crate) colspan: usize,
  pub(crate) rowspan: usize,
  /// The border it lays out with.
  pub(crate) borders: BoxStrut,
}

#[derive(Clone)]
pub(crate) struct RowPart {
  pub(crate) node: BoxId,
  pub(crate) cells: Vec<CellPart>,
}

#[derive(Clone)]
pub(crate) struct SectionPart {
  pub(crate) node: BoxId,
  pub(crate) rows: Vec<RowPart>,
  pub(crate) kind: TableSectionKind,
}

/// A child of the table's box.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TableChild {
  TopCaption,
  /// The section of that index in the table's structure.
  Section(usize),
  BottomCaption,
}

/// A table's parts as layout reads them, gathered once.
#[derive(Clone)]
pub(crate) struct TableStructure {
  pub(crate) borders: TableBorders,
  pub(crate) sections: Vec<SectionPart>,
  /// Each cell's first column, by cell.
  pub(crate) cell_columns: FxHashMap<BoxId, usize>,
  /// The captions and sections as they stack: top captions, sections, bottom captions.
  pub(super) children: Vec<(BoxId, TableChild)>,
  pub(crate) columns: Vec<BoxId>,
}

impl TableStructure {
  /// Whether `child` is the header group, which leads the sections.
  pub(super) fn is_header(&self, child: TableChild) -> bool {
    self.is_kind(child, TableSectionKind::Header)
  }

  /// Whether `child` is the footer group, which closes the sections.
  pub(super) fn is_footer(&self, child: TableChild) -> bool {
    self.is_kind(child, TableSectionKind::Footer)
  }

  fn is_kind(&self, child: TableChild, kind: TableSectionKind) -> bool {
    matches!(child, TableChild::Section(index) if self.sections[index].kind == kind)
  }

  pub(in crate::layout) fn of(table: BoxRef<'_>) -> Self {
    let grouped = TableGroupedChildren::of(table);
    let borders = TableBorders::of(table, &grouped);
    let mut sections = Vec::new();
    let mut row_index = 0;

    for (section_index, &(node, kind)) in grouped.sections.iter().enumerate() {
      let mut tabulator = ColspanCellTabulator::default();
      let mut rows = Vec::new();

      for row in table.boxes().get(node).children() {
        let mut cells = Vec::with_capacity(row.children().count());

        tabulator.start_row();
        for cell_node in row.children() {
          let colspan = cell_node.table_cell_colspan();
          let rowspan = cell_node.table_cell_rowspan();

          tabulator.find_next_free_column();
          cells.push(CellPart {
            node: cell_node.id,
            column: tabulator.current_column(),
            colspan,
            rowspan,
            borders: borders.cell_border(
              cell_node,
              row_index,
              tabulator.current_column(),
              section_index,
            ),
          });
          tabulator.process_cell(colspan, rowspan);
        }
        tabulator.end_row();
        rows.push(RowPart {
          node: row.id,
          cells,
        });
        row_index += 1;
      }

      sections.push(SectionPart { node, rows, kind });
    }

    let cell_columns = sections
      .iter()
      .flat_map(|section| &section.rows)
      .flat_map(|row| &row.cells)
      .map(|cell| (cell.node, cell.column))
      .collect();

    let captions = |side: CaptionSide| {
      grouped.captions.iter().copied().filter(move |&caption| {
        table
          .boxes()
          .get(caption)
          .context
          .style
          .inherited_data
          .caption_side
          == side
      })
    };
    let stacked = captions(CaptionSide::Top)
      .map(|caption| (caption, TableChild::TopCaption))
      .chain(
        sections
          .iter()
          .enumerate()
          .map(|(index, section)| (section.node, TableChild::Section(index))),
      )
      .chain(captions(CaptionSide::Bottom).map(|caption| (caption, TableChild::BottomCaption)))
      .collect();

    TableStructure {
      children: stacked,
      columns: grouped.columns,
      borders,
      sections,
      cell_columns,
    }
  }
}
