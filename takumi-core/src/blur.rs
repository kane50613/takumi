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

/// Blurs premultiplied RGBA pixels in place, treating pixels past the edges as transparent.
// Inlined so the loops compile at the caller's opt-level, not takumi-core's "z".
#[inline]
pub fn blur_rgba(pixels: &mut [[u8; 4]], width: usize, height: usize, sigma: f32) {
  blur_rgba_axes(pixels, width, height, Point { x: sigma, y: sigma });
}

/// Blurs premultiplied RGBA pixels in place with a sigma for each axis, as `feGaussianBlur` has,
/// capped as Skia's `SkBlurImageFilter` caps every image filter's blur.
#[inline]
pub fn blur_rgba_axes(pixels: &mut [[u8; 4]], width: usize, height: usize, sigma: Point<f32>) {
  let cap = |sigma: f32| {
    if sigma > MAX_IMAGE_FILTER_SIGMA {
      MAX_IMAGE_FILTER_SIGMA
    } else {
      sigma
    }
  };

  blur_in_place(pixels, width, height, sigma.map(cap));
}

/// Skia's `kMaxSigma` in `SkBlurImageFilter.cpp`.
const MAX_IMAGE_FILTER_SIGMA: f32 = 532.0;

/// Blurs an alpha mask in place, as [`blur_rgba`] does.
#[inline]
pub fn blur_alpha(alpha: &mut [u8], width: usize, height: usize, sigma: f32) {
  blur_in_place(
    alpha.as_chunks_mut::<1>().0,
    width,
    height,
    Point { x: sigma, y: sigma },
  );
}

/// Blurs an alpha mask in place with a sigma for each axis, capped as [`blur_rgba_axes`] does.
#[inline]
pub fn blur_alpha_axes(alpha: &mut [u8], width: usize, height: usize, sigma: Point<f32>) {
  let cap = |sigma: f32| {
    if sigma > MAX_IMAGE_FILTER_SIGMA {
      MAX_IMAGE_FILTER_SIGMA
    } else {
      sigma
    }
  };

  blur_in_place(alpha.as_chunks_mut::<1>().0, width, height, sigma.map(cap));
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
  blur_region(mask.as_chunks::<1>().0, mask_at, image, region, sigma).into_flattened()
}

/// The pixels of `region` that [`blur_rgba`] leaves of `source` at `source_at`, blurring nothing
/// else.
#[inline]
pub fn blur_rgba_region(
  source: &[[u8; 4]],
  source_at: Placement,
  image: Size<u32>,
  region: Placement,
  sigma: f32,
) -> Vec<[u8; 4]> {
  let sigma = if sigma > MAX_IMAGE_FILTER_SIGMA {
    MAX_IMAGE_FILTER_SIGMA
  } else {
    sigma
  };

  blur_region(source, source_at, image, region, sigma)
}

/// Blurs `region` from `canvas` (with row stride `canvas_width`) as if `region` were grown by
/// `padding` pixels on every side by mirroring its own pixels across its edges, without allocating
/// the padded intermediate buffer.
#[inline]
pub fn blur_rgba_mirrored_region(
  canvas: &[[u8; 4]],
  canvas_width: usize,
  region: Placement,
  padding: u32,
  sigma: f32,
) -> Vec<[u8; 4]> {
  let sigma = if sigma > MAX_IMAGE_FILTER_SIGMA {
    MAX_IMAGE_FILTER_SIGMA
  } else {
    sigma
  };
  let mut pixels = vec![[0u8; 4]; region.width as usize * region.height as usize];
  if region.width == 0 || region.height == 0 || region.left < 0 || region.top < 0 {
    return pixels;
  }

  let Some(padded_width) = region.width.checked_add(padding.saturating_mul(2)) else {
    return pixels;
  };
  let Some(padded_height) = region.height.checked_add(padding.saturating_mul(2)) else {
    return pixels;
  };
  let start_offset = region.top as usize * canvas_width + region.left as usize;
  let last_row_end = (region.top as usize + region.height as usize - 1) * canvas_width
    + region.left as usize
    + region.width as usize;
  if last_row_end > canvas.len() {
    return pixels;
  }

  let virtual_spans = [
    Span(0, i64::from(padded_width)),
    Span(0, i64::from(padded_height)),
  ];
  let target = [
    Span(
      i64::from(padding),
      i64::from(padding) + i64::from(region.width),
    ),
    Span(
      i64::from(padding),
      i64::from(padding) + i64::from(region.height),
    ),
  ];
  let reach = reach(sigma).ceil() as i64;
  let footprint = intersect(virtual_spans, target.map(|span| span.grow(reach)));
  if footprint.iter().any(|span| span.is_empty()) {
    return pixels;
  }

  let source = Image {
    pixels: &canvas[start_offset..],
    spans: footprint,
    stride: canvas_width,
    mirror: Some(Mirror {
      src_width: region.width as usize,
      src_height: region.height as usize,
      padding: i64::from(padding),
    }),
  };
  let blur = Blur::new(Point { x: sigma, y: sigma }, source.spans, target);

  blur.run(source, &mut pixels, target);
  pixels
}

#[inline(always)]
fn blur_region<const N: usize>(
  source_pixels: &[[u8; N]],
  source_at: Placement,
  image: Size<u32>,
  region: Placement,
  sigma: f32,
) -> Vec<[u8; N]> {
  let mut pixels = vec![[0u8; N]; region.width as usize * region.height as usize];

  if source_pixels.len() != source_at.width as usize * source_at.height as usize {
    return pixels;
  }

  let image = spans(Placement {
    left: 0,
    top: 0,
    width: image.width,
    height: image.height,
  });
  let region = spans(region);
  let reach = reach(sigma).ceil() as i64;
  // The image clips the source, as it would once drawn into it, and no pixel past the blur's reach
  // of the region touches it.
  let footprint = intersect(image, region.map(|span| span.grow(reach)));
  let Some(source) = Image::new(source_pixels, spans(source_at)).within(footprint) else {
    return pixels;
  };
  let blur = Blur::new(
    Point { x: sigma, y: sigma },
    source.spans,
    intersect(region, image),
  );

  blur.run(source, &mut pixels, region);
  pixels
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

  blur.run_in_place(pixels, rect);
}

/// Virtual mirror-padded geometry over a source region inside a larger pixel slice.
#[derive(Clone, Copy)]
struct Mirror {
  src_width: usize,
  src_height: usize,
  padding: i64,
}

#[inline(always)]
fn mirror_coord(index: i64, padding: i64, size: usize) -> usize {
  let period = size as i64 * 2;
  let offset = (index - padding).rem_euclid(period);

  (if offset >= size as i64 {
    period - 1 - offset
  } else {
    offset
  }) as usize
}

/// Pixels of `N` channels on a rectangle, row by row, `stride` pixels apart.
#[derive(Clone, Copy)]
struct Image<'a, const N: usize> {
  pixels: &'a [[u8; N]],
  spans: [Span; 2],
  stride: usize,
  mirror: Option<Mirror>,
}

