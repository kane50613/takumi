//! The `SkMatrix` queries raster draws with.

use takumi_core::{
  geometry::{Point, Rect},
  style::Affine,
};

/// `SkDraw::computeConservativeLocalClipBounds` in Skia's `src/core/SkDrawBase.cpp`: what
/// `transform` maps into `clip`, a pixel wider for anti-aliasing. None where it cannot be inverted.
pub(crate) fn local_clip(transform: Affine, clip: Rect<f32>) -> Option<Rect<f32>> {
  Rect::from_ltrb(
    clip.left - 1.0,
    clip.top - 1.0,
    clip.right + 1.0,
    clip.bottom + 1.0,
  )?
  .transformed(transform.skia_invert()?)
}

/// `SkMatrix::mapRect` for a transform that `SkMatrix::rectStaysRect`: `rect` under `transform`,
/// none where the transform rotates or skews it off the axes.
pub(crate) fn map_rect(transform: Affine, rect: Rect<f32>) -> Option<Rect<f32>> {
  if !(transform.b == 0.0 && transform.c == 0.0 || transform.a == 0.0 && transform.d == 0.0) {
    return None;
  }

  let (x0, y0) = transform.transform_point(rect.left, rect.top);
  let (x1, y1) = transform.transform_point(rect.right, rect.bottom);

  Some(Rect {
    left: x0.min(x1),
    right: x0.max(x1),
    top: y0.min(y1),
    bottom: y0.max(y1),
  })
}

/// `SkMatrixPriv::ComputeResScaleForStroking`: how finely a stroke drawn under `transform` is
/// approximated, the longer of its columns.
pub(crate) fn resolution_scale(transform: Affine) -> f32 {
  let sx = Point::new(transform.a, transform.b).length();
  let sy = Point::new(transform.c, transform.d).length();

  if sx.is_finite() && sy.is_finite() {
    let scale = sx.max(sy);

    if scale > 0.0 {
      return scale;
    }
  }

  1.0
}
