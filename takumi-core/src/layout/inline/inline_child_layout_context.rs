//! Blink's [`InlineChildLayoutContext`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/inline/inline_child_layout_context.cc),
//! without fragment items.

use super::inline_break_token::InlineBreakToken;
use super::{
  inline_box_state::InlineBoxState, score_line_breaker::ScoreLineBreakContext,
  text_fit_utils::ParagraphScale,
};
use crate::layout_unit::LayoutUnit;

/// Blink's `InlineChildLayoutContext`: what one line's layout leaves for the next.
#[derive(Clone, Default)]
pub(crate) struct InlineChildLayoutContext<'c> {
  pub(crate) next_break_token: Option<InlineBreakToken>,
  pub(crate) open_boxes: Vec<InlineBoxState<'c>>,
  /// The item the box states end at.
  pub(crate) item_index: usize,
  /// The width `text-wrap: balance` breaks the lines at.
  pub(crate) balanced_available_width: Option<LayoutUnit>,
  /// For `text-wrap: pretty` and `balance`, unless the content disables scoring.
  pub(crate) score_line_break_context: Option<ScoreLineBreakContext>,
  /// Blink's `IsMeasuringScale`: whether the lines lay out to measure a `text-fit` scale.
  pub(crate) is_measuring_scale: bool,
  /// Blink's `MeasuredScale`: the scale every line of a consistent `text-fit` takes.
  pub(crate) measured_scale: ParagraphScale,
  /// Blink's `ParallelFlowBreakTokens`: where the floats and blocks-in-inline of the last line
  /// that a page broke resume.
  #[cfg(feature = "fragmentation")]
  pub(crate) parallel_flow_break_tokens: Vec<InlineBreakToken>,
}

impl<'c> InlineChildLayoutContext<'c> {
  /// Blink's `EnableMeasuringModeIfNecessary`: measures without a paragraph scale, and applies
  /// one when given.
  pub(crate) fn enable_measuring_mode_if_necessary(
    &mut self,
    paragraph_scale: Option<ParagraphScale>,
  ) {
    match paragraph_scale {
      Some(paragraph_scale) => {
        debug_assert!(!self.is_measuring_scale);
        debug_assert!(paragraph_scale.scale > 0.0);

        self.measured_scale = paragraph_scale;
      }
      None => self.is_measuring_scale = true,
    }
  }

  /// Whether `open_boxes` holds the boxes around `item_index`.
  pub(crate) fn has_open_boxes_at(&self, item_index: usize) -> bool {
    !self.open_boxes.is_empty() && self.item_index == item_index
  }
}
