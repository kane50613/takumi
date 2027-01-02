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
  Error, Result,
  geometry::{AvailableSpace, ComputedLayout, Point, Size},
  layout::{inline::FragmentItems, layout_result::FragmentContent, table::TableFragment},
  style::Affine,
};

use super::{BoxFlags, BoxId, BoxRef, Boxes, LayoutTree};

/// Each visited node's placement and content box, so a hoisted out-of-flow child resolves against
/// its containing block rather than its box-tree parent.
pub(crate) struct ContainingBlocks<P = Affine> {
  placements: FxHashMap<BoxId, P>,
  content_boxes: FxHashMap<BoxId, Size<Option<f32>>>,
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
  pub(crate) fn record_placement(&mut self, node_id: BoxId, placement: P) {
    self.placements.insert(node_id, placement);
  }

  /// Records the content box a node lays its children out in.
  pub fn record_content_box(&mut self, node_id: BoxId, content_box: Size<Option<f32>>) {
    self.content_boxes.insert(node_id, content_box);
  }

  /// The placement and container size a child resolves against: its containing block's when
  /// hoisted, else the parent's.
  pub fn base_for(
    &self,
    hoisted_cb: Option<BoxId>,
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
    hoisted_cb: Option<BoxId>,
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
  pub(super) work_exhausted: bool,
  #[cfg(target_family = "wasm")]
  pub(in crate::layout) depth_exceeded: bool,
  pub(in crate::layout) nodes: Vec<LayoutResultNode>,
  /// The boxes each fragment of a box positioned as their containing block, repeating when it was
  /// laid out again.
  #[cfg(feature = "fragmentation")]
  pub(in crate::layout) hoisted_children: FxHashMap<(BoxId, usize), Vec<BoxId>>,
  /// By box, the containing blocks other than it that positioned its children.
  #[cfg(feature = "fragmentation")]
  pub(in crate::layout) child_containers: FxHashMap<BoxId, SmallVec<[BoxId; 2]>>,
}

#[derive(Default)]
pub(in crate::layout) struct LayoutResultNode {
  pub(in crate::layout) fragments: Fragments,
  /// The containing block that positioned the box, when it is not the box that lays it out.
  pub(in crate::layout) hoisted_cb: Option<BoxId>,
  #[cfg(feature = "fragmentation")]
  pub(in crate::layout) child_links: Option<Box<ChildLinks>>,
}

impl LayoutResults {
  /// Reports a layout that exceeded its work or nesting limit.
  pub fn check_limits(&self) -> Result<()> {
    if self.work_exhausted {
      return Err(Error::Layout(
        "the document takes too much layout work".into(),
      ));
    }
    #[cfg(target_family = "wasm")]
    if self.depth_exceeded {
      return Err(Error::Layout(format!(
        "nodes nest deeper than {} levels",
        LayoutTree::MAX_LAYOUT_DEPTH
      )));
    }
    Ok(())
  }

  pub(in crate::layout) fn node(&self, node: BoxId) -> &LayoutResultNode {
    &self.nodes[usize::from(node)]
  }

  pub(in crate::layout) fn node_mut(&mut self, node: BoxId) -> &mut LayoutResultNode {
    &mut self.nodes[usize::from(node)]
  }

  #[cfg(all(test, feature = "fragmentation"))]
  pub(in crate::layout) fn ids(&self) -> impl DoubleEndedIterator<Item = BoxId> + '_ {
    (0..self.nodes.len()).map(BoxId::new)
  }

  /// Lays out the tree under `root`, a box its parent placed, in `available_space`. The root's
  /// margins shrink the space but leave its border box at the origin, where the parent expects it.
  pub fn compute(boxes: &Boxes, available_space: Size<AvailableSpace>) -> Self {
    let mut results = Self::lay_out(boxes, available_space, false);

    if let Some(root) = results.nodes.first_mut()
      && let Some(first) = root.fragments.first_mut()
    {
      first.layout.location = Point::new(0.0, 0.0);
    }
    results
  }

