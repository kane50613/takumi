//! Work a render can ask for. Each allowance lasts as long as the work it measures.

use std::cell::Cell;

use crate::{
  diagnostics::{WarningKind, Warnings},
  resources::image::MAX_RASTER_PIXELS,
};

/// One picture can draw 64 full canvases, including filter samples and offscreen layers.
pub const DRAWN_PIXELS: u64 = 64 * MAX_RASTER_PIXELS;
/// Over three hours at the highest frame rate a format plays back.
pub const MAX_FRAMES: u64 = 1 << 20;
/// Every character of Bitcount Prop Double Ink, the most among the color fonts of Google Fonts,
/// draws about 52 million commands.
pub const COLOR_COMMANDS: u64 = 1 << 26;
/// The largest glyph of those fonts draws about 590,000 commands, including its clips.
pub const GLYPH_COMMANDS: u64 = 1 << 20;
/// As much text as one CSS variable may supply, shared by all pseudo-elements.
pub const GENERATED_TEXT_BYTES: u64 = 2 << 20;
/// Each element copies the lists of its style, such as `box-shadow`, as soon as one property beside
/// them differs.
pub const STYLE_LIST_BYTES: u64 = 256 << 20;
/// Each nested selector can repeat the whole parent for every `&`.
pub const SELECTOR_PARTS: u64 = 1 << 14;
/// Count every instance expanded by `use`, including those in nested images.
pub const SVG_INSTANCES: u64 = 100_000;
/// A resource can paint all its operations and path commands again at each reference.
pub const SVG_PAINTED: u64 = 4_000_000;
/// Embedded images share room for 32 MiB of payload, including GIF frames as RGBA.
pub const SVG_IMAGE_BYTES: u64 = 32 << 20;
/// Text repeated through SVG references shares a quarter MiB of shaping input.
pub const SVG_TEXT_BYTES: u64 = 1 << 18;

/// An operation asked for more than the remaining allowance.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Exhausted;

impl Exhausted {
  /// Reports a recoverable limit once per call, including on cache hits.
  pub fn warn(self, warnings: &Warnings, subject: &'static str) {
    warnings.push_once(subject, || WarningKind::DroppedValue {
      message: format!("left out content because it exceeded the limit on {subject}."),
    });
  }
}

/// One allowance shared by the consumers of the same work. An exact fit still succeeds.
#[derive(Debug)]
pub struct Budget(Cell<Option<u64>>);

impl Budget {
  /// Starts with `limit` units of work.
  pub const fn new(limit: u64) -> Self {
    Self(Cell::new(Some(limit)))
  }

  /// One layout pass or one page. Each page can lay out the same ancestors.
  pub fn layout(boxes: usize) -> Self {
    Self::new(10_000 + 4_096 * boxes as u64)
  }

  /// Debits `amount`. After the first failure even a zero-cost operation fails.
  #[must_use = "stop the work or report the exhausted allowance"]
  pub fn spend(&self, amount: u64) -> Result<(), Exhausted> {
    let left = self.0.get().and_then(|left| left.checked_sub(amount));

    self.0.set(left);
    left.map(|_| ()).ok_or(Exhausted)
  }

  /// The work still available, or an error if an operation already failed.
  pub fn remaining(&self) -> Result<u64, Exhausted> {
    self.0.get().ok_or(Exhausted)
  }

  /// Whether any operation failed, including one in a nested drawing.
  pub fn exhausted(&self) -> bool {
    self.0.get().is_none()
  }
}

#[cfg(test)]
mod tests {
  use super::{Budget, Exhausted};

  #[test]
  fn an_exact_fit_succeeds_and_an_overrun_stops_even_free_work() {
    let budget = Budget::new(3);

    assert_eq!(budget.spend(3), Ok(()));
    assert_eq!(budget.spend(0), Ok(()));
    assert_eq!(budget.spend(1), Err(Exhausted));
    assert_eq!(budget.spend(0), Err(Exhausted));
    assert_eq!(budget.remaining(), Err(Exhausted));

    let budget = Budget::new(3);

    assert_eq!(budget.spend(4), Err(Exhausted));
    assert_eq!(budget.spend(1), Err(Exhausted));
  }
}
