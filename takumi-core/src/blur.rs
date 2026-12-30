//! Gaussian blur by decimation, as filtra's `filtra_core::blur` plans it and its
//! `filtra_kernels::blur` runs it, under the notice in LICENSE-FILTRA. Each axis halves with
//! `[1, 3, 3, 1] / 8` until a variance of at most 4 is left, blurs that rest with a small Gaussian
//! and doubles back with `[1, 3] / 4`. A level's spans generally shrink by half along a halved
//! axis, down to a few pixels, so the work grows slowly with sigma. Approximate: Chrome blurs with Skia's
//! three-box passes, which this differs from by a few levels of 255, lying closer to the exact
//! Gaussian, and halving pairs pixels by their position, so past a variance of 4 a pixel spreads
//! slightly unevenly, mirrored when it moves by one pixel.

use std::{array, mem};

#[cfg(feature = "rayon")]
use rayon::prelude::*;

use crate::{
  cpu::dispatch,
  geometry::{Placement, Point, Size},
};

/// Smallest sigma that blurs, Skia's `SkBlurEngine::IsEffectivelyIdentity`.
pub const MIN_SIGMA: f32 = 0.03;

/// The largest sigma the Gaussian pass handles without first halving an axis.
pub const MAX_DIRECT_SIGMA: f32 = 2.0;

/// How many pixels away a blur of `sigma` can carry a pixel's ink: an upper bound, linear so a
/// transform's scale carries it, past the three deviations Chrome's blur reaches.
pub(crate) fn reach(sigma: f32) -> f32 {
  if !sigma.is_finite() || sigma <= MIN_SIGMA {
    return 0.0;
  }

  REACH_PER_SIGMA * sigma + 1.0
}

/// The decimated support grows at most 4.9 pixels per unit of sigma, past one pixel.
const REACH_PER_SIGMA: f32 = 5.0;

/// Blurs premultiplied RGBA pixels in place with a sigma for each axis, as `feGaussianBlur` has,
/// capped as Skia's `SkBlurImageFilter` caps every image filter's blur, treating pixels past the
/// edges as transparent.
// Inlined so the loops compile at the caller's opt-level, not takumi-core's "z".
#[inline]
pub fn blur_rgba_axes(pixels: &mut [[u8; 4]], width: usize, height: usize, sigma: Point<f32>) {
  blur_in_place(pixels, width, height, sigma.map(image_filter_sigma));
}

/// `sigma` capped as Skia's `SkBlurImageFilter` caps every image filter's blur.
pub fn image_filter_sigma(sigma: f32) -> f32 {
  if sigma > MAX_IMAGE_FILTER_SIGMA {
    MAX_IMAGE_FILTER_SIGMA
  } else {
    sigma
  }
}

/// Skia's `kMaxSigma` in `SkBlurImageFilter.cpp`.
const MAX_IMAGE_FILTER_SIGMA: f32 = 532.0;

/// Blurs an alpha mask in place, as [`blur_rgba_axes`] does.
// Inlined into another crate, it brings a second copy of the blur along.
#[inline(never)]
pub fn blur_alpha(alpha: &mut [u8], width: usize, height: usize, sigma: f32) {
  blur_alpha_axes(alpha, width, height, Point { x: sigma, y: sigma });
}

/// Blurs an alpha mask in place with a sigma for each axis.
#[inline]
pub fn blur_alpha_axes(alpha: &mut [u8], width: usize, height: usize, sigma: Point<f32>) {
  blur_in_place(alpha.as_chunks_mut::<1>().0, width, height, sigma);
}

/// The pixels of `region` that [`blur_alpha`] leaves of `mask` at `mask_at`, blurring nothing else.
#[inline]
pub fn blur_alpha_region(
  mask: &[u8],
  mask_at: Placement,
  image: Size<u32>,
  region: Placement,
  sigma: Point<f32>,
) -> Vec<u8> {
  blur_region(mask.as_chunks::<1>().0, mask_at, image, region, sigma)
}

/// The pixels of a blurred region, with the resampling grid anchored at the image origin.
#[inline]
pub fn blur_region<const N: usize>(
  mask: &[[u8; N]],
  mask_at: Placement,
  image: Size<u32>,
  region: Placement,
  sigma: Point<f32>,
) -> Vec<u8> {
  let mut pixels = vec![[0u8; N]; region.width as usize * region.height as usize];

  if mask.len() != mask_at.width as usize * mask_at.height as usize {
    return pixels.into_flattened();
  }

  let image = spans(Placement {
    left: 0,
    top: 0,
    width: image.width,
    height: image.height,
  });
  let region = spans(region);
  let [x, y] = [sigma.x, sigma.y].map(|s| reach(s).ceil() as i64);
  // The image clips the mask, as it would once drawn into it, and no pixel past the blur's reach
  // of the region touches it.
  let footprint = intersect(image, [region[0].grow(x), region[1].grow(y)]);
  let Some(source) = Image::new(mask, spans(mask_at)).within(footprint) else {
    return pixels.into_flattened();
  };
  let blur = Blur::new(sigma, source.spans, intersect(region, image));

  blur.run(source, &mut pixels, region);
  pixels.into_flattened()
}

/// A blur of an image too large to hold: it takes the image a band of rows at a time, keeps only
/// what the bands are halved to, and gives any part of the result, the pixels [`blur_rgba_axes`]
/// leaves there. The halvings pair the same pixels whatever the bands and parts are.
pub struct BandedBlur<const N: usize> {
  sigma: Point<f32>,
  image: [Span; 2],
  source: [Span; 2],
  /// The passes that halve the image before the rest blur it, at least one.
  halvings: Vec<Pass>,
  /// The image once halved.
  halved: Vec<[u8; N]>,
  /// How many rows of [`Self::halved`] a band holds.
  rows: usize,
}

impl<const N: usize> BandedBlur<N> {
  /// The blur that fills `region` of an `image`, transparent outside `source`, each band about
  /// `band_rows` rows. None where nothing is halved, or nothing reaches the region.
  pub fn new(
    sigma: Point<f32>,
    image: Size<u32>,
    source: Placement,
    region: Placement,
    band_rows: u32,
  ) -> Option<Self> {
    let sigma = sigma.map(image_filter_sigma);
    let image = spans(Placement {
      left: 0,
      top: 0,
      width: image.width,
      height: image.height,
    });
    let source = intersect(spans(source), image);
    let Blur::Decimated { passes, .. } = Blur::new(sigma, source, intersect(spans(region), image))
    else {
      return None;
    };
    // A band reads past its ends about as many rows as it halves into one, so it holds eight times
    // those.
    let halvings: Vec<Pass> = passes
      .into_iter()
      .take_while(|pass| pass.ops.contains(&Op::Halve))
      .take((band_rows / 8).max(2).ilog2() as usize)
      .collect();
    let [x, y] = halvings.last()?.spans;

    Some(Self {
      sigma,
      image,
      source,
      halved: vec![[0; N]; x.len() * y.len()],
      rows: (band_rows as usize >> halvings.len()).max(1),
      halvings,
    })
  }