  /// [`Self::compute`] for the root of a document, whose initial containing block fits the root
  /// when `available_space` leaves its width to the content.
  pub fn compute_document(boxes: &Boxes, available_space: Size<AvailableSpace>) -> Self {
    let mut results = Self::lay_out(boxes, available_space, true);

    if let Some(root) = results.nodes.first_mut()
      && let Some(first) = root.fragments.first_mut()
    {
      first.layout.location = Point::new(0.0, 0.0);
    }
    results
  }

  /// [`Self::compute_document`] for paint, the root at its margin-offset location.
  pub(crate) fn compute_for_paint(boxes: &Boxes, available_space: Size<AvailableSpace>) -> Self {
    Self::lay_out(boxes, available_space, true)
  }

  fn lay_out(boxes: &Boxes, available_space: Size<AvailableSpace>, is_document: bool) -> Self {
    let mut tree = LayoutTree::new(boxes);
    let available_space = if is_document {
      tree.initial_containing_block(available_space)
    } else {
      available_space
    };

    tree.compute_layout(available_space);
    tree.into_results()
  }

  /// [`Self::compute_document`] laid out across pages sized as `sizer` says, with the pages.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn compute_pages(
    boxes: &Boxes,
    sizer: PageSizer,
    max_pages: usize,
  ) -> crate::Result<(Self, PageSizes)> {
    let mut layout = PagedLayout::new(boxes, sizer, max_pages);

    while layout.next_page()? {}

    Ok(layout.into_results())
  }

  /// Computed layout of a node.
  pub fn layout(&self, node_id: BoxId) -> ComputedLayout {
    self
      .node(node_id)
      .fragments
      .first()
      .map(|fragment| fragment.layout)
      .unwrap_or_default()
  }

  /// Computed layout of a node's fragment.
  pub fn fragment_layout(&self, node_id: BoxId, fragment_index: usize) -> Result<ComputedLayout> {
    self
      .node(node_id)
      .fragments
      .get(fragment_index)
      .map(|fragment| fragment.layout)
      .ok_or(Error::InvalidLayoutNode(usize::from(node_id) as u64))
  }

  /// The fragment in the box formed by stitching together its committed fragments.
  pub(crate) fn stitched_fragment(
    &self,
    node_id: BoxId,
    fragment_index: usize,
  ) -> Result<StitchedFragment> {
    let fragments = &self.node(node_id).fragments;

    if fragment_index >= fragments.len() {
      return Err(Error::InvalidLayoutNode(usize::from(node_id) as u64));
    }

    #[cfg(feature = "fragmentation")]
    return Ok(BoxFragment::stitched(fragments, fragment_index));
    #[cfg(not(feature = "fragmentation"))]
    return Ok(StitchedFragment::unbroken(
      fragments
        .get(fragment_index)
        .ok_or(Error::InvalidLayoutNode(usize::from(node_id) as u64))?
        .layout,
    ));
  }

  /// `grid`, the table grid of `node_id`'s fragment `fragment_index`, placed in the grids of all
  /// the table's fragments stitched together, each below the block size of the fragments before
  /// it, as Blink's `OffsetInStitchedTableGrid` places it.
  /// <https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/paint/box_background_paint_context.cc>
  pub(crate) fn stitched_table_grid(
    &self,
    node_id: BoxId,
    fragment_index: usize,
    grid: ComputedLayout,
  ) -> Result<StitchedFragment> {
    let fragments = &self.node(node_id).fragments;

    if fragment_index >= fragments.len() {
      return Err(Error::InvalidLayoutNode(usize::from(node_id) as u64));
    }

    #[cfg(not(feature = "fragmentation"))]
    {
      Ok(StitchedFragment::unbroken(grid))
    }

    #[cfg(feature = "fragmentation")]
    {
      let mut stitched_block_size = 0.0;
      let mut united: Option<(f32, f32, f32)> = None;
      let mut own_top = 0.0;

      for (index, fragment) in fragments.iter().enumerate() {
        let width = fragment.layout.size.width;

        if let Some(table) = self.table_fragment(node_id, index) {
          let (offset, size) = table.grid_rect;
          let top = stitched_block_size + offset;

          united = Some(match united {
            Some((united_top, bottom, united_width)) => (
              united_top.min(top),
              bottom.max(top + size),
              united_width.max(width),
            ),
            None => (top, top + size, width),
          });
          if index == fragment_index {
            own_top = top;
          }
        }
        stitched_block_size += fragment.layout.size.height;
      }

      let (top, bottom, width) = united.unwrap_or((0.0, grid.size.height, grid.size.width));

      Ok(StitchedFragment {
        layout: grid,
        stitched: ComputedLayout {
          size: Size {
            width,
            height: bottom - top,
          },
          ..grid
        },
        block_offset: own_top - top,
        has_multiple_fragments: fragments.len() > 1,
      })
    }
  }

  /// Whether the fragment repeats an earlier one, as a table header does on each page.
  pub fn is_repeated_fragment(&self, node_id: BoxId, fragment_index: usize) -> bool {
    #[cfg(feature = "fragmentation")]
    return self
      .node(node_id)
      .fragments
      .get(fragment_index)
      .is_some_and(|fragment| fragment.is_repeated);
    #[cfg(not(feature = "fragmentation"))]
    {
      let _ = (node_id, fragment_index);
      false
    }
  }

  /// Each fragment of `node_id` the layout has placed, with the container fragment holding it.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn fragment_containers(
    &self,
    node_id: BoxId,
  ) -> impl DoubleEndedIterator<Item = (usize, usize)> + '_ {
    self
      .node(node_id)
      .fragments
      .iter()
      .enumerate()
      .map(|(index, fragment)| (index, fragment.container_fragment_index))
  }

  /// The container fragment holding `node_id`'s fragment `fragment_index`, once layout placed it.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn container_of(&self, node_id: BoxId, fragment_index: usize) -> Option<usize> {
    let fragment = self.node(node_id).fragments.get(fragment_index)?;

    Some(fragment.container_fragment_index)
  }

  /// The first fragment of `node_id` the parent's fragment `container_fragment_index` holds.
  pub(crate) fn fragment_in(
    &self,
    node_id: BoxId,
    container_fragment_index: usize,
  ) -> Option<usize> {
    self.fragments_in(node_id, container_fragment_index).next()
  }

  /// Every fragment of `node_id` the parent's fragment holds: more than one for an out-of-flow box
  /// broken across the pages after its containing block's.
  pub(crate) fn fragments_in(
    &self,
    node_id: BoxId,
    container_fragment_index: usize,
  ) -> impl Iterator<Item = usize> + '_ {
    #[cfg(feature = "fragmentation")]
    return BoxFragment::held_by(&self.node(node_id).fragments, container_fragment_index);
    #[cfg(not(feature = "fragmentation"))]
    return 0..usize::from(
      !self.node(node_id).fragments.is_empty() && container_fragment_index == 0,
    );
  }

  /// The boxes `node` laid out, in document order.
  pub fn children_of<'r>(&self, node: BoxRef<'r>) -> impl Iterator<Item = BoxRef<'r>> {
    node
      .laid_out_children()
      .filter(|&child| self.is_child(child))
  }

  /// Whether the box that lays `node` out kept it, as a line may leave out an atomic inline.
  pub(crate) fn is_child(&self, node: BoxRef<'_>) -> bool {
    !node.flags.contains(BoxFlags::ATOMIC_INLINE) || !self.node(node.id).fragments.is_empty()
  }

  /// The containing block that positioned the box `node_id`, when it is not the box that lays it
  /// out.
  pub fn hoisted_cb(&self, node_id: BoxId) -> Option<BoxId> {
    self.node(node_id).hoisted_cb
  }

  /// The boxes a fragment, as a box and its index, positioned as their containing block, parent or
  /// not.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn hoisted_children(&self, container: (BoxId, usize)) -> &[BoxId] {
    self
      .hoisted_children
      .get(&container)
      .map_or(&[], Vec::as_slice)
  }

  /// The containing blocks other than `node_id` that positioned its children.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn child_containers(&self, node_id: BoxId) -> &[BoxId] {
    self
      .child_containers
      .get(&node_id)
      .map_or(&[], SmallVec::as_slice)
  }

  /// The children of `node` its fragment holds, in document order, or all of them when it has only
  /// one fragment. The fragment `container_index` names of a containing block holds those it
  /// positioned.
  pub(crate) fn children_in<'r>(
    &self,
    node: BoxRef<'r>,
    fragment_index: usize,
    container_index: impl Fn(BoxId) -> usize,
  ) -> SmallVec<[BoxRef<'r>; 8]> {
    #[cfg(feature = "fragmentation")]
    if let Some(links) = &self.node(node.id).child_links {
      let mut holders: SmallVec<[usize; 3]> = self
        .child_containers(node.id)
        .iter()
        .map(|&container| container_index(container))
        .chain([fragment_index])
        .collect();

      holders.sort_unstable();
      holders.dedup();

      let mut children: SmallVec<[BoxRef<'r>; 8]> = holders
        .into_iter()
        .flat_map(|holder| links.placed_in(holder))
        .filter(|&&child| {
          let holder = self
            .hoisted_cb(child)
            .map_or(fragment_index, &container_index);

          self.fragment_in(child, holder).is_some()
        })
        .map(|&child| node.boxes().get(child))
        .collect();

      children.sort_unstable_by_key(|child| child.id);
      children.dedup();
      return children;
    }
    #[cfg(not(feature = "fragmentation"))]
    let _ = (fragment_index, container_index);

    self.children_of(node).collect()
  }

  pub(crate) fn section_slice(
    &self,
    node: BoxId,
    index: usize,
  ) -> Option<&crate::layout::table::Slice> {
    match self.content(node, index)? {
      FragmentContent::Section(slice) => Some(slice),
      _ => None,
    }
  }

  /// The paint data of a table's fragment.
  pub fn table_fragment(&self, node_id: BoxId, fragment_index: usize) -> Option<&TableFragment> {
    match self.content(node_id, fragment_index)? {
      FragmentContent::Table(data) => Some(data),
      _ => None,
    }
  }

  /// Blink's `IsHiddenForPaint`: whether layout hid the box `node_id`.
  pub fn is_hidden_for_paint(&self, node_id: BoxId) -> bool {
    self
      .node(node_id)
      .fragments
      .first()
      .is_some_and(|fragment| fragment.is_hidden_due_to_layout)
  }

  /// Blink's `IsLineClampClippedFloat` for `node_id`.
  pub fn is_line_clamp_clipped_float(&self, node_id: BoxId) -> bool {
    self
      .node(node_id)
      .fragments
      .first()
      .is_some_and(|first| first.is_line_clamp_clipped_float)
  }

  /// Whether layout placed or hid the box `node_id`.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn is_laid_out(&self, node_id: BoxId) -> bool {
    self.fragment_containers(node_id).next().is_some()
  }

  /// Every fragment of `node_id`, in page order.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn fragments(&self, node_id: BoxId) -> &[BoxFragment] {
    &self.node(node_id).fragments
  }

  /// The lines of the fragment the parent placed.
  pub(crate) fn fragment_items(&self, node: BoxId, index: usize) -> Option<&FragmentItems> {
    match self.content(node, index)? {
      FragmentContent::Inline(items) => Some(items),
      _ => None,
    }
  }

  pub(crate) fn content(&self, node: BoxId, index: usize) -> Option<&FragmentContent> {
    self.node(node).fragments.get(index)?.content.as_ref()
  }
}

