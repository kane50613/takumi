//! Blink's `BlockLineClampData`: where `line-clamp` ends the content of a block container.

use std::rc::Rc;

use crate::{
  geometry::NodeId,
  layout::{
    block::layout::{BlockLayoutAlgorithm, InflowPosition},
    layout_result::{LayoutResult, LayoutStatus},
    length_utils::LengthResolver,
    line_clamp_data::{LineClampAncestorChain, LineClampData, LineClampState},
  },
  layout_unit::LayoutUnit,
  style::MaxLines,
};

#[derive(Debug, Clone, Default)]
pub(super) struct BlockLineClamp {
  pub(super) data: LineClampData,
  /// The position after the last line or box before the clamp point, once the box clamped.
  pub(super) position: Option<InflowPosition>,
  /// The lineless box laid out since the last line, while measuring.
  pub(super) last_layout_object: Option<NodeId>,
  /// The boxes from here up to the line-clamp container, while measuring.
  pub(super) ancestor_chain: Option<Rc<LineClampAncestorChain>>,
}

impl BlockLineClamp {
  pub(super) fn new(data: LineClampData) -> Self {
    Self {
      data,
      ..Self::default()
    }
  }

  /// Blink's `UpdateAfterLayout` for the box `child`, a new formatting context or not, or a line
  /// as `None`: laid out as `result`, it ends at `previous` in a box at `bfc_block_offset`. An
  /// error past the clamp block offset, to lay out again clamping before the child.
  pub(super) fn update_after_layout(
    &mut self,
    result: &LayoutResult,
    previous: &InflowPosition,
    (child, is_new_formatting_context): (Option<NodeId>, bool),
    bfc_block_offset: Option<LayoutUnit>,
  ) -> Result<(), LayoutStatus> {
    let data = &mut self.data;
    let mut lines_before = 0;

    if data.is_clamp_by_lines() || data.is_count_lines() {
      lines_before = data.lines_until_clamp;
      if !is_new_formatting_context && let Some(lines_until_clamp) = result.lines_until_clamp {
        data.lines_until_clamp = lines_until_clamp;
      }
      // A lineless box right after the clamp point is content after it.
      if data.is_clamp_by_lines()
        && child.is_some()
        && lines_before == 0
        && data.lines_until_clamp == 0
      {
        data.lines_until_clamp = -1;
      }
    }

    // A measuring box always has an ancestor chain.
    if data.is_measure_until_bfc_offset()
      && self.position.is_none()
      && let Some(ancestor_chain) = &mut self.ancestor_chain
    {
      // An empty child before the box's block offset resolves is no clamp point.
      let Some(bfc_block_offset) = bfc_block_offset else {
        return Ok(());
      };

      // Blink measures from the offset the box expected, which a later layout's cached hint
      // corrects to this resolved one.
      *ancestor_chain = ancestor_chain.at_bfc_offset(bfc_block_offset);
      if ancestor_chain.final_line_clamp_block_size(previous.block_offset, previous.margin_strut)
        > data.clamp_bfc_offset
      {
        data.lines_until_clamp = lines_before;
        return Err(LayoutStatus::NeedsLineClampRelayout);
      }
      if lines_before != data.lines_until_clamp && result.line_clamp_after_layout_object.is_none() {
        self.last_layout_object = None;
      } else if child.is_some() {
        self.last_layout_object = child;
      }
    }

    if data.is_past_clamp_point() && self.position.is_none() {
      self.position = Some(*previous);
    }
    // Once past the box to clamp after, the box clamps as if by lines.
    if data.state == LineClampState::ClampAfterLayoutObject
      && (result.lines_until_clamp.is_some_and(|lines| lines < 0)
        || data.clamp_after_layout_object == child)
    {
      data.state = LineClampState::ClampByLines;
      data.lines_until_clamp = -1;
      self.position = Some(*previous);
    }
    Ok(())
  }

  /// Takes the clamp point over from a child that went past the clamp block offset as `result`,
  /// as Blink's `PropagateClampAfterLayoutObject` does.
  pub(super) fn take_from_child(&mut self, result: &LayoutResult) {
    self.last_layout_object = result.line_clamp_after_layout_object.or_else(|| {
      self
        .last_layout_object
        .filter(|_| result.lines_until_clamp == Some(self.data.lines_until_clamp))
    });
    self.data.lines_until_clamp = result.lines_until_clamp.unwrap_or(0);
  }
}

