//! The functions a math expression evaluates, as Blink's math_functions.h templates them on the
//! value type: `f64` for a specified `CSSMathExpressionNode`, and `f32` for the
//! `CalculationExpressionNode` a computed value holds.
//! <https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/platform/geometry/math_functions.h>

use std::{
  f64::consts::SQRT_2,
  mem::swap,
  ops::{Add, Div, Mul, Neg, Rem, Sub},
};

/// A floating-point type a math function evaluates in.
pub(crate) trait Precision:
  Copy
  + PartialOrd
  + Add<Output = Self>
  + Sub<Output = Self>
  + Mul<Output = Self>
  + Div<Output = Self>
  + Rem<Output = Self>
  + Neg<Output = Self>
{
  const ZERO: Self;
  const ONE: Self;
  const NAN: Self;
  const INFINITY: Self;
  const NEG_INFINITY: Self;
  const PI: Self;

  fn from_f64(value: f64) -> Self;
  fn to_f64(self) -> f64;
  fn abs(self) -> Self;
  fn hypot(self, other: Self) -> Self;
  fn copysign(self, sign: Self) -> Self;
  fn sqrt(self) -> Self;
  fn exp(self) -> Self;
  fn ln(self) -> Self;
  fn log2(self) -> Self;
  fn powf(self, exponent: Self) -> Self;
  fn tan(self) -> Self;
  fn asin(self) -> Self;
  fn acos(self) -> Self;
  fn atan(self) -> Self;
  fn atan2(self, x: Self) -> Self;
  fn is_nan(self) -> bool;
  fn is_infinite(self) -> bool;
  fn is_sign_negative(self) -> bool;
}

macro_rules! precision {
  ($($float:ident),*) => {$(
    impl Precision for $float {
      const ZERO: Self = 0.0;
      const ONE: Self = 1.0;
      const NAN: Self = $float::NAN;
      const INFINITY: Self = $float::INFINITY;
      const NEG_INFINITY: Self = $float::NEG_INFINITY;
      const PI: Self = std::$float::consts::PI;

      fn from_f64(value: f64) -> Self {
        value as $float
      }

      fn to_f64(self) -> f64 {
        f64::from(self)
      }

      fn abs(self) -> Self {
        $float::abs(self)
      }

      fn hypot(self, other: Self) -> Self {
        $float::hypot(self, other)
      }

      fn copysign(self, sign: Self) -> Self {
        $float::copysign(self, sign)
      }

      fn sqrt(self) -> Self {
        $float::sqrt(self)
      }

      fn exp(self) -> Self {
        $float::exp(self)
      }

      fn ln(self) -> Self {
        $float::ln(self)
      }

      fn log2(self) -> Self {
        $float::log2(self)
      }

      fn powf(self, exponent: Self) -> Self {
        $float::powf(self, exponent)
      }

      fn tan(self) -> Self {
        $float::tan(self)
      }

      fn asin(self) -> Self {
        $float::asin(self)
      }

      fn acos(self) -> Self {
        $float::acos(self)
      }

      fn atan(self) -> Self {
        $float::atan(self)
      }

      fn atan2(self, x: Self) -> Self {
        $float::atan2(self, x)
      }

      fn is_nan(self) -> bool {
        $float::is_nan(self)
      }

      fn is_infinite(self) -> bool {
        $float::is_infinite(self)
      }

      fn is_sign_negative(self) -> bool {
        $float::is_sign_negative(self)
      }
    }
  )*};
}

precision!(f32, f64);

/// Blink's `EqualsPreservingZeroSign`, from math_extras.h.
pub(crate) fn equals_preserving_zero_sign<T: Precision>(a: T, b: T) -> bool {
  a == b && a.is_sign_negative() == b.is_sign_negative()
}

/// The rounding strategy of `round()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Rounding {
  Nearest,
  Up,
  Down,
  ToZero,
}

impl Rounding {
  /// The keyword `round()` takes, Blink's `ToRoundingStrategyString`.
  pub(crate) fn keyword(self) -> &'static str {
    match self {
      Self::Nearest => "nearest",
      Self::Up => "up",
      Self::Down => "down",
      Self::ToZero => "to-zero",
    }
  }
}

/// A function that steps its value by a multiple of a step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Step {
  Round(Rounding),
  Mod,
  Rem,
}

