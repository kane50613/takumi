use std::{
  borrow::Cow, cell::RefCell, collections::VecDeque, mem::take, rc::Rc, sync::Arc, vec::IntoIter,
};
#[cfg(feature = "fragmentation")]
use std::{num::NonZeroUsize, ops::Range};

use rustc_hash::{FxHashMap, FxHashSet};
use smallvec::SmallVec;

#[cfg(feature = "fragmentation")]
use crate::layout::{
  block_break_token::BlockBreakToken,
  layout_result::LayoutResult,
  layout_view::{HoistedBy, LiveLayout},
  page_sizes::{PageSizer, PageSizes},
  paged_layout::PagedLayout,
  releases::{Finished, Releases},
};

#[cfg(feature = "fragmentation")]
use crate::layout::counters::PageObject;
use crate::layout::widget::{
  adjust_control, adjust_menu_list_inner, default_checkable_size, render_widgets, shown_child,
};
#[cfg(feature = "fragmentation")]
use crate::style::rules::page_rule::PageContext;
use crate::{
  context::{BoxId, RenderContext},
  font_style::SizedFontStyle,
  fonts::{font_description::FontFallbackKey, font_fallback_list::FontFallbackList},
  form_control::{ControlPart, is_drop_down_select, text_content},
  geometry::{AvailableSpace, ComputedLayout, NodeId, Point, Rect, Size},
  layout::{
    block_node::LayoutCache,
    constraint_space::CacheSlot,
    counters::{CountersAttachmentContext, ListItemCounter},
    floats_utils::Float as LayoutFloat,
    grid::{grid_layout_algorithm::GridGeometry, layout_grid::LayoutGrid},
    inline::{
      ContentBox, FragmentItems, InlineContent, InlineContentKind, InlineOutOfFlow,
      inline_node::{InlineNode, ItemShapes},
      inline_node_data::{InlineData, InlineNodeData},
    },
    layout_result::{OutOfFlowCandidate, StaticPosition},
    layout_style::{LayoutLength, LayoutStyle},
    layout_view::LayoutView,
    length_utils::margins_for,
    list_marker::{
      ListItemCounts, ListItemOrdinals, counts_list_items, is_list_owner, list_marker,
    },
    node::{HtmlTag, Node, NodeKind, NodeStyleLayers, TextData, select_image_sources},
    out_of_flow::{ContainingBlock, ContainingBlockClaims, OutOfFlowLayoutPart},
    table::{ColumnConstraints, HiddenParts, TABLE_CELL_TAGS, TableFragment, TableStructure},
    text_control::{TextControl, TextControlBox},
  },
  layout_unit::{BoxStrut, LayoutUnit},
  matching::{
    MatchRoot, MatchedDeclarationsView, NodeMatchedDeclarations, QueryContainer, QueryContainers,
    QueryFont, match_stylesheets_in_containers,
  },
  painter::OwnContent,
  resources::font::PrimaryFontMetrics,
  sort_key::{sort_by, sort_by_key},
  style::{
    AbsoluteColor, Affine, AnimationOrigin, BackgroundClip, BackgroundImage, BackgroundImages,
    CascadeOrigin, CascadeSource, ColorInput, ComputedStyle, ComputedValue, ContainerName,
    ContainerType, ContentItem, ContentValue, Direction, Display, ElementAnimations, Float,
    FontUnits, LangAttribute, Length, LineHeight, LonghandId, MatchedStyleKey, Position,
    PropertyMask, Registrations, SizingContext, Style as NodeStyle, StyleDeclaration,
    StyleDeclarationBlock, TextAlign, UnicodeBidi, WhiteSpaceCollapse,
  },
  viewport::ColorScheme,
};

/// Where each of an element's declarations cascades from, in cascade order.
type CascadeSources = SmallVec<[CascadeSource; 16]>;

/// A render-tree child paired with its layout node id.
#[derive(Debug, Clone)]
pub struct OrderedChild {
  /// Index of the child, or of the inline box holding it, in its parent's render order.
  pub render_index: usize,
  /// The rest of the path to an out-of-flow box inside the parent's inline content.
  pub inline_path: Option<Box<[usize]>>,
  /// Layout node id.
  pub node_id: NodeId,
  /// Containing block the child was hoisted to, if out-of-flow.
  pub hoisted_cb: Option<NodeId>,
}

impl OrderedChild {
  /// Extends `path`, its parent's, to the child.
  pub(crate) fn extend_path(&self, path: &mut Vec<usize>) {
    path.push(self.render_index);
    path.extend(self.inline_path.iter().flatten());
  }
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
pub struct LayoutResults {
  pub(in crate::layout) nodes: Vec<LayoutResultNode>,
  /// Each laid-out table's paint data, by node.
  pub(in crate::layout) tables: FxHashMap<usize, Vec<TableFragment>>,
  /// The cells and rows layout hid, which paint nothing.
  pub(in crate::layout) hidden: FxHashSet<usize>,
  /// The boxes each box positioned as their containing block.
  #[cfg(feature = "fragmentation")]
  pub(in crate::layout) hoisted_children: FxHashMap<NodeId, Vec<NodeId>>,
}

pub(in crate::layout) struct LayoutResultNode {
  pub(in crate::layout) fragments: Fragments,
  pub(in crate::layout) box_children: Box<[OrderedChild]>,
}

impl LayoutResults {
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
  pub(crate) fn node_count(&self) -> usize {
    self.nodes.len()
  }

  #[cfg(all(test, feature = "fragmentation"))]
  pub(crate) fn fragments(&self, node_id: NodeId) -> crate::Result<&[BoxFragment]> {
    self.view().fragments(node_id)
  }
}

/// The boxes of a render tree as layout lays them out.
pub struct LayoutTree<'r> {
  nodes: Vec<LayoutNodeState<'r>>,
  render_nodes: Vec<&'r RenderNode>,
  /// The inline box that is the containing block of each out-of-flow box an inline formatting
  /// context holds, by node, when one is.
  inline_containers: FxHashMap<usize, &'r RenderNode>,
  /// Each table's parts, gathered when the tree is built.
  tables: FxHashMap<usize, Rc<TableStructure>>,
  /// Each table's column constraints, measured on its first layout.
  table_columns: FxHashMap<usize, Rc<ColumnConstraints>>,
  /// Each table's paint data from its last full layout, one per fragment.
  table_fragments: FxHashMap<usize, Vec<TableFragment>>,
  /// The cells and rows each table's layout hid, which every fragment of it shares.
  table_hidden: FxHashMap<NodeId, HiddenParts>,
  /// Every cell and row some table's layout hid.
  hidden: FxHashSet<usize>,
  /// Every (container, out-of-flow box) pair in some node's `hoisted_children`.
  pub(in crate::layout) hoisted_pairs: FxHashSet<(NodeId, NodeId)>,
  /// Which boxes positioned each out-of-flow box as their containing block.
  #[cfg(feature = "fragmentation")]
  pub(in crate::layout) hoisted_by: HoistedBy,
  #[cfg(feature = "fragmentation")]
  runs: u32,
  #[cfg(feature = "fragmentation")]
  running: Vec<PlacedBy>,
  /// How many measures or provisional layouts run now, whose placements no page shows.
  #[cfg(feature = "fragmentation")]
  pub(crate) provisional: usize,
  /// The layout styles the latest table parts took, which an equal part's shares.
  table_part_styles: RecentStyles<LayoutStyle>,
  /// The node each atomic inline, float, list marker, and block-in-inline of an inline formatting
  /// context lays out as, made the first time its line lays it out.
  atomic_inlines: FxHashMap<BoxId, NodeId>,
  /// Each inline formatting context's lines from its block layout, until it finishes.
  pub(crate) inline_contents: FxHashMap<NodeId, InlineContent<'r>>,
  /// The first layout of each repeated table header and footer, which every repetition reuses,
  /// as Blink reads a repeated root's first layout result.
  #[cfg(feature = "fragmentation")]
  pub(crate) repeated_roots: FxHashMap<NodeId, Rc<LayoutResult>>,
  /// What a streamed layout frees once its pages are drawn, none for a layout that runs to the
  /// end.
  #[cfg(feature = "fragmentation")]
  releases: Option<Releases>,
  /// The boxes that measured or prepared inline items since `release_unplaced` last ran.
  #[cfg(feature = "fragmentation")]
  measured: RefCell<Vec<usize>>,
  /// The boxes that ended and were released, whose inline items and table parts nothing may read.
  #[cfg(all(feature = "fragmentation", debug_assertions))]
  released_boxes: RefCell<FxHashSet<usize>>,
}

/// What a box's part in a table changes in the styles it is laid out with.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct TableBoxStyle {
  /// The border it lays out with in place of its own.
  pub(crate) border: Option<BoxStrut>,
  /// Whether its padding is dropped, as a row, row group, or collapsing table drops it.
  pub(crate) clears_padding: bool,
  /// Whether its `width`, `height`, and margins are dropped, as a cell takes the size its table
  /// gives it.
  pub(crate) sized_by_table: bool,
  /// Whether it lays out at all: a column and column group do not.
  pub(crate) hidden: bool,
  /// Whether it is a table, which a block container shrinks to fit rather than stretching.
  pub(crate) is_table: bool,
}

impl TableBoxStyle {
  pub(crate) const TABLE: Self = Self {
    border: None,
    clears_padding: false,
    sized_by_table: false,
    hidden: false,
    is_table: true,
  };
  pub(crate) const PART: Self = Self {
    border: Some(BoxStrut::ZERO),
    clears_padding: true,
    is_table: false,
    ..Self::TABLE
  };
  pub(crate) const CELL: Self = Self {
    sized_by_table: true,
    is_table: false,
    ..Self::TABLE
  };
  pub(crate) const HIDDEN: Self = Self {
    hidden: true,
    is_table: false,
    ..Self::TABLE
  };

  /// `layout_style` as this part of a table lays out with it.
  fn apply(&self, layout_style: &mut LayoutStyle) {
    if *self == Self::default() {
      return;
    }
    if self.hidden {
      layout_style.display = Display::None;
      return;
    }
    if let Some(border) = self.border {
      layout_style.border = Rect {
        top: border.top.to_float(),
        right: border.right.to_float(),
        bottom: border.bottom.to_float(),
        left: border.left.to_float(),
      };
    }
    if self.clears_padding {
      layout_style.padding = Rect::all(LayoutLength::Fixed(0.0));
    }
    if self.sized_by_table {
      layout_style.size = Size::all(LayoutLength::Auto);
      layout_style.min_size = Size::all(LayoutLength::Auto);
      layout_style.max_size = Size::all(LayoutLength::Auto);
      layout_style.margin = Rect::all(LayoutLength::Fixed(0.0));
    }
  }
}

/// A box as layout lays it out: its styles, what it keeps of its layouts, and where it went.
pub(crate) struct LayoutNodeState<'r> {
  pub(crate) inline_data: InlineData<'r>,
  /// The style it lays out with, shared with recent nodes whose style came out equal.
  pub(crate) layout_style: Rc<LayoutStyle>,
  pub(crate) cache: LayoutCache,
  /// Blink's `LayoutBox::layout_results_`: where each of its fragments went, by fragment index.
  pub(crate) fragments: Fragments,
  pub(crate) is_inline_children: bool,
  /// Whether its inline formatting context lays it out as an atomic inline, float, list marker,
  /// or block-in-inline.
  pub(crate) is_atomic_inline: bool,
  /// What its part in a table changes in its styles.
  pub(crate) table_box: TableBoxStyle,
  /// Its children in layout order, or for an inline formatting context the out-of-flow boxes in
  /// its inline content.
  pub(crate) children: Rc<[NodeId]>,
  /// Its children in paint order, the boxes of its inline content among them.
  pub(crate) box_children: Box<[OrderedChild]>,
  /// The out-of-flow boxes this node positioned as their containing block, from its last layout.
  pub(crate) hoisted_children: Vec<NodeId>,
  /// The grid this node last laid out, which places its out-of-flow children in their areas.
  pub(crate) grid_geometry: Option<Rc<GridGeometry>>,
  /// What a grid keeps across its layouts, Blink's `LayoutGrid`.
  pub(crate) layout_grid: LayoutGrid,
  /// The out-of-flow boxes this node is the containing block for.
  pub(crate) claims: ContainingBlockClaims,
  /// The pages laid out when its last fragment was placed, none while it has fragments to come
  /// or when the layout does not release.
  #[cfg(feature = "fragmentation")]
  pub(crate) ended_by: Option<NonZeroUsize>,
  /// The box whose box children hold it, and its position among them.
  #[cfg(feature = "fragmentation")]
  pub(crate) box_parent: Option<(u32, u32)>,
  /// Which of its box children each of its fragments holds, once layout placed any.
  #[cfg(feature = "fragmentation")]
  pub(crate) child_links: Option<Box<ChildLinks>>,
}

/// A box's fragments, one unless it fragmented.
pub(crate) type Fragments = SmallVec<[BoxFragment; 1]>;

/// Blink's `PhysicalBoxFragment` as takumi keeps it: where its parent placed one fragment of a box.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct BoxFragment {
  pub(crate) layout: ComputedLayout,
  /// Blink's `IsLineClampClippedFloat` of the layout that placed it.
  pub(crate) is_line_clamp_clipped_float: bool,
  /// Blink's `IsHiddenDueToLayout` of the layout that placed it.
  pub(crate) is_hidden_due_to_layout: bool,
  /// Which of the parent's fragments holds it, as Blink's `PhysicalFragmentLink` in that
  /// fragment's children says.
  #[cfg(feature = "fragmentation")]
  pub(crate) container_fragment_index: usize,
  /// Whether layout placed or hid the box, as a box the layout has not reached is not.
  #[cfg(feature = "fragmentation")]
  pub(crate) is_laid_out: bool,
  /// The run of the box's algorithm that made the layout this is the fragment of.
  #[cfg(feature = "fragmentation")]
  pub(crate) run: u32,
  /// The run of the container's algorithm that placed it. A later run placing the same container
  /// fragment replaces this one.
  #[cfg(feature = "fragmentation")]
  pub(crate) placed_by: PlacedBy,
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

/// A run of a box's layout algorithm: the box and which of its runs, counting from one.
#[cfg(feature = "fragmentation")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PlacedBy {
  pub(crate) node: u32,
  pub(crate) run: u32,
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
    let goes_on = |fragment: &Self| {
      fragment
        .break_token
        .is_some_and(|token| !token.is_repeated && !token.is_at_block_end)
    };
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

/// Blink's `PhysicalBoxFragment::Children` as a live layout logs them, by position among the box
/// children. A later layout of a child can leave a link stale, so a reader checks each.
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

  fn link(&mut self, fragment_index: usize, position: u32) {
    if self.by_fragment.len() <= fragment_index {
      self.by_fragment.resize_with(fragment_index + 1, Vec::new);
    }

    let placed = &mut self.by_fragment[fragment_index];

    if placed.last() != Some(&position) {
      placed.push(position);
    }
  }

  fn link_hoisted(&mut self, position: u32) {
    if let Err(index) = self.hoisted.binary_search(&position) {
      self.hoisted.insert(index, position);
    }
  }

  /// Moves each position to `moved[position]`, as the box children reorder.
  fn reorder(&mut self, moved: &[u32]) {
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

/// The styles the latest nodes laid out with, which an equal style shares instead of a copy, as
/// the inline layout cache shares faces.
struct RecentStyles<T>(VecDeque<Rc<T>>);

impl<T> Default for RecentStyles<T> {
  fn default() -> Self {
    Self(VecDeque::new())
  }
}

impl<T: PartialEq> RecentStyles<T> {
  const LEN: usize = 32;

  /// `style`, or an equal one a recent node laid out with.
  fn share(&mut self, style: T) -> Rc<T> {
    // A hit moves to the back, so a style every row repeats stays while rarer ones age out.
    if let Some(shared) = self
      .0
      .iter()
      .position(|shared| **shared == style)
      .and_then(|index| self.0.remove(index))
    {
      self.0.push_back(Rc::clone(&shared));
      return shared;
    }

    let style = Rc::new(style);

    if self.0.len() == Self::LEN {
      self.0.pop_front();
    }
    self.0.push_back(Rc::clone(&style));
    style
  }
}

impl LayoutNodeState<'_> {
  fn new(
    layout_style: Rc<LayoutStyle>,
    is_inline_children: bool,
    claims: ContainingBlockClaims,
  ) -> Self {
    Self {
      layout_style,
      inline_data: InlineData::default(),
      cache: LayoutCache::default(),
      fragments: SmallVec::from_buf([BoxFragment::default()]),
      is_inline_children,
      is_atomic_inline: false,
      table_box: TableBoxStyle::default(),
      children: Rc::new([]),
      box_children: Box::new([]),
      hoisted_children: Vec::new(),
      grid_geometry: None,
      layout_grid: LayoutGrid::default(),
      claims,
      #[cfg(feature = "fragmentation")]
      ended_by: None,
      #[cfg(feature = "fragmentation")]
      box_parent: None,
      #[cfg(feature = "fragmentation")]
      child_links: None,
    }
  }
}

/// Who created a box: the author's node tree, or a layout-generated construct.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeOrigin {
  /// An authored node, at its document-order position in the source tree.
  Authored {
    /// Position in the source tree, counted in document order.
    source_order: usize,
  },
  /// A generated `::marker` box.
  Marker,
  /// A generated `::before`/`::after` box.
  Pseudo,
  /// An anonymous box layout invented, such as an inline-text wrapper.
  Anonymous,
}

/// A styled node plus its children, ready for layout.
#[derive(Clone)]
pub struct RenderNode {
  /// Resolved style and rendering context.
  pub context: RenderContext,
  /// Source node, absent for anonymous wrappers.
  pub node: Option<Node>,
  /// Who created this box.
  pub origin: NodeOrigin,
  /// Child render nodes.
  pub children: Option<Box<[RenderNode]>>,
  pub(crate) layout_style_override: Option<Rc<LayoutStyle>>,
  /// Text for an anonymous inline-text wrapper.
  pub anonymous_text_content: Option<String>,
  /// The alternative text of the generated content this box belongs to, read in place of what its
  /// boxes draw, which all share the one string. Empty reads nothing, `None` reads what it draws.
  pub alternative_text: Option<Rc<str>>,
  pub(crate) force_inline_layout: bool,
  /// Blink's `IsBlockInInline`: the anonymous block holding block-level children of an inline box.
  pub(crate) is_block_in_inline: bool,
  /// Whether it is the root element, whose box always establishes an independent formatting
  /// context, as Blink's `CreatesNewFormattingContext` reads `IsDocumentElement`.
  pub(crate) is_root_element: bool,
  /// Whether it is a flex or grid item, which does not float whatever its `float`, as Blink's
  /// `IsInsideDisplayIgnoringFloatingChildren` has it.
  pub(crate) is_flex_or_grid_item: bool,
  /// Whether it is a run of text and no element's box, so a flex or grid container wraps it and
  /// the runs beside it in one anonymous item.
  pub(crate) is_text_run: bool,
  /// The part it plays in a text control, if any.
  pub(crate) text_control: Option<TextControlBox>,
  /// The background of the root element, or of its `<body>` when it has none, which paints over the
  /// whole canvas: a box without children that holds the style.
  pub canvas_background: Option<Box<RenderNode>>,
  /// The fragment items its inline content last laid out to.
  pub(crate) fragment_items: FragmentItemsCache,
  /// The shapes its inline items took when its inline content was last prepared.
  pub(crate) item_shapes: ItemShapes,
}

