//! Three box blurs in a row, the Gaussian approximation Skia's
//! [`SkMaskBlurFilter`](https://skia.googlesource.com/skia/+/refs/heads/main/src/core/SkMaskBlurFilter.cpp)
//! runs on masks.

use std::f64::consts::PI;

/// Skia's `PlanGauss`: three box passes of `window`, `window`, and `window` or `window + 1`
/// pixels, scaled by a 32-bit reciprocal of their product.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TripleBox {
  widths: [u32; 3],
  border: u32,
  weight: u64,
}

impl TripleBox {
  /// The boxes `SkMaskBlurFilter` blurs a mask of `sigma` with.
  pub fn new(sigma: f64) -> Self {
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

  /// How far the boxes spread a pixel on each side.
  pub fn border(self) -> u32 {
    self.border
  }

  /// `PlanGauss::Scan::blur` of `source`, which starts at `source_start`, into `out`, which starts
  /// at `out_start`. Its forward and backward passes both sum the exact convolution with the
  /// symmetric kernel the three boxes make, so this sums it in one direction.
  #[inline]
  pub fn blur_line(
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
