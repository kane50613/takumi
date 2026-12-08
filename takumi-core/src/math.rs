//! Float helpers shared across the crate: Skia's nearly-zero tolerance, hashing and approximate
//! comparison of floats, an angle polynomial that renders the same on every platform, and the
//! transcendental functions of an `f32`.
//!
//! Those functions evaluate in `f64` and round once. Blink computes most of them in double, and the
//! rounded result is at least as close as a float libm's where Chrome calls one, such as `cosf`.
//! The wasm then links one libm family, not two.

use std::hash::{Hash, Hasher};

/// `SK_ScalarNearlyZero`: the tolerance Skia treats a float as zero within.
pub const NEARLY_ZERO: f32 = 1.0 / 4096.0;

/// `SkScalarNearlyZero` with a tolerance.
pub fn nearly_zero(value: f32, tolerance: f32) -> bool {
  value.abs() <= tolerance
}

/// `value` with NaN as 0 and the infinities as the largest finite floats, as Blink's
/// `ClampTo<float>` and a top-level calculation take it.
/// <https://drafts.csswg.org/css-values-4/#top-level-calculation>
pub fn clamp_to_finite(value: f32) -> f32 {
  if value.is_nan() {
    0.0
  } else {
    value.clamp(f32::MIN, f32::MAX)
  }
}

/// Whether `a` and `b` are equal, any two NaNs included so that [`Eq`] holds.
pub(crate) fn eq_f32(a: f32, b: f32) -> bool {
  a == b || (a.is_nan() && b.is_nan())
}

/// Hashes `value` as [`eq_f32`] equates floats, `-0.0` as `0.0` and every NaN as one.
pub(crate) fn hash_f32<H: Hasher>(value: f32, state: &mut H) {
  let value = if value.is_nan() { f32::NAN } else { value };

  (value + 0.0).to_bits().hash(state);
}

/// The angle of `(x, y)` as a turn in `[0, 1]`, Skia's `xy_to_unit_angle` stage, 0 at the origin.
#[inline(always)]
pub fn xy_to_unit_angle(x: f32, y: f32) -> f32 {
  let x_abs = x.abs();
  let y_abs = y.abs();
  let slope = x_abs.min(y_abs) / x_abs.max(y_abs);
  let s = slope * slope;
  let mut phi =
    slope * (1.591_211_7e-1 + s * (-5.185_397e-2 + s * (2.476_102e-2 + s * -7.054_738e-3)));

  if x_abs < y_abs {
    phi = 0.25 - phi;
  }
  if x < 0.0 {
    phi = 0.5 - phi;
  }
  if y < 0.0 {
    phi = 1.0 - phi;
  }
  if phi.is_nan() { 0.0 } else { phi }
}

macro_rules! in_f64 {
  ($($name:ident),*) => {
    $(
      #[doc = concat!("`x.", stringify!($name), "()`.")]
      pub fn $name(x: f32) -> f32 {
        f64::from(x).$name() as f32
      }
    )*
  };
}

in_f64!(sin, cos, tan, asin, acos, atan, exp, exp2, ln, log2);

/// `x.sin_cos()`.
pub fn sin_cos(x: f32) -> (f32, f32) {
  let (sin, cos) = f64::from(x).sin_cos();

  (sin as f32, cos as f32)
}

/// `y.atan2(x)`.
pub fn atan2(y: f32, x: f32) -> f32 {
  f64::from(y).atan2(f64::from(x)) as f32
}

/// `x.powf(y)`.
pub fn pow(x: f32, y: f32) -> f32 {
  f64::from(x).powf(f64::from(y)) as f32
}

/// Whether `a` and `b` are equal or within four ulps of each other with the same sign, as
/// strict-num's `approx_eq_ulps` and usvg compare floats.
pub fn approx_eq(a: f32, b: f32) -> bool {
  a == b || (a.is_sign_negative() == b.is_sign_negative() && a.to_bits().abs_diff(b.to_bits()) <= 4)
}

#[cfg(test)]
mod tests {
  use std::f32::consts::TAU;

  #[test]
  fn unit_angle_matches_atan2() {
    let values = [-10.0_f32, -2.0, -1.0, -0.5, -0.1, 0.1, 0.5, 1.0, 2.0, 10.0];
    for &y in &values {
      for &x in &values {
        let expected = super::atan2(y, x).rem_euclid(TAU) / TAU;
        let actual = super::xy_to_unit_angle(x, y);
        let distance = (actual - expected).abs();
        let distance = distance.min((1.0 - distance).abs());
        assert!(
          distance <= 5e-5,
          "({x}, {y}): expected {expected}, got {actual}"
        );
      }
    }
    assert_eq!(super::xy_to_unit_angle(0.0, 0.0), 0.0);
    assert_eq!(super::xy_to_unit_angle(1.0, 0.0), 0.0);
  }
}
