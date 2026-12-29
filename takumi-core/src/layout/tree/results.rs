//! What a layout leaves for paint: each box's fragments and children.

#[cfg(feature = "fragmentation")]
use std::ops::Range;

use rustc_hash::FxHashMap;
use smallvec::SmallVec;

#[cfg(feature = "fragmentation")]
use crate::layout::{
  block_break_token::BlockBreakToken,
  page_sizes::{PageSizer, PageSizes},
  paged_layout::PagedLayout,
};
#[cfg(feature = "fragmentation")]
use crate::layout_unit::LayoutUnit;

use crate::{
  geometry::{AvailableSpace, ComputedLayout, NodeId, Point, Size},
  layout::{layout_result::FragmentContent, layout_view::LayoutView},
  style::Affine,
};

use super::LayoutTree;
use super::render_node::RenderNode;

/// A render-tree child paired with its layout node id.
#[derive(Debug, Clone)]
pub struct OrderedChild {
  /// Index of the child, or of the inline box holding it, in its parent's render order.
  pub render_index: usize,
  /// Layout node id.
  pub node_id: NodeId,
  /// Containing block the child was hoisted to, if out-of-flow.
  pub hoisted_cb: Option<NodeId>,
}

/// Each visited node's placement and content box, so a hoisted out-of-flow child resolves against
/// its containing block rather than its box-tree parent.
pub(crate) struct ContainingBlocks<P = Affine> {
  placements: FxHashMap<NodeId, P>,
  content_boxes: FxHashMap<NodeId, Size<Option<f32>>>,
}

impl<P> Default for ContainingBlocks<P> {
  fn default() -> Self {
    Self {
      placements: FxHashMap::default(),
      content_boxes: FxHashMap::default(),
    }
  }
}

impl<P: Copy> ContainingBlocks<P> {
  /// Records the placement a node's children start from.
  pub(crate) fn record_placement(&mut self, node_id: NodeId, placement: P) {
    self.placements.insert(node_id, placement);
  }

  /// Records the content box a node lays its children out in.
  pub fn record_content_box(&mut self, node_id: NodeId, content_box: Size<Option<f32>>) {
    self.content_boxes.insert(node_id, content_box);
  }

  /// The placement and container size a child resolves against: its containing block's when
  /// hoisted, else the parent's.
  pub fn base_for(
    &self,
    hoisted_cb: Option<NodeId>,
    parent_placement: P,
    parent_content_box: Size<Option<f32>>,
  ) -> (P, Size<Option<f32>>) {
    match hoisted_cb {
      Some(cb) => (
        self
          .placements
          .get(&cb)
          .copied()
          .unwrap_or(parent_placement),
        self
          .content_boxes
          .get(&cb)
          .copied()
          .unwrap_or(parent_content_box),
      ),
      None => (parent_placement, parent_content_box),
    }
  }

  /// The placement a child resolves against, or `None` when it was hoisted to the containing block
  /// `hoisted_cb`, which none of the recorded nodes is.
  pub(crate) fn recorded_placement_for(
    &self,
    hoisted_cb: Option<NodeId>,
    parent_placement: P,
  ) -> Option<P> {
    match hoisted_cb {
      Some(cb) => self.placements.get(&cb).copied(),
      None => Some(parent_placement),
    }
  }
}

/// Immutable per-node layout output after computing a tree.
#[derive(Default)]
pub struct LayoutResults {
  /// A preorder id has a slot only if its box participates in layout. Inline spans
  /// can share their block's lines without taking a layout input or fragment.
  pub(super) slots: Vec<u32>,
  pub(in crate::layout) nodes: Vec<LayoutResultNode>,
  /// The boxes each box positioned as their containing block.
  pub(in crate::layout) hoisted_children: FxHashMap<NodeId, Vec<NodeId>>,
}

pub(in crate::layout) struct LayoutResultNode {
  pub(super) id: NodeId,
  pub(in crate::layout) fragments: Fragments,
  pub(in crate::layout) box_children: Box<[OrderedChild]>,
  #[cfg(feature = "fragmentation")]
  pub(in crate::layout) child_links: Option<Box<ChildLinks>>,
}

impl LayoutResults {
  pub(in crate::layout) fn get(&self, node: NodeId) -> Option<&LayoutResultNode> {
    self.nodes.get(*self.slots.get(usize::from(node))? as usize)
  }

  pub(super) fn slot(&self, node: NodeId) -> usize {
    self.slots[usize::from(node)] as usize
  }

  pub(in crate::layout) fn node_mut(&mut self, node: NodeId) -> &mut LayoutResultNode {
    let slot = self.slot(node);
    &mut self.nodes[slot]
  }