/// Drops the render tree iteratively; recursive drop glue overflows the stack
/// on deep user trees, same reason `Node` has an iterative `Drop`.
impl Drop for RenderNode {
  fn drop(&mut self) {
    let mut stack: Vec<RenderNode> = Vec::new();
    let collect = |node: &mut RenderNode, stack: &mut Vec<RenderNode>| {
      if let Some(children) = node.children.take() {
        stack.extend(children.into_vec());
      }
    };

    collect(self, &mut stack);
    while let Some(mut node) = stack.pop() {
      collect(&mut node, &mut stack);
    }
  }
}

/// The fragment items a node's inline content last laid out to, by fragment index. They belong to
/// that node, so a clone, which may change its style or content, starts without them.
#[derive(Default)]
pub(crate) struct FragmentItemsCache {
  fragments: RefCell<SmallVec<[Option<Rc<FragmentItems>>; 1]>>,
  /// The fragments whose items were released, which nothing may read.
  #[cfg(all(feature = "fragmentation", debug_assertions))]
  released: RefCell<FxHashSet<usize>>,
}

impl FragmentItemsCache {
  /// Whether it kept items for fragment `fragment_index`.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn has(&self, fragment_index: usize) -> bool {
    self
      .fragments
      .borrow()
      .get(fragment_index)
      .is_some_and(Option::is_some)
  }

  /// Keeps `items` as fragment `fragment_index`'s.
  pub(crate) fn keep(&self, fragment_index: usize, items: Rc<FragmentItems>) {
    let mut fragments = self.fragments.borrow_mut();

    if fragments.len() <= fragment_index {
      fragments.resize(fragment_index + 1, None);
    }
    fragments[fragment_index] = Some(items);
    #[cfg(all(feature = "fragmentation", debug_assertions))]
    self.released.borrow_mut().remove(&fragment_index);
  }

  /// Fragment `fragment_index`'s items, if it kept any.
  fn get(&self, fragment_index: usize) -> Option<Rc<FragmentItems>> {
    #[cfg(all(feature = "fragmentation", debug_assertions))]
    assert!(
      !self.released.borrow().contains(&fragment_index),
      "the fragment items of fragment {fragment_index} were read after they were released"
    );

    self
      .fragments
      .borrow()
      .get(fragment_index)
      .cloned()
      .flatten()
  }

  /// Forgets what it kept.
  pub(crate) fn clear(&self) {
    self.fragments.borrow_mut().clear();
    #[cfg(all(feature = "fragmentation", debug_assertions))]
    self.released.borrow_mut().clear();
  }
}

#[cfg(feature = "fragmentation")]
impl FragmentItemsCache {
  /// Keeps fragment `source`'s items as fragment `target`'s too.
  pub(crate) fn repeat(&self, source: usize, target: usize) {
    let items = self.get(source);

    if let Some(items) = items {
      self.keep(target, items);
    }
  }

  /// Drops fragment `fragment_index`'s items.
  fn release(&self, fragment_index: usize) {
    if let Some(items) = self.fragments.borrow_mut().get_mut(fragment_index) {
      *items = None;
    }
    #[cfg(debug_assertions)]
    self.released.borrow_mut().insert(fragment_index);
  }
}

impl Clone for FragmentItemsCache {
  fn clone(&self) -> Self {
    Self::default()
  }
}

thread_local! {
  /// The layout an anonymous block box takes in place of a computed style, shared by all of them
  /// in each direction.
  static BLOCK_STYLES: [Rc<LayoutStyle>; 2] = [Direction::Ltr, Direction::Rtl]
    .map(|direction| Rc::new(LayoutStyle { direction, ..LayoutStyle::default() }));
}

/// The layout of an anonymous block box in `context`, whose direction it inherits, with a
/// `text-align` that moves the blocks it holds.
fn block_style(context: &RenderContext) -> Rc<LayoutStyle> {
  let inherited = &context.style.inherited_data;
  let index = usize::from(inherited.direction == Direction::Rtl);
  let shared = BLOCK_STYLES.with(|styles| Rc::clone(&styles[index]));

  match inherited.text_align {
    text_align @ (TextAlign::WebkitLeft | TextAlign::WebkitCenter | TextAlign::WebkitRight) => {
      Rc::new(LayoutStyle {
        text_align,
        ..(*shared).clone()
      })
    }
    _ => shared,
  }
}

fn registered_custom_property_parent_style<'a>(
  parent_style: &'a ComputedStyle,
  registrations: &Registrations,
) -> Cow<'a, ComputedStyle> {
  // Every element below the first to take the registrations carries them already, and
  // `inherited` hands a child each one's value from there.
  if registrations.is_empty() || parent_style.custom_properties.registers(registrations) {
    return Cow::Borrowed(parent_style);
  }

  let mut adjusted_parent = parent_style.clone();

  adjusted_parent
    .custom_properties
    .register_in_scope(registrations);
  Cow::Owned(adjusted_parent)
}

#[cfg(feature = "fragmentation")]
impl LayoutTree<'_> {
  /// Starts logging what the layout finishes with, for [`Self::release`] to free.
  pub(crate) fn start_releases(&mut self) {
    self.releases = Some(Releases::default());
  }

  /// Stamps what the page being laid out logs with `laid`, the pages laid out once it is.
  pub(crate) fn begin_page(&mut self, laid: usize) {
    if let Some(releases) = &mut self.releases {
      releases.begin_page(laid);
    }
  }

  /// Logs that `node`'s cached layouts are finished with, once the boxes that lay their children
  /// out again as they continue have ended.
  pub(crate) fn log_cache_finished(&mut self, node: NodeId, finished: Finished) {
    let running = |index: usize| {
      self
        .running
        .get(index)
        .map(|run| NodeId::new(run.node as usize))
    };
    let holder = (0..self.running.len())
      .filter_map(|index| Some((running(index)?, running(index + 1).unwrap_or(node))))
      .find(|&(container, child)| {
        container != node
          && self.relays_out_ended_child(container, child)
          && (child == node || self.relays_out_ended_descendants(container))
      })
      .map(|(container, _)| container);

    if let Some(releases) = &mut self.releases {
      match holder {
        Some(holder) => releases.push_until_ended(holder, finished),
        None => releases.push(finished),
      }
    }
  }

  /// Logs that the items of `node`'s fragment are placed, which its page frees once drawn.
  pub(crate) fn log_items(&mut self, node: NodeId, fragment: usize) {
    let holder = self.repeating_table();

    if let Some(releases) = &mut self.releases {
      releases.push_items(node, fragment, holder);
    }
  }

  /// The table laying out a header or footer group now, whose content its later fragments copy.
  fn repeating_table(&self) -> Option<NodeId> {
    self
      .running
      .windows(2)
      .find(|run| {
        matches!(
          self.layout_style(NodeId::new(run[1].node as usize)).display,
          Display::TableHeaderGroup | Display::TableFooterGroup
        )
      })
      .map(|run| NodeId::new(run[0].node as usize))
  }

  /// Notes whether the last fragment of `node` placed ends the box.
  pub(crate) fn note_end(&mut self, node: NodeId, ends: bool) {
    let Some(releases) = &self.releases else {
      return;
    };
    if self.provisional > 0 {
      return;
    }

    self.nodes[usize::from(node)].ended_by = NonZeroUsize::new(releases.laid()).filter(|_| ends);
    if ends {
      self.log_cache_finished(node, Finished::Ended(node));
    }
  }

  /// Whether the box `node` ended in the first `pages` pages.
  pub(crate) fn ended_by(&self, node: NodeId, pages: usize) -> bool {
    self.nodes[usize::from(node)]
      .ended_by
      .is_some_and(|ended| ended.get() <= pages)
  }

  /// Frees what the layout finished with in the first `pages` pages.
  pub(crate) fn release(&mut self, pages: usize) {
    let Some(mut releases) = self.releases.take() else {
      return;
    };

    while let Some((laid, finished)) = releases.pop_up_to(pages) {
      self.release_finished(&mut releases, pages, laid, finished);
    }
    self.releases = Some(releases);
    self.release_unplaced();
  }

  /// Drops the measures and inline items of the noted boxes that layout neither placed nor runs.
  fn release_unplaced(&mut self) {
    let mut measured = take(self.measured.get_mut());

    measured.sort_unstable();
    measured.dedup();
    for index in measured {
      let state = &mut self.nodes[index];

      if state.fragments.iter().any(|fragment| fragment.is_laid_out)
        || self.running.iter().any(|run| run.node as usize == index)
      {
        continue;
      }
      state.cache.release_measures();
      if matches!(state.inline_data, InlineData::Prepared(_)) {
        state.inline_data = InlineData::Empty;
      }
      self.render_nodes[index].item_shapes.clear();
    }
  }

  /// Notes that the box at `index` measured or prepared its inline items.
  pub(crate) fn note_measured(&self, index: usize) {
    if self.releases.is_some() {
      self.measured.borrow_mut().push(index);
    }
  }

  /// Runs `release_unplaced` once a batch of boxes is noted, as one page can measure a whole table.
  pub(crate) fn release_unplaced_batch(&mut self) {
    const BATCH: usize = 4096;

    if self.measured.get_mut().len() >= BATCH {
      self.release_unplaced();
    }
  }

  fn release_finished(
    &mut self,
    releases: &mut Releases,
    pages: usize,
    laid: usize,
    finished: Finished,
  ) {
    match finished {
      Finished::Items { node, fragment } => {
        if !releases.take_placed_items(node, fragment, laid) {
          return;
        }
        let page = self.live().page_holding(node, fragment);

        if page.is_none_or(|page| page >= pages) {
          releases.defer_items(node, fragment, page);
          return;
        }
        self.render_nodes[usize::from(node)]
          .fragment_items
          .release(fragment);
      }
      Finished::LayoutsBefore { node, fragment } => {
        self.nodes[usize::from(node)].cache.release_before(fragment);
      }
      Finished::Ended(node) => {
        if self.nodes[usize::from(node)]
          .ended_by
          .map(NonZeroUsize::get)
          != Some(laid)
        {
          return;
        }

        self.nodes[usize::from(node)].cache.release_all();
        self.nodes[usize::from(node)].inline_data = InlineData::Empty;
        self.tables.remove(&usize::from(node));
        self.table_columns.remove(&usize::from(node));
        self.repeated_roots.remove(&node);
        #[cfg(debug_assertions)]
        self.released_boxes.borrow_mut().insert(usize::from(node));
        for (laid, held) in releases.take_held(node) {
          self.release_finished(releases, pages, laid, held);
        }
      }
    }
  }
}

impl<'r> LayoutTree<'r> {
  /// Builds a layout tree from a render-node root.
  pub fn from_render_node(render_root: &'r RenderNode) -> Self {
    let capacity = render_root.layout_node_estimate();
    let mut tree = Self {
      nodes: Vec::with_capacity(capacity),
      render_nodes: Vec::with_capacity(capacity),
      inline_containers: FxHashMap::default(),
      tables: FxHashMap::default(),
      table_columns: FxHashMap::default(),
      table_fragments: FxHashMap::default(),
      table_hidden: FxHashMap::default(),
      hidden: FxHashSet::default(),
      hoisted_pairs: FxHashSet::default(),
      #[cfg(feature = "fragmentation")]
      hoisted_by: HoistedBy::default(),
      #[cfg(feature = "fragmentation")]
      runs: 0,
      #[cfg(feature = "fragmentation")]
      running: Vec::new(),
      #[cfg(feature = "fragmentation")]
      provisional: 0,
      table_part_styles: RecentStyles::default(),
      atomic_inlines: FxHashMap::default(),
      inline_contents: FxHashMap::default(),
      #[cfg(feature = "fragmentation")]
      repeated_roots: FxHashMap::default(),
      #[cfg(feature = "fragmentation")]
      releases: None,
      #[cfg(all(feature = "fragmentation", debug_assertions))]
      released_boxes: RefCell::default(),
      #[cfg(feature = "fragmentation")]
      measured: RefCell::default(),
    };

    tree.push_subtree(render_root);
    tree.nodes.shrink_to_fit();
    tree.render_nodes.shrink_to_fit();
    tree.prepare_tables(0);

    tree
  }

  /// Adds the atomic inline `child` its inline content placed to the boxes `parent` paints, at
  /// `path` among `parent`'s render children, keeping them in tree order.
  pub(crate) fn add_inline_box_children(
    &mut self,
    parent: NodeId,
    children: Vec<(NodeId, SmallVec<[usize; 2]>)>,
  ) {
    let state = &mut self.nodes[usize::from(parent)];
    let mut known: FxHashSet<NodeId> = state
      .box_children
      .iter()
      .map(|known| known.node_id)
      .collect();
    let mut box_children: Vec<(OrderedChild, usize)> =
      state.box_children.iter().cloned().zip(0..).collect();

    for (child, path) in children {
      let Some((&render_index, inline_path)) = path.split_first() else {
        continue;
      };

      if known.insert(child) {
        box_children.push((
          OrderedChild {
            render_index,
            inline_path: (!inline_path.is_empty()).then(|| inline_path.into()),
            node_id: child,
            hoisted_cb: None,
          },
          box_children.len(),
        ));
      }
    }
    if box_children.len() == state.box_children.len() {
      return;
    }
    sort_by(&mut box_children, |(a, _), (b, _)| {
      (a.render_index, a.inline_path.as_deref()).cmp(&(b.render_index, b.inline_path.as_deref()))
    });
    #[cfg(feature = "fragmentation")]
    {
      let known = self.nodes[usize::from(parent)].box_children.len();
      let mut moved = vec![0; box_children.len()];

      for (position, (child, previous)) in box_children.iter().enumerate() {
        moved[*previous] = position as u32;
        self.nodes[usize::from(child.node_id)].box_parent =
          Some((usize::from(parent) as u32, position as u32));
      }
      if let Some(links) = &mut self.nodes[usize::from(parent)].child_links {
        links.reorder(&moved);
      }
      // A box its inline content placed before it joined the box children.
      for (child, _) in box_children
        .iter()
        .filter(|(_, previous)| *previous >= known)
      {
        let containers: SmallVec<[usize; 2]> = self.nodes[usize::from(child.node_id)]
          .fragments
          .iter()
          .filter(|fragment| fragment.is_laid_out)
          .map(|fragment| fragment.container_fragment_index)
          .collect();

        for container_fragment_index in containers {
          self.link_child(child.node_id, container_fragment_index);
        }
      }
    }
    self.nodes[usize::from(parent)].box_children =
      box_children.into_iter().map(|(child, _)| child).collect();
  }

  /// The node the box `render_node` of an inline formatting context lays out as, its subtree
  /// appended to the tree the first time.
  pub(crate) fn atomic_inline_node(&mut self, render_node: &'r RenderNode) -> NodeId {
    if let Some(&node) = self.atomic_inlines.get(&render_node.context.box_id()) {
      return node;
    }

    let start = self.nodes.len();
    let node = NodeId::new(start);

    self.push_subtree(render_node);
    self.nodes[start].is_atomic_inline = true;
    self.prepare_tables(start);
    self
      .atomic_inlines
      .insert(render_node.context.box_id(), node);
    node
  }

