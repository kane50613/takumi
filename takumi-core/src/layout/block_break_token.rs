//! Blink's [`BlockBreakToken`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/block_break_token.h),
//! for pages alone: no column spanners.

use std::rc::Rc;

use crate::{
  geometry::Point,
  layout::{
    break_token::BreakToken, break_token_algorithm_data::BreakTokenAlgorithmData,
    layout_result::StaticPosition, tree::BoxId,
  },
  layout_unit::LayoutUnit,
};

/// Blink's `BlockBreakToken`: where a box resumes in the next fragmentainer.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct BlockBreakToken {
  pub(crate) node: BoxId,
  /// Blink's `ConsumedBlockSize`: the block size the box's earlier fragments took.
  pub(crate) consumed_block_size: LayoutUnit,
  /// Blink's `SequenceNumber`: the fragment's index, undefined for a break before the box.
  pub(crate) sequence_number: u32,
  /// Blink's `MonolithicOverflow`: how far monolithic content overflowed the page.
  pub(crate) monolithic_overflow: LayoutUnit,
  /// Blink's `IsBreakBefore`: the box made no fragment before the break.
  pub(crate) is_break_before: bool,
  pub(crate) is_forced_break: bool,
  /// Blink's `IsRepeated`: the box repeats, as a table header or footer does on each page.
  pub(crate) is_repeated: bool,
  /// Blink's `IsAtBlockEnd`: layout was past the block-end border edge, so only overflow
  /// resumes.
  pub(crate) is_at_block_end: bool,
  /// Whether the box broke only to resume out-of-flow boxes past its in-flow content. Takumi's
  /// own, Blink has no such token.
  pub(crate) breaks_for_out_of_flow_alone: bool,
  /// Blink's `HasSeenAllChildren`: every child finished or has a break token.
  pub(crate) has_seen_all_children: bool,
  /// Blink's `HasUnpositionedListMarker`: the list item's outside marker waits for a later page.
  pub(crate) has_unpositioned_list_marker: bool,
  /// Blink's `ChildBreakTokens`: where each child laid out so far resumes.
  pub(crate) child_break_tokens: Vec<BreakToken>,
  /// Blink's `TokenData`: what the box's algorithm resumes from.
  pub(crate) algorithm_data: Option<BreakTokenAlgorithmData>,
  /// Out-of-flow children whose first fragment is still ahead.
  pub(crate) pending_oof: Option<Rc<PendingOutOfFlow>>,
  /// Placement order in the containing block, if this token resumes a positioned box.
  pub(crate) oof_order: Option<usize>,
  /// Blink's `OofInlineStartOffset` and `OofBlockStartOffset`: where in the next fragment's border
  /// box an out-of-flow box resumes.
  pub(crate) oof_start_offset: Point<LayoutUnit>,
  /// The static position of an out-of-flow box its containing block holds back until its last
  /// fragment. Takumi's own, Blink has no such token.
  pub(crate) held_static_position: Option<StaticPosition>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct OutOfFlowStart {
  pub(crate) node: BoxId,
  pub(crate) offset: Point<LayoutUnit>,
  pub(crate) order: usize,
}

/// Starts found together, in block offset order. A page advances only the head.
#[derive(Debug, Clone, PartialEq)]
struct Starts {
  boxes: Rc<[OutOfFlowStart]>,
  first: usize,
  /// Distance from the run’s original page start to the current page start.
  consumed: LayoutUnit,
  /// Earliest start on this page after monolithic content from previous pages.
  overflow: LayoutUnit,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct PendingOutOfFlow {
  runs: Vec<Starts>,
  /// First unused placement order among this containing block’s positioned children.
  pub(crate) next_order: usize,
}

impl PendingOutOfFlow {
  pub(crate) fn add(&mut self, mut starts: Vec<OutOfFlowStart>) {
    if starts.is_empty() {
      return;
    }
    // Runs shrink geometrically so a new group does not copy every earlier child.
    while let Some(run) = self
      .runs
      .pop_if(|run| run.boxes.len() - run.first <= starts.len() * 2)
    {
      starts.extend(
        run.boxes[run.first..]
          .iter()
          .map(|start| run.relative(*start)),
      );
    }
    starts.sort_unstable_by_key(|start| (start.offset.y, start.order));
    self.runs.push(Starts {
      boxes: starts.into(),
      first: 0,
      consumed: LayoutUnit::ZERO,
      overflow: LayoutUnit::ZERO,
    });
  }

