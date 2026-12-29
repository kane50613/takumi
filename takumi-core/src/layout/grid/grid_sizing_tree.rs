//! Blink's [`GridSizingTree`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/grid/grid_sizing_tree.cc)
//! and [`GridLayoutTree`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/grid/grid_data.h):
//! a grid and its nested subgrids in preorder, each node with the size of the subtree it roots, as
//! [`grid_subtree.h`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/grid/grid_subtree.h)
//! describes. A subtree is its root's index.
//!
//! Follows Blink under the notice in LICENSE-CHROMIUM.

use std::rc::Rc;

use rustc_hash::FxHashMap;

use crate::{
  geometry::NodeId,
  layout::grid::{
    grid_data::GridLayoutData,
    grid_item::{GridItemData, GridItems},
    grid_style::GridTrackSizingDirection,
  },
};

/// Blink's `SubgriddedItemData`: an item of a subgrid, with its data in the subgrid that holds it,
/// whichever ancestor grid sizes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SubgriddedItemData {
  pub(crate) item_index_in_parent: usize,
  pub(crate) parent_grid_index: usize,
}

impl SubgriddedItemData {
  /// The item, in its parent grid's lines.
  pub(crate) fn item<'t>(&self, sizing_tree: &'t GridSizingTree) -> &'t GridItemData {
    &sizing_tree.tree_data[self.parent_grid_index].grid_items[self.item_index_in_parent]
  }

  /// Blink's `ParentLayoutData`.
  pub(crate) fn parent_layout_data<'t>(
    &self,
    sizing_tree: &'t GridSizingTree,
  ) -> &'t GridLayoutData {
    &sizing_tree.tree_data[self.parent_grid_index].layout_data
  }
}

/// Blink's `GridSizingTree::GridTreeNode`.
#[derive(Debug, Clone)]
pub(crate) struct GridTreeNode {
  pub(crate) node: NodeId,
  pub(crate) grid_items: GridItems,
  pub(crate) parent: Option<SubgriddedItemData>,
  pub(crate) layout_data: GridLayoutData,
  pub(crate) subtree_size: usize,
}

/// Blink's `GridSizingTree`.
#[derive(Debug, Default)]
pub(crate) struct GridSizingTree {
  tree_data: Vec<GridTreeNode>,
  subgrid_index_lookup_map: FxHashMap<NodeId, usize>,
  subgridded_item_data_lookup_map: FxHashMap<NodeId, SubgriddedItemData>,
  tree_has_baselines: bool,
  has_subgrid_with_indefinite_standalone_axis: bool,
  has_block_size_dependent_grid_item: bool,
  has_deferred_subgrid_baseline: bool,
}

impl GridSizingTree {
  /// Blink's `AddToPreorderTraversal`: the index of `node`.
  pub(crate) fn add_to_preorder_traversal(
    &mut self,
    node: NodeId,
    parent: Option<SubgriddedItemData>,
  ) -> usize {
    let index = self.tree_data.len();

    self.subgrid_index_lookup_map.insert(node, index);
    self.tree_data.push(GridTreeNode {
      node,
      parent,
      grid_items: GridItems::default(),
      layout_data: GridLayoutData::default(),
      subtree_size: 1,
    });
    index
  }

