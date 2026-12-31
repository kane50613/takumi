//! Blink's [`TableConstraintSpaceData`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/table/table_grid.h):
//! what a table computed once for the sections and rows it lays out, under the notice in
//! LICENSE-CHROMIUM.

use std::{fmt, rc::Rc};

use crate::{
  layout::{
    constraint_space::ConstraintSpace,
    fragmentation_layout_input::FragmentationLayoutInput,
    frame::LayoutFrame,
    layout_result::LayoutResult,
    table::{
      columns::{ColumnLocation, span_inline_size},
      rows::Rows,
      slices::{lay_out_row, lay_out_section},
      structure::{CellPart, TableStructure},
    },
    tree::LayoutTree,
  },
  layout_unit::LayoutUnit,
  style::Direction,
};

/// The grid a table laid out, which its sections and rows place their parts in.
pub(crate) struct Grid {
  pub(super) structure: Rc<TableStructure>,
  pub(super) rows: Rc<Rows>,
  pub(super) column_locations: Vec<ColumnLocation>,
  /// The inline size of every section and row.
  pub(super) inline_size: LayoutUnit,
  /// The inline and block `border-spacing`, none when borders collapse or the grid is empty.
  pub(super) spacing: (LayoutUnit, LayoutUnit),
  pub(super) is_table_block_size_specified: bool,
  pub(super) rtl: bool,
}

impl Grid {
  /// A cell starts at the first column of its span, measured from the row's left edge.
  pub(super) fn cell_inline(&self, cell: &CellPart) -> (LayoutUnit, LayoutUnit) {
    let width = span_inline_size(&self.column_locations, cell.column, cell.colspan);
    let start = self
      .column_locations
      .get(cell.column)
      .map_or(LayoutUnit::ZERO, |location| location.offset)
      - self.spacing.0;
    (
      if self.rtl {
        self.inline_size - start - width
      } else {
        start
      },
      width,
    )
  }

  /// The space `part` lays out in inside a box laid out in `parent`, in the table's direction as
  /// Blink's `table_writing_direction`.
  pub(super) fn space(
    self: &Rc<Self>,
    parent: &ConstraintSpace,
    part: TablePart,
  ) -> ConstraintSpace {
    let direction = if self.rtl {
      Direction::Rtl
    } else {
      Direction::Ltr
    };
    let mut space = ConstraintSpace::for_child(parent, Some(self.inline_size), direction);

    space.is_fixed_inline_size = true;
    space.cache_slot = parent.cache_slot;
    space.table_part = Some(TablePartSpace {
      data: Rc::clone(self),
      part,
    });
    space
  }
}

/// A part of a table's grid that lays out on its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TablePart {
  Section(usize),
  /// The row `row` of the section `section`.
  Row {
    section: usize,
    row: usize,
  },
}

/// The table part a space lays out, with the grid its table computed: Blink's `TableData` with
/// its section or row index.
#[derive(Clone)]
pub(crate) struct TablePartSpace {
  data: Rc<Grid>,
  part: TablePart,
}

impl TablePartSpace {
  /// Blink's `DetermineAlgorithmAndRun` for a table section or row.
  #[inline(never)]
  pub(crate) fn lay_out(
    &self,
    tree: &mut LayoutTree<'_>,
    space: &ConstraintSpace,
    input: &FragmentationLayoutInput,
  ) -> LayoutResult {
    let sections = &self.data.structure.sections;
    let node = match self.part {
      TablePart::Section(section) => sections[section].node,
      TablePart::Row { section, row } => sections[section].rows[row].node,
    };

    LayoutFrame::lay_out(tree, node, space, input, |frame| match self.part {
      TablePart::Section(section) => lay_out_section(frame, &self.data, section),
      TablePart::Row { section, row } => lay_out_row(frame, &self.data, section, row),
    })
  }
}

impl PartialEq for TablePartSpace {
  fn eq(&self, other: &Self) -> bool {
    Rc::ptr_eq(&self.data, &other.data) && self.part == other.part
  }
}

impl fmt::Debug for TablePartSpace {
  fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    formatter
      .debug_struct("TablePartSpace")
      .field("part", &self.part)
      .finish()
  }
}
