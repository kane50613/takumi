//! The inline size of a table and its columns, as Blink's
//! [`TableLayoutAlgorithm`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/table/table_layout_algorithm.cc)
//! computes them, under the notice in LICENSE-CHROMIUM.

use std::{hash::BuildHasher, rc::Rc};

use rustc_hash::FxBuildHasher;

use crate::{
  layout::{
    constraint_space::{CacheSlot, ConstraintSpace},
    length_utils::LengthResolver,
    min_max_sizes::{MinMaxSizes, MinMaxSizesResult, SizeType},
    table::{
      TableLayoutAlgorithm,
      columns::{
        CellInlineConstraint, ColspanCell, ColumnConstraints, ColumnLocation, TABLE_MAX_INLINE_SIZE,
      },
      structure::{CellPart, TableChild},
    },
    tree::{BoxFlags, BoxId},
  },
  layout_unit::LayoutUnit,
  style::{Display, Length, Size as StyleSize},
};

#[derive(Clone, Copy)]
struct MeasuredCell {
  slot: BoxId,
  node: BoxId,
  sizes: MinMaxSizes,
}

impl TableLayoutAlgorithm<'_, '_> {
  /// A table inside a cell, flex item or grid item cannot widen itself for a column percentage.
  /// An atomic inline starts a separate layout subtree.
  pub(super) fn allows_intrinsic_column_percentages(&self) -> bool {
    let mut node = self.frame.tree.layout_box(self.frame.node);

    while !node.flags.contains(BoxFlags::ATOMIC_INLINE)
      && let Some(parent) = node.layout_parent()
    {
      let display = parent.context.style.base_data.display;

      if display == Display::TableCell || display.is_flex() || display.is_grid() {
        return false;
      }
      node = parent;
    }
    true
  }

  /// Blink's `ComputeMinMaxSizes`.
  pub(crate) fn compute_min_max_sizes(mut self) -> MinMaxSizesResult {
    let columns = self.column_constraints();
    let undistributable =
      columns.undistributable_space(self.inline_border_padding(), self.spacing.0);
    let min_caption = self.min_caption_inline_size();
    let style = &self.frame.tree.layout_box(self.frame.node).context.style;
    let allows_percentages =
      self.allows_intrinsic_column_percentages() && style.box_data.width != StyleSize::MaxContent;
    let (grid_min, grid_max) =
      columns.grid_inline_min_max(undistributable, self.is_fixed_layout, allows_percentages);
    let mut sizes = MinMaxSizes {
      min_size: grid_min.max(min_caption),
      max_size: grid_max.max(min_caption),
    };

    if self.is_fixed_layout
      && matches!(
        style.box_data.width.as_length(),
        Some(Length::Percentage(_))
      )
    {
      sizes.max_size = TABLE_MAX_INLINE_SIZE;
    }
    sizes.max_size = sizes.max_size.max(sizes.min_size);

    MinMaxSizesResult::new(sizes, false)
  }

  pub(super) fn inline_border_padding(&self) -> LayoutUnit {
    self.border_padding.left + self.border_padding.right
  }

  /// Blink's `TableNode::GetColumnConstraints`, measured once per layout tree.
  pub(super) fn column_constraints(&mut self) -> Rc<ColumnConstraints> {
    if let Some(columns) = self.frame.tree.table_column_constraints(self.frame.node) {
      return columns;
    }

    let columns = Rc::new(self.compute_column_constraints());

    self
      .frame
      .tree
      .set_table_column_constraints(self.frame.node, Rc::clone(&columns));
    columns
  }

