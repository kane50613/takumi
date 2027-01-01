//! Table painting after Blink's
//! [`table_painters.cc`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/paint/table_painters.cc).
//! Follows Blink under the notice in LICENSE-CHROMIUM.

use super::{PaintDevice, PaintRole, box_side::BoxSide};
use crate::layout::tree::LayoutResults;
use crate::{
  Result,
  geometry::{ComputedLayout, Point, Rect, Size},
  layout::{
    border::BorderSide,
    table::{TableBorders, TableFragment, style_rank},
    tree::{BoxId, BoxRef, Boxes, LayoutBox, StitchedFragment},
  },
  layout_unit::LayoutUnit,
  scene::NodePaint,
  style::{Affine, BorderStyle, Display},
};

/// Where a cell lies, its border box relative to the part painting into it.
#[derive(Clone, Copy, Debug)]
pub struct CellArea {
  /// The cell's border-box top-left.
  pub offset: Point<f32>,
  /// The cell's border-box size.
  pub size: Size<f32>,
}

impl CellArea {
  /// The smallest area covering both.
  fn covering(self, other: Self) -> Self {
    let left = self.offset.x.min(other.offset.x);
    let top = self.offset.y.min(other.offset.y);
    let right = (self.offset.x + self.size.width).max(other.offset.x + other.size.width);
    let bottom = (self.offset.y + self.size.height).max(other.offset.y + other.size.height);

    Self {
      offset: Point { x: left, y: top },
      size: Size {
        width: right - left,
        height: bottom - top,
      },
    }
  }
}

/// A table part's background painting into one cell. Approximate: it positions against the part
/// grown to cover the cell, where Blink uses the part alone.
#[derive(Clone, Copy, Debug)]
pub struct CellBackground {
  /// The cell, which the background paints inside.
  pub cell: CellArea,
  /// The area the background paints over.
  pub area: CellArea,
}

impl CellBackground {
  /// The background of `part` in this cell, which so far covers the cell alone.
  fn under(self, part: CellArea) -> Self {
    Self {
      area: part.covering(self.area),
      ..self
    }
  }
}

/// A column's or column group's background and the cells it paints into.
pub struct ColumnBackground<'a> {
  /// The column or group that paints the background.
  pub node: BoxRef<'a>,
  /// The cells under it, relative to the table.
  pub cells: Vec<CellBackground>,
}

/// How a box's shadows, background, and border paint when it is part of a table.
pub enum TableDecorations<'a> {
  /// Not a part of a table: it paints as any box does.
  None,
  /// A table, its decorations filling only `grid` and its columns' backgrounds its cells.
  Table {
    /// The grid's layout, at the table's location moved by `grid_offset`, placed in the grids of
    /// the table's fragments stitched together.
    grid: StitchedFragment,
    /// The grid's top-left in the table's border box.
    grid_offset: Point<f32>,
    /// Whether the table paints its own border.
    paints_border: bool,
    /// The column backgrounds, columns first and their groups after them in paint order.
    columns: Vec<ColumnBackground<'a>>,
  },
  /// A row or row group: its shadows, and its background into each of its cells.
  Part {
    /// The cells under it, relative to it.
    cells: Vec<CellBackground>,
  },
  /// A cell: its decorations, its border only when the table does not collapse it.
  Cell {
    /// Whether the cell paints its own border.
    paints_border: bool,
    /// What its decorations stay inside, relative to it, when they would cover collapsed borders.
    clip: Option<CellArea>,
  },
}

impl<'a> TableDecorations<'a> {
  /// Whether a table part leaves its entire decoration phase to the collapsed grid.
  pub(crate) fn is_empty_for(node: BoxRef<'_>) -> bool {
    let style = &node.context.style;
    match style.base_data.display {
      Display::TableCell if node.context.collapsed_borders => {
        if node.has_layer()
          || node
            .ancestors()
            .take(2)
            .any(|ancestor| ancestor.has_layer())
        {
          return false;
        }
      }
      Display::TableHeaderGroup
      | Display::TableRowGroup
      | Display::TableFooterGroup
      | Display::TableRow => {}
      _ => return false,
    }
    style.misc1_data.box_shadow.is_none() && !node.has_background()
  }

