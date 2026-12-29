//! Blink's [`GridLayoutAlgorithm`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/grid/grid_layout_algorithm.cc)
//! and the [`grid_layout_utils`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/grid/grid_layout_utils.cc)
//! it runs, in a horizontal writing mode, without `grid-lanes`, gap decorations, `reading-flow`,
//! scrollbars, size containment, or `last baseline`. Every item lies parallel to its grid, and a
//! root grid sizes the tracks of the subgrids in it, which lay their items out in them.
//!
//! Follows Blink under the notice in LICENSE-CHROMIUM.

#[cfg(feature = "fragmentation")]
mod fragmentation;

mod baselines;
mod track_geometry;

use super::layout_grid::LayoutGrid;
use std::{
  mem::{swap, take},
  rc::Rc,
};

#[cfg(feature = "fragmentation")]
pub(crate) use fragmentation::GridBreakTokenData;
#[cfg(feature = "fragmentation")]
use fragmentation::GridFragmentation;

#[cfg(feature = "fragmentation")]
use crate::layout::{
  box_fragment_builder::BoxFragmentBuilder,
  fragmentation_utils::setup_fragment_builder_for_fragmentation,
};

use crate::{
  geometry::{Point, Size},
  layout::{
    constraint_space::{CacheSlot, ConstraintSpace},
    fragmentation_layout_input::FragmentationLayoutInput,
    grid::{
      grid_area::{GridArea, GridSpan},
      grid_data::GridLayoutData,
      grid_item::{AxisEdge, GridItemData, GridItemIndices, GridItems},
      grid_line_resolver::GridLineResolver,
      grid_placement::{GridPlacement, GridPlacementData},
      grid_sizing_tree::{
        GridLayoutSubtree, GridLayoutTree, GridSizingTree, GridTreeNode, SubgriddedItemData,
      },
      grid_style::{GridStyle, GridTrackSizingDirection, RepeatType},
      grid_track_collection::{GridRangeBuilder, GridTrackCollection},
      grid_track_sizing_algorithm::{
        GridItemContributionType, GridTrackSizingAlgorithm, SizingConstraint, calculate_gutter_size,
      },
    },
    layout_result::{
      FragmentContent, LayoutResult, LogicalStaticPosition, OutOfFlowCandidate, PlacedChild,
    },
    layout_style::{LayoutLength, LayoutStyle},
    length_utils::{FitContentMode, LengthResolver, child_available_size, margins_for},
    logical_rect::{
      AvailableLogicalSize, LogicalBoxStrut, LogicalOffset, LogicalRect, LogicalSize,
    },
    min_max_sizes::{MinMaxSizes, MinMaxSizesResult},
    out_of_flow::{ContainingBlock, ContainingBlockClaims},
    relative_utils::compute_relative_offset,
    tree::{BoxId, LayoutTree},
    widget::default_checkable_size,
  },
  layout_unit::LayoutUnit,
  style::{Direction, Display, Position},
};

use GridTrackSizingDirection::{ForColumns, ForRows};
use baselines::{
  GridBaselineAccumulator, extra_margin_for_baseline, first_baseline_or_synthesize, item_baseline,
  set_track_baseline, synthesized_baseline, track_baseline,
};
pub(crate) use track_geometry::GridGeometry;
use track_geometry::{
  alignment_offset_for_out_of_flow, compute_out_of_flow_item_containing_rect, logical_rect,
};

/// What Blink's `ComputeGridGeometry` hands `PlaceGridItems`: the grid's items, its tracks, which
/// fragmentation moves, and the finalized layout subtree its subgrids lay out in.
#[derive(Clone, PartialEq)]
struct GridLayoutState {
  grid_items: GridItems,
  layout_subtree: GridLayoutSubtree,
  geometry: Rc<GridGeometry>,
}

impl GridLayoutState {
  fn item_layout_subtrees(&self) -> impl Iterator<Item = Option<GridLayoutSubtree>> + '_ {
    let mut children = self.layout_subtree.children();
    self.grid_items.iter().map(move |item| {
      if item.is_subgrid() {
        children.next()
      } else {
        None
      }
    })
  }
}

/// Blink's `SubgriddedAreaInParent`: the area of `subgrid` in its parent's lines in the axes it
/// subgrids, the other axes indefinite.
fn subgridded_area_in_parent(subgrid: &GridItemData) -> GridArea {
  let mut area = subgrid.resolved_position;

  if !subgrid.has_subgridded_columns {
    area.columns = GridSpan::indefinite(1);
  }
  if !subgrid.has_subgridded_rows {
    area.rows = GridSpan::indefinite(1);
  }
  area
}

/// A change in inherited tracks invalidates all enclosing intrinsic measurements.
fn invalidate_sizes(
  tree: &mut LayoutTree<'_>,
  sizing: &GridSizingTree,
  index: usize,
  axis: GridTrackSizingDirection,
) -> bool {
  let mut dirty = false;
  for child in sizing.children(index) {
    dirty |= invalidate_sizes(tree, sizing, child, axis);
  }
  let node = sizing.node(index);
  if node.layout_data.is_subgrid_with_standalone_axis(axis)
    && let Some(grid) = &mut tree.node_state_mut(node.node).layout_grid
  {
    dirty = dirty || grid.should_invalidate_subgrid_min_max_sizes_cache_for(&node.layout_data);
    if dirty {
      grid.invalidate_subgrid_min_max_sizes_cache();
    }
  }
  dirty
}

