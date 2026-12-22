//! Runtime routines the compiler calls by symbol name.
//!
//! The release build returns pairs through several WebAssembly results, which compiler_builtins is
//! not built for, so the linker cannot join a caller to its `__multi3`. Its `fma` calls that symbol and
//! would read the product from memory that [`__multi3`] never writes, so this file has its own. Its
//! `fmod` and `hypot` link but take more space than these.

/// The bits of a double's significand that are stored.
const SIGNIFICAND_BITS: u32 = 52;

/// The product as [`product`] computes it. `extern "C"` would make rustc return it through memory.
#[cfg(takumi_wasm_release)]
#[unsafe(no_mangle)]
extern "unadjusted" fn __multi3(a: i128, b: i128) -> i128 {
  product(a, b)
}

/// The low 128 bits of `a * b`.
fn product(a: i128, b: i128) -> i128 {
  const LOW: u64 = 0xffff_ffff;

  let (a_low, a_high) = (a as u64, (a >> 64) as u64);
  let (b_low, b_high) = (b as u64, (b >> 64) as u64);
  let low = (a_low & LOW) * (b_low & LOW);
  let left = (a_low >> 32) * (b_low & LOW) + (low >> 32);
  let right = (a_low & LOW) * (b_low >> 32) + (left & LOW);
  let high = ((a_low >> 32) * (b_low >> 32) + (left >> 32) + (right >> 32))
    .wrapping_add(a_low.wrapping_mul(b_high))
    .wrapping_add(a_high.wrapping_mul(b_low));

  i128::from(right << 32 | low & LOW) | i128::from(high) << 64
}

/// `x * y + z` rounded once, by the alignment
/// [musl](https://git.musl-libc.org/cgit/musl/tree/src/math/fma.c) uses.
#[cfg_attr(takumi_wasm_release, unsafe(no_mangle))]
extern "C" fn fma(x: f64, y: f64, z: f64) -> f64 {
  if !x.is_finite() || !y.is_finite() || x == 0.0 || y == 0.0 {
    return x * y + z;
  }

  if z == 0.0 {
    return x * y;
  }

  if !z.is_finite() {
    return z;
  }

  let ((x_bits, x_exponent), (y_bits, y_exponent)) = (normalized(x), normalized(y));
  let (z_bits, z_exponent) = normalized(z);
  let mut exponent = x_exponent + y_exponent;
  let mut product = product(i128::from(x_bits), i128::from(y_bits)) as u128;
  let distance = z_exponent - exponent + 1074;

  let addend = if distance <= 0 {
    u128::from(shift_right_sticky(z_bits, distance.unsigned_abs()))
  } else if distance < 64 {
    u128::from(z_bits << distance) | u128::from(z_bits >> (64 - distance)) << 64
  } else {
    let shift = distance.unsigned_abs() - 64;
    let high = (product >> 64) as u64;

    if shift >= 64 {
      product = 1;
    } else if shift > 0 {
      product = u128::from(high >> shift) << 64
        | u128::from(high << (64 - shift) | shift_right_sticky(product as u64, shift));
    }
    exponent += distance - 64;
    u128::from(z_bits) << 64
  };

  let negative_product = x.is_sign_negative() != y.is_sign_negative();
  let (sum, negative) = if negative_product == z.is_sign_negative() {
    (product + addend, negative_product)
  } else if product < addend {
    (addend - product, z.is_sign_negative())
  } else {
    (product - addend, negative_product)
  };

  if sum == 0 {
    return 0.0;
  }

  let zeros = sum.leading_zeros();
  let (high, low) = if zeros < 64 {
    ((sum >> 64) as u64, sum as u64)
  } else {
    (sum as u64, 0)
  };
  let shift = zeros % 64;
  let significand = high << shift | low >> 1 >> (63 - shift) | u64::from(low << shift != 0);

  round(significand, exponent - zeros as i32 - 998).copysign(if negative { -1.0 } else { 1.0 })
}

