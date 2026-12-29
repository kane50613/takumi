mod builder;
mod render_node;
mod results;
mod style_resolver;
#[cfg(test)]
mod tests;

use std::{collections::VecDeque, rc::Rc};
#[cfg(feature = "fragmentation")]
use std::{mem::take, num::NonZeroUsize};

use rustc_hash::{FxHashMap, FxHashSet};

#[cfg(feature = "fragmentation")]
use crate::layout::{
  layout_result::LayoutResult,
  layout_view::LayoutView,
  releases::{Finished, Releases},
};

use crate::{
  geometry::{AvailableSpace, NodeId, Point, Rect, Size},
  layout::{
    block_node::LayoutCache,
    constraint_space::CacheSlot,
    grid::layout_grid::LayoutGrid,
    inline::{
      InlineOutOfFlow,
      inline_node::InlineNode,
      inline_node_data::{InlineData, InlineNodeData},
    },
    layout_result::{OutOfFlowCandidate, PlacedChild, StaticPosition},
    layout_style::{LayoutLength, LayoutStyle},
    length_utils::margins_for,
    out_of_flow::{ContainingBlock, ContainingBlockClaims, OutOfFlowLayoutPart},
    table::{ColumnConstraints, TableStructure},
  },
  layout_unit::{BoxStrut, LayoutUnit},
  sort_key::sort_by_key,
  style::{Direction, Display},
};

pub use render_node::{NodeOrigin, RenderNode};
pub(in crate::layout) use results::LayoutResultNode;
pub(crate) use results::{BoxFragment, ContainingBlocks, Fragments};
#[cfg(feature = "fragmentation")]
pub(crate) use results::{ChildLinks, FragmentBreak};
pub use results::{LayoutResults, OrderedChild, StitchedFragment};

/// The boxes of a render tree as layout lays them out.
pub struct LayoutTree<'r> {
  pub(in crate::layout) results: LayoutResults,
  nodes: Vec<LayoutInput<'r>>,
  render_nodes: Vec<&'r RenderNode>,
  /// The inline box that is the containing block of each out-of-flow box an inline formatting
  /// context holds, by node, when one is.
  inline_containers: FxHashMap<usize, &'r RenderNode>,
  /// Each table's parts, gathered when the tree is built.
  tables: FxHashMap<usize, Rc<TableStructure>>,
  /// Each table's column constraints, measured on its first layout.
  table_columns: FxHashMap<usize, Rc<ColumnConstraints>>,
  pub(in crate::layout) running: Vec<NodeId>,
  /// The layout styles the latest table parts took, which an equal part's shares.
  table_part_styles: RecentStyles<LayoutStyle>,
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
  measured: Vec<usize>,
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

/// A box's inputs and reusable measurements. Paint reads only the committed results.
pub(crate) struct LayoutInput<'r> {
  pub(crate) inline_data: InlineData<'r>,
  /// The style it lays out with, shared with recent nodes whose style came out equal.
  pub(crate) layout_style: Rc<LayoutStyle>,
  pub(crate) cache: LayoutCache,
  pub(crate) is_inline_children: bool,
  /// Whether its inline formatting context lays it out as an atomic inline, float, list marker,
  /// or block-in-inline.
  pub(crate) is_atomic_inline: bool,
  /// What its part in a table changes in its styles.
  pub(crate) table_box: TableBoxStyle,
  /// Its children in layout order, or for an inline formatting context the out-of-flow boxes in
  /// its inline content.
  pub(crate) children: Rc<[NodeId]>,
  /// What a grid keeps across its layouts, Blink's `LayoutGrid`.
  pub(crate) layout_grid: Option<Box<LayoutGrid>>,
  /// The out-of-flow boxes this node is the containing block for.
  pub(crate) claims: ContainingBlockClaims,
  /// The pages laid out when its last fragment was placed, none while it has fragments to come
  /// or when the layout does not release.
  #[cfg(feature = "fragmentation")]
  pub(crate) ended_by: Option<NonZeroUsize>,
  /// The box whose box children hold it, and its position among them.
  pub(crate) box_parent: Option<(u32, u32)>,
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