  /// How the box `paint` paints its decorations.
  pub fn of(boxes: &'a Boxes, results: &LayoutResults, paint: &NodePaint) -> Result<Self> {
    let node = paint.resolve(boxes);
    if !matches!(
      node.context.style.base_data.display,
      Display::Table
        | Display::InlineTable
        | Display::TableHeaderGroup
        | Display::TableRowGroup
        | Display::TableFooterGroup
        | Display::TableRow
        | Display::TableCell
        | Display::TableColumn
        | Display::TableColumnGroup
    ) {
      return Ok(Self::None);
    }
    Self::of_table(boxes, results, paint)
  }

  #[cfg_attr(target_arch = "wasm32", inline(never))]
  fn of_table(boxes: &'a Boxes, results: &LayoutResults, paint: &NodePaint) -> Result<Self> {
    let NodePaint {
      node_id,
      fragment_index,
      ..
    } = *paint;
    let node = paint.resolve(boxes);

    Ok(match node.context.style.base_data.display {
      Display::Table | Display::InlineTable => {
        let Some(fragment) = results.table_fragment(node_id, fragment_index) else {
          return Ok(Self::None);
        };
        let layout = paint.layout(results)?;
        let (grid_offset, grid_size) = fragment.grid_rect;

        Self::Table {
          grid: results.stitched_table_grid(
            node_id,
            fragment_index,
            ComputedLayout {
              location: layout.location
                + Point {
                  x: 0.0,
                  y: grid_offset,
                },
              size: Size {
                width: layout.size.width,
                height: grid_size,
              },
              ..layout
            },
          )?,
          grid_offset: Point {
            x: 0.0,
            y: grid_offset,
          },
          paints_border: !node.context.collapsed_borders,
          columns: column_backgrounds(node, paint, results, fragment)?,
        }
      }
      Display::TableHeaderGroup
      | Display::TableRowGroup
      | Display::TableFooterGroup
      | Display::TableRow
        if !node.has_background() =>
      {
        Self::Part { cells: Vec::new() }
      }
      Display::TableHeaderGroup | Display::TableRowGroup | Display::TableFooterGroup => {
        let mut cells = Vec::new();

        for row_node in results.children_in(node, fragment_index, |_| fragment_index) {
          let Some(row_fragment) = results.fragment_in(row_node.id, fragment_index) else {
            continue;
          };
          let row_layout = results.fragment_layout(row_node.id, row_fragment)?;

          collect_cells(
            row_node,
            results,
            row_fragment,
            (
              row_layout.location,
              row_node
                .paint_layout(paint.paint_offset, row_layout)
                .location,
            ),
            node.has_layer() || row_node.has_layer(),
            |_| true,
            |_, cell| cells.push(cell),
          )?;
        }

        Self::Part {
          cells: part_backgrounds(
            results.fragment_layout(node_id, fragment_index)?.size,
            cells,
          ),
        }
      }
      Display::TableRow => {
        let mut cells = Vec::new();
        let section_has_layer = node.parent().is_some_and(|section| section.has_layer());

        collect_cells(
          node,
          results,
          fragment_index,
          (Point::ZERO, paint.paint_offset),
          section_has_layer || node.has_layer(),
          |_| true,
          |_, cell| cells.push(cell),
        )?;
        Self::Part {
          cells: part_backgrounds(
            results.fragment_layout(node_id, fragment_index)?.size,
            cells,
          ),
        }
      }
      Display::TableCell => {
        let ancestor_has_layer = node
          .ancestors()
          .take(2)
          .any(|ancestor| ancestor.has_layer());
        let layout = paint.layout(results)?;

        Self::Cell {
          paints_border: !node.context.collapsed_borders,
          clip: node.background_clip(
            CellArea {
              offset: Point::ZERO,
              size: layout.size,
            },
            || layout,
            ancestor_has_layer,
          ),
        }
      }
      _ => Self::None,
    })
  }
}

/// The backgrounds a part of `size` paints into `cells`.
fn part_backgrounds(size: Size<f32>, cells: Vec<CellBackground>) -> Vec<CellBackground> {
  let part = CellArea {
    offset: Point::ZERO,
    size,
  };

  cells.into_iter().map(|cell| cell.under(part)).collect()
}

