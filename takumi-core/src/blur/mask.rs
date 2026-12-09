//! Skia's
//! [`SkMaskBlurFilter`](https://skia.googlesource.com/skia/+/refs/heads/main/src/core/SkMaskBlurFilter.cpp),
//! which blurs an A8 mask with integer arithmetic: a discrete Gaussian for a sigma below 2, three
//! box passes above. [`MaskBlur::blur_region`] computes just the pixels it is asked for.

use super::{LineBlur, Source, Span, TripleBox, blur_separable};
use crate::geometry::Placement;

/// Skia's `SkMaskBlurFilter` at one sigma for both axes.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MaskBlur(Kernel);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kernel {
  /// `small_blur`, for a sigma below 2.
  Gauss(GaussKernel),
  /// `PlanGauss`, for a sigma of 2 or more.
  TripleBox(TripleBox),
}

impl MaskBlur {
  /// `kMaxSigma` in `SkMaskBlurFilter.cpp`, the deviation its constructor pins a sigma to.
  const MAX_SIGMA: f64 = 135.0;

  /// Skia's `kMaxMargin` in `compute_mask_bounds`.
  const MAX_CLIP_MARGIN: u32 = 128;

  /// The blur at `sigma`, or none where `SkMaskBlurFilter::hasNoBlur` finds it leaves the mask as
  /// it is.
  pub fn new(sigma: f32) -> Option<Self> {
    let sigma = f64::from(sigma).clamp(0.0, Self::MAX_SIGMA);

    if sigma.is_nan() || sigma < 1.0 / 3.0 {
      return None;
    }

    Some(Self(if sigma < 2.0 {
      Kernel::Gauss(GaussKernel::new(sigma))
    } else {
      Kernel::TripleBox(TripleBox::of_mask(sigma))
    }))
  }

  /// How far the blur grows a mask on each side, the margin `SkMaskBlurFilter::blur` returns.
  pub fn border(self) -> u32 {
    LineBlur::border(self)
  }

  /// How far past the clip bounds Skia's `compute_mask_bounds` keeps a mask for the blur to read,
  /// the border up to its `kMaxMargin`.
  pub fn clip_margin(self) -> u32 {
    self.border().min(Self::MAX_CLIP_MARGIN)
  }

  /// The pixels of `region` once the blur spreads the part of `mask` at `mask_at` that lies within
  /// `source`, everything else transparent. `small_blur` blurs the columns first and
  /// `SkMaskBlurFilter::blur` the rows first.
  pub fn blur_region(
    self,
    mask: &[u8],
    mask_at: Placement,
    source: Placement,
    region: Placement,
  ) -> Vec<u8> {
    let spans = |placement: Placement| {
      [
        Span::new(i64::from(placement.left), i64::from(placement.right())),
        Span::new(i64::from(placement.top), i64::from(placement.bottom())),
      ]
    };
    let at = spans(mask_at);
    let window = spans(source);
    let region = spans(region);

    if mask.len() != at[0].len() * at[1].len() {
      return vec![0; region[0].len() * region[1].len()];
    }

    let first = match self.0 {
      Kernel::Gauss(_) => 1,
      Kernel::TripleBox(_) => 0,
    };

    blur_separable(
      Source {
        pixels: mask.as_chunks::<1>().0,
        at,
        window: [0, 1].map(|axis| window[axis].intersect(at[axis])),
      },
      [Some(self); 2],
      first,
      region,
    )
    .into_flattened()
  }
}

impl LineBlur for MaskBlur {
  fn border(self) -> u32 {
    match self.0 {
      Kernel::Gauss(kernel) => kernel.border(),
      Kernel::TripleBox(kernel) => kernel.border(),
    }
  }

  fn blur_line<const N: usize>(
    self,
    source: &[[u8; N]],
    source_start: i64,
    out: &mut [[u8; N]],
    out_start: i64,
    sums: &mut Vec<[u32; N]>,
  ) {
    match self.0 {
      Kernel::Gauss(kernel) => kernel.blur_line(source, source_start, out, out_start, sums),
      Kernel::TripleBox(kernel) => kernel.blur_line(source, source_start, out, out_start, sums),
    }
  }
}

/// Skia's `SkGaussFilter` factors in 0.16 fixed point, as `small_blur` prepares them.
#[derive(Clone, Copy, Debug, PartialEq)]
struct GaussKernel {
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
}

impl LineBlur for GaussKernel {
  fn border(self) -> u32 {
    self.radius as u32
  }

  /// `blur_x_radius_N` and `blur_y_radius_N`: each output sums its sources' `mulhi` products in
  /// 8.8 fixed point from a half, then drops the fraction.
  fn blur_line<const N: usize>(
    self,
    source: &[[u8; N]],
    source_start: i64,
    out: &mut [[u8; N]],
    out_start: i64,
    _: &mut Vec<[u32; N]>,
  ) {
    let radius = self.radius as i64;

    for (index, pixel) in out.iter_mut().enumerate() {
      let at = out_start + index as i64;
      let mut sums = [0x80u16; N];

      for offset in -radius..=radius {
        let Some(read) = usize::try_from(at + offset - source_start)
          .ok()
          .and_then(|index| source.get(index))
        else {
          continue;
        };
        let factor = u32::from(self.factors[offset.unsigned_abs() as usize]);

        for (sum, &alpha) in sums.iter_mut().zip(read) {
          *sum = sum.wrapping_add((((u32::from(alpha) << 8) * factor) >> 16) as u16);
        }
      }
      *pixel = sums.map(|sum| (sum >> 8) as u8);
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

#[cfg(test)]
mod tests {
  use super::MaskBlur;
  use crate::geometry::Placement;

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
