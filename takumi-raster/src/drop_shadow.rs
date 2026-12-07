//! Skia's
//! [`SkImageFilters::DropShadow`](https://skia.googlesource.com/skia/+/refs/heads/main/src/effects/imagefilters/SkDropShadowImageFilter.cpp)
//! as Blink builds it for `filter: drop-shadow()` and `<feDropShadow>`.

use takumi_core::{
  blur::{ImageBlur, Translation},
  geometry::{Point, Rect},
  style::math::mul_div_255,
};

use crate::blend::composite_premultiplied_over;

/// The drop shadow image filter graph on the raster pipeline: the input blurred
/// (`SkImageFilters::Blur`), its alpha filled with a colour (`SkColorFilters::Blend` in
/// `kSrcIn`), moved by `offset` with bilinear filtering (`SkImageFilters::MatrixTransform`), and
/// merged under the input.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DropShadow {
  blur: Option<ImageBlur>,
  translation: Translation,
  /// The colour premultiplied in lowp `uniform_color`'s bytes.
  color: [u8; 4],
}

impl DropShadow {
  /// A shadow of `color`, straight and in `0..=1`, blurred by `sigma` and moved by `offset`.
  pub(crate) fn new(sigma: Point<f32>, offset: Point<f32>, color: [f32; 4]) -> Self {
    let [red, green, blue, alpha] = color;

    Self {
      blur: ImageBlur::new(sigma),
      translation: Translation::new(offset),
      // `SkRasterPipeline::appendConstantColor`
      color: [red * alpha, green * alpha, blue * alpha, alpha]
        .map(|channel| (channel * 255.0 + 0.5) as u8),
    }
  }

  /// `SkImageFilters::DropShadowOnly`: the shadow `alpha`, `width` × `height`, casts over the
  /// same pixels, row by row. The colour filter defers to the draw that moves the shadow, so the
  /// blurred alpha is moved and then coloured.
  pub(crate) fn cast(&self, alpha: &[[u8; 1]], width: usize, height: usize) -> Vec<[u8; 4]> {
    let image = Rect {
      left: 0,
      right: width as i64,
      top: 0,
      bottom: height as i64,
    };
    let source = self.translation.source(image);
    let reach = self.blur.map_or(Point { x: 0, y: 0 }, ImageBlur::outset);
    // Skia's `FilterResult` draws nothing where the blurred shadow's layer misses the output.
    let misses = source.right <= -reach.x
      || source.left >= image.right + reach.x
      || source.bottom <= -reach.y
      || source.top >= image.bottom + reach.y;
    let moved = match self.blur {
      _ if misses => None,
      Some(blur) => blur.blur_region(alpha, width, height, source),
      None => crop(alpha, width, height, source),
    }
    .and_then(|read| self.translation.apply(&read, source, image));

    moved
      .unwrap_or_else(|| vec![[0]; width * height])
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

/// The pixels of `region` from `alpha`, `width` × `height` at the origin, transparent past it, or
/// none when `alpha` is not that size.
fn crop(alpha: &[[u8; 1]], width: usize, height: usize, region: Rect<i64>) -> Option<Vec<[u8; 1]>> {
  if width.checked_mul(height) != Some(alpha.len()) {
    return None;
  }

  let columns = (region.right - region.left).max(0) as usize;
  let rows = (region.bottom - region.top).max(0) as usize;
  let mut out = vec![[0]; columns.checked_mul(rows)?];
  let within = |at: i64, len: usize| usize::try_from(at).ok().filter(|&at| at < len);

  for (y, row) in (region.top..).zip(out.chunks_exact_mut(columns.max(1))) {
    let Some(y) = within(y, height) else {
      continue;
    };

    for (x, pixel) in (region.left..).zip(row.iter_mut()) {
      if let Some(x) = within(x, width) {
        *pixel = alpha[y * width + x];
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
      Point { x: 1.0, y: 0.0 },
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
      Point { x: 3.0, y: 0.0 },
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

    for offset in [f32::MIN, f32::MAX, -1e9, 1e9] {
      for sigma in [0.0, 2.0] {
        let shadow = DropShadow::new(
          Point { x: sigma, y: sigma },
          Point { x: offset, y: 0.0 },
          [0.0, 0.0, 0.0, 1.0],
        );

        assert!(shadow.cast(&alpha, 2, 2).iter().all(|pixel| pixel[3] == 0));
      }
    }
  }
}
