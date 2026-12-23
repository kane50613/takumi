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

/// The channels of `pixel`, an RGBA pixel as a little-endian word, times `factor` over 255, each
/// rounded as [`mul_div_255`] rounds it. Two channels share a multiplication, so a loop over pixels
/// vectorizes without widening or shuffling them.
#[inline(always)]
pub fn scale_channels(pixel: u32, factor: u32) -> u32 {
  const EVEN: u32 = 0x00FF_00FF;

  let scale = |channels: u32| {
    let biased = channels * factor + 0x0080_0080;

    biased + ((biased >> 8) & EVEN)
  };

  ((scale(pixel & EVEN) >> 8) & EVEN) | (scale((pixel >> 8) & EVEN) & !EVEN)
}

pub(crate) fn lerp(lhs: f32, rhs: f32, progress: f32) -> f32 {
  lhs + (rhs - lhs) * progress
}

/// Blink's `InterpolableNumber::Interpolate`, which weighs each endpoint whole, so endpoints whose
/// difference overflows still blend.
pub(crate) fn interpolate_number(from: f64, to: f64, progress: f64) -> f64 {
  if progress == 0.0 || from == to {
    from
  } else if progress == 1.0 {
    to
  } else {
    from * (1.0 - progress) + to * progress
  }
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
  use super::{div_255, mul_div_255, scale_channels};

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
        assert_eq!(
          scale_channels(u32::from_le_bytes([a, 255, 0, a]), u32::from(b)).to_le_bytes(),
          [mul_div_255(a, b), b, 0, mul_div_255(a, b)]
        );
      }
    }
  }
}
