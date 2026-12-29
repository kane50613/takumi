//! The layout data a streamed layout frees once the pages it sat on are drawn. The source tree and
//! the tree of boxes stay for the whole render.

use std::collections::VecDeque;

use rustc_hash::FxHashMap;

use crate::geometry::NodeId;

/// What layout has stopped reading.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Finished {
  /// The cached layouts of the box's fragments before `fragment`, which are never resumed again.
  LayoutsBefore { node: NodeId, fragment: usize },
  /// The box has no fragments to come, so it keeps no layout or intrinsic size.
  Ended(NodeId),
  /// The fragment items of the box's fragment, which the page it sits on has painted.
  Items { node: NodeId, fragment: usize },
}

/// What a streamed layout frees, by the page count that made it free.
#[derive(Default)]
pub(crate) struct Releases {
  /// The pages laid out once the page being laid out is, which stamps what the page logs.
  laid: usize,
  log: VecDeque<(usize, Finished)>,
  /// By box, what waits for it to end.
  held: FxHashMap<NodeId, Vec<(usize, Finished)>>,
}

impl Releases {
  /// Stamps what is logged from now with `laid`, the pages laid out once this one is.
  pub(crate) fn begin_page(&mut self, laid: usize) {
    self.laid = laid;
  }

  /// The stamp of what is logged now.
  pub(crate) fn laid(&self) -> usize {
    self.laid
  }

  pub(crate) fn push(&mut self, finished: Finished) {
    self.log.push_back((self.laid, finished));
  }

  /// Logs `finished`, which waits for `holder` to end.
  pub(crate) fn push_until_ended(&mut self, holder: NodeId, finished: Finished) {
    self
      .held
      .entry(holder)
      .or_default()
      .push((self.laid, finished));
  }

  /// The next entry that waits for no page after `pages`.
  pub(crate) fn pop_up_to(&mut self, pages: usize) -> Option<(usize, Finished)> {
    if self.log.front()?.0 > pages {
      return None;
    }
    self.log.pop_front()
  }

  /// What waited for `holder` to end.
  pub(crate) fn take_held(&mut self, holder: NodeId) -> Vec<(usize, Finished)> {
    self.held.remove(&holder).unwrap_or_default()
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn a_committed_page_releases_its_items_once() {
    let mut releases = Releases::default();
    let item = Finished::Items {
      node: NodeId::new(2),
      fragment: 0,
    };
    releases.begin_page(1);
    releases.push(item);
    releases.begin_page(2);
    releases.push(Finished::Ended(NodeId::ROOT));
    assert_eq!(releases.pop_up_to(1), Some((1, item)));
    assert_eq!(releases.pop_up_to(1), None);
    assert_eq!(
      releases.pop_up_to(2),
      Some((2, Finished::Ended(NodeId::ROOT)))
    );
  }
}
