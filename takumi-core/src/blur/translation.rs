//! `SkImageFilters::MatrixTransform` of a translation with `SkFilterMode::kLinear`, as
//! `FilterResult::applyTransform` defers it and the raster pipeline draws it: a translation within
//! `kRoundEpsilon` of whole pixels on both axes moves the pixels as they are, and any other
//! samples each pixel through lowp `bilerp_clamp_8888`, transparent past the image.

use std::array;

use super::{
  ROUND_EPSILON, Span,
  rescale::{Edge, Tap, resample},
};
use crate::geometry::{Point, Rect};

/// A move of an image by an offset in pixels, whole or fractional.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Translation {
  offset: [f32; 2],
}

impl Translation {
  /// The move by `offset`, snapped to whole pixels where `are_axes_nearly_integer_aligned` finds
  /// both axes within `kRoundEpsilon` of them.
  pub fn new(offset: Point<f32>) -> Self {
    let offset = [offset.x, offset.y];
    let snapped = offset.map(f32::round);
    let aligned = (0..2).all(|axis| (offset[axis] - snapped[axis]).abs() <= ROUND_EPSILON);

    Self {
      offset: if aligned { snapped } else { offset },
    }
  }

  /// The pixels the move reads to fill `region`, with a pixel to spare on each side.
  pub fn source(self, region: Rect<i64>) -> Rect<i64> {
    let [columns, rows] = self.spans_read(region);

    Rect {
      left: columns.start,
      right: columns.end,
      top: rows.start,
      bottom: rows.end,
    }
  }

  /// The pixels of `region` once `pixels`, which cover `at` row by row and are transparent past
  /// it, move, or none when `pixels` is not the size of `at`.
  pub fn apply<const N: usize>(
    self,
    pixels: &[[u8; N]],
    at: Rect<i64>,
    region: Rect<i64>,
  ) -> Option<Vec<[u8; N]>> {
    let spans = [Span::new(at.left, at.right), Span::new(at.top, at.bottom)];
    let size = spans.map(Span::len);

    if size[0].checked_mul(size[1]) != Some(pixels.len()) {
      return None;
    }

    let taps: [Vec<Tap>; 2] = array::from_fn(|axis| {
      self
        .taps(axis, region, spans[axis])
        .map(|tap| Tap {
          first: tap.first - spans[axis].start,
          ..tap
        })
        .collect()
    });

    Some(resample(pixels, size, &taps, Edge::Transparent))
  }

  /// The pixels of `pixels`, `width` × `height` at the origin and transparent past them, once
  /// moved, as the highp raster pipeline's `bilerp_clamp_large` samples them: each the four
  /// pixels around its centre weighted by their overlap, in floats.
  pub fn apply_highp(self, pixels: &[[u8; 4]], width: usize, height: usize) -> Vec<[f32; 4]> {
    let read = |x: f32, y: f32| {
      let (column, row) = (x.floor(), y.floor());
      let inside = column >= 0.0 && row >= 0.0 && column < width as f32 && row < height as f32;

      if inside {
        pixels[row as usize * width + column as usize].map(|channel| f32::from(channel) / 255.0)
      } else {
        [0.0; 4]
      }
    };
    let mut out = Vec::with_capacity(width * height);

    for row in 0..height {
      for column in 0..width {
        let center = [column, row].map(|pixel| pixel as f32 + 0.5);
        let [x, y] = [0, 1].map(|axis| center[axis] - self.offset[axis]);
        let [fx, fy] = [x, y].map(|at| (at + 0.5) - (at + 0.5).floor());
        let mut sum = [0.0; 4];

        for (dy, wy) in [(-0.5, 1.0 - fy), (0.5, fy)] {
          for (dx, wx) in [(-0.5, 1.0 - fx), (0.5, fx)] {
            let area = wx * wy;

            for (sum, channel) in sum.iter_mut().zip(read(x + dx, y + dy)) {
              *sum += channel * area;
            }
          }
        }
        out.push(sum);
      }
    }

    out
  }

  /// The samples along `axis` for the pixels of `region`, each the pixel's centre moved back. A
  /// sample further than two pixels past `within` reads only transparent pixels, so it is held
  /// there to keep its fixed point in range.
  fn taps(self, axis: usize, region: Rect<i64>, within: Span) -> impl Iterator<Item = Tap> {
    let span = if axis == 0 {
      Span::new(region.left, region.right)
    } else {
      Span::new(region.top, region.bottom)
    };
    let offset = self.offset[axis];
    let (low, high) = ((within.start - 2) as f32, (within.end + 2) as f32);

    (span.start..span.end)
      .map(move |pixel| Tap::new(((pixel as f32 + 0.5) - offset).clamp(low, high)))
  }

  /// The columns and rows the samples for `region` read, the two pixels each sample lerps.
  fn spans_read(self, region: Rect<i64>) -> [Span; 2] {
    array::from_fn(|axis| {
      let span = if axis == 0 {
        Span::new(region.left, region.right)
      } else {
        Span::new(region.top, region.bottom)
      };
      let moved = |at: i64| at as f64 - f64::from(self.offset[axis]);

      if span.is_empty() {
        return span;
      }

      Span::new(
        (moved(span.start).floor() as i64).saturating_sub(1),
        (moved(span.end).ceil() as i64).saturating_add(1),
      )
    })
  }
}
