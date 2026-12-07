//! Small numeric helpers shared across style resolution and paint backends.

/// `v / 255` rounded to nearest for `v` up to `255 * 255`, the product of two bytes, by shifts
/// alone: Skia's `div255` on NEON, `vrshrq_n_u16(vrsraq_n_u16(v, v, 8), 8)`.
#[inline(always)]
pub fn div_255(v: u16) -> u8 {
  debug_assert!(v <= 255 * 255, "{v} is past the product of two bytes");

  ((v + ((v + 128) >> 8) + 128) >> 8) as u8
}

/// [`div_255`] of `a * b`, in 16-bit lanes so a loop over bytes vectorizes twice as wide.
#[inline(always)]
pub fn mul_div_255(a: u8, b: u8) -> u8 {
  div_255(u16::from(a) * u16::from(b))
}

/// `f * m + a` rounded once, as [`f32::mul_add`] has it, on every target. Skia's `highp` `mad`
/// fuses only in its NEON and AVX2 builds and rounds twice in the others. A target without FMA
/// fuses here where Chromium would round twice, so every target paints the same bits.
#[inline(always)]
pub fn fused_mul_add(f: f32, m: f32, a: f32) -> f32 {
  #[cfg(any(target_arch = "aarch64", target_feature = "fma"))]
  {
    f.mul_add(m, a)
  }
  #[cfg(not(any(target_arch = "aarch64", target_feature = "fma")))]
  {
    fused_mul_add_wide(f, m, a)
  }
}

/// [`fused_mul_add`] of each lane. Where no FMA instruction exists, the lanes add their `f64`
/// products at once, and only a chunk with a sum that may round twice, which
/// `may_round_twice` finds, looks for the tie lane by lane.
#[inline(always)]
pub fn fused_mul_add_lanes<const N: usize>(f: [f32; N], m: [f32; N], a: [f32; N]) -> [f32; N] {
  #[cfg(any(target_arch = "aarch64", target_feature = "fma"))]
  {
    lanes(|lane| f[lane].mul_add(m[lane], a[lane]))
  }
  #[cfg(not(any(target_arch = "aarch64", target_feature = "fma")))]
  {
    let sums: [f64; N] = lanes(|lane| f64::from(f[lane]) * f64::from(m[lane]) + f64::from(a[lane]));
    let suspect = sums
      .iter()
      .fold(false, |suspect, &sum| suspect | may_round_twice(sum));

    if suspect {
      return lanes(|lane| fused_mul_add_wide(f[lane], m[lane], a[lane]));
    }
    lanes(|lane| sums[lane] as f32)
  }
}

/// Each lane's `value`, as [`std::array::from_fn`] builds them but always inlined, so the loop
/// vectorizes.
#[inline(always)]
pub fn lanes<T: Copy + Default, const N: usize>(mut value: impl FnMut(usize) -> T) -> [T; N] {
  let mut lanes = [T::default(); N];

  for (lane, slot) in lanes.iter_mut().enumerate() {
    *slot = value(lane);
  }
  lanes
}

/// The low bits of an `f64` that sits halfway between two normal `f32` values.
const HALFWAY: u64 = 1 << 28;

/// Whether `sum`, `f * m + a` in `f64`, may round to `f32` other than its exact value would: its low
/// bits make it a tie between two normal `f32` values, or it lies among the subnormals, whose
/// spacing is coarser. Any other sum rounds once.
#[cfg_attr(any(target_arch = "aarch64", target_feature = "fma"), allow(dead_code))]
#[inline(always)]
fn may_round_twice(sum: f64) -> bool {
  let low = sum.to_bits() as u32;

  // `|` and `&` rather than `||` and `&&`, so the lanes test without branching.
  (low & (2 * HALFWAY as u32 - 1) == HALFWAY as u32)
    | ((sum != 0.0) & (sum.abs() < f64::from(f32::MIN_POSITIVE)))
}

/// [`fused_mul_add`] in `f64`, where the product is exact and only a sum that lands halfway
/// between two `f32` values rounds twice: libm's `fma_wide_round`, inlined where no FMA
/// instruction exists so the stages that call it keep vectorizing. libm looks for the tie at the
/// spacing of normal `f32` values, which misses one between two subnormals, so a sum below the
/// smallest normal `f32` looks for it at the subnormal spacing.
/// <https://github.com/rust-lang/compiler-builtins/blob/main/libm/src/math/generic/fma_wide.rs>
#[cfg_attr(any(target_arch = "aarch64", target_feature = "fma"), allow(dead_code))]
#[inline(always)]
fn fused_mul_add_wide(f: f32, m: f32, a: f32) -> f32 {
  // Adding and then subtracting it rounds a non-negative `f64` below 2^52 to an integer.
  const ROUND: f64 = (1_u64 << 52) as f64;
  // 2^150.
  const SUBNORMAL_TIES: f64 = f64::from_bits((1023 + 150) << 52);

  let product = f64::from(f) * f64::from(m);
  let addend = f64::from(a);
  let sum = product + addend;
  let bits = sum.to_bits();
  // Subnormal `f32` values lie 2^-149 apart, so a tie between two is an odd multiple of 2^-150.
  let scaled = sum.abs() * SUBNORMAL_TIES;
  let half = scaled * 0.5;
  let tie = if sum.abs() < f64::from(f32::MIN_POSITIVE) {
    (scaled + ROUND) - ROUND == scaled && (half + ROUND) - ROUND != half
  } else {
    bits & (2 * HALFWAY - 1) == HALFWAY
  };

  if !tie || sum.is_nan() || (sum - product == addend && sum - addend == product) {
    return sum as f32;
  }
  let negative = sum.is_sign_negative();
  let error = if negative == (addend > product) {
    product - sum + addend
  } else {
    addend - sum + product
  };
  let toward_error = if negative == (error < 0.0) {
    bits + 1
  } else {
    bits - 1
  };

  f64::from_bits(toward_error) as f32
}