  /// The parts of the image to [`read`](Self::read), top to bottom.
  pub fn bands(&self) -> Vec<Placement> {
    let x = self.source[0];

    (0..)
      .map_while(|band| self.band_spans(band))
      .map(|rows| Placement {
        left: x.0 as i32,
        top: rows[0].0 as i32,
        width: x.len() as u32,
        height: rows[0].len() as u32,
      })
      .collect()
  }

  /// The rows of band `band` at each level, the image's first, or none past the last band.
  fn band_spans(&self, band: usize) -> Option<Vec<Span>> {
    let halved = self.halvings.last()?.spans[1];
    let start = halved.0 + (band * self.rows) as i64;
    let mut rows = Span::new(start, start + self.rows as i64).intersect(halved);
    let mut levels = vec![rows];

    for (level, pass) in self.halvings.iter().enumerate().rev() {
      let held = level
        .checked_sub(1)
        .map_or(self.source[1], |finer| self.halvings[finer].spans[1]);

      if pass.ops[1] == Op::Halve {
        rows = rows.doubled();
      }
      rows = rows.intersect(held);
      levels.push(rows);
    }
    levels.reverse();
    (start < halved.1).then_some(levels)
  }

  /// Halves band `band` of [`Self::bands`] from `pixels`, which hold it at `pixels_at`.
  pub fn read(&mut self, band: usize, pixels: &[[u8; N]], pixels_at: Placement) {
    let Some(rows) = self.band_spans(band) else {
      return;
    };
    let Some(source) = Image::new(pixels, spans(pixels_at)).within([self.source[0], rows[0]])
    else {
      return;
    };
    let passes: Vec<Pass> = self
      .halvings
      .iter()
      .zip(&rows[1..])
      .map(|(pass, &rows)| Pass {
        ops: pass.ops,
        spans: [pass.spans[0], rows],
      })
      .collect();
    let (Some(&last), Some(held)) = (passes.last(), self.halvings.last()) else {
      return;
    };
    let [x, y] = last.spans;
    let row = |y: i64| (y - held.spans[1].0) as usize * x.len();

    run_passes(
      &passes,
      [&[], &[]],
      source,
      &mut self.halved[row(y.0)..row(y.1)],
      last.spans,
    );
  }

  /// The pixels of `region`, transparent outside the image.
  pub fn region(&self, region: Placement) -> Vec<u8> {
    let region = spans(region);
    let mut pixels = vec![[0u8; N]; region[0].len() * region[1].len()];

    if let (Blur::Decimated { passes, weights }, Some(halved)) = (
      Blur::new(self.sigma, self.source, intersect(region, self.image)),
      self.halvings.last(),
    ) {
      run_passes(
        &passes[self.halvings.len()..],
        weights.each_ref().map(Vec::as_slice),
        Image::new(&self.halved, halved.spans),
        &mut pixels,
        region,
      );
    }
    pixels.into_flattened()
  }
}

/// Blurs `width` × `height` pixels of `N` channels in place with a sigma for each axis.
#[inline(always)]
fn blur_in_place<const N: usize>(
  pixels: &mut [[u8; N]],
  width: usize,
  height: usize,
  sigma: Point<f32>,
) {
  if width == 0 || height == 0 || width.checked_mul(height) != Some(pixels.len()) {
    return;
  }

  let rect = [Span(0, width as i64), Span(0, height as i64)];
  let blur = Blur::new(sigma, rect, rect);

  if blur == Blur::Unchanged {
    return;
  }

  let source = pixels.to_vec();

  blur.run(Image::new(&source, rect), pixels, rect);
}

/// Pixels of `N` channels on a rectangle, row by row, `stride` pixels apart.
#[derive(Clone, Copy)]
struct Image<'a, const N: usize> {
  pixels: &'a [[u8; N]],
  spans: [Span; 2],
  stride: usize,
}

impl<'a, const N: usize> Image<'a, N> {
  /// The pixels of `spans`, packed row by row.
  fn new(pixels: &'a [[u8; N]], spans: [Span; 2]) -> Self {
    Self {
      pixels,
      spans,
      stride: spans[0].len(),
    }
  }

  /// The part of the image inside `rect`, if any.
  fn within(self, rect: [Span; 2]) -> Option<Self> {
    let spans = intersect(self.spans, rect);

    if spans.iter().any(|span| span.is_empty()) {
      return None;
    }

    let offset = (spans[1].0 - self.spans[1].0) as usize * self.stride
      + (spans[0].0 - self.spans[0].0) as usize;

    Some(Self {
      pixels: &self.pixels[offset..],
      spans,
      stride: self.stride,
    })
  }

  /// Row `y`, if the image has it.
  #[optimize(speed)]
  fn row(&self, y: i64) -> Option<&'a [[u8; N]]> {
    let [x, rows] = self.spans;

    rows.contains(y).then(|| {
      let start = (y - rows.0) as usize * self.stride;

      &self.pixels[start..start + x.len()]
    })
  }

  /// Writes the image to `target`, the pixels of `rect`, transparent where it has none.
  fn copy_to(&self, target: &mut [[u8; N]], rect: [Span; 2]) {
    let overlap = rect[0].intersect(self.spans[0]);

    target.fill([0; N]);
    if overlap.is_empty() {
      return;
    }

    let columns = |x: Span| (overlap.0 - x.0) as usize..(overlap.1 - x.0) as usize;

    for (y, out) in (rect[1].0..).zip(target.chunks_exact_mut(rect[0].len())) {
      if let Some(row) = self.row(y) {
        out[columns(rect[0])].copy_from_slice(&row[columns(self.spans[0])]);
      }
    }
  }
}

/// A Gaussian blur as the passes that apply it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Blur {
  /// The input unchanged.
  Unchanged,
  /// A transparent result.
  Transparent,
  /// The input decimated.
  Decimated {
    /// The passes in execution order.
    passes: Vec<Pass>,
    /// The weights of the Gaussian along x and y from the centre outwards, in units of 2^-15.
    weights: [Vec<u16>; 2],
  },
}

/// The pixels each pass writes, including the margins used to sample between levels.
pub fn blur_pixels(size: Size<u32>, sigma: Point<f32>) -> u64 {
  let rect = [size.width, size.height].map(|n| Span(0, i64::from(n)));
  match Blur::new(sigma, rect, rect) {
    Blur::Decimated { passes, .. } => passes
      .iter()
      .map(|pass| {
        let [x, y] = pass.spans;
        x.len() as u64 * y.len() as u64
      })
      .sum(),
    Blur::Unchanged | Blur::Transparent => u64::from(size.width) * u64::from(size.height),
  }
}