/// The visible cells of `row`'s fragment `row_fragment_index` that `includes`, at `offset`.
#[allow(clippy::too_many_arguments)]
fn collect_cells(
  row: BoxRef<'_>,
  results: &LayoutResults,
  row_fragment_index: usize,
  (offset, row_origin): (Point<f32>, Point<f32>),
  parent_has_layer: bool,
  includes: impl Fn(BoxId) -> bool,
  mut push: impl FnMut(BoxId, CellBackground),
) -> Result<()> {
  for cell_node in results.children_of(row) {
    if results.is_hidden_for_paint(cell_node.id) || !includes(cell_node.id) {
      continue;
    }
    if cell_node.context.style.base_data.display != Display::TableCell
      || !cell_node.context.style.is_visible()
    {
      continue;
    }

    let Some(cell_fragment) = results.fragment_in(cell_node.id, row_fragment_index) else {
      continue;
    };
    let layout = results.fragment_layout(cell_node.id, cell_fragment)?;
    let area = CellArea {
      offset: offset + layout.location,
      size: layout.size,
    };

    push(
      cell_node.id,
      CellBackground {
        cell: cell_node
          .background_clip(
            area,
            || cell_node.paint_layout(row_origin, layout),
            parent_has_layer,
          )
          .unwrap_or(area),
        area,
      },
    );
  }

  Ok(())
}

/// Blink's `TablePainter::PaintBoxDecorationBackground` for `<col>` and `<colgroup>`: each one with
/// a background, over the union of the table's sections, into the cells in its columns.
fn column_backgrounds<'a>(
  table: BoxRef<'a>,
  paint: &NodePaint,
  results: &LayoutResults,
  fragment: &TableFragment,
) -> Result<Vec<ColumnBackground<'a>>> {
  let table_fragment_index = paint.fragment_index;
  let mut backgrounds = Vec::new();
  // Each column's backgrounds, its own and its group's.
  let mut covering: Vec<Vec<usize>> = Vec::new();
  let (columns_origin, columns_size) = fragment.columns_rect;

  for geometry in &fragment.columns {
    let column = table.boxes().get(geometry.node);

    if !column.has_background() {
      continue;
    }

    let x = if fragment.rtl {
      columns_size.width - geometry.inline_offset - geometry.inline_size
    } else {
      geometry.inline_offset
    };
    let area = CellArea {
      offset: Point {
        x: columns_origin.x + x,
        y: columns_origin.y,
      },
      size: Size {
        width: geometry.inline_size,
        height: columns_size.height,
      },
    };
    let end = geometry.start_column + geometry.span;

    if covering.len() < end {
      covering.resize_with(end, Vec::new);
    }
    for covered in &mut covering[geometry.start_column..end] {
      covered.push(backgrounds.len());
    }
    backgrounds.push((
      area,
      ColumnBackground {
        node: column,
        cells: Vec::new(),
      },
    ));
  }

  if backgrounds.is_empty() {
    return Ok(Vec::new());
  }

  let covering_of = |cell| {
    table
      .table_cell_column(cell)
      .and_then(|index| covering.get(index))
      .filter(|covered| !covered.is_empty())
  };
  let mut cells = Vec::new();

  for section_node in results.children_of(table) {
    if !fragment.sections.contains(&section_node.id) {
      continue;
    }
    let Some(section_fragment) = results.fragment_in(section_node.id, table_fragment_index) else {
      continue;
    };
    #[cfg(test)]
    COLUMN_BACKGROUND_SECTION_VISITS.set(COLUMN_BACKGROUND_SECTION_VISITS.get() + 1);

    let section_layout = results.fragment_layout(section_node.id, section_fragment)?;
    let origin = section_node
      .paint_layout(paint.paint_offset, section_layout)
      .location;

    for row_node in results.children_in(section_node, section_fragment, |_| section_fragment) {
      let Some(row_fragment) = results.fragment_in(row_node.id, section_fragment) else {
        continue;
      };
      let row_layout = results.fragment_layout(row_node.id, row_fragment)?;

      collect_cells(
        row_node,
        results,
        row_fragment,
        (
          section_layout.location + row_layout.location,
          row_node.paint_layout(origin, row_layout).location,
        ),
        section_node.has_layer() || row_node.has_layer(),
        |cell| covering_of(cell).is_some(),
        |cell, background| cells.push((cell, background)),
      )?;
    }
  }

  for (cell, background) in cells {
    for &index in covering_of(cell).into_iter().flatten() {
      let (area, column) = &mut backgrounds[index];

      column.cells.push(background.under(*area));
    }
  }

  Ok(backgrounds.into_iter().map(|(_, column)| column).collect())
}

