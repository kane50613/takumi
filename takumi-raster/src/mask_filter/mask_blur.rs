//! Skia's
//! [`SkMaskBlurFilter`](https://skia.googlesource.com/skia/+/refs/heads/main/src/core/SkMaskBlurFilter.cpp),
//! which blurs an A8 mask with integer arithmetic: a discrete Gaussian for a sigma below 2, three
//! box passes above. Each output pixel depends only on the mask within the blur's border of it, so
//! [`MaskBlur::blur_region`] computes just the pixels it is asked for.

use std::f64::consts::PI;

use takumi_core::geometry::{CoverageMask, PathCommand};

use crate::{Placement, render_mask, style::FillRule};

/// Skia's `SkMaskBlurFilter` at one sigma for both axes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum MaskBlur {
  /// `small_blur`, for a sigma below 2.
  Gauss(GaussKernel),
  /// `PlanGauss`, for a sigma of 2 or more.
  TripleBox(TripleBox),
}

impl MaskBlur {
  /// Skia's `kMaxMargin` in `compute_mask_bounds`.
  const MAX_CLIP_MARGIN: u32 = 128;

  /// The blur at `sigma`, or none where `SkMaskBlurFilter::hasNoBlur` finds it leaves the mask as
  /// it is.
  pub(crate) fn new(sigma: f32) -> Option<Self> {
    let sigma = f64::from(sigma).clamp(0.0, 135.0);

    if sigma.is_nan() || sigma < 1.0 / 3.0 {
      return None;
    }

    Some(if sigma < 2.0 {
      Self::Gauss(GaussKernel::new(sigma))
    } else {
      Self::TripleBox(TripleBox::new(sigma))
    })
  }

  /// How far the blur grows a mask on each side, the margin `SkMaskBlurFilter::blur` returns.
  pub(crate) fn border(self) -> u32 {
    match self {
      Self::Gauss(kernel) => kernel.radius as u32,
      Self::TripleBox(kernel) => kernel.border,
    }
  }

  /// How far past the clip bounds Skia's `compute_mask_bounds` keeps a mask for the blur to read,
  /// the border up to its `kMaxMargin`.
  pub(crate) fn clip_margin(self) -> u32 {
    self.border().min(Self::MAX_CLIP_MARGIN)
  }

  /// `commands` filled as `rule` into a mask over `bounds`, then blurred whole, as
  /// `SkBlurMaskFilterImpl`'s `draw_into_mask` and `filterMask` do.
  pub(crate) fn blur_fill(
    self,
    commands: &[PathCommand],
    rule: FillRule,
    bounds: Placement,
  ) -> Option<CoverageMask> {
    let coverage = render_mask(commands, None, Some(rule.into()), None);
    let placement = bounds.inflate(self.border() as i32)?;

    Some(CoverageMask {
      alpha: self.blur_region(&coverage.alpha, coverage.placement, bounds, placement),
      placement,
    })
  }

