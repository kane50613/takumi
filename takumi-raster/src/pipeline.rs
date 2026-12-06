//! Skia's two raster pipelines, whose stages share their formulas but not how `mad` rounds.

use crate::fused_mul_add;
use takumi_core::style::Affine;

/// Which of Skia's raster pipelines runs a draw: the 8-bit `lowp` stages or the float `highp` ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pipeline {
  Lowp,
  Highp,
}

impl Pipeline {
  /// `mad`: `f * m + a`. `highp`'s fuses the multiply and add, as Skia's NEON and AVX2 stages do,
  /// and every platform follows them. `lowp`'s rounds the product first, since Chromium builds
  /// Skia with `-ffp-contract=off`.
  #[inline(always)]
  pub(crate) fn mad(self, f: f32, m: f32, a: f32) -> f32 {
    match self {
      Self::Lowp => f * m + a,
      Self::Highp => fused_mul_add(f, m, a),
    }
  }

  /// `matrix_2x3`: `(x, y)` under `matrix`. `matrix_translate` and `matrix_scale_translate` give
  /// the same results for the matrices they take.
  #[inline(always)]
  pub(crate) fn map_point(self, matrix: &Affine, x: f32, y: f32) -> (f32, f32) {
    (
      self.mad(x, matrix.a, self.mad(y, matrix.c, matrix.x)),
      self.mad(x, matrix.b, self.mad(y, matrix.d, matrix.y)),
    )
  }
}
