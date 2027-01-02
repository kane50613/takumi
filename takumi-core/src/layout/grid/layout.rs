//! Blink's [`GridLayoutAlgorithm`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/grid/grid_layout_algorithm.cc):
//! a grid sized, its items in their areas, and its box around them. A root grid sizes the tracks of
//! the subgrids in it, which lay their items out in them.
//!
//! Follows Blink under the notice in LICENSE-CHROMIUM.

use std::rc::Rc;

#[cfg(feature = "fragmentation")]
use super::fragmentation::GridPages;
use super::{
  Axes, Axis, GridGeometry, GridStyle, GridSubtree,
  baselines::GridBaselines,
  geometry::static_position,
  item::{GridItem, GridItems},
  sizing::SizingConstraint,
  subgrid::{GridData, GridSizingTree},
  tracks::GridTracks,
};
use crate::{
  layout::{
    constraint_space::{CacheSlot, ConstraintSpace},
    fragmentation_layout_input::FragmentationLayoutInput,
    frame::LayoutFrame,
    layout_result::{FragmentContent, LayoutResult, LayoutStatus, OutOfFlowCandidate},
    layout_style::LayoutLength,
    length_utils::{LengthResolver, margins_for},
    logical_rect::{
      AvailableLogicalSize, LogicalBoxStrut, LogicalOffset, LogicalRect, LogicalSize,
    },
    min_max_sizes::{MinMaxSizes, MinMaxSizesResult},
    out_of_flow::ContainingBlockClaims,
    relative_utils::compute_relative_offset,
    tree::{BoxId, LayoutTree},
    widget::default_checkable_size,
  },
  layout_unit::LayoutUnit,
  style::{Direction, JustifyContent, Position},
};

/// The content box the tracks of one axis fill.
#[derive(Default)]
pub(super) struct AvailableSize {
  pub(super) size: Option<LayoutUnit>,
  /// The bounds of an indefinite size.
  pub(super) min: LayoutUnit,
  pub(super) max: LayoutUnit,
}

/// A grid whose tracks are sized: what its items are placed from, on each page again.
#[derive(Clone, PartialEq)]
pub(super) struct SizedGrid {
  pub(super) items: GridItems,
  pub(super) subtree: Rc<GridSubtree>,
  pub(super) geometry: Rc<GridGeometry>,
  pub(super) out_of_flow: Vec<BoxId>,
  pub(super) intrinsic_block_size: LayoutUnit,
}

impl SizedGrid {
  /// The items, each subgrid with the tracks it lays out in.
  pub(super) fn items(&self) -> impl Iterator<Item = (&GridItem, Option<Rc<GridSubtree>>)> {
    let mut subgrids = self.subtree.children.iter();

    self.items.own().iter().map(move |item| {
      let subtree = item.is_subgrid().then(|| subgrids.next().cloned());

      (item, subtree.flatten())
    })
  }
}

pub(crate) struct GridLayoutAlgorithm<'t, 'r> {
  pub(super) frame: LayoutFrame<'t, 'r>,
  pub(super) style: Rc<GridStyle>,
  pub(super) border_padding: LogicalBoxStrut,
  /// The border-box inline size, none while sizing intrinsically.
  pub(super) inline_size: Option<LayoutUnit>,
  pub(super) available: Axes<AvailableSize>,
  /// What the next page lays its items out from.
  #[cfg(feature = "fragmentation")]
  pub(super) pages: GridPages,
}

impl<'t, 'r> GridLayoutAlgorithm<'t, 'r> {
  /// Lays the grid `node` out in `space`, resumed as `input` says.
  #[inline(never)]
  pub(crate) fn lay_out(
    tree: &mut LayoutTree<'r>,
    node: BoxId,
    space: &ConstraintSpace,
    input: &FragmentationLayoutInput,
  ) -> LayoutResult {
    LayoutFrame::lay_out(tree, node, space, input, |frame| {
      let (space, style) = (frame.space, frame.style);
      let inline_size = LengthResolver::new(space, style)
        .inline_size_for_fragment(&mut |ty| frame.tree.min_max_sizes(node, space, ty));
      let mut grid = GridLayoutAlgorithm::new(frame, Some(inline_size));

      grid
        .layout(inline_size)
        .unwrap_or_else(|status| grid.frame.failed(status))
    })
  }