  /// The pixels of `region` once the blur spreads the part of `mask` at `mask_at` that lies within
  /// `source`, everything else transparent.
  pub(crate) fn blur_region(
    self,
    mask: &[u8],
    mask_at: Placement,
    source: Placement,
    region: Placement,
  ) -> Vec<u8> {
    let mut out = vec![0; region.width as usize * region.height as usize];
    let Some(source) = Span::of_columns(mask_at)
      .intersect(Span::of_columns(source))
      .zip(Span::of_rows(mask_at).intersect(Span::of_rows(source)))
    else {
      return out;
    };

    if out.is_empty() || mask.len() != mask_at.width as usize * mask_at.height as usize {
      return out;
    }

    let mask = MaskView {
      mask,
      at: mask_at,
      columns: source.0,
      rows: source.1,
    };
    let border = i64::from(self.border());
    let [columns, rows] = [Span::of_columns(region), Span::of_rows(region)];
    let mut line = Line::default();

    match self {
      // `small_blur` blurs the columns first, then the rows.
      Self::Gauss(_) => {
        let Some(between) = columns.grow(border).intersect(mask.columns) else {
          return out;
        };
        let mut blurred = vec![0; between.len() * rows.len()];

        for (index, x) in between.iter().enumerate() {
          mask.column(x, &mut line.source);
          self.blur_line(&mut line, mask.rows.start, rows);

          for (row, &value) in line.out.iter().enumerate() {
            blurred[row * between.len() + index] = value;
          }
        }
        for (row, out_row) in out.chunks_exact_mut(columns.len()).enumerate() {
          line.source.clear();
          line
            .source
            .extend_from_slice(&blurred[row * between.len()..(row + 1) * between.len()]);
          self.blur_line(&mut line, between.start, columns);
          out_row.copy_from_slice(&line.out);
        }
      }
      // `SkMaskBlurFilter::blur` blurs the rows first, then the columns.
      Self::TripleBox(_) => {
        let Some(between) = rows.grow(border).intersect(mask.rows) else {
          return out;
        };
        let mut blurred = vec![0; between.len() * columns.len()];

        for (index, y) in between.iter().enumerate() {
          mask.row(y, &mut line.source);
          self.blur_line(&mut line, mask.columns.start, columns);
          blurred[index * columns.len()..(index + 1) * columns.len()].copy_from_slice(&line.out);
        }
        for column in 0..columns.len() {
          line.source.clear();
          line.source.extend(
            blurred
              .chunks_exact(columns.len())
              .map(|blurred_row| blurred_row[column]),
          );
          self.blur_line(&mut line, between.start, rows);

          for (row, &value) in line.out.iter().enumerate() {
            out[row * columns.len() + column] = value;
          }
        }
      }
    }

    out
  }

  /// Fills `line.out` with the blur of `line.source`, which starts at `source_start`, over `out`.
  fn blur_line(self, line: &mut Line, source_start: i64, out: Span) {
    line.out.clear();
    line.out.resize(out.len(), 0);

    match self {
      Self::Gauss(kernel) => kernel.blur_line(&line.source, source_start, &mut line.out, out.start),
      Self::TripleBox(kernel) => kernel.blur_line(
        &line.source,
        source_start,
        &mut line.out,
        out.start,
        &mut line.sums,
      ),
    }
  }
}

/// Skia's `SkGaussFilter` factors in 0.16 fixed point, as `small_blur` prepares them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GaussKernel {
  factors: [u16; 5],
  radius: usize,
}

impl GaussKernel {
  /// Skia's `kGoodEnough`: the factor that ends the kernel.
  const GOOD_ENOUGH: f64 = 1.0 / 100.0;

  /// `SkGaussFilter`'s Bessel-function factors for `sigma`, from Lindeberg's discrete Gaussian.
  fn new(sigma: f64) -> Self {
    let variance = sigma * sigma;
    let exp = variance.exp();
    let mut bessel = [0.0; 6];
    let mut gauss = [0.0; 6];

    bessel[0] = bessel_i0(variance);
    bessel[1] = bessel_i1(variance);
    gauss[0] = bessel[0] / exp;
    gauss[1] = bessel[1] / exp;

    let mut count = 1;

    while gauss[count] > Self::GOOD_ENOUGH {
      bessel[count + 1] = -(2.0 * count as f64 / variance) * bessel[count] + bessel[count - 1];
      gauss[count + 1] = bessel[count + 1] / exp;
      count += 1;
    }

    let gauss = &mut gauss[..count];
    let sum = gauss[1..].iter().rev().fold(0.0, |sum, &g| sum + 2.0 * g) + gauss[0];

    for g in gauss.iter_mut() {
      *g /= sum;
    }
    gauss[0] = 1.0 - gauss[1..].iter().rev().fold(0.0, |sum, &g| sum + 2.0 * g);

    let mut factors = [0; 5];

    for (factor, &g) in factors.iter_mut().zip(gauss.iter()) {
      *factor = (g * 65536.0).round() as u16;
    }

    Self {
      factors,
      radius: count - 1,
    }
  }

