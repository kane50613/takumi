use crate::style::impl_css_enum;

/// Defines how images should be scaled when rendered.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub enum ImageScalingAlgorithm {
  /// The image is scaled using Catmull-Rom interpolation.
  /// This is balanced for speed and quality.
  #[default]
  Auto,
  /// The image is scaled using Lanczos3 resampling.
  /// This provides high-quality scaling but may be slower.
  Smooth,
  /// The image is scaled using nearest neighbor interpolation,
  /// which is suitable for pixel art or images where sharp edges are desired.
  Pixelated,
}

impl_css_enum!(
  ImageScalingAlgorithm,
  "auto" | "optimizeQuality" => ImageScalingAlgorithm::Auto,
  "smooth" | "high-quality" => ImageScalingAlgorithm::Smooth,
  "pixelated" | "crisp-edges" | "optimizeSpeed" => ImageScalingAlgorithm::Pixelated
);

#[cfg(test)]
mod tests {
  use crate::style::{FromCssStr, ImageScalingAlgorithm};

  #[test]
  fn svg_and_css_names_pick_the_same_algorithm() {
    for (keyword, algorithm) in [
      ("optimizeQuality", ImageScalingAlgorithm::Auto),
      ("high-quality", ImageScalingAlgorithm::Smooth),
      ("crisp-edges", ImageScalingAlgorithm::Pixelated),
      ("optimizeSpeed", ImageScalingAlgorithm::Pixelated),
    ] {
      assert_eq!(ImageScalingAlgorithm::from_css_str(keyword), Ok(algorithm));
    }
  }
}