/// A box's fragments, one unless it fragmented.
#[cfg(feature = "fragmentation")]
pub(crate) type Fragments = SmallVec<[BoxFragment; 1]>;

/// A box's single fragment when pagination is compiled out.
#[cfg(not(feature = "fragmentation"))]
#[derive(Default)]
pub(crate) struct Fragments(Option<BoxFragment>);

#[cfg(not(feature = "fragmentation"))]
impl Fragments {
  #[inline(always)]
  pub(crate) fn is_empty(&self) -> bool {
    self.0.is_none()
  }

  #[inline(always)]
  pub(crate) fn len(&self) -> usize {
    usize::from(self.0.is_some())
  }

  #[inline(always)]
  pub(crate) fn first(&self) -> Option<&BoxFragment> {
    self.0.as_ref()
  }

  #[inline(always)]
  pub(crate) fn first_mut(&mut self) -> Option<&mut BoxFragment> {
    self.0.as_mut()
  }

  #[inline(always)]
  pub(crate) fn get(&self, index: usize) -> Option<&BoxFragment> {
    (index == 0).then_some(self.0.as_ref()).flatten()
  }

  #[inline(always)]
  pub(crate) fn set(&mut self, index: usize, fragment: BoxFragment) {
    debug_assert_eq!(index, 0);
    self.0 = Some(fragment);
  }
}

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
  #[cfg(feature = "fragmentation")]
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
  #[cfg(feature = "fragmentation")]
  pub(crate) stitched: ComputedLayout,
  #[cfg(feature = "fragmentation")]
  pub(crate) block_offset: f32,
  /// Blink's `!IsOnlyForNode`: whether its box has other fragments, a repeated table header's
  /// copies among them.
  #[cfg(feature = "fragmentation")]
  pub(crate) has_multiple_fragments: bool,
}

