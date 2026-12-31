//! Skia's raster pipeline stages for an `skcms_TransferFunction`, on its approximate `powf`.

use takumi_core::skcms::TransferFunction;

use crate::pipeline::{F, LANES};

/// 2^23: above this magnitude every `f32` is already an integer, and below it adding `±2^23`
/// rounds half to even without libm `floorf`/`rintf` calls.
const INTEGRAL: f32 = 8_388_608.0;

/// The stage `appendTransferFunction` picks for `transfer_fn`: `gamma_` for a pure power and
/// `parametric` otherwise, each on the magnitude with the sign put back.
pub(crate) fn transfer_stage(transfer_fn: &TransferFunction, values: &mut [f32]) {
  let (chunks, remainder) = values.as_chunks_mut::<LANES>();

  if !chunks.is_empty() {
    transfer_stage_chunks(transfer_fn, chunks);
  }

  if !remainder.is_empty() {
    let mut tail = [0.0; LANES];

    tail[..remainder.len()].copy_from_slice(remainder);
    transfer_stage_chunks(transfer_fn, std::slice::from_mut(&mut tail));
    remainder.copy_from_slice(&tail[..remainder.len()]);
  }
}

/// [`transfer_stage`] over full [`LANES`] chunks, keeping one body shared by all callers.
#[inline(never)]
#[cfg_attr(target_arch = "wasm32", optimize(speed))]
pub(crate) fn transfer_stage_chunks(transfer_fn: &TransferFunction, chunks: &mut [F]) {
  let TransferFunction {
    g,
    a,
    b,
    c,
    d,
    e,
    f,
  } = *transfer_fn;
  let pure_power = a == 1.0 && b == 0.0 && c == 0.0 && d == 0.0 && e == 0.0 && f == 0.0;

  #[cfg(all(target_arch = "wasm32", not(target_feature = "simd128")))]
  if pure_power {
    for value in chunks.as_flattened_mut() {
      let sign = value.to_bits() & 0x8000_0000;
      let result = approx_powf(value.abs(), g);

      *value = f32::from_bits(result.to_bits() | sign);
    }
  } else {
    for value in chunks.as_flattened_mut() {
      let sign = value.to_bits() & 0x8000_0000;
      let magnitude = value.abs();
      let result = if magnitude <= d {
        c * magnitude + f
      } else {
        approx_powf(a * magnitude + b, g) + e
      };

      *value = f32::from_bits(result.to_bits() | sign);
    }
  }

  #[cfg(not(all(target_arch = "wasm32", not(target_feature = "simd128"))))]
  for values in chunks {
    if !pure_power && values.iter().all(|value| value.abs() <= d) {
      for value in values {
        let sign = value.to_bits() & 0x8000_0000;
        let result = c * value.abs() + f;

        *value = f32::from_bits(result.to_bits() | sign);
      }
      continue;
    }

    for value in values {
      let sign = value.to_bits() & 0x8000_0000;
      let magnitude = value.abs();
      let base = if pure_power {
        magnitude
      } else {
        a * magnitude + b
      };
      let pow = approx_powf(base, g);
      let result = if pure_power {
        pow
      } else if magnitude <= d {
        c * magnitude + f
      } else {
        pow + e
      };

      *value = f32::from_bits(result.to_bits() | sign);
    }
  }
}

/// The raster pipeline's `approx_powf`.
#[inline(always)]
fn approx_powf(x: f32, y: f32) -> f32 {
  #[cfg(all(target_arch = "wasm32", not(target_feature = "simd128")))]
  if x == 0.0 || x == 1.0 {
    return x;
  }

  let pow = approx_pow2(approx_log2(x) * y);

  #[cfg(all(target_arch = "wasm32", not(target_feature = "simd128")))]
  {
    pow
  }
  #[cfg(not(all(target_arch = "wasm32", not(target_feature = "simd128"))))]
  if x == 0.0 || x == 1.0 { x } else { pow }
}