impl Blur {
  /// The blur of `source` into the pixels of `target`, with a sigma for each axis.
  fn new(sigma: Point<f32>, source: [Span; 2], target: [Span; 2]) -> Self {
    let axes = [sigma.x, sigma.y].map(Axis::new);

    if axes.iter().all(|axis| axis.weights.is_empty()) {
      return Self::Unchanged;
    }

    // Halving and doubling each add a variance of 0.75 in the finer grid, and a variance in the
    // coarser grid is four times as large in the finer one, so the passes add up to the requested
    // variance. A level's spans generally shrink by half along a halved axis, down to a few pixels.
    let levels = axes[0].halvings.max(axes[1].halvings);
    let layout: [Layout; 2] =
      array::from_fn(|a| Layout::new(&axes[a], levels, source[a], target[a]));

    if layout.iter().any(|axis| axis.up[0].is_empty()) {
      return Self::Transparent;
    }

    let resampling = |level: usize, op: Op| {
      [0, 1].map(|a| {
        if level < axes[a].halvings {
          op
        } else {
          Op::Copy
        }
      })
    };
    let gauss = |axis: &Axis| {
      if axis.weights.is_empty() {
        Op::Copy
      } else {
        Op::Gauss
      }
    };
    let down = |level: usize| [layout[0].down[level], layout[1].down[level]];
    let up = |level: usize| [layout[0].up[level], layout[1].up[level]];
    let passes = (0..levels)
      .map(|level| (resampling(level, Op::Halve), down(level + 1)))
      .chain([(axes.each_ref().map(gauss), up(levels))])
      .chain(
        (0..levels)
          .rev()
          .map(|level| (resampling(level, Op::Double), up(level))),
      )
      .map(|(ops, spans)| Pass { ops, spans })
      .collect();

    Self::Decimated {
      passes,
      weights: axes.map(|axis| axis.weights),
    }
  }

  /// Blurs `source` into `target`, the pixels of `rect`.
  fn run<const N: usize>(&self, source: Image<'_, N>, target: &mut [[u8; N]], rect: [Span; 2]) {
    let (passes, weights) = match self {
      Self::Unchanged => return source.copy_to(target, rect),
      Self::Transparent => return target.fill([0; N]),
      Self::Decimated { passes, weights } => (passes, weights.each_ref().map(Vec::as_slice)),
    };

    run_passes(passes, weights, source, target, rect);
  }
}

/// Runs `passes` over `source`, the last into `target`, the pixels of `rect`.
fn run_passes<const N: usize>(
  passes: &[Pass],
  weights: [&[u16]; 2],
  source: Image<'_, N>,
  target: &mut [[u8; N]],
  rect: [Span; 2],
) {
  let Some((last, passes)) = passes.split_last() else {
    return;
  };
  let mut current: Option<(Vec<[u8; N]>, [Span; 2])> = None;
  // Only the image a pass reads and the one it writes are alive at a time, so the memory of the
  // image before goes to the next one.
  let mut spare = Vec::new();

  for pass in passes {
    let mut plane = mem::take(&mut spare);

    plane.clear();
    plane.resize(pass.spans[0].len() * pass.spans[1].len(), [0; N]);

    let input = current
      .as_ref()
      .map_or(source, |(pixels, spans)| Image::new(pixels, *spans));

    pass.fill(input, weights, &mut plane, pass.spans);
    if let Some((previous, _)) = current.replace((plane, pass.spans)) {
      spare = previous;
    }
  }

  let input = current
    .as_ref()
    .map_or(source, |(pixels, spans)| Image::new(pixels, *spans));

  last.fill(input, weights, target, rect);
}

/// One pass of a blur.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Pass {
  /// The operations along x and y.
  ops: [Op; 2],
  /// The pixels the pass computes along x and y.
  spans: [Span; 2],
}

impl Pass {
  /// Writes the pass over `input` to `out`, the pixels of `rect`, transparent outside its spans.
  #[optimize(speed)]
  fn fill<const N: usize>(
    &self,
    input: Image<'_, N>,
    weights: [&[u16]; 2],
    out: &mut [[u8; N]],
    rect: [Span; 2],
  ) {
    let [x, y] = self.spans;
    let width = rect[0].len();

    if width == 0 {
      return;
    }

    let columns = (x.0 - rect[0].0) as usize..(x.1 - rect[0].0) as usize;
    let init = || Rows::new(input, self.ops, weights, x);
    let work = |rows: &mut Rows<'_, N>, (band, pixels): (usize, &mut [[u8; N]])| {
      dispatch(
        #[inline(always)]
        || {
          let top = rect[1].0 + (band * BAND_ROWS) as i64;

          for (row_y, row) in (top..).zip(pixels.chunks_exact_mut(width)) {
            if x.is_empty() || !y.contains(row_y) {
              row.fill([0; N]);
              continue;
            }

            row[..columns.start].fill([0; N]);
            rows.row(row_y, &mut row[columns.clone()]);
            row[columns.end..].fill([0; N]);
          }
        },
      );
    };

    #[cfg(feature = "rayon")]
    if out.len() * N >= PARALLEL_CHANNELS {
      out
        .par_chunks_mut(BAND_ROWS * width)
        .enumerate()
        .for_each_init(init, work);
      return;
    }

    let mut rows = init();

    for band in out.chunks_mut(BAND_ROWS * width).enumerate() {
      work(&mut rows, band);
    }
  }
}

/// Rows of a pass a thread computes at once.
const BAND_ROWS: usize = 64;

/// Smallest pass, in channels, worth spreading across threads; a glyph's shadow mask stays on one.
#[cfg(feature = "rayon")]
const PARALLEL_CHANNELS: usize = 1 << 18;

/// The operation of a pass along one axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
  /// The pixels unchanged.
  Copy,
  /// [1, 3, 3, 1] / 8 to every other pixel.
  Halve,
  /// [1, 3] / 4 and [3, 1] / 4 between the pixels.
  Double,
  /// The Gaussian with the weights of the axis.
  Gauss,
}

impl Op {
  /// The fractional bits of the horizontal result.
  fn fraction(self) -> u32 {
    match self {
      Op::Copy => 0,
      Op::Halve => 3,
      Op::Double => 2,
      Op::Gauss => GAUSS_FRACTION,
    }
  }

  /// The first input row and the number of rows that output row `y` reads.
  fn rows(self, y: i64, weights: &[u16]) -> (i64, usize) {
    match self {
      Op::Copy => (y, 1),
      Op::Halve => (2 * y - 1, 4),
      Op::Double => (y.div_euclid(2) - 1, 3),
      Op::Gauss => (y - (weights.len() as i64 - 1), 2 * weights.len() - 1),
    }
  }