#[cfg(test)]
thread_local! {
  pub(crate) static COLUMN_BACKGROUND_SECTION_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl LayoutBox {
  /// Whether the box paints in a layer of its own, as Blink's `LayoutObject::HasLayer`.
  fn has_layer(&self) -> bool {
    let style = &self.context.style;

    style.participates_in_positioned_paint_bucket(false) || style.creates_stacking_context(false)
  }

  /// Blink's `TableCellBackgroundClipper`.
  fn background_clip(
    &self,
    area: CellArea,
    layout: impl FnOnce() -> ComputedLayout,
    ancestor_has_layer: bool,
  ) -> Option<CellArea> {
    if !self.context.collapsed_borders || !(ancestor_has_layer || self.has_layer()) {
      return None;
    }

    let layout = layout();
    let border = layout.border;
    let clip = snapped_rect(
      layout.location,
      border.left,
      border.top,
      (area.size.width - border.left - border.right).max(0.0),
      (area.size.height - border.top - border.bottom).max(0.0),
    );

    Some(CellArea {
      offset: area.offset
        + Point {
          x: clip.left,
          y: clip.top,
        },
      size: Size {
        width: clip.right - clip.left,
        height: clip.bottom - clip.top,
      },
    })
  }

  /// Whether the box has a background colour or image to paint.
  fn has_background(&self) -> bool {
    let background = &self.context.style.background_data;

    !background
      .background_color
      .resolve(self.context.current_color())
      .is_fully_transparent()
      || background.background_image.is_some()
  }
}

/// One edge of a table's collapsed-border grid and what paints it, Blink's `TableCollapsedEdge`.
#[derive(Clone, Copy)]
struct CollapsedEdge<'b> {
  borders: &'b TableBorders,
  /// The edge's index, or `None` past either end of the grid.
  index: Option<usize>,
  width: LayoutUnit,
  style: BorderStyle,
}

impl<'b> CollapsedEdge<'b> {
  #[cfg_attr(target_arch = "wasm32", inline(never))]
  #[cfg_attr(not(target_arch = "wasm32"), inline)]
  fn new(borders: &'b TableBorders, index: Option<usize>) -> Self {
    let index = index.filter(|index| *index < borders.edge_count());

    let (width, style) = index.map_or((LayoutUnit::ZERO, BorderStyle::None), |index| {
      borders.border_metrics(index)
    });

    Self {
      borders,
      index,
      width,
      style,
    }
  }

  /// The edge `offset` edges past this one.
  #[cfg_attr(not(target_arch = "wasm32"), inline(always))]
  fn offset(&self, offset: isize) -> Self {
    let index = self
      .index
      .and_then(|index| index.checked_add_signed(offset));

    Self::new(self.borders, index)
  }

  fn can_paint(&self) -> bool {
    self.index.is_some() && self.style.is_rendered() && self.width != LayoutUnit::ZERO
  }

  #[cfg_attr(not(target_arch = "wasm32"), inline)]
  fn box_order(&self) -> u32 {
    self
      .index
      .map_or(0, |index| self.borders.edge(index).box_order)
  }

  /// Whether the edge runs along a row line rather than a column line.
  fn is_inline_axis(&self, index: usize) -> bool {
    !(index % self.borders.edges_per_row).is_multiple_of(2)
  }

  /// Blink's `TableCollapsedEdge::CompareForPaint`: which of two edges paints the joint they
  /// meet at, -1 when `rhs` does, 1 when `lhs` does, 0 for neither.
  fn compare_for_paint(lhs: &Self, rhs: &Self) -> i8 {
    if lhs.index == rhs.index {
      return 0;
    }
    match (lhs.can_paint(), rhs.can_paint()) {
      (true, true) => {
        if lhs.width != rhs.width {
          return if lhs.width > rhs.width { 1 } else { -1 };
        }
        if lhs.style == rhs.style {
          // The box visited earlier wins, as Blink's `CompareBoxOrder` has it.
          return match lhs.box_order().cmp(&rhs.box_order()) {
            std::cmp::Ordering::Less => 1,
            std::cmp::Ordering::Greater => -1,
            std::cmp::Ordering::Equal => 0,
          };
        }
        if rhs.style == BorderStyle::Hidden {
          return 1;
        }
        if lhs.style == BorderStyle::Hidden {
          return -1;
        }
        if style_rank(lhs.style) > style_rank(rhs.style) {
          1
        } else {
          -1
        }
      }
      (false, false) => 0,
      (false, true) => -1,
      (true, false) => 1,
    }
  }
}

