//! Skia's raster blur engine as
//! [`SkBlurImageFilter`](https://skia.googlesource.com/skia/+/refs/heads/main/src/effects/imagefilters/SkBlurImageFilter.cpp)
//! runs it on premultiplied 8888 pixels with transparent pixels past their edges, the decal tile
//! mode Blink's `FEGaussianBlur` and `FEDropShadow` ask for. Chrome builds Skia with
//! `SK_AVOID_SLOW_RASTER_PIPELINE_BLURS`, so the `Raster8888BlurAlgorithm` of
//! [`SkBlurEngine::GetRasterBlurEngine`](https://skia.googlesource.com/skia/+/refs/heads/main/src/core/SkBlurEngine.cpp)
//! blurs every sigma up to 135 with `ThreeBoxApproxPass`, rows then columns, and
//! `FilterResult::Builder::blur` downscales a larger one first (see [`rescale`]).

mod rescale;
mod triple_box;

use std::ops::Range;

pub use self::triple_box::TripleBox;
use crate::geometry::{Point, Rect};

/// Smallest sigma that blurs, Skia's `SkBlurEngine::IsEffectivelyIdentity`.
pub const MIN_SIGMA: f32 = 0.03;

/// Skia's `kMaxSigma` in `SkBlurImageFilter.cpp`.
const MAX_IMAGE_FILTER_SIGMA: f32 = 532.0;

/// `Raster8888BlurAlgorithm::maxSigma`, past which the image is downscaled before it blurs.
const MAX_BOX_SIGMA: f32 = 135.0;

/// How many pixels away a blur of `sigma` carries a pixel's ink, three deviations as
/// `SkBlurImageFilter::kernelBounds` outsets its bounds, linear so a transform's scale carries it.
pub(crate) fn reach(sigma: f32) -> f32 {
  if !sigma.is_finite() || sigma <= MIN_SIGMA {
    return 0.0;
  }

  3.0 * sigma
}

/// `SkBlurImageFilter` at a sigma for each axis, in the decal tile mode.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImageBlur {
  /// The sigmas along x and y, zero for an axis it leaves alone.
  sigma: [f32; 2],
}

impl ImageBlur {
  /// The blur `SkBlurImageFilter::mapSigma` makes of `sigma`, capped at its `kMaxSigma`, or none
  /// where it leaves an image as it is.
  pub fn new(sigma: Point<f32>) -> Option<Self> {
    let map = |sigma: f32| {
      // `std::min` keeps a NaN, which then leaves its axis alone.
      let sigma = if sigma > MAX_IMAGE_FILTER_SIGMA {
        MAX_IMAGE_FILTER_SIGMA
      } else {
        sigma
      };

      if !sigma.is_finite() || sigma <= MIN_SIGMA {
        0.0
      } else {
        sigma
      }
    };
    let sigma = [map(sigma.x), map(sigma.y)];

    (sigma != [0.0; 2]).then_some(Self { sigma })
  }

  /// How far past an image its blur writes, three deviations rounded up as
  /// `SkBlurImageFilter::kernelBounds` outsets it.
  pub fn outset(self) -> Point<i64> {
    let [x, y] = self.sigma.map(|sigma| (3.0 * sigma).ceil() as i64);

    Point { x, y }
  }

  /// Blurs `width` × `height` pixels of `N` channels in place, transparent past their edges.
  #[inline]
  pub fn blur<const N: usize>(self, pixels: &mut [[u8; N]], width: usize, height: usize) {
    let region = Rect {
      left: 0,
      right: width as i64,
      top: 0,
      bottom: height as i64,
    };

    if let Some(blurred) = self.blur_region(pixels, width, height, region) {
      pixels.copy_from_slice(&blurred);
    }
  }

  /// The pixels of `region` once `source`, `width` × `height` pixels at the origin and transparent
  /// past them, is blurred, row by row, or none when `source` is not that size.
  #[inline]
  pub fn blur_region<const N: usize>(
    self,
    source: &[[u8; N]],
    width: usize,
    height: usize,
    region: Rect<i64>,
  ) -> Option<Vec<[u8; N]>> {
    if width.checked_mul(height) != Some(source.len()) {
      return None;
    }

    let image = Image {
      pixels: source,
      width,
      height,
    };
    let region = [
      Span::new(region.left, region.right),
      Span::new(region.top, region.bottom),
    ];

    Some(rescale::blur(image, self, region))
  }
}