impl Step {
  /// Blink's `EvaluateSteppedValueFunction`.
  /// <https://drafts.csswg.org/css-values-4/#round-infinities>
  pub(crate) fn evaluate<T: Precision>(self, a: T, b: T) -> T {
    if let Some(value) = self.pre_check(a, b) {
      return value;
    }

    let (lower, upper) = nearest_multiples(a, b);

    match self {
      Self::Round(Rounding::Nearest) => {
        if !a.is_infinite() && b.is_infinite() {
          return T::ZERO.copysign(a);
        }

        let negative = a < T::ZERO;
        let (lower, upper) = if negative {
          (upper, lower)
        } else {
          (lower, upper)
        };
        let distance = (a % b).abs();
        let half = b.abs() / T::from_f64(2.0);

        if distance < half || (negative && distance == half) {
          lower
        } else {
          upper
        }
      }
      Self::Round(Rounding::Up) => {
        if !a.is_infinite() && b.is_infinite() {
          if a == T::ZERO {
            a
          } else if a.is_sign_negative() {
            -T::ZERO
          } else {
            T::INFINITY
          }
        } else {
          upper
        }
      }
      Self::Round(Rounding::Down) => round_down(a, b),
      Self::Round(Rounding::ToZero) => {
        if !a.is_infinite() && b.is_infinite() {
          T::ZERO.copysign(a)
        } else if upper.abs() < lower.abs() {
          upper
        } else {
          lower
        }
      }
      Self::Mod => {
        if b.is_infinite() && a.is_sign_negative() != b.is_sign_negative() {
          return T::NAN;
        }

        let result = a % b;

        if result == T::ZERO {
          T::ZERO.copysign(b)
        } else if result.is_sign_negative() != b.is_sign_negative() {
          result + b
        } else {
          result
        }
      }
      Self::Rem => a % b,
    }
  }

  /// Blink's `PreCheckSteppedValueFunctionArguments`.
  fn pre_check<T: Precision>(self, a: T, b: T) -> Option<T> {
    if a.is_nan() || b.is_nan() || b == T::ZERO || (a.is_infinite() && b.is_infinite()) {
      return Some(T::NAN);
    }

    match self {
      Self::Round(_) if a % b == T::ZERO || (a.is_infinite() && !b.is_infinite()) => Some(a),
      Self::Mod | Self::Rem if a.is_infinite() => Some(T::NAN),
      _ => None,
    }
  }
}

/// Blink's `EvaluateRoundDownFunction`.
fn round_down<T: Precision>(a: T, b: T) -> T {
  let (lower, _) = nearest_multiples(a, b);

  if !a.is_infinite() && b.is_infinite() {
    if a == T::ZERO {
      a
    } else if a.is_sign_negative() {
      T::NEG_INFINITY
    } else {
      T::ZERO
    }
  } else {
    lower
  }
}

/// The multiples of `b` either side of `a`, Blink's `GetNearestMultiples`.
fn nearest_multiples<T: Precision>(a: T, b: T) -> (T, T) {
  let negative = a < T::ZERO;
  let (mut a, mut b) = (a.abs(), b.abs());
  let mut c = -(a % b);
  let lower = a + c;

  // Adding by increasing magnitude keeps a small term from rounding away.
  if a.abs() > c.abs() {
    (a, c) = (c, a);
  }
  if a.abs() > b.abs() {
    (a, b) = (b, a);
  }
  if b.abs() > c.abs() {
    (b, c) = (c, b);
  }

  let upper = a + b + c;

  if negative {
    (-upper, -lower)
  } else {
    (lower, upper)
  }
}

/// A trigonometric function, Blink's `EvaluateTrigonometricFunction`: `sin()`, `cos()` and
/// `tan()` of degrees, and the inverse functions in degrees.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Trigonometric {
  Sin,
  Cos,
  Tan,
  Asin,
  Acos,
  Atan,
  Atan2,
}

impl Trigonometric {
  /// Whether the function takes an angle and returns a number, which takes a number argument as
  /// radians, Blink's `ShouldConvertRad2DegForOperator`.
  pub(crate) fn takes_angle(self) -> bool {
    matches!(self, Self::Sin | Self::Cos | Self::Tan)
  }

  pub(crate) fn evaluate<T: Precision>(self, a: T, b: Option<T>) -> T {
    match self {
      Self::Sin => T::from_f64(sin_cos_degrees(a.to_f64()).0),
      Self::Cos => T::from_f64(sin_cos_degrees(a.to_f64()).1),
      Self::Tan => tan_degrees(a),
      Self::Asin => rad_to_deg(a.asin()),
      Self::Acos => rad_to_deg(a.acos()),
      Self::Atan => rad_to_deg(a.atan()),
      Self::Atan2 => rad_to_deg(a.atan2(b.unwrap_or(T::ZERO))),
    }
  }
}

/// The tangent of `degrees`, exact at multiples of 45deg, Blink's `TanDegrees`.
fn tan_degrees<T: Precision>(degrees: T) -> T {
  if degrees > T::from_f64(-90_000_000.0) && degrees < T::from_f64(90_000_000.0) {
    let octants = T::from_f64(degrees.to_f64() / 45.0);
    let octant = octants.to_f64() as i32;

    if f64::from(octant) == octants.to_f64() {
      return [
        T::ZERO,
        T::ONE,
        T::INFINITY,
        -T::ONE,
        T::ZERO,
        T::ONE,
        T::NEG_INFINITY,
        -T::ONE,
      ][(octant & 7) as usize];
    }
  }

  deg_to_rad(degrees).tan()
}