  /// The algorithm for the grid of `frame`, `inline_size` wide or sized intrinsically.
  pub(crate) fn new(frame: LayoutFrame<'t, 'r>, inline_size: Option<LayoutUnit>) -> Self {
    let resolver = LengthResolver::new(frame.space, frame.style);
    let border_padding = resolver.border_padding;
    let size = AvailableLogicalSize {
      inline_size,
      block_size: resolver.initial_block_size_for_fragment(None, inline_size),
    }
    .shrink(border_padding);
    let available = |axis: Axis, size: Option<LayoutUnit>, bounds: &dyn Fn() -> MinMaxSizes| {
      let bounds = size.map_or_else(
        || {
          let MinMaxSizes { min_size, max_size } = bounds();
          let content =
            |size: LayoutUnit| (size - axis.sum(border_padding)).clamp_negative_to_zero();

          (
            content(min_size),
            if max_size == LayoutUnit::MAX {
              max_size
            } else {
              content(max_size)
            },
          )
        },
        |size| (size, size),
      );

      AvailableSize {
        size,
        min: bounds.0,
        max: bounds.1,
      }
    };

    Self {
      style: frame.style.grid.clone().unwrap_or_default(),
      border_padding,
      inline_size,
      available: Axes {
        columns: available(Axis::Columns, size.inline_size, &|| {
          resolver.min_max_inline_sizes(None, &mut |_| MinMaxSizesResult::default(), true)
        }),
        rows: available(Axis::Rows, size.block_size, &|| {
          resolver.initial_min_max_block_sizes()
        }),
      },
      #[cfg(feature = "fragmentation")]
      pages: GridPages::default(),
      frame,
    }
  }

  /// Blink's `CalculateInitialFragmentGeometryForSubgrid` and the algorithm for the subgrid `node` in
  /// `space`: its inline size from the columns it sizes itself in a subtree of `grids`, or
  /// indefinite without one when it reads them.
  pub(super) fn for_subgrid(
    tree: &'t mut LayoutTree<'r>,
    node: BoxId,
    space: &'t ConstraintSpace,
    input: &'t FragmentationLayoutInput,
    mut grids: Option<(&mut GridSizingTree, usize)>,
  ) -> Self {
    let mut sizes = None;
    let mut is_indefinite = false;
    let inline_size =
      LengthResolver::new(space, tree.layout_style(node)).inline_size_for_fragment(&mut |_| {
        *sizes.get_or_insert_with(|| {
          let sizes = grids.as_mut().map(|(grids, index)| {
            GridLayoutAlgorithm::subgrid_sizes(tree, grids, *index, space, Axis::Columns)
          });

          is_indefinite = sizes.is_none();
          MinMaxSizesResult::new(sizes.unwrap_or_default(), false)
        })
      });

    Self::new(
      LayoutFrame::new(tree, node, space, input),
      (!is_indefinite).then_some(inline_size),
    )
  }

  pub(super) fn direction(&self) -> Direction {
    self.frame.style.direction
  }

  pub(super) fn alignment(&self, axis: Axis) -> JustifyContent {
    match axis {
      Axis::Columns => self
        .frame
        .style
        .justify_content
        .resolve_physical(true, self.direction()),
      Axis::Rows => self
        .frame
        .style
        .align_content
        .resolve_physical(false, self.direction()),
    }
  }

  /// Blink's `CalculateGutterSize`: the gap in `axis`, a `normal` one that of the `parent` grid.
  pub(super) fn gutter(&self, axis: Axis, parent: LayoutUnit) -> LayoutUnit {
    if self.style.axes[axis].is_gap_normal {
      return parent;
    }

    let gap: &LayoutLength = match axis {
      Axis::Columns => &self.frame.style.column_gap,
      Axis::Rows => &self.frame.style.row_gap,
    };

    gap.resolve_or_zero(Some(self.available[axis].size.unwrap_or_default()))
  }