impl BlockLayoutAlgorithm<'_, '_> {
  /// Blink's `ShouldRelayoutWithNoForcedTruncate`: no line followed the clamp line.
  pub(in crate::layout) fn clamp_hid_nothing(&self) -> bool {
    self.frame.space.is_new_formatting_context
      && self.clamp.position.is_some()
      && self.clamp.data.lines_until_clamp == 0
  }

  /// Blink's `HandleNonsuccessfulLayoutResult` for `kNeedsLineClampRelayout`: how the line-clamp
  /// container clamps where it measured, none inside of it.
  pub(super) fn measured_clamp(&self) -> Option<LineClampData> {
    let measured = &self.clamp.data;

    if !measured.is_measure_until_bfc_offset() {
      return Some(LineClampData::dont_clamp());
    }
    if !self.frame.space.is_new_formatting_context {
      return None;
    }
    // Blink's `RelayoutClampingAfterLayoutObject`.
    if let Some(node) = self.clamp.last_layout_object {
      return Some(LineClampData {
        state: LineClampState::ClampAfterLayoutObject,
        clamp_after_layout_object: Some(node),
        ..LineClampData::default()
      });
    }

    // Blink's `RelayoutClampingByLines`. Clamping by lines too, the lines counted down from the
    // `max-lines` count.
    let lines = match self.line_clamp().and_then(MaxLines::lines) {
      Some(lines) if measured.is_clamp_by_lines() => {
        i32::try_from(lines).unwrap_or(i32::MAX) - measured.lines_until_clamp
      }
      _ => measured.lines_until_clamp,
    };

    Some(LineClampData {
      state: LineClampState::ClampByLines,
      lines_until_clamp: lines.max(0),
      ..LineClampData::default()
    })
  }

  fn line_clamp(&self) -> Option<MaxLines> {
    let render_node = self.frame.tree.render_node(self.frame.node);

    render_node.context.style.line_clamp()
  }

  /// Blink's `BlockLineClampData::Setup`: the clamp a `line-clamp` sets, else the one the space
  /// passes down, with this box in the ancestor chain of a clamp by the block size.
  pub(super) fn set_up_clamp(&mut self) {
    let space = self.frame.space;
    let block_end = self.border_padding.block_end;
    let line_clamp = self.line_clamp();
    let clamp = &mut self.clamp;

    if line_clamp.is_none() {
      clamp.data = space.line_clamp_data;
    }
    // A relayout keeps the clamp it was given.
    let is_set_up = match line_clamp {
      Some(_) => clamp.data.is_line_clamp_context(),
      None => !clamp.data.is_measure_until_bfc_offset(),
    };

    if is_set_up {
      return;
    }

    let resolver = LengthResolver::new(space, self.frame.style);
    let block_sizes = resolver.initial_min_max_block_sizes(None);

    let Some(max_lines) = line_clamp else {
      // A clamp point in a box of a fixed block size would not shrink the container, but the
      // ancestors still count its lines. A measuring container always passes its ancestor chain.
      if self.available_size.block_size.is_some() || block_sizes.min_size == block_sizes.max_size {
        clamp.data.state = LineClampState::CountLines;
      } else if let Some(parent) = space.line_clamp_ancestor_chain.clone() {
        clamp.ancestor_chain = Some(Rc::new(LineClampAncestorChain::child(
          space.expected_bfc_block_offset(),
          block_end,
          resolver.margins_for_self().block_end,
          block_sizes,
          parent,
        )));
      }
      return;
    };

    // The border-box block size `auto` clamps at, none where it is unbounded.
    let clamp_bfc_offset = max_lines
      .has_auto()
      .then(|| {
        self
          .available_size
          .block_size
          .map_or(block_sizes.max_size, |block_size| {
            block_size + self.border_padding.block_sum()
          })
      })
      .filter(|&offset| self.available_size.block_size.is_some() || offset != LayoutUnit::MAX);

    clamp.data.lines_until_clamp = max_lines
      .lines()
      .map_or(0, |lines| i32::try_from(lines).unwrap_or(i32::MAX));

    let has_lines = clamp.data.lines_until_clamp != 0;

    if let Some(clamp_bfc_offset) = clamp_bfc_offset {
      clamp.data.state = if has_lines {
        LineClampState::ClampByLinesWithBfcOffset
      } else {
        LineClampState::MeasureLinesUntilBfcOffset
      };
      clamp.data.clamp_bfc_offset = clamp_bfc_offset;
      clamp.ancestor_chain = Some(Rc::new(LineClampAncestorChain::root(block_end)));
    } else if has_lines {
      clamp.data.state = LineClampState::ClampByLines;
    }
  }
}