  /// Fails loudly in debug builds when `what` of the box at `index` is read after it was released.
  #[cfg_attr(
    not(all(feature = "fragmentation", debug_assertions)),
    allow(unused_variables)
  )]
  fn assert_not_released(&self, index: usize, what: &str) {
    #[cfg(all(feature = "fragmentation", debug_assertions))]
    assert!(
      !self.released_boxes.borrow().contains(&index),
      "the {what} of box {index} were read after they were released"
    );
  }

  /// The prepared items of the inline formatting context the node at `index` establishes.
  pub(crate) fn inline_node_data(&mut self, index: usize) -> Rc<InlineNodeData<'r>> {
    self.assert_not_released(index, "inline items");
    #[cfg(feature = "fragmentation")]
    if !matches!(self.nodes[index].inline_data, InlineData::Prepared(_)) {
      self.note_measured(index);
    }
    self.nodes[index]
      .inline_data
      .prepare(InlineNode::new(self.render_nodes[index]))
  }

  /// Lets go of the prepared text of the cell `node` when one line of it measures the cell.
  pub(super) fn compact_cell_text(&mut self, node: NodeId) {
    let render_node = self.render_node(node);
    let style = self.layout_style(node);
    if !style.contains_inline_size()
      && !style.applies_layout_containment()
      && style.aspect_ratio.is_none()
      && render_node.text_control.is_none()
    {
      self
        .node_state_mut(node)
        .inline_data
        .compact(InlineNode::new(render_node));
    }
  }

  /// Appends the layout nodes of the subtree under `render_root`.
  fn push_subtree(&mut self, render_root: &'r RenderNode) {
    /// What the walk descends into: a node's render children, or for an inline formatting
    /// context the out-of-flow boxes inside its inline content.
    enum PendingChildren<'r> {
      Render(&'r [RenderNode]),
      OutOfFlow(Vec<InlineOutOfFlow<'r>>),
    }

    impl<'r> PendingChildren<'r> {
      fn get(&self, index: usize) -> Option<InlineOutOfFlow<'r>> {
        match self {
          Self::Render(children) => children.get(index).map(|child| InlineOutOfFlow {
            path: SmallVec::from_elem(index, 1),
            node: child,
            container: None,
          }),
          Self::OutOfFlow(children) => children.get(index).cloned(),
        }
      }

      fn len(&self) -> usize {
        match self {
          Self::Render(children) => children.len(),
          Self::OutOfFlow(children) => children.len(),
        }
      }
    }

    struct PendingNode<'r> {
      node_id: NodeId,
      /// The path from its parent, as its parent's [`OrderedChild`] records it.
      render_path: SmallVec<[usize; 2]>,
      /// The inline box containing it, when it is out of flow.
      inline_container: Option<&'r RenderNode>,
      next_child_index: usize,
      children: PendingChildren<'r>,
      child_ids: Vec<NodeId>,
      box_children: Vec<OrderedChild>,
    }

    fn push_node_state<'r>(
      nodes: &mut Vec<LayoutNodeState<'r>>,
      render_nodes: &mut Vec<&'r RenderNode>,
      recent_styles: &mut RecentStyles<LayoutStyle>,
      InlineOutOfFlow {
        path: render_path,
        node: render_node,
        container: inline_container,
      }: InlineOutOfFlow<'r>,
    ) -> PendingNode<'r> {
      let node_id = NodeId::new(nodes.len());
      let is_inline_children = render_node.should_create_inline_layout();
      let children = if is_inline_children {
        PendingChildren::OutOfFlow(render_node.inline_out_of_flow())
      } else {
        PendingChildren::Render(render_node.children.as_deref().unwrap_or_default())
      };
      render_nodes.push(render_node);

      let layout_style = render_node.layout_box_style(&render_node.context.sizing);

      nodes.push(LayoutNodeState::new(
        recent_styles.share(layout_style),
        is_inline_children,
        ContainingBlockClaims::of(&render_node.context.style),
      ));

      let capacity = children.len();
      PendingNode {
        node_id,
        render_path,
        inline_container,
        next_child_index: 0,
        children,
        child_ids: Vec::with_capacity(capacity),
        box_children: Vec::with_capacity(capacity),
      }
    }

    let Self {
      nodes,
      render_nodes,
      inline_containers,
      ..
    } = self;
    let mut recent_styles = RecentStyles::default();
    let root = push_node_state(
      nodes,
      render_nodes,
      &mut recent_styles,
      InlineOutOfFlow {
        path: SmallVec::new(),
        node: render_root,
        container: None,
      },
    );
    let mut stack = vec![root];

    while let Some(current) = stack.last_mut() {
      if let Some(child) = current.children.get(current.next_child_index) {
        current.next_child_index += 1;
        let pending = push_node_state(nodes, render_nodes, &mut recent_styles, child);

        stack.push(pending);
        continue;
      }

      let Some(finished) = stack.pop() else {
        break;
      };
      let index = usize::from(finished.node_id);
      let mut child_ids = finished.child_ids;

      let display = nodes[index].layout_style.display;

      if display.is_flex() || display.is_grid() {
        sort_by_key(&mut child_ids, |&child_id| {
          render_nodes
            .get(usize::from(child_id))
            .map_or(0, |child| child.context.style.misc3_data.order.0)
        });
      }
      nodes[index].children = child_ids.into();
      nodes[index].box_children = finished.box_children.into_boxed_slice();

      if let Some(parent) = stack.last_mut() {
        if let Some(container) = finished.inline_container {
          inline_containers.insert(index, container);
        }
        parent.child_ids.push(finished.node_id);

        let (&render_index, inline_path) = finished.render_path.split_first().unwrap_or((&0, &[]));

        #[cfg(feature = "fragmentation")]
        {
          nodes[index].box_parent = Some((
            usize::from(parent.node_id) as u32,
            parent.box_children.len() as u32,
          ));
        }
        parent.box_children.push(OrderedChild {
          render_index,
          inline_path: (!inline_path.is_empty()).then(|| inline_path.into()),
          node_id: finished.node_id,
          hoisted_cb: None,
        });
      }
    }
  }

  /// Lays out the whole tree in `available_space`, the initial containing block.
  pub fn compute_layout(&mut self, available_space: Size<AvailableSpace>) {
    let space = self.root_space(available_space);
    let definite = |available: AvailableSpace| match available {
      AvailableSpace::Definite(size) => LayoutUnit::from_float(size),
      AvailableSpace::MinContent | AvailableSpace::MaxContent => LayoutUnit::ZERO,
    };
    let (location, result) = if self.layout_style(NodeId::ROOT).is_out_of_flow() {
      // An out-of-flow root is positioned in the initial containing block.
      let initial_containing_block = ContainingBlock {
        origin: Point::new(LayoutUnit::ZERO, LayoutUnit::ZERO),
        size: available_space.map(definite),
      };

      self.lay_out_out_of_flow_box(
        &OutOfFlowCandidate::new(NodeId::ROOT, StaticPosition::default()),
        initial_containing_block,
        &space,
      )
    } else {
      let margins = margins_for(
        self.layout_style(NodeId::ROOT),
        space.percentage_resolution_inline_size,
        Direction::Ltr,
      );

      (
        Point::new(margins.inline_start, margins.block_start),
        self.layout(NodeId::ROOT, &space),
      )
    };

    self.place_child(NodeId::ROOT, 0, 0, location, &result);

    if result.out_of_flow.is_empty() {
      return;
    }

    // An indefinite axis of the initial containing block falls back to the root's padding box.
    let root_padding_box = ContainingBlock::padding_box(
      Size {
        width: result.size.inline_size,
        height: result.size.block_size,
      },
      result.border,
    );
    let viewport = |available: AvailableSpace,
                    origin: LayoutUnit,
                    fallback: (LayoutUnit, LayoutUnit)| match available {
      AvailableSpace::Definite(size) => (LayoutUnit::ZERO - origin, LayoutUnit::from_float(size)),
      AvailableSpace::MinContent | AvailableSpace::MaxContent => fallback,
    };
    let (x, width) = viewport(
      available_space.width,
      location.x,
      (root_padding_box.origin.x, root_padding_box.size.width),
    );
    let (y, height) = viewport(
      available_space.height,
      location.y,
      (root_padding_box.origin.y, root_padding_box.size.height),
    );

    self.lay_out_out_of_flow(
      OutOfFlowLayoutPart::new(
        (NodeId::ROOT, 0),
        ContainingBlockClaims::ALL,
        ContainingBlock {
          origin: Point::new(x, y),
          size: Size { width, height },
        },
        &space,
      ),
      result.out_of_flow.clone(),
    );
  }

  /// The initial containing block of a document laid out in `available_space`: a min-content or
  /// max-content width becomes the root's contribution and margins, which the root then fills.
  fn initial_containing_block(
    &mut self,
    available_space: Size<AvailableSpace>,
  ) -> Size<AvailableSpace> {
    if let AvailableSpace::Definite(_) = available_space.width {
      return available_space;
    }

    let (min_width, max_width) = self.root_min_max_widths(available_space.height);
    let margins = margins_for(self.layout_style(NodeId::ROOT), None, Direction::Ltr);
    let width = match available_space.width {
      AvailableSpace::MinContent => min_width,
      _ => max_width,
    };

    Size {
      width: AvailableSpace::Definite(width + margins.inline_sum().to_float()),
      ..available_space
    }
  }

  /// The root's border-box min- and max-content widths, as Blink's `ComputeMinMaxSizes`.
  pub(crate) fn root_min_max_widths(&mut self, available_height: AvailableSpace) -> (f32, f32) {
    let mut space = self.root_space(Size {
      width: AvailableSpace::MaxContent,
      height: available_height,
    });

    space.available_inline_size = None;
    space.cache_slot = CacheSlot::Measure;

    let sizes = self
      .min_and_max_content_contribution(NodeId::ROOT, &space)
      .sizes;

    (sizes.min_size.to_float(), sizes.max_size.to_float())
  }

  /// Consumes the tree into immutable per-node layout results.
  pub(crate) fn into_results(mut self) -> LayoutResults {
    // The last box in layout order that positioned a box wins.
    let mut containing_blocks = FxHashMap::default();

    for (index, node) in self.nodes.iter().enumerate() {
      for &child in &node.hoisted_children {
        containing_blocks.insert(child, NodeId::new(index));
      }
    }
    // A box another node than its box-tree parent positioned resolves against that containing
    // block.
    for (index, node) in self.nodes.iter_mut().enumerate() {
      for child in node.box_children.iter_mut() {
        child.hoisted_cb = containing_blocks
          .get(&child.node_id)
          .copied()
          .filter(|&container| usize::from(container) != index);
      }
    }

    #[cfg(feature = "fragmentation")]
    let hoisted_children = self
      .nodes
      .iter()
      .enumerate()
      .filter(|(_, node)| !node.hoisted_children.is_empty())
      .map(|(index, node)| (NodeId::new(index), node.hoisted_children.clone()))
      .collect();

    // A fresh allocation: collecting in place keeps the node states' much larger one alive.
    let mut nodes = Vec::with_capacity(self.nodes.len());

    nodes.extend(self.nodes.into_iter().map(|node| LayoutResultNode {
      fragments: node.fragments,
      box_children: node.box_children,
    }));
    LayoutResults {
      nodes,
      tables: self.table_fragments,
      hidden: self.hidden,
      #[cfg(feature = "fragmentation")]
      hoisted_children,
    }
  }

  pub(in crate::layout) fn hidden_parts(&self, table: NodeId) -> Option<&HiddenParts> {
    self.table_hidden.get(&table)
  }

  /// Keeps `parts` as the cells and rows the layout of the table `table` hid, in place of the ones
  /// it hid before.
  pub(in crate::layout) fn set_hidden_parts(&mut self, table: NodeId, parts: HiddenParts) {
    let before = self.table_hidden.get(&table).map(|before| &before.nodes);

    for &node in before.into_iter().flatten() {
      self.hidden.remove(&usize::from(node));
    }
    self
      .hidden
      .extend(parts.nodes.iter().map(|&node| usize::from(node)));
    self.table_hidden.insert(table, parts);
  }

  /// The layout so far, for reading while it lays out more pages.
  #[cfg(feature = "fragmentation")]
  pub fn view(&self) -> LayoutView<'_> {
    LayoutView::Live(self.live())
  }

  /// The layout so far, as the view reads it while it lays out more pages.
  #[cfg(feature = "fragmentation")]
  fn live(&self) -> LiveLayout<'_> {
    LiveLayout {
      nodes: &self.nodes,
      tables: &self.table_fragments,
      hidden: &self.hidden,
      hoisted_by: &self.hoisted_by,
    }
  }

  #[cfg(feature = "fragmentation")]
  pub(in crate::layout) fn begin_run(&mut self, node: NodeId) -> u32 {
    self.runs += 1;
    self.running.push(PlacedBy {
      node: usize::from(node) as u32,
      run: self.runs,
    });
    self.runs
  }

  #[cfg(feature = "fragmentation")]
  pub(in crate::layout) fn end_run(&mut self) {
    self.running.pop();
  }

  /// The run placing a fragment now: the innermost one, none when a page places the root.
  #[cfg(feature = "fragmentation")]
  pub(in crate::layout) fn running(&self) -> PlacedBy {
    self.running.last().copied().unwrap_or_default()
  }

  pub(crate) fn node_state(&self, node: NodeId) -> &LayoutNodeState<'r> {
    &self.nodes[usize::from(node)]
  }

  pub(crate) fn node_state_mut(&mut self, node: NodeId) -> &mut LayoutNodeState<'r> {
    &mut self.nodes[usize::from(node)]
  }

  /// Blink's `LayoutBox::SetLayoutResult`: keeps `fragment` as `node`'s fragment
  /// `fragment_index`.
  pub(crate) fn set_fragment(
    &mut self,
    node: NodeId,
    fragment_index: usize,
    fragment: BoxFragment,
  ) {
    let fragments = &mut self.nodes[usize::from(node)].fragments;

    if fragment_index < fragments.len() {
      fragments[fragment_index] = fragment;
    } else {
      debug_assert_eq!(
        fragment_index,
        fragments.len(),
        "a fragment follows the one before it"
      );
      fragments.push(fragment);
    }
    #[cfg(feature = "fragmentation")]
    if fragment.is_laid_out {
      self.link_child(node, fragment.container_fragment_index);
    }
  }

  /// Logs that `child`'s box parent's fragment `container_fragment_index` holds it.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn link_child(&mut self, child: NodeId, container_fragment_index: usize) {
    if let Some((parent, position)) = self.nodes[usize::from(child)].box_parent {
      self.nodes[parent as usize]
        .child_links
        .get_or_insert_default()
        .link(container_fragment_index, position);
    }
  }

  /// Logs that a box other than its box parent may position `child`.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn link_hoisted_child(&mut self, child: NodeId) {
    if let Some((parent, position)) = self.nodes[usize::from(child)].box_parent {
      self.nodes[parent as usize]
        .child_links
        .get_or_insert_default()
        .link_hoisted(position);
    }
  }

  /// The number of nodes in the tree.
  pub(in crate::layout) fn node_count(&self) -> usize {
    self.nodes.len()
  }

  /// The render node `node` lays out.
  pub(in crate::layout) fn render_node(&self, node: impl Into<usize>) -> &'r RenderNode {
    self.render_nodes[node.into()]
  }

  /// The children `node` lays out, in layout order.
  pub(crate) fn child_nodes(&self, node: NodeId) -> Rc<[NodeId]> {
    Rc::clone(&self.node_state(node).children)
  }

  /// The style `node` lays out with.
  pub(crate) fn layout_style(&self, node: NodeId) -> &LayoutStyle {
    &self.node_state(node).layout_style
  }

  pub(crate) fn layout_style_rc(&self, node: NodeId) -> &Rc<LayoutStyle> {
    &self.node_state(node).layout_style
  }

  /// The inline box that is the containing block of the out-of-flow `node` in an inline
  /// formatting context, if one is.
  pub(crate) fn inline_container(&self, node: NodeId) -> Option<&'r RenderNode> {
    self.inline_containers.get(&usize::from(node)).copied()
  }

  /// The inline spans containing any of `boxes`, each once, in the order `boxes` first meets them.
  pub(crate) fn inline_containers_of(&self, boxes: &[NodeId]) -> Vec<&'r RenderNode> {
    let mut containers: Vec<&'r RenderNode> = Vec::new();

    for &child in boxes {
      if let Some(container) = self.inline_container(child)
        && !containers
          .iter()
          .any(|known| known.context.box_id() == container.context.box_id())
      {
        containers.push(container);
      }
    }

    containers
  }

  pub(in crate::layout) fn table_structure(&self, table: NodeId) -> Option<Rc<TableStructure>> {
    self.assert_not_released(table.into(), "table structure");
    self.tables.get(&usize::from(table)).cloned()
  }

  pub(in crate::layout) fn set_table_structure(
    &mut self,
    table: NodeId,
    structure: TableStructure,
  ) {
    self.tables.insert(usize::from(table), Rc::new(structure));
  }

  pub(in crate::layout) fn table_column_constraints(
    &self,
    table: NodeId,
  ) -> Option<Rc<ColumnConstraints>> {
    self.assert_not_released(table.into(), "column constraints");
    self.table_columns.get(&usize::from(table)).cloned()
  }

  pub(in crate::layout) fn set_table_column_constraints(
    &mut self,
    table: NodeId,
    columns: Rc<ColumnConstraints>,
  ) {
    self.table_columns.insert(usize::from(table), columns);
  }

  /// Copies the table `table`'s paint data for fragment `source` to fragment `target`.
  #[cfg(feature = "fragmentation")]
  pub(in crate::layout) fn repeat_table_fragment(
    &mut self,
    table: NodeId,
    source: usize,
    target: usize,
  ) {
    let Some(fragments) = self.table_fragments.get_mut(&usize::from(table)) else {
      return;
    };
    let Some(fragment) = fragments.get(source).cloned() else {
      return;
    };

    if fragments.len() <= target {
      fragments.resize_with(target + 1, TableFragment::default);
    }
    fragments[target] = fragment;
  }

  pub(in crate::layout) fn set_table_fragment(
    &mut self,
    table: NodeId,
    fragment_index: usize,
    fragment: TableFragment,
  ) {
    let fragments = self.table_fragments.entry(usize::from(table)).or_default();

    fragments.truncate(fragment_index);
    push_tight(fragments, fragment);
  }

  /// Changes what `node`'s part in a table changes in its styles.
  pub(in crate::layout) fn set_table_box_style(&mut self, node: NodeId, table_box: TableBoxStyle) {
    let index = usize::from(node);
    let render_node = self.render_nodes[index];
    let sizing = &render_node.context.sizing;
    let mut layout_style = render_node.layout_box_style(sizing);
    let state = &mut self.nodes[index];

    table_box.apply(&mut layout_style);
    state.table_box = table_box;
    state.layout_style = self.table_part_styles.share(layout_style);
    state.cache.clear();
  }

  /// `node`'s layout so far.
  pub(in crate::layout) fn computed_layout(
    &self,
    node: NodeId,
    fragment_index: usize,
  ) -> ComputedLayout {
    self.nodes[usize::from(node)].fragments[fragment_index].layout
  }
}

/// Pushes `item`, allocating room for only it when `entries` is empty: most boxes keep one entry
/// per kind, where a first push would make room for four.
pub(crate) fn push_tight<T>(entries: &mut Vec<T>, item: T) {
  if entries.capacity() == 0 {
    entries.reserve_exact(1);
  }
  entries.push(item);
}

impl RenderNode {
  /// Blink's `HasDescendantThatDependsOnPercentageBlockSize`.
  pub(crate) fn has_descendant_that_depends_on_percentage_block_size(&self) -> bool {
    self.children.iter().flatten().any(|child| {
      let style = child.layout_box_style(&child.context.sizing);

      !style.is_out_of_flow()
        && (child.depends_on_percentage_block_size(&style)
          || (style.position == Position::Relative
            && (style.inset.top.has_percent() || style.inset.bottom.has_percent())))
    })
  }

  /// Blink's `DependsOnPercentageBlockSize` of the box's fragment laid out with `style`: its block
  /// size resolves a percentage, or the content of an inline or anonymous box does.
  pub(crate) fn depends_on_percentage_block_size(&self, style: &LayoutStyle) -> bool {
    if self.is_inline_span() {
      return self.has_descendant_that_depends_on_percentage_block_size();
    }

    style.size.height.may_have_percent_dependence()
      || style.min_size.height.may_have_percent_dependence()
      || style.max_size.height.may_have_percent_dependence()
      || (self.origin == NodeOrigin::Anonymous
        && self.has_descendant_that_depends_on_percentage_block_size())
  }
}

impl RenderNode {
  /// The style the native layout lays this node out with: its own override when it has one,
  /// otherwise its computed style.
  pub(crate) fn layout_box_style(&self, sizing: &SizingContext) -> LayoutStyle {
    let mut style = match self.layout_style_override.as_deref() {
      Some(style) => LayoutStyle {
        is_replaced: self.is_replaced(),
        ..style.clone()
      },
      None => LayoutStyle::from_computed(&self.context.style, sizing, self.is_replaced()),
    };

    style.ignores_overflow_for_inline_block_baseline =
      matches!(self.text_control, Some(TextControlBox::InnerEditor(_)));
    style.takes_border_box_baseline = default_checkable_size(&self.context).is_some();
    if self.is_flex_or_grid_item {
      style.float = LayoutFloat::None;
    }
    style
  }

  fn is_replaced(&self) -> bool {
    self.node.as_ref().is_some_and(Node::is_replaced_element)
  }

