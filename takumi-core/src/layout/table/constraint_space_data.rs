//! Blink's [`TableConstraintSpaceData`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/table/table_constraint_space_data.h):
//! what a table computed once for the sections and rows it lays out, under the notice in
//! LICENSE-CHROMIUM.

use std::{
  fmt,
  rc::Rc,
  sync::atomic::{AtomicU64, Ordering},
};

use crate::{
  layout::{
    constraint_space::ConstraintSpace,
    fragmentation_layout_input::FragmentationLayoutInput,
    frame::LayoutFrame,
    layout_result::LayoutResult,
    table::{
      columns::ColumnLocation,
      row_layout_algorithm::lay_out_row,
      rows::{RowSums, Rows},
      section_layout_algorithm::lay_out_section,
      structure::TableStructure,
    },
    tree::LayoutTree,
  },
  layout_unit::LayoutUnit,
  style::Direction,
};

static NEXT_LAYOUT_ID: AtomicU64 = AtomicU64::new(0);

/// The grid a table laid out, which its sections and rows place their parts in.
pub(crate) struct TableConstraintSpaceData {
  /// The table layout that made it, so a section or row reuses a layout only within that one.
  pub(super) layout_id: u64,
  pub(super) structure: Rc<TableStructure>,
  pub(super) rows: Rc<Rows>,
  pub(super) row_sums: RowSums,
  pub(super) column_locations: Vec<ColumnLocation>,
  /// The inline size of every section and row.
  pub(super) inline_size: LayoutUnit,
  /// The inline and block `border-spacing`, none when borders collapse or the grid is empty.
  pub(super) spacing: (LayoutUnit, LayoutUnit),
  pub(super) is_table_block_size_specified: bool,
  pub(super) rtl: bool,
}

impl TableConstraintSpaceData {
  pub(super) fn next_layout_id() -> u64 {
    NEXT_LAYOUT_ID.fetch_add(1, Ordering::Relaxed)
  }

  /// Where each row of section `section_index` starts and ends in it.
  pub(super) fn row_extents(&self, section_index: usize) -> Vec<(LayoutUnit, LayoutUnit)> {
    let section = &self.rows.sections[section_index];
    let mut offset = LayoutUnit::ZERO;
    let mut is_first_non_collapsed_row = true;

    self.rows.rows[section.start_row..section.start_row + section.row_count]
      .iter()
      .map(|row| {
        if !is_first_non_collapsed_row && !row.is_collapsed {
          offset += self.spacing.1;
        }

        let start = offset;

        offset += row.block_size;
        is_first_non_collapsed_row &= row.is_collapsed;
        (start, offset)
      })
      .collect()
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
  data: Rc<TableConstraintSpaceData>,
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
    self.data.layout_id == other.data.layout_id && self.part == other.part
  }
}

impl fmt::Debug for TablePartSpace {
  fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    formatter
      .debug_struct("TablePartSpace")
      .field("layout_id", &self.data.layout_id)
      .field("part", &self.part)
      .finish()
  }
}