/// The double nearest to `significand`, whose top bit is set, at a biased exponent of any size.
fn round(significand: u64, exponent: i32) -> f64 {
  if exponent >= 0x7ff {
    return f64::INFINITY;
  }

  let shift = (12 - exponent.min(1)).unsigned_abs();

  if shift > 64 {
    return 0.0;
  }

  let kept = significand.checked_shr(shift).unwrap_or(0);
  let dropped = significand << (64 - shift);
  let round_up = dropped > 1 << 63 || dropped == 1 << 63 && kept & 1 == 1;

  f64::from_bits(
    (u64::from(exponent.max(1).unsigned_abs() - 1) << SIGNIFICAND_BITS)
      + kept
      + u64::from(round_up),
  )
}

/// [`scaled`] with bit 52 set, which takes a subnormal below the smallest exponent.
fn normalized(value: f64) -> (u64, i32) {
  let (bits, exponent) = scaled(value);
  let shift = bits.leading_zeros() - (u64::BITS - SIGNIFICAND_BITS - 1);

  (bits << shift, exponent as i32 - shift as i32)
}

/// `bits >> shift` with the lowest bit set when any dropped bit was.
fn shift_right_sticky(bits: u64, shift: u32) -> u64 {
  match shift {
    0 => bits,
    1..64 => bits >> shift | u64::from(bits << (64 - shift) != 0),
    _ => u64::from(bits != 0),
  }
}

/// The remainder of `x / y` with the sign of `x`, which is always exact.
#[cfg_attr(takumi_wasm_release, unsafe(no_mangle))]
extern "C" fn fmod(x: f64, y: f64) -> f64 {
  if !x.is_finite() || y.is_nan() || y == 0.0 {
    return f64::NAN;
  }

  if x.abs() < y.abs() {
    return x;
  }

  let (mut remainder, exponent) = scaled(x);
  let (divisor, divisor_exponent) = scaled(y);
  let mut shift = exponent - divisor_exponent;

  remainder %= divisor;
  while shift > 0 {
    // A remainder below 2^53 has this much room.
    let step = shift.min(u64::BITS - SIGNIFICAND_BITS - 1);

    remainder = (remainder << step) % divisor;
    shift -= step;
  }

  if remainder == 0 {
    return 0f64.copysign(x);
  }

  let shift = divisor_exponent.min(SIGNIFICAND_BITS - remainder.ilog2());
  let bits = (remainder << shift) + (u64::from(divisor_exponent - shift) << SIGNIFICAND_BITS);

  f64::from_bits(bits).copysign(x)
}

/// The magnitude of a finite `value` as an integer and the power of two above the smallest double
/// it is scaled by.
fn scaled(value: f64) -> (u64, u32) {
  let bits = value.abs().to_bits();
  let exponent = ((bits >> SIGNIFICAND_BITS) as u32).saturating_sub(1);

  (bits - (u64::from(exponent) << SIGNIFICAND_BITS), exponent)
}

/// `sqrt(x * x + y * y)` without undue overflow or underflow, as
/// [musl](https://git.musl-libc.org/cgit/musl/tree/src/math/hypot.c) computes it.
#[cfg_attr(takumi_wasm_release, unsafe(no_mangle))]
extern "C" fn hypot(x: f64, y: f64) -> f64 {
  /// `value * value` and its rounding error.
  fn square(value: f64) -> (f64, f64) {
    const SPLIT: f64 = 134_217_729.0;

    let split = value * SPLIT;
    let high = value - split + split;
    let low = value - high;
    let square = value * value;

    (square, high * high - square + 2.0 * high * low + low * low)
  }

  let (x, y) = (x.abs(), y.abs());
  let (mut x, mut y) = if x.to_bits() < y.to_bits() {
    (y, x)
  } else {
    (x, y)
  };
  let (x_exponent, y_exponent) = (x.to_bits() >> 52, y.to_bits() >> 52);
  let mut scale = 1.0;

  if y_exponent == 0x7ff {
    return y;
  }

  if x_exponent == 0x7ff || y == 0.0 {
    return x;
  }

  if x_exponent - y_exponent > 64 {
    return x + y;
  }

  let two_to_700 = f64::from_bits((0x3ff + 700) << 52);

  if x_exponent > 0x3ff + 510 {
    scale = two_to_700;
    x /= two_to_700;
    y /= two_to_700;
  } else if y_exponent < 0x3ff - 450 {
    scale = 1.0 / two_to_700;
    x *= two_to_700;
    y *= two_to_700;
  }

  let (x_square, x_error) = square(x);
  let (y_square, y_error) = square(y);

  scale * (y_error + x_error + y_square + x_square).sqrt()
}