  /// `blur_x_radius_N` and `blur_y_radius_N`: each output sums its sources' `mulhi` products in
  /// 8.8 fixed point from a half, then drops the fraction.
  fn blur_line(&self, source: &[u8], source_start: i64, out: &mut [u8], out_start: i64) {
    let radius = self.radius as i64;

    for (index, value) in out.iter_mut().enumerate() {
      let at = out_start + index as i64;
      let mut sum: u16 = 0x80;

      for offset in -radius..=radius {
        let Some(&alpha) = usize::try_from(at + offset - source_start)
          .ok()
          .and_then(|index| source.get(index))
        else {
          continue;
        };
        let product =
          (u32::from(alpha) << 8) * u32::from(self.factors[offset.unsigned_abs() as usize]);

        sum = sum.wrapping_add((product >> 16) as u16);
      }
      *value = (sum >> 8) as u8;
    }
  }
}

/// `besselI_0` in `SkGaussFilter.cpp`, for `0 <= t < 4`.
fn bessel_i0(t: f64) -> f64 {
  let quarter_square = t * t / 4.0;
  let mut sum = 1.0;
  let mut factor = 1.0;
  let mut k = 1.0;

  while factor > 1.0 / 1_000_000.0 {
    factor *= quarter_square / (k * k);
    sum += factor;
    k += 1.0;
  }

  sum
}

/// `besselI_1` in `SkGaussFilter.cpp`, for `0 <= t < 4`.
fn bessel_i1(t: f64) -> f64 {
  let quarter_square = t * t / 4.0;
  let mut sum = t / 2.0;
  let mut factor = sum;
  let mut k = 1.0;

  while factor > 1.0 / 1_000_000.0 {
    factor *= quarter_square / (k * (k + 1.0));
    sum += factor;
    k += 1.0;
  }

  sum
}

/// Skia's `PlanGauss`: three box passes of `window`, `window`, and `window` or `window + 1`
/// pixels, scaled by a 32-bit reciprocal of their product.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TripleBox {
  widths: [u32; 3],
  border: u32,
  weight: u64,
}

impl TripleBox {
  fn new(sigma: f64) -> Self {
    let window = ((sigma * 3.0 * (2.0 * PI).sqrt() / 4.0 + 0.5).floor() as u32).max(1);
    let odd = window & 1 == 1;
    let border = if odd {
      3 * ((window - 1) / 2)
    } else {
      3 * (window / 2) - 1
    };
    let divisor = u64::from(window).pow(3) + if odd { 0 } else { u64::from(window).pow(2) };

    Self {
      widths: [window, window, if odd { window } else { window + 1 }],
      border,
      weight: (1.0 / divisor as f64 * (1u64 << 32) as f64).round() as u64,
    }
  }

  /// `PlanGauss::Scan::blur`, whose forward and backward passes both sum the exact convolution
  /// with the symmetric kernel the three boxes make, so this sums it in one direction.
  fn blur_line(
    &self,
    source: &[u8],
    source_start: i64,
    out: &mut [u8],
    out_start: i64,
    sums: &mut Vec<u32>,
  ) {
    let border = i64::from(self.border);

    sums.clear();
    sums.extend(
      (out_start - border..out_start + out.len() as i64 + border).map(|at| {
        usize::try_from(at - source_start)
          .ok()
          .and_then(|index| source.get(index))
          .map_or(0, |&alpha| u32::from(alpha))
      }),
    );

    // Each pass turns the line into running totals, then each total less the one a box back. The
    // totals wrap, but every box sum fits in a `u32`, as `PlanGauss` keeps its window below 256.
    for width in self.widths {
      let width = width as usize;
      let mut running = 0u32;

      for sum in sums.iter_mut() {
        running = running.wrapping_add(*sum);
        *sum = running;
      }
      for index in (width..sums.len()).rev() {
        sums[index] = sums[index].wrapping_sub(sums[index - width]);
      }
    }

    // A pass's sum ends at its last source, so the sum centred on output `index` lies `2 * border`
    // into the line, and the first `2 * border` sums, short of sources, go unread.
    for (index, value) in out.iter_mut().enumerate() {
      let sum = sums[index + 2 * self.border as usize];

      *value = ((self.weight * u64::from(sum) + (1 << 31)) >> 32) as u8;
    }
  }
}

