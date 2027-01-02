//! What one picture may draw, since a few bytes of nested layers, filters or patterns can ask for
//! any number of pixels.

use takumi_core::{
  budget::{Budget, DRAWN_PIXELS},
  geometry::Size,
  resources::image::ImageError,
};

pub(crate) fn area(size: Size<u32>) -> u64 {
  u64::from(size.width) * u64::from(size.height)
}

/// The pixels a picture has left to draw, none once it asked for more.
pub(crate) struct PixelBudget(pub(crate) Budget);

impl Default for PixelBudget {
  fn default() -> Self {
    Self::new(DRAWN_PIXELS)
  }
}

impl PixelBudget {
  pub(crate) fn new(pixels: u64) -> Self {
    Self(Budget::new(pixels))
  }

  /// Takes `pixels`. Once they do not fit, nothing after them does.
  pub(crate) fn spend(&self, pixels: u64) -> Result<(), ImageError> {
    self.0.spend(pixels).map_err(|_| ImageError::TooManyPixels)
  }
}