  #[cfg(all(test, feature = "fragmentation"))]
  pub(in crate::layout) fn ids(&self) -> impl DoubleEndedIterator<Item = NodeId> + '_ {
    self.nodes.iter().map(|node| node.id)
  }

  /// Lays out the tree under `root`, a box its parent placed, in `available_space`. The root's
  /// margins shrink the space but leave its border box at the origin, where the parent expects it.
  pub fn compute(root: &RenderNode, available_space: Size<AvailableSpace>) -> Self {
    let mut results = Self::lay_out(root, available_space, false);

    if let Some(root) = results.nodes.first_mut() {
      root.fragments[0].layout.location = Point::new(0.0, 0.0);
    }
    results
  }

  /// [`Self::compute`] for the root of a document, whose initial containing block fits the root
  /// when `available_space` leaves its width to the content.
  pub fn compute_document(root: &RenderNode, available_space: Size<AvailableSpace>) -> Self {
    let mut results = Self::lay_out(root, available_space, true);

    if let Some(root) = results.nodes.first_mut() {
      root.fragments[0].layout.location = Point::new(0.0, 0.0);
    }
    results
  }

  /// [`Self::compute_document`] for paint, the root at its margin-offset location.
  pub(crate) fn compute_for_paint(
    root: &RenderNode,
    available_space: Size<AvailableSpace>,
  ) -> Self {
    Self::lay_out(root, available_space, true)
  }

  fn lay_out(root: &RenderNode, available_space: Size<AvailableSpace>, is_document: bool) -> Self {
    let mut tree = LayoutTree::from_render_node(root);
    let available_space = if is_document {
      tree.initial_containing_block(available_space)
    } else {
      available_space
    };

    tree.compute_layout(available_space);
    tree.into_results()
  }

  /// The layout as a [`LayoutView`].
  pub fn view(&self) -> LayoutView<'_> {
    LayoutView::Final(self)
  }

  /// Computed layout of a node.
  pub fn layout(&self, node_id: NodeId) -> crate::Result<ComputedLayout> {
    self.view().layout(node_id)
  }

  /// Computed layout of a node's fragment `fragment_index`.
  pub fn fragment_layout(
    &self,
    node_id: NodeId,
    fragment_index: usize,
  ) -> crate::Result<ComputedLayout> {
    self.view().fragment_layout(node_id, fragment_index)
  }

  /// Paint-ordered children of a node.
  pub fn box_children(&self, node_id: NodeId) -> crate::Result<&[OrderedChild]> {
    self.view().box_children(node_id)
  }

  /// [`Self::compute_document`] laid out across pages sized as `sizer` says, with the pages.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn compute_pages(
    root: &RenderNode,
    sizer: PageSizer,
    max_pages: usize,
  ) -> crate::Result<(Self, PageSizes)> {
    let mut layout = PagedLayout::new(root, sizer, max_pages);

    while layout.next_page()? {}

    let sizes = layout.sizes().clone();

    Ok((layout.into_results(), sizes))
  }

  #[cfg(all(test, feature = "fragmentation"))]
  pub(crate) fn fragments(&self, node_id: NodeId) -> crate::Result<&[BoxFragment]> {
    self.view().fragments(node_id)
  }
}

/// A box's fragments, one unless it fragmented.
pub(crate) type Fragments = SmallVec<[BoxFragment; 1]>;

/// Blink's `PhysicalBoxFragment` as takumi keeps it: where its parent placed one fragment of a box.
#[derive(Default)]
#[cfg_attr(test, derive(Debug))]
pub(crate) struct BoxFragment {
  pub(crate) content: Option<FragmentContent>,
  pub(crate) layout: ComputedLayout,
  /// Blink's `IsLineClampClippedFloat` of the layout that placed it.
  pub(crate) is_line_clamp_clipped_float: bool,
  /// Blink's `IsHiddenDueToLayout` of the layout that placed it.
  pub(crate) is_hidden_due_to_layout: bool,
  /// Which of the parent's fragments holds it, as Blink's `PhysicalFragmentLink` in that
  /// fragment's children says.
  #[cfg(feature = "fragmentation")]
  pub(crate) container_fragment_index: usize,
  /// Blink's `PhysicalBoxFragment::GetBreakToken`, none once the box ended.
  #[cfg(feature = "fragmentation")]
  pub(crate) break_token: Option<FragmentBreak>,
  /// Whether the fragment repeats an earlier one, as a table header does on each page.
  pub(crate) is_repeated: bool,
}

/// The parts of a fragment's `BlockBreakToken` that stitch its box's fragments together.
#[cfg(feature = "fragmentation")]
#[derive(Clone, Copy, Debug)]
pub(crate) struct FragmentBreak {
  pub(crate) consumed_block_size: LayoutUnit,
  pub(crate) is_repeated: bool,
  pub(crate) is_at_block_end: bool,
}

#[cfg(feature = "fragmentation")]
impl From<&BlockBreakToken> for FragmentBreak {
  fn from(token: &BlockBreakToken) -> Self {
    Self {
      consumed_block_size: token.consumed_block_size,
      is_repeated: token.is_repeated,
      is_at_block_end: token.is_at_block_end,
    }
  }
}

/// A fragment, the box it belongs to as if no page broke it, and where it starts in that box.
#[derive(Clone, Copy, Debug)]
pub struct StitchedFragment {
  pub(crate) layout: ComputedLayout,
  /// The first fragment's layout, grown to the stitched block size and the box's block-end edge.
  pub(crate) stitched: ComputedLayout,
  pub(crate) block_offset: f32,
  /// Blink's `!IsOnlyForNode`: whether its box has other fragments, a repeated table header's
  /// copies among them.
  pub(crate) has_multiple_fragments: bool,
}