  /// `context`, the node's own or one derived from it, as the node's image content draws in it: an
  /// `svg` element's inherits the box's `color`, and any other image is a document isolated from
  /// it, as Blink's `SVGImage` is.
  #[doc(hidden)]
  pub fn image_context<'c>(&self, context: &'c RenderContext) -> Cow<'c, RenderContext> {
    #[cfg(feature = "svg")]
    if self
      .node
      .as_ref()
      .is_some_and(|node| node.is_element(HtmlTag::Svg))
    {
      return Cow::Owned(context.for_svg_element());
    }

    Cow::Borrowed(context)
  }

  /// A box with no layout override.
  pub(crate) fn new(
    context: RenderContext,
    origin: NodeOrigin,
    node: Option<Node>,
    children: Option<Box<[RenderNode]>>,
  ) -> Self {
    Self {
      context,
      node,
      origin,
      children,
      layout_style_override: None,
      anonymous_text_content: None,
      alternative_text: None,
      force_inline_layout: false,
      is_block_in_inline: false,
      is_root_element: false,
      is_flex_or_grid_item: false,
      is_text_run: false,
      text_control: None,
      canvas_background: None,
      fragment_items: FragmentItemsCache::default(),
      item_shapes: ItemShapes::default(),
    }
  }

  /// Whether it has inline content of its own to lay out.
  pub(crate) fn has_own_inline_content(&self) -> bool {
    let font_style = SizedFontStyle::from_style(&self.context.style, &self.context);

    OwnContent::of(self).has_inline_content(&font_style)
  }

  /// About how many layout nodes its subtree builds, positioned inline spans included.
  fn layout_node_estimate(&self) -> usize {
    let mut count = 0;
    let mut boxes = vec![self];
    let mut inline = Vec::new();

    while let Some(node) = boxes.pop() {
      count += 1;

      let children = node.children.iter().flatten();

      if node.should_create_inline_layout() {
        inline.extend(children);
      } else {
        boxes.extend(children);
      }

      while let Some(item) = inline.pop() {
        if item.is_out_of_flow() {
          boxes.push(item);
        } else if item.is_inline_span() {
          count += usize::from(item.context.style.base_data.position.is_positioned());
          inline.extend(item.children.iter().flatten());
        }
      }
    }

    count
  }

  #[cfg(test)]
  pub(crate) fn fragment_items_in(&self, layout: ComputedLayout) -> Option<Rc<FragmentItems>> {
    self.fragment_items_of(0, layout)
  }

  /// The fragment items fragment `fragment_index` laid out to in the content box of `layout`, if
  /// that fragment laid out there last.
  pub(crate) fn fragment_items_of(
    &self,
    fragment_index: usize,
    layout: ComputedLayout,
  ) -> Option<Rc<FragmentItems>> {
    self
      .fragment_items
      .get(fragment_index)
      .filter(|items| items.content_box == ContentBox::of(layout))
  }

  /// Forgets the fragment items and item shapes it and the boxes under it took, which no longer
  /// hold once the tree may have changed since.
  pub(crate) fn clear_layout_caches(&self) {
    let mut stack = vec![self];

    while let Some(node) = stack.pop() {
      node.fragment_items.clear();
      node.item_shapes.clear();
      stack.extend(node.children.iter().flatten());
    }
  }

  /// An anonymous box laid out with `layout_style` instead of its computed style.
  fn anonymous(
    context: RenderContext,
    node: Option<Node>,
    children: Option<Box<[RenderNode]>>,
    layout_style: Rc<LayoutStyle>,
  ) -> Self {
    let mut anonymous = Self::new(context, NodeOrigin::Anonymous, node, children);

    anonymous.layout_style_override = Some(layout_style);
    anonymous
  }

  pub(super) fn anonymous_text_item(parent_context: &RenderContext, text: String) -> Self {
    Self::text_item(RenderContext::for_anonymous(parent_context), text)
  }

  fn text_item(context: RenderContext, text: String) -> Self {
    let layout_style = block_style(&context);
    let mut item = Self::anonymous(context, None, None, layout_style);

    item.anonymous_text_content = Some(text);
    item.force_inline_layout = true;
    item.is_text_run = true;
    item
  }

  fn anonymous_block_container(parent_context: &RenderContext, children: Vec<RenderNode>) -> Self {
    let context = RenderContext::for_anonymous(parent_context);
    let layout_style = block_style(&context);

    Self::anonymous(
      context,
      None,
      Some(children.into_boxed_slice()),
      layout_style,
    )
  }

  /// Blink's `LayoutInline::CreateAnonymousContainerForBlockChildren`, which takes the inline box's
  /// direction for the blocks it holds.
  fn block_in_inline(parent_context: &RenderContext, children: Vec<RenderNode>) -> Self {
    let context = RenderContext::for_anonymous(parent_context);
    let layout_style = block_style(&context);
    let mut block = Self::anonymous(
      context,
      None,
      Some(children.into_boxed_slice()),
      layout_style,
    );

    block.is_block_in_inline = true;
    block
  }

  pub(super) fn anonymous_image_item(
    parent_context: &RenderContext,
    image: BackgroundImage,
  ) -> Self {
    // Cap image content to the parent pseudo's box so explicit `width` / `height`
    // on the pseudo wins over intrinsic / default sizing.
    let max_size = Size::all(LayoutLength::Percent(1.0));

    match image {
      BackgroundImage::Url(url) => Self::anonymous(
        RenderContext::for_anonymous(parent_context),
        Some(Node::image(url)),
        None,
        Rc::new(LayoutStyle {
          max_size,
          ..LayoutStyle::default()
        }),
      ),
      gradient => {
        let mut context = RenderContext::for_anonymous(parent_context);

        context.style_mut().background_data_mut().background_image =
          Some(BackgroundImages::from([gradient]));
        Self::anonymous(
          context,
          Some(Node::container([])),
          None,
          // css-images-3 §5.1 default object size when the parent is auto.
          Rc::new(LayoutStyle {
            size: Size {
              width: LayoutLength::Fixed(300.0),
              height: LayoutLength::Fixed(150.0),
            },
            max_size,
            ..LayoutStyle::default()
          }),
        )
      }
    }
  }

  /// An element's own text, moved into a child so generated content can precede it or its
  /// content can align.
  fn generated_sibling_text(parent_context: &RenderContext, text: String) -> Self {
    let (style, sizing, current_color) =
      parent_context.resolve_pseudo_style(&MatchedDeclarationsView::default());
    let context = RenderContext::from_parent(parent_context, style, sizing, current_color);

    Self::text_item(context, text)
  }

  /// Blink's `CreateAnonymousPageLayoutObject`: an anonymous block of the page context, styled as
  /// `context` and laid out as `layout_style`, holding `children`.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn page_box(
    context: RenderContext,
    children: Box<[Self]>,
    layout_style: LayoutStyle,
  ) -> Self {
    Self::anonymous(
      context,
      Some(Node::container([])),
      Some(children),
      Rc::new(layout_style),
    )
  }

  /// Blink's `CreateBlockNodeIfNeeded`: the children the `content` of a page-margin box styled
  /// as `context` generates, `None` when it is `normal` or `none`.
  #[cfg(feature = "fragmentation")]
  pub(super) fn page_margin_content(
    context: &RenderContext,
    counters: &mut CountersAttachmentContext,
  ) -> Option<Box<[Self]>> {
    let ContentValue::Items(items) = &context.style.misc1_data.content else {
      return None;
    };

    counters.enter_page_object(&context.style, PageObject::MarginBox);

    let mut children =
      Self::pseudo_content_children(&Node::container([]), context, items.clone(), counters);

    counters.leave_page_object(&context.style, PageObject::MarginBox);

    // The box is a block container, where generated images sit in the text's lines.
    for child in &mut children {
      if child.anonymous_text_content.is_none() {
        child.context.style_mut().base_data_mut().display = Display::Inline;

        if let Some(style) = &mut child.layout_style_override {
          Rc::make_mut(style).display = Display::Inline;
        }
      }
    }

    Some(children)
  }

  /// The children `items` generate: an image each, and the text between them as one anonymous
  /// text item, as Blink wraps adjacent generated text in one anonymous flex or grid item.
  fn pseudo_content_children(
    originating_node: &Node,
    pseudo_context: &RenderContext,
    items: Box<[ContentItem]>,
    counters: &mut CountersAttachmentContext,
  ) -> Box<[Self]> {
    let mut children = Vec::with_capacity(items.len());
    let mut text = String::new();
    let mut alternative = None;
    let direction = pseudo_context.style.inherited_data.direction;
    let flush = |text: &mut String, children: &mut Vec<Self>| {
      if !text.is_empty() {
        children.push(Self::anonymous_text_item(pseudo_context, take(text)));
      }
    };

    for item in items {
      match item {
        ContentItem::Image(image) => {
          flush(&mut text, &mut children);
          children.push(Self::anonymous_image_item(pseudo_context, *image));
        }
        ContentItem::Alternative(items) => {
          let mut resolved = String::new();

          for item in &items {
            Self::push_content_text(&mut resolved, item, originating_node, direction, counters);
          }

          alternative = Some(Rc::<str>::from(resolved));
        }
        item => {
          Self::push_content_text(&mut text, &item, originating_node, direction, counters);
        }
      }
    }

    flush(&mut text, &mut children);

    // The boxes share one string, which is read once for all of them.
    if let Some(alternative) = alternative {
      for child in &mut children {
        child.alternative_text = Some(Rc::clone(&alternative));
      }
    }

    children.into_boxed_slice()
  }

  /// Appends the text `item` generates, nothing for one that is not text.
  fn push_content_text(
    text: &mut String,
    item: &ContentItem,
    originating_node: &Node,
    direction: Direction,
    counters: &mut CountersAttachmentContext,
  ) {
    match item {
      ContentItem::Text(content) => text.push_str(content),
      ContentItem::Attr(attr) => text.push_str(
        originating_node
          .attribute(&attr.name)
          .unwrap_or(&attr.fallback),
      ),
      ContentItem::Counter(counter) => {
        let values = counters.get_counter_values(&counter.name, counter.separator.is_none());

        text.push_str(&counter.text(&values, direction));
      }
      ContentItem::Image(_) | ContentItem::Alternative(_) => {}
    }
  }

  /// The box of `pseudo`, entering and leaving it in `counters` around its content.
  fn from_pseudo(
    pseudo: PendingPseudo,
    originating_node: &Node,
    counters: &mut CountersAttachmentContext,
  ) -> Box<[Self]> {
    let PendingPseudo {
      context: mut pseudo_context,
      items,
    } = pseudo;

    counters.enter_object(&pseudo_context.style, ListItemCounter::None);

    let mut children =
      Self::pseudo_content_children(originating_node, &pseudo_context, items, counters);

    counters.leave_object(&pseudo_context.style, ListItemCounter::None);

    if pseudo_context.style.base_data.display == Display::Contents {
      return children;
    }

    // A flex or grid pseudo-element lays its content out as items, as a table one fixes up its
    // parts.
    if Self::holds_table_parts(&pseudo_context)
      || pseudo_context
        .style
        .base_data
        .display
        .should_blockify_children()
    {
      children = Self::normalize_children(&mut pseudo_context, children, false);
    }

    Box::from([Self::new(
      pseudo_context,
      NodeOrigin::Pseudo,
      Some(Node::container([])),
      Some(children),
    )])
  }

  /// The marker as the item's first child, as Blink's `::marker` is.
  fn attach_marker(&mut self, marker: RenderNode) {
    if self.should_create_inline_layout() {
      self.insert_first_child(marker);
      return;
    }

    let has_block_content = self.children.as_deref().is_some_and(|children| {
      children
        .iter()
        .any(|child| !child.participates_in_inline_formatting_context())
    });

    if !has_block_content {
      // Text of its own, or nothing at all: the marker shares that line.
      self.force_inline_layout = true;
      self.insert_first_child(marker);
      return;
    }

    if marker.is_outside_list_marker() {
      self.insert_first_child(marker);
      return;
    }

    // Block-level content an inside marker may not join, so it gets a line of its own.
    let mut line = RenderNode::anonymous_block_container(&self.context, vec![marker]);
    line.force_inline_layout = true;

    self.insert_first_child(line);
  }

  fn insert_first_child(&mut self, child: RenderNode) {
    let mut children = Vec::from(self.children.take().unwrap_or_default());

    children.insert(0, child);
    self.children = Some(children.into_boxed_slice());
  }

  /// The generated `::marker` box, its first child as Blink's `::marker` pseudo-element is.
  pub(crate) fn marker(&self) -> Option<&RenderNode> {
    self
      .children
      .as_deref()?
      .first()
      .filter(|child| child.origin == NodeOrigin::Marker)
  }

  /// Its children after the marker, which its own text comes between.
  pub(crate) fn children_after_marker(&self) -> &[RenderNode] {
    let children = self.children.as_deref().unwrap_or_default();

    &children[usize::from(self.marker().is_some())..]
  }

  fn is_br(&self) -> bool {
    self.node.as_ref().is_some_and(Node::is_br)
  }

  fn is_anonymous_text_item(&self) -> bool {
    self.anonymous_text_content.is_some() && self.node.is_none()
  }

  fn is_whitespace_only_text_node(&self) -> bool {
    self
      .node
      .as_ref()
      .is_some_and(Node::is_whitespace_only_text)
  }

  // Only fully collapsible white space may be dropped.
  pub(super) fn is_collapsible_whitespace_only_text_node(&self) -> bool {
    self.context.style.inherited_data.white_space_collapse == WhiteSpaceCollapse::Collapse
      && self.is_whitespace_only_text_node()
  }

  /// Whether the node paints its own shadows, background, and border, unlike a hidden or anonymous box.
  pub fn paints_own_box(&self) -> bool {
    self.node.is_some() && self.context.style.is_visible()
  }

  /// True if any direct child is an anonymous text item.
  pub fn has_anonymous_text_item_child(&self) -> bool {
    self
      .children
      .as_ref()
      .is_some_and(|children| children.iter().any(RenderNode::is_anonymous_text_item))
  }

  /// Whether it is a text node without a tag, whose text belongs to its parent element.
  pub(crate) fn is_untagged_text(&self) -> bool {
    self
      .node
      .as_ref()
      .is_some_and(|node| matches!(node.kind, NodeKind::Text(_)) && node.tag_name().is_none())
  }

  /// The authored node's document-order position, absent for generated boxes.
  pub fn source_order(&self) -> Option<usize> {
    match self.origin {
      NodeOrigin::Authored { source_order } => Some(source_order),
      _ => None,
    }
  }

  /// Resolves the descendant at `path` (child indices from this node).
  pub fn node_at_path(&self, path: &[usize]) -> Option<&RenderNode> {
    let mut current = self;
    for &index in path {
      current = current.children.as_deref()?.get(index)?;
    }
    Some(current)
  }

  pub(crate) fn is_inline_level(&self) -> bool {
    self.context.style.base_data.display.is_inline_level()
  }

  /// Blink's `IsAtomicInlineLevel` for an inline-level box: an inline replaced element, or an
  /// inline-level container whose content lays out as a box of its own.
  pub(crate) fn is_inline_atomic_container(&self) -> bool {
    match self.context.style.base_data.display {
      Display::InlineBlock
      | Display::InlineFlex
      | Display::InlineGrid
      | Display::InlineTable
      | Display::WebkitInlineBox => true,
      Display::Inline => self.is_replaced(),
      _ => false,
    }
  }

  /// True if this node is laid out as an inline-level box (atomic inline or float).
  pub(crate) fn participates_as_inline_box(&self) -> bool {
    self.is_inline_atomic_container() || self.context.style.base_data.float != Float::None
  }

  fn participates_in_inflow_inline_formatting_context(&self) -> bool {
    self.is_inline_level()
      || self.is_inline_atomic_container()
      || self.anonymous_text_content.is_some()
  }

  /// Blink's `IsOriginalDisplayInlineType`: whether the box was inline-level before positioning or
  /// floating blockified it.
  pub(crate) fn is_original_display_inline_type(&self) -> bool {
    self.context.style.original_display.is_inline_level()
  }

  pub(crate) fn participates_in_inline_formatting_context(&self) -> bool {
    self.participates_in_inflow_inline_formatting_context()
      || self.is_out_of_flow()
      || self.context.style.base_data.float != Float::None
  }

  pub(crate) fn is_out_of_flow(&self) -> bool {
    self.context.style.base_data.position.is_out_of_flow()
  }

  /// True if this node's children form an inline formatting context.
  pub fn should_create_inline_layout(&self) -> bool {
    self.force_inline_layout
      || (matches!(
        self.context.style.base_data.display,
        Display::Block
          | Display::FlowRoot
          | Display::InlineBlock
          | Display::ListItem
          | Display::TableCell
          | Display::TableCaption
      ) && self.children.as_ref().is_some_and(|children| {
        // `all` first: it stops at a block child, so a block container answers at once.
        children
          .iter()
          .all(RenderNode::participates_in_inline_formatting_context)
          && children
            .iter()
            .any(RenderNode::participates_in_inflow_inline_formatting_context)
      }))
  }

  /// Builds a render tree from a node under the given parent context.
  pub fn from_node(parent_context: &RenderContext, node: Node) -> Self {
    Self::build(parent_context, node, MatchRoot::Element)
  }

  /// Builds a render tree from `initial_containing_block`, a box that stands in for the initial
  /// containing block: each node it holds is a root element.
  pub fn from_initial_containing_block(
    parent_context: &RenderContext,
    initial_containing_block: Node,
  ) -> Self {
    Self::build(
      parent_context,
      initial_containing_block,
      MatchRoot::InitialContainingBlock,
    )
  }

  fn build(parent_context: &RenderContext, mut node: Node, root: MatchRoot) -> Self {
    render_widgets(&mut node);
    select_image_sources(&mut node, parent_context.sizing.viewport);

    if !parent_context.stylesheet().may_query_containers()
      && !node.may_query_containers(parent_context.cache().tailwind())
    {
      return Self::build_in_containers(parent_context, node, root, None);
    }

    let mut tree = Self::build_in_containers(parent_context, node.clone(), root, None);

    if !parent_context.stylesheet().has_container_queries()
      && !node.has_tw_container_queries(parent_context.cache().tailwind())
      && !(tree.holds_query_container() && tree.reads_query_container())
    {
      return tree;
    }

    // `@container` rules and container units read the sizes a layout gives their containers, as
    // Blink lays a container out before it styles the boxes in it. Size containment keeps a
    // container's size from its contents, so it follows only from the queries of the containers
    // around it: each build settles one more level of them, and the sizes settle within a build
    // more than the most containers a build found.
    let mut containers: Option<QueryContainers> = None;
    let mut pass = 0;
    let mut budget = 0;

    loop {
      if pass > 0 {
        tree = Self::build_in_containers(parent_context, node.clone(), root, containers.as_ref());
      }
      let sizes = tree.query_containers();

      budget = budget.max(sizes.len());
      // A build past one per container settled nothing more; its tree stands.
      if containers.as_ref() == Some(&sizes) || pass > budget {
        return tree;
      }
      containers = Some(sizes);
      pass += 1;
    }
  }

  fn build_in_containers(
    parent_context: &RenderContext,
    node: Node,
    root: MatchRoot,
    containers: Option<&QueryContainers>,
  ) -> Self {
    // The initial containing block's children are the root elements, which CSS Display 3 blockifies.
    let blockifies_children = root == MatchRoot::InitialContainingBlock;
    let matched_styles = match_stylesheets_in_containers(
      (&node, root),
      &[parent_context.stylesheet()],
      parent_context.sizing.viewport,
      parent_context.cache().tailwind(),
      containers,
      parent_context.style.inherited_language(),
      parent_context.warnings(),
    );
    let mut list_item_counts = ListItemCounts::default();

    // An `ol` with `reversed` and no `start` numbers its items down from their count, which a first
    // build finds before the second numbers them.
    if counts_list_items(&node) {
      Self::from_node_iterative(
        parent_context,
        node.clone(),
        &matched_styles,
        containers,
        blockifies_children,
        &mut list_item_counts,
      );
    }

    let mut tree = Self::from_node_iterative(
      parent_context,
      node,
      &matched_styles,
      containers,
      blockifies_children,
      &mut list_item_counts,
    );

    tree.make_root_element();
    if blockifies_children {
      for child in tree.children.iter_mut().flatten() {
        child.make_root_element();
      }
      if let Some(root) = tree.children.iter_mut().flatten().next() {
        root.propagate_background_to_canvas();
      }
    } else {
      tree.propagate_background_to_canvas();
    }
    tree
  }

  /// Moves the background of an `<html>` root element, or of its first `<body>` when it has none, to
  /// the canvas, as Blink's `StyleResolver::PropagateStyleToViewport` does. A tree rooted in a
  /// `<body>` moves that one's, and any other tree has no canvas background.
  /// <https://drafts.csswg.org/css-backgrounds/#special-backgrounds>
  fn propagate_background_to_canvas(&mut self) {
    let source = if self.is_element(HtmlTag::Body)
      || (self.is_element(HtmlTag::Html) && self.context.has_background())
    {
      self.take_background()
    } else if self.is_element(HtmlTag::Html) && !self.context.style.has_containment() {
      self
        .first_body()
        .filter(|body| !body.context.style.has_containment())
        .and_then(Self::take_background)
    } else {
      None
    };

    self.canvas_background = source.map(Box::new);
  }

  fn is_element(&self, tag: HtmlTag) -> bool {
    self.node.as_ref().is_some_and(|node| node.is_element(tag))
  }

  /// The first `<body>` among its children, looking through the anonymous boxes around them.
  fn first_body(&mut self) -> Option<&mut RenderNode> {
    self.children.iter_mut().flatten().find_map(|child| {
      if child.is_element(HtmlTag::Body) {
        Some(child)
      } else if child.origin == NodeOrigin::Anonymous {
        child.first_body()
      } else {
        None
      }
    })
  }

  /// Leaves the box without a background and returns a box that has it, clipped to its border box
  /// whatever its `background-clip`.
  fn take_background(&mut self) -> Option<RenderNode> {
    if !self.context.has_background() {
      return None;
    }

    let mut context = self.context.clone();

    context.style_mut().background_data_mut().background_clip = BackgroundClip::BorderBox;
    self.context.style_mut().background_data = ComputedStyle::default().background_data;
    Some(Self::new(
      context,
      NodeOrigin::Anonymous,
      self.node.clone(),
      None,
    ))
  }

  /// Whether a box in it is a query container.
  fn holds_query_container(&self) -> bool {
    self.context.style.misc_data.container_type != ContainerType::Normal
      || self
        .children
        .iter()
        .flatten()
        .any(RenderNode::holds_query_container)
  }

  /// Whether a length of a box in it resolved against a query container while the tree built.
  /// Approximate: a `list-style-image` gradient resolves its container units only when painted, so
  /// a tree that reads a container there alone builds once, and the gradient reads the viewport.
  fn reads_query_container(&self) -> bool {
    self.context.sizing.container_read.get()
      || self
        .children
        .iter()
        .flatten()
        .any(RenderNode::reads_query_container)
  }

  /// The query containers among its boxes, sized by laying it out in its viewport, which a renderer
  /// lays the tree out in too. Approximate: a PDF finds them in its first page area, so a later
  /// page kind of another content width reads the first one's container sizes, where Blink sizes
  /// each fragment's containers in its own page.
  fn query_containers(&self) -> QueryContainers {
    let mut tree = LayoutTree::from_render_node(self);
    let available_space = tree.initial_containing_block(self.context.sizing.viewport.into());

    tree.compute_layout(available_space);

    let found: Vec<(NodeId, usize, ContainerType, ContainerName, QueryFont)> = tree
      .render_nodes
      .iter()
      .enumerate()
      .filter_map(|(index, render_node)| {
        let NodeOrigin::Authored { source_order } = render_node.origin else {
          return None;
        };
        let style = &render_node.context.style.misc_data;
        let node = NodeId::new(index);

        // Blink's `ContainerQueryEvaluator::UpdateContainerSize` keeps the axes it contains.
        (style.container_type != ContainerType::Normal || !style.container_name.0.is_empty()).then(
          || {
            (
              node,
              source_order,
              tree.layout_style(node).contained_container_type(),
              style.container_name.clone(),
              QueryFont::of(&render_node.context.sizing),
            )
          },
        )
      })
      .collect();
    let results = tree.into_results();

    found
      .into_iter()
      .filter_map(|(node, source_order, container_type, name, font)| {
        let size = results.layout(node).ok()?.content_box_size();

        Some((
          source_order,
          QueryContainer {
            container_type,
            name,
            size,
            font,
          },
        ))
      })
      .collect()
  }

  /// The root blockified and establishing a formatting context, per
  /// [CSS Display §2.7](https://drafts.csswg.org/css-display/#transformations).
  fn make_root_element(&mut self) {
    if self.is_inline_level() {
      self.context.blockify();
    }
    self.is_root_element = true;
  }

  fn from_node_iterative(
    parent_context: &RenderContext,
    root: Node,
    matched_declarations: &[NodeMatchedDeclarations<'_>],
    containers: Option<&QueryContainers>,
    root_blockifies_children: bool,
    list_item_counts: &mut ListItemCounts,
  ) -> Self {
    let mut walk = TreeWalk {
      matched_declarations,
      containers,
      source_cursor: 0,
      counters: CountersAttachmentContext::default(),
      list_item_counts,
    };
    let mut stack = vec![PendingRenderNode::build(
      parent_context,
      root,
      &mut walk,
      &mut ListItemOrdinals::default(),
      false,
      true,
    )];

    if let Some(root) = stack.first_mut() {
      root.make_root_element();
    }

    loop {
      let at_root = stack.len() == 1;
      let Some(current) = stack.last_mut() else {
        return RenderNode::empty(parent_context);
      };

      if let Some(child) = current.pending_children.next() {
        let index = current.next_child;

        current.next_child += 1;

        // HTML renders a closed `<details>` as its summary alone: what its shadow tree slots
        // elsewhere gets no box, whatever its style, though its source order is still passed.
        if current.shown_child.is_some_and(|shown| shown != index) {
          walk.source_cursor += child.subtree_len();
          continue;
        }

        let display = current.context.style.base_data.display;
        let mut child_pending = PendingRenderNode::build(
          current
            .container_context
            .as_ref()
            .unwrap_or(&current.context),
          child,
          &mut walk,
          &mut current.list_ordinals,
          current.inside_list,
          (root_blockifies_children && at_root)
            || if display == Display::Contents {
              current.blockifies
            } else {
              display.should_blockify_children()
            },
        );

        if root_blockifies_children && at_root {
          child_pending.make_root_element();
        }

        if is_drop_down_select(&current.node) {
          adjust_menu_list_inner(&mut child_pending.context, &current.context);
        }

        // Blink's `Element::LayoutObjectIsNeeded`: a `display: none` element gets no box, so its
        // descendants are never styled or counted, though their source order is still passed.
        if child_pending.context.style.base_data.display == Display::None {
          walk.source_cursor += child_pending
            .pending_children
            .as_slice()
            .iter()
            .map(Node::subtree_len)
            .sum::<usize>();
          continue;
        }

        stack.push(child_pending);
        continue;
      }

      let Some(finished) = stack.pop() else {
        return RenderNode::empty(parent_context);
      };

      if finished.owns_list_ordinals {
        finished
          .list_ordinals
          .record_count(finished.source_order, walk.list_item_counts);
      } else if let Some(parent) = stack.last_mut() {
        parent.list_ordinals = finished.list_ordinals;
      }

      let mut roots = Vec::new();
      let boxes = stack
        .last_mut()
        .map_or(&mut roots, |parent| &mut parent.rendered_children);

      finished.finish(&mut walk.counters, boxes);
      if stack.is_empty() {
        return roots
          .into_iter()
          .next()
          .unwrap_or_else(|| RenderNode::empty(parent_context));
      }
    }
  }

  fn empty(parent_context: &RenderContext) -> Self {
    Self::new(
      parent_context.clone(),
      NodeOrigin::Anonymous,
      Some(Node::container([])),
      None,
    )
  }

  /// Blockifies, trims, and wraps `children` as their parent's display requires.
  pub(super) fn normalize_children(
    context: &mut RenderContext,
    mut children: Box<[RenderNode]>,
    blockifies: bool,
  ) -> Box<[RenderNode]> {
    let makes_items = context.style.base_data.display.should_blockify_children();

    // CSS Flexbox L1 §4 and Grid L1 §6: each contiguous sequence of child text runs is one
    // anonymous item. Only `display: contents` leaves runs beside each other.
    if makes_items {
      children = wrap_runs(
        children,
        |child| child.is_text_run || child.is_br(),
        |run| {
          if matches!(&run[..], [text] if !text.is_br()) {
            run
          } else if run
            .iter()
            .all(RenderNode::is_collapsible_whitespace_only_text_node)
          {
            Vec::new()
          } else {
            vec![RenderNode::anonymous_block_container(context, run)]
          }
        },
      );
    }

    for child in &mut children {
      child.is_flex_or_grid_item = makes_items;
    }
    if RenderNode::holds_table_parts(context) {
      return RenderNode::fix_up_table_children(context, Vec::from(children))
        .unwrap_or_default()
        .into_boxed_slice();
    }

    if makes_items {
      // CSS Flexbox L1 §4 / Grid L1 §6: collapsible whitespace-only text
      // between items is not rendered; every remaining child blockifies.
      let mut children = Vec::from(children);
      children.retain(|child| !child.is_collapsible_whitespace_only_text_node());
      for child in &mut children {
        child.context.blockify();
      }

      return children.into_boxed_slice();
    }

    let children = RenderNode::wrap_orphan_table_parts(context, children);
    // Blink's `Text::TextLayoutObjectIsNeeded` (#711, #992).
    let children = drop_collapsible_boundary_whitespace(
      Vec::from(children),
      context.style.base_data.display.is_inline(),
    )
    .into_boxed_slice();

    // Out-of-flow boxes and floats stay out of anonymous blocks, as Blink's
    // `LayoutBlockFlow::AddChild` keeps them (#738).
    let has_inline = children
      .iter()
      .any(RenderNode::participates_in_inflow_inline_formatting_context);
    let has_block = children
      .iter()
      .any(|child| !child.participates_in_inline_formatting_context());
    let has_out_of_flow = has_inline
      && children
        .iter()
        .any(|child| child.is_out_of_flow() || child.holds_inline_out_of_flow());
    let parent_is_inline = context.style.base_data.display.is_inline();

    if parent_is_inline && has_block {
      if !blockifies {
        return wrap_runs(
          children,
          |child| !child.participates_in_inline_formatting_context(),
          |run| vec![RenderNode::block_in_inline(context, run)],
        );
      }

      context.blockify();
    }

    // A block parent wraps inline content holding out-of-flow boxes, so they lay out against a block.
    if !(has_inline && (has_block || (!parent_is_inline && has_out_of_flow))) {
      return children;
    }

    // Blink's `MakeChildrenNonInline`: an out-of-flow box or float stays in the run of inline
    // content around it, and a run of them alone stays among the block children.
    wrap_runs(
      children,
      RenderNode::participates_in_inline_formatting_context,
      |run| {
        if run
          .iter()
          .any(RenderNode::participates_in_inflow_inline_formatting_context)
        {
          vec![RenderNode::anonymous_block_container(context, run)]
        } else {
          run
        }
      },
    )
  }

  /// The padding, its percentages of `containing_block_width`.
  pub(crate) fn padding_px(&self, containing_block_width: f32) -> Rect<f32> {
    self
      .padding()
      // Blink's `MinimumValueForLength`.
      .map(|length| {
        length
          .to_px(&self.context.sizing, containing_block_width)
          .max(0.0)
      })
  }

  /// The child-index path to `node` in this tree, `self` included.
  pub fn path_to(&self, node: &RenderNode) -> Option<Vec<usize>> {
    self.path_where(|candidate| candidate.context.box_id() == node.context.box_id())
  }

  /// The child-index path to the first node in preorder, `self` included, that `matches` accepts.
  pub fn path_where(&self, matches: impl Fn(&RenderNode) -> bool) -> Option<Vec<usize>> {
    let mut path = Vec::new();
    // Each open node with the index of the next child to visit, so a deep tree never recurses.
    let mut open = vec![(self, 0)];

    if matches(self) {
      return Some(path);
    }

    while let Some((node, next)) = open.last_mut() {
      let Some(child) = node
        .children
        .as_deref()
        .and_then(|children| children.get(*next))
      else {
        open.pop();
        path.pop();
        continue;
      };

      path.push(*next);
      *next += 1;

      if matches(child) {
        return Some(path);
      }
      open.push((child, 0));
    }

    None
  }

  /// Used border widths in pixels.
  pub(crate) fn border_px(&self) -> Rect<f32> {
    let style = &self.context.style;

    Rect {
      top: style.box_data.border_top_width.clone(),
      right: style.box_data.border_right_width.clone(),
      bottom: style.box_data.border_bottom_width.clone(),
      left: style.box_data.border_left_width.clone(),
    }
    .map(|width| width.to_used_px(&self.context.sizing))
  }

  /// The margins, their percentages of `containing_block_width`.
  pub(super) fn margin_px(&self, containing_block_width: f32) -> Rect<f32> {
    self
      .margin()
      .map(|length| length.to_px(&self.context.sizing, containing_block_width))
  }

  /// The sides Blink's `MayHavePadding` finds a padding on.
  pub(super) fn may_have_padding(&self) -> Rect<bool> {
    self
      .padding()
      .map(|length| length.may_be_nonzero(&self.context.sizing))
  }

  /// The sides Blink's `MayHaveMargin` finds a margin on.
  pub(super) fn may_have_margin(&self) -> Rect<bool> {
    self
      .margin()
      .map(|length| length.may_be_nonzero(&self.context.sizing))
  }

  /// The specified padding.
  fn padding(&self) -> Rect<Length> {
    let style = &self.context.style;

    Rect {
      top: style.box_data.padding_top.clone(),
      right: style.box_data.padding_right.clone(),
      bottom: style.box_data.padding_bottom.clone(),
      left: style.box_data.padding_left.clone(),
    }
  }

  /// The specified margins.
  fn margin(&self) -> Rect<Length> {
    let style = &self.context.style;

    Rect {
      top: style.box_data.margin_top.clone(),
      right: style.box_data.margin_right.clone(),
      bottom: style.box_data.margin_bottom.clone(),
      left: style.box_data.margin_left.clone(),
    }
  }

  /// Whether it measures as its inline content, as CSS 2.2 §9.2.1.1's anonymous block would.
  pub(crate) fn measures_as_inline_content(&self) -> bool {
    self.node.as_ref().is_some_and(|node| {
      matches!(node.kind, NodeKind::Text(_))
        || self.context.style.base_data.display == Display::Inline
    })
  }
}

