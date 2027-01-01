//! A table's captions, sections, rows and cells as its layout reads them, after Blink's
//! [`TableNode`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/table/table_node.cc),
//! under the notice in LICENSE-CHROMIUM.

use std::rc::Rc;

use rustc_hash::FxHashMap;

use crate::{
  layout::{
    table::{
      borders::TableBorders,
      parts::{TableGroupedChildren, TableSectionKind},
      rows::ColspanCellTabulator,
    },
    tree::{BoxFlags, BoxId, BoxRef, NodeOrigin},
  },
  layout_unit::BoxStrut,
  style::CaptionSide,
};

/// One cell, where the table's grid puts it.
#[derive(Clone, Copy, PartialEq, Eq)]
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
  /// The first row whose cells supplied the relative positions and resolved layout styles.
  pub(crate) template: BoxId,
  pub(crate) cells: Rc<[CellPart]>,
}

impl RowPart {
  pub(crate) fn instance(&self, cell: &CellPart) -> CellPart {
    let offset = usize::from(cell.node) - usize::from(self.template);
    CellPart {
      node: BoxId::new(usize::from(self.node) + offset),
      ..*cell
    }
  }

  pub(crate) fn cells(&self) -> impl Iterator<Item = CellPart> + '_ {
    self.cells.iter().map(|cell| self.instance(cell))
  }

  fn matches(&self, row: BoxRef<'_>, cells: &[CellPart]) -> bool {
    let same = |a: BoxRef<'_>, b: BoxRef<'_>| {
      let (Some(left), Some(right)) = (&a.node, &b.node) else {
        return false;
      };
      Rc::ptr_eq(&a.context.resolved, &b.context.resolved)
        && a.flags == b.flags
        && !a.flags.contains(BoxFlags::OWN_LAYOUT_STYLE)
        && matches!(a.origin, NodeOrigin::Authored { .. })
        && matches!(b.origin, NodeOrigin::Authored { .. })
        && a.anonymous_text_content.is_none()
        && b.anonymous_text_content.is_none()
        && a.context.control.is_none()
        && b.context.control.is_none()
        && a.text_control.is_none()
        && b.text_control.is_none()
        && left.tag_name() == right.tag_name()
        && left.metadata.attributes == right.metadata.attributes
        && left.id() == right.id()
        && !left.is_replaced_element()
        && !right.is_replaced_element()
    };
    let boxes = row.boxes();
    self.cells.len() == cells.len()
      && same(boxes.get(self.template), row)
      && self.cells.iter().zip(cells).all(|(a, b)| {
        let first = boxes.get(a.node);
        let next = boxes.get(b.node);
        usize::from(a.node) - usize::from(self.template)
          == usize::from(b.node) - usize::from(row.id)
          && *a == CellPart { node: a.node, ..*b }
          && !first.has_children()
          && !next.has_children()
          && first.get().own_text().is_some()
          && next.get().own_text().is_some()
          && same(first, next)
      })
  }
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
  /// Sections in layout order, indexed by their position among the table children.
  pub(super) section_indices: Vec<usize>,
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
    let mut sections = Vec::new();

    for &(node, kind) in &grouped.sections {
      let mut tabulator = ColspanCellTabulator::default();
      let mut rows: Vec<RowPart> = Vec::new();
      let count = table.boxes().get(node).children().count();
      let mut cells = Vec::new();

      for (index, row) in table.boxes().get(node).children().enumerate() {
        cells.clear();

        tabulator.start_row();
        for cell_node in row.children() {
          let colspan = cell_node.table_cell_colspan();
          let rowspan = cell_node.table_cell_rowspan().min(count - index);

          tabulator.find_next_free_column();
          cells.push(CellPart {
            node: cell_node.id,
            column: tabulator.current_column(),
            colspan,
            rowspan,
            borders: BoxStrut::default(),
          });
          tabulator.process_cell(colspan, rowspan);
        }
        tabulator.end_row();
        rows.push(RowPart {
          node: row.id,
          template: row.id,
          cells: Rc::from(cells.as_slice()),
        });
      }
      sections.push(SectionPart { node, rows, kind });
    }

    let borders = TableBorders::of(table, &grouped.columns, &sections);
    let mut row_index = 0;
    for section in &mut sections {
      let mut templates = FxHashMap::<usize, usize>::default();
      for index in 0..section.rows.len() {
        let (earlier, current) = section.rows.split_at_mut(index);
        let row = &mut current[0];
        for cell in Rc::make_mut(&mut row.cells) {
          cell.borders = borders.cell_border(table.boxes().get(cell.node), row_index, cell);
        }
        let key = row.cells.first().map_or(0, |cell| {
          Rc::as_ptr(&table.boxes().get(cell.node).context.resolved).addr()
        });
        let candidate = templates.entry(key).or_insert(index);
        if let Some(template) = earlier
          .get(*candidate)
          .filter(|t| t.matches(table.boxes().get(row.node), &row.cells))
        {
          row.template = template.node;
          row.cells = Rc::clone(&template.cells);
        } else {
          *candidate = index;
        }
        row_index += 1;
      }
    }

    let mut section_indices = Vec::new();
    if !grouped.columns.is_empty() {
      section_indices.resize(table.children().count(), usize::MAX);
      for (index, section) in sections.iter().enumerate() {
        section_indices[table.boxes().get(section.node).position as usize] = index;
      }
    }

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
      section_indices,
    }
  }
}