/// The joints at the start and end of one edge, Blink's `ComputeEdgeJoints`: how far each joint
/// reaches across the edge, and whether the edge fills it.
struct EdgeJoints {
  start: (LayoutUnit, LayoutUnit),
  end: (LayoutUnit, LayoutUnit),
  start_wins: bool,
  end_wins: bool,
}

impl EdgeJoints {
  fn of(edge: &CollapsedEdge<'_>, index: usize, over_boundary: bool, under_boundary: bool) -> Self {
    let per_row = edge.borders.edges_per_row as isize;
    let inline = edge.is_inline_axis(index);
    let empty = CollapsedEdge::new(edge.borders, None);
    // Each joint's size is (inline, block).
    let joint = |before: CollapsedEdge<'_>,
                 after: CollapsedEdge<'_>,
                 over: CollapsedEdge<'_>,
                 under: CollapsedEdge<'_>,
                 drops_block: bool| {
      let inline_compare = CollapsedEdge::compare_for_paint(&before, &after);
      let block = if drops_block {
        LayoutUnit::ZERO
      } else if inline_compare == 1 {
        before.width
      } else {
        after.width
      };
      let block_compare = CollapsedEdge::compare_for_paint(&over, &under);
      let inline_size = if block_compare == 1 {
        over.width
      } else {
        under.width
      };
      let inline_vs_block = CollapsedEdge::compare_for_paint(
        if inline_compare == 1 { &before } else { &after },
        if block_compare == 1 { &over } else { &under },
      );

      (
        (inline_size, block),
        inline_compare,
        block_compare,
        inline_vs_block,
      )
    };

    // The joint at the start, then the one at the end.
    let (start, inline_compare, block_compare, inline_vs_block) = if inline {
      joint(
        edge.offset(-2),
        edge.offset(0),
        if over_boundary {
          empty
        } else {
          edge.offset(-(per_row + 1))
        },
        if under_boundary {
          empty
        } else {
          edge.offset(-1)
        },
        over_boundary || under_boundary,
      )
    } else {
      joint(
        edge.offset(-1),
        edge.offset(1),
        if over_boundary {
          empty
        } else {
          edge.offset(-per_row)
        },
        edge.offset(0),
        over_boundary,
      )
    };
    let start_wins = if inline {
      inline_vs_block != -1 && inline_compare != 1
    } else {
      inline_vs_block != 1 && block_compare != 1
    };
    let (end, inline_compare, block_compare, inline_vs_block) = if inline {
      joint(
        edge.offset(0),
        edge.offset(2),
        if over_boundary {
          empty
        } else {
          edge.offset(-(per_row - 1))
        },
        if under_boundary {
          empty
        } else {
          edge.offset(1)
        },
        over_boundary || under_boundary,
      )
    } else {
      joint(
        edge.offset(per_row - 1),
        edge.offset(per_row + 1),
        edge.offset(0),
        if under_boundary {
          empty
        } else {
          edge.offset(per_row)
        },
        under_boundary,
      )
    };
    let end_wins = if inline {
      inline_vs_block != -1 && inline_compare != -1
    } else {
      inline_vs_block != 1 && block_compare != -1
    };

    Self {
      start,
      end,
      start_wins,
      end_wins,
    }
  }
}