/// A mask, of which only the pixels within `columns` and `rows` count.
struct MaskView<'a> {
  mask: &'a [u8],
  at: Placement,
  columns: Span,
  rows: Span,
}

impl MaskView<'_> {
  /// Fills `line` with row `y` across `self.columns`.
  fn row(&self, y: i64, line: &mut Vec<u8>) {
    let stride = self.at.width as usize;
    let start = (y - i64::from(self.at.top)) as usize * stride
      + (self.columns.start - i64::from(self.at.left)) as usize;

    line.clear();
    line.extend_from_slice(&self.mask[start..start + self.columns.len()]);
  }

  /// Fills `line` with column `x` down `self.rows`.
  fn column(&self, x: i64, line: &mut Vec<u8>) {
    let stride = self.at.width as usize;
    let column = (x - i64::from(self.at.left)) as usize;
    let top = (self.rows.start - i64::from(self.at.top)) as usize;

    line.clear();
    line.extend((top..top + self.rows.len()).map(|row| self.mask[row * stride + column]));
  }
}

/// The buffers one line of a blur reuses.
#[derive(Default)]
struct Line {
  source: Vec<u8>,
  out: Vec<u8>,
  sums: Vec<u32>,
}

/// Whole pixels from `start` up to `end`, exclusive.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Span {
  start: i64,
  end: i64,
}

impl Span {
  fn of_columns(placement: Placement) -> Self {
    Self {
      start: i64::from(placement.left),
      end: i64::from(placement.left) + i64::from(placement.width),
    }
  }

  fn of_rows(placement: Placement) -> Self {
    Self {
      start: i64::from(placement.top),
      end: i64::from(placement.top) + i64::from(placement.height),
    }
  }

  fn len(self) -> usize {
    (self.end - self.start).max(0) as usize
  }

  fn grow(self, by: i64) -> Self {
    Self {
      start: self.start - by,
      end: self.end + by,
    }
  }

  /// The pixels both spans hold, or none.
  fn intersect(self, other: Self) -> Option<Self> {
    let span = Self {
      start: self.start.max(other.start),
      end: self.end.min(other.end),
    };

    (span.start < span.end).then_some(span)
  }

  fn iter(self) -> impl Iterator<Item = i64> {
    self.start..self.end
  }
}

#[cfg(test)]
mod tests {
  use super::MaskBlur;
  use crate::Placement;

  fn placement(left: i32, top: i32, width: u32, height: u32) -> Placement {
    Placement {
      left,
      top,
      width,
      height,
    }
  }

  /// The whole blur of `mask`, `width` wide at the origin, grown by the border on each side.
  fn blur_whole(sigma: f32, mask: &[u8], width: u32) -> (u32, Vec<u8>) {
    let blur = MaskBlur::new(sigma).unwrap_or_else(|| unreachable!("{sigma} should blur"));
    let at = placement(0, 0, width, mask.len() as u32 / width);
    let border = blur.border();
    let region = at
      .inflate(border as i32)
      .unwrap_or_else(|| unreachable!("the grown mask should fit"));

    (border, blur.blur_region(mask, at, at, region))
  }