  /// The border-box block size around content that takes `intrinsic_block_size`.
  pub(super) fn block_size(
    &self,
    intrinsic_block_size: LayoutUnit,
    border_padding: LogicalBoxStrut,
  ) -> LayoutUnit {
    let mut resolver = LengthResolver::new(self.frame.space, self.frame.style);

    resolver.border_padding = border_padding;
    resolver
      .block_size_for_fragment(Some(intrinsic_block_size), self.inline_size)
      .unwrap_or(intrinsic_block_size)
  }

  /// Blink's `CalculateIntrinsicBlockSize`: the block size `rows` take, or without the items when
  /// the grid contains its block size.
  pub(super) fn intrinsic_block_size(&mut self, rows: &GridTracks) -> LayoutUnit {
    let context = &self.frame.tree.layout_box(self.frame.node).context;
    let content = if let Some(size) = default_checkable_size(context) {
      size
    } else if self.frame.style.contains_block_size() {
      self.rows_size_ignoring_children()
    } else {
      rows.total_span_size().unwrap_or_default()
    };

    content + self.border_padding.block_sum()
  }

  /// Blink's `CreateConstraintSpaceForGridItem`: the space of `item` in the tracks of `data`, and
  /// its area. The axis it `measures` is indefinite. A layout fixes a subgrid in the axes it
  /// inherits alone, a measurement in both.
  pub(super) fn item_space(
    &self,
    item: &GridItem,
    data: &GridData,
    measures: Option<Axis>,
    subtree: Option<Rc<GridSubtree>>,
  ) -> (ConstraintSpace, LogicalRect) {
    let area = Axes::of(|axis| {
      if measures == Some(axis) {
        return (None, LayoutUnit::ZERO);
      }

      let (tracks, sets) = (&data[axis].tracks, item[axis].sets);

      (tracks.span_size(sets), tracks.set_offset(sets.0))
    });
    let (inline_size, block_size) = (area.columns.0, area.rows.0);
    let style = self.frame.tree.layout_style(item.node);
    let mut space = ConstraintSpace::for_child(self.frame.space, inline_size, style.direction);

    space.is_new_formatting_context = true;
    space.cache_slot = if measures.is_some() {
      space.should_propagate_child_break_values = false;
      CacheSlot::Measure
    } else {
      self.frame.space.cache_slot
    };
    space.available_block_size = block_size;
    space.percentage_resolution_inline_size = inline_size;
    space.percentage_resolution_block_size = block_size;
    space.inline_auto_behavior = item[Axis::Columns].auto_behavior();
    space.block_auto_behavior = item[Axis::Rows].auto_behavior();
    space.grid_layout_subtree = subtree;

    if item.is_subgrid() {
      let margins = margins_for(style, inline_size, self.direction());
      let fixed = |axis: Axis| {
        area[axis]
          .0
          .filter(|_| measures.is_some() || item[axis].is_subgridded)
          .map(|size| (size - axis.sum(margins)).clamp_negative_to_zero())
      };

      if let Some(size) = fixed(Axis::Columns) {
        space.available_inline_size = Some(size);
        space.is_fixed_inline_size = true;
      }
      if let Some(size) = fixed(Axis::Rows) {
        space.available_block_size = Some(size);
        space.is_fixed_block_size = true;
      }
    }
    (
      space,
      LogicalRect::new(
        area.columns.1,
        area.rows.1,
        inline_size.unwrap_or_default(),
        block_size.unwrap_or_default(),
      ),
    )
  }

  /// Blink's `ComputeGridGeometry`: the grid with its tracks sized. Those of a subgrid come with its
  /// space, its root grid having sized them.
  pub(super) fn size(&mut self) -> SizedGrid {
    let (items, out_of_flow, placement, subtree, intrinsic_block_size);

    if let Some(inherited) = &self.frame.space.grid_layout_subtree {
      let mut placed = self.children_placed_as(Rc::clone(&inherited.placement), false);

      for axis in Axis::BOTH {
        placed.items.locate_in(&inherited.data[axis].tracks, axis);
      }
      (items, out_of_flow, placement) = (placed.items, placed.out_of_flow, placed.placement);
      intrinsic_block_size = self.intrinsic_block_size(&inherited.data.rows.tracks);
      subtree = Rc::clone(inherited);
    } else {
      let mut grids;

      (grids, out_of_flow, placement) = self.build_tree(false);
      intrinsic_block_size = self.size_grid(&mut grids, SizingConstraint::Layout);
      self.align_final_baselines(&mut grids);
      subtree = Rc::clone(&grids.finish(0)[0]);
      items = std::mem::take(&mut grids.grids[0].items);
    }

    SizedGrid {
      geometry: Rc::new(GridGeometry {
        placement,
        data: subtree.data.clone(),
        direction: self.direction(),
        inline_size: self.inline_size.unwrap_or_default(),
      }),
      items,
      subtree,
      out_of_flow,
      intrinsic_block_size,
    }
  }

