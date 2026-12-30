//! The boxes of a render tree that no page has laid out yet and whose paint an earlier page can
//! still receive.

use crate::layout::tree::BoxId;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::layout::{paint_reach::PaintReach, tree::LayoutTree};

/// What a paged layout has yet to reach, as [`PaintReach`] lists it before any page is laid out.
pub(crate) struct PendingBoxes {
  /// The boxes no bound covers, until they and what they hold are laid out.
  unbounded: FxHashSet<BoxId>,
  /// The out-of-flow boxes no page has laid out, each painting from its containing block's first
  /// page.
  positioned: FxHashMap<BoxId, Option<BoxId>>,
  /// The blocks that contain a box of [`Self::positioned`].
  containing_blocks: FxHashSet<BoxId>,
  /// Whether a pending box paints from the first page.
  pins_every_page: bool,
}

impl PendingBoxes {
  pub(crate) fn new(reach: &PaintReach) -> Self {
    let mut pending = Self {
      unbounded: reach.unbounded.iter().copied().collect(),
      positioned: reach
        .positioned
        .iter()
        .map(|positioned| (positioned.id, positioned.containing_block))
        .collect(),
      containing_blocks: FxHashSet::default(),
      pins_every_page: false,
    };

    pending.summarize();
    pending
  }

  pub(crate) fn pins_every_page(&self) -> bool {
    self.pins_every_page
  }

  /// Whether the block `id` contains a pending out-of-flow box.
  pub(crate) fn is_containing_block(&self, id: BoxId) -> bool {
    self.containing_blocks.contains(&id)
  }

  pub(crate) fn has_unbounded(&self) -> bool {
    !self.unbounded.is_empty()
  }

  /// Drops the boxes `tree` has laid out, an unbounded one once it is not in `open`, the boxes with
  /// fragments still to come.
  pub(crate) fn update(&mut self, tree: &LayoutTree<'_>, open: Option<&FxHashSet<BoxId>>) {
    if self.unbounded.is_empty() && self.positioned.is_empty() {
      return;
    }

    let view = &tree.results;
    self.positioned.retain(|&node, _| !view.is_laid_out(node));
    if let Some(open) = open {
      self
        .unbounded
        .retain(|node| !view.is_laid_out(*node) || open.contains(node));
    }
    self.summarize();
  }

  fn summarize(&mut self) {
    self.containing_blocks = self.positioned.values().flatten().copied().collect();
    self.pins_every_page =
      !self.unbounded.is_empty() || self.positioned.values().any(Option::is_none);
  }
}