  // Expected values in these tests come from a literal transcription of Skia's `small_blur`, with
  // its eight-pixel chunks, and `PlanGauss::Scan`, with its delay lines and backward pass.
  #[test]
  fn a_small_sigma_blurs_with_skias_gaussian() {
    assert_eq!(
      blur_whole(0.5, &[255, 0, 128, 64, 255, 9], 3),
      (
        1,
        vec![
          2, 20, 4, 10, 1, 21, 172, 51, 85, 10, 8, 82, 173, 36, 2, 1, 7, 21, 3, 0
        ]
      )
    );
  }

  #[test]
  fn a_radius_four_gaussian_spans_skias_eight_pixel_chunks() {
    let (border, blurred) = blur_whole(1.9, &[200, 17, 255, 3, 90, 255, 255, 1, 44, 255, 128], 11);

    assert_eq!(border, 4);
    assert_eq!(
      blurred[4 * 19..5 * 19],
      [
        1, 3, 7, 12, 18, 23, 26, 28, 30, 33, 32, 29, 27, 25, 20, 13, 7, 3, 1
      ]
    );
    assert_eq!(
      blurred[2 * 19..3 * 19],
      [
        1, 1, 4, 7, 10, 12, 14, 15, 16, 17, 17, 15, 14, 13, 10, 7, 4, 2, 0
      ]
    );
  }

  #[test]
  fn a_large_sigma_blurs_with_skias_three_boxes() {
    let (border, blurred) = blur_whole(
      3.0,
      &[255, 255, 0, 10, 200, 0, 99, 255, 255, 255, 30, 0, 0, 255, 7],
      5,
    );

    assert_eq!(border, 8);
    assert_eq!(
      blurred[9 * 21..10 * 21],
      [
        0, 0, 1, 3, 5, 8, 12, 16, 20, 23, 24, 24, 22, 19, 15, 11, 7, 4, 2, 1, 0
      ]
    );
    assert_eq!(
      blurred[5 * 21..6 * 21],
      [
        0, 0, 1, 2, 3, 5, 7, 9, 11, 13, 13, 13, 12, 10, 8, 6, 4, 2, 1, 0, 0
      ]
    );
  }

  #[test]
  fn a_sigma_below_a_third_leaves_the_mask_alone() {
    assert_eq!(MaskBlur::new(0.33), None);
    assert!(MaskBlur::new(1.0 / 3.0).is_some());
  }

  #[test]
  fn a_region_blurs_as_the_whole_mask_does() {
    let mask: Vec<u8> = (0..23u32 * 17)
      .map(|index| (index * 37 % 256) as u8)
      .collect();
    let at = placement(-4, 6, 23, 17);

    for sigma in [0.7, 1.5, 2.5, 9.0] {
      let blur = MaskBlur::new(sigma).unwrap_or_else(|| unreachable!("{sigma} should blur"));
      let whole_region = at
        .inflate(blur.border() as i32)
        .unwrap_or_else(|| unreachable!("the grown mask should fit"));
      let whole = blur.blur_region(&mask, at, at, whole_region);
      let region = placement(3, 8, 9, 12);
      let part = blur.blur_region(&mask, at, at, region);

      for (row, part_row) in part.chunks_exact(region.width as usize).enumerate() {
        let y = (region.top + row as i32 - whole_region.top) as usize;
        let x = (region.left - whole_region.left) as usize;
        let start = y * whole_region.width as usize + x;

        assert_eq!(
          part_row,
          &whole[start..start + region.width as usize],
          "sigma {sigma}"
        );
      }
    }
  }

  #[test]
  fn the_mask_past_the_source_window_casts_nothing() {
    let blur = MaskBlur::new(2.5).unwrap_or_else(|| unreachable!("2.5 should blur"));
    let at = placement(0, 0, 4, 1);
    let region = placement(-10, -10, 24, 21);

    assert_eq!(
      blur.blur_region(&[255, 255, 9, 9], at, placement(0, 0, 2, 1), region),
      blur.blur_region(&[255, 255, 0, 0], at, at, region)
    );
  }
}