  /// The input columns that the outputs from `x0` to `x1` read, both even when doubling.
  fn reads(self, x0: i64, x1: i64, weights: &[u16]) -> Span {
    match self {
      Op::Copy => Span(x0, x1),
      Op::Halve => Span(2 * x0 - 1, 2 * x1 + 1),
      Op::Double => Span(x0 / 2 - 1, x1 / 2 + 1),
      Op::Gauss => {
        let radius = weights.len() as i64 - 1;

        Span(x0 - radius, x1 + radius)
      }
    }
  }
}

/// The fractional bits of a horizontal Gaussian, which leave room for the sum of two of them.
const GAUSS_FRACTION: u32 = 6;

/// The most rows a vertical step reads: a Gaussian of variance 4 reaches 6 pixels each way.
const MAX_TAPS: usize = 13;

/// A pass's rows: a horizontal step of each input row into 16-bit rows, then a vertical step that
/// combines them.
struct Rows<'a, const N: usize> {
  input: Image<'a, N>,
  ops: [Op; 2],
  weights: [&'a [u16]; 2],
  /// The channels before the first output in a horizontal result, which starts at an even column
  /// when doubling, as doubling makes two pixels per input pixel.
  skip: usize,
  /// The input columns that the horizontal step reads.
  reads: Span,
  /// An input row over `reads`, transparent outside the input.
  padded: Vec<[u8; N]>,
  /// The horizontal results for one vertical window, packed in a ring.
  ring: Vec<u16>,
  stride: usize,
  top: Option<i64>,
  /// The slot holding the top row is also the first slot to overwrite.
  head: usize,
  split: Split<N>,
}

impl<'a, const N: usize> Rows<'a, N> {
  fn new(input: Image<'a, N>, ops: [Op; 2], weights: [&'a [u16]; 2], x: Span) -> Self {
    let first = match ops[0] {
      Op::Double => x.0.div_euclid(2) * 2,
      _ => x.0,
    };
    let end = match ops[0] {
      Op::Double => first + ((x.1 - first) as usize).div_ceil(2) as i64 * 2,
      _ => x.1,
    };
    let reads = ops[0].reads(first, end, weights[0]);
    let count = ops[1].rows(0, weights[1]).1;
    let stride = (end - first) as usize * N;

    Self {
      input,
      ops,
      weights,
      skip: (x.0 - first) as usize * N,
      reads,
      padded: vec![[0; N]; reads.len()],
      ring: vec![0; stride * count],
      stride,
      top: None,
      head: 0,
      split: Split::default(),
    }
  }

  /// Computes output row `y` into `out`.
  #[inline(always)]
  #[optimize(speed)]
  fn row(&mut self, y: i64, out: &mut [[u8; N]]) {
    let (top, count) = self.ops[1].rows(y, self.weights[1]);
    let next_slot = |slot: usize| if slot + 1 == count { 0 } else { slot + 1 };
    let advance = self
      .top
      .replace(top)
      .and_then(|previous| usize::try_from(top - previous).ok())
      .unwrap_or(count)
      .min(count);

    for offset in count - advance..count {
      self.horizontal(top + offset as i64);
      self.head = next_slot(self.head);
    }

    let mut rows: [&[u16]; MAX_TAPS] = [&[]; MAX_TAPS];
    let mut slot = self.head;

    for row in &mut rows[..count] {
      let begin = slot * self.stride + self.skip;

      *row = &self.ring[begin..][..out.len() * N];
      slot = next_slot(slot);
    }

    vertical(
      self.ops[1],
      self.weights[1],
      self.ops[0].fraction(),
      &rows[..count],
      y.rem_euclid(2) == 1,
      out.as_flattened_mut(),
    );
  }

  /// Writes the horizontal result for input row `y` to the head of the ring.
  #[inline(always)]
  #[optimize(speed)]
  fn horizontal(&mut self, y: i64) {
    let Self {
      input,
      ops,
      weights,
      reads,
      padded,
      ring,
      split,
      ..
    } = self;
    let start = self.stride * self.head;
    let out = &mut ring[start..][..self.stride];

    match input.row(y) {
      None => out.fill(0),
      Some(row) => {
        let x = input.spans[0];
        let row: &[[u8; N]] = if x.0 <= reads.0 && reads.1 <= x.1 {
          &row[(reads.0 - x.0) as usize..(reads.1 - x.0) as usize]
        } else {
          let overlap = reads.intersect(x);

          padded.fill([0; N]);
          if !overlap.is_empty() {
            padded[(overlap.0 - reads.0) as usize..(overlap.1 - reads.0) as usize]
              .copy_from_slice(&row[(overlap.0 - x.0) as usize..(overlap.1 - x.0) as usize]);
          }
          padded
        };

        horizontal(ops[0], weights[0], row, out, split);
      }
    }
  }
}

/// The horizontal step of `row`, the pixels the outputs read, into the pixels of `out`.
#[inline(always)]
#[optimize(speed)]
fn horizontal<const N: usize>(
  op: Op,
  weights: &[u16],
  row: &[[u8; N]],
  out: &mut [u16],
  split: &mut Split<N>,
) {
  match op {
    Op::Copy => {
      for (out, channel) in out.iter_mut().zip(row.as_flattened()) {
        *out = u16::from(*channel);
      }
    }
    Op::Halve => {
      // The even and odd pixels apart, so the taps of every output lie at the same offsets.
      let Split { even, odd, .. } = split;
      let pairs = row.as_chunks::<2>().0;

      even.resize(pairs.len(), [0; N]);
      odd.resize(pairs.len(), [0; N]);
      for ((even, odd), pair) in even.iter_mut().zip(odd.iter_mut()).zip(pairs) {
        *even = pair[0];
        *odd = pair[1];
      }

      let (even, odd) = (even.as_flattened(), odd.as_flattened());
      let taps = even.iter().zip(&odd[N..]).zip(odd.iter().zip(&even[N..]));

      for (out, ((a, d), (b, c))) in out.iter_mut().zip(taps) {
        *out = u16::from(*a) + u16::from(*d) + times3(u16::from(*b) + u16::from(*c));
      }
    }
    Op::Double => {
      // The even and odd outputs apart, then interleaved.
      let Split { halves, .. } = split;
      let row = row.as_flattened();
      let len = out.len() / 2;
      let tap = |offset: usize| &row[offset * N..][..len];

      for (half, outer) in halves.iter_mut().zip([tap(0), tap(2)]) {
        half.resize(len, 0);
        for (half, (outer, centre)) in half.iter_mut().zip(outer.iter().zip(tap(1))) {
          *half = u16::from(*outer) + times3(u16::from(*centre));
        }
      }

      let [even, odd] = halves.each_ref().map(|half| half.as_chunks::<N>().0);

      let pairs = out.as_chunks_mut::<N>().0.as_chunks_mut::<2>().0;

      for ([out_even, out_odd], (even, odd)) in pairs.iter_mut().zip(even.iter().zip(odd)) {
        *out_even = *even;
        *out_odd = *odd;
      }
    }
    Op::Gauss => {
      // The taps run outermost over contiguous channels, so each is one vectorized sweep.
      let radius = weights.len() - 1;
      let row = row.as_flattened();
      let len = out.len();
      let tap = |offset: usize| &row[offset * N..][..len];

      for (out, centre) in out.iter_mut().zip(tap(radius)) {
        *out = mul_q15(u16::from(*centre) << GAUSS_FRACTION, weights[0]);
      }
      for (distance, &weight) in weights.iter().enumerate().skip(1) {
        let pairs = tap(radius + distance).iter().zip(tap(radius - distance));

        for (out, (a, b)) in out.iter_mut().zip(pairs) {
          *out += mul_q15((u16::from(*a) + u16::from(*b)) << GAUSS_FRACTION, weight);
        }
      }
    }
  }
}