/// `children` with each run of the ones `in_run` picks replaced by what `wrap` makes of it.
fn wrap_runs(
  children: Box<[RenderNode]>,
  in_run: impl Fn(&RenderNode) -> bool,
  wrap: impl Fn(Vec<RenderNode>) -> Vec<RenderNode>,
) -> Box<[RenderNode]> {
  let mut wrapped = Vec::new();
  let mut run = Vec::new();

  for child in children {
    if in_run(&child) {
      run.push(child);

      continue;
    }

    if !run.is_empty() {
      wrapped.extend(wrap(take(&mut run)));
    }

    wrapped.push(child);
  }

  if !run.is_empty() {
    wrapped.extend(wrap(run));
  }

  wrapped.into_boxed_slice()
}

// Mirrors Blink's Text::TextLayoutObjectIsNeeded, minus the ends-with-space
// refinement (inline collapsing already merges adjacent spaces).
fn drop_collapsible_boundary_whitespace(
  input: Vec<RenderNode>,
  parent_is_inline: bool,
) -> Vec<RenderNode> {
  let mut out = Vec::with_capacity(input.len());
  let mut after_in_flow_inline = parent_is_inline;

  for child in input {
    if child.is_collapsible_whitespace_only_text_node() && !after_in_flow_inline {
      continue;
    }

    if !child.is_out_of_flow() && child.context.style.base_data.float == Float::None {
      after_in_flow_inline = child.participates_in_inflow_inline_formatting_context();
    }

    out.push(child);
  }

  out
}

/// What building a render tree carries from node to node in document order: each node's matched
/// declarations by source order, the query containers by source order, the next source order, the
/// counters in scope, and the item count of each list that numbers its items from it.
struct TreeWalk<'a, 'm> {
  matched_declarations: &'a [NodeMatchedDeclarations<'m>],
  containers: Option<&'a QueryContainers>,
  source_cursor: usize,
  counters: CountersAttachmentContext,
  list_item_counts: &'a mut ListItemCounts,
}

/// A `::before` or `::after` styled, its content still to be generated.
struct PendingPseudo {
  context: RenderContext,
  items: Box<[ContentItem]>,
}

impl PendingPseudo {
  /// The pseudo-element `pseudo_matched` styles under `parent_context`, when it generates a box.
  fn resolve(
    parent_context: &RenderContext,
    pseudo_matched: &MatchedDeclarationsView<'_>,
  ) -> Option<Self> {
    let (mut style, sizing, current_color) = parent_context.resolve_pseudo_style(pseudo_matched);

    if matches!(style.base_data.display, Display::None) {
      return None;
    }

    let items = match take(&mut style.misc1_data_mut().content) {
      ContentValue::Items(items) => items,
      _ => return None,
    };

    Some(Self {
      context: RenderContext::from_parent(parent_context, style, sizing, current_color),
      items,
    })
  }
}

/// A node whose context is resolved while its children are still being built.
struct PendingRenderNode {
  context: RenderContext,
  /// The context its children resolve under when it is a query container, whose container units
  /// read it.
  container_context: Option<RenderContext>,
  node: Node,
  source_order: usize,
  children_is_some: bool,
  pending_children: IntoIter<Node>,
  /// The index of the next of its children to build.
  next_child: usize,
  /// The one child a closed `<details>` shows, its summary.
  shown_child: Option<usize>,

  rendered_children: Vec<RenderNode>,
  /// The `::after`, whose content reads the counters its siblings leave.
  pseudo_after: Option<PendingPseudo>,
  /// The `list-item` counter the node entered with, `None` when it gets no box.
  entered_counters: Option<ListItemCounter>,
  /// The ordinals of the items it encloses, its own when it owns them, else its enclosing list's.
  list_ordinals: ListItemOrdinals,
  marker_ordinal: Option<i32>,
  inside_list: bool,
  owns_list_ordinals: bool,
  /// Whether its parent blockifies it, as a flex or grid item or the tree's root.
  blockifies: bool,
  is_text_run: bool,
}

impl PendingRenderNode {
  /// Blink's `AdjustStyleForDisplay` for the document element, whose `display: contents` computes
  /// to `block`.
  fn make_root_element(&mut self) {
    if self.context.style.base_data.display == Display::Contents {
      self.context.blockify();
    }
  }

  fn build(
    parent_context: &RenderContext,
    mut node: Node,
    walk: &mut TreeWalk<'_, '_>,
    enclosing_ordinals: &mut ListItemOrdinals,
    inside_list: bool,
    blockifies: bool,
  ) -> Self {
    let source_order = walk.source_cursor;
    let is_text_run = node.is_text_run();

    walk.source_cursor += 1;
    let is_rule = node.is_rule();
    let (style, sizing, current_color) =
      parent_context.resolve_child_style(&mut node, source_order, walk.matched_declarations);
    // A textarea's value is its text content, which its children stop carrying once taken.
    if node.is_element(HtmlTag::Textarea) && matches!(node.kind, NodeKind::Container { .. }) {
      walk.source_cursor += node.subtree_len() - 1;
      node.kind = NodeKind::Text(TextData {
        text: text_content(&node),
      });
    }

    let children = node.take_children();
    let children_is_some = children.is_some();
    let children = children.map_or_else(Vec::new, <[Node]>::into_vec);
    let shown_child = shown_child(&node, &children);
    let mut context = RenderContext::from_parent(parent_context, style, sizing, current_color);

    context.is_rule = is_rule;
    if let Some(mut control) = node.metadata.control {
      if let ControlPart::Radio { checked } = &mut control.part {
        *checked &= !walk
          .matched_declarations
          .get(source_order)
          .is_some_and(|matched| matched.unchecked_radio);
      }
      context.control = Some(control);
      adjust_control(&mut context, control);
    }
    if node.is_element(HtmlTag::Table) {
      context.table_cell_style = node.table_cell_style();
    }
    context.image_density = node.image_density();
    if context.style.base_data.display == Display::Contents && !node.unboxes() {
      context.style_mut().base_data_mut().display = Display::None;
    }

    let container_context = walk
      .containers
      .and_then(|containers| containers.get(&source_order))
      .map(|container| {
        let mut container_context = context.clone();

        container_context.sizing.container_size =
          container.size_within(context.sizing.container_size);
        container_context
      });
    let display = context.style.base_data.display;
    let marker_ordinal =
      (display == Display::ListItem).then(|| enclosing_ordinals.next_value(&node, &context.style));
    // Items count within their enclosing list owner, or within their parent when no list owner
    // encloses them.
    let owns_list_ordinals = !inside_list || is_list_owner(&node, &context.style);
    let list_ordinals = if owns_list_ordinals {
      ListItemOrdinals::new(&node, source_order, walk.list_item_counts)
    } else {
      *enclosing_ordinals
    };
    // Blink's `Element::LayoutObjectIsNeeded`: a `display: none` element gets no box, so neither
    // it nor a pseudo-element of it is counted.
    let entered_counters = (display != Display::None)
      .then(|| ListItemCounter::of(&node, display, &list_ordinals, enclosing_ordinals));

    if let Some(list_item) = entered_counters {
      walk.counters.enter_object(&context.style, list_item);
    }

    let element_matched = entered_counters
      .is_some()
      .then(|| walk.matched_declarations.get(source_order))
      .flatten();
    let pseudo_parent = container_context.as_ref().unwrap_or(&context);
    let pseudo_before = element_matched
      .and_then(|m| m.before())
      .and_then(|m| PendingPseudo::resolve(pseudo_parent, m))
      .map(|pseudo| RenderNode::from_pseudo(pseudo, &node, &mut walk.counters));
    let pseudo_after = element_matched
      .and_then(|m| m.after())
      .and_then(|m| PendingPseudo::resolve(pseudo_parent, m));
    let pseudo_before_present = pseudo_before.is_some();

    let has_generated_children =
      marker_ordinal.is_some() || pseudo_before.is_some() || pseudo_after.is_some();
    let mut rendered_children = pseudo_before.map_or_else(Vec::new, Vec::from);

    rendered_children.reserve_exact(children.len() + usize::from(pseudo_after.is_some()));

    // As Blink's `CanHaveWhitespaceChildren` does, a flex or grid container drops white-space-only
    // text that no text precedes, whatever its `white-space`. The element's own text comes first.
    let drops_own_text =
      context.style.base_data.display.should_blockify_children() && node.is_whitespace_only_text();

    // Folded text returns as a child beside generated content, so `::before` comes first.
    if (pseudo_before_present || pseudo_after.is_some())
      && !drops_own_text
      && TextControl::of(&node).is_none()
      && let Some(text) = node.take_text()
    {
      rendered_children.push(RenderNode::generated_sibling_text(&context, text));
    }

    Self {
      source_order,
      children_is_some: children_is_some || has_generated_children,
      list_ordinals,
      inside_list: inside_list || is_list_owner(&node, &context.style),
      owns_list_ordinals,
      blockifies,
      is_text_run,
      context,
      container_context,
      node,
      rendered_children,
      pending_children: children.into_iter(),
      next_child: 0,
      shown_child,

      pseudo_after,
      entered_counters,
      marker_ordinal,
    }
  }

