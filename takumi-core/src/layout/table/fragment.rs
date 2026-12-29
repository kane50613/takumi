//! What paint needs of a laid-out table, Blink's table fragment data.

use std::rc::Rc;

use rustc_hash::FxHashMap;

use crate::{
  geometry::{NodeId, Point, Size},
  layout::{
    layout_result::PlacedChild,
    table::{
      borders::TableBorders,
      columns::{ColumnLocation, ColumnVisitor, visit_columns},
      constraint_space_data::TableConstraintSpaceData,
    },
    tree::RenderNode,
  },
  layout_unit::LayoutUnit,
  sort_key::sort_by_key,
};

/// A `<col>` or `<colgroup>` and the columns it covers, Blink's `TableColumnGeometry`.
#[derive(Clone, Debug)]
pub struct ColumnGeometry {
  /// The child index of the column or group in the table, then of a column in its group, or
  /// `usize::MAX` for a column straight in the table.
  pub(crate) path: [usize; 2],
  pub(crate) start_column: usize,
  pub(crate) span: usize,
  /// Its inline-start edge past the first column's.
  pub(crate) inline_offset: f32,
  pub(crate) inline_size: f32,
  pub(crate) is_group: bool,
}

/// One section's rows in the collapsed-border grid: its index among the table's sections, the
/// table row it starts at, and each row's block-start edge then the last row's block-end edge.
type SectionRowOffsets = (usize, usize, Vec<LayoutUnit>);

/// A laid-out table's paint data.
#[derive(Clone, Default, Debug)]
pub struct TableFragment {
  /// The block offset and size of the table box in the table's border box: everything but its
  /// captions, Blink's `TableGridRect`.
  pub(crate) grid_rect: (f32, f32),
  /// Each cell's first column.
  pub(crate) cell_columns: Rc<FxHashMap<NodeId, usize>>,
  pub(crate) section_row_offsets: Vec<SectionRowOffsets>,
  /// The sections, in layout order.
  pub(crate) sections: Vec<NodeId>,
  /// Its columns and column groups, each group before the columns in it.
  pub(crate) columns: Vec<ColumnGeometry>,
  /// The union of its sections, which column backgrounds stretch over.
  pub(crate) columns_rect: (Point<f32>, Size<f32>),
  /// The inline-start edge of each column, then the inline-end edge of the last, across the
  /// sections.
  pub(crate) column_edges: Vec<LayoutUnit>,
  /// The collapsed borders, when the table collapses them.
  pub(crate) borders: Option<Rc<TableBorders>>,
  pub(crate) rtl: bool,
}

impl TableFragment {
  /// The paint data of the fragment of `table` that holds `sections`, its table box at the block
  /// offset and of the block size `grid_rect`.
  pub(super) fn new(
    table: &RenderNode,
    data: &TableConstraintSpaceData,
    sections: &[PlacedChild],
    grid_rect: (LayoutUnit, LayoutUnit),
  ) -> Self {
    let structure = &data.structure;
    let locations = &data.column_locations;
    let mut fragment = Self {
      grid_rect: (grid_rect.0.to_float(), grid_rect.1.to_float()),
      cell_columns: Rc::clone(&structure.cell_columns),
      section_row_offsets: sections
        .iter()
        .enumerate()
        .filter_map(|(index, section)| {
          let (start_row, offsets) = section.result.table_section_row_offsets.as_ref()?;

          Some((index, *start_row, offsets.clone()))
        })
        .collect(),
      sections: sections.iter().map(|section| section.node).collect(),
      columns_rect: sections
        .iter()
        .map(|section| {
          let layout = section.result.computed_layout(section.location);

          (layout.location, layout.size)
        })
        .reduce(|(origin, size), (other, other_size)| {
          let left = origin.x.min(other.x);
          let top = origin.y.min(other.y);

          (
            Point { x: left, y: top },
            Size {
              width: (origin.x + size.width).max(other.x + other_size.width) - left,
              height: (origin.y + size.height).max(other.y + other_size.height) - top,
            },
          )
        })
        .unwrap_or_default(),
      rtl: data.rtl,
      ..Self::default()
    };

    if !structure.grouped.columns.is_empty() && !locations.is_empty() {
      let mut builder = ColumnGeometries {
        geometries: Vec::new(),
        locations,
      };

      visit_columns(table, &structure.grouped, locations.len(), &mut builder);
      fragment.columns = builder.into_sorted();
    }
    if structure.borders.is_collapsed && !structure.borders.edges.is_empty() {
      fragment.column_edges = locations
        .iter()
        .map(|location| location.offset)
        .chain(locations.last().map(|last| last.offset + last.size))
        .collect();
      fragment.borders = Some(Rc::clone(&structure.borders));
    }
    fragment
  }

  /// The first column of the cell `node`.
  pub(crate) fn cell_column(&self, node: NodeId) -> Option<usize> {
    self.cell_columns.get(&node).copied()
  }
}

/// Blink's `ColumnGeometriesBuilder`.
struct ColumnGeometries<'l> {
  geometries: Vec<ColumnGeometry>,
  locations: &'l [ColumnLocation],
}

impl ColumnGeometries<'_> {
  fn geometry(&self, path: [usize; 2], start_column: usize, span: usize) -> Option<ColumnGeometry> {
    let end = (start_column + span).checked_sub(1)?;
    let start = self.locations.get(start_column)?;
    let last = self.locations.get(end)?;

    Some(ColumnGeometry {
      path,
      start_column,
      span,
      inline_offset: (start.offset - self.locations[0].offset).to_float(),
      inline_size: (last.offset + last.size - start.offset).to_float(),
      is_group: false,
    })
  }

  /// The geometries with each group before the columns it holds, and the columns in order, as
  /// Blink's `ColumnGeometriesBuilder::Sort` orders them.
  fn into_sorted(mut self) -> Vec<ColumnGeometry> {
    sort_by_key(&mut self.geometries, |geometry| {
      (geometry.start_column, !geometry.is_group)
    });
    self.geometries
  }
}

impl ColumnVisitor for ColumnGeometries<'_> {
  fn visit_column(&mut self, _column: &RenderNode, path: [usize; 2], start: usize, span: usize) {
    self.geometries.extend(self.geometry(path, start, span));
  }

  fn leave_group(
    &mut self,
    _group: &RenderNode,
    index: usize,
    start: usize,
    span: usize,
    _has_children: bool,
  ) {
    if span == 0 {
      return;
    }
    if let Some(mut geometry) = self.geometry([index, usize::MAX], start, span) {
      geometry.is_group = true;
      self.geometries.push(geometry);
    }
  }
}