/// The raster pipeline's `approx_log2`.
#[allow(clippy::excessive_precision)]
#[inline(always)]
fn approx_log2(x: f32) -> f32 {
  let bits = x.to_bits();
  let e = bits as f32 * (1.0 / (1 << 23) as f32);
  let m = f32::from_bits((bits & 0x007f_ffff) | 0x3f00_0000);

  // `nmad(m, 1.498030302f, e - 124.225514990f)`.
  (e - 124.225_514_990 - m * 1.498_030_302) - 1.725_879_990 / (0.352_088_706_8 + m)
}

/// The raster pipeline's `approx_pow2`, rounding to the nearest bit pattern with ties to even as
/// its SIMD `round` does.
#[allow(clippy::excessive_precision)]
#[inline(always)]
fn approx_pow2(x: f32) -> f32 {
  const INFINITY_BITS: f32 = 0x7f80_0000 as f32;

  let f = x - floor_f32(x);
  let mut approx = (x + 121.274_057_500) - f * 1.490_129_070;

  approx += 27.728_023_300 / (4.842_525_68 - f);
  approx *= INTEGRAL;
  // Ordered comparisons send NaN to 0 and lower to `f32x4.pmax`/`pmin` and `maxps`/`minps`
  // without scalar NaN checks.
  approx = if approx > 0.0 { approx } else { 0.0 };
  approx = if approx < INFINITY_BITS {
    approx
  } else {
    INFINITY_BITS
  };

  f32::from_bits((round_ties_even_nonneg(approx) as i32) as u32)
}

#[cfg(any(
  target_arch = "wasm32",
  target_arch = "aarch64",
  target_feature = "sse4.1"
))]
#[inline(always)]
fn floor_f32(x: f32) -> f32 {
  x.floor()
}

#[cfg(not(any(
  target_arch = "wasm32",
  target_arch = "aarch64",
  target_feature = "sse4.1"
)))]
#[inline(always)]
fn floor_f32(x: f32) -> f32 {
  let bias = f32::from_bits(INTEGRAL.to_bits() | (x.to_bits() & 0x8000_0000));
  let rounded = (x + bias) - bias;
  let floored = rounded - if rounded > x { 1.0 } else { 0.0 };

  if x.abs() < INTEGRAL { floored } else { x }
}

#[cfg(any(
  target_arch = "wasm32",
  target_arch = "aarch64",
  target_feature = "sse4.1"
))]
#[inline(always)]
fn round_ties_even_nonneg(x: f32) -> f32 {
  x.round_ties_even()
}