  /// Appends this box to its parent, or its children for `display: contents`.
  fn finish(mut self, counters: &mut CountersAttachmentContext, boxes: &mut Vec<RenderNode>) {
    let control = TextControl::of(&self.node);

    if control.is_none()
      && let Some(after) = self.pseudo_after.take()
    {
      self
        .rendered_children
        .extend(RenderNode::from_pseudo(after, &self.node, counters));
    }

    if let Some(list_item) = self.entered_counters {
      counters.leave_object(&self.context.style, list_item);
    }

    if self.context.style.base_data.display == Display::Contents {
      boxes.extend(self.finish_contents());
      return;
    }

    if let Some(control) = control {
      boxes.push(self.finish_text_control(control));
      return;
    }

    // Text a table part holds itself goes into an anonymous child, as a run of text would. White
    // space alone stays, for a flex or grid parent to drop.
    if RenderNode::holds_table_parts(&self.context)
      && !self.node.is_whitespace_only_text()
      && let Some(text) = self.node.take_text()
    {
      self
        .rendered_children
        .insert(0, RenderNode::generated_sibling_text(&self.context, text));
      self.children_is_some = true;
    }

    let mut context = self.context;
    let children = if self.children_is_some {
      Some(RenderNode::normalize_children(
        &mut context,
        self.rendered_children.into_boxed_slice(),
        self.blockifies,
      ))
    } else {
      Self::anonymous_text_child(&context, &self.node).map(|child| Box::from([child]))
    };
    let mut render_node = RenderNode::new(
      context,
      NodeOrigin::Authored {
        source_order: self.source_order,
      },
      Some(self.node),
      children,
    );

    render_node.is_text_run = self.is_text_run;

    if let Some(ordinal) = self.marker_ordinal
      && let Some(marker) = list_marker(
        self
          .container_context
          .as_ref()
          .unwrap_or(&render_node.context),
        ordinal,
      )
    {
      render_node.attach_marker(marker);
    }

    boxes.push(render_node);
  }

  /// Closes a `display: contents` element, whose own text becomes an anonymous inline of its
  /// parent. Generated content took that text already.
  fn finish_contents(mut self) -> Vec<RenderNode> {
    if let Some(text) = self.node.take_text() {
      self
        .rendered_children
        .insert(0, RenderNode::generated_sibling_text(&self.context, text));
    }

    self.rendered_children
  }

  /// Closes a text control, which Blink lays out as a block container whatever its `display`, and
  /// whose inner editor stands in for its generated content.
  fn finish_text_control(mut self, mut control: TextControl) -> RenderNode {
    control.adjust_host_style(self.context.style_mut());

    let display = self.context.style.base_data.display;

    if display != Display::None {
      self.context.style_mut().base_data_mut().display = if display.is_inline_level() {
        Display::InlineBlock
      } else {
        Display::Block
      };
    }

    let editor = control.inner_editor(&self.context, &self.node);
    let mut render_node = RenderNode::new(
      self.context,
      NodeOrigin::Authored {
        source_order: self.source_order,
      },
      Some(self.node),
      Some(Box::from([editor])),
    );

    render_node.text_control = Some(TextControlBox::Host(control));
    render_node
  }

  /// The text a childless flex or grid item carries, wrapped as its own child.
  fn anonymous_text_child(context: &RenderContext, node: &Node) -> Option<RenderNode> {
    if !context.style.base_data.display.should_blockify_children() {
      return None;
    }

    let text = node.inline_content().and_then(|content| match content {
      InlineContentKind::Text(text) => Some(text.into_owned()),
      InlineContentKind::Box => None,
    })?;

    Some(RenderNode::anonymous_text_item(context, text))
  }
}

impl RenderContext {
  /// The fallback list of `style`'s font at `font_size`, shared across the render.
  pub(crate) fn fallback_list(
    &self,
    style: &ComputedStyle,
    font_size: f32,
  ) -> Rc<FontFallbackList> {
    let sizing = SizingContext {
      font_size,
      ..self.sizing.clone()
    };

    self.font_fallback_list(&FontFallbackKey {
      family: self.expand_font_family(&style.inherited_data.font_family),
      selection: style.font_selection_description(&sizing),
      computed_size: font_size,
      specified_size: font_size,
    })
  }

  /// Blink's `ComputedStyle::GetFontHeight` source: the metrics of `style`'s primary font at
  /// `font_size`.
  pub(crate) fn primary_font_metrics(
    &self,
    style: &ComputedStyle,
    font_size: f32,
  ) -> Option<PrimaryFontMetrics> {
    self
      .fallback_list(style, font_size)
      .primary_simple_font_data()?
      .font_metrics()
  }

  /// A child's cascaded style and its element-owned important declarations.
  fn cascade(
    &self,
    node_layers: NodeStyleLayers,
    matched_declarations: &MatchedDeclarationsView<'_>,
  ) -> (NodeStyle, CascadeSources) {
    let mut style = NodeStyle::default();
    let mut sources = CascadeSources::new();
    let mut source = |style: &NodeStyle, origin: CascadeOrigin, layer: usize, rule: usize| {
      sources.resize(
        style.declarations.declarations.len(),
        CascadeSource {
          origin,
          layer,
          rule,
        },
      );
    };
    // A matched rule keeps one identity across its normal and important blocks, after the
    // identities of the blocks that are no stylesheet's rule.
    const STYLE_ATTRIBUTE: usize = 4;

    let direction = node_layers.direction;

    // html.css's bidi rules, around the preset so `bdo`'s override wins.
    // <https://html.spec.whatwg.org/multipage/rendering.html#bidi-rendering>
    if direction.isolate {
      style.push(StyleDeclaration::unicode_bidi(UnicodeBidi::Isolate), false);
      source(&style, CascadeOrigin::UserAgent, 0, 0);
    }

    if let Some(preset) = node_layers.preset {
      match Arc::try_unwrap(preset) {
        Ok(preset) if !direction.isolate => style = preset,
        Ok(preset) => style.append_block(preset.declarations),
        Err(preset) => style.declarations.append_shared(&preset.declarations),
      }
      for declaration in &mut style.declarations.declarations {
        if let StyleDeclaration::FontFamily(family) = declaration {
          family.mark_preset();
        }
      }
      source(&style, CascadeOrigin::UserAgent, 0, 1);
    }

    if direction.plaintext {
      style.push(
        StyleDeclaration::unicode_bidi(UnicodeBidi::Plaintext),
        false,
      );
      source(&style, CascadeOrigin::UserAgent, 0, 2);
    }

    // Blink's `StyleResolver::MatchPresentationalHints`, `dir` among them.
    if let Some(unicode_bidi) = direction.auto_unicode_bidi {
      style.push(StyleDeclaration::unicode_bidi(unicode_bidi), false);
    }

    if let Some(presentation) = node_layers.presentation {
      style.append_block(presentation.declarations);
    }

    if let Some(dir) = direction.direction {
      style.push(StyleDeclaration::direction(dir), false);
    }

    source(&style, CascadeOrigin::PresentationalHint, 0, 3);

    for declarations in matched_declarations.normal() {
      style.merge_matched_block(declarations);
      source(
        &style,
        CascadeOrigin::Author,
        declarations.layer,
        STYLE_ATTRIBUTE + 1 + declarations.position,
      );
    }

    // An element's own declarations outrank selector-based ones at the same
    // importance.
    let (inline_normal, inline_important) = node_layers
      .inline
      .map(|inline| StyleDeclarationBlock::from(*inline).split_importance())
      .unzip();

    if let Some(inline_normal) = inline_normal {
      style.append_block(inline_normal);
      source(&style, CascadeOrigin::Author, usize::MAX, STYLE_ATTRIBUTE);
    }

    for declarations in matched_declarations.important() {
      style.merge_matched_block(declarations);
      source(
        &style,
        CascadeOrigin::AuthorImportant,
        declarations.layer,
        STYLE_ATTRIBUTE + 1 + declarations.position,
      );
    }

    if let Some(inline_important) = inline_important {
      style.append_block(inline_important);
      source(
        &style,
        CascadeOrigin::AuthorImportant,
        usize::MAX,
        STYLE_ATTRIBUTE,
      );
    }

    (style, sources)
  }

  /// This style as a child inherits it, with the stylesheet's registered custom properties.
  fn inherited_style(&self) -> Cow<'_, ComputedStyle> {
    if self.stylesheet().property_rules().is_empty() {
      return Cow::Borrowed(&self.style);
    }

    // Registrations come only from this render's stylesheet, so a style that carries any carries
    // them all, and its descendants take them through `inherited`.
    let mut style = if self.style.custom_properties.has_registrations() {
      Cow::Borrowed(self.style.as_ref())
    } else {
      self.registered_inherited_style()
    };

    if let Some(custom_properties) = style.custom_properties.with_computed_values(&self.sizing) {
      style.to_mut().custom_properties = custom_properties;
    }
    style
  }

  /// [`Self::inherited_style`] for a style the stylesheet's `@property` rules have not reached yet,
  /// out of line so the common path stays small.
  #[inline(never)]
  fn registered_inherited_style(&self) -> Cow<'_, ComputedStyle> {
    let registrations = self.stylesheet().active_registrations(self.sizing.viewport);

    registered_custom_property_parent_style(&self.style, &registrations)
  }

  /// The context of a box of the page context that `declarations` style under this one, as
  /// Blink's `StyleForPage` and `StyleForPageMargins` cascade them.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn for_page_box(&self, declarations: StyleDeclarationBlock) -> Self {
    let layers = NodeStyleLayers {
      inline: Some(Box::new(NodeStyle::from(declarations))),
      ..NodeStyleLayers::default()
    };
    let (style, sizing, current_color) =
      self.resolve_uncached_child_style(layers, &MatchedDeclarationsView::default(), false);

    Self::from_parent(self, style, sizing, current_color)
  }

  /// Resolves a generated box's style and sizing from its matched declarations.
  pub(super) fn resolve_pseudo_style(
    &self,
    pseudo_matched: &MatchedDeclarationsView<'_>,
  ) -> (ComputedStyle, SizingContext, AbsoluteColor) {
    self.resolve_uncached_child_style(NodeStyleLayers::default(), pseudo_matched, false)
  }

  /// Resolves a child's style and sizing from its matched declarations, sharing the style a box
  /// with the same preset resolved to from the same declarations under an equal parent.
  pub(crate) fn resolve_child_style(
    &self,
    node: &mut Node,
    source_order: usize,
    matched_declarations: &[NodeMatchedDeclarations<'_>],
  ) -> (Rc<ComputedStyle>, SizingContext, AbsoluteColor) {
    let default_matched = MatchedDeclarationsView::default();
    let matched = matched_declarations
      .get(source_order)
      .map(NodeMatchedDeclarations::element)
      .unwrap_or(&default_matched);
    // `rem` resolves against the viewport in a tree built in code, and the `<html>` element in a
    // parsed document.
    let is_document_root = source_order == 0 && node.is_element(HtmlTag::Html);
    let mut layers = node.take_style_layers();

    if let Some(cell_style) = &self.table_cell_style
      && node
        .html_tag()
        .is_some_and(|tag| TABLE_CELL_TAGS.contains(&tag))
    {
      layers
        .presentation
        .get_or_insert_default()
        .append_block(cell_style.declarations.clone());
    }

    // A context noting reads of the parent's colour resolves every style itself, so that a shared
    // style cannot skip the note.
    let key =
      (layers.is_preset_only() && !is_document_root && self.sizing.current_color_read.is_none())
        .then(|| {
          MatchedStyleKey::new(
            matched,
            layers.direction.isolate,
            &self.sizing,
            self.current_color,
          )
        });
    let cache = self.matched_styles();

    if let Some(key) = &key
      && let Some(resolved) = cache.get(key, &self.style, &self.sizing, layers.preset.as_deref())
    {
      return resolved;
    }

    let preset = key.as_ref().and(layers.preset.clone());
    let (style, sizing, current_color) =
      self.resolve_uncached_child_style(layers, matched, is_document_root);
    let style = Rc::new(style);

    // A style an animation or a query container decided holds for this box alone.
    if let Some(key) = key
      && style.misc1_data.animation_name.is_empty()
      && !sizing.container_read.get()
    {
      let inherits_explicitly = matched.inherits_explicitly()
        || preset
          .as_ref()
          .is_some_and(|preset| preset.declarations.inherits_explicitly());

      cache.insert(
        key,
        Rc::clone(&self.style),
        self.sizing.clone(),
        preset,
        inherits_explicitly,
        (Rc::clone(&style), sizing.clone(), current_color),
      );
    }

    (style, sizing, current_color)
  }

  /// Resolves a child's style and sizing from its style layers and matched declarations.
  fn resolve_uncached_child_style(
    &self,
    layers: NodeStyleLayers,
    matched: &MatchedDeclarationsView<'_>,
    is_document_root: bool,
  ) -> (ComputedStyle, SizingContext, AbsoluteColor) {
    let lang = layers.lang.clone();
    // What reads the container through the parent's sizing while the child resolves is the
    // child's read.
    let parent_read = self.sizing.container_read.take();

    let (declarations, sources) = self.cascade(layers, matched);
    let inherited_parent = self.inherited_style();
    let animating = declarations.may_animate().then(|| declarations.clone());
    let mut base = declarations.inherit_element(
      &inherited_parent,
      lang.as_ref(),
      is_document_root,
      &sources,
      None,
    );
    let animations = animating.and_then(|declarations| {
      let base_sizing = self.child_sizing(&base, &self.sizing, is_document_root);
      // Blink computes an animation's times against the element's base style, and the animated
      // style keeps them, whatever font size it animates to.
      let times = base.misc1_data_mut();

      times.animation_duration.make_computed(&base_sizing);
      times.animation_delay.make_computed(&base_sizing);
      ElementAnimations::new(&base, self.stylesheet(), self.time_ms(), &base_sizing)
        .map(|animations| (declarations, animations))
    });
    let mut style = match animations {
      Some((declarations, animations)) => self.animated_style(
        declarations,
        &sources,
        base,
        &animations,
        &inherited_parent,
        (lang.as_ref(), is_document_root),
      ),
      None => base,
    };
    let sizing = self.child_sizing(&style, &self.sizing, is_document_root);

    // `sizing` makes the element's own line height the `lh` basis, against which its specified
    // line height would resolve again.
    if let LineHeight::Length(length) = &style.inherited_data.line_height
      && !matches!(length, Length::Px(_))
    {
      style.inherited_data_mut().line_height =
        LineHeight::Length(Length::Px(sizing.to_css(sizing.line_height)));
    }
    style.make_computed(&sizing);
    if self.sizing.container_read.replace(parent_read) {
      sizing.container_read.set(true);
    }
    let current_color = style.inherited_data.color.resolve(self.current_color);

    // Blink's `Color::ApplyValue`: `currentColor` in a colour function of `color` is the parent's
    // colour, so the function resolves when `color` computes.
    if style.inherited_data.color.is_unresolved_color_function() {
      self.sizing.note_current_color_read();
      style.inherited_data_mut().color = ColorInput::Value(current_color);
    }
    (style, sizing, current_color)
  }

  /// The style `declarations` cascade to with `animations`, as Blink's `ApplyAnimatedStyle`
  /// cascades an element again with its animations once `base`, its style without them, decided
  /// them. The animation longhands keep their values in `base`, as Blink's `kNotAnimation` filter
  /// keeps them.
  fn animated_style(
    &self,
    declarations: NodeStyle,
    sources: &[CascadeSource],
    base: ComputedStyle,
    animations: &ElementAnimations<'_>,
    inherited_parent: &ComputedStyle,
    (lang, is_document_root): (Option<&LangAttribute>, bool),
  ) -> ComputedStyle {
    // The cascade decides which animated longhands an important declaration hides; the preview
    // that samples the custom properties leaves out the ones any does.
    let longhands = animations.longhands();
    let mut previewed = longhands;

    previewed.difference(&declarations.important_longhands(sources));

    let preview = self.previewed_style(&base, animations, &previewed);
    let cascade = |declarations: NodeStyle, custom_properties| {
      let origin = AnimatedStyle {
        context: self,
        animations,
        longhands,
        custom_properties,
      };

      declarations.inherit_element(
        inherited_parent,
        lang,
        is_document_root,
        sources,
        Some(&origin),
      )
    };
    let sampled = self.sampled_custom_properties(&preview, animations);
    let mut style = if sampled.is_empty() {
      cascade(declarations, sampled)
    } else {
      let style = cascade(declarations.clone(), sampled.clone());
      // A registered value reads the font size, colour scheme, and colour the cascade ends with,
      // which a longhand reading an animated custom property through `var()` still changes, as
      // Blink applies the custom properties an element's other longhands read after them. It
      // interpolates from the custom properties before the animations, as the preview holds them.
      let mut reference = style.clone();

      reference.custom_properties = preview.custom_properties.clone();

      let resampled = self.sampled_custom_properties(&reference, animations);

      if resampled == sampled {
        style
      } else {
        cascade(declarations, resampled)
      }
    };

    style.copy_longhands(&LonghandId::animation(), &base);
    style
  }

  /// `base` once its high-priority `longhands` animate, so a keyframed `light-dark()` resolves in
  /// the animated colour scheme.
  fn previewed_style(
    &self,
    base: &ComputedStyle,
    animations: &ElementAnimations<'_>,
    longhands: &PropertyMask,
  ) -> ComputedStyle {
    let mut style = base.clone();

    for (phase, mut group) in LonghandId::high_priority().into_iter().enumerate() {
      group.intersect(longhands);
      self.apply_animations(animations, &mut style, &group, phase);
    }
    style
  }

  /// The custom properties `animations` set, sampled against the font and colour of `style`.
  fn sampled_custom_properties(
    &self,
    style: &ComputedStyle,
    animations: &ElementAnimations<'_>,
  ) -> Vec<(String, String)> {
    let sizing = self.child_sizing(style, &self.sizing, false);

    animations.custom_properties(style, &sizing, self.child_current_color(style, &sizing))
  }

  /// Applies the animations of `longhands` to `style` in `phase` of the cascade: `color-scheme`
  /// against the parent, `color` and the fonts against the parent in the scheme the element uses,
  /// the rest against the element's own font and colour.
  fn apply_animations(
    &self,
    animations: &ElementAnimations<'_>,
    style: &mut ComputedStyle,
    longhands: &PropertyMask,
    phase: usize,
  ) {
    match phase {
      0 => animations.apply(style, longhands, &self.sizing, self.current_color),
      1 => {
        let sizing = self
          .sizing
          .clone()
          .with_color_scheme(self.used_color_scheme(style));

        animations.apply(style, longhands, &sizing, self.current_color);
      }
      _ => {
        let sizing = self.child_sizing(style, &self.sizing, false);
        let current_color = self.child_current_color(style, &sizing);

        animations.apply(style, longhands, &sizing, current_color);
        if sizing.container_read.get() {
          self.sizing.container_read.set(true);
        }
      }
    }
  }

  /// The colour scheme a child with `style` uses.
  fn used_color_scheme(&self, style: &ComputedStyle) -> ColorScheme {
    style
      .inherited_data
      .color_scheme
      .used(self.sizing.viewport.color_scheme)
  }

  /// The `currentColor` of a child with `style` resolving against `sizing`.
  fn child_current_color(&self, style: &ComputedStyle, sizing: &SizingContext) -> AbsoluteColor {
    style
      .inherited_data
      .color
      .resolve_color_value(sizing.color_scheme)
      .resolve(self.current_color)
  }

  /// The sizing a child with `style` resolves against. Its font size resolves in
  /// `font_size_basis`, and a document root sets the root font metrics itself.
  fn child_sizing(
    &self,
    style: &ComputedStyle,
    font_size_basis: &SizingContext,
    is_document_root: bool,
  ) -> SizingContext {
    // Only the initial context has no root cap height yet. It has read no font, so the top node's
    // `cap` and `rcap` read the initial font here, before any length resolves.
    let initial_cap = self.sizing.root_cap.is_none().then(|| self.initial_cap());
    let initial_basis = initial_cap.map(|cap| SizingContext {
      cap,
      root_cap: Some(cap),
      ..font_size_basis.clone()
    });
    let basis = initial_basis.as_ref().unwrap_or(font_size_basis);
    let font_size = style
      .inherited_data
      .font_size
      .to_px(basis, font_size_basis.font_size);
    if basis.container_read.get() {
      font_size_basis.container_read.set(true);
    }
    let fallback_list = self.fallback_list(style, font_size);
    let metrics = fallback_list
      .primary_simple_font_data()
      .and_then(|font| font.font_metrics());
    // Blink's `ComputedStyleUtils::ZeroInlineSize`: `ch` reads `PrimaryFontWithDigitZero`.
    let ch = fallback_list
      .primary_simple_font_data_with_digit_zero()
      .and_then(|font| font.font_metrics())
      .map_or(0.0, |metrics| metrics.zero_width);
    // Blink's `FontSizes::Ex`: the x-height of the primary font, or half an em when it has none.
    let ex = metrics
      .and_then(|metrics| metrics.x_height)
      .unwrap_or(font_size / 2.0);
    // Blink's `FontSizes::Cap`: the cap height of the primary font, or zero without one.
    let cap = metrics.map_or(0.0, |metrics| metrics.cap_height);
    let normal_basis = match style.inherited_data.line_height {
      LineHeight::Normal => metrics.map_or(font_size, PrimaryFontMetrics::line_spacing),
      _ => 0.0,
    };
    let mut sizing = self.sizing.with_font_metrics(
      font_size,
      self
        .sizing
        .root_font_size
        .or_else(|| is_document_root.then_some(font_size)),
      self.sizing.line_height,
      self.sizing.root_line_height,
      FontUnits { ch, ex, cap },
    );
    // A tree built in code has no `<html>` root, so `rcap` reads the initial font at the
    // viewport's font size, as `rem` reads the viewport's font size.
    sizing.root_cap = sizing.root_cap.or(if is_document_root {
      Some(cap)
    } else {
      initial_cap
    });
    // Blink's `CSSToLengthConversionData::LineHeightSize`: `lh` reads the element's own line
    // height, which resolves against its own font size.
    let line_height = style
      .inherited_data
      .line_height
      .to_px(&sizing, normal_basis);

    sizing.line_height = line_height;
    sizing.root_line_height = sizing
      .root_line_height
      .or_else(|| is_document_root.then_some(line_height));
    sizing.with_color_scheme(self.used_color_scheme(style))
  }

  /// The cap height of the font the initial style selects at the viewport's font size.
  fn initial_cap(&self) -> f32 {
    let font_size = self.sizing.to_device(self.sizing.viewport.font_size);

    self
      .fallback_list(&ComputedStyle::default(), font_size)
      .primary_simple_font_data()
      .and_then(|font| font.font_metrics())
      .map_or(0.0, |metrics| metrics.cap_height)
  }
}