  /// All remaining starts shift by the same distance, so only the run’s origin moves.
  pub(crate) fn advance(
    &mut self,
    page_offset: LayoutUnit,
    space: LayoutUnit,
    overflow: LayoutUnit,
    mut ready: impl FnMut(OutOfFlowStart),
  ) -> bool {
    self.runs.retain_mut(|run| {
      run.overflow = run.overflow.max(overflow);
      while let Some(start) = run.boxes.get(run.first) {
        let start = run.relative(*start);
        if start.offset.y - page_offset > space {
          break;
        }
        ready(start);
        run.first += 1;
      }
      run.consumed += page_offset + space;
      run.overflow = (run.overflow - page_offset - space).clamp_negative_to_zero();
      run.first < run.boxes.len()
    });
    !self.runs.is_empty()
  }
}

impl Starts {
  fn relative(&self, mut start: OutOfFlowStart) -> OutOfFlowStart {
    start.offset.y = (start.offset.y - self.consumed).max(self.overflow);
    start
  }
}

impl BlockBreakToken {
  /// How far the furthest resumed box pushes a child past its monolithic overflow, or zero.
  pub(crate) fn monolithic_overflow_pushed_inside(&self) -> LayoutUnit {
    self
      .child_break_tokens
      .iter()
      .filter_map(|child| match child {
        BreakToken::Block(child) => {
          let pushed = if self.monolithic_overflow == LayoutUnit::ZERO {
            child.monolithic_overflow
          } else {
            LayoutUnit::ZERO
          };

          Some(pushed.max(child.monolithic_overflow_pushed_inside()))
        }
        BreakToken::Inline(_) => None,
      })
      .max()
      .unwrap_or(LayoutUnit::ZERO)
  }

  /// The boxes it resumes inside it, a block in an inline among them through the break token of
  /// its line, as Blink's `InlineBreakToken::GetBlockBreakToken` carries it.
  pub(crate) fn child_block_break_tokens(&self) -> impl Iterator<Item = &Self> {
    self
      .child_break_tokens
      .iter()
      .filter_map(|child| match child {
        BreakToken::Block(child) => Some(&**child),
        BreakToken::Inline(line) => line.block_break_token.as_deref(),
      })
  }

  /// Whether the break, or one inside a box it resumes, is forced.
  pub(crate) fn has_forced_break(&self) -> bool {
    self.is_forced_break
      || self.child_break_tokens.iter().any(|child| match child {
        BreakToken::Block(token) => token.has_forced_break(),
        BreakToken::Inline(_) => false,
      })
  }

  /// A break inside `node`, which made its first fragment.
  pub(crate) fn new(node: BoxId) -> Self {
    Self {
      node,
      consumed_block_size: LayoutUnit::ZERO,
      sequence_number: 0,
      monolithic_overflow: LayoutUnit::ZERO,
      is_break_before: false,
      is_forced_break: false,
      is_repeated: false,
      is_at_block_end: false,
      breaks_for_out_of_flow_alone: false,
      has_seen_all_children: false,
      has_unpositioned_list_marker: false,
      child_break_tokens: Vec::new(),
      algorithm_data: None,
      pending_oof: None,
      oof_order: None,
      oof_start_offset: Point::default(),
      held_static_position: None,
    }
  }

  /// Blink's `CreateRepeated`: where `node` repeats after its fragment `sequence_number`.
  pub(crate) fn repeated(node: BoxId, sequence_number: u32) -> Self {
    Self {
      sequence_number,
      is_repeated: true,
      ..Self::new(node)
    }
  }

  /// Blink's `CreateBreakBefore`: a break before `node`, which made no fragment yet.
  pub(crate) fn break_before(node: BoxId, is_forced_break: bool) -> Self {
    Self {
      is_break_before: true,
      is_forced_break,
      ..Self::new(node)
    }
  }
}

#[cfg(test)]
mod tests {
  use crate::layout::tree::BoxId;

  use super::BlockBreakToken;
  use crate::{layout::break_token::BreakToken, layout_unit::LayoutUnit};

  fn token(node: usize, overflow: i32, children: Vec<BlockBreakToken>) -> BlockBreakToken {
    BlockBreakToken {
      monolithic_overflow: LayoutUnit::from_int(overflow),
      child_break_tokens: children.into_iter().map(BreakToken::from).collect(),
      ..BlockBreakToken::break_before(BoxId::new(node), false)
    }
  }

  #[test]
  fn the_push_inside_comes_from_a_box_without_overflow_of_its_own() {
    // A box with no overflow pushes its child by 5, below the root's 20.
    let root = token(0, 20, vec![token(1, 0, vec![token(2, 5, vec![])])]);

    assert_eq!(
      root.monolithic_overflow_pushed_inside(),
      LayoutUnit::from_int(5)
    );

    // Every box records the overflow, so nothing inside pushes.
    let root = token(0, 20, vec![token(1, 20, vec![token(2, 0, vec![])])]);

    assert_eq!(root.monolithic_overflow_pushed_inside(), LayoutUnit::ZERO);
  }
}
