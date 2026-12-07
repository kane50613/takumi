//! Skia's
//! [`SkImageFilters::DropShadow`](https://skia.googlesource.com/skia/+/refs/heads/main/src/effects/imagefilters/SkDropShadowImageFilter.cpp)
//! as Blink builds it for `filter: drop-shadow()` and `<feDropShadow>`.

use takumi_core::{
  blur::ImageBlur,
  geometry::{Point, Rect},
  style::math::mul_div_255,
};

use crate::blend::composite_premultiplied_over;

/// Offsets beyond this put the whole shadow outside any pixmap, so larger ones are cut to it.
const OFFSET_LIMIT: i64 = i32::MAX as i64;

/// The drop shadow image filter graph on the raster pipeline: the input blurred
/// (`SkImageFilters::Blur`), its alpha filled with a colour (`SkColorFilters::Blend` in
/// `kSrcIn`), moved by `offset`, and merged under the input.
///
/// Approximate: the offset is in whole pixels, as cc floors a CSS `drop-shadow()` offset, where
/// Skia moves a fractional `<feDropShadow>` offset with bilinear filtering.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DropShadow {
  blur: Option<ImageBlur>,
  offset: Point<i64>,
  /// The colour premultiplied in lowp `uniform_color`'s bytes.
  color: [u8; 4],
}

impl DropShadow {
  /// A shadow of `color`, straight and in `0..=1`, blurred by `sigma` and moved by `offset`.
  pub(crate) fn new(sigma: Point<f32>, offset: Point<i64>, color: [f32; 4]) -> Self {
    let [red, green, blue, alpha] = color;

    Self {
      blur: ImageBlur::new(sigma),
      offset: Point {
        x: offset.x.clamp(-OFFSET_LIMIT, OFFSET_LIMIT),
        y: offset.y.clamp(-OFFSET_LIMIT, OFFSET_LIMIT),
      },
      // `SkRasterPipeline::appendConstantColor`
      color: [red * alpha, green * alpha, blue * alpha, alpha]
        .map(|channel| (channel * 255.0 + 0.5) as u8),
    }
  }

  /// `SkImageFilters::DropShadowOnly`: the shadow `alpha`, `width` × `height`, casts over the
  /// same pixels, row by row.
  pub(crate) fn cast(&self, alpha: &[[u8; 1]], width: usize, height: usize) -> Vec<[u8; 4]> {
    let Point { x, y } = self.offset;
    let region = Rect {
      left: -x,
      right: width as i64 - x,
      top: -y,
      bottom: height as i64 - y,
    };
    let moved = match self.blur {
      Some(blur) => blur.blur_region(alpha, width, height, region),
      None => moved(alpha, width, height, self.offset),
    };

    moved
      .unwrap_or_default()
      .into_iter()
      .map(|[alpha]| self.color.map(|channel| mul_div_255(channel, alpha)))
      .collect()
  }

  /// `SkImageFilters::DropShadow` of `pixels`, `width` × `height`, in place: the shadow they cast,
  /// with them drawn over it.
  pub(crate) fn apply(&self, pixels: &mut [[u8; 4]], width: usize, height: usize) {
    let alpha: Vec<[u8; 1]> = pixels.iter().map(|pixel| [pixel[3]]).collect();

    for (pixel, mut shadow) in pixels.iter_mut().zip(self.cast(&alpha, width, height)) {
      composite_premultiplied_over(&mut shadow, *pixel);
      *pixel = shadow;
    }
  }
}

/// `alpha`, `width` × `height`, moved by `offset` over the same pixels, transparent where it
/// leaves them, or none when `alpha` is not that size.
fn moved(
  alpha: &[[u8; 1]],
  width: usize,
  height: usize,
  offset: Point<i64>,
) -> Option<Vec<[u8; 1]>> {
  if width.checked_mul(height) != Some(alpha.len()) {
    return None;
  }

  let mut out = vec![[0]; alpha.len()];
  let source =
    |at: usize, by: i64, len: usize| usize::try_from(at as i64 - by).ok().filter(|&at| at < len);

  for (y, row) in out.chunks_exact_mut(width.max(1)).enumerate() {
    let Some(source_y) = source(y, offset.y, height) else {
      continue;
    };

    for (x, pixel) in row.iter_mut().enumerate() {
      if let Some(source_x) = source(x, offset.x, width) {
        *pixel = alpha[source_y * width + source_x];
      }
    }
  }

  Some(out)
}

#[cfg(test)]
mod tests {
  use takumi_core::geometry::Point;

  use super::DropShadow;

  // Expected values follow Skia's graph by hand: `SkRasterPipeline::appendConstantColor` rounds
  // the premultiplied colour, lowp `srcin` and `srcover` divide by 255 exactly.
  #[test]
  fn an_unblurred_shadow_fills_the_moved_alpha_under_the_source() {
    let shadow = DropShadow::new(
      Point { x: 0.0, y: 0.0 },
      Point { x: 1, y: 0 },
      [1.0, 0.0, 0.0, 0.5],
    );
    let mut pixels = [[0, 0, 0, 0], [0, 0, 100, 100], [0, 0, 0, 0]];

    shadow.apply(&mut pixels, 3, 1);

    assert_eq!(pixels, [[0, 0, 0, 0], [0, 0, 100, 100], [50, 0, 0, 50]]);
  }

  #[test]
  fn a_shadow_spreads_past_the_edge_it_moves_from() {
    let shadow = DropShadow::new(
      Point { x: 2.0, y: 2.0 },
      Point { x: 3, y: 0 },
      [0.0, 0.0, 0.0, 1.0],
    );
    let mut alpha = vec![[0u8]; 64];

    alpha[4 * 8] = [255];

    let cast = shadow.cast(&alpha, 8, 8);

    // The blur three pixels left of the source's edge lands on its first column.
    assert!(cast[4 * 8][3] > 0);
  }

  #[test]
  fn an_offset_past_the_pixmap_casts_nothing() {
    let alpha = vec![[255u8]; 4];

    for offset in [i64::MIN, i64::MAX] {
      for sigma in [0.0, 2.0] {
        let shadow = DropShadow::new(
          Point { x: sigma, y: sigma },
          Point { x: offset, y: 0 },
          [0.0, 0.0, 0.0, 1.0],
        );

        assert!(shadow.cast(&alpha, 2, 2).iter().all(|pixel| pixel[3] == 0));
      }
    }
  }
}