  /// Blink's `SetSizingNodeData` for the node at `index`, whose subgrids' subtrees follow it: its
  /// subtree's size, and where to look up the items it hands an ancestor to size.
  pub(crate) fn set_sizing_node_data(
    &mut self,
    index: usize,
    grid_items: GridItems,
    layout_data: GridLayoutData,
  ) {
    let has_standalone_columns =
      !layout_data.has_subgridded_axis(GridTrackSizingDirection::ForColumns);
    let has_standalone_rows = !layout_data.has_subgridded_axis(GridTrackSizingDirection::ForRows);
    for (item_index, item) in grid_items.iter().enumerate() {
      if (has_standalone_columns || item.has_subgridded_columns)
        && (has_standalone_rows || item.has_subgridded_rows)
      {
        continue;
      }
      self.subgridded_item_data_lookup_map.insert(
        item.node,
        SubgriddedItemData {
          item_index_in_parent: item_index,
          parent_grid_index: index,
        },
      );
    }

    if layout_data.has_baselines(GridTrackSizingDirection::ForColumns)
      || layout_data.has_baselines(GridTrackSizingDirection::ForRows)
    {
      self.tree_has_baselines = true;
    }

    let subtree_size = self.tree_data.len() - index;
    let tree_node = &mut self.tree_data[index];

    tree_node.subtree_size = subtree_size;
    tree_node.grid_items = grid_items;
    tree_node.layout_data = layout_data;
  }

  pub(crate) fn node(&self, index: usize) -> &GridTreeNode {
    &self.tree_data[index]
  }

  pub(crate) fn node_mut(&mut self, index: usize) -> &mut GridTreeNode {
    &mut self.tree_data[index]
  }

  /// The indices of the subtrees the subtree at `index` holds, in its items' order: Blink's
  /// `FirstChild` and `NextSibling`.
  pub(crate) fn children(&self, index: usize) -> impl Iterator<Item = usize> + '_ {
    let end = index + self.node(index).subtree_size;
    let mut next = index + 1;
    std::iter::from_fn(move || {
      if next >= end {
        return None;
      }
      let child = next;
      next += self.node(child).subtree_size;
      Some(child)
    })
  }

  /// Blink's `LookupSubgriddedItemData`.
  pub(crate) fn lookup_subgridded_item_data(&self, item: &GridItemData) -> SubgriddedItemData {
    self.subgridded_item_data_lookup_map[&item.node]
  }

  pub(crate) fn local_item<'a>(
    &'a self,
    index: usize,
    item: &'a GridItemData,
  ) -> (&'a GridItemData, &'a GridLayoutData) {
    if item.is_subgridded_to_parent_grid {
      let parent = self.lookup_subgridded_item_data(item);
      (parent.item(self), parent.parent_layout_data(self))
    } else {
      (item, &self.node(index).layout_data)
    }
  }

  /// Blink's `LookupSubgridIndex`.
  pub(crate) fn lookup_subgrid_index(&self, node: NodeId) -> usize {
    self.subgrid_index_lookup_map[&node]
  }

  /// Blink's `HasBaselines`, which counts the subgrids too.
  pub(crate) fn has_baselines(&self) -> bool {
    self.tree_has_baselines
  }

  pub(crate) fn has_subgrid_with_indefinite_standalone_axis(&self) -> bool {
    self.has_subgrid_with_indefinite_standalone_axis
  }

  pub(crate) fn set_subgrid_has_indefinite_standalone_axis(&mut self) {
    self.has_subgrid_with_indefinite_standalone_axis = true;
  }

  /// Blink's `HasBlockSizeDependentGridItem`, any item at any depth.
  pub(crate) fn has_block_size_dependent_grid_item(&self) -> bool {
    self.has_block_size_dependent_grid_item
  }

  pub(crate) fn set_has_block_size_dependent_grid_item(&mut self) {
    self.has_block_size_dependent_grid_item = true;
  }

  /// Blink's `HasDeferredSubgridBaseline`: whether track sizing left a nested subgrid's baseline
  /// for the standalone-axes pass, its geometry unresolved.
  pub(crate) fn has_deferred_subgrid_baseline(&self) -> bool {
    self.has_deferred_subgrid_baseline
  }

  pub(crate) fn set_has_deferred_subgrid_baseline(&mut self) {
    self.has_deferred_subgrid_baseline = true;
  }

  /// Blink's `FinalizeTree`.
  pub(crate) fn finalize_tree(&self) -> Rc<GridLayoutTree> {
    Rc::new(self.finalize_subtree_at(0))
  }

  /// Blink's `FinalizeSubtreeAt`: the layout data of the subtree at `subtree_root`, itself at
  /// index zero.
  pub(crate) fn finalize_subtree_at(&self, subtree_root: usize) -> GridLayoutTree {
    let subtree_size = self.tree_data[subtree_root].subtree_size;
    let mut tree_data: Vec<GridLayoutTreeNode> = self.tree_data
      [subtree_root..subtree_root + subtree_size]
      .iter()
      .map(|node| GridLayoutTreeNode {
        has_unresolved_geometry: node.layout_data.has_indefinite_set(),
        layout_data: node.layout_data.clone(),
        subtree_size: node.subtree_size,
      })
      .collect();

    // A subtree is unresolved when any node in it is.
    for index in (0..subtree_size).rev() {
      if tree_data[index].has_unresolved_geometry || tree_data[index].subtree_size == 1 {
        continue;
      }

      let next_subtree_index = index + tree_data[index].subtree_size;
      let mut child = index + 1;

      while child < next_subtree_index && !tree_data[index].has_unresolved_geometry {
        tree_data[index].has_unresolved_geometry = tree_data[child].has_unresolved_geometry;
        child += tree_data[child].subtree_size;
      }
    }
    GridLayoutTree { tree_data }
  }
}