/// Scratch rows that resampling splits a row into.
#[derive(Default)]
struct Split<const N: usize> {
  even: Vec<[u8; N]>,
  odd: Vec<[u8; N]>,
  halves: [Vec<u16>; 2],
}

/// The vertical step into `out` from horizontal results with `fraction` fractional bits.
#[inline(always)]
#[optimize(speed)]
fn vertical(op: Op, weights: &[u16], fraction: u32, rows: &[&[u16]], odd: bool, out: &mut [u8]) {
  match op {
    Op::Copy => {
      for (out, a) in out.iter_mut().zip(rows[0]) {
        *out = round(*a, fraction);
      }
    }
    Op::Halve => {
      let taps = rows[0].iter().zip(rows[1]).zip(rows[2].iter().zip(rows[3]));

      for (out, ((a, b), (c, d))) in out.iter_mut().zip(taps) {
        *out = round(a + d + times3(b + c), fraction + 3);
      }
    }
    Op::Double => {
      // An even row is a quarter of the row above and three quarters of the one below it, an odd
      // row three quarters of that one and a quarter of the next.
      let outer = if odd { rows[2] } else { rows[0] };

      for (out, (a, b)) in out.iter_mut().zip(outer.iter().zip(rows[1])) {
        *out = round(a + times3(*b), fraction + 2);
      }
    }
    Op::Gauss => {
      let radius = weights.len() - 1;
      let scale = GAUSS_FRACTION - fraction;

      // A chunk of sums at a time, so they stay in registers across the taps.
      for (start, out) in (0..).step_by(GAUSS_LANES).zip(out.chunks_mut(GAUSS_LANES)) {
        let tap = |row: usize| &rows[row][start..][..out.len()];
        let mut sums = [0u16; GAUSS_LANES];
        let sums = &mut sums[..out.len()];

        for (sum, centre) in sums.iter_mut().zip(tap(radius)) {
          *sum = mul_q15(centre << scale, weights[0]);
        }
        for (distance, &weight) in weights.iter().enumerate().skip(1) {
          let pairs = tap(radius - distance).iter().zip(tap(radius + distance));

          for (sum, (above, below)) in sums.iter_mut().zip(pairs) {
            *sum += mul_q15((above + below) << scale, weight);
          }
        }
        for (out, sum) in out.iter_mut().zip(sums.iter()) {
          *out = round(*sum, GAUSS_FRACTION);
        }
      }
    }
  }
}

/// Channels a vertical Gaussian sums at once.
const GAUSS_LANES: usize = 256;

/// `value` times the Q15 `weight`, rounded, as Arm's `vqrdmulh` and x86's `pmulhrsw` compute it.
#[inline(always)]
fn mul_q15(value: u16, weight: u16) -> u16 {
  ((u32::from(value) * u32::from(weight) + (1 << 14)) >> 15) as u16
}

#[inline(always)]
fn times3(value: u16) -> u16 {
  value + (value << 1)
}

#[inline(always)]
fn round(value: u16, bits: u32) -> u8 {
  ((value + ((1 << bits) >> 1)) >> bits).min(255) as u8
}

/// Columns or rows from `.0` inclusive to `.1` exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Span(i64, i64);

impl Span {
  const EMPTY: Span = Span(0, 0);

  fn new(start: i64, end: i64) -> Span {
    if start < end {
      Span(start, end)
    } else {
      Self::EMPTY
    }
  }

  fn len(self) -> usize {
    (self.1 - self.0) as usize
  }

  fn is_empty(self) -> bool {
    self.0 >= self.1
  }

  fn contains(self, i: i64) -> bool {
    (self.0..self.1).contains(&i)
  }

  fn intersect(self, other: Span) -> Span {
    Span::new(self.0.max(other.0), self.1.min(other.1))
  }

  /// The span extended by `by` pixels on both sides.
  fn grow(self, by: i64) -> Span {
    self.map(|a, b| (a.saturating_sub(by), b.saturating_add(by)))
  }

  /// The pixels that halving this span makes non-zero.
  fn halved(self) -> Span {
    self.map(|a, b| ((a - 1).div_euclid(2), b.div_euclid(2) + 1))
  }

  /// The pixels that doubling this span makes non-zero, and that halving reads for it.
  fn doubled(self) -> Span {
    self.map(|a, b| (2 * a - 1, 2 * b + 1))
  }

  /// The coarser pixels that doubling into this span reads.
  fn doubling_reads(self) -> Span {
    self.map(|a, b| (a.div_euclid(2) - 1, (b - 1).div_euclid(2) + 2))
  }

  fn map(self, f: impl FnOnce(i64, i64) -> (i64, i64)) -> Span {
    if self.is_empty() {
      return Self::EMPTY;
    }

    let (a, b) = f(self.0, self.1);

    Span::new(a, b)
  }
}

/// The columns and rows of `placement`.
fn spans(placement: Placement) -> [Span; 2] {
  let span = |start: i32, len: u32| Span::new(start.into(), i64::from(start) + i64::from(len));

  [
    span(placement.left, placement.width),
    span(placement.top, placement.height),
  ]
}

fn intersect(a: [Span; 2], b: [Span; 2]) -> [Span; 2] {
  [a[0].intersect(b[0]), a[1].intersect(b[1])]
}

/// One axis of a blur.
struct Axis {
  halvings: usize,
  /// The weight of the centre followed by those of the distances 1, 2, …, summing to 2^15 over
  /// both sides; empty for an axis that isn't blurred.
  weights: Vec<u16>,
}