impl<'a, const N: usize> Image<'a, N> {
  /// The pixels of `spans`, packed row by row.
  fn new(pixels: &'a [[u8; N]], spans: [Span; 2]) -> Self {
    Self {
      pixels,
      spans,
      stride: spans[0].len(),
      mirror: None,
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
      mirror: None,
    })
  }

  /// Row `y`, if the image has it. For a mirrored image, returns the underlying unmirrored
  /// source row (`src_width` pixels long).
  fn row(&self, y: i64) -> Option<&'a [[u8; N]]> {
    let [x, rows] = self.spans;

    rows.contains(y).then(|| match self.mirror {
      Some(m) => {
        let src_y = mirror_coord(y, m.padding, m.src_height);
        let start = src_y * self.stride;
        &self.pixels[start..start + m.src_width]
      }
      None => {
        let start = (y - rows.0) as usize * self.stride;
        &self.pixels[start..start + x.len()]
      }
    })
  }

  /// Writes the image to `target`, the pixels of `rect`, transparent where it has none.
  fn copy_to(&self, target: &mut [[u8; N]], rect: [Span; 2]) {
    let overlap = rect[0].intersect(self.spans[0]);

    target.fill([0; N]);
    if overlap.is_empty() {
      return;
    }

    if let Some(m) = self.mirror {
      let columns: Vec<usize> = (overlap.0..overlap.1)
        .map(|col| mirror_coord(col, m.padding, m.src_width))
        .collect();
      let dst_start = (overlap.0 - rect[0].0) as usize;
      for (y, out) in (rect[1].0..).zip(target.chunks_exact_mut(rect[0].len())) {
        if let Some(row) = self.row(y) {
          for (dst, &src_col) in out[dst_start..dst_start + columns.len()]
            .iter_mut()
            .zip(&columns)
          {
            *dst = row[src_col];
          }
        }
      }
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

  /// Blurs `pixels` in place over `rect`, avoiding an upfront full-image copy when there are at
  /// least two passes (pass 0 reads `pixels` into an intermediate plane, and the final pass writes
  /// back into `pixels`).
  fn run_in_place<const N: usize>(&self, pixels: &mut [[u8; N]], rect: [Span; 2]) {
    let (passes, weights) = match self {
      Self::Unchanged => return,
      Self::Transparent => return pixels.fill([0; N]),
      Self::Decimated { passes, weights } => (passes, weights.each_ref().map(Vec::as_slice)),
    };
    let Some((last, passes)) = passes.split_last() else {
      return;
    };
    let Some((first, rest)) = passes.split_first() else {
      let source = pixels.to_vec();
      last.fill(Image::new(&source, rect), weights, pixels, rect);
      return;
    };

    let mut plane = vec![[0; N]; first.spans[0].len() * first.spans[1].len()];
    first.fill(Image::new(pixels, rect), weights, &mut plane, first.spans);

    let mut current = (plane, first.spans);
    let mut spare = Vec::new();

    for pass in rest {
      let mut next = mem::take(&mut spare);
      let needed = pass.spans[0].len() * pass.spans[1].len();

      if next.len() > needed {
        next.truncate(needed);
      } else if next.len() < needed {
        next.resize(needed, [0; N]);
      }
      pass.fill(
        Image::new(&current.0, current.1),
        weights,
        &mut next,
        pass.spans,
      );
      spare = mem::replace(&mut current.0, next);
      current.1 = pass.spans;
    }

    last.fill(Image::new(&current.0, current.1), weights, pixels, rect);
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
      let needed = pass.spans[0].len() * pass.spans[1].len();

      if plane.len() > needed {
        plane.truncate(needed);
      } else if plane.len() < needed {
        plane.resize(needed, [0; N]);
      }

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
    let parallel = out.len() * N >= PARALLEL_CHANNELS;
    let fuse_double = self.ops[1] == Op::Double;

    let fill_band = |rows: &mut Rows<'_, N>, top: i64, pixels: &mut [[u8; N]]| {
      let row_count = pixels.len() / width;
      let mut idx = 0;

      while idx < row_count {
        let row_y = top + idx as i64;
        if x.is_empty() || !y.contains(row_y) {
          pixels[idx * width..(idx + 1) * width].fill([0; N]);
          idx += 1;
          continue;
        }

        if fuse_double && row_y.rem_euclid(2) == 0 && idx + 1 < row_count && y.contains(row_y + 1) {
          let (even_row, odd_row) = pixels[idx * width..(idx + 2) * width].split_at_mut(width);
          even_row[..columns.start].fill([0; N]);
          odd_row[..columns.start].fill([0; N]);
          rows.row_double_pair(
            row_y,
            &mut even_row[columns.clone()],
            &mut odd_row[columns.clone()],
          );
          even_row[columns.end..].fill([0; N]);
          odd_row[columns.end..].fill([0; N]);
          idx += 2;
          continue;
        }

        let row = &mut pixels[idx * width..(idx + 1) * width];
        row[..columns.start].fill([0; N]);
        rows.row(row_y, &mut row[columns.clone()]);
        row[columns.end..].fill([0; N]);
        idx += 1;
      }
    };

    if !parallel {
      let mut rows = Rows::new(input, self.ops, weights, x);
      fill_band(&mut rows, rect[1].0, out);
      return;
    }

    for_each_with(
      out.chunks_mut(BAND_ROWS * width).enumerate().collect(),
      parallel,
      || Rows::new(input, self.ops, weights, x),
      |rows, (band, pixels)| {
        let top = rect[1].0 + (band * BAND_ROWS) as i64;
        fill_band(rows, top, pixels);
      },
    );
  }
}

/// Rows of a pass a thread computes at once.
const BAND_ROWS: usize = 64;

/// Smallest pass, in channels, worth spreading across threads; medium shadows stay on one thread.
const PARALLEL_CHANNELS: usize = 1 << 18;

/// Runs `work` on each item with scratch state from `init`, across threads when `parallel` and
/// built with `rayon`.
fn for_each_with<T: Send, S>(
  items: Vec<T>,
  #[cfg_attr(not(feature = "rayon"), allow(unused_variables))] parallel: bool,
  init: impl Fn() -> S + Send + Sync,
  work: impl Fn(&mut S, T) + Send + Sync,
) {
  #[cfg(feature = "rayon")]
  if parallel {
    items.into_par_iter().for_each_init(init, work);
    return;
  }

  let mut state = init();

  items.into_iter().for_each(|item| work(&mut state, item));
}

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

/// Precomputed column mapping for a mirrored pass row.
struct MirrorRowMap {
  /// Offset inside `padded` where `overlap = reads.intersect(input.spans[0])` begins.
  overlap_dst: usize,
  /// Precomputed source columns for the mirrored left wing.
  left: Vec<usize>,
  /// Straight-copy range in source row `(src_start, len)`.
  straight_src: usize,
  straight_len: usize,
  /// Precomputed source columns for the mirrored right wing.
  right: Vec<usize>,
}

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
  /// Scratch input row over `reads`, allocated only for mirrored passes (non-mirrored passes
  /// operate zero-copy on interior input slices).
  padded: Vec<[u8; N]>,
  mirror_map: Option<MirrorRowMap>,
  /// Horizontal results in a ring, with the input row each one holds.
  ring: Vec<Vec<u16>>,
  held: Vec<Option<i64>>,
  is_zero: Vec<bool>,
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
    let ring = ops[1].rows(0, weights[1]).1;
    let (padded, mirror_map) = if let Some(m) = input.mirror {
      let overlap = reads.intersect(input.spans[0]);
      let overlap_dst = if overlap.is_empty() {
        0
      } else {
        (overlap.0 - reads.0) as usize
      };
      let straight = overlap.intersect(Span(m.padding, m.padding + m.src_width as i64));
      let left_end = if straight.is_empty() {
        overlap.1
      } else {
        straight.0
      };
      let left: Vec<usize> = (overlap.0..left_end)
        .map(|col| mirror_coord(col, m.padding, m.src_width))
        .collect();
      let (straight_src, straight_len, right_start) = if straight.is_empty() {
        (0, 0, overlap.1)
      } else {
        (
          (straight.0 - m.padding) as usize,
          straight.len(),
          straight.1,
        )
      };
      let right: Vec<usize> = (right_start..overlap.1)
        .map(|col| mirror_coord(col, m.padding, m.src_width))
        .collect();
      (
        vec![[0; N]; reads.len()],
        Some(MirrorRowMap {
          overlap_dst,
          left,
          straight_src,
          straight_len,
          right,
        }),
      )
    } else {
      (Vec::new(), None)
    };

    Self {
      input,
      ops,
      weights,
      skip: (x.0 - first) as usize * N,
      reads,
      padded,
      mirror_map,
      ring: vec![vec![0; (end - first) as usize * N]; ring],
      held: vec![None; ring],
      is_zero: vec![true; ring],
      split: Split::default(),
    }
  }

  /// Computes output row `y` into `out`.
  fn row(&mut self, y: i64, out: &mut [[u8; N]]) {
    let (top, count) = self.ops[1].rows(y, self.weights[1]);
    let mut slots = [0; MAX_TAPS];
    let mut all_zero = true;

    for (offset, slot) in slots.iter_mut().take(count).enumerate() {
      let s = self.horizontal(top + offset as i64);
      *slot = s;
      all_zero &= self.is_zero[s];
    }

    if all_zero {
      out.fill([0; N]);
      return;
    }

    let rows: [&[u16]; MAX_TAPS] = array::from_fn(|index| {
      if index < count {
        &self.ring[slots[index]][self.skip..][..out.len() * N]
      } else {
        &[]
      }
    });

    vertical(
      self.ops[1],
      self.weights[1],
      self.ops[0].fraction(),
      &rows[..count],
      y.rem_euclid(2) == 1,
      out.as_flattened_mut(),
    );
  }

  /// Computes a consecutive even/odd pair of rows `(even_y, even_y + 1)` for `Op::Double`,
  /// reading their shared centre row once.
  fn row_double_pair(&mut self, even_y: i64, out_even: &mut [[u8; N]], out_odd: &mut [[u8; N]]) {
    let (top, _) = Op::Double.rows(even_y, self.weights[1]);
    let s0 = self.horizontal(top);
    let s1 = self.horizontal(top + 1);
    let s2 = self.horizontal(top + 2);

    if self.is_zero[s0] && self.is_zero[s1] && self.is_zero[s2] {
      out_even.fill([0; N]);
      out_odd.fill([0; N]);
      return;
    }

    let len = out_even.len() * N;
    let r0 = &self.ring[s0][self.skip..][..len];
    let r1 = &self.ring[s1][self.skip..][..len];
    let r2 = &self.ring[s2][self.skip..][..len];

    vertical_double_pair(
      self.ops[0].fraction(),
      r0,
      r1,
      r2,
      out_even.as_flattened_mut(),
      out_odd.as_flattened_mut(),
    );
  }

  /// The ring slot that holds the horizontal result of input row `y`.
  fn horizontal(&mut self, y: i64) -> usize {
    let slot = y.rem_euclid(self.ring.len() as i64) as usize;

    if self.held[slot] == Some(y) {
      return slot;
    }

    let Self {
      input,
      ops,
      weights,
      reads,
      padded,
      mirror_map,
      ring,
      held,
      is_zero,
      split,
      ..
    } = self;
    let out = &mut ring[slot];

    match input.row(y) {
      None => {
        if !is_zero[slot] {
          out.fill(0);
          is_zero[slot] = true;
        }
      }
      Some(row) => {
        is_zero[slot] = false;
        if let Some(map) = mirror_map {
          let dst = &mut padded[map.overlap_dst..];
          let (left_dst, rest) = dst.split_at_mut(map.left.len());
          for (p, &col) in left_dst.iter_mut().zip(&map.left) {
            *p = row[col];
          }
          let (mid_dst, right_dst) = rest.split_at_mut(map.straight_len);
          if map.straight_len > 0 {
            mid_dst.copy_from_slice(&row[map.straight_src..map.straight_src + map.straight_len]);
          }
          for (p, &col) in right_dst.iter_mut().zip(&map.right) {
            *p = row[col];
          }
          horizontal(ops[0], weights[0], padded, out, split);
        } else {
          let x = input.spans[0];
          if x.0 <= reads.0 && reads.1 <= x.1 {
            let slice = &row[(reads.0 - x.0) as usize..(reads.1 - x.0) as usize];
            horizontal(ops[0], weights[0], slice, out, split);
          } else {
            horizontal_zero_padded(ops[0], weights[0], row, x, *reads, out, split);
          }
        }
      }
    }

    held[slot] = Some(y);
    slot
  }
}

