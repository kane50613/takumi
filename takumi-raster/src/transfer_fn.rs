//! Skia's raster pipeline stages for an `skcms_TransferFunction`, on its approximate `powf`.

use crate::simd::FusedMulAdd;
use takumi_core::skcms::TransferFunction;

/// The stage `appendTransferFunction` picks for `transfer_fn`: `gamma_` for a pure power and
/// `parametric` otherwise, each on the magnitude with the sign put back.
#[inline(always)]
pub(crate) fn transfer_stage(
  transfer_fn: &TransferFunction,
  value: f32,
  mad: impl FusedMulAdd,
) -> f32 {
  let TransferFunction {
    g,
    a,
    b,
    c,
    d,
    e,
    f,
  } = *transfer_fn;
  let magnitude = value.abs();
  let pure_power = a == 1.0 && b == 0.0 && c == 0.0 && d == 0.0 && e == 0.0 && f == 0.0;
  let result = if pure_power {
    approx_powf(magnitude, g, mad)
  } else if magnitude <= d {
    mad.fused_mul_add(c, magnitude, f)
  } else {
    approx_powf(mad.fused_mul_add(a, magnitude, b), g, mad) + e
  };

  f32::from_bits(result.to_bits() | (value.to_bits() & 0x8000_0000))
}

/// The raster pipeline's `approx_powf`.
#[inline(always)]
fn approx_powf(x: f32, y: f32, mad: impl FusedMulAdd) -> f32 {
  if x == 0.0 || x == 1.0 {
    return x;
  }

  approx_pow2(approx_log2(x, mad) * y, mad)
}

/// The raster pipeline's `approx_log2`.
#[allow(clippy::excessive_precision)]
#[inline(always)]
fn approx_log2(x: f32, mad: impl FusedMulAdd) -> f32 {
  let bits = x.to_bits();
  let e = bits as f32 * (1.0 / (1 << 23) as f32);
  let m = f32::from_bits((bits & 0x007f_ffff) | 0x3f00_0000);

  mad.fused_mul_add(-m, 1.498_030_302, e - 124.225_514_990) - 1.725_879_990 / (0.352_088_706_8 + m)
}

/// The raster pipeline's `approx_pow2`, rounding to the nearest bit pattern with ties to even as
/// its SIMD `round` does.
#[allow(clippy::excessive_precision)]
#[inline(always)]
fn approx_pow2(x: f32, mad: impl FusedMulAdd) -> f32 {
  const INFINITY_BITS: f32 = 0x7f80_0000 as f32;

  let f = x - x.floor();
  let mut approx = mad.fused_mul_add(-f, 1.490_129_070, x + 121.274_057_500);

  approx += 27.728_023_300 / (4.842_525_68 - f);
  approx *= (1 << 23) as f32;
  approx = approx.clamp(0.0, INFINITY_BITS);

  f32::from_bits(approx.round_ties_even() as u32)
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::simd::Baseline;

  #[test]
  fn approx_powf_stays_near_powf() {
    for x in (1..=100).map(|step| step as f32 / 100.0) {
      for y in [0.416_666_66, 2.4] {
        let error = (approx_powf(x, y, Baseline) - x.powf(y)).abs();

        assert!(error < 1.0 / 1024.0, "{x}^{y} is off by {error}");
      }
    }
  }
}