  pub(super) fn measures_size_only(&self) -> bool {
    let space = self.frame.space;
    space.cache_slot == CacheSlot::Measure
      && space.skip_measure_baselines
      && !space.should_propagate_child_break_values
      && !self.frame.involved_in_block_fragmentation()
  }

  /// Blink's `PlaceGridItems`: lays each item out in its area. A grid that breaks keeps where they
  /// are for its pages instead of placing them.
  pub(super) fn place_items(&mut self, grid: &SizedGrid) -> GridBaselines {
    let mut baselines = GridBaselines::default();
    if self.measures_size_only() {
      return baselines;
    }
    let data = &grid.geometry.data;
    let direction = self.direction();

    for (item, subtree) in grid.items() {
      let style = self.frame.tree.layout_style(item.node);
      let (space, area) = self.item_space(item, data, None, subtree);
      let result = self.frame.tree.layout(item.node, &space);
      let margins = margins_for(style, space.percentage_resolution_inline_size, direction);
      let align = |axis: Axis, available: LayoutUnit, size: LayoutUnit| {
        let axis_item = &item[axis];

        if axis_item.aligns_baseline() {
          return data.baseline(axis, item).unwrap_or_default()
            - item.baseline(axis, direction, &result);
        }

        axis.edges(margins).0 + axis_item.offset(available - size - axis.sum(margins))
      };
      let offset = area.offset
        + LogicalOffset::new(
          align(
            Axis::Columns,
            area.size.inline_size,
            result.size.inline_size,
          ),
          align(Axis::Rows, area.size.block_size, result.size.block_size),
        );
      let relative_offset = compute_relative_offset(
        self.frame.tree.layout_box(item.node),
        direction,
        Some(area.size.inline_size.to_float()),
        Some(area.size.block_size.to_float()),
      )
      .map(LayoutUnit::from_float);

      #[cfg(feature = "fragmentation")]
      if self.keep_placement(item, &result, offset, relative_offset) {
        continue;
      }

      baselines.add(item, &result, offset.block_offset);
      self.frame.place_moved(
        item.node,
        Default::default(),
        offset.to_physical(
          direction,
          self.inline_size.unwrap_or_default(),
          result.size.inline_size,
        ),
        relative_offset,
        result,
      );
    }
    baselines
  }

  /// Blink's `PlaceOutOfFlowItems`: the static positions of the grid's out-of-flow children, in
  /// their grid areas or, when another box contains them, in the content box. Keeps those that start
  /// on a later page in `grid`.
  fn place_out_of_flow(&mut self, grid: &mut SizedGrid, block_size: LayoutUnit) {
    let inline_size = self.inline_size.unwrap_or_default();
    let (container, direction) = (self.frame.style, self.direction());
    let claims =
      ContainingBlockClaims::of(&self.frame.tree.layout_box(self.frame.node).context.style);
    let inset = |edges: LogicalBoxStrut| {
      LogicalRect::new(
        edges.inline_start,
        edges.block_start,
        (inline_size - edges.inline_sum()).clamp_negative_to_zero(),
        (block_size - edges.block_sum()).clamp_negative_to_zero(),
      )
    };
    let border = container.border.map(LayoutUnit::from_float);
    let padding_box = inset(LogicalBoxStrut::from_physical(border, direction));
    let content_box = inset(self.border_padding);
    let consumed = self.frame.previously_consumed_block_size();
    let geometry = &grid.geometry;

    grid.out_of_flow.retain(|&node| {
      let tree = &self.frame.tree;
      let style = tree.layout_style(node);
      let is_contained = match style.position {
        Position::Absolute => claims.absolute,
        Position::Fixed => claims.fixed,
        _ => false,
      };
      let area = if is_contained {
        geometry.out_of_flow_area(padding_box, style)
      } else {
        content_box
      };
      let mut position = static_position(area, style, container, tree.is_replaced(node));

      position.offset.y -= consumed;

      #[cfg(feature = "fragmentation")]
      if self.starts_on_later_page(position.offset.y) {
        return true;
      }

      self.frame.out_of_flow.push(OutOfFlowCandidate::new(
        node,
        position.converted(direction, inline_size),
      ));
      false
    });
  }