/// An element's animations as the animation origin of its cascade.
struct AnimatedStyle<'a> {
  context: &'a RenderContext,
  animations: &'a ElementAnimations<'a>,
  /// The longhands they set.
  longhands: PropertyMask,
  custom_properties: Vec<(String, String)>,
}

impl AnimationOrigin for AnimatedStyle<'_> {
  fn longhands(&self) -> PropertyMask {
    self.longhands
  }

  fn custom_properties(&self) -> &[(String, String)] {
    &self.custom_properties
  }

  fn apply(&self, style: &mut ComputedStyle, longhands: &PropertyMask, phase: usize) {
    self
      .context
      .apply_animations(self.animations, style, longhands, phase);
  }
}

#[cfg(feature = "fragmentation")]
impl PageContext {
  /// The page context `root` gives as the root element under `parent_context`, as Blink's
  /// `StyleForPage` inherits the root's style. Without an `@page` rule to read it, the root is
  /// not styled and the context is the initial one.
  pub fn from_root(parent_context: &RenderContext, root: &Node) -> Self {
    let Some(matched) = Self::matched(parent_context, root, MatchRoot::Element) else {
      return Self::default();
    };

    Self::of_root(parent_context, root, 0, &matched)
  }

  /// [`Self::from_root`] for the first root element `initial_containing_block` holds, or the
  /// initial page context when it holds none.
  pub fn from_initial_containing_block(
    parent_context: &RenderContext,
    initial_containing_block: &Node,
  ) -> Self {
    let Some(matched) = Self::matched(
      parent_context,
      initial_containing_block,
      MatchRoot::InitialContainingBlock,
    ) else {
      return Self::default();
    };
    let (style, sizing, current_color) = parent_context.resolve_child_style(
      &mut initial_containing_block.without_children_keeping_direction(),
      0,
      &matched,
    );
    let context = RenderContext::from_parent(parent_context, style, sizing, current_color);
    let mut source_order = 1;

    for root in initial_containing_block.children().unwrap_or_default() {
      if !matches!(root.kind, NodeKind::Text(_)) {
        return Self::of_root(&context, root, source_order, &matched);
      }

      source_order += root.subtree_len();
    }

    Self::default()
  }

  /// The declarations the stylesheet of `parent_context` matches in `tree`, or `None` when it has
  /// no `@page` rule to read a page context.
  fn matched<'s>(
    parent_context: &'s RenderContext,
    tree: &Node,
    root_kind: MatchRoot,
  ) -> Option<Vec<NodeMatchedDeclarations<'s>>> {
    let stylesheet = parent_context.stylesheet();

    (!stylesheet.page_rules.is_empty()).then(|| {
      match_stylesheets_in_containers(
        (tree, root_kind),
        &[stylesheet],
        parent_context.sizing.viewport,
        parent_context.cache().tailwind(),
        None,
        parent_context.style.inherited_language(),
        parent_context.warnings(),
      )
    })
  }

  /// The page context of `root`, the node at `source_order` in `matched`. A `display: none` root
  /// gives the initial one, as Blink's `StyleForPage` does.
  fn of_root(
    context: &RenderContext,
    root: &Node,
    source_order: usize,
    matched: &[NodeMatchedDeclarations<'_>],
  ) -> Self {
    let (style, sizing, current_color) = context.resolve_child_style(
      &mut root.without_children_keeping_direction(),
      source_order,
      matched,
    );

    if style.base_data.display == Display::None {
      return Self::of_hidden_root();
    }

    Self::of_root_context(RenderContext::from_parent(
      context,
      style,
      sizing,
      current_color,
    ))
  }
}

#[cfg(test)]
mod tests {
  use std::{rc::Rc, str::FromStr, sync::Arc};

  use super::{NodeOrigin, RecentStyles, RenderNode, registered_custom_property_parent_style};
  #[cfg(feature = "fragmentation")]
  use crate::style::{
    Direction, PageName,
    rules::page_rule::{PageContext, PageKind},
  };
  use crate::{
    context::RenderContext,
    layout::{floats_utils::Float as LayoutFloat, node::Node},
    resources::font::Fonts,
    style::{
      ComputedStyle, Display, Float, Length, LineHeight, PropertyRule, PropertySyntax,
      SizingContext, Style, StyleDeclaration, StyleDeclarationBlock, StyleSheet,
    },
    viewport::Viewport,
  };

  fn parse_stylesheet(css: &str) -> StyleSheet {
    let result = StyleSheet::parse(css);
    assert!(result.is_ok(), "expected stylesheet to parse: {result:?}");
    result.unwrap_or_default()
  }

  /// A style every row repeats stays shared while the rows' other styles come and go.
  #[test]
  fn a_style_repeated_among_many_others_stays_shared() {
    let mut styles = RecentStyles::default();
    let first = styles.share(0);

    for row in 1..=40 {
      for other in 0..12 {
        styles.share(row * 100 + other);
      }

      assert!(Rc::ptr_eq(&first, &styles.share(0)), "row {row}");
    }
  }

  #[cfg(feature = "fragmentation")]
  #[test]
  fn a_page_context_inherits_the_first_root_element() {
    let page = |css: &str| {
      let stylesheet = Arc::new(parse_stylesheet(css));
      let context = RenderContext::builder()
        .fonts(Fonts::default().snapshot())
        .sizing(
          SizingContext::builder()
            .viewport(Viewport::default())
            .build(),
        )
        .stylesheet(Arc::clone(&stylesheet))
        .build();
      let roots = Node::container([
        Node::text(" "),
        Node::container([Node::container([])]).with_class_name("root"),
        Node::container([]).with_class_name("later"),
      ]);
      let page = PageContext::from_initial_containing_block(&context, &roots);
      let margin = stylesheet
        .page_descriptors(
          Viewport::default(),
          PageKind::First,
          &PageName::default(),
          &page,
        )
        .margin
        .top;

      (
        page.direction(),
        page.sizing(Viewport::default()).font_size,
        margin,
      )
    };
    let rules = "@page { margin: var(--m, 1px) } .later { direction: rtl; --m: 9px }";

    assert_eq!(
      page(&format!(
        "{rules} .root {{ direction: rtl; font-size: 20px; --m: 3px }}"
      )),
      (Direction::Rtl, 20.0, Some(Length::Px(3.0)))
    );
    assert_eq!(
      page(&format!(
        "{rules} .root {{ display: none; direction: rtl; font-size: 20px }}"
      )),
      (Direction::Ltr, 16.0, Some(Length::Px(1.0)))
    );
    assert_eq!(
      page(".root { direction: rtl }").0,
      Direction::Ltr,
      "without an @page rule the root is not styled"
    );
  }

  /// Only a container unit reads a query container, so a tree whose lengths have none builds once.
  #[test]
  fn only_container_units_read_a_query_container() {
    let reads = |css: &str| {
      let context = RenderContext::builder()
        .fonts(Fonts::default().snapshot())
        .sizing(
          SizingContext::builder()
            .viewport(Viewport::new((Some(800), Some(600))))
            .build(),
        )
        .stylesheet(Arc::new(parse_stylesheet(css)))
        .build();
      let root =
        Node::container([Node::container([]).with_class_name("box")]).with_class_name("container");

      RenderNode::from_node(&context, root).reads_query_container()
    };
    let container = ".container { container-type: inline-size; width: 400px }";

    assert!(!reads(&format!(
      "{container} .box {{ width: calc(100% - 10px) }}"
    )));
    assert!(reads(&format!(
      "{container} .box {{ width: calc(100% - 10cqw) }}"
    )));
    assert!(reads(&format!("{container} .box {{ width: 10cqw }}")));
    assert!(reads(&format!(
      "{container} .box {{ background-image: radial-gradient(10cqw 5cqw, red, blue) }}"
    )));
  }

  /// A container read belongs to the box whose length read it, not to its descendants.
  #[test]
  fn a_container_read_stays_on_the_box_that_reads() {
    let context = RenderContext::builder()
      .fonts(Fonts::default().snapshot())
      .sizing(
        SizingContext::builder()
          .viewport(Viewport::new((Some(800), Some(600))))
          .build(),
      )
      .stylesheet(Arc::new(parse_stylesheet(
        ".container { container-type: inline-size; width: 400px } .box { width: 10cqw; font-size: 5cqw }",
      )))
      .build();
    let root = Node::container([Node::container([Node::container([])]).with_class_name("box")])
      .with_class_name("container");
    let tree = RenderNode::from_node(&context, root);
    let reader = &tree.children.as_deref().expect("has the box")[0];
    let inside = &reader.children.as_deref().expect("has a child")[0];

    assert!(!tree.context.sizing.container_read.get());
    assert!(reader.context.sizing.container_read.get());
    assert!(!inside.context.sizing.container_read.get());
  }

  #[test]
  fn render_node_drop_is_iterative() {
    let context = RenderContext::builder()
      .fonts(Fonts::default().snapshot())
      .sizing(
        SizingContext::builder()
          .viewport(Viewport::default())
          .build(),
      )
      .build();
    let leaf = |children: Option<Box<[RenderNode]>>| {
      RenderNode::new(context.clone(), NodeOrigin::Anonymous, None, children)
    };

    let mut root = leaf(None);
    for _ in 0..500_000 {
      root = leaf(Some(Box::new([root])));
    }

    drop(root);
  }

  #[test]
  fn anonymous_box_has_no_used_border_width() {
    let sizing = SizingContext::builder()
      .viewport(Viewport::default())
      .build();
    let parent = RenderContext::builder()
      .fonts(Fonts::default().snapshot())
      .sizing(sizing)
      .build();

    let anonymous = RenderContext::for_anonymous(&parent);
    let style = &anonymous.style;
    let sizing = &anonymous.sizing;

    // `border-style` is `none`, so the initial `medium` width has a used value
    // of zero: an anonymous box reports no border it cannot render.
    assert_eq!(style.box_data.border_top_width.to_used_px(sizing), 0.0);
    assert_eq!(style.box_data.border_right_width.to_used_px(sizing), 0.0);
    assert_eq!(style.box_data.border_bottom_width.to_used_px(sizing), 0.0);
    assert_eq!(style.box_data.border_left_width.to_used_px(sizing), 0.0);
  }

  #[test]
  fn a_flex_or_grid_item_keeps_its_computed_float_and_lays_out_without_it() {
    let stylesheet =
      parse_stylesheet(".flex { display: flex } .grid { display: grid } .float { float: left }");
    let context = RenderContext::builder()
      .fonts(Fonts::default().snapshot())
      .sizing(
        SizingContext::builder()
          .viewport(Viewport::default())
          .build(),
      )
      .stylesheet(Arc::new(stylesheet))
      .build();

    for (parent, item_floats) in [("flex", false), ("grid", false), ("block", true)] {
      let tree = RenderNode::from_node(
        &context,
        Node::container([Node::container([]).with_class_name("float")]).with_class_name(parent),
      );
      let child = &tree.children.as_deref().expect("children")[0];
      let layout_float = child.layout_box_style(&child.context.sizing).float;

      assert_eq!(child.context.style.base_data.float, Float::Left, "{parent}");
      assert_eq!(layout_float != LayoutFloat::None, item_floats, "{parent}");
    }
  }

  #[test]
  fn a_registered_length_inherits_as_the_px_its_parent_computes() {
    let stylesheet = parse_stylesheet(
      "@property --g { syntax: ' <length> '; inherits: true; initial-value: 0px }
       @property --h { syntax: '<length>'; inherits: true; initial-value: 3px }
       @property --w { syntax: '*'; inherits: true }
       .p { font-size: 20px; --g: .5em; --w: .5em }
       .c { font-size: 2em; margin-top: var(--g); margin-bottom: var(--h); margin-left: var(--w) }",
    );
    let context = RenderContext::builder()
      .fonts(Fonts::default().snapshot())
      .sizing(
        SizingContext::builder()
          .viewport(Viewport::default())
          .build(),
      )
      .stylesheet(Arc::new(stylesheet))
      .build();
    let tree = RenderNode::from_node(
      &context,
      Node::container([Node::container([]).with_class_name("c")]).with_class_name("p"),
    );
    let child = &tree.children.as_deref().expect("children")[0];
    let margin = |length: Length| length.to_px(&child.context.sizing, 0.0);

    assert_eq!(
      child.context.style.custom_properties.get("--g"),
      Some("10px")
    );
    assert_eq!(
      margin(child.context.style.box_data.margin_top.clone()),
      10.0
    );
    assert_eq!(
      margin(child.context.style.box_data.margin_bottom.clone()),
      3.0
    );
    assert_eq!(
      margin(child.context.style.box_data.margin_left.clone()),
      20.0
    );
  }

  #[test]
  fn lh_reads_the_elements_own_font_size_and_line_height() {
    let stylesheet = parse_stylesheet(
      ".p { font-size: 16px; line-height: 2 }
       .c { font-size: 20px; margin-top: 1lh }
       .u { line-height: 1.5 }
       .e { line-height: 150% }",
    );
    let context = RenderContext::builder()
      .fonts(Fonts::default().snapshot())
      .sizing(
        SizingContext::builder()
          .viewport(Viewport::default())
          .build(),
      )
      .stylesheet(Arc::new(stylesheet))
      .build();
    let tree = RenderNode::from_node(
      &context,
      Node::container([
        Node::container([]).with_class_name("c u"),
        Node::container([]).with_class_name("c e"),
        Node::container([]).with_class_name("c"),
      ])
      .with_class_name("p"),
    );
    let margins = tree
      .children
      .as_deref()
      .expect("children")
      .iter()
      .map(|child| {
        child
          .context
          .style
          .box_data
          .margin_top
          .to_px(&child.context.sizing, 0.0)
      })
      .collect::<Vec<_>>();

    assert_eq!(margins, [30.0, 30.0, 40.0]);
  }

  #[test]
  fn a_line_height_reads_lh_from_its_parent_once() {
    let stylesheet = parse_stylesheet(
      ".p { font-size: 16px; line-height: 2 }
       .c { font-size: 20px; line-height: calc(2lh - 2em) }",
    );
    let context = RenderContext::builder()
      .fonts(Fonts::default().snapshot())
      .sizing(
        SizingContext::builder()
          .viewport(Viewport::default())
          .build(),
      )
      .stylesheet(Arc::new(stylesheet))
      .build();
    let tree = RenderNode::from_node(
      &context,
      Node::container([Node::container([]).with_class_name("c")]).with_class_name("p"),
    );
    let child = &tree.children.as_deref().expect("children")[0];

    assert_eq!(
      child.context.style.inherited_data.line_height,
      LineHeight::Length(Length::Px(24.0))
    );
    assert_eq!(child.context.sizing.line_height, 24.0);
  }