pub(crate) fn lerp(lhs: f32, rhs: f32, progress: f32) -> f32 {
  lhs + (rhs - lhs) * progress
}

fn gcd(mut lhs: usize, mut rhs: usize) -> usize {
  while rhs != 0 {
    let remainder = lhs % rhs;
    lhs = rhs;
    rhs = remainder;
  }
  lhs
}

pub(crate) fn lcm(lhs: usize, rhs: usize) -> usize {
  if lhs == 0 || rhs == 0 {
    return 0;
  }
  lhs / gcd(lhs, rhs) * rhs
}

#[cfg(test)]
mod tests {
  use std::array::from_fn;

  use super::{div_255, fused_mul_add_lanes, fused_mul_add_wide, mul_div_255};

  /// `v / 255` rounded to nearest, which no tie can reach since 255 is odd.
  fn rounded_div_255(v: u32) -> u8 {
    ((v + 127) / 255) as u8
  }

  #[test]
  fn divides_every_product_of_two_bytes_rounded_to_nearest() {
    for v in 0..=255 * 255 {
      assert_eq!(div_255(v), rounded_div_255(u32::from(v)));
    }
    for a in 0..=u8::MAX {
      for b in 0..=u8::MAX {
        assert_eq!(
          mul_div_255(a, b),
          rounded_div_255(u32::from(a) * u32::from(b))
        );
      }
    }
  }

  #[test]
  fn rounds_a_multiply_add_once_in_f64() {
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = || {
      state ^= state << 13;
      state ^= state >> 7;
      state ^= state << 17;
      state
    };
    let unit = |bits: u64| (bits >> 40) as f32 / (1 << 24) as f32;

    for _ in 0..2_000_000 {
      let (f, m) = (unit(next()) * 2.0 - 1.0, unit(next()) * 4.0);
      let spread = unit(next());
      // An addend near `-f * m` cancels the product's leading bits, where double rounding bites.
      let a = if next() & 1 == 0 {
        spread
      } else {
        -(f * m) * spread.mul_add(1e-6, 1.0)
      };

      assert_eq!(
        fused_mul_add_wide(f, m, a).to_bits(),
        f.mul_add(m, a).to_bits(),
        "{f} * {m} + {a}"
      );
    }
    for (f, m, a) in [
      (1.0 + f32::EPSILON, 1.0 + f32::EPSILON, -1.0),
      (0.1, 10.0, -1.0),
      (f32::MAX, 2.0, -f32::MAX),
      (f32::MIN_POSITIVE, 0.5, f32::from_bits(1)),
      (f32::NAN, 1.0, 1.0),
      // Lands just below the tie between two subnormals, which `f64` rounds up to it.
      (
        f32::from_bits(0x1a00_0001),
        f32::from_bits(0x19ff_fffe),
        f32::from_bits(0x007f_ffff),
      ),
      // Lands an ulp of `f64` below halfway, which `f64` rounds up to the tie.
      (
        8.0 + 8.0 * f32::EPSILON,
        8.0 - 8.0 * f32::EPSILON,
        1_073_741_952.0,
      ),
    ] {
      assert_eq!(
        fused_mul_add_wide(f, m, a).to_bits(),
        f.mul_add(m, a).to_bits()
      );
      // Beside a lane that rounds once, so the chunk is the lane's to flag.
      assert_eq!(
        fused_mul_add_lanes([f, 0.5], [m, 0.25], [a, 1.0]).map(f32::to_bits),
        [f.mul_add(m, a).to_bits(), 1.125_f32.to_bits()]
      );
    }
  }

  /// Chunks where every lane rounds once, and chunks with a lane whose `f64` sum is a tie.
  #[test]
  fn rounds_lanes_once_whichever_lane_ties() {
    let mut state = 0x2545_F491_4F6C_DD1D_u64;
    let mut next = || {
      state ^= state << 13;
      state ^= state >> 7;
      state ^= state << 17;
      state
    };
    let unit = |bits: u64| (bits >> 40) as f32 / (1 << 24) as f32;
    let tie = (
      8.0 + 8.0 * f32::EPSILON,
      8.0 - 8.0 * f32::EPSILON,
      1_073_741_952.0,
    );

    for chunk in 0..100_000 {
      let mut f: [f32; 8] = from_fn(|_| unit(next()) * 2.0 - 1.0);
      let mut m: [f32; 8] = from_fn(|_| unit(next()) * 4.0);
      let mut a: [f32; 8] = from_fn(|lane| -(f[lane] * m[lane]) * unit(next()).mul_add(1e-6, 1.0));

      if chunk % 3 == 0 {
        (f[chunk % 8], m[chunk % 8], a[chunk % 8]) = tie;
      }

      let expected: [u32; 8] = from_fn(|lane| f[lane].mul_add(m[lane], a[lane]).to_bits());

      assert_eq!(fused_mul_add_lanes(f, m, a).map(f32::to_bits), expected);
    }
  }
}
