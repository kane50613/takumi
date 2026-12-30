//! What paint needs of a laid-out table, Blink's table fragment data.

use crate::{
  geometry::{Point, Size},
  layout::{
    layout_result::PlacedChild,
    table::{
      columns::{ColumnLocation, ColumnVisitor, visit_columns},
      constraint_space_data::TableConstraintSpaceData,
    },
    tree::{BoxId, BoxRef},
  },
  layout_unit::LayoutUnit,
  sort_key::sort_by_key,
};

/// A `<col>` or `<colgroup>` and the columns it covers, Blink's `TableColumnGeometry`.
#[derive(Clone, Debug)]
pub struct ColumnGeometry {
  pub(crate) node: BoxId,
  pub(crate) start_column: usize,
  pub(crate) span: usize,
  /// Its inline-start edge past the first column's.
  pub(crate) inline_offset: f32,
  pub(crate) inline_size: f32,
  pub(crate) is_group: bool,
}

/// One section's rows in the collapsed-border grid: the section, the
/// table row it starts at, and each row's block-start edge then the last row's block-end edge.
type SectionRowOffsets = (BoxId, usize, Vec<LayoutUnit>);

/// A laid-out table's paint data.
#[derive(Clone, Default, Debug)]
pub struct TableFragment {
  /// The block offset and size of the table box in the table's border box: everything but its
  /// captions, Blink's `TableGridRect`.
  pub(crate) grid_rect: (f32, f32),
  pub(crate) section_row_offsets: Vec<SectionRowOffsets>,
  /// The sections, in layout order.
  pub(crate) sections: Vec<BoxId>,
  /// Its columns and column groups, each group before the columns in it.
  pub(crate) columns: Vec<ColumnGeometry>,
  /// The union of its sections, which column backgrounds stretch over.
  pub(crate) columns_rect: (Point<f32>, Size<f32>),
  /// The inline-start edge of each column, then the inline-end edge of the last, across the
  /// sections, none unless the table collapses its borders.
  pub(crate) column_edges: Vec<LayoutUnit>,
  pub(crate) rtl: bool,
}

impl TableFragment {
  /// The paint data of the fragment of `table` that holds `sections`, its table box at the block
  /// offset and of the block size `grid_rect`.
  pub(super) fn new(
    table: BoxRef<'_>,
    data: &TableConstraintSpaceData,
    sections: &[PlacedChild],
    grid_rect: (LayoutUnit, LayoutUnit),
  ) -> Self {
    let structure = &data.structure;
    let locations = &data.column_locations;
    let mut fragment = Self {
      grid_rect: (grid_rect.0.to_float(), grid_rect.1.to_float()),
      section_row_offsets: sections
        .iter()
        .filter_map(|section| {
          let (start_row, offsets) = section.result.table_section_row_offsets.as_ref()?;

          Some((section.node, *start_row, offsets.clone()))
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

    if !structure.columns.is_empty() && !locations.is_empty() {
      let mut builder = ColumnGeometries {
        geometries: Vec::new(),
        locations,
        spacing: data.spacing.0,
      };
      let column_count = locations.last().map_or(0, ColumnLocation::end);

      visit_columns(table, &structure.columns, column_count, &mut builder);
      fragment.columns = builder.into_sorted();
    }
    if structure.borders.is_collapsed && !structure.borders.edges.is_empty() {
      fragment.column_edges = locations
        .iter()
        .flat_map(|location| {
          (0..=location.repeats).map(|index| location.offset_of(index, data.spacing.0))
        })
        .chain(
          locations
            .last()
            .map(|last| last.offset_of(last.repeats, data.spacing.0) + last.size),
        )
        .collect();
    }
    fragment
  }
}

/// Blink's `ColumnGeometriesBuilder`.
struct ColumnGeometries<'l> {
  geometries: Vec<ColumnGeometry>,
  locations: &'l [ColumnLocation],
  spacing: LayoutUnit,
}

impl ColumnGeometries<'_> {
  fn geometry(&self, node: BoxId, start_column: usize, span: usize) -> Option<ColumnGeometry> {
    let end = (start_column + span).checked_sub(1)?;
    let start = ColumnLocation::of(self.locations, start_column, self.spacing)?;
    let last = ColumnLocation::of(self.locations, end, self.spacing)?;

    Some(ColumnGeometry {
      node,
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
  fn visit_column(&mut self, column: BoxRef<'_>, start: usize, span: usize) {
    self
      .geometries
      .extend(self.geometry(column.id, start, span));
  }

  fn leave_group(&mut self, group: BoxRef<'_>, start: usize, span: usize) {
    if span == 0 {
      return;
    }
    if let Some(mut geometry) = self.geometry(group.id, start, span) {
      geometry.is_group = true;
      self.geometries.push(geometry);
    }
  }
}