  /// Blink's `ComputeColumnConstraints`.
  pub(super) fn compute_column_constraints(&mut self) -> ColumnConstraints {
    let structure = self.structure;
    let table = self.frame.tree.layout_box(self.frame.node);
    let mut columns =
      ColumnConstraints::of_column_elements(table, &structure.columns, self.is_fixed_layout);
    let mut cells: Vec<Option<CellInlineConstraint>> = Vec::new();
    let mut colspan_cells = Vec::new();
    let mut is_first_section = true;

    for section in &structure.sections {
      if section.rows.is_empty() {
        continue;
      }
      // Keep one candidate per shared cell. A collision only costs another measurement.
      let count = section
        .rows
        .iter()
        .filter(|row| Rc::strong_count(&row.cells) > 1)
        .map(|row| row.cells.len())
        .sum();
      let mut measured = vec![None; count];
      for (row_index, row) in section.rows.iter().enumerate() {
        for slot in row.cells.iter() {
          let cell = row.instance(slot);
          let ignored = self.is_fixed_layout && (!is_first_section || row_index != 0);
          let max_column = if self.is_fixed_layout {
            cell.column + cell.colspan
          } else {
            cell.column + 1
          };

          if max_column > cells.len() {
            cells.resize(max_column, None);
          }
          if ignored {
            continue;
          }

          let template = (Rc::strong_count(&row.cells) > 1).then_some(slot.node);
          let constraint = self.cell_inline_constraint(&cell, template, &mut measured);

          if cell.colspan == 1 {
            match &mut cells[cell.column] {
              Some(merged) => merged.encompass(&constraint),
              slot @ None => *slot = Some(constraint),
            }
          } else {
            colspan_cells.push(ColspanCell {
              constraint,
              start_column: cell.column,
              span: cell.colspan,
            });
          }
        }
      }
      is_first_section = false;
    }

    columns.apply_cell_constraints(&cells, self.spacing.0, self.is_fixed_layout, colspan_cells);
    columns
  }

  /// Blink's `CreateCellInlineConstraint` with the cell's padding measured against an indefinite
  /// size, as Blink's `CellPaddingForMeasure` measures it.
  fn cell_inline_constraint(
    &mut self,
    cell: &CellPart,
    template: Option<BoxId>,
    measured: &mut [Option<MeasuredCell>],
  ) -> CellInlineConstraint {
    let render_node = self.frame.tree.layout_box(cell.node);
    let padding = self.frame.tree.padding(cell.node, None);
    let border_padding = cell.borders.left + cell.borders.right + padding.left + padding.right;
    let tree = &mut *self.frame.tree;

    CellInlineConstraint::of(
      &render_node.context.style,
      render_node.context.zoom(),
      self.is_fixed_layout,
      border_padding,
      || {
        let mut space = ConstraintSpace::new(None, tree.layout_style(cell.node).direction);

        space.is_new_formatting_context = true;
        space.is_table_cell = true;
        space.cache_slot = CacheSlot::Measure;

        if !tree.begin_layout_call() {
          return (LayoutUnit::ZERO, LayoutUnit::ZERO);
        }
        let candidate = template.and_then(|slot| {
          let text = render_node.get().own_text()?;
          let hash = FxBuildHasher.hash_one((slot, text)) as usize;
          let index = hash % measured.len();
          Some((slot, text, index))
        });
        if let Some((slot, text, index)) = candidate
          && let Some(previous) = measured[index]
          && previous.slot == slot
          && tree.layout_box(previous.node).get().own_text() == Some(text)
          && let Some(line) = tree
            .node_state(previous.node)
            .inline_data
            .for_cell(render_node)
        {
          tree.node_state_mut(cell.node).inline_data = line;
          return (previous.sizes.min_size, previous.sizes.max_size);
        }
        let sizes = tree
          .compute_min_max_sizes(cell.node, &space, SizeType::Intrinsic)
          .sizes;
        tree.measure_cell_text(cell.node);
        if let Some((slot, _, index)) = candidate {
          measured[index] = Some(MeasuredCell {
            slot,
            node: cell.node,
            sizes,
          });
        }
        #[cfg(feature = "fragmentation")]
        tree.release_unplaced_batch();

        (sizes.min_size, sizes.max_size)
      },
    )
  }

  /// Blink's `ComputeCaptionConstraint`: the widest caption's min-content contribution with its
  /// margins, which the table is no narrower than.
  pub(super) fn min_caption_inline_size(&mut self) -> LayoutUnit {
    let structure = self.structure;
    let mut min_size = LayoutUnit::ZERO;

    for &(caption, child) in &structure.children {
      if matches!(child, TableChild::Section(_)) {
        continue;
      }

      let tree = &mut *self.frame.tree;
      let mut space = ConstraintSpace::new(None, tree.layout_style(caption).direction);

      space.is_new_formatting_context = true;
      space.percentage_resolution_block_size = self.frame.space.percentage_resolution_block_size;
      space.cache_slot = CacheSlot::Measure;

      let contribution = tree.min_and_max_content_contribution(caption, &space).sizes;
      let margins = tree.margins(caption, self.frame.space.percentage_resolution_inline_size);

      min_size = min_size.max(contribution.min_size + margins.left + margins.right);
    }
    min_size
  }