impl Axis {
  fn new(sigma: f32) -> Self {
    if !sigma.is_finite() || sigma <= MIN_SIGMA {
      return Self {
        halvings: 0,
        weights: Vec::new(),
      };
    }

    let sigma = f64::from(sigma);
    let mut variance = sigma * sigma;
    let mut halvings = 0;

    while variance > f64::from(MAX_DIRECT_SIGMA).powi(2) {
      variance = (variance - 1.5) / 4.0;
      halvings += 1;
    }

    let radius = (3.0 * variance.sqrt()).ceil() as usize;
    let exact: Vec<f64> = (0..=radius)
      .map(|i| (-((i * i) as f64) / (2.0 * variance)).exp())
      .collect();
    let total = exact[0] + 2.0 * exact[1..].iter().sum::<f64>();
    let mut weights: Vec<u16> = exact
      .iter()
      .map(|weight| (weight / total * 32768.0).round() as u16)
      .collect();
    let sum = u32::from(weights[0])
      + 2
        * weights[1..]
          .iter()
          .map(|&weight| u32::from(weight))
          .sum::<u32>();
    // The rounding error goes to the centre. A lone centre weight of 2^15 doesn't fit the 15-bit
    // range, and 2^15 - 1 leaves every 8-bit value unchanged.
    weights[0] = (u32::from(weights[0]) + 32768 - sum).min(32767) as u16;

    Self { halvings, weights }
  }
}

/// The pixels each pass computes along one axis.
struct Layout {
  /// The halved levels, indexed by level from 1.
  down: Vec<Span>,
  /// The Gaussian on the coarsest level and the levels doubled from it, indexed by level.
  up: Vec<Span>,
}

impl Layout {
  fn new(axis: &Axis, levels: usize, source: Span, target: Span) -> Self {
    let resampled = |level: usize, span: Span, resample: fn(Span) -> Span| {
      if level < axis.halvings {
        resample(span)
      } else {
        span
      }
    };
    let mut data = vec![source];
    let mut needed = vec![target];

    for level in 0..levels {
      data.push(resampled(level, data[level], Span::halved));
      needed.push(resampled(level, needed[level], Span::doubling_reads));
    }

    let radius = axis.weights.len().saturating_sub(1) as i64;
    let gauss = needed[levels].intersect(data[levels].grow(radius));
    let mut down = vec![Span::EMPTY; levels + 1];

    if levels > 0 {
      down[levels] = gauss.grow(radius).intersect(data[levels]);
    }

    for level in (1..levels).rev() {
      let read = resampled(level, down[level + 1], Span::doubled);

      down[level] = read.intersect(data[level]);
    }

    let mut up = vec![gauss; levels + 1];

    for level in (0..levels).rev() {
      let spread = resampled(level, up[level + 1], Span::doubled);

      up[level] = needed[level].intersect(spread);
    }

    Self { down, up }
  }
}

#[cfg(test)]
mod tests {
  use super::{
    Axis, BandedBlur, Image, Layout, Op, Placement, Point, Rows, Size, Span, blur_alpha,
    blur_alpha_region, blur_rgba_axes, reach, spans,
  };
  #[cfg(target_arch = "x86_64")]
  use crate::cpu::at_each_level;

  #[cfg(target_arch = "x86_64")]
  #[test]
  fn blur_is_the_same_at_each_vector_width() {
    let results = at_each_level(|| {
      let mut pixels: Vec<_> = (0_u32..257 * 170)
        .map(|i| i.wrapping_mul(0x9e37_79b9).to_le_bytes())
        .collect();

      blur_rgba_axes(&mut pixels, 257, 170, Point { x: 3.5, y: 2.0 });
      pixels
    });

    assert!(results.windows(2).all(|pair| pair[0] == pair[1]));
  }

  #[test]
  fn reused_blur_rows_match_fresh_rows_across_band_boundaries_and_jumps() {
    let pixels: Vec<_> = (0..32 * 160).map(|i| [(i * 31 + i / 32) as u8]).collect();
    let x = Span(-3, 29);
    let image = Image::new(&pixels, [x, Span(-12, 148)]);
    let axis = Axis::new(2.0);

    for op in [Op::Copy, Op::Double, Op::Halve, Op::Gauss] {
      let fresh = || Rows::new(image, [Op::Copy, op], [&[], &axis.weights], x);
      let mut rows = fresh();

      for y in (-15..68).chain([67, 68, 75, 130, 62, 63, 64, 2, -4, -3]) {
        let mut expected = [[0]; 32];
        let mut actual = [[0]; 32];

        fresh().row(y, &mut expected);
        rows.row(y, &mut actual);
        assert_eq!(actual, expected, "{op:?} at {y}");
      }
    }
  }

  #[test]
  fn an_image_blurs_the_same_in_bands_and_parts() {
    let image = Size {
      width: 211,
      height: 307,
    };
    let source = Placement {
      left: 13,
      top: 29,
      width: 150,
      height: 230,
    };
    let pixels: Vec<u8> = (0..source.width * source.height)
      .flat_map(|index| (index / 7).wrapping_mul(0x9e37_79b9).to_le_bytes())
      .collect();
    let whole = Placement {
      left: 0,
      top: 0,
      width: image.width,
      height: image.height,
    };
    let place = |pixels: &[u8], at: Placement, region: Placement| {
      let mut target = vec![[0u8; 4]; region.width as usize * region.height as usize];

      Image::new(pixels.as_chunks::<4>().0, spans(at)).copy_to(&mut target, spans(region));
      target
    };

    for sigma in [
      Point { x: 2.5, y: 2.5 },
      Point { x: 9.0, y: 9.0 },
      Point { x: 40.0, y: 6.0 },
      Point { x: 0.0, y: 21.0 },
      Point { x: 17.0, y: 0.0 },
    ] {
      let mut expected = place(&pixels, source, whole);

      blur_rgba_axes(&mut expected, 211, 307, sigma);
      for region in [
        whole,
        Placement {
          left: 50,
          top: 101,
          width: 33,
          height: 1,
        },
        Placement {
          left: -9,
          top: 200,
          width: 100,
          height: 150,
        },
      ] {
        for band_rows in [1, 16, 50, 64, u32::MAX] {
          let mut blur = BandedBlur::new(sigma, image, source, region, band_rows).expect("halves");

          for (index, band) in blur.bands().into_iter().enumerate() {
            let band_pixels = place(&pixels, source, band);

            blur.read(index, &band_pixels, band);
          }
          assert!(
            blur.region(region) == place(expected.as_flattened(), whole, region).as_flattened(),
            "{sigma:?} in {region:?} by bands of {band_rows}"
          );
        }
      }
    }
  }

  #[test]
  fn dimensions_whose_product_overflows_leave_the_pixels_alone() {
    let mut pixels = [[255u8; 4]];

    blur_rgba_axes(&mut pixels, usize::MAX, 2, Point { x: 2.0, y: 2.0 });

    assert_eq!(pixels, [[255; 4]]);
  }