/// Blink's `TablePainter::PaintCollapsedBorders`, only the rows near `visible` painting. An
/// anonymous table paints them too unless hidden.
pub fn paint_collapsed_borders(
  table: BoxRef<'_>,
  results: &LayoutResults,
  paint: &NodePaint,
  transform: Affine,
  visible: Option<(f32, f32)>,
  device: &mut dyn PaintDevice,
) -> Result<()> {
  let NodePaint {
    node_id,
    fragment_index,
    paint_offset,
    ..
  } = *paint;
  let Some(fragment) = results.table_fragment(node_id, fragment_index) else {
    return Ok(());
  };
  let Some(borders) = table
    .table_borders()
    .filter(|borders| borders.edges_per_row != 0 && table.context.style.is_visible())
  else {
    return Ok(());
  };

  device.set_role(PaintRole::Border);

  let per_row = borders.edges_per_row;
  // The last row each section painted, so the next does not paint its inline edges again.
  let mut previous_painted_row = None;

  for &section in &fragment.sections {
    let Some(section_fragment) = results.fragment_in(section, fragment_index) else {
      continue;
    };
    let Some(slice) = results.section_slice(section, section_fragment) else {
      continue;
    };
    let start_row = slice.start_row();
    let row_offsets = slice.edges();
    let section_layout = results.fragment_layout(section, section_fragment)?;
    let section_width = LayoutUnit::from_float(section_layout.size.width);
    let rows = visible.map_or(0..row_offsets.len(), |(top, bottom)| {
      let reach = borders.max_border_width;
      let section_top = LayoutUnit::from_float(section_layout.location.y);
      let top = LayoutUnit::from_float(top) - section_top - reach;
      let bottom = LayoutUnit::from_float(bottom) - section_top + reach;
      // The row above the first edge in view runs its column lines into view.
      let first = row_offsets
        .partition_point(|offset| *offset < top)
        .saturating_sub(1);

      first..row_offsets.partition_point(|offset| *offset <= bottom)
    });
    let edges = (start_row + rows.start..start_row + rows.end).flat_map(|row| {
      borders
        .set_edges(row)
        .into_iter()
        .map(move |column| row * per_row + column)
    });

    for index in edges {
      let edge = CollapsedEdge::new(borders, Some(index));
      let table_row = index / per_row;
      let table_column = index % per_row / 2;
      let fragment_row = table_row - start_row;

      if !edge.can_paint() {
        continue;
      }

      let row_start = row_offsets[fragment_row];
      let Some(&column_start) = fragment.column_edges.get(table_column) else {
        continue;
      };
      let inline_axis = edge.is_inline_axis(index);
      let joints = EdgeJoints::of(&edge, index, false, false);
      let (mut inline_start, mut block_start, mut inline_size, mut block_size);

      if inline_axis {
        if previous_painted_row == Some(table_row) {
          continue;
        }
        let Some(&column_end) = fragment.column_edges.get(table_column + 1) else {
          continue;
        };

        inline_start = column_start;
        inline_size = column_end - column_start;
        block_start = row_start - edge.width / 2;
        block_size = edge.width;
        if joints.start_wins {
          inline_start -= joints.start.0 / 2;
          inline_size += joints.start.0 / 2;
        } else {
          inline_start += joints.start.0 / 2;
          inline_size -= joints.start.0 / 2;
        }
        if joints.end_wins {
          inline_size += joints.end.0 / 2;
        } else {
          inline_size -= joints.end.0 / 2;
        }
      } else {
        // A column line runs only to the last row of the section.
        if fragment_row + 1 >= row_offsets.len() {
          continue;
        }

        block_start = row_start;
        block_size = row_offsets[fragment_row + 1] - row_start;
        inline_start = column_start - edge.width / 2;
        inline_size = edge.width;
        if joints.start_wins {
          block_start -= joints.start.1 / 2;
          block_size += joints.start.1 / 2;
        } else {
          block_start += joints.start.1 / 2;
          block_size -= joints.start.1 / 2;
        }
        if joints.end_wins {
          block_size += joints.end.1 / 2;
        } else {
          block_size -= joints.end.1 / 2;
        }
      }

      let x = if fragment.rtl {
        section_width - inline_start - inline_size
      } else {
        inline_start
      };
      let rect = snapped_rect(
        paint_offset,
        section_layout.location.x + x.to_float(),
        section_layout.location.y + block_start.to_float(),
        inline_size.to_float(),
        block_size.to_float(),
      );
      let side = if inline_axis {
        BorderSide::Top
      } else {
        BorderSide::Left
      };

      BoxSide { side, rect }.paint(
        borders.border_color(index),
        edge.style,
        [0, 0],
        transform,
        device,
      );
    }
    previous_painted_row = Some(start_row + row_offsets.len() - 1);
  }

  Ok(())
}

/// Blink's `ToPixelSnappedRect` of a rectangle at `paint_offset` plus `(x, y)`, back relative to
/// `paint_offset`.
fn snapped_rect(paint_offset: Point<f32>, x: f32, y: f32, width: f32, height: f32) -> Rect<f32> {
  let (x, y) = (paint_offset.x + x, paint_offset.y + y);
  let left = x.round();
  let top = y.round();

  Rect {
    left: left - paint_offset.x,
    top: top - paint_offset.y,
    right: (x + width).round().max(left) - paint_offset.x,
    bottom: (y + height).round().max(top) - paint_offset.y,
  }
}