  /// Blink's `ComputeTableInlineSize`: the width its columns take once the collapsed ones drop
  /// out, at least its widest caption.
  pub(super) fn table_inline_size(
    &self,
    columns: &ColumnConstraints,
    undistributable: LayoutUnit,
    min_caption: LayoutUnit,
  ) -> LayoutUnit {
    let assignable = self.assignable_inline_size(columns, undistributable, min_caption);
    let column_sizes = columns.sizes(assignable, self.is_fixed_layout);
    let (locations, _) = columns.locations(&column_sizes, self.spacing.0, true);

    if locations.is_empty() {
      return self.empty_table_inline_size(assignable, undistributable, min_caption);
    }

    self.size_from_columns(&locations).max(min_caption)
  }

  /// Blink's `ComputeAssignableTableInlineSize`: the used width of the table, at least its
  /// widest caption, less the space no column takes.
  pub(super) fn assignable_inline_size(
    &self,
    columns: &ColumnConstraints,
    undistributable: LayoutUnit,
    min_caption: LayoutUnit,
  ) -> LayoutUnit {
    if self.frame.space.is_fixed_inline_size {
      return (self.frame.space.inline_size() - undistributable).clamp_negative_to_zero();
    }

    let allows_percentages = self
      .frame
      .tree
      .layout_box(self.frame.node)
      .context
      .style
      .box_data
      .width
      != StyleSize::MaxContent;
    let (min_size, max_size) =
      columns.grid_inline_min_max(undistributable, self.is_fixed_layout, allows_percentages);
    let used = self
      .used_inline_size(MinMaxSizes { min_size, max_size })
      .max(min_caption);

    used - undistributable
  }

  /// Blink's `ComputeUsedInlineSizeForTableFragment`: the table's inline size with its content
  /// sized as its grid, `grid_min_max`.
  pub(super) fn used_inline_size(&self, grid_min_max: MinMaxSizes) -> LayoutUnit {
    let style = &self.frame.style;
    let resolver = LengthResolver::new(self.frame.space, style);

    resolver.inline_size_for_fragment_ignoring_fixed(&mut |size_type| {
      if let (Some(aspect_ratio), SizeType::Content) = (resolver.aspect_ratio(), size_type)
        && let Some(block_size) = resolver.block_size_for_fragment(None, None)
      {
        let inline_size = aspect_ratio.inline_size(block_size);

        return MinMaxSizesResult::new(MinMaxSizes::both(inline_size), false);
      }

      MinMaxSizesResult::new(grid_min_max, false)
    })
  }

  /// Blink's `ComputeEmptyTableInlineSize`.
  pub(super) fn empty_table_inline_size(
    &self,
    assignable: LayoutUnit,
    undistributable: LayoutUnit,
    min_caption: LayoutUnit,
  ) -> LayoutUnit {
    let style = &self.frame.tree.layout_box(self.frame.node).context.style;

    if self.frame.space.is_fixed_inline_size
      || !style.box_data.width.is_auto()
      || !style.box_data.min_width.is_auto()
    {
      return assignable + undistributable;
    }
    if min_caption > LayoutUnit::ZERO {
      return min_caption.max(self.inline_border_padding());
    }
    if self.structure.borders.is_collapsed {
      return LayoutUnit::ZERO;
    }

    assignable + self.inline_border_padding()
  }

  /// Blink's `ComputeTableSizeFromColumns`.
  pub(super) fn size_from_columns(&self, locations: &[ColumnLocation]) -> LayoutUnit {
    locations.last().map_or(LayoutUnit::ZERO, |last| {
      last.offset + last.size + self.inline_border_padding() + self.spacing.0
    })
  }
}