  #[test]
  fn a_blur_keeps_the_ink_it_spreads() {
    let (width, height) = (61, 61);

    for sigma in [2.0, 4.0] {
      let mut alpha = vec![0u8; width * height];

      for row in 25..36 {
        alpha[row * width + 25..row * width + 36].fill(255);
      }
      let before: u32 = alpha.iter().map(|&value| u32::from(value)).sum();

      blur_alpha(&mut alpha, width, height, sigma);

      let after: u32 = alpha.iter().map(|&value| u32::from(value)).sum();

      assert!(before.abs_diff(after) * 100 < before, "sigma {sigma}");
      assert!(alpha[30 * width + 30] < 255);
      assert!(alpha[30 * width + 30] > alpha[30 * width + 40]);
    }
  }

  /// A band blurs across into a profile with its own variance plus that of the sigma asked for.
  #[test]
  fn a_band_spreads_by_the_sigma() {
    let (width, height, band) = (8, 1001, 40);

    for sigma in [0.6f64, 1.5, 3.0, 7.0, 20.0, 60.0] {
      let mut pixels = vec![[0u8; 4]; width * height];

      pixels[(height - band) / 2 * width..(height + band) / 2 * width].fill([255; 4]);
      blur_rgba_axes(
        &mut pixels,
        width,
        height,
        Point {
          x: 0.0,
          y: sigma as f32,
        },
      );

      let profile: Vec<f64> = pixels
        .chunks_exact(width)
        .map(|row| f64::from(row[width / 2][3]))
        .collect();
      let total: f64 = profile.iter().sum();
      let mean = profile
        .iter()
        .enumerate()
        .map(|(y, value)| y as f64 * value)
        .sum::<f64>()
        / total;
      let variance = profile
        .iter()
        .enumerate()
        .map(|(y, value)| (y as f64 - mean).powi(2) * value)
        .sum::<f64>()
        / total;

      let spread = (variance - (band * band - 1) as f64 / 12.0).sqrt();

      assert!(
        (spread - sigma).abs() < 0.05 * sigma + 0.15,
        "sigma {sigma} spread {spread}"
      );
    }
  }

  /// No pixel spreads past [`reach`], so a source cut that far out blurs as the whole one does.
  #[test]
  fn the_reach_covers_the_support() {
    let mut sigma = 0.031f32;

    while sigma < 2000.0 {
      let axis = Axis::new(sigma);
      let everywhere = Span(i64::MIN / 4, i64::MAX / 4);
      let layout = Layout::new(&axis, axis.halvings, Span(0, 1), everywhere);

      assert!((-layout.up[0].0) as f32 <= reach(sigma), "sigma {sigma}");
      sigma *= 1.01;
    }
  }

  #[test]
  fn a_sigma_of_zero_on_one_axis_leaves_that_axis_alone() {
    let (width, height) = (15, 7);
    let mut pixels = vec![[0u8; 4]; width * height];

    pixels[3 * width + 7] = [255; 4];
    blur_rgba_axes(&mut pixels, width, height, Point { x: 2.0, y: 0.0 });

    assert!(pixels[3 * width + 5][3] > 0);
    assert!(pixels[2 * width + 7].iter().all(|channel| *channel == 0));
    assert!(pixels[4 * width + 7].iter().all(|channel| *channel == 0));

    let mut pixels = vec![[0u8; 4]; width * height];

    pixels[3 * width + 7] = [255; 4];
    blur_rgba_axes(&mut pixels, width, height, Point { x: 0.0, y: 2.0 });

    assert!(pixels[width + 7][3] > 0);
    assert!(pixels[3 * width + 6].iter().all(|channel| *channel == 0));
  }

  #[test]
  fn a_large_sigma_on_one_axis_still_blurs_the_other() {
    let (width, height) = (32, 32);
    let blurred = |y: f32| {
      let mut pixels = vec![[0u8; 4]; width * height];

      pixels[12 * width..20 * width].fill([255; 4]);
      blur_rgba_axes(&mut pixels, width, height, Point { x: 400.0, y });
      pixels
    };

    assert!(blurred(1.0)[11 * width + 16][3] > 0);
    assert_eq!(blurred(0.0)[11 * width + 16][3], 0);
  }

  #[test]
  fn a_small_sigma_uses_a_symmetric_kernel() {
    let (width, height) = (9, 1);
    let mut pixels = vec![[0u8; 4]; width * height];

    pixels[4] = [255; 4];
    blur_rgba_axes(&mut pixels, width, height, Point { x: 1.0, y: 1.0 });

    assert_eq!(pixels[3], pixels[5]);
    assert_eq!(pixels[2], pixels[6]);
    assert!(pixels[4][3] > pixels[3][3]);
  }

  /// A mask that does not fill its placement blurs to a transparent region, as `blur` leaves
  /// pixels of the wrong length alone.
  #[test]
  fn a_short_mask_blurs_to_a_transparent_region() {
    let mask_at = Placement {
      left: 2,
      top: 2,
      width: 4,
      height: 4,
    };
    let region = Placement {
      left: 0,
      top: 0,
      width: 8,
      height: 8,
    };
    let image = Size {
      width: 8,
      height: 8,
    };

    for sigma in [2.0, 200.0] {
      assert_eq!(
        blur_alpha_region(&[255; 3], mask_at, image, region, Point::new(sigma, sigma)),
        [0; 64]
      );
    }
  }

  /// A mask beside the image on one axis and across it on the other blurs to a transparent region.
  #[test]
  fn a_mask_beside_the_image_blurs_to_a_transparent_region() {
    let image = Size {
      width: 8,
      height: 8,
    };
    let region = Placement {
      left: 0,
      top: 0,
      width: 8,
      height: 8,
    };

    for (left, top) in [(9, 2), (2, 9), (-3, 2), (2, -3)] {
      let mask_at = Placement {
        left,
        top,
        width: 1,
        height: 1,
      };

      assert_eq!(
        blur_alpha_region(&[255], mask_at, image, region, Point::new(2.0, 2.0)),
        [0; 64],
        "mask at ({left}, {top})"
      );
    }
  }

  #[test]
  fn a_placement_past_i32_keeps_its_far_edge() {
    let wide = Placement {
      left: 0,
      top: -5,
      width: 1 << 31,
      height: u32::MAX,
    };

    assert_eq!(
      spans(wide),
      [Span(0, 1 << 31), Span(-5, i64::from(u32::MAX) - 5)]
    );
  }

  #[test]
  fn a_sigma_past_any_image_blurs_without_overflow() {
    let at = Placement {
      left: 0,
      top: 0,
      width: 4,
      height: 4,
    };
    let blurred = blur_alpha_region(
      &[255; 16],
      at,
      Size {
        width: 4,
        height: 4,
      },
      at,
      Point::new(1e30, 1e30),
    );

    assert_eq!(blurred.len(), 16);
  }

