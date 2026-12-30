//! The items of a grid and of its subgrids, placed, and the tracks they cut it into.
//!
//! Follows Blink's [`GridSizingTree`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/grid/grid_sizing_tree.cc)
//! building in `GridLayoutAlgorithm` under the notice in LICENSE-CHROMIUM.

use std::{mem::take, rc::Rc};

use super::{
  Axes, Axis, GridLayoutAlgorithm,
  item::{GridItem, GridItems, ItemPlace},
  lines::{GridArea, GridLineResolver, GridSpan},
  placement::{GridPlacementData, place_items},
  style::Repeat,
  subgrid::{GridData, GridSizingTree, SizingGrid},
  tracks::{GridTracks, SubgridEdges, TrackBaselines, build_ranges},
};
use crate::{
  layout::{
    fragmentation_layout_input::FragmentationLayoutInput, length_utils::margins_for, tree::BoxId,
  },
  layout_unit::LayoutUnit,
  style::Display,
};

/// The children of a grid.
pub(super) struct PlacedItems {
  pub(super) items: GridItems,
  pub(super) out_of_flow: Vec<BoxId>,
  pub(super) placement: Rc<GridPlacementData>,
  /// Whether the items lie elsewhere than in the last layout.
  is_changed: bool,
}

impl<'r> GridLayoutAlgorithm<'_, 'r> {
  /// Blink's `CalculateAutomaticRepetitions`: how often an auto repeater repeats, one of tracks up
  /// to the grid's maximum size or, when unbounded, until it reaches its minimum, and one of line
  /// names over the lines `span` leaves.
  fn repetitions(&self, axis: Axis, span: GridSpan) -> usize {
    let template = &self.style.axes[axis].template;
    let list = &template.list;
    let Some(repeat_size) = list.auto_repeat_size else {
      return 0;
    };

    if list.is_subgridded {
      let (lines, count) = (span.size(), template.line_count);

      return if span.is_definite && count <= lines && repeat_size <= lines {
        (lines - count + 1) / repeat_size
      } else {
        0
      };
    }

    let available = &self.available[axis];
    let gap = self.gutter(axis, LayoutUnit::ZERO);
    let (mut fixed, mut repeated) = (LayoutUnit::ZERO, LayoutUnit::ZERO);

    for repeater in &list.repeaters {
      let mut size = LayoutUnit::ZERO;

      for index in 0..repeater.size {
        let track = list.track(repeater, index);

        if track.is_intrinsic() {
          return 0;
        }

        let basis = Some(available.min);
        let breadth = track.min.resolve(basis).max(track.max.resolve(basis));

        let breadth = breadth.unwrap_or_default();

        size += gap
          + match repeater.repeat {
            Repeat::Count(_) => breadth,
            Repeat::AutoFill | Repeat::AutoFit => breadth.max(LayoutUnit::from_int(1)),
          };
      }
      match repeater.repeat {
        Repeat::Count(count) => fixed += size * count as i32,
        Repeat::AutoFill | Repeat::AutoFit => repeated = size,
      }
    }
    fixed -= gap;

    let count = if available.max == LayoutUnit::MAX {
      ((available.min - fixed) / repeated).ceil()
    } else {
      ((available.max - fixed) / repeated).floor()
    };

    usize::try_from(count).unwrap_or(0).max(1)
  }

  /// The grid's lines, a subgrid's those of an area of its `parent`.
  pub(super) fn lines(
    &self,
    parent: Option<(Rc<GridLineResolver>, GridArea)>,
  ) -> Rc<GridLineResolver> {
    let area = parent.as_ref().map(|(_, area)| *area).unwrap_or_default();

    Rc::new(GridLineResolver::new(
      Rc::clone(&self.style),
      self.direction(),
      Axes::of(|axis| self.repetitions(axis, area[axis])),
      parent,
    ))
  }

  /// The grid's children placed in `lines`, where the last layout placed them unless its parent
  /// `is_changed`.
  pub(super) fn place_children(
    &mut self,
    lines: Rc<GridLineResolver>,
    is_changed: bool,
  ) -> PlacedItems {
    let cache = &self.frame.tree.node_state(self.frame.node).layout_grid;
    let kept = cache
      .as_ref()
      .and_then(|cache| cache.placement.clone())
      .filter(|placement| !is_changed && placement.lines == lines);
    let is_changed = kept.is_none();
    let placement = kept.unwrap_or_else(|| {
      let tree = &*self.frame.tree;
      let styles: Vec<_> = tree
        .child_nodes(self.frame.node)
        .iter()
        .map(|&node| tree.layout_style(node))
        .filter(|style| style.display != Display::None && !style.is_out_of_flow())
        .collect();

      Rc::new(place_items(&self.style, lines, &styles))
    });

    self
      .frame
      .tree
      .node_state_mut(self.frame.node)
      .layout_grid
      .get_or_insert_default()
      .placement = Some(Rc::clone(&placement));
    self.children_placed_as(placement, is_changed)
  }

  /// The grid's children where `placement` has them.
  pub(super) fn children_placed_as(
    &self,
    placement: Rc<GridPlacementData>,
    is_changed: bool,
  ) -> PlacedItems {
    let tree = &*self.frame.tree;
    let standalone = Axes::of(|axis| placement.lines.has_standalone_axis(axis));
    let mut areas = placement.areas.iter();
    let mut out_of_flow = Vec::new();
    let mut items = Vec::new();

    for &node in tree.child_nodes(self.frame.node).iter() {
      let style = tree.layout_style(node);

      if style.display == Display::None {
        continue;
      }
      if style.is_out_of_flow() {
        out_of_flow.push(node);
        continue;
      }

      let mut item = GridItem::new(
        node,
        style,
        self.frame.style,
        tree.is_replaced(node),
        standalone,
      );

      if let Some(area) = areas.next() {
        for axis in Axis::BOTH {
          item[axis].span = area[axis];
        }
      }
      items.push(item);
    }
    PlacedItems {
      items: GridItems::new(items),
      out_of_flow,
      placement,
      is_changed,
    }
  }

  /// Blink's `BuildGridSizingTree`, without the grid's children when `ignores_children`.
  pub(super) fn build_tree(
    &mut self,
    ignores_children: bool,
  ) -> (GridSizingTree, Vec<BoxId>, Rc<GridPlacementData>) {
    let lines = self.lines(None);
    let mut placed = if ignores_children {
      PlacedItems {
        items: GridItems::default(),
        out_of_flow: Vec::new(),
        placement: Rc::new(place_items(&self.style, lines, &[])),
        is_changed: false,
      }
    } else {
      self.place_children(lines, false)
    };
    let mut tree = GridSizingTree::default();
    let items = take(&mut placed.items);

    self.build_subtree(
      &mut tree,
      None,
      items,
      Rc::clone(&placed.placement),
      placed.is_changed,
    );
    (tree, placed.out_of_flow, placed.placement)
  }

  /// Adds the grid and its subgrids to `tree`. A subgrid needs the tracks around it before they are
  /// cut at the lines of its own items, so a grid with subgrids cuts them twice.
  fn build_subtree(
    &mut self,
    tree: &mut GridSizingTree,
    parent: Option<ItemPlace>,
    items: GridItems,
    placement: Rc<GridPlacementData>,
    is_changed: bool,
  ) {
    let index = tree.grids.len();
    let data = self.cut_tracks(&placement, &items);

    tree.grids.push(SizingGrid {
      node: self.frame.node,
      items,
      parent,
      data,
      placement: Rc::clone(&placement),
      end: index + 1,
    });
    if tree.grids[index]
      .items
      .own()
      .iter()
      .any(GridItem::is_subgrid)
    {
      let mut data = take(&mut tree.grids[index].data);

      for axis in Axis::BOTH {
        self.build_sets(tree, parent, axis, &mut data);
        if data[axis].tracks.is_own {
          data[axis].tracks.place_sets(LayoutUnit::ZERO, |set| {
            set.size.is_definite().then_some(set.base_size)
          });
        }
      }
      for item_index in 0..tree.grids[index].items.all.len() {
        let child_index = tree.grids.len();
        let item = &mut tree.grids[index].items.all[item_index];

        if !item.is_subgrid() {
          continue;
        }
        item.subgrid_index = child_index;
        for axis in Axis::BOTH {
          item[axis].locate_in(&data[axis].tracks);
        }

        // Blink's `SubgriddedAreaInParent`.
        let area = Axes::of(|axis| {
          if item[axis].is_subgridded {
            item[axis].span
          } else {
            GridSpan::default()
          }
        });
        let node = item.node;
        let (space, _) =
          self.item_space(&tree.grids[index].items.all[item_index], &data, None, None);
        let input = FragmentationLayoutInput::default();
        let mut subgrid =
          GridLayoutAlgorithm::for_subgrid(self.frame.tree, node, &space, &input, None);
        let lines = subgrid.lines(Some((Rc::clone(&placement.lines), area)));
        let placed = subgrid.place_children(lines, is_changed);

        // The subgrids of this one read its tracks through its place in the tree.
        tree.grids[index].data = data;
        subgrid.build_subtree(
          tree,
          Some((index, item_index)),
          placed.items,
          placed.placement,
          placed.is_changed,
        );
        data = take(&mut tree.grids[index].data);
      }

      let mut items = take(&mut tree.grids[index].items);

      self.add_subgridded_items(tree, &mut items);
      tree.grids[index].data = self.cut_tracks(&placement, &items);
      tree.grids[index].items = items;
    }

    let end = tree.grids.len();
    let grid = &mut tree.grids[index];

    grid.end = end;
    tree.has_baselines |= Axis::BOTH
      .into_iter()
      .any(|axis| grid.data[axis].baselines.is_some());
  }

  /// Adds the items of subgrids that size this grid's tracks after its own, in its lines.
  fn add_subgridded_items(&self, tree: &GridSizingTree, items: &mut GridItems) {
    let mut index = 0;

    // The items added are walked too, so a nested subgrid counts as well.
    while index < items.all.len() {
      let subgrid = &items.all[index];

      if Axis::BOTH.into_iter().any(|axis| subgrid[axis].sizes_items) {
        let grid = subgrid.subgrid_index;
        let added: Vec<_> = tree.grids[grid]
          .items
          .own()
          .iter()
          .enumerate()
          .map(|(index, item)| {
            let direction = self.frame.tree.layout_style(item.node).direction;

            item.in_parent_grid(subgrid, (grid, index), direction != self.direction())
          })
          .collect();

        items.all.extend(added);
      }
      index += 1;
    }
  }

  /// The tracks of the axes the grid sizes itself, cut at the lines of `items`.
  fn cut_tracks(&self, placement: &GridPlacementData, items: &GridItems) -> GridData {
    let mut data = GridData::default();

    for axis in Axis::BOTH {
      if !placement.lines.has_standalone_axis(axis) {
        continue;
      }

      let shares_baselines = items
        .all
        .iter()
        .any(|item| item[axis].is_sized && item[axis].asks_for_baseline());
      let areas = self.style.areas.as_ref();

      data[axis].baselines = shares_baselines.then(TrackBaselines::default);
      data[axis].tracks = GridTracks::new(build_ranges(
        &self.style.axes[axis],
        areas.map_or(0, |areas| areas.track_count[axis]),
        placement.lines.auto_repetitions[axis],
        placement.start_offset[axis],
        items
          .all
          .iter()
          .filter(|item| item.is_in_tracks(axis))
          .map(|item| item[axis].span),
      ));
    }
    data
  }

  /// The sets of the grid's tracks in `axis` before sizing, or the tracks its `parent` gives it.
  pub(super) fn build_sets(
    &self,
    tree: &GridSizingTree,
    parent: Option<ItemPlace>,
    axis: Axis,
    data: &mut GridData,
  ) {
    if data[axis].tracks.is_own {
      data[axis].tracks.build_sets(
        &self.style.axes[axis],
        self.available[axis].size,
        self.gutter(axis, LayoutUnit::ZERO),
      );
    } else if let Some(place) = parent {
      let (item, outer) = tree.item(place);
      let tracks = &outer[axis].tracks;

      data[axis].tracks = tracks.for_subgrid(&self.subgrid_edges(item, tracks, axis));
    }
  }

  /// How the grid, a subgrid that is `item` of its parent, sits in its parent's `tracks`.
  pub(super) fn subgrid_edges(
    &self,
    item: &GridItem,
    tracks: &GridTracks,
    axis: Axis,
  ) -> SubgridEdges {
    let margins = margins_for(
      self.frame.style,
      self.frame.space.percentage_resolution_inline_size,
      self.direction(),
    );

    SubgridEdges {
      ranges: tracks.ranges_of(item[axis].span),
      gutter: self.gutter(axis, tracks.gutter),
      margin: axis.edges(margins),
      border_padding: axis.edges(self.border_padding),
      is_reversed: item.runs_against(axis),
    }
  }
}