#[cfg(not(any(
  target_arch = "wasm32",
  target_arch = "aarch64",
  target_feature = "sse4.1"
)))]
#[inline(always)]
fn round_ties_even_nonneg(x: f32) -> f32 {
  if x < INTEGRAL {
    (x + INTEGRAL) - INTEGRAL
  } else {
    x
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[allow(clippy::excessive_precision)]
  fn approx_pow2_reference(x: f32) -> f32 {
    const INFINITY_BITS: f32 = 0x7f80_0000 as f32;

    let f = x - x.floor();
    let mut approx = (x + 121.274_057_500) - f * 1.490_129_070;

    approx += 27.728_023_300 / (4.842_525_68 - f);
    approx *= (1 << 23) as f32;
    approx = approx.clamp(0.0, INFINITY_BITS);

    f32::from_bits(approx.round_ties_even() as u32)
  }

  fn transfer_stage_reference(transfer_fn: &TransferFunction, value: f32) -> f32 {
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
      if magnitude == 0.0 || magnitude == 1.0 {
        magnitude
      } else {
        approx_pow2_reference(approx_log2(magnitude) * g)
      }
    } else if magnitude <= d {
      c * magnitude + f
    } else {
      let base = a * magnitude + b;
      let pow = if base == 0.0 || base == 1.0 {
        base
      } else {
        approx_pow2_reference(approx_log2(base) * g)
      };

      pow + e
    };

    f32::from_bits(result.to_bits() | (value.to_bits() & 0x8000_0000))
  }

  #[test]
  fn approx_powf_stays_near_powf() {
    for x in (1..=100).map(|step| step as f32 / 100.0) {
      for y in [0.416_666_66, 2.4] {
        let error = (approx_powf(x, y) - x.powf(y)).abs();

        assert!(error < 1.0 / 1024.0, "{x}^{y} is off by {error}");
      }
    }
  }

  #[test]
  fn approx_pow2_matches_reference_across_special_and_boundary_inputs() {
    let mut inputs = vec![
      0.0_f32,
      -0.0,
      f32::INFINITY,
      f32::NEG_INFINITY,
      f32::NAN,
      f32::from_bits(0x7f80_0001),
      f32::from_bits(0xffc0_0000),
      f32::MIN_POSITIVE,
      -f32::MIN_POSITIVE,
      f32::from_bits(1),
      f32::from_bits(0x8000_0001),
      f32::MAX,
      f32::MIN,
      INTEGRAL,
      -INTEGRAL,
      INTEGRAL.next_down(),
      INTEGRAL.next_up(),
      (-INTEGRAL).next_down(),
      (-INTEGRAL).next_up(),
      128.0,
      129.0,
      -127.0,
      -128.0,
      -129.0,
    ];
    for step in -2000..=2000 {
      let x = step as f32 * 0.125;
      inputs.extend([x.next_down(), x, x.next_up()]);
    }

    for x in inputs {
      assert_eq!(
        approx_pow2(x).to_bits(),
        approx_pow2_reference(x).to_bits(),
        "mismatch at x={x:?} ({:#010x})",
        x.to_bits()
      );
    }
  }

  #[test]
  fn transfer_stage_matches_reference_across_curves_and_edge_inputs() {
    let srgb_inv = TransferFunction::SRGB.invert().unwrap();
    let curves = [
      TransferFunction::SRGB,
      srgb_inv,
      TransferFunction {
        g: 2.2,
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 0.0,
        e: 0.0,
        f: 0.0,
      },
      TransferFunction {
        g: 1.0 / 2.2,
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 0.0,
        e: 0.0,
        f: 0.0,
      },
      TransferFunction {
        g: 1.8,
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 0.0,
        e: 0.0,
        f: 0.0,
      },
      TransferFunction {
        g: 1.0 / 0.45,
        a: 1.0 / 1.099_296_8,
        b: 0.099_296_82 / 1.099_296_8,
        c: 1.0 / 4.5,
        d: 0.081_242_86,
        e: 0.0,
        f: 0.0,
      },
      TransferFunction {
        g: 2.4,
        a: -1.0,
        b: -0.5,
        c: 1.0,
        d: 0.1,
        e: 0.2,
        f: 0.0,
      },
    ];
    let mut inputs = vec![
      0.0_f32,
      -0.0,
      1.0,
      -1.0,
      2.0,
      -2.0,
      100.0,
      -100.0,
      1e30,
      -1e30,
      f32::INFINITY,
      f32::NEG_INFINITY,
      f32::NAN,
      f32::from_bits(0x7f80_0001),
      f32::from_bits(0xffc0_0000),
      f32::MIN_POSITIVE,
      -f32::MIN_POSITIVE,
      f32::from_bits(1),
      0.003_130_805_f32.next_down(),
      0.003_130_805,
      0.003_130_805_f32.next_up(),
      0.040_45_f32.next_down(),
      0.040_45,
      0.040_45_f32.next_up(),
    ];
    for step in -200..=1200 {
      inputs.push(step as f32 / 1000.0);
    }

    for curve in curves {
      let mut got = inputs.clone();
      transfer_stage(&curve, &mut got);
      for (&x, &y) in inputs.iter().zip(&got) {
        let expected = transfer_stage_reference(&curve, x);
        assert_eq!(
          y.to_bits(),
          expected.to_bits(),
          "mismatch for curve={curve:?} x={x:?} ({:#010x})",
          x.to_bits()
        );
      }

      let mut dark = [-0.001_f32; LANES + 3];
      let expected_dark: Vec<u32> = dark
        .iter()
        .map(|&x| transfer_stage_reference(&curve, x).to_bits())
        .collect();
      transfer_stage(&curve, &mut dark);
      for ((&x, &y), &exp) in [-0.001_f32; LANES + 3]
        .iter()
        .zip(&dark)
        .zip(&expected_dark)
      {
        assert_eq!(
          y.to_bits(),
          exp,
          "dark-chunk mismatch for curve={curve:?} x={x:?}"
        );
      }
    }
  }
}