/// Pixels of `N` channels at the origin, row by row, transparent past them.
#[derive(Clone, Copy)]
struct Image<'a, const N: usize> {
  pixels: &'a [[u8; N]],
  width: usize,
  height: usize,
}

impl<const N: usize> Image<'_, N> {
  fn spans(self) -> [Span; 2] {
    [
      Span::new(0, self.width as i64),
      Span::new(0, self.height as i64),
    ]
  }
}

/// `eval_blur_passes`: `image` blurred along x by `boxes[0]`, rounded to bytes, then along y by
/// `boxes[1]` into the pixels of `region`, row by row, an axis without a box left as it is.
#[inline]
fn box_blur<const N: usize>(
  image: Image<'_, N>,
  boxes: [Option<TripleBox>; 2],
  region: [Span; 2],
) -> Vec<[u8; N]> {
  let [columns, rows] = region;
  let [source_columns, source_rows] = image.spans();
  let mut out = vec![[0; N]; columns.len() * rows.len()];
  // The rows the vertical pass reads, which the horizontal pass fills.
  let between = rows
    .grow(boxes[1].map_or(0, |kernel| i64::from(kernel.border())))
    .intersect(source_rows);

  if columns.is_empty() || between.is_empty() {
    return out;
  }

  let mut line = Line::default();
  let mut horizontal = vec![[0; N]; columns.len() * between.len()];
  let copied = columns.intersect(source_columns);

  for (y, target) in (between.start..).zip(horizontal.chunks_exact_mut(columns.len())) {
    let row = &image.pixels[y as usize * image.width..][..image.width];

    match boxes[0] {
      Some(kernel) => {
        for channel in 0..N {
          line.blur(kernel, row.iter().map(|pixel| pixel[channel]), 0, columns);
          for (pixel, value) in target.iter_mut().zip(&line.out) {
            pixel[channel] = *value;
          }
        }
      }
      None if !copied.is_empty() => {
        target[copied.offset_in(columns)].copy_from_slice(&row[copied.offset_in(source_columns)]);
      }
      None => {}
    }
  }

  match boxes[1] {
    Some(kernel) => {
      for x in 0..columns.len() {
        for channel in 0..N {
          let column = horizontal
            .chunks_exact(columns.len())
            .map(|row| row[x][channel]);

          line.blur(kernel, column, between.start, rows);
          for (row, value) in out.chunks_exact_mut(columns.len()).zip(&line.out) {
            row[x][channel] = *value;
          }
        }
      }
    }
    None => {
      let start = (between.start - rows.start) as usize * columns.len();

      out[start..start + horizontal.len()].copy_from_slice(&horizontal);
    }
  }

  out
}

/// The buffers one line of a blur reuses.
#[derive(Default)]
struct Line {
  source: Vec<u8>,
  out: Vec<u8>,
  sums: Vec<u32>,
}

impl Line {
  /// Fills `self.out` with `source`, which starts at `source_start`, blurred by `kernel` over `out`.
  #[inline]
  fn blur(
    &mut self,
    kernel: TripleBox,
    source: impl Iterator<Item = u8>,
    source_start: i64,
    out: Span,
  ) {
    self.source.clear();
    self.source.extend(source);
    self.out.clear();
    self.out.resize(out.len(), 0);
    kernel.blur_line(
      &self.source,
      source_start,
      &mut self.out,
      out.start,
      &mut self.sums,
    );
  }
}

/// Whole pixels from `start` up to `end`, exclusive, along one axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Span {
  start: i64,
  end: i64,
}

impl Span {
  /// The pixels from `start` to `end`, none when `end` is not past `start`.
  fn new(start: i64, end: i64) -> Self {
    Self {
      start,
      end: end.max(start),
    }
  }

  fn len(self) -> usize {
    (self.end - self.start) as usize
  }

  fn is_empty(self) -> bool {
    self.start >= self.end
  }

  fn grow(self, by: i64) -> Self {
    Self::new(self.start - by, self.end + by)
  }

  fn intersect(self, other: Self) -> Self {
    Self::new(self.start.max(other.start), self.end.min(other.end))
  }

  /// The indices of this span's pixels within `outer`, which holds them.
  fn offset_in(self, outer: Self) -> Range<usize> {
    (self.start - outer.start) as usize..(self.end - outer.start) as usize
  }
}

#[cfg(test)]
mod tests;
