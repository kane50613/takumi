//! What one picture may draw, since a few bytes of nested layers, filters or patterns can ask for
//! any number of pixels.

use std::cell::Cell;

use takumi_core::{
  geometry::Size,
  resources::image::{ImageError, MAX_RASTER_PIXELS},
};

/// The pixels one picture may draw, takumi's own limit.
const MAX_DRAWN_PIXELS: u64 = 32 * MAX_RASTER_PIXELS;

pub(crate) fn area(size: Size<u32>) -> u64 {
  u64::from(size.width) * u64::from(size.height)
}

/// The pixels a picture has left to draw, none once it asked for more.
pub(crate) struct PixelBudget(Cell<Option<u64>>);

impl Default for PixelBudget {
  fn default() -> Self {
    Self::new(MAX_DRAWN_PIXELS)
  }
}

impl PixelBudget {
  pub(crate) fn new(pixels: u64) -> Self {
    Self(Cell::new(Some(pixels)))
  }

  /// Takes `pixels`. Once they do not fit, nothing after them does.
  pub(crate) fn spend(&self, pixels: u64) -> Result<(), ImageError> {
    let left = self.0.get().and_then(|left| left.checked_sub(pixels));

    self.0.set(left);
    left.map(|_| ()).ok_or(ImageError::TooManyPixels)
  }
}