impl LayoutInput<'_> {
  fn new(
    layout_style: Rc<LayoutStyle>,
    is_inline_children: bool,
    claims: ContainingBlockClaims,
    children: Rc<[NodeId]>,
  ) -> Self {
    Self {
      layout_style,
      inline_data: InlineData::default(),
      cache: LayoutCache::default(),
      is_inline_children,
      is_atomic_inline: false,
      table_box: TableBoxStyle::default(),
      children,
      layout_grid: None,
      claims,
      #[cfg(feature = "fragmentation")]
      ended_by: None,
      box_parent: None,
    }
  }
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
  fn log_end(&mut self, node: NodeId) {
    let finished = Finished::Ended(node);
    let running = |index: usize| self.running.get(index).copied();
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
    if let Some(releases) = &mut self.releases {
      releases.push(Finished::Items { node, fragment });
    }
  }

  /// Notes whether the last fragment of `node` placed ends the box.
  pub(crate) fn note_end(&mut self, node: NodeId, ends: bool) {
    let Some(releases) = &self.releases else {
      return;
    };

    self.node_state_mut(node).ended_by = NonZeroUsize::new(releases.laid()).filter(|_| ends);
    if ends {
      self.log_end(node);
    }
  }

  /// Whether the box `node` ended in the first `pages` pages.
  pub(crate) fn ended_by(&self, node: NodeId, pages: usize) -> bool {
    self
      .node_state(node)
      .ended_by
      .is_some_and(|ended| ended.get() <= pages)
  }

  /// Frees what the layout finished with in the first `pages` pages.
  pub(crate) fn release(&mut self, pages: usize) {
    let Some(mut releases) = self.releases.take() else {
      return;
    };

    while let Some((laid, finished)) = releases.pop_up_to(pages) {
      self.release_finished(&mut releases, laid, finished);
    }
    self.releases = Some(releases);
    self.release_unplaced();
  }

  /// Drops the measures and inline items of the noted boxes that layout neither placed nor runs.
  fn release_unplaced(&mut self) {
    let mut measured = take(&mut self.measured);

    measured.sort_unstable();
    measured.dedup();
    for index in measured {
      let slot = self.results.slot(NodeId::new(index));
      let state = &mut self.nodes[slot];

      if !self.results.nodes[slot].fragments.is_empty()
        || self.running.iter().any(|run| usize::from(*run) == index)
      {
        continue;
      }
      state.cache.release_measures();
      if state.inline_data.can_release() {
        state.inline_data = InlineData::default();
      }
    }
  }

  /// Notes that the box at `index` measured or prepared its inline items.
  pub(crate) fn note_measured(&mut self, index: usize) {
    if self.releases.is_some() {
      self.measured.push(index);
    }
  }

  /// Runs `release_unplaced` once a batch of boxes is noted, as one page can measure a whole table.
  pub(crate) fn release_unplaced_batch(&mut self) {
    const BATCH: usize = 4096;

    if self.measured.len() >= BATCH {
      self.release_unplaced();
    }
  }

  fn release_finished(&mut self, releases: &mut Releases, laid: usize, finished: Finished) {
    match finished {
      Finished::Items { node, fragment } => {
        self.results.node_mut(node).fragments[fragment].content = None;
      }
      Finished::Ended(node) => {
        if self.node_state(node).ended_by.map(NonZeroUsize::get) != Some(laid) {
          return;
        }

        self.node_state_mut(node).cache.release_all();
        self.node_state_mut(node).inline_data = InlineData::default();
        self.tables.remove(&usize::from(node));
        self.table_columns.remove(&usize::from(node));
        self.repeated_roots.remove(&node);
        for (laid, held) in releases.take_held(node) {
          self.release_finished(releases, laid, held);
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
      results: LayoutResults {
        slots: Vec::with_capacity(capacity),
        nodes: Vec::with_capacity(capacity),
        ..LayoutResults::default()
      },
      nodes: Vec::with_capacity(capacity),
      render_nodes: Vec::with_capacity(capacity),
      inline_containers: FxHashMap::default(),
      tables: FxHashMap::default(),
      table_columns: FxHashMap::default(),
      running: Vec::new(),
      table_part_styles: RecentStyles::default(),
      #[cfg(feature = "fragmentation")]
      repeated_roots: FxHashMap::default(),
      #[cfg(feature = "fragmentation")]
      releases: None,
      #[cfg(feature = "fragmentation")]
      measured: Vec::new(),
    };

    tree.push_subtree(render_root);
    tree.nodes.shrink_to_fit();
    tree.render_nodes.shrink_to_fit();
    tree.prepare_tables(0);

    tree
  }

  /// Registers the inline boxes placed in this fragment, in preorder across all fragments.
  pub(crate) fn add_inline_box_children(&mut self, parent: NodeId, children: &[PlacedChild]) {
    let render_children = self
      .render_node(parent)
      .children
      .as_deref()
      .unwrap_or_default();
    let root_order = self.render_nodes[0].order;
    let state = self.output(parent);
    let mut known: FxHashSet<NodeId> = state
      .box_children
      .iter()
      .map(|known| known.node_id)
      .collect();
    let mut box_children: Vec<(OrderedChild, usize)> =
      state.box_children.iter().cloned().zip(0..).collect();

    for placed in children {
      let child = placed.node;
      if self.node_state(child).is_atomic_inline && known.insert(child) {
        let order = root_order + usize::from(child);
        let Some(render_index) = render_children
          .partition_point(|node| node.order <= order)
          .checked_sub(1)
        else {
          continue;
        };
        box_children.push((
          OrderedChild {
            render_index,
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
    sort_by_key(&mut box_children, |(child, _)| usize::from(child.node_id));
    #[cfg(feature = "fragmentation")]
    let mut moved = vec![0; box_children.len()];

    for (position, (child, _previous)) in box_children.iter().enumerate() {
      #[cfg(feature = "fragmentation")]
      {
        moved[*_previous] = position as u32;
      }
      self.node_state_mut(child.node_id).box_parent =
        Some((usize::from(parent) as u32, position as u32));
    }
    #[cfg(feature = "fragmentation")]
    if let Some(links) = &mut self.results.node_mut(parent).child_links {
      links.reorder(&moved);
    }
    self.results.node_mut(parent).box_children =
      box_children.into_iter().map(|(child, _)| child).collect();
  }

  /// The node the box `render_node` of an inline formatting context lays out as, its subtree
  /// appended to the tree the first time.
  pub(crate) fn atomic_inline_node(&mut self, render_node: &'r RenderNode) -> NodeId {
    let node = self.render_nodes[0].id_of(render_node);
    if self.results.get(node).is_some() {
      return node;
    }
    let start = self.nodes.len();

    self.push_subtree(render_node);
    self.nodes[start].is_atomic_inline = true;
    self.prepare_tables(start);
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
      !self.node_state(NodeId::new(index)).cache.is_released(),
      "the {what} of box {index} were read after they were released"
    );
  }

  /// The prepared items of the inline formatting context the node at `index` establishes.
  pub(crate) fn inline_node_data(&mut self, index: usize) -> Rc<InlineNodeData<'r>> {
    self.assert_not_released(index, "inline items");
    let slot = self.results.slot(NodeId::new(index));
    #[cfg(feature = "fragmentation")]
    if !self.nodes[slot].inline_data.can_release() {
      self.note_measured(index);
    }
    self.nodes[slot]
      .inline_data
      .prepare(InlineNode::new(self.render_nodes[slot]))
  }

  /// Keeps the line that measures the cell with the items layout will use.
  pub(super) fn measure_cell_text(&mut self, node: NodeId) {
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
        .measure_line(InlineNode::new(render_node));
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
            render_index: index,
            node: child,
            container: None,
          }),
          Self::OutOfFlow(children) => children.get(index).copied(),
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
      render_index: usize,
      /// The inline box containing it, when it is out of flow.
      inline_container: Option<&'r RenderNode>,
      next_child_index: usize,
      children: PendingChildren<'r>,
      box_children: Vec<OrderedChild>,
    }

    fn push_node_state<'r>(
      nodes: &mut Vec<LayoutInput<'r>>,
      results: &mut LayoutResults,
      render_nodes: &mut Vec<&'r RenderNode>,
      recent_styles: &mut RecentStyles<LayoutStyle>,
      empty_children: &Rc<[NodeId]>,
      InlineOutOfFlow {
        render_index,
        node: render_node,
        container: inline_container,
      }: InlineOutOfFlow<'r>,
    ) -> PendingNode<'r> {
      let root = render_nodes.first().copied().unwrap_or(render_node);
      let node_id = root.id_of(render_node);
      let order = usize::from(node_id);
      if order >= results.slots.len() {
        results.slots.resize(order + 1, u32::MAX);
      }
      debug_assert_eq!(results.slots[order], u32::MAX);
      results.slots[order] = nodes.len() as u32;
      let is_inline_children = render_node.should_create_inline_layout();
      let children = if is_inline_children {
        PendingChildren::OutOfFlow(render_node.inline_out_of_flow())
      } else {
        PendingChildren::Render(render_node.children.as_deref().unwrap_or_default())
      };
      render_nodes.push(render_node);
      results.nodes.push(LayoutResultNode {
        id: node_id,
        fragments: Fragments::new(),
        box_children: Box::new([]),
        #[cfg(feature = "fragmentation")]
        child_links: None,
      });

      let layout_style = render_node.layout_box_style(&render_node.context.sizing);

      nodes.push(LayoutInput::new(
        recent_styles.share(layout_style),
        is_inline_children,
        ContainingBlockClaims::of(&render_node.context.style),
        Rc::clone(empty_children),
      ));

      let capacity = children.len();
      PendingNode {
        node_id,
        render_index,
        inline_container,
        next_child_index: 0,
        children,
        box_children: Vec::with_capacity(capacity),
      }
    }

    let Self {
      nodes,
      results,
      render_nodes,
      inline_containers,
      ..
    } = self;
    let mut recent_styles = RecentStyles::default();
    let empty_children: Rc<[NodeId]> = Rc::new([]);
    let root = push_node_state(
      nodes,
      results,
      render_nodes,
      &mut recent_styles,
      &empty_children,
      InlineOutOfFlow {
        render_index: 0,
        node: render_root,
        container: None,
      },
    );
    let mut stack = vec![root];

    while let Some(current) = stack.last_mut() {
      if let Some(child) = current.children.get(current.next_child_index) {
        current.next_child_index += 1;
        let pending = push_node_state(
          nodes,
          results,
          render_nodes,
          &mut recent_styles,
          &empty_children,
          child,
        );

        stack.push(pending);
        continue;
      }

      let Some(finished) = stack.pop() else {
        break;
      };
      let index = results.slot(finished.node_id);
      if !finished.box_children.is_empty() {
        let mut children: Rc<[NodeId]> = finished
          .box_children
          .iter()
          .map(|child| child.node_id)
          .collect();
        let display = nodes[index].layout_style.display;
        if display.is_flex() || display.is_grid() {
          sort_by_key(Rc::make_mut(&mut children), |&child| {
            render_nodes[results.slot(child)]
              .context
              .style
              .misc3_data
              .order
              .0
          });
        }
        nodes[index].children = children;
      }
      results.nodes[index].box_children = finished.box_children.into_boxed_slice();

      if let Some(parent) = stack.last_mut() {
        if let Some(container) = finished.inline_container {
          inline_containers.insert(usize::from(finished.node_id), container);
        }
        nodes[index].box_parent = Some((
          usize::from(parent.node_id) as u32,
          parent.box_children.len() as u32,
        ));
        parent.box_children.push(OrderedChild {
          render_index: finished.render_index,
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
      None,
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
  pub(crate) fn into_results(self) -> LayoutResults {
    self.results
  }

  pub(in crate::layout) fn output(&self, node: NodeId) -> &LayoutResultNode {
    &self.results.nodes[self.results.slot(node)]
  }

  #[cfg(test)]
  pub(in crate::layout) fn hoisted_children_of(&self, node: NodeId) -> &[NodeId] {
    self
      .results
      .hoisted_children
      .get(&node)
      .map_or(&[], Vec::as_slice)
  }

  /// The layout so far, for reading while it lays out more pages.
  #[cfg(feature = "fragmentation")]
  pub fn view(&self) -> LayoutView<'_> {
    LayoutView::Live(&self.results)
  }

  pub(crate) fn node_state(&self, node: NodeId) -> &LayoutInput<'r> {
    &self.nodes[self.results.slot(node)]
  }

  pub(crate) fn node_state_mut(&mut self, node: NodeId) -> &mut LayoutInput<'r> {
    &mut self.nodes[self.results.slot(node)]
  }

  /// Blink's `LayoutBox::SetLayoutResult`: keeps `fragment` as `node`'s fragment
  /// `fragment_index`.
  pub(crate) fn set_fragment(
    &mut self,
    node: NodeId,
    fragment_index: usize,
    fragment: BoxFragment,
  ) {
    #[cfg(feature = "fragmentation")]
    let container = fragment.container_fragment_index;
    #[cfg(feature = "fragmentation")]
    if fragment_index == 1 && self.output(node).child_links.is_none() {
      let mut links = Box::<ChildLinks>::default();
      for (position, child) in self.output(node).box_children.iter().enumerate() {
        if child.hoisted_cb.is_some() {
          links.link_hoisted(position as u32);
        } else {
          for placed in &self.output(child.node_id).fragments {
            links.link(placed.container_fragment_index, position as u32);
          }
        }
      }
      self.results.node_mut(node).child_links = Some(links);
    }
    let fragments = &mut self.results.node_mut(node).fragments;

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
    self.link_child(node, container);
  }

  /// Logs that `child`'s box parent's fragment `container_fragment_index` holds it.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn link_child(&mut self, child: NodeId, container_fragment_index: usize) {
    if let Some((parent, position)) = self.node_state(child).box_parent
      && let Some(links) = &mut self
        .results
        .node_mut(NodeId::new(parent as usize))
        .child_links
    {
      links.link(container_fragment_index, position);
    }
  }

  pub(in crate::layout) fn node_at_slot(&self, slot: usize) -> NodeId {
    self.results.nodes[slot].id
  }
  pub(in crate::layout) fn slot(&self, node: NodeId) -> usize {
    self.results.slot(node)
  }

  /// The number of nodes in the tree.
  pub(in crate::layout) fn node_count(&self) -> usize {
    self.nodes.len()
  }

  /// The render node `node` lays out.
  pub(in crate::layout) fn render_node(&self, node: impl Into<usize>) -> &'r RenderNode {
    self.render_nodes[self.results.slot(NodeId::new(node.into()))]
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
          .any(|known| known.order == container.order)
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

  /// Changes what `node`'s part in a table changes in its styles.
  pub(in crate::layout) fn set_table_box_style(&mut self, node: NodeId, table_box: TableBoxStyle) {
    let index = self.results.slot(node);
    let render_node = self.render_nodes[index];
    let sizing = &render_node.context.sizing;
    let mut layout_style = render_node.layout_box_style(sizing);
    let state = &mut self.nodes[index];

    table_box.apply(&mut layout_style);
    state.table_box = table_box;
    state.layout_style = self.table_part_styles.share(layout_style);
    state.cache.clear();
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
