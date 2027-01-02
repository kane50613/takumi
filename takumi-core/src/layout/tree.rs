mod boxes;
mod builder;
mod draft;
mod results;
mod style_resolver;
#[cfg(test)]
mod tests;

#[cfg(feature = "fragmentation")]
use std::num::NonZeroUsize;
use std::rc::Rc;

use rustc_hash::FxHashMap;

#[cfg(feature = "fragmentation")]
use crate::layout::{
  layout_result::LayoutResult,
  pending_boxes::PendingBoxes,
  releases::{Finished, Releases},
};

use crate::{
  budget::Budget,
  geometry::{AvailableSpace, Point, Size},
  layout::{
    constraint_space::CacheSlot,
    grid::GridCache,
    inline::{
      inline_node::InlineNode,
      inline_node_data::{InlineData, InlineNodeData},
    },
    layout_cache::LayoutCache,
    layout_result::{OutOfFlowCandidate, StaticPosition},
    layout_style::LayoutStyle,
    length_utils::margins_for,
    out_of_flow::{ContainingBlock, ContainingBlockClaims, OutOfFlowLayoutPart},
    table::{ColumnConstraints, TableStructure},
  },
  layout_unit::LayoutUnit,
  style::Direction,
};

pub(crate) use boxes::BoxFlags;
#[cfg(test)]
pub(crate) use boxes::HOLDS_ASKED;
pub use boxes::{BoxId, BoxRef, Boxes, LayoutBox, NodeOrigin};
pub use draft::{BoxBuilder, DraftId};
pub(in crate::layout) use results::LayoutResultNode;
pub(crate) use results::{BoxFragment, ContainingBlocks};
#[cfg(feature = "fragmentation")]
pub(crate) use results::{ChildLinks, FragmentBreak};
pub use results::{LayoutResults, StitchedFragment};

/// The boxes of a document as layout lays them out.
pub struct LayoutTree<'r> {
  pub(in crate::layout) results: LayoutResults,
  #[cfg(feature = "fragmentation")]
  pub(super) pending: PendingBoxes,
  boxes: &'r Boxes,
  work: Budget,
  /// What layout keeps of each box.
  nodes: Vec<LayoutInput<'r>>,
  /// Each table's column constraints, measured on its first layout.
  table_columns: FxHashMap<BoxId, Rc<ColumnConstraints>>,
  pub(in crate::layout) running: Vec<BoxId>,
  #[cfg(target_family = "wasm")]
  pub(in crate::layout) sizing_depth: usize,
  /// The first layout of each repeated table header and footer, which every repetition reuses,
  /// as Blink reads a repeated root's first layout result.
  #[cfg(feature = "fragmentation")]
  pub(crate) repeated_roots: FxHashMap<BoxId, Rc<LayoutResult>>,
  /// What a streamed layout frees once its pages are drawn, none for a layout that runs to the
  /// end.
  #[cfg(feature = "fragmentation")]
  releases: Option<Releases>,
  /// The boxes that measured or prepared inline items since `release_unplaced` last ran.
  #[cfg(feature = "fragmentation")]
  measured: Vec<BoxId>,
  #[cfg(all(test, feature = "fragmentation"))]
  pub(super) positioned_offsets: usize,
  #[cfg(all(test, feature = "fragmentation"))]
  pub(super) caption_measures: usize,
}

/// A box's reusable measurements. Paint reads only the committed results.
#[derive(Default)]
pub(crate) struct LayoutInput<'r> {
  pub(crate) inline_data: InlineData<'r>,
  pub(crate) cache: LayoutCache,
  /// What a grid keeps across its layouts, as Blink's `LayoutGrid`.
  pub(crate) layout_grid: Option<Box<GridCache>>,
  #[cfg(feature = "fragmentation")]
  measured: bool,
  /// The pages laid out when its last fragment was placed, none while it has fragments to come
  /// or when the layout does not release.
  #[cfg(feature = "fragmentation")]
  pub(crate) ended_by: Option<NonZeroUsize>,
}

