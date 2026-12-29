//! A table's captions, sections, rows and cells as its layout reads them, after Blink's
//! [`TableNode`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/table/table_node.cc),
//! under the notice in LICENSE-CHROMIUM.

use std::rc::Rc;

use rustc_hash::FxHashMap;

use crate::{
  geometry::NodeId,
  layout::{
    table::{borders::TableBorders, parts::TableGroupedChildren, rows::ColspanCellTabulator},
    tree::RenderNode,
  },
  layout_unit::BoxStrut,
  style::CaptionSide,
};

/// One cell, where the table's grid puts it.
pub(crate) struct CellPart {
  pub(crate) node: NodeId,
  pub(crate) column: usize,
  pub(crate) colspan: usize,
  pub(crate) rowspan: usize,
  /// The border it lays out with.
  pub(crate) borders: BoxStrut,
}

pub(crate) struct RowPart {
  pub(crate) node: NodeId,
  pub(crate) cells: Vec<CellPart>,
}

pub(crate) struct SectionPart {
  pub(crate) node: NodeId,
  pub(crate) rows: Vec<RowPart>,
  pub(crate) is_tbody: bool,
}

/// A child of the table's box.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TableChild {
  TopCaption,
  /// The section of that index in the table's structure.
  Section(usize),
  BottomCaption,
}

/// A table's parts as layout reads them, gathered once per layout tree.
pub(crate) struct TableStructure {
  pub(crate) grouped: TableGroupedChildren,
  pub(crate) borders: Rc<TableBorders>,
  pub(crate) sections: Vec<SectionPart>,
  /// Each cell's first column, by cell.
  pub(crate) cell_columns: Rc<FxHashMap<NodeId, usize>>,
  /// The captions and sections as they stack: top captions, sections, bottom captions.
  pub(super) children: Vec<(NodeId, TableChild)>,
  pub(crate) columns: Vec<NodeId>,
}

impl TableStructure {
  /// Whether `child` is the header group, which leads the sections.
  pub(super) fn is_header(&self, child: TableChild) -> bool {
    self.grouped.header.is_some() && child == TableChild::Section(0)
  }

  /// Whether `child` is the footer group, which closes the sections.
  pub(super) fn is_footer(&self, child: TableChild) -> bool {
    self.grouped.footer.is_some() && child == TableChild::Section(self.sections.len() - 1)
  }

  pub(in crate::layout) fn of(render_node: &RenderNode, start: usize) -> Self {
    let id = |node: &RenderNode| NodeId::new(node.order - start);
    let grouped = TableGroupedChildren::of(render_node);
    let borders = TableBorders::of(render_node, &grouped);
    let children = render_node.children.as_deref().unwrap_or_default();
    let mut sections = Vec::new();
    let mut row_index = 0;

    for (section_index, (index, is_tbody)) in grouped.sections().enumerate() {
      let section = &children[index];
      let mut tabulator = ColspanCellTabulator::default();
      let mut rows = Vec::new();

      for row in section.children.iter().flatten() {
        let mut cells = Vec::new();

        tabulator.start_row();
        for cell_node in row.children.iter().flatten() {
          let colspan = cell_node.table_cell_colspan();
          let rowspan = cell_node.table_cell_rowspan();

          tabulator.find_next_free_column();
          cells.push(CellPart {
            node: id(cell_node),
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
          node: id(row),
          cells,
        });
        row_index += 1;
      }

      sections.push(SectionPart {
        node: id(section),
        rows,
        is_tbody,
      });
    }

    let columns = grouped
      .columns
      .iter()
      .map(|&index| id(&children[index]))
      .collect();
    let cell_columns = sections
      .iter()
      .flat_map(|section| &section.rows)
      .flat_map(|row| &row.cells)
      .map(|cell| (cell.node, cell.column))
      .collect::<FxHashMap<_, _>>()
      .into();

    let captions = |side: CaptionSide| {
      grouped
        .captions
        .iter()
        .map(|&index| &children[index])
        .filter(move |caption| caption.context.style.inherited_data.caption_side == side)
        .map(id)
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
      columns,
      grouped,
      borders: Rc::new(borders),
      sections,
      cell_columns,
    }
  }
}