impl StitchedFragment {
  /// The fragment's layout.
  pub fn layout(&self) -> ComputedLayout {
    self.layout
  }

  /// A fragment of a box no page broke.
  pub(crate) fn unbroken(layout: ComputedLayout) -> Self {
    Self {
      layout,
      stitched: layout,
      block_offset: 0.0,
      has_multiple_fragments: false,
    }
  }
}

#[cfg(feature = "fragmentation")]
impl BoxFragment {
  /// Where in `fragments`, a box's fragments in layout order, are the ones its parent's fragment
  /// `container` holds. Layout places a box's fragments in its parent's fragments in order.
  pub(crate) fn held_by(fragments: &[Self], container: usize) -> Range<usize> {
    let start = fragments.partition_point(|fragment| fragment.container_fragment_index < container);
    let len =
      fragments[start..].partition_point(|fragment| fragment.container_fragment_index == container);

    start..start + len
  }

  /// Where the next fragment starts, excluding repetitions and trailing overflow.
  pub(crate) fn continuation_offset(&self) -> Option<f32> {
    self
      .break_token
      .filter(|token| !token.is_repeated && !token.is_at_block_end)
      .map(|token| token.consumed_block_size.to_float())
  }

  /// `fragments[index]` placed in its stitched box, as Blink's `OffsetInStitchedFragments` places it.
  pub(crate) fn stitched(fragments: &[Self], index: usize) -> StitchedFragment {
    let fragment = fragments[index].layout;
    let first = &fragments[0];

    // Blink's `StitchedBlockSize` leaves a box in one fragment, or repeated content, unstitched:
    // its first fragment's block size.
    if first.break_token.is_none_or(|token| token.is_repeated) {
      return StitchedFragment {
        stitched: ComputedLayout {
          size: Size {
            height: first.layout.size.height,
            ..fragment.size
          },
          ..fragment
        },
        has_multiple_fragments: fragments.len() > 1,
        ..StitchedFragment::unbroken(fragment)
      };
    }

    // The box ends in the first fragment that reaches its block end, past which only its overflow
    // goes on, or in the last one so far.
    let goes_on = |fragment: &Self| fragment.continuation_offset().is_some();
    let end = fragments.partition_point(goes_on);

    debug_assert_eq!(
      end,
      fragments
        .iter()
        .take_while(|fragment| goes_on(fragment))
        .count(),
      "a box went on after a fragment that reached its block end"
    );

    let end = end.min(fragments.len() - 1);
    let last = &fragments[end].layout;
    let consumed_before = |index: usize| {
      index
        .checked_sub(1)
        .and_then(|previous| fragments[previous].break_token)
        .map_or(0.0, |token| token.consumed_block_size.to_float())
    };
    let mut stitched = ComputedLayout {
      location: fragment.location,
      ..first.layout
    };

    stitched.size.height = last.size.height + consumed_before(end);
    stitched.border.bottom = last.border.bottom;
    stitched.padding.bottom = last.padding.bottom;

    StitchedFragment {
      layout: fragment,
      stitched,
      block_offset: consumed_before(index),
      has_multiple_fragments: true,
    }
  }
}

/// The positions of a fragmented box's children, grouped by the fragment that holds them.
#[cfg(feature = "fragmentation")]
#[derive(Default)]
pub(crate) struct ChildLinks {
  by_fragment: Vec<Vec<u32>>,
  /// Sorted.
  hoisted: Vec<u32>,
}

#[cfg(feature = "fragmentation")]
impl ChildLinks {
  /// The positions logged as placed in fragment `fragment_index`, in any order and repeating.
  pub(crate) fn placed_in(&self, fragment_index: usize) -> &[u32] {
    self
      .by_fragment
      .get(fragment_index)
      .map_or(&[], Vec::as_slice)
  }

  /// The positions logged as positioned by another box.
  pub(crate) fn hoisted(&self) -> &[u32] {
    &self.hoisted
  }

  pub(super) fn link(&mut self, fragment_index: usize, position: u32) {
    if self.by_fragment.len() <= fragment_index {
      self.by_fragment.resize_with(fragment_index + 1, Vec::new);
    }

    let placed = &mut self.by_fragment[fragment_index];

    if placed.last() != Some(&position) {
      placed.push(position);
    }
  }

  pub(in crate::layout) fn link_hoisted(&mut self, position: u32) {
    if let Err(index) = self.hoisted.binary_search(&position) {
      self.hoisted.insert(index, position);
    }
  }

  /// Moves each position to `moved[position]`, as the box children reorder.
  pub(super) fn reorder(&mut self, moved: &[u32]) {
    for position in self
      .by_fragment
      .iter_mut()
      .flatten()
      .chain(&mut self.hoisted)
    {
      *position = moved[*position as usize];
    }
    self.hoisted.sort_unstable();
  }
}