#[cfg(feature = "fragmentation")]
impl LayoutTree<'_> {
  /// Starts logging what the layout finishes with, for [`Self::release`] to free.
  pub(crate) fn start_releases(&mut self) {
    self.releases = Some(Releases::default());
  }

  /// Stamps what the page being laid out logs with `laid`, the pages laid out once it is.
  pub(crate) fn begin_page(&mut self, laid: usize) {
    if laid > 1 {
      self.work = Budget::layout(self.boxes.len());
    }
    if let Some(releases) = &mut self.releases {
      releases.begin_page(laid);
    }
  }

  /// Logs that `node`'s cached layouts are finished with, once the boxes that lay their children
  /// out again as they continue have ended.
  fn log_end(&mut self, node: BoxId) {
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
  pub(crate) fn log_items(&mut self, node: BoxId, fragment: usize) {
    if let Some(releases) = &mut self.releases {
      releases.push(Finished::Items { node, fragment });
    }
  }

  /// Notes whether the last fragment of `node` placed ends the box.
  pub(crate) fn note_end(&mut self, node: BoxId, ends: bool) {
    let Some(releases) = &self.releases else {
      return;
    };

    self.node_state_mut(node).ended_by = NonZeroUsize::new(releases.laid()).filter(|_| ends);
    if ends {
      self.log_end(node);
    }
  }

  /// Whether the box `node` ended in the first `pages` pages.
  pub(crate) fn ended_by(&self, node: BoxId, pages: usize) -> bool {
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
    for node in self.measured.drain(..) {
      let state = &mut self.nodes[usize::from(node)];
      state.measured = false;

      if !self.results.node(node).fragments.is_empty() || self.running.contains(&node) {
        continue;
      }
      state.cache.release_measures();
      if state.inline_data.can_release() {
        state.inline_data = InlineData::default();
      }
    }
  }

  /// Notes that `node` measured or prepared its inline items.
  pub(crate) fn note_measured(&mut self, node: BoxId) {
    if self.releases.is_some() {
      let state = self.node_state_mut(node);
      if !state.measured {
        state.measured = true;
        self.measured.push(node);
      }
    }
  }

  /// Runs `release_unplaced` once a batch of distinct boxes is noted, as one page can measure a whole table.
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
        self.table_columns.remove(&node);
        self.repeated_roots.remove(&node);
        for (laid, held) in releases.take_held(node) {
          self.release_finished(releases, laid, held);
        }
      }
    }
  }
}

impl<'r> LayoutTree<'r> {
  #[cfg(target_family = "wasm")]
  pub(in crate::layout) fn at_depth_limit(&mut self) -> bool {
    self.results.depth_exceeded |= self.running.len() + self.sizing_depth >= Self::MAX_LAYOUT_DEPTH;
    self.results.depth_exceeded
  }

  /// Open layout and intrinsic sizing calls share the WebAssembly engine stack.
  #[cfg(target_family = "wasm")]
  pub(in crate::layout) const MAX_LAYOUT_DEPTH: usize = 256;

  #[cfg(all(test, feature = "html", feature = "fragmentation"))]
  pub(in crate::layout) fn layout_calls(&self) -> u64 {
    Budget::layout(self.boxes.len()).remaining().unwrap() - self.work.remaining().unwrap()
  }

  /// Each container query pass gets its own tree. Each page can lay out the same ancestors.
  pub(in crate::layout) fn begin_layout_call(&mut self) -> bool {
    if self.work.spend(1).is_err() {
      self.results.work_exhausted = true;
    }
    !self.results.work_exhausted
  }

