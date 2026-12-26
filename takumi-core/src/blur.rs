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

use crate::geometry::{Placement, Point, Size};

/// Smallest sigma that blurs, Skia's `SkBlurEngine::IsEffectivelyIdentity`.
pub const MIN_SIGMA: f32 = 0.03;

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
#[inline]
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
  sigma: f32,
) -> Vec<u8> {
  let mut pixels = vec![[0u8; 1]; region.width as usize * region.height as usize];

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
  let reach = reach(sigma).ceil() as i64;
  // The image clips the mask, as it would once drawn into it, and no pixel past the blur's reach
  // of the region touches it.
  let footprint = intersect(image, region.map(|span| span.grow(reach)));
  let Some(source) = Image::new(mask.as_chunks::<1>().0, spans(mask_at)).within(footprint) else {
    return pixels.into_flattened();
  };
  let blur = Blur::new(
    Point { x: sigma, y: sigma },
    source.spans,
    intersect(region, image),
  );

  blur.run(source, &mut pixels, region);
  pixels.into_flattened()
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
#[cfg_attr(target_arch = "wasm32", allow(unused_variables))]
fn horizontal<const N: usize>(
  op: Op,
  weights: &[u16],
  row: &[[u8; N]],
  out: &mut [u16],
  split: &mut Split<N>,
) {
  match op {
    #[cfg(target_arch = "wasm32")]
    Op::Copy => words::copy_row(row.as_flattened(), out),
    #[cfg(target_arch = "wasm32")]
    Op::Halve => words::halve_row::<N>(row.as_flattened(), out),
    #[cfg(target_arch = "wasm32")]
    Op::Double => words::double_row::<N>(row.as_flattened(), out),
    #[cfg(not(target_arch = "wasm32"))]
    Op::Copy => {
      for (out, channel) in out.iter_mut().zip(row.as_flattened()) {
        *out = u16::from(*channel);
      }
    }
    #[cfg(not(target_arch = "wasm32"))]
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
    #[cfg(not(target_arch = "wasm32"))]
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
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    Op::Gauss => lanes::gauss_row(weights, N, row.as_flattened(), out),
    #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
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
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
#[derive(Default)]
struct Split<const N: usize> {
  even: Vec<[u8; N]>,
  odd: Vec<[u8; N]>,
  halves: [Vec<u16>; 2],
}

/// The vertical step into `out` from horizontal results with `fraction` fractional bits.
#[inline(always)]
fn vertical(op: Op, weights: &[u16], fraction: u32, rows: &[&[u16]], odd: bool, out: &mut [u8]) {
  match op {
    #[cfg(target_arch = "wasm32")]
    Op::Copy | Op::Halve | Op::Double => words::vertical(op, fraction, rows, odd, out),
    #[cfg(not(target_arch = "wasm32"))]
    Op::Copy => {
      for (out, a) in out.iter_mut().zip(rows[0]) {
        *out = round(*a, fraction);
      }
    }
    #[cfg(not(target_arch = "wasm32"))]
    Op::Halve => {
      let taps = rows[0].iter().zip(rows[1]).zip(rows[2].iter().zip(rows[3]));

      for (out, ((a, b), (c, d))) in out.iter_mut().zip(taps) {
        *out = round(a + d + times3(b + c), fraction + 3);
      }
    }
    #[cfg(not(target_arch = "wasm32"))]
    Op::Double => {
      // An even row is a quarter of the row above and three quarters of the one below it, an odd
      // row three quarters of that one and a quarter of the next.
      let outer = if odd { rows[2] } else { rows[0] };

      for (out, (a, b)) in out.iter_mut().zip(outer.iter().zip(rows[1])) {
        *out = round(a + times3(*b), fraction + 2);
      }
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    Op::Gauss => lanes::gauss_column(weights, GAUSS_FRACTION - fraction, rows, out),
    #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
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
#[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
const GAUSS_LANES: usize = 256;

/// `value` times the Q15 `weight`, rounded, as Arm's `vqrdmulh` and x86's `pmulhrsw` compute it.
#[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
#[inline(always)]
fn mul_q15(value: u16, weight: u16) -> u16 {
  ((u32::from(value) * u32::from(weight) + (1 << 14)) >> 15) as u16
}

#[inline(always)]
fn times3(value: u16) -> u16 {
  value + (value << 1)
}

#[cfg(any(not(all(target_arch = "wasm32", target_feature = "simd128")), test))]
#[inline(always)]
fn round(value: u16, bits: u32) -> u8 {
  ((value + ((1 << bits) >> 1)) >> bits).min(255) as u8
}

/// The Copy, Halve and Double steps on four 16-bit lanes of a word at a time, for the WASM build,
/// whose opt-level leaves their loops scalar. Inlined so they compile at the caller's opt-level.
#[cfg(any(target_arch = "wasm32", test))]
mod words {
  use super::{Op, times3};

  /// One in every lane.
  const LANES: u64 = 0x0001_0001_0001_0001;

  /// The low byte of every lane.
  const BYTES: u64 = 0x00ff * LANES;

  #[inline(always)]
  pub(super) fn copy_row(row: &[u8], out: &mut [u16]) {
    let (words, tail) = out.as_chunks_mut::<4>();
    let (bytes, rest) = row.as_chunks::<4>();

    for (out, bytes) in words.iter_mut().zip(bytes) {
      *out = split(widen(*bytes));
    }
    for (out, byte) in tail.iter_mut().zip(rest) {
      *out = u16::from(*byte);
    }
  }

  /// The horizontal halving of `row`, two pixels of `N` channels for each output and two more.
  #[inline(always)]
  pub(super) fn halve_row<const N: usize>(row: &[u8], out: &mut [u16]) {
    let words = row.as_chunks::<8>().0;
    let mut done = 0;

    for (out, (word, next)) in out
      .as_chunks_mut::<4>()
      .0
      .iter_mut()
      .zip(words.iter().zip(words.iter().skip(1)))
    {
      let (word, next) = (u64::from_le_bytes(*word), u64::from_le_bytes(*next));
      let [a, b, c, d] = if N == 1 {
        let (even, odd) = (word & BYTES, word >> 8 & BYTES);

        [
          even,
          odd,
          even >> 16 | (next & 0xff) << 48,
          odd >> 16 | (next >> 8 & 0xff) << 48,
        ]
      } else {
        [word, word >> 32, next, next >> 32].map(|pixel| widen((pixel as u32).to_le_bytes()))
      };

      *out = split(a + d + times3_lanes(b + c));
      done += 4;
    }
    for (index, out) in out.iter_mut().enumerate().skip(done) {
      let start = 2 * (index - index % N) + index % N;
      let tap = |pixel: usize| u16::from(row[start + pixel * N]);

      *out = tap(0) + tap(3) + times3(tap(1) + tap(2));
    }
  }

  /// The horizontal doubling of `row`, one pixel of `N` channels for every two outputs and two
  /// more.
  #[inline(always)]
  pub(super) fn double_row<const N: usize>(row: &[u8], out: &mut [u16]) {
    let load = |start: usize| {
      let mut bytes = [0; 4];

      bytes.copy_from_slice(&row[start..start + 4]);
      widen(bytes)
    };
    let mut done = 0;

    for out in out.as_chunks_mut::<8>().0 {
      let centre = times3_lanes(load(done + N));
      let even = split(load(done) + centre);
      let odd = split(load(done + 2 * N) + centre);

      *out = if N == 1 {
        [
          even[0], odd[0], even[1], odd[1], even[2], odd[2], even[3], odd[3],
        ]
      } else {
        [
          even[0], even[1], even[2], even[3], odd[0], odd[1], odd[2], odd[3],
        ]
      };
      done += 4;
    }
    // Only a single channel leaves outputs past the last whole word.
    for (index, out) in (done..).zip(out[2 * done..].as_chunks_mut::<2>().0) {
      let centre = times3(u16::from(row[index + 1]));

      *out = [
        u16::from(row[index]) + centre,
        u16::from(row[index + 2]) + centre,
      ];
    }
  }

  /// [`super::vertical`] for the steps with integer weights.
  #[inline(always)]
  pub(super) fn vertical(op: Op, fraction: u32, rows: &[&[u16]], odd: bool, out: &mut [u8]) {
    match op {
      Op::Halve => narrow_sums(
        [rows[0], rows[1], rows[2], rows[3]],
        fraction + 3,
        out,
        |[a, b, c, d]| a + d + times3_lanes(b + c),
      ),
      Op::Double => narrow_sums(
        [if odd { rows[2] } else { rows[0] }, rows[1]],
        fraction + 2,
        out,
        |[a, b]| a + times3_lanes(b),
      ),
      _ => narrow_sums([rows[0]], fraction, out, |[a]| a),
    }
  }

  /// Rounds `sum` of the lanes of `rows` down by `bits` into `out`. No sum exceeds 255 after that.
  #[inline(always)]
  fn narrow_sums<const K: usize>(
    rows: [&[u16]; K],
    bits: u32,
    out: &mut [u8],
    sum: impl Fn([u64; K]) -> u64,
  ) {
    let half = u64::from((1u16 << bits) >> 1) * LANES;
    let round = |lanes: [u64; K]| narrow((sum(lanes) + half) >> bits & BYTES);
    let len = out.len();
    let rows = rows.map(|row| &row[..len]);
    let words = rows.map(|row| row.as_chunks::<4>().0);
    let (chunks, tail) = out.as_chunks_mut::<4>();

    for (index, out) in chunks.iter_mut().enumerate() {
      *out = round(words.map(|words| join(words[index])));
    }
    for (index, out) in (len - tail.len()..).zip(tail) {
      *out = round(rows.map(|row| u64::from(row[index])))[0];
    }
  }

  #[inline(always)]
  fn widen(bytes: [u8; 4]) -> u64 {
    let word = u64::from(u32::from_le_bytes(bytes));
    let word = (word | word << 16) & 0x0000_ffff_0000_ffff;

    (word | word << 8) & BYTES
  }

  #[inline(always)]
  fn narrow(word: u64) -> [u8; 4] {
    let word = (word | word >> 8) & 0x0000_ffff_0000_ffff;

    ((word | word >> 16) as u32).to_le_bytes()
  }

  #[inline(always)]
  fn join([a, b, c, d]: [u16; 4]) -> u64 {
    u64::from(a) | u64::from(b) << 16 | u64::from(c) << 32 | u64::from(d) << 48
  }

  #[inline(always)]
  pub(super) fn split(word: u64) -> [u16; 4] {
    [
      word as u16,
      (word >> 16) as u16,
      (word >> 32) as u16,
      (word >> 48) as u16,
    ]
  }

  #[inline(always)]
  fn times3_lanes(word: u64) -> u64 {
    word + (word << 1)
  }
}

/// Both Gaussians on eight channels at a time, for the WASM build. Inlined as [`words`] is.
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
mod lanes {
  use std::arch::wasm32::*;

  use super::{GAUSS_FRACTION, words::split};

  /// The horizontal Gaussian of `row`, pixels of `channels` channels, into `out`.
  #[inline(always)]
  pub(super) fn gauss_row(weights: &[u16], channels: usize, row: &[u8], out: &mut [u16]) {
    for (index, out) in out.chunks_mut(8).enumerate() {
      let sum = gauss(weights, GAUSS_FRACTION, |tap| {
        let bytes = load(row, 8 * index + tap * channels);

        u16x8_extend_low_u8x16(u64x2(u64::from_le_bytes(bytes), 0))
      });
      let [a, b, c, d] = split(u64x2_extract_lane::<0>(sum));
      let [e, f, g, h] = split(u64x2_extract_lane::<1>(sum));
      let lanes = [a, b, c, d, e, f, g, h];

      match out.first_chunk_mut::<8>() {
        Some(out) => *out = lanes,
        None => out.copy_from_slice(&lanes[..out.len()]),
      }
    }
  }

  /// The vertical Gaussian of `rows` into `out`, `scale` bits short of the horizontal one.
  #[inline(always)]
  pub(super) fn gauss_column(weights: &[u16], scale: u32, rows: &[&[u16]], out: &mut [u8]) {
    let half = u16x8_splat(1 << (GAUSS_FRACTION - 1));

    for (index, out) in out.chunks_mut(8).enumerate() {
      let sum = gauss(weights, scale, |tap| {
        let v: [u16; 8] = load(rows[tap], 8 * index);

        u16x8(v[0], v[1], v[2], v[3], v[4], v[5], v[6], v[7])
      });
      let rounded = u16x8_shr(u16x8_add(sum, half), GAUSS_FRACTION);
      let bytes = u64x2_extract_lane::<0>(u8x16_narrow_i16x8(rounded, rounded)).to_le_bytes();

      match out.first_chunk_mut::<8>() {
        Some(out) => *out = bytes,
        None => out.copy_from_slice(&bytes[..out.len()]),
      }
    }
  }

  /// Eight sums of the Gaussian over the lanes of each tap, `scale` bits up. Every term stays
  /// below 2^15, where `i16x8_q15mulr_sat` is `mul_q15`.
  #[inline(always)]
  fn gauss(weights: &[u16], scale: u32, tap: impl Fn(usize) -> v128) -> v128 {
    let radius = weights.len() - 1;
    let weigh =
      |lanes, weight: u16| i16x8_q15mulr_sat(u16x8_shl(lanes, scale), i16x8_splat(weight as i16));
    let mut sum = weigh(tap(radius), weights[0]);

    for (distance, &weight) in weights.iter().enumerate().skip(1) {
      let pair = u16x8_add(tap(radius - distance), tap(radius + distance));

      sum = u16x8_add(sum, weigh(pair, weight));
    }
    sum
  }

  /// The eight values of `row` from `at`, zero past its end.
  #[inline(always)]
  fn load<T: Copy + Default>(row: &[T], at: usize) -> [T; 8] {
    match row.get(at..).and_then(<[T]>::first_chunk::<8>) {
      Some(values) => *values,
      None => {
        let mut values = [T::default(); 8];

        for (value, from) in values.iter_mut().zip(row.iter().skip(at)) {
          *value = *from;
        }
        values
      }
    }
  }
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

    while variance > 4.0 {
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
    Axis, Image, Layout, Op, Placement, Point, Rows, Size, Span, Split, blur_alpha,
    blur_alpha_region, blur_rgba_axes, horizontal, reach, spans, vertical, words,
  };

  /// The word forms the WASM build runs match the loops the native build runs, at every length.
  #[test]
  fn word_steps_match_the_channel_loops() {
    fn check<const N: usize>(len: usize, value: impl Fn(usize) -> u8) {
      let pixels = |count: usize| -> Vec<[u8; N]> {
        (0..count)
          .map(|i| std::array::from_fn(|c| value(i * N + c)))
          .collect()
      };
      let mut split = Split::default();

      for (op, reads, outputs) in [
        (Op::Copy, len, len),
        (Op::Halve, 2 * len + 2, len),
        (Op::Double, len + 2, 2 * len),
      ] {
        let row = pixels(reads);
        let mut expected = vec![0; outputs * N];
        let mut actual = vec![0; outputs * N];

        horizontal(op, &[], &row, &mut expected, &mut split);
        match op {
          Op::Halve => words::halve_row::<N>(row.as_flattened(), &mut actual),
          Op::Double => words::double_row::<N>(row.as_flattened(), &mut actual),
          _ => words::copy_row(row.as_flattened(), &mut actual),
        }
        assert_eq!(actual, expected, "{op:?} across {len} pixels of {N}");
      }

      for (op, fraction) in [(Op::Copy, 0), (Op::Halve, 3), (Op::Double, 2)] {
        for fraction in [0, fraction] {
          let rows: [Vec<u16>; 4] = std::array::from_fn(|row| {
            (0..len)
              .map(|i| u16::from(value(i * 4 + row)) << fraction)
              .collect()
          });
          let rows = rows.each_ref().map(Vec::as_slice);

          for odd in [false, true] {
            let mut expected = vec![0; len];
            let mut actual = vec![0; len];

            vertical(op, &[], fraction, &rows, odd, &mut expected);
            words::vertical(op, fraction, &rows, odd, &mut actual);
            assert_eq!(actual, expected, "{op:?} down {len} channels");
          }
        }
      }
    }

    for len in 1..40 {
      for value in [(|i| (i * 151 + i / 7) as u8) as fn(usize) -> u8, |_| 255] {
        check::<1>(len, value);
        check::<4>(len, value);
      }
    }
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
        blur_alpha_region(&[255; 3], mask_at, image, region, sigma),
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
        blur_alpha_region(&[255], mask_at, image, region, 2.0),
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
      1e30,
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
            blur_alpha_region(&mask, mask_at, image, region, sigma),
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
            blur_alpha_region(&mask, mask_at, image, region, sigma),
            whole_image_region(&mask, mask_at, image, region, sigma),
            "mask {mask_at:?} sigma {sigma} region {region:?}"
          );
        }
      }
    }
  }
}