impl StitchedFragment {
  /// The fragment's layout.
  pub fn layout(&self) -> ComputedLayout {
    self.layout
  }

  #[inline(always)]
  pub(crate) fn stitched(&self) -> ComputedLayout {
    #[cfg(feature = "fragmentation")]
    return self.stitched;
    #[cfg(not(feature = "fragmentation"))]
    return self.layout;
  }

  #[inline(always)]
  pub(crate) fn block_offset(&self) -> f32 {
    #[cfg(feature = "fragmentation")]
    return self.block_offset;
    #[cfg(not(feature = "fragmentation"))]
    return 0.0;
  }

  #[inline(always)]
  pub(crate) fn has_multiple_fragments(&self) -> bool {
    #[cfg(feature = "fragmentation")]
    return self.has_multiple_fragments;
    #[cfg(not(feature = "fragmentation"))]
    return false;
  }

  /// A fragment of a box no page broke.
  pub(crate) fn unbroken(layout: ComputedLayout) -> Self {
    Self {
      layout,
      #[cfg(feature = "fragmentation")]
      stitched: layout,
      #[cfg(feature = "fragmentation")]
      block_offset: 0.0,
      #[cfg(feature = "fragmentation")]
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

/// A fragmented box's children, grouped by the index of the fragment that holds them: the box's
/// own, or that of the containing block that positioned the child.
#[cfg(feature = "fragmentation")]
#[derive(Default)]
pub(crate) struct ChildLinks {
  by_fragment: Vec<Vec<BoxId>>,
}

#[cfg(feature = "fragmentation")]
impl ChildLinks {
  /// The children logged as placed in a fragment `fragment_index`, in any order and repeating.
  fn placed_in(&self, fragment_index: usize) -> &[BoxId] {
    self
      .by_fragment
      .get(fragment_index)
      .map_or(&[], Vec::as_slice)
  }

  pub(super) fn link(&mut self, fragment_index: usize, child: BoxId) {
    if self.by_fragment.len() <= fragment_index {
      self.by_fragment.resize_with(fragment_index + 1, Vec::new);
    }

    let placed = &mut self.by_fragment[fragment_index];

    if placed.last() != Some(&child) {
      placed.push(child);
    }
  }
}