/// Blink's `GridLayoutTree::GridTreeNode`.
#[derive(Debug, Clone, PartialEq)]
struct GridLayoutTreeNode {
  pub(crate) has_unresolved_geometry: bool,
  pub(crate) layout_data: GridLayoutData,
  pub(crate) subtree_size: usize,
}

/// Blink's `GridLayoutTree`: the finalized tracks of a grid and its subgrids, which a subgrid lays
/// out in.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct GridLayoutTree {
  tree_data: Vec<GridLayoutTreeNode>,
}

/// Blink's `GridLayoutSubtree`: the subtree of a layout tree a subgrid lays out with, which its
/// constraint space hands it.
#[derive(Debug, Clone)]
pub(crate) struct GridLayoutSubtree {
  layout_tree: Rc<GridLayoutTree>,
  subtree_root: usize,
}

impl PartialEq for GridLayoutSubtree {
  /// Blink's `operator==`, which compares the subtrees' nodes, so a subgrid's kept layout serves
  /// only the tracks it laid out in.
  fn eq(&self, other: &Self) -> bool {
    self.nodes() == other.nodes()
  }
}

impl GridLayoutSubtree {
  pub(crate) fn new(layout_tree: Rc<GridLayoutTree>) -> Self {
    Self::at(layout_tree, 0)
  }

  /// The subtree of `layout_tree` rooted at `subtree_root`.
  pub(crate) fn at(layout_tree: Rc<GridLayoutTree>, subtree_root: usize) -> Self {
    Self {
      layout_tree,
      subtree_root,
    }
  }

  fn nodes(&self) -> &[GridLayoutTreeNode] {
    let size = self.root().subtree_size;

    &self.layout_tree.tree_data[self.subtree_root..self.subtree_root + size]
  }

  fn root(&self) -> &GridLayoutTreeNode {
    &self.layout_tree.tree_data[self.subtree_root]
  }

  /// Blink's `FirstChild` and `NextSibling`: the subtrees of the subgrids of this one's root, in
  /// its items' order.
  pub(crate) fn children(&self) -> impl Iterator<Item = Self> + '_ {
    let end = self.subtree_root + self.root().subtree_size;
    let mut next = self.subtree_root + 1;
    std::iter::from_fn(move || {
      if next >= end {
        return None;
      }
      let child = Self::at(Rc::clone(&self.layout_tree), next);
      next += child.root().subtree_size;
      Some(child)
    })
  }

  /// Blink's `HasUnresolvedGeometry`.
  pub(crate) fn has_unresolved_geometry(&self) -> bool {
    self.root().has_unresolved_geometry
  }

  /// Blink's `LayoutData`.
  pub(crate) fn layout_data(&self) -> &GridLayoutData {
    &self.root().layout_data
  }
}