  /// The boxes `boxes` lists, none laid out yet.
  pub fn new(boxes: &'r Boxes) -> Self {
    let len = boxes.len();
    let mut nodes = Vec::new();
    let mut results = LayoutResults {
      work_exhausted: boxes.query_exhausted,
      ..LayoutResults::default()
    };

    nodes.resize_with(len, LayoutInput::default);
    results.nodes.resize_with(len, LayoutResultNode::default);
    Self {
      results,
      boxes,
      work: Budget::layout(len),
      nodes,
      table_columns: FxHashMap::default(),
      running: Vec::new(),
      #[cfg(feature = "fragmentation")]
      pending: PendingBoxes::default(),
      #[cfg(target_family = "wasm")]
      sizing_depth: 0,
      #[cfg(feature = "fragmentation")]
      repeated_roots: FxHashMap::default(),
      #[cfg(feature = "fragmentation")]
      releases: None,
      #[cfg(feature = "fragmentation")]
      measured: Vec::new(),
      #[cfg(all(test, feature = "fragmentation"))]
      positioned_offsets: 0,
      #[cfg(all(test, feature = "fragmentation"))]
      caption_measures: 0,
    }
  }

  /// Fails loudly in debug builds when `what` of `node` is read after it was released.
  #[cfg_attr(
    not(all(feature = "fragmentation", debug_assertions)),
    allow(unused_variables)
  )]
  fn assert_not_released(&self, node: BoxId, what: &str) {
    #[cfg(all(feature = "fragmentation", debug_assertions))]
    assert!(
      !self.node_state(node).cache.is_released(),
      "the {what} of {node:?} were read after they were released"
    );
  }

  /// The prepared items of the inline formatting context `node` establishes.
  pub(crate) fn inline_node_data(&mut self, node: BoxId) -> Rc<InlineNodeData<'r>> {
    self.assert_not_released(node, "inline items");
    #[cfg(feature = "fragmentation")]
    if !self.node_state(node).inline_data.can_release() {
      self.note_measured(node);
    }
    let inline_node = InlineNode::new(self.layout_box(node));

    self.node_state_mut(node).inline_data.prepare(inline_node)
  }

  /// Keeps the line that measures the cell with the items layout will use.
  pub(super) fn measure_cell_text(&mut self, node: BoxId) {
    let layout_box = self.layout_box(node);
    let style = self.layout_style(node);
    if !style.contains_inline_size()
      && !style.applies_layout_containment()
      && style.aspect_ratio.is_none()
      && layout_box.text_control.is_none()
    {
      self
        .node_state_mut(node)
        .inline_data
        .measure_line(InlineNode::new(layout_box));
    }
  }

  /// Lays out the whole tree in `available_space`, the initial containing block.
  pub fn compute_layout(&mut self, available_space: Size<AvailableSpace>) {
    let space = self.root_space(available_space);
    let definite = |available: AvailableSpace| match available {
      AvailableSpace::Definite(size) => LayoutUnit::from_float(size),
      AvailableSpace::MinContent | AvailableSpace::MaxContent => LayoutUnit::ZERO,
    };
    let (location, result) = if self.layout_style(BoxId::ROOT).is_out_of_flow() {
      // An out-of-flow root is positioned in the initial containing block.
      let initial_containing_block = ContainingBlock {
        origin: Point::new(LayoutUnit::ZERO, LayoutUnit::ZERO),
        size: available_space.map(definite),
      };

      self.lay_out_out_of_flow_box(
        &OutOfFlowCandidate::new(BoxId::ROOT, StaticPosition::default()),
        initial_containing_block,
        &space,
      )
    } else {
      let margins = margins_for(
        self.layout_style(BoxId::ROOT),
        space.percentage_resolution_inline_size,
        Direction::Ltr,
      );

      (
        Point::new(margins.inline_start, margins.block_start),
        self.layout(BoxId::ROOT, &space),
      )
    };

    self.place_child(BoxId::ROOT, 0, 0, location, &result);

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
        (BoxId::ROOT, 0),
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
    let margins = margins_for(self.layout_style(BoxId::ROOT), None, Direction::Ltr);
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
      .min_and_max_content_contribution(BoxId::ROOT, &space)
      .sizes;

    (sizes.min_size.to_float(), sizes.max_size.to_float())
  }

  /// Consumes the tree into immutable per-node layout results.
  pub(crate) fn into_results(self) -> LayoutResults {
    self.results
  }

  pub(in crate::layout) fn output(&self, node: BoxId) -> &LayoutResultNode {
    self.results.node(node)
  }

  pub(crate) fn node_state(&self, node: BoxId) -> &LayoutInput<'r> {
    &self.nodes[usize::from(node)]
  }

  pub(crate) fn node_state_mut(&mut self, node: BoxId) -> &mut LayoutInput<'r> {
    &mut self.nodes[usize::from(node)]
  }

  /// Blink's `LayoutBox::SetLayoutResult`: keeps `fragment` as `node`'s fragment
  /// `fragment_index`.
  pub(crate) fn set_fragment(&mut self, node: BoxId, fragment_index: usize, fragment: BoxFragment) {
    #[cfg(feature = "fragmentation")]
    let container = fragment.container_fragment_index;
    #[cfg(feature = "fragmentation")]
    if fragment_index == 1 && self.output(node).child_links.is_none() {
      let mut links = Box::<ChildLinks>::default();
      for child in self.results.children_of(self.boxes.get(node)) {
        for placed in &self.output(child.id).fragments {
          links.link(placed.container_fragment_index, child.id);
        }
      }
      self.results.node_mut(node).child_links = Some(links);
    }
    let fragments = &mut self.results.node_mut(node).fragments;

    #[cfg(feature = "fragmentation")]
    if fragment_index < fragments.len() {
      fragments[fragment_index] = fragment;
    } else {
      debug_assert_eq!(
        fragment_index,
        fragments.len(),
        "a fragment follows the one before it"
      );
      fragments.push(fragment);
      if fragment_index == 0 && self.layout_box(node).is_out_of_flow() {
        self.pending.placed(node);
      }
    }
    #[cfg(not(feature = "fragmentation"))]
    fragments.set(fragment_index, fragment);
    #[cfg(feature = "fragmentation")]
    self.link_child(node, container);
  }

  /// Logs that `child`'s box parent's fragment `container_fragment_index` holds it.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn link_child(&mut self, child: BoxId, container_fragment_index: usize) {
    if let Some(parent) = self.layout_box(child).layout_parent()
      && let Some(links) = &mut self.results.node_mut(parent.id).child_links
    {
      links.link(container_fragment_index, child);
    }
  }

  /// The box `node` numbers.
  pub(in crate::layout) fn layout_box(&self, node: BoxId) -> BoxRef<'r> {
    self.boxes.get(node)
  }

  /// The children `node` lays out, in layout order.
  pub(crate) fn child_nodes(&self, node: BoxId) -> &'r [BoxId] {
    self.layout_box(node).layout_children()
  }

  /// The style `node` lays out with.
  pub(crate) fn layout_style(&self, node: BoxId) -> &'r LayoutStyle {
    self.layout_box(node).layout_style()
  }

  /// The inline spans containing any of `boxes`, each once, by ID.
  pub(crate) fn inline_containers_of(&self, boxes: &[BoxId]) -> Vec<BoxRef<'r>> {
    let mut containers: Vec<BoxRef<'r>> = boxes
      .iter()
      .filter_map(|&child| self.layout_box(child).inline_container())
      .collect();

    containers.sort_unstable_by_key(|container| container.id);
    containers.dedup();
    containers
  }

  pub(in crate::layout) fn table_structure(&self, table: BoxId) -> Option<&'r Rc<TableStructure>> {
    self.assert_not_released(table, "table structure");
    self.layout_box(table).table()
  }

  pub(in crate::layout) fn table_column_constraints(
    &self,
    table: BoxId,
  ) -> Option<Rc<ColumnConstraints>> {
    self.assert_not_released(table, "column constraints");
    self.table_columns.get(&table).cloned()
  }

  pub(in crate::layout) fn set_table_column_constraints(
    &mut self,
    table: BoxId,
    columns: Rc<ColumnConstraints>,
  ) {
    self.table_columns.insert(table, columns);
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