/// Runs the horizontal step over `row` (covering columns `x`) for input span `reads`, treating
/// columns outside `x` as zero without copying the interior of `row`.
#[inline(always)]
fn horizontal_zero_padded<const N: usize>(
  op: Op,
  weights: &[u16],
  row: &[[u8; N]],
  x: Span,
  reads: Span,
  out: &mut [u16],
  split: &mut Split<N>,
) {
  let get = |col: i64| -> [u8; N] {
    if x.contains(col) {
      row[(col - x.0) as usize]
    } else {
      [0; N]
    }
  };

  match op {
    Op::Copy => {
      let overlap = reads.intersect(x);
      if overlap.is_empty() {
        out.fill(0);
        return;
      }
      let dst_lo = (overlap.0 - reads.0) as usize * N;
      let dst_hi = (overlap.1 - reads.0) as usize * N;
      out[..dst_lo].fill(0);
      horizontal(
        Op::Copy,
        weights,
        &row[(overlap.0 - x.0) as usize..(overlap.1 - x.0) as usize],
        &mut out[dst_lo..dst_hi],
        split,
      );
      out[dst_hi..].fill(0);
    }
    Op::Halve => {
      let out_pixels = out.len() / N;
      let k_lo = ((x.0 - reads.0).max(0) as usize)
        .div_ceil(2)
        .min(out_pixels);
      let k_hi = if x.1 >= reads.0 + 2 {
        ((x.1 - reads.0 - 2) as usize / 2).min(out_pixels)
      } else {
        0
      }
      .max(k_lo);

      for k in 0..k_lo {
        let base = reads.0 + 2 * k as i64;
        let (a, b, c, d) = (get(base), get(base + 1), get(base + 2), get(base + 3));
        for ch in 0..N {
          out[k * N + ch] =
            u16::from(a[ch]) + u16::from(d[ch]) + times3(u16::from(b[ch]) + u16::from(c[ch]));
        }
      }

      if k_lo < k_hi {
        let src_lo = (reads.0 + 2 * k_lo as i64 - x.0) as usize;
        let src_hi = (reads.0 + 2 * k_hi as i64 + 2 - x.0) as usize;
        horizontal(
          Op::Halve,
          weights,
          &row[src_lo..src_hi],
          &mut out[k_lo * N..k_hi * N],
          split,
        );
      }

      for k in k_hi..out_pixels {
        let base = reads.0 + 2 * k as i64;
        let (a, b, c, d) = (get(base), get(base + 1), get(base + 2), get(base + 3));
        for ch in 0..N {
          out[k * N + ch] =
            u16::from(a[ch]) + u16::from(d[ch]) + times3(u16::from(b[ch]) + u16::from(c[ch]));
        }
      }
    }
    Op::Double => {
      let out_pairs = out.len() / (2 * N);
      let k_lo = (x.0 - reads.0).max(0).min(out_pairs as i64) as usize;
      let k_hi = (x.1 - reads.0 - 2).clamp(k_lo as i64, out_pairs as i64) as usize;

      for k in 0..k_lo {
        let base = reads.0 + k as i64;
        let (o0, ct, o2) = (get(base), get(base + 1), get(base + 2));
        for ch in 0..N {
          let c3 = times3(u16::from(ct[ch]));
          out[2 * k * N + ch] = u16::from(o0[ch]) + c3;
          out[(2 * k + 1) * N + ch] = u16::from(o2[ch]) + c3;
        }
      }

      if k_lo < k_hi {
        let src_lo = (reads.0 + k_lo as i64 - x.0) as usize;
        let src_hi = (reads.0 + k_hi as i64 + 2 - x.0) as usize;
        horizontal(
          Op::Double,
          weights,
          &row[src_lo..src_hi],
          &mut out[2 * k_lo * N..2 * k_hi * N],
          split,
        );
      }

      for k in k_hi..out_pairs {
        let base = reads.0 + k as i64;
        let (o0, ct, o2) = (get(base), get(base + 1), get(base + 2));
        for ch in 0..N {
          let c3 = times3(u16::from(ct[ch]));
          out[2 * k * N + ch] = u16::from(o0[ch]) + c3;
          out[(2 * k + 1) * N + ch] = u16::from(o2[ch]) + c3;
        }
      }
    }
    Op::Gauss => {
      let radius = weights.len() - 1;
      let out_pixels = out.len() / N;
      let k_lo = (x.0 - reads.0).max(0).min(out_pixels as i64) as usize;
      let k_hi =
        (x.1 - reads.0 - (2 * radius) as i64).clamp(k_lo as i64, out_pixels as i64) as usize;

      let eval_edge = |k: usize, out_px: &mut [u16]| {
        let centre_col = reads.0 + k as i64 + radius as i64;
        let centre = get(centre_col);
        for ch in 0..N {
          let mut acc = mul_q15(u16::from(centre[ch]) << GAUSS_FRACTION, weights[0]);
          for (distance, &weight) in weights.iter().enumerate().skip(1) {
            let d = distance as i64;
            let a = u16::from(get(centre_col + d)[ch]);
            let b = u16::from(get(centre_col - d)[ch]);
            acc += mul_q15((a + b) << GAUSS_FRACTION, weight);
          }
          out_px[ch] = acc;
        }
      };

      for k in 0..k_lo {
        eval_edge(k, &mut out[k * N..(k + 1) * N]);
      }

      if k_lo < k_hi {
        let src_lo = (reads.0 + k_lo as i64 - x.0) as usize;
        let src_hi = (reads.0 + k_hi as i64 + (2 * radius) as i64 - x.0) as usize;
        horizontal(
          Op::Gauss,
          weights,
          &row[src_lo..src_hi],
          &mut out[k_lo * N..k_hi * N],
          split,
        );
      }

      for k in k_hi..out_pixels {
        eval_edge(k, &mut out[k * N..(k + 1) * N]);
      }
    }
  }
}

/// The horizontal step of `row`, the pixels the outputs read, into the pixels of `out`.
#[inline(always)]
fn horizontal<const N: usize>(
  op: Op,
  weights: &[u16],
  row: &[[u8; N]],
  out: &mut [u16],
  split: &mut Split<N>,
) {
  #[cfg(target_arch = "aarch64")]
  {
    neon::horizontal(op, weights, row, out, split);
  }
  #[cfg(not(target_arch = "aarch64"))]
  {
    horizontal_scalar(op, weights, row, out, split);
  }
}

#[cfg(any(not(target_arch = "aarch64"), test))]
#[inline(always)]
fn horizontal_scalar<const N: usize>(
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
      let radius = weights.len() - 1;
      let row = row.as_flattened();
      let len = out.len();
      let tap = |offset: usize| &row[offset * N..][..len];

      for (start, out_chunk) in (0..).step_by(GAUSS_LANES).zip(out.chunks_mut(GAUSS_LANES)) {
        let count = out_chunk.len();
        let centre = &tap(radius)[start..start + count];

        for (out, &c) in out_chunk.iter_mut().zip(centre) {
          *out = mul_q15(u16::from(c) << GAUSS_FRACTION, weights[0]);
        }
        for (distance, &weight) in weights.iter().enumerate().skip(1) {
          let right = &tap(radius + distance)[start..start + count];
          let left = &tap(radius - distance)[start..start + count];

          for (out, (&a, &b)) in out_chunk.iter_mut().zip(right.iter().zip(left)) {
            *out += mul_q15((u16::from(a) + u16::from(b)) << GAUSS_FRACTION, weight);
          }
        }
      }
    }
  }
}