  fn layout(&mut self, inline_size: LayoutUnit) -> Result<LayoutResult, LayoutStatus> {
    #[cfg(feature = "fragmentation")]
    {
      let node = self.frame.node;

      self.frame.builder.has_non_visible_block_overflow =
        self.frame.tree.has_non_visible_block_overflow(node);
    }
    self.frame.begin(self.border_padding, inline_size);

    #[cfg(feature = "fragmentation")]
    let (mut grid, baselines) = self.lay_out_page();
    #[cfg(not(feature = "fragmentation"))]
    let (mut grid, baselines) = {
      let grid = self.size();
      let baselines = self.place_items(&grid);

      (grid, baselines)
    };

    let block_size = self.block_size(
      grid.intrinsic_block_size,
      self.frame.border_padding_for_size(self.border_padding),
    );
    #[cfg(feature = "fragmentation")]
    let (fragment_block_size, intrinsic_block_size) = self.finish_page(&grid, block_size)?;
    #[cfg(not(feature = "fragmentation"))]
    let (fragment_block_size, intrinsic_block_size) = (block_size, grid.intrinsic_block_size);

    self.place_out_of_flow(&mut grid, block_size);

    let space = self.frame.space;
    let [first_baseline, last_baseline] = baselines.finish(&grid.geometry.data);
    // Only the out-of-flow boxes a grid contains read its tracks later.
    let claims =
      ContainingBlockClaims::of(&self.frame.tree.layout_box(self.frame.node).context.style);
    let is_read_later = claims.absolute || claims.fixed || self.frame.node == BoxId::ROOT;
    let mut result = LayoutResult {
      content: is_read_later.then(|| FragmentContent::Grid(Rc::clone(&grid.geometry))),
      intrinsic_block_size,
      bfc_line_offset: space.bfc_offset.line_offset,
      bfc_block_offset: Some(space.bfc_offset.block_offset),
      first_baseline,
      last_baseline,
      ..LayoutResult::of_box(
        LogicalSize::new(inline_size, fragment_block_size),
        self.frame.style,
        space,
      )
    };

    #[cfg(feature = "fragmentation")]
    self.keep_for_next_page(grid);
    self.frame.lay_out_out_of_flow(&mut result);
    Ok(self.frame.finish(result))
  }

  /// Blink's `ComputeMinMaxSizes`, those of a subgrid the columns its root grid sized.
  pub(crate) fn compute_min_max_sizes(mut self, minimum_only: bool) -> MinMaxSizesResult {
    let padding = self.border_padding.inline_sum();

    if let Some(subtree) = &self.frame.space.grid_layout_subtree {
      let size = subtree.data.columns.tracks.total_span_size();

      return MinMaxSizesResult::new(MinMaxSizes::both(size.unwrap_or_default()) + padding, false);
    }

    // An inline-size-contained grid sizes its columns as if it had no items.
    let mut grids = self.build_tree(self.frame.style.contains_inline_size()).0;
    let mut measure = |constraint| {
      self.size_grid(&mut grids, constraint);
      grids.grids[0]
        .data
        .columns
        .tracks
        .total_span_size()
        .unwrap_or_default()
    };
    let max_size = if minimum_only {
      LayoutUnit::ZERO
    } else {
      measure(SizingConstraint::MaxContent)
    };
    let min_size = measure(SizingConstraint::MinContent).max(LayoutUnit::ZERO);
    let sizes = MinMaxSizes {
      min_size,
      max_size: max_size.max(min_size),
    };

    MinMaxSizesResult::new(sizes + padding, grids.has_block_size_dependent_item)
  }
}