/// Base's `RadToDeg`.
pub(crate) fn rad_to_deg<T: Precision>(radians: T) -> T {
  radians * (T::from_f64(180.0) / T::PI)
}

/// Base's `DegToRad`.
fn deg_to_rad<T: Precision>(degrees: T) -> T {
  degrees * (T::PI / T::from_f64(180.0))
}

/// Blink's `EvaluateSignFunction`.
pub(crate) fn sign<T: Precision>(value: T) -> T {
  if value == T::ZERO || value.is_nan() {
    value
  } else if value > T::ZERO {
    T::ONE
  } else {
    -T::ONE
  }
}

/// Blink's `EvaluateLogFunction`.
/// <https://drafts.csswg.org/css-values-4/#exponent-infinities>
pub(crate) fn log<T: Precision>(a: T, b: Option<T>) -> T {
  if b == Some(T::ONE) {
    return T::NAN;
  }
  if a == T::ONE {
    return T::ZERO;
  }

  match b {
    Some(b) => a.log2() / b.log2(),
    None => a.ln(),
  }
}

/// Blink's `EvaluatePowFunction`.
pub(crate) fn pow<T: Precision>(a: T, b: T) -> T {
  if a.is_nan() || b.is_nan() || (a.abs() == T::ONE && b.is_infinite()) {
    return T::NAN;
  }

  a.powf(b)
}

/// One step of `hypot()`, `a` the previous step's result, Blink's `EvaluateHypotIteration`.
pub(crate) fn hypot_step<T: Precision>(a: T, b: T) -> T {
  if a.is_nan() || b.is_nan() {
    return T::NAN;
  }

  a.hypot(b)
}

/// `value` as Blink's `ClampTo<float>` converts a double: saturated at the float range, NaN kept.
pub(crate) fn clamp_to_f32(value: f64) -> f32 {
  if value >= f64::from(f32::MAX) {
    f32::MAX
  } else if value <= f64::from(f32::MIN) {
    f32::MIN
  } else {
    value as f32
  }
}

/// Blink's `CSSValueClampingUtils::ClampAngle`: NaN as 0, and an angle past the largest multiple
/// of 360 degrees a double holds exactly as that multiple.
pub(crate) fn clamp_angle(degrees: f64) -> f64 {
  const APPROX_DOUBLE_INFINITY_ANGLE: f64 = 2_867_080_569_122_160.0;

  if degrees.is_nan() {
    0.0
  } else {
    degrees.clamp(-APPROX_DOUBLE_INFINITY_ANGLE, APPROX_DOUBLE_INFINITY_ANGLE)
  }
}

/// Blink's `CSSValueClampingUtils::ClampLength` of a float: NaN as 0, and an infinity as the
/// largest float.
pub(crate) fn clamp_length(value: f32) -> f32 {
  if value.is_nan() {
    0.0
  } else {
    value.clamp(f32::MIN, f32::MAX)
  }
}

/// gfx's [`SinCosDegrees`](https://source.chromium.org/chromium/chromium/src/+/main:ui/gfx/geometry/sin_cos_degrees.h):
/// the sine and cosine of `degrees`, exact at multiples of 45deg, range-reduced to the first octant.
pub(crate) fn sin_cos_degrees(mut degrees: f64) -> (f64, f64) {
  if !(degrees > -90_000_000.0 && degrees < 90_000_000.0) {
    return (degrees % 360.0).to_radians().sin_cos();
  }

  let octants = degrees / 45.0;
  let mut octant = octants as i32;

  if f64::from(octant) == octants {
    const HALF_SQRT_2: f64 = SQRT_2 / 2.0;
    const OCTANTS: [(f64, f64); 8] = [
      (0.0, 1.0),
      (HALF_SQRT_2, HALF_SQRT_2),
      (1.0, 0.0),
      (HALF_SQRT_2, -HALF_SQRT_2),
      (0.0, -1.0),
      (-HALF_SQRT_2, -HALF_SQRT_2),
      (-1.0, 0.0),
      (-HALF_SQRT_2, HALF_SQRT_2),
    ];
    return OCTANTS[(octant & 7) as usize];
  }

  if degrees < 0.0 {
    octant -= 1;
  }
  degrees -= f64::from(octant) * 45.0;
  if octant & 1 != 0 {
    degrees = 45.0 - degrees;
  }

  let (mut sin, mut cos) = degrees.to_radians().sin_cos();

  if (octant + 1) & 2 != 0 {
    swap(&mut sin, &mut cos);
  }
  if octant & 4 != 0 {
    sin = -sin;
  }
  if (octant + 2) & 4 != 0 {
    cos = -cos;
  }
  (sin, cos)
}