/// Scratch rows that resampling splits a row into.
#[derive(Default)]
struct Split<const N: usize> {
  #[cfg(any(not(target_arch = "aarch64"), test))]
  even: Vec<[u8; N]>,
  #[cfg(any(not(target_arch = "aarch64"), test))]
  odd: Vec<[u8; N]>,
  #[cfg(any(not(target_arch = "aarch64"), test))]
  halves: [Vec<u16>; 2],
}

/// The vertical step into `out` from horizontal results with `fraction` fractional bits.
#[inline(always)]
fn vertical(op: Op, weights: &[u16], fraction: u32, rows: &[&[u16]], odd: bool, out: &mut [u8]) {
  #[cfg(target_arch = "aarch64")]
  {
    neon::vertical(op, weights, fraction, rows, odd, out);
  }
  #[cfg(not(target_arch = "aarch64"))]
  {
    vertical_scalar(op, weights, fraction, rows, odd, out);
  }
}

/// Fused vertical doubling for an even/odd output row pair sharing centre row `r1`.
#[inline(always)]
fn vertical_double_pair(
  fraction: u32,
  r0: &[u16],
  r1: &[u16],
  r2: &[u16],
  out_even: &mut [u8],
  out_odd: &mut [u8],
) {
  #[cfg(target_arch = "aarch64")]
  {
    neon::vertical_double_pair(fraction, r0, r1, r2, out_even, out_odd);
  }
  #[cfg(not(target_arch = "aarch64"))]
  {
    let bits = fraction + 2;
    for ((((oe, oo), &a), &b), &c) in out_even
      .iter_mut()
      .zip(out_odd.iter_mut())
      .zip(r0)
      .zip(r1)
      .zip(r2)
    {
      let b3 = times3(b);
      *oe = round(a + b3, bits);
      *oo = round(c + b3, bits);
    }
  }
}

