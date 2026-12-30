//! The boxes of a render tree that no page has laid out yet and whose paint an earlier page can
//! still receive.

use crate::layout::tree::BoxId;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::layout::{paint_reach::PaintReach, tree::LayoutResults};

/// What a paged layout has yet to reach, as [`PaintReach`] lists it before any page is laid out.
#[derive(Default)]
pub(crate) struct PendingBoxes {
  /// The boxes no bound covers, until they and what they hold are laid out.
  unbounded: FxHashSet<BoxId>,
  /// The out-of-flow boxes no page has laid out, each painting from its containing block's first
  /// page.
  positioned: FxHashMap<BoxId, Option<BoxId>>,
  /// The blocks that contain a box of [`Self::positioned`].
  containing_blocks: FxHashMap<Option<BoxId>, usize>,
}

impl PendingBoxes {
  pub(crate) fn new(reach: &PaintReach) -> Self {
    let mut pending = Self {
      unbounded: reach.unbounded.iter().copied().collect(),
      ..Self::default()
    };
    for positioned in &reach.positioned {
      pending
        .positioned
        .insert(positioned.id, positioned.containing_block);
      *pending
        .containing_blocks
        .entry(positioned.containing_block)
        .or_default() += 1;
    }
    pending
  }

  pub(crate) fn pins_every_page(&self) -> bool {
    !self.unbounded.is_empty() || self.containing_blocks.contains_key(&None)
  }

  /// Whether the block `id` contains a pending out-of-flow box.
  pub(crate) fn is_containing_block(&self, id: BoxId) -> bool {
    self.containing_blocks.contains_key(&Some(id))
  }

  pub(crate) fn has_unbounded(&self) -> bool {
    !self.unbounded.is_empty()
  }

  /// A positioned box stops holding its containing block open at its first fragment.
  pub(crate) fn placed(&mut self, node: BoxId) {
    if let Some(block) = self.positioned.remove(&node)
      && let Some(count) = self.containing_blocks.get_mut(&block)
    {
      *count -= 1;
      if *count == 0 {
        self.containing_blocks.remove(&block);
      }
    }
  }

  pub(crate) fn update(&mut self, view: &LayoutResults, open: Option<&FxHashSet<BoxId>>) {
    if let Some(open) = open {
      self
        .unbounded
        .retain(|node| !view.is_laid_out(*node) || open.contains(node));
    }
  }
}
