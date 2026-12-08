//! The stages of Skia's raster pipeline that gradients and images share.

use takumi_core::style::Affine;

/// `matrix_2x3`: `(x, y)` under `matrix`. `matrix_translate` and `matrix_scale_translate` give the
/// same results for the matrices they take. Each `mad` rounds its product first, as Chromium's
/// SSE and WebAssembly builds do. Its NEON and AVX2 builds fuse them.
#[inline(always)]
pub(crate) fn map_point(matrix: &Affine, x: f32, y: f32) -> (f32, f32) {
  (
    x * matrix.a + (y * matrix.c + matrix.x),
    x * matrix.b + (y * matrix.d + matrix.y),
  )
}
