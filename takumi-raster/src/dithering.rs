use serde::{Deserialize, Serialize};

/// Gradient dithering for static image exports and raw buffers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum DitheringAlgorithm {
  /// Disable gradient dithering.
  #[default]
  None,
  /// Dither gradient fills with an ordered 8x8 Bayer pattern.
  OrderedBayer,
}