#[derive(Clone, Copy)]
enum BaselinePass<'a> {
  Measure(&'a Rc<GridLayoutTree>, GridTrackSizingDirection),
  Deferred,
  Layout(&'a Rc<GridLayoutTree>),
}

fn alignment_offset(
  container_size: LayoutUnit,
  size: LayoutUnit,
  margin_start: LayoutUnit,
  margin_end: LayoutUnit,
  baseline_offset: LayoutUnit,
  axis_edge: AxisEdge,
  is_overflow_safe: bool,
) -> LayoutUnit {
  let mut free_space = container_size - size - margin_start - margin_end;

  if is_overflow_safe {
    free_space = free_space.clamp_negative_to_zero();
  }

  match axis_edge {
    AxisEdge::Start => margin_start,
    AxisEdge::Center => margin_start + free_space / 2,
    AxisEdge::End => margin_start + free_space,
    AxisEdge::FirstBaseline => baseline_offset,
  }
}

impl<'r> LayoutTree<'r> {
  /// The grid area an out-of-flow `node` resolves its insets against.
  pub(crate) fn grid_area(
    &self,
    geometry: &GridGeometry,
    container: BoxId,
    node: BoxId,
    containing_block: ContainingBlock,
    previously_consumed_block_size: LayoutUnit,
  ) -> ContainingBlock {
    let placement_data = &geometry.placement_data;
    let container_style = self.layout_style(container);
    let (direction, inline_size) = (geometry.direction, geometry.inline_size);
    let mut item = GridItemData::new(
      node,
      self.layout_style(node),
      container_style,
      self.is_replaced(node),
    );
    let rect = compute_out_of_flow_item_containing_rect(
      placement_data,
      &geometry.layout_data,
      logical_rect(
        containing_block.origin + Point::new(LayoutUnit::ZERO, previously_consumed_block_size),
        containing_block.size,
        direction,
        inline_size,
      ),
      &mut item,
      self.layout_style(node),
    );
    let x = match direction {
      Direction::Ltr => rect.offset.inline_offset,
      Direction::Rtl => inline_size - rect.offset.inline_offset - rect.size.inline_size,
    };

    ContainingBlock {
      origin: Point::new(x, rect.offset.block_offset - previously_consumed_block_size),
      size: Size {
        width: rect.size.inline_size,
        height: rect.size.block_size,
      },
    }
  }
}

/// Blink's `GridLayoutAlgorithm`.
pub(crate) struct GridLayoutAlgorithm<'t, 'r> {
  tree: &'t mut LayoutTree<'r>,
  node: BoxId,
  space: &'t ConstraintSpace,
  style: &'r LayoutStyle,
  grid_style: Rc<GridStyle>,
  border_padding: LogicalBoxStrut,
  /// The border-box inline size, none while sizing intrinsically.
  inline_size: Option<LayoutUnit>,
  grid_available_size: AvailableLogicalSize,
  grid_min_available_size: LogicalSize,
  grid_max_available_size: LogicalSize,
  #[cfg(feature = "fragmentation")]
  builder: BoxFragmentBuilder,
  #[cfg(feature = "fragmentation")]
  fragmentation: GridFragmentation,
}

/// The callback Blink's `ForEachSubgrid` runs with each subgrid's algorithm, the index of its
/// subtree, and its data in the grid.
type SubgridCallback<'f, 'r> =
  dyn FnMut(&mut GridLayoutAlgorithm<'_, 'r>, &mut GridSizingTree, usize) + 'f;

impl<'t, 'r> GridLayoutAlgorithm<'t, 'r> {
  /// The algorithm for `node` in `space`, resumed as `input` says, with an indefinite inline size
  /// when `is_intrinsic`.
  pub(crate) fn new(
    tree: &'t mut LayoutTree<'r>,
    node: BoxId,
    space: &'t ConstraintSpace,
    is_intrinsic: bool,
    input: &FragmentationLayoutInput,
  ) -> Self {
    let width = (!is_intrinsic).then(|| {
      LengthResolver::new(space, tree.layout_style(node))
        .inline_size_for_fragment(&mut |ty| tree.min_max_sizes(node, space, ty))
    });
    Self::with_width(tree, node, space, width, input)
  }

  fn with_width(
    tree: &'t mut LayoutTree<'r>,
    node: BoxId,
    space: &'t ConstraintSpace,
    inline_size: Option<LayoutUnit>,
    #[cfg_attr(not(feature = "fragmentation"), expect(unused_variables))]
    input: &FragmentationLayoutInput,
  ) -> Self {
    let style = tree.layout_style(node);
    let grid_style = style.grid.clone().unwrap_or_default();
    let resolver = LengthResolver::new(space, style);
    let border_padding = resolver.border_padding;
    let grid_available_size = child_available_size(
      AvailableLogicalSize {
        inline_size,
        block_size: resolver.initial_block_size_for_fragment(None, inline_size),
      },
      border_padding,
    );
    // Blink's `ComputeAvailableSizes`.
    let available_or_zero = LogicalSize::new(
      grid_available_size.inline_size.unwrap_or_default(),
      grid_available_size.block_size.unwrap_or_default(),
    );
    let mut grid_min_available_size = available_or_zero;
    let mut grid_max_available_size = available_or_zero;
    let content = |sizes: MinMaxSizes, inset: LayoutUnit| {
      let shrink = |size: LayoutUnit| (size - inset).clamp_negative_to_zero();
      (
        shrink(sizes.min_size),
        if sizes.max_size == LayoutUnit::MAX {
          LayoutUnit::MAX
        } else {
          shrink(sizes.max_size)
        },
      )
    };
    if grid_available_size.inline_size.is_none() {
      let limits = resolver.min_max_inline_sizes(
        None,
        &mut |_| MinMaxSizesResult::default(),
        true,
        FitContentMode::Normal,
        None,
      );
      (
        grid_min_available_size.inline_size,
        grid_max_available_size.inline_size,
      ) = content(limits, border_padding.inline_sum());
    }
    if grid_available_size.block_size.is_none() {
      (
        grid_min_available_size.block_size,
        grid_max_available_size.block_size,
      ) = content(
        resolver.initial_min_max_block_sizes(None),
        border_padding.block_sum(),
      );
    }

    #[cfg(feature = "fragmentation")]
    let builder = {
      let mut builder =
        BoxFragmentBuilder::new(space, style, border_padding, input.break_token.clone());

      builder.has_non_visible_block_overflow = tree.has_non_visible_block_overflow(node);
      setup_fragment_builder_for_fragmentation(
        space,
        style,
        inline_size.unwrap_or_default(),
        &mut builder,
      );
      builder
    };

    Self {
      tree,
      node,
      space,
      style,
      grid_style,
      border_padding,
      inline_size,
      grid_available_size,
      grid_min_available_size,
      grid_max_available_size,
      #[cfg(feature = "fragmentation")]
      builder,
      #[cfg(feature = "fragmentation")]
      fragmentation: GridFragmentation::new(input),
    }
  }

  /// Blink's `CalculateInitialFragmentGeometryForSubgrid` and the algorithm for `subgrid` in `space`: its
  /// intrinsic sizes from `sizing_subtree` when it sizes its columns itself and one is given, else
  /// an intrinsic inline size when its inline size reads them.
  fn for_subgrid(
    tree: &'t mut LayoutTree<'r>,
    node: BoxId,
    space: &'t ConstraintSpace,
    sizing_subtree: Option<(&mut GridSizingTree, usize)>,
  ) -> Self {
    let mut unresolved = false;
    let mut sizes = None;
    let mut subtree = sizing_subtree;
    let width =
      LengthResolver::new(space, tree.layout_style(node)).inline_size_for_fragment(&mut |_| {
        *sizes.get_or_insert_with(|| {
          if let Some((sizing, index)) = subtree.take() {
            let bounds = GridLayoutAlgorithm::subgrid_sizes(tree, sizing, index, space, ForColumns);
            MinMaxSizesResult::new(bounds, false)
          } else {
            unresolved = true;
            MinMaxSizesResult::default()
          }
        })
      });
    Self::with_width(
      tree,
      node,
      space,
      (!unresolved).then_some(width),
      &FragmentationLayoutInput::default(),
    )
  }

  /// Only the standalone axis needs intrinsic sizing. Rows contribute one
  /// block size, columns have distinct min-content and max-content widths.
  fn subgrid_sizes(
    tree: &mut LayoutTree<'r>,
    sizing: &mut GridSizingTree,
    index: usize,
    space: &ConstraintSpace,
    axis: GridTrackSizingDirection,
  ) -> MinMaxSizes {
    let node = sizing.node(index).node;
    if let Some(hit) = tree
      .node_state(node)
      .layout_grid
      .as_deref()
      .and_then(LayoutGrid::cached_subgrid_min_max_sizes)
    {
      return hit;
    }
    let mut grid = GridLayoutAlgorithm::with_width(
      tree,
      node,
      space,
      None,
      &FragmentationLayoutInput::default(),
    );
    let padding = match axis {
      ForRows => grid.border_padding.block_sum(),
      ForColumns => grid.border_padding.inline_sum(),
    };
    let mut measure = |constraint| {
      grid.compute_used_track_sizes(sizing, index, axis, constraint);
      padding
        + sizing
          .node(index)
          .layout_data
          .collection(axis)
          .total_track_size()
    };
    let sizes = match axis {
      ForRows => MinMaxSizes::both(measure(SizingConstraint::MaxContent)),
      ForColumns => MinMaxSizes {
        min_size: measure(SizingConstraint::MinContent),
        max_size: measure(SizingConstraint::MaxContent),
      },
    };
    tree
      .node_state_mut(node)
      .layout_grid
      .get_or_insert_default()
      .set_subgrid_min_max_sizes_cache(sizes, &sizing.node(index).layout_data);
    sizes
  }

  fn direction(&self) -> Direction {
    self.style.direction
  }

  fn available_size(&self, direction: GridTrackSizingDirection) -> Option<LayoutUnit> {
    match direction {
      ForColumns => self.grid_available_size.inline_size,
      ForRows => self.grid_available_size.block_size,
    }
  }

  fn border_padding_start(&self, direction: GridTrackSizingDirection) -> LayoutUnit {
    match direction {
      ForColumns => self.border_padding.inline_start,
      ForRows => self.border_padding.block_start,
    }
  }

  /// Blink's `CalculateGutterSize` for this grid, a `normal` gap `parent_gutter_size`.
  fn gutter_size(
    &self,
    direction: GridTrackSizingDirection,
    parent_gutter_size: LayoutUnit,
  ) -> LayoutUnit {
    calculate_gutter_size(
      self.style,
      &self.grid_style,
      self.grid_available_size,
      direction,
      parent_gutter_size,
    )
  }

  /// An inherited axis repeats line names. A standalone axis repeats tracks
  /// up to its maximum or, when unbounded, until it reaches its minimum.
  fn repetitions(&self, axis: GridTrackSizingDirection, span: GridSpan) -> usize {
    let list = &self.grid_style.template_tracks(axis).track_list;
    if !list.has_auto_repeater() {
      return 0;
    }
    if list.is_subgridded_axis() {
      if span.is_indefinite() {
        return 0;
      }
      let count = span.integer_span();
      let names = list.non_auto_repeat_line_count();
      let repeat = list.auto_repeat_track_count();
      if names > count || repeat > count {
        return 0;
      }
      return (count - names + 1) / repeat;
    }

    let component = |size: LogicalSize| match axis {
      ForColumns => size.inline_size,
      ForRows => size.block_size,
    };
    let basis = component(self.grid_min_available_size);
    let limit = component(self.grid_max_available_size);
    let gap = self.gutter_size(axis, LayoutUnit::ZERO);
    let mut fixed = LayoutUnit::ZERO;
    let mut repeated = LayoutUnit::ZERO;
    for i in 0..list.repeater_count() {
      let auto = matches!(
        list.repeat_type(i),
        RepeatType::AutoFill | RepeatType::AutoFit
      );
      let mut width = LayoutUnit::ZERO;
      for j in 0..list.repeat_size(i) {
        let track = list.repeat_track_size(i, j);
        if track.is_track_definition_intrinsic() {
          return 0;
        }
        let resolve = |length: LayoutLength| length.resolve(Some(basis)).unwrap_or_default();
        let min = track
          .has_fixed_min_track_breadth()
          .then(|| resolve(track.min_track_breadth.length()));
        let max = track
          .has_fixed_max_track_breadth()
          .then(|| resolve(track.max_track_breadth.length()));
        let breadth = min.max(max).unwrap_or_default();
        let used = if auto {
          breadth.max(LayoutUnit::from_int(1))
        } else {
          breadth
        };
        width += used + gap;
      }
      if auto {
        repeated = width;
      } else {
        fixed += width * list.repeat_count(i, 0) as i32;
      }
    }
    fixed -= gap;
    let count = if limit == LayoutUnit::MAX {
      ((basis - fixed) / repeated).ceil()
    } else {
      ((limit - fixed) / repeated).floor()
    };
    usize::try_from(count).unwrap_or(0).max(1)
  }

  fn build_grid_line_resolver(
    &self,
    parent: Option<(&Rc<GridLineResolver>, GridArea)>,
  ) -> Rc<GridLineResolver> {
    let area = parent.map(|(_, area)| area).unwrap_or_default();
    let columns = self.repetitions(ForColumns, area.columns);
    let rows = self.repetitions(ForRows, area.rows);
    let style = Rc::clone(&self.grid_style);
    let direction = self.direction();
    Rc::new(match parent {
      Some((lines, area)) => {
        GridLineResolver::for_subgrid(style, direction, Rc::clone(lines), area, columns, rows)
      }
      None => GridLineResolver::new(style, direction, columns, rows),
    })
  }

  /// A resolver change invalidates placement throughout this subtree.
  fn place_children(
    &mut self,
    lines: &Rc<GridLineResolver>,
    mut pending: Option<&mut Vec<BoxId>>,
    inherited_change: bool,
  ) -> (GridItems, Rc<GridPlacementData>, bool) {
    let mut items = GridItems::default();
    for &node in self.tree.child_nodes(self.node).iter() {
      let style = self.tree.layout_style(node);
      if style.display == Display::None {
        continue;
      }
      if style.is_out_of_flow() {
        if let Some(list) = pending.as_deref_mut() {
          list.push(node);
        }
        continue;
      }
      items.append(GridItemData::new_in_grid(
        node,
        style,
        self.style,
        self.style,
        self.tree.is_replaced(node),
        lines.has_standalone_axis(ForColumns),
        lines.has_standalone_axis(ForRows),
      ));
    }
    let cached = self
      .tree
      .node_state(self.node)
      .layout_grid
      .as_deref()
      .and_then(LayoutGrid::cached_placement_data)
      .filter(|p| !inherited_change && p.line_resolver == *lines);
    let changed = cached.is_none();
    let placement = if let Some(hit) = cached {
      Rc::clone(hit)
    } else {
      let styles: Vec<_> = items
        .iter()
        .map(|item| self.tree.layout_style(item.node))
        .collect();
      let placed = Rc::new(
        GridPlacement::new(&self.grid_style, Rc::clone(lines))
          .run_auto_placement_algorithm(&styles),
      );
      self
        .tree
        .node_state_mut(self.node)
        .layout_grid
        .get_or_insert_default()
        .set_cached_placement_data(Rc::clone(&placed));
      placed
    };
    for (item, &area) in items.iter_mut().zip(&placement.grid_item_positions) {
      item.resolved_position = area;
    }
    (items, placement, changed)
  }

  /// Walk appended items too, so a nested subgrid contributes in root coordinates.
  fn include_descendants(&self, tree: &GridSizingTree, items: &mut GridItems) {
    let mut cursor = 0;
    while cursor < items.include_subgridded_items().len() {
      let i = cursor;
      cursor += 1;
      let parent = &items.include_subgridded_items()[i];
      let columns = parent.must_consider_grid_items_for_column_sizing;
      let rows = parent.must_consider_grid_items_for_row_sizing;
      if !columns && !rows {
        continue;
      }
      let style = self.tree.layout_style(parent.node);
      let child = tree.node(tree.lookup_subgrid_index(parent.node));
      for local in child.grid_items.iter() {
        let mut item = GridItemData::new_in_grid(
          local.node,
          self.tree.layout_style(local.node),
          style,
          self.style,
          self.tree.is_replaced(local.node),
          columns,
          rows,
        );
        item.resolved_position = local.resolved_position;
        item.is_subgridded_to_parent_grid = true;
        item.adjust_subgridded_item_span(&items.include_subgridded_items()[i]);
        items.append(item);
      }
    }
  }

  fn collect_tracks(
    &self,
    placed: &GridPlacementData,
    items: &mut GridItems,
    data: &mut GridLayoutData,
  ) {
    let all = items.include_subgridded_items_mut();
    for axis in [ForColumns, ForRows] {
      if !placed.line_resolver.has_standalone_axis(axis) {
        continue;
      }
      let mut builder = GridRangeBuilder::new(
        &self.grid_style,
        axis,
        placed.line_resolver.auto_repetitions(axis),
        placed.start_offset(axis),
      );
      for (i, item) in all.iter().enumerate() {
        if item.is_considered_for_sizing(axis) && item.is_baseline_specified(axis) {
          data.create_baselines(axis);
        }
        if item.must_cache_placement_indices(axis) {
          builder.ensure_track_coverage(item.start_line(axis), item.span_size(axis), i);
        }
      }
      let (ranges, indices) = builder.finalize_ranges(all.len());
      for (item, (begin, end)) in all.iter_mut().zip(indices) {
        if item.must_cache_placement_indices(axis) {
          *item.range_indices_mut(axis) = GridItemIndices {
            begin: Some(begin),
            end: Some(end),
          };
        }
      }
      data.set_track_collection(GridTrackCollection::new(ranges, axis));
    }
  }

  fn build_grid_sizing_tree(
    &mut self,
    ignore_children: bool,
  ) -> (GridSizingTree, Vec<BoxId>, Rc<GridPlacementData>) {
    let mut tree = GridSizingTree::default();
    let mut pending = Vec::new();
    let lines = self.build_grid_line_resolver(None);
    let (items, placement, changed) = if ignore_children {
      let empty = GridPlacement::new(&self.grid_style, lines).run_auto_placement_algorithm(&[]);
      (GridItems::default(), Rc::new(empty), false)
    } else {
      self.place_children(&lines, Some(&mut pending), false)
    };
    self.build_subtree(&mut tree, None, items, &placement, changed);
    (tree, pending, placement)
  }

  /// Establish provisional tracks for subgrids, then include their descendants
  /// when collecting the final ranges. The preorder interval closes on return.
  fn build_subtree(
    &mut self,
    tree: &mut GridSizingTree,
    parent: Option<SubgriddedItemData>,
    mut items: GridItems,
    placed: &GridPlacementData,
    changed: bool,
  ) {
    let index = tree.add_to_preorder_traversal(self.node, parent);
    let mut data = GridLayoutData::default();
    self.collect_tracks(placed, &mut items, &mut data);
    if items.iter().any(GridItemData::is_subgrid) {
      for axis in [ForColumns, ForRows] {
        self.initialize_track_collection(tree, parent, axis, &mut data);
        if placed.line_resolver.has_standalone_axis(axis) {
          data.collection_mut(axis).cache_definite_sets_geometry();
        }
      }
      let count = items.len();
      let root = tree.node_mut(index);
      root.grid_items = items;
      root.layout_data = data;
      for i in 0..count {
        let root = tree.node_mut(index);
        let item = &mut root.grid_items[i];
        if !item.is_subgrid() {
          continue;
        }
        item.compute_set_indices(&root.layout_data.columns);
        item.compute_set_indices(&root.layout_data.rows);
        let (space, _) = self.item_space(item, &root.layout_data, None, None);
        let mut grid = GridLayoutAlgorithm::for_subgrid(self.tree, item.node, &space, None);
        let lines = grid.build_grid_line_resolver(Some((
          &placed.line_resolver,
          subgridded_area_in_parent(item),
        )));
        let (children, placement, dirty) = grid.place_children(&lines, None, changed);
        let link = SubgriddedItemData {
          parent_grid_index: index,
          item_index_in_parent: i,
        };
        grid.build_subtree(tree, Some(link), children, &placement, dirty);
        tree.node_mut(index).grid_items[i].reset_placement_indices();
      }
      let root = tree.node_mut(index);
      items = take(&mut root.grid_items);
      data = take(&mut root.layout_data);
      self.include_descendants(tree, &mut items);
      self.collect_tracks(placed, &mut items, &mut data);
    }
    tree.set_sizing_node_data(index, items, data);
  }

  fn create_subgrid_track_collection(
    &self,
    sizing_tree: &GridSizingTree,
    subgrid_data: SubgriddedItemData,
    direction: GridTrackSizingDirection,
  ) -> GridTrackCollection {
    let subgrid_item = subgrid_data.item(sizing_tree);
    let parent_track_collection = subgrid_data
      .parent_layout_data(sizing_tree)
      .collection(direction);
    let range_indices = subgrid_item.range_indices(direction);

    parent_track_collection.create_subgrid_track_collection(
      range_indices.begin.unwrap_or(0),
      range_indices.end.unwrap_or(0),
      self.gutter_size(direction, parent_track_collection.gutter_size),
      margins_for(
        self.style,
        self.space.percentage_resolution_inline_size,
        self.direction(),
      ),
      self.border_padding,
      direction,
      subgrid_item.is_opposite_direction_in_root_grid(direction),
    )
  }

  fn initialize_track_collection(
    &self,
    tree: &GridSizingTree,
    parent: Option<SubgriddedItemData>,
    axis: GridTrackSizingDirection,
    data: &mut GridLayoutData,
  ) {
    if !data.has_subgridded_axis(axis) {
      data.collection_mut(axis).build_sets(
        &self.grid_style,
        self.available_size(axis),
        self.gutter_size(axis, LayoutUnit::ZERO),
      );
    } else if let Some(link) = parent {
      data.set_track_collection(self.create_subgrid_track_collection(tree, link, axis));
    }
  }

  fn for_each_subgrid(
    &mut self,
    sizing_tree: &mut GridSizingTree,
    index: usize,
    should_compute_min_max_sizes: bool,
    callback: &mut SubgridCallback<'_, 'r>,
  ) {
    let mut child = index + 1;
    while child < index + sizing_tree.node(index).subtree_size {
      let Some(parent) = sizing_tree.node(child).parent else {
        break;
      };
      let item = parent.item(sizing_tree);
      let (space, _) = self.item_space(item, parent.parent_layout_data(sizing_tree), None, None);
      let measure = should_compute_min_max_sizes && !item.has_subgridded_columns;
      let mut grid = GridLayoutAlgorithm::for_subgrid(
        self.tree,
        item.node,
        &space,
        measure.then_some((&mut *sizing_tree, child)),
      );
      callback(&mut grid, sizing_tree, child);
      child += sizing_tree.node(child).subtree_size;
    }
  }

  /// Initial geometry is available to descendants before intrinsic measurement.
  fn initialize_track_sizes(
    &mut self,
    tree: &mut GridSizingTree,
    index: usize,
    only: Option<GridTrackSizingDirection>,
  ) {
    let parent = tree.node(index).parent;
    let mut data = take(&mut tree.node_mut(index).layout_data);
    for axis in [ForColumns, ForRows] {
      if only.is_some_and(|a| a != axis) {
        continue;
      }
      self.initialize_track_collection(tree, parent, axis, &mut data);
      let items = &mut tree.node_mut(index).grid_items;
      if data.has_subgridded_axis(axis) {
        for item in items.iter_mut() {
          item.compute_set_indices(data.collection(axis));
        }
        continue;
      }
      let tracks = data.collection_mut(axis);
      GridTrackSizingAlgorithm::cache_grid_items_properties(
        tracks,
        items.include_subgridded_items_mut(),
      );
      if tracks.has_non_definite_track() {
        if parent.is_some() {
          tree.set_subgrid_has_indefinite_standalone_axis();
        }
        tracks.cache_initialized_sets_geometry(self.border_padding_start(axis));
      } else {
        self.finalize_sets_geometry(tracks);
      }
      let count = tracks.set_count();
      if data.has_baselines(axis) {
        data.reset_baselines(axis, count);
      }
    }
    tree.node_mut(index).layout_data = data;
    self.for_each_subgrid(tree, index, false, &mut |grid, tree, child| {
      grid.initialize_track_sizes(tree, child, only)
    });
  }

  /// Blink's `ComputeFirstSetGeometry` then `FinalizeSetsGeometry`.
  fn finalize_sets_geometry(&self, track_collection: &mut GridTrackCollection) {
    let direction = track_collection.direction;
    let geometry = GridTrackSizingAlgorithm::compute_first_set_geometry(
      track_collection,
      self.style,
      self.available_size(direction),
      self.border_padding_start(direction),
    );

    track_collection.finalize_sets_geometry(geometry.start_offset, geometry.gutter_size);
  }

  /// The measured axis is indefinite. In layout only inherited axes fill
  /// their tracks, while measurement fixes every definite subgrid dimension.
  fn item_space(
    &self,
    item: &GridItemData,
    data: &GridLayoutData,
    measure: Option<GridTrackSizingDirection>,
    subtree: Option<GridLayoutSubtree>,
  ) -> (ConstraintSpace, LogicalRect) {
    let span = |axis| {
      if measure == Some(axis) {
        (None, LayoutUnit::ZERO)
      } else {
        item.calculate_available_size(data.collection(axis))
      }
    };
    let (width, x) = span(ForColumns);
    let (height, y) = span(ForRows);
    let style = self.tree.layout_style(item.node);
    let mut space = ConstraintSpace::for_child(self.space, width, style.direction);
    space.is_new_formatting_context = true;
    space.cache_slot = if measure.is_some() {
      CacheSlot::Measure
    } else {
      self.space.cache_slot
    };
    space.available_block_size = height;
    space.percentage_resolution_inline_size = width;
    space.percentage_resolution_block_size = height;
    space.inline_auto_behavior = item.column_auto_behavior;
    space.block_auto_behavior = item.row_auto_behavior;
    space.grid_layout_subtree = subtree;
    if item.is_subgrid() {
      let margin = margins_for(style, width, self.direction());
      if let Some(w) = width
        && (measure.is_some() || item.has_subgridded_columns)
      {
        space.available_inline_size = Some((w - margin.inline_sum()).clamp_negative_to_zero());
        space.is_fixed_inline_size = true;
      }
      if let Some(h) = height
        && (measure.is_some() || item.has_subgridded_rows)
      {
        space.available_block_size = Some((h - margin.block_sum()).clamp_negative_to_zero());
        space.is_fixed_block_size = true;
      }
    }
    (
      space,
      LogicalRect::new(x, y, width.unwrap_or_default(), height.unwrap_or_default()),
    )
  }

  /// A subgridded item measures in its parent grid but contributes to the root's tracks.
  fn contribution_size_for_grid_item(
    &mut self,
    tree: &mut GridSizingTree,
    index: usize,
    kind: GridItemContributionType,
    axis: GridTrackSizingDirection,
    item: &mut GridItemData,
  ) -> LayoutUnit {
    let style = self.tree.layout_style(item.node);
    let root = &tree.node(index).layout_data;
    let (local, data) = tree.local_item(index, item);
    let (mut space, _) = self.item_space(local, data, Some(axis), None);
    let margins = margins_for(
      style,
      space.percentage_resolution_inline_size,
      self.direction(),
    );
    let tracks = data.collection(axis);
    let (start, end) = local.set_indices(axis);
    let (main, min, overflow, margin) = match axis {
      ForColumns => (
        &style.size.width,
        &style.min_size.width,
        style.overflow.x,
        margins.inline_sum(),
      ),
      ForRows => (
        &style.size.height,
        &style.min_size.height,
        style.overflow.y,
        margins.block_sum(),
      ),
    };
    let outside = margin + tracks.start_extra_margin(start) + tracks.end_extra_margin(end);
    let span = tracks.calculate_set_span_size(start, end);
    let baseline = item
      .is_baseline_aligned(axis)
      .then(|| track_baseline(item, root, axis))
      .flatten();
    let extra = extra_margin_for_baseline(margins, local, tracks);
    let shim = |value| baseline.map_or(LayoutUnit::ZERO, |line| line - value - extra);
    let subgrid = item
      .is_subgrid()
      .then(|| tree.lookup_subgrid_index(item.node));
    let mut clamp = None;
    let maximum = match kind {
      GridItemContributionType::FreeSpace => return outside.clamp_negative_to_zero(),
      GridItemContributionType::MaxContentMinimums
      | GridItemContributionType::MaxContentMaximums => true,
      GridItemContributionType::IntrinsicMaximums
      | GridItemContributionType::ContentBasedMinimums => false,
      GridItemContributionType::IntrinsicMinimums => match main {
        LayoutLength::MaxContent => true,
        LayoutLength::MinContent | LayoutLength::MinIntrinsic | LayoutLength::Fixed(_) => false,
        _ => {
          let resolver = LengthResolver::new(&space, style);
          // CSS Grid §6.6. An automatic minimum can use content only on an auto
          // track, and a multi-track span must not cross a flexible track.
          if !min.is_auto()
            || !overflow.is_clip_or_visible()
            || !item.is_spanning_auto_minimum_track(axis)
            || (item.span_size(axis) > 1 && item.is_spanning_flexible_track(axis))
          {
            let size = if axis == ForRows {
              resolver.resolve_initial_min_block_length(min, None)
            } else {
              let intrinsic = subgrid.map(|id| {
                let sizes = if tree
                  .node(id)
                  .layout_data
                  .is_subgrid_with_standalone_axis(ForColumns)
                {
                  Self::subgrid_sizes(self.tree, tree, id, &space, ForColumns)
                } else {
                  MinMaxSizes::default()
                };
                MinMaxSizesResult::new(sizes, false)
              });
              resolver.resolve_min_inline_length(
                &mut |ty| {
                  intrinsic.unwrap_or_else(|| self.tree.min_max_sizes(item.node, &space, ty))
                },
                min,
                None,
                None,
                FitContentMode::Normal,
              )
            };
            return (size + outside).clamp_negative_to_zero();
          }
          let padding = match axis {
            ForColumns => resolver.border_padding.inline_sum(),
            ForRows => resolver.border_padding.block_sum(),
          };
          clamp = span.map(|size| (size, padding));
          false
        }
      },
    };

    // An indefinite row measurement first fixes the item's width to max-content.
    let mut inline = LayoutUnit::ZERO;
    let mut shift = LayoutUnit::ZERO;
    if axis == ForColumns || (subgrid.is_none() && space.available_inline_size.is_none()) {
      let content = if let Some(id) = subgrid {
        let sizes = Self::subgrid_sizes(self.tree, tree, id, &space, ForColumns);
        LengthResolver::new(&space, style)
          .min_and_max_content_contribution(&mut |_| MinMaxSizesResult::new(sizes, false))
      } else {
        self
          .tree
          .min_and_max_content_contribution(item.node, &space)
      };
      if content.depends_on_block_constraints {
        item.is_sizing_dependent_on_block_size = true;
        tree.set_has_block_size_dependent_grid_item();
      }
      inline = if maximum || axis == ForRows {
        content.sizes.max_size
      } else {
        content.sizes.min_size
      };
      shift = shim(synthesized_baseline(axis, self.direction(), inline));
    }
    let extent = if axis == ForColumns {
      inline
    } else if let Some(id) = subgrid {
      let height = Self::subgrid_sizes(self.tree, tree, id, &space, ForRows).max_size;
      LengthResolver::new(&space, style)
        .block_size_for_fragment(Some(height), space.available_inline_size, None)
        .unwrap_or(height)
    } else {
      if space.available_inline_size.is_none() {
        space.available_inline_size = Some(inline + shift);
        space.is_fixed_inline_size = true;
      }
      let result = self.tree.layout(item.node, &space);
      shift = shim(first_baseline_or_synthesize(item, &result));
      result.size.block_size
    };
    let content = extent + shift;
    let used = clamp.map_or(content, |(limit, padding)| {
      (content + outside).min(limit.max(outside + shift + padding)) - outside
    });
    (used + outside).clamp_negative_to_zero()
  }

  /// Blink's `AccommodateSubgridExtraMargins`: the edge sets of a subgrid's span in `track_collection`
  /// grow to its margin, border, and padding, which no item on its edge may carry.
  fn accommodate_subgrid_extra_margins(
    sizing_tree: &GridSizingTree,
    index: usize,
    track_collection: &mut GridTrackCollection,
    direction: GridTrackSizingDirection,
  ) {
    let mut accommodate_extra_margin = |extra_margin: LayoutUnit, set_index: usize| {
      let set = &mut track_collection.sets[set_index];

      if set.track_size.has_intrinsic_min_track_breadth() && set.base_size < extra_margin {
        set.increase_base_size(extra_margin);
      }
    };

    for item in sizing_tree
      .node(index)
      .grid_items
      .include_subgridded_items()
    {
      if !item.must_consider_grid_items_for_sizing(direction)
        || !item.is_spanning_intrinsic_track(direction)
      {
        continue;
      }

      let subgrid_track_collection = sizing_tree
        .node(sizing_tree.lookup_subgrid_index(item.node))
        .layout_data
        .collection(direction);
      let mut start_extra_margin = subgrid_track_collection.start_extra_margin(0);
      let mut end_extra_margin = subgrid_track_collection.end_extra_margin(usize::MAX);

      if item.is_opposite_direction_in_root_grid(direction) {
        swap(&mut start_extra_margin, &mut end_extra_margin);
      }

      let (begin_set_index, end_set_index) = item.set_indices(direction);
      let end_position = end_set_index - 1;

      if begin_set_index < end_position {
        accommodate_extra_margin(start_extra_margin, begin_set_index);
        accommodate_extra_margin(end_extra_margin, end_position);
      } else {
        accommodate_extra_margin(start_extra_margin + end_extra_margin, begin_set_index);
      }
    }
  }

  /// Blink's `ComputeUsedTrackSizes` for the subtree at `index`.
  fn compute_used_track_sizes(
    &mut self,
    sizing_tree: &mut GridSizingTree,
    index: usize,
    direction: GridTrackSizingDirection,
    sizing_constraint: SizingConstraint,
  ) {
    let available_size = self.available_size(direction);
    let gutter_size = self.gutter_size(direction, LayoutUnit::ZERO);

    sizing_tree
      .node_mut(index)
      .layout_data
      .collection_mut(direction)
      .build_sets(&self.grid_style, available_size, gutter_size);

    // The contributions read the geometry the tracks had before sizing.
    let mut track_collection = sizing_tree
      .node(index)
      .layout_data
      .collection(direction)
      .clone();

    Self::accommodate_subgrid_extra_margins(sizing_tree, index, &mut track_collection, direction);

    let mut grid_items = take(&mut sizing_tree.node_mut(index).grid_items);
    let algorithm = GridTrackSizingAlgorithm::new(
      self.style,
      self.grid_available_size,
      self.grid_min_available_size,
      sizing_constraint,
    );

    algorithm.compute_used_track_sizes(
      &mut |contribution_type, item| {
        self.contribution_size_for_grid_item(sizing_tree, index, contribution_type, direction, item)
      },
      &mut track_collection,
      grid_items.include_subgridded_items_mut(),
    );

    let tree_node = sizing_tree.node_mut(index);

    tree_node.grid_items = grid_items;
    *tree_node.layout_data.collection_mut(direction) = track_collection;
  }

  // A subgrid takes its parent's finished sets before it sizes its children.
  fn size_subtree(
    &mut self,
    tree: &mut GridSizingTree,
    index: usize,
    axis: GridTrackSizingDirection,
    constraint: SizingConstraint,
    watch_rows: bool,
  ) -> bool {
    let data = &tree.node(index).layout_data;
    let mut changed = false;
    if data.collection(axis).has_non_definite_track() {
      if data.has_subgridded_axis(axis) {
        if let Some(parent) = tree.node(index).parent {
          let inherited = self.create_subgrid_track_collection(tree, parent, axis);
          tree
            .node_mut(index)
            .layout_data
            .set_track_collection(inherited);
        }
      } else {
        self.compute_used_track_sizes(tree, index, axis, constraint);
        let node = tree.node_mut(index);
        let mut spans = Vec::new();
        if watch_rows {
          for item in node
            .grid_items
            .iter()
            .filter(|item| item.is_sizing_dependent_on_block_size)
          {
            let (a, b) = item.set_indices(ForRows);
            spans.push((a, b, node.layout_data.rows.calculate_set_span_size(a, b)));
          }
        }
        self.finalize_sets_geometry(node.layout_data.collection_mut(axis));
        changed = spans
          .into_iter()
          .any(|(a, b, old)| node.layout_data.rows.calculate_set_span_size(a, b) != old);
      }
    }
    self.for_each_subgrid(tree, index, true, &mut |grid, tree, child| {
      changed |= grid.size_subtree(tree, child, axis, constraint, watch_rows && !changed);
    });
    changed
  }

  fn size_axis(
    &mut self,
    tree: &mut GridSizingTree,
    axis: GridTrackSizingDirection,
    constraint: SizingConstraint,
    watch_rows: bool,
  ) -> bool {
    invalidate_sizes(self.tree, tree, 0, axis);
    if tree.has_baselines() {
      self.baselines(tree, 0, BaselinePass::Measure(&tree.finalize_tree(), axis));
    }
    self.size_subtree(tree, 0, axis, constraint, watch_rows)
  }

  /// CSS Grid §11.1. Intrinsic widths need rows only when an item's width
  /// depends on its height. A layout also resolves the container's used height.
  fn size_tracks(&mut self, tree: &mut GridSizingTree, constraint: SizingConstraint) -> LayoutUnit {
    let layout = constraint == SizingConstraint::Layout;
    self.initialize_track_sizes(tree, 0, None);
    self.size_axis(tree, ForColumns, constraint, false);
    let dependent = tree.has_block_size_dependent_grid_item();
    let mut intrinsic = LayoutUnit::ZERO;
    if layout || dependent {
      let mut repeat = self.size_axis(tree, ForRows, constraint, true);
      if layout {
        intrinsic = self.calculate_intrinsic_block_size(&tree.node(0).layout_data.rows);
        let auto_min = self.style.aspect_ratio.is_some()
          && self.style.overflow.y.is_clip_or_visible()
          && self.style.min_size.height.is_auto();
        if self.grid_available_size.block_size.is_none() || auto_min {
          let used = LengthResolver::new(self.space, self.style)
            .block_size_for_fragment(Some(intrinsic), self.inline_size, None)
            .unwrap_or(intrinsic);
          let content = (used - self.border_padding.block_sum()).clamp_negative_to_zero();
          self.grid_available_size.block_size = Some(content);
          self.grid_min_available_size.block_size = content;
          self.grid_max_available_size.block_size = content;
          let rows = &mut tree.node_mut(0).layout_data.rows;
          repeat |= self.needs_additional_layout_pass(rows);
          if !repeat && self.style.align_content != Default::default() {
            self.finalize_sets_geometry(rows);
          }
        }
      }
      if repeat || (dependent && tree.has_subgrid_with_indefinite_standalone_axis()) {
        self.initialize_track_sizes(tree, 0, Some(ForColumns));
        self.size_axis(tree, ForColumns, constraint, false);
      }
      if layout && repeat {
        self.initialize_track_sizes(tree, 0, Some(ForRows));
        self.size_axis(tree, ForRows, constraint, false);
      }
    }
    if layout {
      intrinsic
    } else {
      tree
        .node(0)
        .layout_data
        .columns
        .total_set_span_size()
        .unwrap_or_default()
    }
  }

  /// Unresolved subgrids need their descendants first. Otherwise the
  /// parent's aligned baselines are available when visiting its children.
  fn baselines(&mut self, tree: &mut GridSizingTree, index: usize, pass: BaselinePass<'_>) {
    let mut visit = |grid: &mut GridLayoutAlgorithm<'_, 'r>, tree: &mut GridSizingTree, child| {
      grid.baselines(tree, child, pass)
    };
    let snapshot;
    let (layout, root, measure) = match pass {
      BaselinePass::Deferred => {
        self.for_each_subgrid(tree, index, true, &mut visit);
        let data = &tree.node(index).layout_data;
        if [ForColumns, ForRows]
          .into_iter()
          .all(|a| data.has_subgridded_axis(a) || !data.has_baselines(a))
        {
          return;
        }
        snapshot = Rc::new(tree.finalize_subtree_at(index));
        (&snapshot, index, None)
      }
      BaselinePass::Measure(layout, axis) => (layout, 0, Some(axis)),
      BaselinePass::Layout(layout) => (layout, 0, None),
    };
    let deferred = matches!(pass, BaselinePass::Deferred);
    for axis in [ForColumns, ForRows] {
      if measure.is_some_and(|a| a != axis) {
        continue;
      }
      let node = tree.node(index);
      if !node.layout_data.has_subgridded_axis(axis) {
        if node.layout_data.has_baselines(axis) {
          self.align_items(tree, index, axis, layout, root, pass);
        }
      } else if !deferred && let Some(parent) = node.parent {
        let data = parent.parent_layout_data(tree);
        let Some(values) = data.baselines(axis) else {
          continue;
        };
        let item = parent.item(tree);
        let range = item.range_indices(axis);
        let tracks = data.collection(axis);
        let inherited = tracks.create_subgrid_baselines(
          range.begin.unwrap_or(0),
          range.end.unwrap_or(0),
          self.gutter_size(axis, tracks.gutter_size),
          margins_for(
            self.style,
            self.space.percentage_resolution_inline_size,
            self.direction(),
          ),
          self.border_padding,
          axis,
          item.is_opposite_direction_in_root_grid(axis),
          values,
        );
        tree
          .node_mut(index)
          .layout_data
          .set_baselines(axis, inherited);
      }
    }
    if !deferred {
      self.for_each_subgrid(tree, index, true, &mut visit);
    }
  }

  fn align_items(
    &mut self,
    sizing_tree: &mut GridSizingTree,
    index: usize,
    direction: GridTrackSizingDirection,
    layout_tree: &Rc<GridLayoutTree>,
    layout_tree_root: usize,
    pass: BaselinePass<'_>,
  ) {
    let deferred = matches!(pass, BaselinePass::Deferred);
    let tree_node = sizing_tree.node_mut(index);
    let set_count = tree_node.layout_data.collection(direction).set_count();

    // The standalone-axes phase adds the subgrids' baselines to those track sizing found.
    if !deferred {
      tree_node.layout_data.reset_baselines(direction, set_count);
    }

    let item_count = tree_node.grid_items.include_subgridded_items().len();

    for item_index in 0..item_count {
      let item = &sizing_tree
        .node(index)
        .grid_items
        .include_subgridded_items()[item_index];

      if !item.is_baseline_specified(direction)
        || !item.is_considered_for_sizing(direction)
        || (deferred && !item.is_subgrid())
      {
        continue;
      }

      let subgrid_layout_subtree = if item.is_subgrid() {
        let layout_subtree = GridLayoutSubtree::at(
          Rc::clone(layout_tree),
          sizing_tree.lookup_subgrid_index(item.node) - layout_tree_root,
        );

        // A nested subgrid lays out in resolved geometry alone, so the standalone-axes pass
        // measures it once track sizing finalized its subtree.
        if layout_subtree.has_unresolved_geometry() {
          sizing_tree.set_has_deferred_subgrid_baseline();
          continue;
        }
        Some(layout_subtree)
      } else {
        None
      };
      let node = item.node;
      let (local, data) = sizing_tree.local_item(index, item);
      let measuring = matches!(pass, BaselinePass::Measure(..));
      let (space, _) = self.item_space(
        local,
        data,
        measuring.then_some(direction),
        if measuring {
          None
        } else {
          subgrid_layout_subtree
        },
      );
      let margins = margins_for(
        self.tree.layout_style(node),
        space.percentage_resolution_inline_size,
        self.direction(),
      );
      let extra_margin = extra_margin_for_baseline(margins, local, data.collection(direction));
      let result = self.tree.layout(node, &space);
      let GridTreeNode {
        grid_items,
        layout_data,
        ..
      } = sizing_tree.node_mut(index);
      let item = &mut grid_items.include_subgridded_items_mut()[item_index];
      // Blink's `MeasureAndStoreItemBaseline`. A column baseline is always synthesized.
      let has_synthesized_baseline = direction == ForColumns || result.first_baseline.is_none();

      item.set_alignment_fallback(
        direction,
        self.tree.layout_style(item.node),
        has_synthesized_baseline,
      );
      if !item.is_baseline_aligned(direction) {
        continue;
      }

      // Blink's `StoreItemBaseline`.
      let baseline = extra_margin + item_baseline(item, direction, self.direction(), &result);

      set_track_baseline(item, direction, baseline, layout_data);
    }
  }

  /// Blink's `NeedsAdditionalLayoutPass`.
  fn needs_additional_layout_pass(&self, rows: &GridTrackCollection) -> bool {
    if self.style.row_gap.has_percent() || rows.is_dependent_on_available_size() {
      return true;
    }

    self.space.is_initial_block_size_indefinite
      && LengthResolver::new(self.space, self.style)
        .block_size_for_fragment(None, self.inline_size, None)
        .is_some()
  }

  /// The early return of Blink's `ComputeGridGeometry` in a subgrid, whose root grid sized its tracks:
  /// the items in `layout_subtree`, placed with the line resolver the grid kept while it was sized.
  fn subgrid_geometry(
    &mut self,
    layout_subtree: GridLayoutSubtree,
  ) -> (GridLayoutState, Vec<BoxId>, LayoutUnit) {
    let line_resolver = match self
      .tree
      .node_state(self.node)
      .layout_grid
      .as_deref()
      .and_then(|grid| grid.cached_placement_data())
    {
      Some(placement_data) => Rc::clone(&placement_data.line_resolver),
      None => self.build_grid_line_resolver(None),
    };
    let mut out_of_flow_children = Vec::new();
    let (mut grid_items, placement_data, _) =
      self.place_children(&line_resolver, Some(&mut out_of_flow_children), false);
    let layout_data = layout_subtree.layout_data().clone();

    GridTrackSizingAlgorithm::cache_grid_items_properties(
      &layout_data.columns,
      grid_items.include_subgridded_items_mut(),
    );
    GridTrackSizingAlgorithm::cache_grid_items_properties(
      &layout_data.rows,
      grid_items.include_subgridded_items_mut(),
    );

    let intrinsic_block_size = self.calculate_intrinsic_block_size(&layout_data.rows);

    (
      GridLayoutState {
        grid_items,
        layout_subtree,
        geometry: Rc::new(GridGeometry {
          placement_data,
          layout_data,
          direction: self.direction(),
          inline_size: self.inline_size.unwrap_or_default(),
        }),
      },
      out_of_flow_children,
      intrinsic_block_size,
    )
  }

  /// Blink's `CalculateIntrinsicBlockSize` in `ComputeGridGeometry`: the block size `rows` take, or
  /// without the items when the grid contains its block size.
  fn calculate_intrinsic_block_size(&mut self, rows: &GridTrackCollection) -> LayoutUnit {
    if let Some(size) = default_checkable_size(&self.tree.layout_box(self.node).context) {
      return size + self.border_padding.block_sum();
    }

    let rows_block_size = if self.style.contains_block_size() {
      self.rows_block_size_ignoring_children()
    } else {
      rows.total_set_span_size().unwrap_or_default()
    };

    rows_block_size + self.border_padding.block_sum()
  }

  /// Blink's `ComputeIntrinsicBlockSizeIgnoringChildren` without the border and padding.
  fn rows_block_size_ignoring_children(&mut self) -> LayoutUnit {
    let mut sizing_tree = self.build_grid_sizing_tree(true).0;

    self.initialize_track_sizes(&mut sizing_tree, 0, Some(ForRows));
    self.size_axis(&mut sizing_tree, ForRows, SizingConstraint::Layout, false);

    sizing_tree
      .node(0)
      .layout_data
      .rows
      .total_set_span_size()
      .unwrap_or_default()
  }

  /// Blink's `ComputeGridGeometry`: the sized grid, the out-of-flow children, and the intrinsic block
  /// size.
  fn compute_grid_geometry(&mut self) -> (GridLayoutState, Vec<BoxId>, LayoutUnit) {
    if let Some(layout_subtree) = self.space.grid_layout_subtree.clone() {
      return self.subgrid_geometry(layout_subtree);
    }

    let (mut sizing_tree, out_of_flow_children, placement_data) =
      self.build_grid_sizing_tree(false);
    let intrinsic_block_size = self.size_tracks(&mut sizing_tree, SizingConstraint::Layout);

    if sizing_tree.has_deferred_subgrid_baseline() {
      self.baselines(&mut sizing_tree, 0, BaselinePass::Deferred);
    }
    // Blink's `CompleteFinalBaselineAlignment`.
    if sizing_tree.has_baselines() {
      let layout_tree = sizing_tree.finalize_tree();

      self.baselines(&mut sizing_tree, 0, BaselinePass::Layout(&layout_tree));
    }

    let layout_subtree = GridLayoutSubtree::new(sizing_tree.finalize_tree());
    let root = sizing_tree.node_mut(0);

    (
      GridLayoutState {
        grid_items: take(&mut root.grid_items),
        layout_subtree,
        geometry: Rc::new(GridGeometry {
          placement_data,
          layout_data: take(&mut root.layout_data),
          direction: self.direction(),
          inline_size: self.inline_size.unwrap_or_default(),
        }),
      },
      out_of_flow_children,
      intrinsic_block_size,
    )
  }

  fn place_grid_items(
    &mut self,
    state: &GridLayoutState,
  ) -> (Vec<PlacedChild>, GridBaselineAccumulator) {
    let mut baselines = GridBaselineAccumulator::default();
    let data = &state.geometry.layout_data;
    let mut children = Vec::with_capacity(state.grid_items.len());
    #[cfg(feature = "fragmentation")]
    self.reset_row_break_between(data.rows.set_count());

    for (item, subtree) in state.grid_items.iter().zip(state.item_layout_subtrees()) {
      let (space, area) = self.item_space(item, data, None, subtree);
      let result = self.tree.layout(item.node, &space);
      let margin = margins_for(
        self.tree.layout_style(item.node),
        space.percentage_resolution_inline_size,
        self.direction(),
      );
      let align = |axis, available, used, start, end| {
        let baseline = if item.is_baseline_aligned(axis) {
          track_baseline(item, data, axis).unwrap_or_default()
            - item_baseline(item, axis, self.direction(), &result)
        } else {
          LayoutUnit::ZERO
        };
        alignment_offset(
          available,
          used,
          start,
          end,
          baseline,
          item.alignment(axis),
          item.is_overflow_safe(axis),
        )
      };
      let mut offset = area.offset;
      offset.inline_offset += align(
        ForColumns,
        area.size.inline_size,
        result.size.inline_size,
        margin.inline_start,
        margin.inline_end,
      );
      offset.block_offset += align(
        ForRows,
        area.size.block_size,
        result.size.block_size,
        margin.block_start,
        margin.block_end,
      );
      let relative = compute_relative_offset(
        self.tree.layout_box(item.node),
        self.direction(),
        Some(area.size.inline_size.to_float()),
        Some(area.size.block_size.to_float()),
      )
      .map(LayoutUnit::from_float);
      #[cfg(feature = "fragmentation")]
      {
        self.join_row_break_between(item, &result);
        if self.keeps_placement(item, offset, relative) {
          continue;
        }
      }
      baselines.accumulate(item, &result, offset.block_offset);
      children.push(PlacedChild {
        node: item.node,
        fragment_index: result.fragment_index(),
        location: self.physical_offset(offset, result.size.inline_size) + relative,
        result,
      });
    }
    baselines.accumulate_rows(data);
    (children, baselines)
  }

  /// The border-box location of a child `child_inline_size` wide at the logical `offset`.
  fn physical_offset(
    &self,
    offset: LogicalOffset,
    child_inline_size: LayoutUnit,
  ) -> Point<LayoutUnit> {
    offset.to_physical(
      self.direction(),
      self.inline_size.unwrap_or_default(),
      child_inline_size,
    )
  }

  /// Position absolute children against their grid areas. Children without a
  /// containing block here still take a static position from the content box.
  fn position_children(
    &self,
    state: &GridLayoutState,
    height: LayoutUnit,
    mut pending: Vec<BoxId>,
    candidates: &mut Vec<OutOfFlowCandidate>,
  ) -> Vec<BoxId> {
    let width = self.inline_size.unwrap_or_default();
    let claims = ContainingBlockClaims::of(&self.tree.layout_box(self.node).context.style);
    let inset = |edges: LogicalBoxStrut| {
      LogicalRect::new(
        edges.inline_start,
        edges.block_start,
        (width - edges.inline_sum()).clamp_negative_to_zero(),
        (height - edges.block_sum()).clamp_negative_to_zero(),
      )
    };
    let padding = inset(LogicalBoxStrut::from_physical(
      self.style.border.map(LayoutUnit::from_float),
      self.direction(),
    ));
    let content = inset(self.border_padding);
    pending.retain(|&node| {
      let style = self.tree.layout_style(node);
      let mut item = GridItemData::new(node, style, self.style, self.tree.is_replaced(node));
      let rect = if (claims.absolute && style.position == Position::Absolute)
        || (claims.fixed && style.position == Position::Fixed)
      {
        compute_out_of_flow_item_containing_rect(
          &state.geometry.placement_data,
          &state.geometry.layout_data,
          padding,
          &mut item,
          style,
        )
      } else {
        content
      };
      let mut position = LogicalStaticPosition {
        offset: rect.offset,
        ..Default::default()
      };
      alignment_offset_for_out_of_flow(
        item.alignment(ForColumns),
        item.alignment(ForRows),
        rect.size,
        &mut position,
      );
      #[cfg(feature = "fragmentation")]
      {
        position.offset.block_offset -= self.builder.previously_consumed_block_size();
        if !self.should_process_out_of_flow_block_end()
          && position.offset.block_offset > self.fragmentainer_capacity_for_children()
        {
          return true;
        }
      }
      candidates.push(OutOfFlowCandidate::new(
        node,
        position.to_physical(self.direction(), width),
      ));
      false
    });
    pending
  }

  pub(crate) fn layout(mut self) -> LayoutResult {
    #[cfg(feature = "fragmentation")]
    let (state, pending, intrinsic, placed) = {
      let (mut state, pending, mut height) = self
        .resumed_grid_state()
        .unwrap_or_else(|| self.compute_grid_geometry());
      let whole = if self.is_resuming() {
        Default::default()
      } else {
        self.place_grid_items(&state)
      };
      let page = self.place_grid_items_for_fragmentation(&mut state, &mut height, whole);
      (state, pending, height, page)
    };
    #[cfg(not(feature = "fragmentation"))]
    let (state, pending, intrinsic, placed) = {
      let (state, pending, height) = self.compute_grid_geometry();
      let placed = self.place_grid_items(&state);
      (state, pending, height, placed)
    };
    let (children, baselines) = placed;
    let width = self.inline_size.unwrap_or_default();
    let resolver = LengthResolver::new(self.space, self.style);
    #[cfg(feature = "fragmentation")]
    let resolver = {
      let mut resolver = resolver;
      resolver.border_padding = self
        .builder
        .border_padding_for_size(resolver.border_padding);
      resolver
    };
    let height = resolver
      .block_size_for_fragment(Some(intrinsic), Some(width), None)
      .unwrap_or(intrinsic);
    #[cfg(feature = "fragmentation")]
    let (fragment, page_height, mut candidates) = match self.finish_fragmentation(height) {
      Err(status) => return self.relayout(status),
      Ok(size) => (
        self.fragment_index(),
        size,
        self.tree.resumed_out_of_flow(&self.builder),
      ),
    };
    #[cfg(not(feature = "fragmentation"))]
    let (fragment, page_height, mut candidates) = (0, height, Vec::new());

    for child in &children {
      candidates.extend(child.result.out_of_flow_moved_by(child.location));
    }
    let _remaining = self.position_children(&state, height, pending, &mut candidates);
    let mut result =
      LayoutResult::of_box(LogicalSize::new(width, page_height), self.style, self.space);
    #[cfg(feature = "fragmentation")]
    let geometry = if self.space.has_block_fragmentation() {
      let geometry = Rc::clone(&state.geometry);
      self.keep_break_token_data(state, intrinsic, _remaining);
      geometry
    } else {
      state.geometry
    };
    #[cfg(not(feature = "fragmentation"))]
    let geometry = state.geometry;
    result.content = Some(FragmentContent::Grid(geometry));
    if self.space.cache_slot == CacheSlot::Layout {
      result.children = children;
    }
    result.out_of_flow = self.tree.lay_out_container_out_of_flow(
      (self.node, fragment),
      self.style,
      &mut result,
      self.space,
      candidates,
      #[cfg(feature = "fragmentation")]
      &mut self.builder,
    );
    result.intrinsic_block_size = intrinsic;
    result.bfc_line_offset = self.space.bfc_offset.line_offset;
    result.bfc_block_offset = Some(self.space.bfc_offset.block_offset);
    result.first_baseline = baselines.first_baseline();
    result.last_baseline = baselines.last_baseline();
    #[cfg(feature = "fragmentation")]
    {
      if self.is_involved_in_block_fragmentation() {
        result.intrinsic_block_size = self.builder.intrinsic_block_size;
      }
      self.finish_break_info(&mut result);
    }
    result
  }

  /// Blink's `ComputeMinMaxSizes`, a subgrid's the columns its root grid sized.
  pub(crate) fn compute_min_max_sizes(mut self) -> MinMaxSizesResult {
    if let Some(layout_subtree) = &self.space.grid_layout_subtree {
      let size = layout_subtree
        .layout_data()
        .columns
        .total_set_span_size()
        .unwrap_or_default();

      return MinMaxSizesResult::new(
        MinMaxSizes::both(size) + self.border_padding.inline_sum(),
        false,
      );
    }

    // An inline-size-contained grid sizes its columns as if it had no items.
    let mut sizing_tree = self
      .build_grid_sizing_tree(self.style.contains_inline_size())
      .0;
    let max = self.size_tracks(&mut sizing_tree, SizingConstraint::MaxContent);
    let min = self
      .size_tracks(&mut sizing_tree, SizingConstraint::MinContent)
      .max(LayoutUnit::ZERO);
    let sizes = MinMaxSizes {
      min_size: min,
      max_size: max.max(min),
    };
    MinMaxSizesResult::new(
      sizes + self.border_padding.inline_sum(),
      sizing_tree.has_block_size_dependent_grid_item(),
    )
  }
}
