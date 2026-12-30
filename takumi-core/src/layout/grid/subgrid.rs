//! A grid with its nested subgrids: the tree track sizing works on, and the finished tracks each
//! subgrid lays out in, as Blink's
//! [`GridSizingTree`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/grid/grid_sizing_tree.cc)
//! and [`GridLayoutTree`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/grid/grid_data.h).
//!
//! Follows Blink under the notice in LICENSE-CHROMIUM.

use std::{iter::successors, rc::Rc};

use super::{
  Axes, Axis,
  item::{GridItem, GridItems, ItemPlace},
  placement::GridPlacementData,
  tracks::{GridTracks, TrackBaselines},
};
use crate::{
  layout::{min_max_sizes::MinMaxSizes, tree::BoxId},
  layout_unit::LayoutUnit,
};

/// The tracks of one axis, and the baselines they share where an item aligns one.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct GridAxis {
  pub(super) tracks: GridTracks,
  pub(super) baselines: Option<TrackBaselines>,
}

/// Blink's `GridLayoutData`.
pub(super) type GridData = Axes<GridAxis>;

impl GridData {
  /// Blink's `IsSubgridWithStandaloneAxis`: whether a parent grid sizes the other axis alone.
  pub(super) fn is_standalone_in(&self, axis: Axis) -> bool {
    self[axis].tracks.is_own && !self[axis.opposite()].tracks.is_own
  }

  /// Blink's `OnlySubgriddedCollection`.
  fn inherited_tracks(&self) -> &GridTracks {
    if self.columns.tracks.is_own {
      &self.rows.tracks
    } else {
      &self.columns.tracks
    }
  }

  pub(super) fn baseline(&self, axis: Axis, item: &GridItem) -> Option<LayoutUnit> {
    self[axis].baselines.as_ref()?.get(item[axis].sets.0)
  }
}

/// A grid in a [`GridSizingTree`].
#[derive(Debug)]
pub(super) struct SizingGrid {
  pub(super) node: BoxId,
  pub(super) items: GridItems,
  /// Where the tree holds a subgrid as an item of its parent.
  pub(super) parent: Option<ItemPlace>,
  pub(super) data: GridData,
  pub(super) placement: Rc<GridPlacementData>,
  /// The index after the last subgrid in this one.
  pub(super) end: usize,
}

/// Blink's `GridSizingTree`: a grid and the subgrids in it, in preorder.
#[derive(Debug, Default)]
pub(super) struct GridSizingTree {
  pub(super) grids: Vec<SizingGrid>,
  pub(super) has_baselines: bool,
  pub(super) has_indefinite_subgrid: bool,
  /// Whether the inline size of an item at any depth depends on its block size.
  pub(super) has_block_size_dependent_item: bool,
  /// Whether track sizing left the baseline of a nested subgrid for later, its tracks unresolved.
  pub(super) has_deferred_baseline: bool,
}

impl GridSizingTree {
  /// The indices of the subgrids of grid `index`, in its items' order.
  pub(super) fn children(&self, index: usize) -> impl Iterator<Item = usize> + '_ {
    let end = self.grids[index].end;

    let inside = move |child: usize| (child < end).then_some(child);

    successors(inside(index + 1), move |&child| {
      inside(self.grids[child].end)
    })
  }

  pub(super) fn item(&self, (grid, item): ItemPlace) -> (&GridItem, &GridData) {
    (&self.grids[grid].items.all[item], &self.grids[grid].data)
  }

  /// `item` of grid `index` in the lines of the grid that holds it, and that grid's tracks.
  pub(super) fn local_item<'t>(
    &'t self,
    index: usize,
    item: &'t GridItem,
  ) -> (&'t GridItem, &'t GridData) {
    match item.stands_for {
      Some(place) => self.item(place),
      None => (item, &self.grids[index].data),
    }
  }

  /// Blink's `FinalizeSubtreeAt`: the finished tracks of grid `root` and of each subgrid in it.
  pub(super) fn finish(&self, root: usize) -> Vec<Rc<GridSubtree>> {
    let mut finished: Vec<Rc<GridSubtree>> = Vec::new();

    // In reverse, so that a grid comes after its subgrids.
    for index in (root..self.grids[root].end).rev() {
      let data = self.grids[index].data.clone();
      let children: Vec<_> = self
        .children(index)
        .map(|child| Rc::clone(&finished[self.grids[root].end - 1 - child]))
        .collect();

      finished.push(Rc::new(GridSubtree {
        is_unresolved: data.columns.tracks.has_indefinite_set()
          || data.rows.tracks.has_indefinite_set()
          || children.iter().any(|child| child.is_unresolved),
        data,
        placement: Rc::clone(&self.grids[index].placement),
        children,
      }));
    }
    finished.reverse();
    finished
  }
}

/// Blink's `GridLayoutSubtree`: the finished tracks of a grid and its subgrids, which the
/// constraint space hands a subgrid to lay out in. Equal ones lay it out the same.
#[derive(Debug, PartialEq)]
pub(crate) struct GridSubtree {
  pub(super) data: GridData,
  /// Where the grid's children lie in the lines of its tracks. The box keeps the placement of its
  /// last layout, which another grid around it or none may have given other lines.
  pub(super) placement: Rc<GridPlacementData>,
  /// The subgrids, in the order of the grid's items.
  pub(super) children: Vec<Rc<GridSubtree>>,
  /// Whether a set in it is still indefinite.
  pub(super) is_unresolved: bool,
}

/// What a grid keeps across its layouts, Blink's `LayoutGrid`.
#[derive(Debug, Clone, Default)]
pub(crate) struct GridCache {
  pub(super) placement: Option<Rc<GridPlacementData>>,
  subgrid_sizes: Option<Box<(GridTracks, MinMaxSizes)>>,
}

impl GridCache {
  /// The intrinsic sizes of a subgrid in its standalone axis.
  pub(super) fn subgrid_sizes(&self) -> Option<MinMaxSizes> {
    self.subgrid_sizes.as_ref().map(|cached| cached.1)
  }

  /// Keeps `sizes` for as long as the tracks the subgrid takes from its parent stay those in
  /// `data`.
  pub(super) fn keep_subgrid_sizes(&mut self, sizes: MinMaxSizes, data: &GridData) {
    self.subgrid_sizes = Some(Box::new((data.inherited_tracks().clone(), sizes)));
  }

  /// Drops the sizes when `is_stale` or when the tracks in `data` are others, and says whether.
  pub(super) fn refresh_subgrid_sizes(&mut self, data: &GridData, is_stale: bool) -> bool {
    let is_stale = is_stale
      || self
        .subgrid_sizes
        .as_ref()
        .is_some_and(|cached| cached.0 != *data.inherited_tracks());

    if is_stale {
      self.subgrid_sizes = None;
    }
    is_stale
  }
}
