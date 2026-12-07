//! Three box blurs in a row, the Gaussian approximation Skia runs on masks in
//! [`SkMaskBlurFilter`](https://skia.googlesource.com/skia/+/refs/heads/main/src/core/SkMaskBlurFilter.cpp)
//! and on images in
//! [`SkBlurEngine`](https://skia.googlesource.com/skia/+/refs/heads/main/src/core/SkBlurEngine.cpp).

use std::{f32::consts::PI as SINGLE_PI, f64::consts::PI};

use super::LineBlur;

/// Three box passes of `window`, `window`, and `window` or `window + 1` pixels, scaled by a
/// 32-bit reciprocal of their product.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct TripleBox {
  widths: [u32; 3],
  border: u32,
  weight: u64,
  /// What each scaled sum adds before the fraction drops, to round it.
  bias: u64,
}

impl TripleBox {
  /// The boxes `SkMaskBlurFilter`'s `PlanGauss` blurs a mask of `sigma`, which the filter has
  /// pinned to its `kMaxSigma`, with.
  pub(super) fn of_mask(sigma: f64) -> Self {
    let window = ((sigma * 3.0 * (2.0 * PI).sqrt() / 4.0 + 0.5).floor() as u32).max(1);

    Self::of_window(window, |_, _| 1 << 31)
  }

  /// The boxes `SkBlurEngine`'s `ThreeBoxApproxPass` blurs an image of `sigma` with, none where
  /// its window of one pixel leaves the image as it is. Its sums start from half the divisor,
  /// `skvx::ScaledDividerU32::half`, rather than rounding the scaled sum.
  pub(crate) fn of_image_filter(sigma: f32) -> Option<Self> {
    let window = box_blur_window(sigma);

    (window > 1).then(|| Self::of_window(window, |divisor, weight| divisor.div_ceil(2) * weight))
  }

  /// The boxes of `window`, whose scaled sums add what `bias` makes of the divisor and its
  /// reciprocal.
  fn of_window(window: u32, bias: impl FnOnce(u64, u64) -> u64) -> Self {
    let odd = window & 1 == 1;
    let border = if odd {
      3 * ((window - 1) / 2)
    } else {
      3 * (window / 2) - 1
    };
    let divisor = u64::from(window).pow(3) + if odd { 0 } else { u64::from(window).pow(2) };
    let weight = (1.0 / divisor as f64 * (1u64 << 32) as f64).round() as u64;

    Self {
      widths: [window, window, if odd { window } else { window + 1 }],
      border,
      weight,
      bias: bias(divisor, weight),
    }
  }
}

impl LineBlur for TripleBox {
  fn border(self) -> u32 {
    self.border
  }

  /// `PlanGauss::Scan::blur` and `ThreeBoxApproxPass::blurSegment`. Their forward and backward
  /// passes both sum the exact convolution with the symmetric kernel the three boxes make, so
  /// this sums it in one direction.
  #[inline]
  fn blur_line<const N: usize>(
    self,
    source: &[[u8; N]],
    source_start: i64,
    out: &mut [[u8; N]],
    out_start: i64,
    sums: &mut Vec<[u32; N]>,
  ) {
    let border = self.border as usize;
    let len = out.len() + 2 * border;
    // Where in `source` the line's first sum reads, wide enough for any two `i64` starts.
    let first = i128::from(out_start) - i128::from(self.border) - i128::from(source_start);
    let skipped = usize::try_from(-first).unwrap_or(0).min(len);
    let read = usize::try_from(first.max(0))
      .ok()
      .and_then(|start| source.get(start..))
      .unwrap_or_default();

    sums.clear();
    sums.resize(skipped, [0; N]);
    sums.extend(
      read
        .iter()
        .take(len - skipped)
        .map(|pixel| pixel.map(u32::from)),
    );
    sums.resize(len, [0; N]);

    // Each pass turns the line into running totals, then each total less the one a box back. The
    // totals wrap, but every box sum fits in a `u32`, as `PlanGauss` keeps its window below 256.
    for width in self.widths {
      let width = width as usize;
      let mut running = [0u32; N];

      for sum in sums.iter_mut() {
        for (running, sum) in running.iter_mut().zip(sum.iter_mut()) {
          *running = running.wrapping_add(*sum);
          *sum = *running;
        }
      }
      for index in (width..sums.len()).rev() {
        let back = sums[index - width];

        for (sum, back) in sums[index].iter_mut().zip(back) {
          *sum = sum.wrapping_sub(back);
        }
      }
    }

    // A pass's sum ends at its last source, so the sum centred on output `index` lies `2 * border`
    // into the line, and the first `2 * border` sums, short of sources, go unread.
    for (pixel, sum) in out.iter_mut().zip(&sums[2 * border..]) {
      *pixel = sum.map(|sum| ((self.weight * u64::from(sum) + self.bias) >> 32) as u8);
    }
  }
}

/// `SkBlurEngine::BoxBlurWindow` in single precision, as Skia computes it.
fn box_blur_window(sigma: f32) -> u32 {
  ((sigma * 3.0 * (2.0 * SINGLE_PI).sqrt() / 4.0 + 0.5).floor() as u32).max(1)
}