#[cfg(any(not(target_arch = "aarch64"), test))]
#[inline(always)]
fn vertical_scalar(
  op: Op,
  weights: &[u16],
  fraction: u32,
  rows: &[&[u16]],
  odd: bool,
  out: &mut [u8],
) {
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

#[cfg(target_arch = "aarch64")]
mod neon {
  use std::arch::aarch64::*;

  use super::{GAUSS_FRACTION, Op, Split, mul_q15, round, times3};

  #[inline(always)]
  pub(super) fn horizontal<const N: usize>(
    op: Op,
    weights: &[u16],
    row: &[[u8; N]],
    out: &mut [u16],
    _split: &mut Split<N>,
  ) {
    match op {
      Op::Copy => {
        let src = row.as_flattened();
        let len = out.len().min(src.len());
        let mut i = 0;

        // SAFETY: `i + 16 <= len` guarantees valid 16-byte reads from `src` and 16-u16 writes to `out`.
        unsafe {
          let src_ptr = src.as_ptr();
          let out_ptr = out.as_mut_ptr();

          while i + 16 <= len {
            let v = vld1q_u8(src_ptr.add(i));
            vst1q_u16(out_ptr.add(i), vmovl_u8(vget_low_u8(v)));
            vst1q_u16(out_ptr.add(i + 8), vmovl_high_u8(v));
            i += 16;
          }
        }
        for (dst, &channel) in out[i..len].iter_mut().zip(&src[i..len]) {
          *dst = u16::from(channel);
        }
      }
      Op::Halve => {
        if N == 4 {
          horizontal_halve_n4(row.as_flattened(), out);
        } else if N == 1 {
          horizontal_halve_n1(row.as_flattened(), out);
        } else {
          let pixels = out.len() / N;
          for k in 0..pixels {
            for ch in 0..N {
              let a = u16::from(row[2 * k][ch]);
              let b = u16::from(row[2 * k + 1][ch]);
              let c = u16::from(row[2 * k + 2][ch]);
              let d = u16::from(row[2 * k + 3][ch]);
              out[k * N + ch] = a + d + times3(b + c);
            }
          }
        }
      }
      Op::Double => {
        if N == 4 {
          horizontal_double_n4(row.as_flattened(), out);
        } else if N == 1 {
          horizontal_double_n1(row.as_flattened(), out);
        } else {
          let input_pixels = out.len() / (2 * N);
          for k in 0..input_pixels {
            for ch in 0..N {
              let c3 = times3(u16::from(row[k + 1][ch]));
              out[(2 * k) * N + ch] = u16::from(row[k][ch]) + c3;
              out[(2 * k + 1) * N + ch] = u16::from(row[k + 2][ch]) + c3;
            }
          }
        }
      }
      Op::Gauss => {
        horizontal_gauss::<N>(weights, row.as_flattened(), out);
      }
    }
  }

  #[inline(always)]
  unsafe fn halve_16_channels(
    a: uint8x16_t,
    b: uint8x16_t,
    c: uint8x16_t,
    d: uint8x16_t,
    out_ptr: *mut u16,
  ) {
    // SAFETY: Caller guarantees `out_ptr` is valid for 16 contiguous `u16` writes.
    unsafe {
      let ad_lo = vaddl_u8(vget_low_u8(a), vget_low_u8(d));
      let bc_lo = vaddl_u8(vget_low_u8(b), vget_low_u8(c));
      let res_lo = vmlaq_n_u16(ad_lo, bc_lo, 3);

      let ad_hi = vaddl_high_u8(a, d);
      let bc_hi = vaddl_high_u8(b, c);
      let res_hi = vmlaq_n_u16(ad_hi, bc_hi, 3);

      vst1q_u16(out_ptr, res_lo);
      vst1q_u16(out_ptr.add(8), res_hi);
    }
  }

  fn horizontal_halve_n4(src: &[u8], out: &mut [u16]) {
    let out_pixels = out.len() / 4;
    let mut i = 0;

    if out_pixels >= 8 && src.len() >= 4 * (2 * out_pixels + 2) {
      // SAFETY: `2 * i + 16 <= 2 * out_pixels + 2` (since `i + 7 <= out_pixels`) ensures
      // every 32-byte load at `4 * (2 * i + 8)` is strictly inside `src`, and `4 * i + 16 <= out.len()`.
      unsafe {
        let src_ptr = src.as_ptr();
        let out_ptr = out.as_mut_ptr();
        let v0 = vreinterpretq_u32_u8(vld1q_u8(src_ptr));
        let v1 = vreinterpretq_u32_u8(vld1q_u8(src_ptr.add(16)));
        let mut cur_even = vuzp1q_u32(v0, v1);
        let mut cur_odd = vuzp2q_u32(v0, v1);

        while i + 7 <= out_pixels {
          let next_off = (2 * i + 8) * 4;
          let nv0 = vreinterpretq_u32_u8(vld1q_u8(src_ptr.add(next_off)));
          let nv1 = vreinterpretq_u32_u8(vld1q_u8(src_ptr.add(next_off + 16)));
          let next_even = vuzp1q_u32(nv0, nv1);
          let next_odd = vuzp2q_u32(nv0, nv1);

          let c = vextq_u32::<1>(cur_even, next_even);
          let d = vextq_u32::<1>(cur_odd, next_odd);

          halve_16_channels(
            vreinterpretq_u8_u32(cur_even),
            vreinterpretq_u8_u32(cur_odd),
            vreinterpretq_u8_u32(c),
            vreinterpretq_u8_u32(d),
            out_ptr.add(i * 4),
          );

          cur_even = next_even;
          cur_odd = next_odd;
          i += 4;
        }
      }
    }

    if i + 4 <= out_pixels && src.len() >= 4 * (2 * out_pixels + 2) {
      // SAFETY: `4 * (2 * i + 10) <= 4 * (2 * out_pixels + 2) <= src.len()` and `4 * i + 16 <= out.len()`.
      unsafe {
        let src_ptr = src.as_ptr();
        let out_ptr = out.as_mut_ptr();
        let base = 8 * i;
        let v0 = vreinterpretq_u32_u8(vld1q_u8(src_ptr.add(base)));
        let v1 = vreinterpretq_u32_u8(vld1q_u8(src_ptr.add(base + 16)));
        let s0 = vreinterpretq_u32_u8(vld1q_u8(src_ptr.add(base + 8)));
        let s1 = vreinterpretq_u32_u8(vld1q_u8(src_ptr.add(base + 24)));
        halve_16_channels(
          vreinterpretq_u8_u32(vuzp1q_u32(v0, v1)),
          vreinterpretq_u8_u32(vuzp2q_u32(v0, v1)),
          vreinterpretq_u8_u32(vuzp1q_u32(s0, s1)),
          vreinterpretq_u8_u32(vuzp2q_u32(s0, s1)),
          out_ptr.add(i * 4),
        );
        i += 4;
      }
    }

    for k in i..out_pixels {
      let base = 8 * k;
      for ch in 0..4 {
        let a = u16::from(src[base + ch]);
        let b = u16::from(src[base + 4 + ch]);
        let c = u16::from(src[base + 8 + ch]);
        let d = u16::from(src[base + 12 + ch]);
        out[4 * k + ch] = a + d + times3(b + c);
      }
    }
  }

  fn horizontal_halve_n1(src: &[u8], out: &mut [u16]) {
    let out_pixels = out.len();
    let mut i = 0;

    if out_pixels >= 31 && src.len() >= 2 * out_pixels + 2 {
      // SAFETY: `i + 31 <= out_pixels` implies `2 * i + 64 <= 2 * out_pixels + 2 <= src.len()`,
      // and `i + 16 <= out_pixels == out.len()`.
      unsafe {
        let src_ptr = src.as_ptr();
        let out_ptr = out.as_mut_ptr();
        let mut cur = vld2q_u8(src_ptr);

        while i + 31 <= out_pixels {
          let next = vld2q_u8(src_ptr.add(2 * i + 32));
          let c = vextq_u8::<1>(cur.0, next.0);
          let d = vextq_u8::<1>(cur.1, next.1);

          halve_16_channels(cur.0, cur.1, c, d, out_ptr.add(i));

          cur = next;
          i += 16;
        }
      }
    }

    if i + 16 <= out_pixels && src.len() >= 2 * out_pixels + 2 {
      // SAFETY: `2 * i + 34 <= 2 * out_pixels + 2 <= src.len()` and `i + 16 <= out.len()`.
      unsafe {
        let src_ptr = src.as_ptr();
        let cur = vld2q_u8(src_ptr.add(2 * i));
        let shifted = vld2q_u8(src_ptr.add(2 * i + 2));

        halve_16_channels(cur.0, cur.1, shifted.0, shifted.1, out.as_mut_ptr().add(i));
        i += 16;
      }
    }

    for (offset, dst) in out[i..out_pixels].iter_mut().enumerate() {
      let base = 2 * (i + offset);
      let a = u16::from(src[base]);
      let b = u16::from(src[base + 1]);
      let c = u16::from(src[base + 2]);
      let d = u16::from(src[base + 3]);
      *dst = a + d + times3(b + c);
    }
  }

  fn horizontal_double_n4(src: &[u8], out: &mut [u16]) {
    let input_pixels = out.len() / 8;
    let mut k = 0;

    if src.len() >= 4 * (input_pixels + 2) {
      // SAFETY: `k + 4 <= input_pixels` implies `4 * (k + 2) + 16 = 4 * (k + 6) <= 4 * (input_pixels + 2) <= src.len()`,
      // and `8 * k + 32 <= 8 * input_pixels <= out.len()`.
      unsafe {
        let src_ptr = src.as_ptr();
        let out_ptr = out.as_mut_ptr();
        let three_q = vdupq_n_u8(3);
        let three = vget_low_u8(three_q);

        while k + 4 <= input_pixels {
          let outer0 = vld1q_u8(src_ptr.add(4 * k));
          let centre = vld1q_u8(src_ptr.add(4 * (k + 1)));
          let outer2 = vld1q_u8(src_ptr.add(4 * (k + 2)));

          let c3_lo = vmull_u8(vget_low_u8(centre), three);
          let even_lo = vreinterpretq_u64_u16(vaddw_u8(c3_lo, vget_low_u8(outer0)));
          let odd_lo = vreinterpretq_u64_u16(vaddw_u8(c3_lo, vget_low_u8(outer2)));

          let c3_hi = vmull_high_u8(centre, three_q);
          let even_hi = vreinterpretq_u64_u16(vaddw_high_u8(c3_hi, outer0));
          let odd_hi = vreinterpretq_u64_u16(vaddw_high_u8(c3_hi, outer2));

          vst1q_u16(
            out_ptr.add(8 * k),
            vreinterpretq_u16_u64(vzip1q_u64(even_lo, odd_lo)),
          );
          vst1q_u16(
            out_ptr.add(8 * k + 8),
            vreinterpretq_u16_u64(vzip2q_u64(even_lo, odd_lo)),
          );
          vst1q_u16(
            out_ptr.add(8 * k + 16),
            vreinterpretq_u16_u64(vzip1q_u64(even_hi, odd_hi)),
          );
          vst1q_u16(
            out_ptr.add(8 * k + 24),
            vreinterpretq_u16_u64(vzip2q_u64(even_hi, odd_hi)),
          );
          k += 4;
        }

        while k + 2 <= input_pixels {
          let outer0 = vld1_u8(src_ptr.add(4 * k));
          let centre = vld1_u8(src_ptr.add(4 * (k + 1)));
          let outer2 = vld1_u8(src_ptr.add(4 * (k + 2)));

          let c3 = vmull_u8(centre, three);
          let even = vreinterpretq_u64_u16(vaddw_u8(c3, outer0));
          let odd = vreinterpretq_u64_u16(vaddw_u8(c3, outer2));

          vst1q_u16(
            out_ptr.add(8 * k),
            vreinterpretq_u16_u64(vzip1q_u64(even, odd)),
          );
          vst1q_u16(
            out_ptr.add(8 * k + 8),
            vreinterpretq_u16_u64(vzip2q_u64(even, odd)),
          );
          k += 2;
        }
      }
    }

    for k in k..input_pixels {
      for ch in 0..4 {
        let c3 = times3(u16::from(src[4 * (k + 1) + ch]));
        out[8 * k + ch] = u16::from(src[4 * k + ch]) + c3;
        out[8 * k + 4 + ch] = u16::from(src[4 * (k + 2) + ch]) + c3;
      }
    }
  }

  fn horizontal_double_n1(src: &[u8], out: &mut [u16]) {
    let input_pixels = out.len() / 2;
    let mut k = 0;

    if src.len() >= input_pixels + 2 {
      // SAFETY: `k + 16 <= input_pixels` implies `k + 18 <= input_pixels + 2 <= src.len()`
      // and `2 * k + 32 <= 2 * input_pixels <= out.len()`.
      unsafe {
        let src_ptr = src.as_ptr();
        let out_ptr = out.as_mut_ptr();
        let three = vdup_n_u8(3);

        while k + 16 <= input_pixels {
          let o0 = vld1q_u8(src_ptr.add(k));
          let ct = vld1q_u8(src_ptr.add(k + 1));
          let o2 = vld1q_u8(src_ptr.add(k + 2));

          let c3_lo = vmull_u8(vget_low_u8(ct), three);
          let even_lo = vaddw_u8(c3_lo, vget_low_u8(o0));
          let odd_lo = vaddw_u8(c3_lo, vget_low_u8(o2));
          vst2q_u16(out_ptr.add(2 * k), uint16x8x2_t(even_lo, odd_lo));

          let c3_hi = vmull_u8(vget_high_u8(ct), three);
          let even_hi = vaddw_u8(c3_hi, vget_high_u8(o0));
          let odd_hi = vaddw_u8(c3_hi, vget_high_u8(o2));
          vst2q_u16(out_ptr.add(2 * k + 16), uint16x8x2_t(even_hi, odd_hi));

          k += 16;
        }

        while k + 8 <= input_pixels {
          let o0 = vld1_u8(src_ptr.add(k));
          let ct = vld1_u8(src_ptr.add(k + 1));
          let o2 = vld1_u8(src_ptr.add(k + 2));

          let c3 = vmull_u8(ct, three);
          let even = vaddw_u8(c3, o0);
          let odd = vaddw_u8(c3, o2);
          vst2q_u16(out_ptr.add(2 * k), uint16x8x2_t(even, odd));
          k += 8;
        }
      }
    }

    for k in k..input_pixels {
      let c3 = times3(u16::from(src[k + 1]));
      out[2 * k] = u16::from(src[k]) + c3;
      out[2 * k + 1] = u16::from(src[k + 2]) + c3;
    }
  }

  fn horizontal_gauss<const N: usize>(weights: &[u16], src: &[u8], out: &mut [u16]) {
    let radius = weights.len() - 1;
    let len = out.len();
    let centre_base = radius * N;
    let mut start = 0;

    if src.len() >= (2 * radius) * N + len {
      // SAFETY: All tap offsets are in `0..=2 * radius`, so `offset * N + start + chunk <= src.len()`
      // and `start + chunk <= out.len()`. Every shifted input `(<= 510 << 6 = 32640)` and every weight
      // `(<= 32767)` fits non-negatively in `i16`, so `vqrdmulhq_s16` is bit-exact with `mul_q15`.
      unsafe {
        let src_ptr = src.as_ptr();
        let out_ptr = out.as_mut_ptr();
        let w0 = vdupq_n_s16(weights[0] as i16);

        while start + 32 <= len {
          let c01 = vld1q_u8(src_ptr.add(centre_base + start));
          let c23 = vld1q_u8(src_ptr.add(centre_base + start + 16));

          let mut acc0 = vqrdmulhq_s16(
            vshlq_n_s16::<6>(vreinterpretq_s16_u16(vmovl_u8(vget_low_u8(c01)))),
            w0,
          );
          let mut acc1 = vqrdmulhq_s16(
            vshlq_n_s16::<6>(vreinterpretq_s16_u16(vmovl_high_u8(c01))),
            w0,
          );
          let mut acc2 = vqrdmulhq_s16(
            vshlq_n_s16::<6>(vreinterpretq_s16_u16(vmovl_u8(vget_low_u8(c23)))),
            w0,
          );
          let mut acc3 = vqrdmulhq_s16(
            vshlq_n_s16::<6>(vreinterpretq_s16_u16(vmovl_high_u8(c23))),
            w0,
          );

          for (distance, &weight) in weights.iter().enumerate().skip(1) {
            let w = vdupq_n_s16(weight as i16);
            let r_off = (radius + distance) * N + start;
            let l_off = (radius - distance) * N + start;

            let r01 = vld1q_u8(src_ptr.add(r_off));
            let l01 = vld1q_u8(src_ptr.add(l_off));
            let r23 = vld1q_u8(src_ptr.add(r_off + 16));
            let l23 = vld1q_u8(src_ptr.add(l_off + 16));

            let s0 = vreinterpretq_s16_u16(vaddl_u8(vget_low_u8(r01), vget_low_u8(l01)));
            let s1 = vreinterpretq_s16_u16(vaddl_high_u8(r01, l01));
            let s2 = vreinterpretq_s16_u16(vaddl_u8(vget_low_u8(r23), vget_low_u8(l23)));
            let s3 = vreinterpretq_s16_u16(vaddl_high_u8(r23, l23));

            acc0 = vaddq_s16(acc0, vqrdmulhq_s16(vshlq_n_s16::<6>(s0), w));
            acc1 = vaddq_s16(acc1, vqrdmulhq_s16(vshlq_n_s16::<6>(s1), w));
            acc2 = vaddq_s16(acc2, vqrdmulhq_s16(vshlq_n_s16::<6>(s2), w));
            acc3 = vaddq_s16(acc3, vqrdmulhq_s16(vshlq_n_s16::<6>(s3), w));
          }

          vst1q_u16(out_ptr.add(start), vreinterpretq_u16_s16(acc0));
          vst1q_u16(out_ptr.add(start + 8), vreinterpretq_u16_s16(acc1));
          vst1q_u16(out_ptr.add(start + 16), vreinterpretq_u16_s16(acc2));
          vst1q_u16(out_ptr.add(start + 24), vreinterpretq_u16_s16(acc3));
          start += 32;
        }

        while start + 8 <= len {
          let c = vld1_u8(src_ptr.add(centre_base + start));
          let mut acc = vqrdmulhq_s16(vshlq_n_s16::<6>(vreinterpretq_s16_u16(vmovl_u8(c))), w0);

          for (distance, &weight) in weights.iter().enumerate().skip(1) {
            let w = vdupq_n_s16(weight as i16);
            let r = vld1_u8(src_ptr.add((radius + distance) * N + start));
            let l = vld1_u8(src_ptr.add((radius - distance) * N + start));
            let s = vreinterpretq_s16_u16(vaddl_u8(r, l));
            acc = vaddq_s16(acc, vqrdmulhq_s16(vshlq_n_s16::<6>(s), w));
          }

          vst1q_u16(out_ptr.add(start), vreinterpretq_u16_s16(acc));
          start += 8;
        }
      }
    }

    for i in start..len {
      let mut acc = mul_q15(
        u16::from(src[centre_base + i]) << GAUSS_FRACTION,
        weights[0],
      );
      for (distance, &weight) in weights.iter().enumerate().skip(1) {
        let a = u16::from(src[(radius + distance) * N + i]);
        let b = u16::from(src[(radius - distance) * N + i]);
        acc += mul_q15((a + b) << GAUSS_FRACTION, weight);
      }
      out[i] = acc;
    }
  }

  #[inline(always)]
  pub(super) fn vertical(
    op: Op,
    weights: &[u16],
    fraction: u32,
    rows: &[&[u16]],
    odd: bool,
    out: &mut [u8],
  ) {
    match op {
      Op::Copy => match fraction {
        0 => vertical_copy_0(rows[0], out),
        2 => vertical_copy::<2>(rows[0], out),
        3 => vertical_copy::<3>(rows[0], out),
        6 => vertical_copy::<6>(rows[0], out),
        _ => {
          for (out, &a) in out.iter_mut().zip(rows[0]) {
            *out = round(a, fraction);
          }
        }
      },
      Op::Halve => match fraction + 3 {
        3 => vertical_halve::<3>(rows[0], rows[1], rows[2], rows[3], out),
        5 => vertical_halve::<5>(rows[0], rows[1], rows[2], rows[3], out),
        6 => vertical_halve::<6>(rows[0], rows[1], rows[2], rows[3], out),
        bits => {
          let taps = rows[0].iter().zip(rows[1]).zip(rows[2].iter().zip(rows[3]));
          for (out, ((&a, &b), (&c, &d))) in out.iter_mut().zip(taps) {
            *out = round(a + d + times3(b + c), bits);
          }
        }
      },
      Op::Double => {
        let outer = if odd { rows[2] } else { rows[0] };
        match fraction + 2 {
          2 => vertical_double::<2>(outer, rows[1], out),
          4 => vertical_double::<4>(outer, rows[1], out),
          bits => {
            for (out, (&a, &b)) in out.iter_mut().zip(outer.iter().zip(rows[1])) {
              *out = round(a + times3(b), bits);
            }
          }
        }
      }
      Op::Gauss => match GAUSS_FRACTION - fraction {
        0 => vertical_gauss::<0>(weights, rows, out),
        3 => vertical_gauss::<3>(weights, rows, out),
        4 => vertical_gauss::<4>(weights, rows, out),
        6 => vertical_gauss::<6>(weights, rows, out),
        scale => {
          let radius = weights.len() - 1;
          for (i, out_px) in out.iter_mut().enumerate() {
            let mut sum = mul_q15(rows[radius][i] << scale, weights[0]);
            for (distance, &weight) in weights.iter().enumerate().skip(1) {
              sum += mul_q15(
                (rows[radius - distance][i] + rows[radius + distance][i]) << scale,
                weight,
              );
            }
            *out_px = round(sum, GAUSS_FRACTION);
          }
        }
      },
    }
  }

  fn vertical_copy_0(src: &[u16], out: &mut [u8]) {
    let len = out.len().min(src.len());
    let mut i = 0;

    // SAFETY: `i + 16 <= len` ensures valid 16-u16 reads and 16-u8 writes.
    unsafe {
      let src_ptr = src.as_ptr();
      let out_ptr = out.as_mut_ptr();

      while i + 16 <= len {
        let lo = vqmovn_u16(vld1q_u16(src_ptr.add(i)));
        let hi = vqmovn_u16(vld1q_u16(src_ptr.add(i + 8)));
        vst1q_u8(out_ptr.add(i), vcombine_u8(lo, hi));
        i += 16;
      }
    }
    for (dst, &a) in out[i..len].iter_mut().zip(&src[i..len]) {
      *dst = a.min(255) as u8;
    }
  }

  fn vertical_copy<const BITS: i32>(src: &[u16], out: &mut [u8]) {
    let len = out.len().min(src.len());
    let mut i = 0;

    // SAFETY: `i + 16 <= len` ensures valid 16-u16 reads and 16-u8 writes.
    unsafe {
      let src_ptr = src.as_ptr();
      let out_ptr = out.as_mut_ptr();

      while i + 16 <= len {
        let lo = vqrshrn_n_u16::<BITS>(vld1q_u16(src_ptr.add(i)));
        let hi = vqrshrn_n_u16::<BITS>(vld1q_u16(src_ptr.add(i + 8)));
        vst1q_u8(out_ptr.add(i), vcombine_u8(lo, hi));
        i += 16;
      }
    }
    for (dst, &a) in out[i..len].iter_mut().zip(&src[i..len]) {
      *dst = round(a, BITS as u32);
    }
  }

  fn vertical_halve<const BITS: i32>(
    r0: &[u16],
    r1: &[u16],
    r2: &[u16],
    r3: &[u16],
    out: &mut [u8],
  ) {
    let len = out
      .len()
      .min(r0.len())
      .min(r1.len())
      .min(r2.len())
      .min(r3.len());
    let mut i = 0;

    // SAFETY: `i + 16 <= len` ensures valid 16-u16 reads from `r0..r3` and 16-u8 writes to `out`.
    unsafe {
      let (p0, p1, p2, p3) = (r0.as_ptr(), r1.as_ptr(), r2.as_ptr(), r3.as_ptr());
      let out_ptr = out.as_mut_ptr();

      while i + 16 <= len {
        let ad0 = vaddq_u16(vld1q_u16(p0.add(i)), vld1q_u16(p3.add(i)));
        let bc0 = vaddq_u16(vld1q_u16(p1.add(i)), vld1q_u16(p2.add(i)));
        let lo = vqrshrn_n_u16::<BITS>(vmlaq_n_u16(ad0, bc0, 3));

        let ad1 = vaddq_u16(vld1q_u16(p0.add(i + 8)), vld1q_u16(p3.add(i + 8)));
        let bc1 = vaddq_u16(vld1q_u16(p1.add(i + 8)), vld1q_u16(p2.add(i + 8)));
        let hi = vqrshrn_n_u16::<BITS>(vmlaq_n_u16(ad1, bc1, 3));

        vst1q_u8(out_ptr.add(i), vcombine_u8(lo, hi));
        i += 16;
      }
    }

    for k in i..len {
      out[k] = round(r0[k] + r3[k] + times3(r1[k] + r2[k]), BITS as u32);
    }
  }

  fn vertical_double<const BITS: i32>(outer: &[u16], centre: &[u16], out: &mut [u8]) {
    let len = out.len().min(outer.len()).min(centre.len());
    let mut i = 0;

    // SAFETY: `i + 16 <= len` ensures valid 16-u16 reads from `outer`/`centre` and 16-u8 writes to `out`.
    unsafe {
      let (po, pc) = (outer.as_ptr(), centre.as_ptr());
      let out_ptr = out.as_mut_ptr();

      while i + 16 <= len {
        let lo = vqrshrn_n_u16::<BITS>(vmlaq_n_u16(vld1q_u16(po.add(i)), vld1q_u16(pc.add(i)), 3));
        let hi = vqrshrn_n_u16::<BITS>(vmlaq_n_u16(
          vld1q_u16(po.add(i + 8)),
          vld1q_u16(pc.add(i + 8)),
          3,
        ));
        vst1q_u8(out_ptr.add(i), vcombine_u8(lo, hi));
        i += 16;
      }
    }

    for k in i..len {
      out[k] = round(outer[k] + times3(centre[k]), BITS as u32);
    }
  }

  #[inline(always)]
  pub(super) fn vertical_double_pair(
    fraction: u32,
    r0: &[u16],
    r1: &[u16],
    r2: &[u16],
    out_even: &mut [u8],
    out_odd: &mut [u8],
  ) {
    match fraction + 2 {
      2 => vertical_double_pair_bits::<2>(r0, r1, r2, out_even, out_odd),
      4 => vertical_double_pair_bits::<4>(r0, r1, r2, out_even, out_odd),
      bits => {
        for ((((oe, oo), &a), &b), &c) in out_even
          .iter_mut()
          .zip(out_odd.iter_mut())
          .zip(r0)
          .zip(r1)
          .zip(r2)
        {
          let b3 = times3(b);
          *oe = round(a + b3, bits);
          *oo = round(c + b3, bits);
        }
      }
    }
  }

  fn vertical_double_pair_bits<const BITS: i32>(
    r0: &[u16],
    r1: &[u16],
    r2: &[u16],
    out_even: &mut [u8],
    out_odd: &mut [u8],
  ) {
    let len = out_even
      .len()
      .min(out_odd.len())
      .min(r0.len())
      .min(r1.len())
      .min(r2.len());
    let mut i = 0;

    // SAFETY: `i + 16 <= len` ensures valid 16-u16 reads from `r0..=r2` and 16-u8 writes to both outputs.
    unsafe {
      let (p0, p1, p2) = (r0.as_ptr(), r1.as_ptr(), r2.as_ptr());
      let (pe, po) = (out_even.as_mut_ptr(), out_odd.as_mut_ptr());

      while i + 16 <= len {
        let c0 = vld1q_u16(p1.add(i));
        let c3_0 = vaddq_u16(c0, vshlq_n_u16::<1>(c0));
        let e_lo = vqrshrn_n_u16::<BITS>(vaddq_u16(vld1q_u16(p0.add(i)), c3_0));
        let o_lo = vqrshrn_n_u16::<BITS>(vaddq_u16(vld1q_u16(p2.add(i)), c3_0));

        let c1 = vld1q_u16(p1.add(i + 8));
        let c3_1 = vaddq_u16(c1, vshlq_n_u16::<1>(c1));
        let e_hi = vqrshrn_n_u16::<BITS>(vaddq_u16(vld1q_u16(p0.add(i + 8)), c3_1));
        let o_hi = vqrshrn_n_u16::<BITS>(vaddq_u16(vld1q_u16(p2.add(i + 8)), c3_1));

        vst1q_u8(pe.add(i), vcombine_u8(e_lo, e_hi));
        vst1q_u8(po.add(i), vcombine_u8(o_lo, o_hi));
        i += 16;
      }
    }

    for k in i..len {
      let b3 = times3(r1[k]);
      out_even[k] = round(r0[k] + b3, BITS as u32);
      out_odd[k] = round(r2[k] + b3, BITS as u32);
    }
  }

  #[inline(always)]
  unsafe fn shl_opt<const SCALE: i32>(v: int16x8_t) -> int16x8_t {
    if SCALE == 0 {
      v
    } else {
      // SAFETY: `SCALE` is in `1..=6` when called.
      unsafe { vshlq_n_s16::<SCALE>(v) }
    }
  }

  fn vertical_gauss<const SCALE: i32>(weights: &[u16], rows: &[&[u16]], out: &mut [u8]) {
    let radius = weights.len() - 1;
    let len = out.len();
    let mut start = 0;

    if rows.iter().take(2 * radius + 1).all(|r| r.len() >= len) {
      // SAFETY: Every tap row has length >= `len`, so `start + chunk <= len` guarantees valid
      // reads from `rows[0..=2*radius]` and writes to `out`. Shifted inputs (`<= 32648`) and
      // weights (`<= 32767`) fit non-negatively in `i16`, so `vqrdmulhq_s16` matches `mul_q15`.
      unsafe {
        let out_ptr = out.as_mut_ptr();
        let w0 = vdupq_n_s16(weights[0] as i16);
        let centre_ptr = rows[radius].as_ptr();

        while start + 32 <= len {
          let mut acc0 = vqrdmulhq_s16(
            shl_opt::<SCALE>(vreinterpretq_s16_u16(vld1q_u16(centre_ptr.add(start)))),
            w0,
          );
          let mut acc1 = vqrdmulhq_s16(
            shl_opt::<SCALE>(vreinterpretq_s16_u16(vld1q_u16(centre_ptr.add(start + 8)))),
            w0,
          );
          let mut acc2 = vqrdmulhq_s16(
            shl_opt::<SCALE>(vreinterpretq_s16_u16(vld1q_u16(centre_ptr.add(start + 16)))),
            w0,
          );
          let mut acc3 = vqrdmulhq_s16(
            shl_opt::<SCALE>(vreinterpretq_s16_u16(vld1q_u16(centre_ptr.add(start + 24)))),
            w0,
          );

          for (distance, &weight) in weights.iter().enumerate().skip(1) {
            let w = vdupq_n_s16(weight as i16);
            let above = rows[radius - distance].as_ptr().add(start);
            let below = rows[radius + distance].as_ptr().add(start);

            let s0 = vaddq_s16(
              vreinterpretq_s16_u16(vld1q_u16(above)),
              vreinterpretq_s16_u16(vld1q_u16(below)),
            );
            let s1 = vaddq_s16(
              vreinterpretq_s16_u16(vld1q_u16(above.add(8))),
              vreinterpretq_s16_u16(vld1q_u16(below.add(8))),
            );
            let s2 = vaddq_s16(
              vreinterpretq_s16_u16(vld1q_u16(above.add(16))),
              vreinterpretq_s16_u16(vld1q_u16(below.add(16))),
            );
            let s3 = vaddq_s16(
              vreinterpretq_s16_u16(vld1q_u16(above.add(24))),
              vreinterpretq_s16_u16(vld1q_u16(below.add(24))),
            );

            acc0 = vaddq_s16(acc0, vqrdmulhq_s16(shl_opt::<SCALE>(s0), w));
            acc1 = vaddq_s16(acc1, vqrdmulhq_s16(shl_opt::<SCALE>(s1), w));
            acc2 = vaddq_s16(acc2, vqrdmulhq_s16(shl_opt::<SCALE>(s2), w));
            acc3 = vaddq_s16(acc3, vqrdmulhq_s16(shl_opt::<SCALE>(s3), w));
          }

          let o0 = vqrshrn_n_u16::<6>(vreinterpretq_u16_s16(acc0));
          let o1 = vqrshrn_n_u16::<6>(vreinterpretq_u16_s16(acc1));
          let o2 = vqrshrn_n_u16::<6>(vreinterpretq_u16_s16(acc2));
          let o3 = vqrshrn_n_u16::<6>(vreinterpretq_u16_s16(acc3));

          vst1q_u8(out_ptr.add(start), vcombine_u8(o0, o1));
          vst1q_u8(out_ptr.add(start + 16), vcombine_u8(o2, o3));
          start += 32;
        }

        while start + 8 <= len {
          let mut acc = vqrdmulhq_s16(
            shl_opt::<SCALE>(vreinterpretq_s16_u16(vld1q_u16(centre_ptr.add(start)))),
            w0,
          );
          for (distance, &weight) in weights.iter().enumerate().skip(1) {
            let w = vdupq_n_s16(weight as i16);
            let above =
              vreinterpretq_s16_u16(vld1q_u16(rows[radius - distance].as_ptr().add(start)));
            let below =
              vreinterpretq_s16_u16(vld1q_u16(rows[radius + distance].as_ptr().add(start)));
            acc = vaddq_s16(
              acc,
              vqrdmulhq_s16(shl_opt::<SCALE>(vaddq_s16(above, below)), w),
            );
          }
          vst1_u8(
            out_ptr.add(start),
            vqrshrn_n_u16::<6>(vreinterpretq_u16_s16(acc)),
          );
          start += 8;
        }
      }
    }

    for (i, out_px) in out[start..len].iter_mut().enumerate() {
      let col = start + i;
      let mut sum = mul_q15(rows[radius][col] << (SCALE as u32), weights[0]);
      for (distance, &weight) in weights.iter().enumerate().skip(1) {
        sum += mul_q15(
          (rows[radius - distance][col] + rows[radius + distance][col]) << (SCALE as u32),
          weight,
        );
      }
      *out_px = round(sum, GAUSS_FRACTION);
    }
  }
}

/// Channels a vertical Gaussian sums at once.
#[cfg(any(not(target_arch = "aarch64"), test))]
const GAUSS_LANES: usize = 64;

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
    Axis, Layout, Placement, Point, Size, Span, blur_alpha, blur_alpha_region, blur_rgba,
    blur_rgba_axes, reach, spans,
  };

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
    blur_rgba(&mut pixels, width, height, 1.0);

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

  #[test]
  fn blur_rgba_region_matches_full_blur_crop() {
    use super::blur_rgba_region;

    let (w, h) = (183u32, 137u32);
    let source: Vec<[u8; 4]> = (0..w * h)
      .map(|i| {
        [
          (i.wrapping_mul(2_654_435_761) >> 24) as u8,
          (i.wrapping_mul(2_246_822_519) >> 24) as u8,
          (i.wrapping_mul(3_266_489_917) >> 24) as u8,
          ((i & 7) * 36).min(255) as u8,
        ]
      })
      .collect();
    let full_placement = Placement {
      left: 0,
      top: 0,
      width: w,
      height: h,
    };
    let image = Size {
      width: w,
      height: h,
    };
    let region = Placement {
      left: 31,
      top: 23,
      width: 97,
      height: 67,
    };

    for sigma in [0.0, 0.5, 1.8, 2.5, 7.0, 16.0, 40.0] {
      let mut full = source.clone();
      blur_rgba(&mut full, w as usize, h as usize, sigma);
      let mut cropped = Vec::with_capacity((region.width * region.height) as usize);
      for y in region.top..region.bottom() {
        let start = y as usize * w as usize + region.left as usize;
        cropped.extend_from_slice(&full[start..start + region.width as usize]);
      }

      let got = blur_rgba_region(&source, full_placement, image, region, sigma);
      assert_eq!(got, cropped, "sigma {sigma}");
    }
  }

  #[test]
  fn blur_rgba_mirrored_region_matches_explicit_mirrored_buffer() {
    use super::{blur_rgba_mirrored_region, blur_rgba_region, mirror_coord};

    let (cw, ch) = (210u32, 160u32);
    let canvas: Vec<[u8; 4]> = (0..cw * ch)
      .map(|i| {
        [
          (i.wrapping_mul(2_654_435_761) >> 24) as u8,
          (i.wrapping_mul(2_246_822_519) >> 24) as u8,
          (i.wrapping_mul(3_266_489_917) >> 24) as u8,
          255,
        ]
      })
      .collect();
    let region = Placement {
      left: 23,
      top: 19,
      width: 97,
      height: 67,
    };

    for padding in [0u32, 1, 7, 32, 121] {
      let pw = region.width + padding * 2;
      let ph = region.height + padding * 2;
      let mut padded = vec![[0u8; 4]; (pw * ph) as usize];
      for y in 0..ph {
        let sy = mirror_coord(i64::from(y), i64::from(padding), region.height as usize);
        for x in 0..pw {
          let sx = mirror_coord(i64::from(x), i64::from(padding), region.width as usize);
          padded[(y * pw + x) as usize] =
            canvas[(region.top as usize + sy) * cw as usize + (region.left as usize + sx)];
        }
      }

      for sigma in [0.0, 0.5, 1.8, 3.0, 12.0, 40.0] {
        let expected = blur_rgba_region(
          &padded,
          Placement {
            left: 0,
            top: 0,
            width: pw,
            height: ph,
          },
          Size {
            width: pw,
            height: ph,
          },
          Placement {
            left: padding as i32,
            top: padding as i32,
            width: region.width,
            height: region.height,
          },
          sigma,
        );
        let actual = blur_rgba_mirrored_region(&canvas, cw as usize, region, padding, sigma);
        assert_eq!(actual, expected, "padding={padding} sigma={sigma}");
      }
    }
  }

  #[cfg(target_arch = "aarch64")]
  #[test]
  fn neon_kernels_match_scalar_bit_for_bit() {
    use super::{Op, Split, horizontal_scalar, neon, vertical_scalar};

    let sigmas = [0.5f32, 1.2, 2.0, 3.5, 11.0, 40.0];
    let widths = [1usize, 2, 3, 4, 7, 8, 15, 16, 17, 31, 32, 33, 63, 64, 97];

    for &sigma in &sigmas {
      let axis = Axis::new(sigma);
      let weights = &axis.weights;

      for &w in &widths {
        // Test N = 4 and N = 1 for Copy, Halve, Double, Gauss horizontal
        for op in [Op::Copy, Op::Halve, Op::Double, Op::Gauss] {
          let w_out = if op == Op::Double { w * 2 } else { w };
          let reads = op.reads(0, w_out as i64, weights);
          let in_len = reads.len();

          let row4: Vec<[u8; 4]> = (0..in_len)
            .map(|i| {
              if i % 11 == 0 {
                [255; 4]
              } else if i % 13 == 0 {
                [0; 4]
              } else {
                [
                  (i.wrapping_mul(37) & 255) as u8,
                  (i.wrapping_mul(73) & 255) as u8,
                  (i.wrapping_mul(113) & 255) as u8,
                  (i.wrapping_mul(191) & 255) as u8,
                ]
              }
            })
            .collect();
          let mut out_scalar4 = vec![0u16; w_out * 4];
          let mut out_neon4 = vec![0u16; w_out * 4];
          let mut split = Split::default();
          horizontal_scalar(op, weights, &row4, &mut out_scalar4, &mut split);
          neon::horizontal(op, weights, &row4, &mut out_neon4, &mut split);
          assert_eq!(out_neon4, out_scalar4, "horiz N=4 {op:?} w={w} s={sigma}");

          let row1: Vec<[u8; 1]> = (0..in_len)
            .map(|i| {
              [if i % 7 == 0 {
                255
              } else {
                (i.wrapping_mul(53) & 255) as u8
              }]
            })
            .collect();
          let mut out_scalar1 = vec![0u16; w_out];
          let mut out_neon1 = vec![0u16; w_out];
          let mut split1 = Split::default();
          horizontal_scalar(op, weights, &row1, &mut out_scalar1, &mut split1);
          neon::horizontal(op, weights, &row1, &mut out_neon1, &mut split1);
          assert_eq!(out_neon1, out_scalar1, "horiz N=1 {op:?} w={w} s={sigma}");
        }

        // Test vertical for all ops and fractions
        for op in [Op::Copy, Op::Halve, Op::Double, Op::Gauss] {
          let (_, count) = op.rows(0, weights);
          for fraction in [0u32, 2, 3, 6] {
            if op == Op::Gauss && fraction > 6 {
              continue;
            }
            if op == Op::Halve && fraction > 3 {
              continue;
            }
            if op == Op::Double && fraction > 2 {
              continue;
            }
            let max_val: u16 = match fraction {
              0 => 255,
              2 => 1020,
              3 => 2040,
              6 => 16320,
              _ => 255,
            };
            let rows_buf: Vec<Vec<u16>> = (0..count)
              .map(|r| {
                (0..w * 4)
                  .map(|c| {
                    if (r + c) % 9 == 0 {
                      max_val
                    } else {
                      ((r * 997 + c * 313) as u16) % (max_val + 1)
                    }
                  })
                  .collect()
              })
              .collect();
            let row_refs: Vec<&[u16]> = rows_buf.iter().map(Vec::as_slice).collect();

            for odd in [false, true] {
              let mut out_s = vec![0u8; w * 4];
              let mut out_n = vec![0u8; w * 4];
              vertical_scalar(op, weights, fraction, &row_refs, odd, &mut out_s);
              neon::vertical(op, weights, fraction, &row_refs, odd, &mut out_n);
              assert_eq!(
                out_n, out_s,
                "vert {op:?} frac={fraction} odd={odd} w={w} s={sigma}"
              );
            }
          }
        }
      }
    }
  }
}
