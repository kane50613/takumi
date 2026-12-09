//! Skia's raster blur engine as
//! [`SkBlurImageFilter`](https://skia.googlesource.com/skia/+/refs/heads/main/src/effects/imagefilters/SkBlurImageFilter.cpp)
//! runs it on premultiplied 8888 pixels with transparent pixels past their edges, the decal tile
//! mode Blink's `FEGaussianBlur` and `FEDropShadow` ask for. Chrome builds Skia with
//! `SK_AVOID_SLOW_RASTER_PIPELINE_BLURS`, so the `Raster8888BlurAlgorithm` of
//! [`SkBlurEngine::GetRasterBlurEngine`](https://skia.googlesource.com/skia/+/refs/heads/main/src/core/SkBlurEngine.cpp)
//! blurs every sigma up to 135 with `ThreeBoxApproxPass`, rows then columns, and
//! `FilterResult::Builder::blur` downscales a larger one first (see [`rescale`]). [`MaskBlur`] is
//! `SkMaskBlurFilter`, which blurs shadow masks. Both run their passes through `blur_separable`.

mod mask;
mod rescale;
mod translation;
mod triple_box;

use std::ops::Range;

#[doc(hidden)]
pub use self::mask::MaskBlur;
pub use self::translation::Translation;
use self::triple_box::TripleBox;
use crate::geometry::{Point, Rect};

/// Smallest sigma that blurs, Skia's `SkBlurEngine::IsEffectivelyIdentity`.
pub const MIN_SIGMA: f32 = 0.03;

/// Skia's `kMaxSigma` in `SkBlurImageFilter.cpp`.
const MAX_IMAGE_FILTER_SIGMA: f32 = 532.0;

/// `kRoundEpsilon` in `SkImageFilterTypes.cpp`.
const ROUND_EPSILON: f32 = 1e-3;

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

    let whole = [Span::new(0, width as i64), Span::new(0, height as i64)];
    let image = Source {
      pixels: source,
      at: whole,
      window: whole,
    };
    let region = [
      Span::new(region.left, region.right),
      Span::new(region.top, region.bottom),
    ];

    Some(rescale::blur(image, self, region))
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

/// A blur of one line: what a pass runs along each row or column.
trait LineBlur: Copy {
  /// How far the blur spreads a pixel on each side.
  fn border(self) -> u32;

  /// Blurs `source`, which starts at `source_start` and is transparent past its ends, into
  /// `out`, which starts at `out_start`, reusing `sums` for its running totals.
  fn blur_line<const N: usize>(
    self,
    source: &[[u8; N]],
    source_start: i64,
    out: &mut [[u8; N]],
    out_start: i64,
    sums: &mut Vec<[u32; N]>,
  );
}

/// Pixels of `N` channels covering `at`, row by row, of which only those within `window` count;
/// everything else is transparent.
#[derive(Clone, Copy)]
struct Source<'a, const N: usize> {
  pixels: &'a [[u8; N]],
  at: [Span; 2],
  window: [Span; 2],
}

impl<const N: usize> Source<'_, N> {
  /// Fills `line` with the counted pixels along `axis` through `across` on the other axis.
  fn line(self, axis: usize, across: i64, line: &mut Vec<[u8; N]>) {
    let width = self.at[0].len();
    let along = self.window[axis].offset_in(self.at[axis]);
    let across = (across - self.at[1 - axis].start) as usize;

    line.clear();
    if axis == 0 {
      line.extend_from_slice(&self.pixels[across * width..][along]);
    } else {
      line.extend(along.map(|row| self.pixels[row * width + across]));
    }
  }
}

/// The buffers one line of a blur reuses.
struct Line<const N: usize> {
  source: Vec<[u8; N]>,
  out: Vec<[u8; N]>,
  sums: Vec<[u32; N]>,
}

impl<const N: usize> Line<N> {
  /// Fills `self.out` with `self.source`, which starts at `source_start`, blurred by `kernel` over
  /// `out`, or copied where there is no kernel.
  fn blur(&mut self, kernel: Option<impl LineBlur>, source_start: i64, out: Span) {
    self.out.clear();
    self.out.resize(out.len(), [0; N]);

    match kernel {
      Some(kernel) => kernel.blur_line(
        &self.source,
        source_start,
        &mut self.out,
        out.start,
        &mut self.sums,
      ),
      None => {
        let source = Span::new(source_start, source_start + self.source.len() as i64);
        let copied = out.intersect(source);

        if !copied.is_empty() {
          self.out[copied.offset_in(out)].copy_from_slice(&self.source[copied.offset_in(source)]);
        }
      }
    }
  }
}

/// The pixels of `region` once `source` is blurred along `first` by `kernels[first]`, rounded to
/// bytes, then along the other axis by its kernel, row by row. An axis without a kernel is left
/// as it is. Each output pixel depends only on the source within the kernels' borders of it, so
/// only the pixels asked for are computed, every channel at once as Skia's `skvx` vectors carry
/// them.
fn blur_separable<const N: usize>(
  source: Source<'_, N>,
  kernels: [Option<impl LineBlur>; 2],
  first: usize,
  region: [Span; 2],
) -> Vec<[u8; N]> {
  let second = 1 - first;
  let mut out = vec![[0; N]; region[0].len() * region[1].len()];
  // The lines of the second axis's pass that the first fills.
  let between = region[second]
    .grow(kernels[second].map_or(0, |kernel| i64::from(kernel.border())))
    .intersect(source.window[second]);

  if region[first].is_empty() || between.is_empty() || source.window[first].is_empty() {
    return out;
  }

  let mut line = Line {
    source: Vec::new(),
    out: Vec::new(),
    sums: Vec::new(),
  };
  let length = region[first].len();
  let mut passed = Vec::with_capacity(length * between.len());

  for across in between.start..between.end {
    source.line(first, across, &mut line.source);
    line.blur(kernels[first], source.window[first].start, region[first]);
    passed.extend_from_slice(&line.out);
  }

  let width = region[0].len();

  for index in 0..length {
    line.source.clear();
    line
      .source
      .extend(passed.chunks_exact(length).map(|passed| passed[index]));
    line.blur(kernels[second], between.start, region[second]);

    for (at, &value) in line.out.iter().enumerate() {
      let (x, y) = if first == 0 { (index, at) } else { (at, index) };

      out[y * width + x] = value;
    }
  }

  out
}

#[cfg(test)]
mod tests;
