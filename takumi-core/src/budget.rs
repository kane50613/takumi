//! Work a render can ask for. Each allowance lasts as long as the work it measures.

use std::cell::Cell;

use crate::{
  diagnostics::{WarningKind, Warnings},
  resources::image::MAX_RASTER_PIXELS,
};

/// One picture can repaint a full canvas through 32 layers of filters and patterns.
pub const DRAWN_PIXELS: u64 = 32 * MAX_RASTER_PIXELS;
/// Over three hours at the highest frame rate a format plays back.
pub const MAX_FRAMES: u64 = 1 << 20;
/// Every character of Bitcount Prop Double Ink, the most among the color fonts of Google Fonts,
/// draws about 52 million commands.
pub const COLOR_COMMANDS: u64 = 1 << 26;
/// The largest glyph of those fonts draws about 590,000 commands, including its clips.
pub const GLYPH_COMMANDS: u64 = 1 << 20;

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