  #[test]
  fn a_display_contents_element_gives_its_children_to_its_parent() {
    let stylesheet = parse_stylesheet(
      ".flex { display: flex } .contents { display: contents; color: red; float: left } \
       .abs { position: absolute }",
    );
    let context = RenderContext::builder()
      .fonts(Fonts::default().snapshot())
      .sizing(
        SizingContext::builder()
          .viewport(Viewport::default())
          .build(),
      )
      .stylesheet(Arc::new(stylesheet))
      .build();
    let ids = |node: &RenderNode| -> Vec<String> {
      node
        .children
        .iter()
        .flatten()
        .filter_map(|child| child.node.as_ref()?.id().map(str::to_owned))
        .collect()
    };

    let nested = Node::container([Node::container([]).with_id("b")]).with_class_name("contents");
    let unboxed = Node::container([
      Node::container([]).with_id("a"),
      nested,
      Node::image("missing.png")
        .with_id("image")
        .with_class_name("contents"),
    ])
    .with_class_name("contents abs");
    let tree = RenderNode::from_node(
      &context,
      Node::container([unboxed, Node::container([]).with_id("c")]).with_class_name("flex"),
    );

    assert_eq!(ids(&tree), ["a", "b", "c"]);

    for item in tree.children.iter().flatten() {
      assert!(item.is_flex_or_grid_item);
      assert_eq!(item.context.style.base_data.display, Display::Block);
    }

    let colors: Vec<_> = tree
      .children
      .iter()
      .flatten()
      .map(|item| item.context.current_color)
      .collect();

    assert_eq!(colors[0], colors[1]);
    assert_ne!(colors[1], colors[2]);

    let root = RenderNode::from_node(
      &context,
      Node::container([Node::container([]).with_id("child")]).with_class_name("contents"),
    );

    assert_eq!(root.context.style.base_data.display, Display::Block);
    assert_eq!(ids(&root), ["child"]);

    let runs = RenderNode::from_node(
      &context,
      Node::container([
        Node::text("a"),
        Node::container([Node::text("b")]).with_class_name("contents"),
        Node::text("c").with_class_name("element"),
        Node::container([Node::text(" ")]).with_class_name("contents"),
        Node::text(" "),
      ])
      .with_class_name("flex"),
    );
    let items = runs.children.as_deref().expect("items");

    assert_eq!(items.len(), 2);
    assert_eq!(
      items[0].children.as_deref().map(<[RenderNode]>::len),
      Some(2)
    );
    assert!(matches!(items[0].origin, NodeOrigin::Anonymous));
  }

  #[test]
  fn registered_custom_property_can_disable_inheritance() {
    let mut parent = ComputedStyle::default();
    parent
      .custom_properties
      .set("--box-size".to_owned(), "50px".to_owned());

    let stylesheet = StyleSheet::from(vec![PropertyRule {
      name: "--box-size".to_owned(),
      syntax: PropertySyntax::Universal,
      inherits: false,
      initial_value: Some("10px".to_owned()),
      media_queries: Vec::new(),
    }]);

    let adjusted_parent = registered_custom_property_parent_style(
      &parent,
      &stylesheet.active_registrations(Viewport::default()),
    );
    assert_eq!(
      adjusted_parent.custom_properties.get("--box-size"),
      Some("10px")
    );
  }

  /// An `@property` registration is what decides whether a name inherits, even
  /// for the `--tw-*` names the utility engine also writes.
  #[test]
  fn a_registered_tw_property_reaches_the_child() {
    let parent = ComputedStyle::default();
    let stylesheet = StyleSheet::from(vec![PropertyRule {
      name: "--tw-gradient-from-position".to_owned(),
      syntax: "<length-percentage>".parse().unwrap(),
      inherits: false,
      initial_value: Some("0%".to_owned()),
      media_queries: Vec::new(),
    }]);

    let adjusted_parent = registered_custom_property_parent_style(
      &parent,
      &stylesheet.active_registrations(Viewport::default()),
    );
    let child = ComputedStyle::from_parent(&adjusted_parent);

    assert_eq!(
      child.custom_properties.get("--tw-gradient-from-position"),
      Some("0%")
    );
  }

  #[test]
  fn registered_custom_property_preserves_parent_value_when_inheriting() {
    let mut parent = ComputedStyle::default();
    parent
      .custom_properties
      .set("--box-size".to_owned(), "50px".to_owned());

    let stylesheet = StyleSheet::from(vec![PropertyRule {
      name: "--box-size".to_owned(),
      syntax: PropertySyntax::Universal,
      inherits: true,
      initial_value: Some("10px".to_owned()),
      media_queries: Vec::new(),
    }]);

    let adjusted_parent = registered_custom_property_parent_style(
      &parent,
      &stylesheet.active_registrations(Viewport::default()),
    );
    assert_eq!(
      adjusted_parent.custom_properties.get("--box-size"),
      Some("50px")
    );
  }

  #[test]
  fn registered_custom_property_uses_initial_value_when_missing_and_inheriting() {
    let parent = ComputedStyle::default();

    let stylesheet = StyleSheet::from(vec![PropertyRule {
      name: "--box-size".to_owned(),
      syntax: PropertySyntax::Universal,
      inherits: true,
      initial_value: Some("10px".to_owned()),
      media_queries: Vec::new(),
    }]);

    let adjusted_parent = registered_custom_property_parent_style(
      &parent,
      &stylesheet.active_registrations(Viewport::default()),
    );
    assert_eq!(
      adjusted_parent.custom_properties.get("--box-size"),
      Some("10px")
    );
  }

  #[test]
  fn registered_custom_property_uses_last_inherited_initial_value_when_parent_is_missing() {
    let parent = ComputedStyle::default();

    let stylesheet = StyleSheet::from(vec![
      PropertyRule {
        name: "--box-size".to_owned(),
        syntax: PropertySyntax::Universal,
        inherits: true,
        initial_value: Some("10px".to_owned()),
        media_queries: Vec::new(),
      },
      PropertyRule {
        name: "--box-size".to_owned(),
        syntax: PropertySyntax::Universal,
        inherits: true,
        initial_value: Some("20px".to_owned()),
        media_queries: Vec::new(),
      },
    ]);

    let adjusted_parent = registered_custom_property_parent_style(
      &parent,
      &stylesheet.active_registrations(Viewport::default()),
    );
    assert_eq!(
      adjusted_parent.custom_properties.get("--box-size"),
      Some("20px")
    );
  }

  #[test]
  fn registered_custom_property_later_inheriting_rule_restores_parent_value() {
    let mut parent = ComputedStyle::default();
    parent
      .custom_properties
      .set("--box-size".to_owned(), "50px".to_owned());

    let stylesheet = StyleSheet::from(vec![
      PropertyRule {
        name: "--box-size".to_owned(),
        syntax: PropertySyntax::Universal,
        inherits: false,
        initial_value: Some("10px".to_owned()),
        media_queries: Vec::new(),
      },
      PropertyRule {
        name: "--box-size".to_owned(),
        syntax: PropertySyntax::Universal,
        inherits: true,
        initial_value: Some("20px".to_owned()),
        media_queries: Vec::new(),
      },
    ]);

    let adjusted_parent = registered_custom_property_parent_style(
      &parent,
      &stylesheet.active_registrations(Viewport::default()),
    );
    assert_eq!(
      adjusted_parent.custom_properties.get("--box-size"),
      Some("50px")
    );
  }

  #[test]
  fn registered_custom_property_later_inheriting_rule_clears_prior_synthesized_value_without_initial_value()
   {
    let parent = ComputedStyle::default();

    let stylesheet = StyleSheet::from(vec![
      PropertyRule {
        name: "--box-size".to_owned(),
        syntax: PropertySyntax::Universal,
        inherits: false,
        initial_value: Some("10px".to_owned()),
        media_queries: Vec::new(),
      },
      PropertyRule {
        name: "--box-size".to_owned(),
        syntax: PropertySyntax::Universal,
        inherits: true,
        initial_value: None,
        media_queries: Vec::new(),
      },
    ]);

    let adjusted_parent = registered_custom_property_parent_style(
      &parent,
      &stylesheet.active_registrations(Viewport::default()),
    );
    assert_eq!(adjusted_parent.custom_properties.get("--box-size"), None);
  }

  #[test]
  fn a_value_its_syntax_does_not_take_is_invalid_at_computed_value_time() {
    let parent = ComputedStyle::default();
    let stylesheet = parse_stylesheet(
      r#"
        @property --box-size {
          syntax: "<length>";
          inherits: false;
          initial-value: 10px;
        }
      "#,
    );
    let adjusted_parent = registered_custom_property_parent_style(
      &parent,
      &stylesheet.active_registrations(Viewport::default()),
    );
    let style = Style::default().with(StyleDeclaration::CustomProperty(
      "--box-size".to_owned(),
      "red".to_owned(),
    ));

    let resolved = style.inherit(&adjusted_parent);

    assert_eq!(resolved.custom_properties.get("--box-size"), Some("10px"));
  }

  #[test]
  fn registered_custom_property_still_accepts_supported_assignments() {
    let parent = ComputedStyle::default();
    let stylesheet = parse_stylesheet(
      r#"
        @property --fade-duration {
          syntax: "<time>";
          inherits: false;
          initial-value: 150ms;
        }
        @property --move {
          syntax: "<transform-function>";
          inherits: false;
          initial-value: translate(10px, 20px);
        }
        @property --bg {
          syntax: "<image>";
          inherits: false;
          initial-value: linear-gradient(red, blue);
        }
      "#,
    );
    let adjusted_parent = registered_custom_property_parent_style(
      &parent,
      &stylesheet.active_registrations(Viewport::default()),
    );
    let style = Style::default()
      .with(StyleDeclaration::CustomProperty(
        "--fade-duration".to_owned(),
        "2s".to_owned(),
      ))
      .with(StyleDeclaration::CustomProperty(
        "--move".to_owned(),
        "rotate(45deg)".to_owned(),
      ))
      .with(StyleDeclaration::CustomProperty(
        "--bg".to_owned(),
        "url(hero.png)".to_owned(),
      ));

    let resolved = style.inherit(&adjusted_parent);
    assert_eq!(
      resolved.custom_properties.get("--fade-duration"),
      Some("2s")
    );
    assert_eq!(
      resolved.custom_properties.get("--move"),
      Some("rotate(45deg)")
    );
    assert_eq!(
      resolved.custom_properties.get("--bg"),
      Some("url(\"hero.png\")")
    );
  }

  #[test]
  fn registered_custom_property_initial_value_applies_through_var_resolution() {
    let parent = ComputedStyle::default();
    let stylesheet = parse_stylesheet(
      r#"
        @property --box-size {
          syntax: "<length>";
          inherits: false;
          initial-value: 10px;
        }
      "#,
    );
    let adjusted_parent = registered_custom_property_parent_style(
      &parent,
      &stylesheet.active_registrations(Viewport::default()),
    );
    let declarations = StyleDeclarationBlock::from_str("width: var(--box-size)");
    assert!(
      declarations.is_ok(),
      "width declaration using registered custom property should parse: {declarations:?}"
    );
    let Ok(declarations) = declarations else {
      return;
    };

    let mut style = Style::default();
    style.append_block(declarations);

    let resolved = style.inherit(&adjusted_parent);
    assert_eq!(resolved.box_data.width, Length::Px(10.0).into());
  }

  /// `:dir()` matches HTML's directionality: the `dir` of the nearest element that sets one, and
  /// left to right where none does.
  #[test]
  fn dir_pseudo_class_matches_the_nearest_dir_attribute() {
    use std::sync::Arc;

    use crate::{
      context::RenderContext,
      layout::{node::Node, tree::RenderNode},
      resources::font::Fonts,
      style::{Direction, SizingContext},
    };

    let stylesheet = StyleSheet::parse(
      r#"
        :dir(ltr) { width: 10px; }
        :dir(rtl) { width: 20px; }
        :dir(sideways) { height: 5px; }
      "#,
    )
    .expect("stylesheet parses");
    let fonts = Fonts::default();
    let context = RenderContext::builder()
      .fonts(fonts.snapshot())
      .sizing(
        SizingContext::builder()
          .viewport(Viewport::default())
          .build(),
      )
      .stylesheet(Arc::new(stylesheet))
      .build();
    let tree = RenderNode::from_node(
      &context,
      Node::container([
        Node::container([Node::text("inherits")]).with_dir(Direction::Rtl),
        Node::container([Node::container([Node::text("deeper")])]).with_dir(Direction::Rtl),
      ]),
    );
    let children = tree.children.as_deref().expect("block children");
    let grandchild = &children[1].children.as_deref().expect("block children")[0];

    assert_eq!(tree.context.style.box_data.width, Length::Px(10.0).into());
    assert_eq!(
      children[0].context.style.box_data.width,
      Length::Px(20.0).into()
    );
    assert_eq!(
      grandchild.context.style.box_data.width,
      Length::Px(20.0).into()
    );
    assert_eq!(tree.context.style.box_data.height, Length::Auto.into());
  }

  #[test]
  fn lang_pseudo_class_matches_the_nearest_ancestor_or_self_lang_attribute() {
    use std::sync::Arc;

    use crate::{
      context::RenderContext,
      layout::{node::Node, tree::RenderNode},
      resources::font::Fonts,
      style::{Lang, SizingContext},
    };

    let stylesheet = StyleSheet::parse(
      r#"
        :lang(zh-Hant) { width: 10px; }
        :lang(ja) { width: 20px; }
      "#,
    )
    .expect("stylesheet parses");

    let fonts = Fonts::default();
    let context = RenderContext::builder()
      .fonts(fonts.snapshot())
      .sizing(
        SizingContext::builder()
          .viewport(Viewport::default())
          .build(),
      )
      .stylesheet(Arc::new(stylesheet))
      .build();

    let tree = RenderNode::from_node(
      &context,
      Node::container([
        // No `lang` of its own — `:lang(zh-Hant)` must walk up to the root to match.
        Node::container([Node::text("inherits")]),
        Node::container([Node::text("overrides")]).with_lang(Lang::parse("ja").unwrap()),
      ])
      .with_lang(Lang::parse("zh-Hant").unwrap()),
    );

    assert_eq!(tree.context.style.box_data.width, Length::Px(10.0).into());

    let children = tree.children.as_deref().expect("block children");
    assert_eq!(
      children[0].context.style.box_data.width,
      Length::Px(10.0).into()
    );
    assert_eq!(
      children[1].context.style.box_data.width,
      Length::Px(20.0).into()
    );
  }

  /// Blink's `Element::ComputeInheritedLanguage` reaches the document's language past the root.
  #[test]
  fn lang_pseudo_class_matches_the_document_language_without_a_lang_attribute() {
    use std::sync::Arc;

    use crate::{
      context::RenderContext,
      layout::{node::Node, tree::RenderNode},
      resources::font::Fonts,
      style::{ComputedStyle, Lang, SizingContext},
    };

    let stylesheet = StyleSheet::parse(":lang(fr) { width: 10px; }").expect("stylesheet parses");
    let fonts = Fonts::default();
    let context = RenderContext::builder()
      .fonts(fonts.snapshot())
      .sizing(
        SizingContext::builder()
          .viewport(Viewport::default())
          .build(),
      )
      .style(ComputedStyle::root(Lang::parse("fr").ok(), None))
      .stylesheet(Arc::new(stylesheet))
      .build();

    let tree = RenderNode::from_node(
      &context,
      Node::container([
        Node::container([Node::text("inherits")]),
        Node::container([Node::text("overrides")]).with_lang(Lang::parse("en").unwrap()),
      ]),
    );
    let children = tree.children.as_deref().expect("block children");

    assert_eq!(tree.context.style.box_data.width, Length::Px(10.0).into());
    assert_eq!(
      children[0].context.style.box_data.width,
      Length::Px(10.0).into()
    );
    assert_eq!(
      children[1].context.style.box_data.width,
      Length::Auto.into()
    );
  }

  #[test]
  fn rem_follows_the_document_root_only_when_the_tree_is_a_document() {
    use std::sync::Arc;

    use crate::{
      context::RenderContext,
      layout::{node::Node, tree::RenderNode},
      resources::font::Fonts,
      style::{SizingContext, StyleSheet},
      viewport::Viewport,
    };

    fn child_width(root: Node) -> f32 {
      let stylesheet = StyleSheet::parse("#root { font-size: 32px } #child { width: 1rem }")
        .expect("stylesheet parses");
      let fonts = Fonts::default();
      let context = RenderContext::builder()
        .fonts(fonts.snapshot())
        .sizing(
          SizingContext::builder()
            .viewport(Viewport::default())
            .build(),
        )
        .stylesheet(Arc::new(stylesheet))
        .build();

      let tree = RenderNode::from_node(&context, root);
      let children = tree.children.as_deref().expect("children");

      let child = &children[0];

      child
        .context
        .style
        .box_data
        .width
        .as_length()
        .expect("length width")
        .to_px(&child.context.sizing, 0.0)
    }

    let content = Node::container([Node::container([]).with_id("child")]).with_id("root");
    assert_eq!(child_width(content), 16.0);

    let document = Node::container([Node::container([]).with_id("child")])
      .with_id("root")
      .with_tag_name("html");
    assert_eq!(child_width(document), 32.0);
  }

  #[test]
  fn boxes_under_parents_with_equal_inherited_values_share_a_style() {
    use std::{rc::Rc, sync::Arc};

    use crate::layout::node::Node;

    let stylesheet = StyleSheet::parse(
      ".a { width: 10px } .b { width: 20px } .cell { height: 5px } .inherits { width: inherit }",
    )
    .expect("stylesheet parses");
    let context = RenderContext::builder()
      .fonts(Fonts::default().snapshot())
      .sizing(
        SizingContext::builder()
          .viewport(Viewport::default())
          .build(),
      )
      .stylesheet(Arc::new(stylesheet))
      .build();
    let row = |class: &str| {
      Node::container([
        Node::container([]).with_class_name("cell"),
        Node::container([]).with_class_name("inherits"),
      ])
      .with_class_name(class)
    };
    let tree = RenderNode::from_node(&context, Node::container([row("a"), row("b")]));
    let rows = tree.children.as_deref().expect("rows");
    let first = rows[0].children.as_deref().expect("cells");
    let second = rows[1].children.as_deref().expect("cells");

    assert!(Rc::ptr_eq(
      &first[0].context.style,
      &second[0].context.style
    ));
    assert_eq!(
      first[1].context.style.box_data.width,
      Length::Px(10.0).into()
    );
    assert_eq!(
      second[1].context.style.box_data.width,
      Length::Px(20.0).into()
    );
  }

  /// The alternative text of each box of the first child's `::before`, its content `content`.
  fn alternative_texts(content: &str) -> Vec<Option<Rc<str>>> {
    let stylesheet = parse_stylesheet(&format!(
      "div {{ counter-reset: n 4 }} p::before {{ counter-increment: n; content: {content} }}"
    ));
    let context = RenderContext::builder()
      .fonts(Fonts::default().snapshot())
      .sizing(
        SizingContext::builder()
          .viewport(Viewport::default())
          .build(),
      )
      .stylesheet(Arc::new(stylesheet))
      .build();
    let paragraph = Node::container([])
      .with_tag_name("p")
      .with_attributes([("data-label".into(), "Item".into())].into());
    let tree = RenderNode::from_node(&context, Node::container([paragraph]).with_tag_name("div"));
    let paragraphs = tree.children.as_deref().expect("paragraph");
    let pseudos = paragraphs[0].children.as_deref().expect("::before");

    pseudos[0]
      .children
      .iter()
      .flatten()
      .map(|child| child.alternative_text.clone())
      .collect()
  }

  #[test]
  fn boxes_share_one_alternative_text() {
    assert_eq!(alternative_texts(r#""x""#), [None]);
    assert_eq!(alternative_texts(r#""x" / """#), [Some("".into())]);
    assert_eq!(
      alternative_texts(r#"url(a.png) "x" / attr(data-label) " " counter(n) counters(n, ".")"#),
      [Some("Item 55".into()), Some("Item 55".into())]
    );

    let shared = alternative_texts(r#"url(a.png) "x" / "y""#);

    assert!(matches!(shared.as_slice(), [Some(a), Some(b)] if Rc::ptr_eq(a, b)));
  }
}