#[cfg(test)]
mod tests {
  use std::iter;

  use super::{fma, fmod, hypot, product};

  /// Bit patterns from every exponent, by [SplitMix64](https://prng.di.unimi.it/splitmix64.c).
  fn random_bits() -> impl Iterator<Item = u64> {
    let mut state = 0u64;

    iter::repeat_with(move || {
      state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);

      let mixed = (state ^ (state >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
      let mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);

      mixed ^ (mixed >> 31)
    })
  }

  /// Pairs of doubles of any exponent, of nearby exponents, and at the edges of the format.
  fn doubles() -> Vec<(f64, f64)> {
    const EDGES: [f64; 12] = [
      0.0,
      -0.0,
      1.0,
      -1.5,
      5e-324,
      -2.2e-308,
      f64::MIN_POSITIVE,
      f64::MAX,
      f64::MIN,
      f64::INFINITY,
      f64::NEG_INFINITY,
      f64::NAN,
    ];

    let mut bits = random_bits();
    let mut pairs: Vec<_> = EDGES
      .into_iter()
      .flat_map(|x| EDGES.map(|y| (x, y)))
      .collect();

    for _ in 0..100_000 {
      let (Some(x), Some(y)) = (bits.next(), bits.next()) else {
        break;
      };

      pairs.push((f64::from_bits(x), f64::from_bits(y)));
      pairs.push(((x as i64 as f64) / 65536.0, (y as i32 as f64) / 65536.0));
    }
    pairs
  }

  #[test]
  fn product_wraps_as_the_native_product_does() {
    let mut bits = random_bits().map(|bits| bits as i128);
    let mut next = || bits.next().unwrap() << 64 | bits.next().unwrap();

    for _ in 0..100_000 {
      let (a, b) = (next(), next());

      assert_eq!(product(a, b), a.wrapping_mul(b), "{a} * {b}");
    }
    for a in [0, 1, -1, i128::MIN, i128::MAX] {
      for b in [0, 1, -1, i128::MIN, i128::MAX] {
        assert_eq!(product(a, b), a.wrapping_mul(b), "{a} * {b}");
      }
    }
  }

  #[test]
  fn fma_rounds_once() {
    let mut bits = random_bits();
    let check = |x: f64, y: f64, z: f64| {
      let (ours, native) = (fma(x, y, z), x.mul_add(y, z));

      assert!(
        ours.to_bits() == native.to_bits() || ours.is_nan() && native.is_nan(),
        "fma({x:e}, {y:e}, {z:e}) is {ours:e}, not {native:e}"
      );
    };

    for (x, y) in doubles() {
      let noise = bits.next().unwrap();
      let product = x * y;

      for z in [
        f64::from_bits(noise),
        // Sums that cancel, down to the last bits.
        -product,
        -f64::from_bits(product.to_bits().wrapping_add(noise % 5)),
        product * f64::from_bits((0x3ff - noise % 130) << 52),
        -product * f64::from_bits((0x3ff + noise % 130) << 52),
        5e-324,
        0.0,
        f64::NEG_INFINITY,
      ] {
        check(x, y, z);
      }
      // Products near the smallest double, where the result is subnormal.
      check(x, f64::from_bits(noise % (1 << 52)), y * 1e-300);
      check(x * 1e-160, y * 1e-160, f64::from_bits(noise % (1 << 53)));
    }
  }

  #[test]
  fn fmod_is_exact() {
    for (x, y) in doubles() {
      let (ours, native) = (fmod(x, y), x % y);

      assert!(
        ours.to_bits() == native.to_bits() || ours.is_nan() && native.is_nan(),
        "{x:e} % {y:e} is {ours:e}, not {native:e}"
      );
    }
  }

  #[test]
  fn hypot_is_within_one_unit_of_the_last_place() {
    for (x, y) in doubles() {
      let (ours, native) = (hypot(x, y), x.hypot(y));

      assert!(
        ours.to_bits().abs_diff(native.to_bits()) <= 1 || ours.is_nan() && native.is_nan(),
        "hypot({x:e}, {y:e}) is {ours:e}, not {native:e}"
      );
    }
  }
}