  /// An image filter blurs no wider than Skia's `SkBlurImageFilter` lets it.
  #[test]
  fn an_image_filter_blur_stops_widening_at_the_skia_cap() {
    let (width, height) = (3, 4001);
    let blurred = |sigma: f32| {
      let mut pixels = vec![[0u8; 4]; width * height];

      pixels[(height - 1000) / 2 * width..(height + 1000) / 2 * width].fill([255; 4]);
      blur_rgba_axes(&mut pixels, width, height, Point { x: 0.0, y: sigma });
      pixels
    };

    assert!(blurred(1000.0) == blurred(532.0));
    assert!(blurred(500.0) != blurred(532.0));
  }

  /// The coverage of a box with rounded corners, antialiased, as a shadow's mask is.
  fn rounded_box(width: u32, height: u32, radius: f32) -> Vec<u8> {
    (0..height)
      .flat_map(|row| (0..width).map(move |column| (column, row)))
      .map(|(column, row)| {
        let (x, y) = (column as f32 + 0.5, row as f32 + 0.5);
        let inside_x = (radius - x).max(x - (width as f32 - radius)).max(0.0);
        let inside_y = (radius - y).max(y - (height as f32 - radius)).max(0.0);
        let distance = (inside_x * inside_x + inside_y * inside_y).sqrt();

        ((radius - distance + 0.5).clamp(0.0, 1.0) * 255.0) as u8
      })
      .collect()
  }

  /// The pixels of `region` that blurring the whole `image` with `mask` at `mask_at` leaves.
  fn whole_image_region(
    mask: &[u8],
    mask_at: Placement,
    image: Size<u32>,
    region: Placement,
    sigma: f32,
  ) -> Vec<u8> {
    let mut whole = vec![0u8; (image.width * image.height) as usize];

    for (row, source) in mask.chunks_exact(mask_at.width as usize).enumerate() {
      let top = mask_at.top + row as i32;

      if !(0..image.height as i32).contains(&top) {
        continue;
      }
      for (column, value) in source.iter().enumerate() {
        let left = mask_at.left + column as i32;

        if (0..image.width as i32).contains(&left) {
          whole[top as usize * image.width as usize + left as usize] = *value;
        }
      }
    }
    blur_alpha(
      &mut whole,
      image.width as usize,
      image.height as usize,
      sigma,
    );

    (region.top..region.bottom())
      .flat_map(|row| {
        let start = row as usize * image.width as usize + region.left as usize;

        whole[start..start + region.width as usize].iter().copied()
      })
      .collect()
  }

  #[test]
  fn a_shadow_with_unequal_axes_matches_the_padded_image() {
    let image = Size::new(133, 92);
    let target = Placement {
      left: 0,
      top: 0,
      width: image.width,
      height: image.height,
    };
    let at = Placement {
      left: 37,
      top: 19,
      width: 33,
      height: 47,
    };
    let mask = rounded_box(at.width, at.height, 7.0);
    for sigma in [
      Point::new(0.0, 7.5),
      Point::new(3.1, 0.0),
      Point::new(9.0, 2.3),
    ] {
      let width = image.width as usize;
      let mut padded = vec![0; width * image.height as usize];
      for (dst, src) in padded
        .chunks_exact_mut(width)
        .skip(at.top as usize)
        .zip(mask.chunks_exact(at.width as usize))
      {
        dst[at.left as usize..at.right() as usize].copy_from_slice(src);
      }
      super::blur_alpha_axes(&mut padded, width, image.height as usize, sigma);
      assert_eq!(blur_alpha_region(&mask, at, image, target, sigma), padded);
    }
  }

  /// A box's mask blurs to the pixels the whole image blurs to, whichever part the region reaches.
  #[test]
  fn a_box_region_blurs_as_the_whole_image_does() {
    for (width, height, radius) in [
      (300, 220, 0.0),
      (300, 220, 24.0),
      (411, 97, 40.0),
      (64, 400, 9.0),
      (173, 181, 3.5),
    ] {
      let mask = rounded_box(width, height, radius);

      for sigma in [0.6, 2.0, 7.5, 12.5, 30.0] {
        let reach = (3.0_f32 * sigma).ceil() as u32 + 4;
        let image = Size {
          width: width + 2 * reach + 11,
          height: height + 2 * reach + 9,
        };
        let mask_at = Placement {
          left: reach as i32 + 6,
          top: reach as i32 + 4,
          width,
          height,
        };
        let regions = [
          (0, 0, image.width, image.height),
          (0, 0, image.width / 2 + 3, image.height),
          (
            mask_at.left as u32 + width / 3,
            mask_at.top as u32 + height / 3,
            width / 3,
            height / 3,
          ),
          (0, image.height / 2 - 2, image.width, 5),
          (image.width / 2 - 2, 0, 5, image.height),
          (image.width - 40, image.height - 30, 40, 30),
        ];

        for (left, top, region_width, region_height) in regions {
          let region = Placement {
            left: left as i32,
            top: top as i32,
            width: region_width,
            height: region_height,
          };

          assert_eq!(
            blur_alpha_region(&mask, mask_at, image, region, Point::new(sigma, sigma)),
            whole_image_region(&mask, mask_at, image, region, sigma),
            "box {width}x{height} radius {radius} sigma {sigma} region {region:?}"
          );
        }
      }
    }
  }

  /// A region blurs to the pixels the whole image blurs to, for any sigma and a mask the image
  /// clips.
  #[test]
  fn a_region_blurs_as_the_whole_image_does() {
    let image = Size {
      width: 360,
      height: 280,
    };
    let regions = [
      Placement {
        left: 0,
        top: 0,
        width: 360,
        height: 280,
      },
      Placement {
        left: 17,
        top: 203,
        width: 150,
        height: 77,
      },
      Placement {
        left: 330,
        top: 3,
        width: 30,
        height: 40,
      },
    ];

    for mask_at in [
      Placement {
        left: 90,
        top: 70,
        width: 113,
        height: 61,
      },
      Placement {
        left: -40,
        top: 250,
        width: 113,
        height: 61,
      },
    ] {
      let mask: Vec<u8> = (0..mask_at.width * mask_at.height)
        .map(|index| (index.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect();

      for sigma in [
        -1e30, -50.0, 0.0, 0.02, 0.5, 1.7, 3.0, 11.0, 40.0, 134.0, 190.0, 400.0,
      ] {
        for region in regions {
          assert_eq!(
            blur_alpha_region(&mask, mask_at, image, region, Point::new(sigma, sigma)),
            whole_image_region(&mask, mask_at, image, region, sigma),
            "mask {mask_at:?} sigma {sigma} region {region:?}"
          );
        }
      }
    }
  }
}
