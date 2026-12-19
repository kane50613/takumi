//! Decimal numbers in text, read into floats as `str::parse` reads them, without the 10 KiB of
//! powers of five its Eisel-Lemire step links into binaries.
//!
//! Ported from Rust's `core::num::dec2flt`, which tries Clinger's fast path, then Eisel-Lemire, then
//! the slow path of "Processing Long Numbers Quickly" <https://arxiv.org/pdf/2101.11408.pdf#section.11>.
//! This keeps the fast path and the slow path, which rounds every input correctly on its own.

use std::ops::{Div, Mul, Neg};

/// A float type decimal text reads into.
pub(crate) trait ParseDecimal: Sized {
  /// The float nearest the decimal `text` spells, wherever `str::parse` reads one, and the same one.
  fn parse_decimal(text: &str) -> Option<Self>;
}

impl<F: Float> ParseDecimal for F {
  fn parse_decimal(text: &str) -> Option<Self> {
    let mut bytes = text.as_bytes();
    let negative = bytes.first() == Some(&b'-');

    if matches!(bytes.first(), Some(b'-' | b'+')) {
      bytes = &bytes[1..];
    }

    let value = match Number::parse(bytes) {
      Some(number) => number
        .fast_path()
        .unwrap_or_else(|| F::from_parts(long_mantissa::<F>(bytes))),
      None => infinity_or_nan(bytes)?,
    };

    Some(if negative { -value } else { value })
  }
}

/// What reading a float needs of its type.
trait Float: Copy + Mul<Output = Self> + Div<Output = Self> + Neg<Output = Self> {
  /// The explicit significand bits.
  const SIG_BITS: u32;
  /// The exponent of the least normal value.
  const EXP_MIN: i32;
  /// The biased exponent of infinity.
  const INFINITE_POWER: i32;
  /// The largest power of ten an exact float holds, `⌊(SIG_BITS + 1) / log2(5)⌋`.
  const MAX_EXPONENT_FAST_PATH: i64;
  /// The largest power of ten the fast path takes once it moves powers into the significand.
  const MAX_EXPONENT_DISGUISED_FAST_PATH: i64;
  const INFINITY: Self;
  const NAN: Self;

  /// `10^exponent`, exactly, for an exponent up to [`Self::MAX_EXPONENT_FAST_PATH`].
  fn pow10(exponent: i64) -> Self;
  /// `value`, exactly, for a value up to `2^(SIG_BITS + 1)`.
  fn from_u64(value: u64) -> Self;
  /// The float with significand bits `significand` and biased exponent `power`.
  fn from_parts(parts: (u64, i32)) -> Self;
}

impl Float for f32 {
  const SIG_BITS: u32 = 23;
  const EXP_MIN: i32 = -126;
  const INFINITE_POWER: i32 = 0xff;
  const MAX_EXPONENT_FAST_PATH: i64 = 10;
  const MAX_EXPONENT_DISGUISED_FAST_PATH: i64 = 17;
  const INFINITY: Self = f32::INFINITY;
  const NAN: Self = f32::NAN;

  fn pow10(exponent: i64) -> Self {
    const POWERS: [f32; 11] = [1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10];

    POWERS[exponent as usize]
  }

  fn from_u64(value: u64) -> Self {
    value as f32
  }

  fn from_parts((significand, power): (u64, i32)) -> Self {
    f32::from_bits((significand | (power as u64) << Self::SIG_BITS) as u32)
  }
}

impl Float for f64 {
  const SIG_BITS: u32 = 52;
  const EXP_MIN: i32 = -1022;
  const INFINITE_POWER: i32 = 0x7ff;
  const MAX_EXPONENT_FAST_PATH: i64 = 22;
  const MAX_EXPONENT_DISGUISED_FAST_PATH: i64 = 37;
  const INFINITY: Self = f64::INFINITY;
  const NAN: Self = f64::NAN;

  fn pow10(exponent: i64) -> Self {
    const POWERS: [f64; 23] = [
      1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16,
      1e17, 1e18, 1e19, 1e20, 1e21, 1e22,
    ];

    POWERS[exponent as usize]
  }

  fn from_u64(value: u64) -> Self {
    value as f64
  }

  fn from_parts((significand, power): (u64, i32)) -> Self {
    f64::from_bits(significand | (power as u64) << Self::SIG_BITS)
  }
}

/// An unsigned decimal's digits as an integer, exact up to 19 of them, and its power of ten.
struct Number {
  mantissa: u64,
  digits: usize,
  exponent: i64,
}

impl Number {
  /// `bytes` as digits, an optional fraction, and an optional exponent, with a digit before or
  /// after the point.
  fn parse(bytes: &[u8]) -> Option<Self> {
    let mut mantissa = 0_u64;
    let mut append =
      |digit: u8| mantissa = mantissa.wrapping_mul(10).wrapping_add(u64::from(digit));
    let (mut rest, mut digits) = read_digits(bytes, &mut append);
    let mut exponent = 0;

    if let Some((b'.', fraction)) = rest.split_first() {
      let after_point;

      (rest, after_point) = read_digits(fraction, &mut append);
      digits += after_point;
      exponent = -(after_point as i64);
    }

    if digits == 0 {
      return None;
    }

    if let Some((b'e' | b'E', written)) = rest.split_first() {
      let (power, read);

      (rest, power, read) = read_exponent(written);

      if read == 0 {
        return None;
      }

      exponent += power;
    }

    rest.is_empty().then_some(Self {
      mantissa,
      digits,
      exponent,
    })
  }

  /// The float, when the mantissa and the power of ten are both exact floats, so one rounding
  /// gives it.
  fn fast_path<F: Float>(&self) -> Option<F> {
    let max_mantissa = 1 << (F::SIG_BITS + 1);

    if self.digits > 19
      || self.mantissa > max_mantissa
      || !(-F::MAX_EXPONENT_FAST_PATH..=F::MAX_EXPONENT_DISGUISED_FAST_PATH)
        .contains(&self.exponent)
    {
      return None;
    }

    if self.exponent > F::MAX_EXPONENT_FAST_PATH {
      let shift = (self.exponent - F::MAX_EXPONENT_FAST_PATH) as u32;
      let mantissa = self.mantissa.checked_mul(10_u64.pow(shift))?;

      return (mantissa <= max_mantissa)
        .then(|| F::from_u64(mantissa) * F::pow10(F::MAX_EXPONENT_FAST_PATH));
    }

    let value = F::from_u64(self.mantissa);

    Some(if self.exponent < 0 {
      value / F::pow10(-self.exponent)
    } else {
      value * F::pow10(self.exponent)
    })
  }
}

/// The rest of `bytes` after its leading ASCII digits, which go to `digit` in order, and how many
/// there were.
fn read_digits(bytes: &[u8], mut digit: impl FnMut(u8)) -> (&[u8], usize) {
  let count = bytes
    .iter()
    .take_while(|byte| byte.is_ascii_digit())
    .count();

  for byte in &bytes[..count] {
    digit(byte - b'0');
  }

  (&bytes[count..], count)
}

/// The rest of `bytes` after an exponent's optional sign and digits, its value, which saturates
/// past 65535, and how many digits it had.
fn read_exponent(bytes: &[u8]) -> (&[u8], i64, usize) {
  let (negative, bytes) = match bytes.split_first() {
    Some((&sign @ (b'-' | b'+'), rest)) => (sign == b'-', rest),
    _ => (false, bytes),
  };
  let mut power = 0_i64;
  let (rest, read) = read_digits(bytes, |digit| {
    if power < 0x10000 {
      power = 10 * power + i64::from(digit);
    }
  });

  (rest, if negative { -power } else { power }, read)
}

/// `inf`, `infinity`, or `nan` in any case.
fn infinity_or_nan<F: Float>(bytes: &[u8]) -> Option<F> {
  if bytes.eq_ignore_ascii_case(b"inf") || bytes.eq_ignore_ascii_case(b"infinity") {
    Some(F::INFINITY)
  } else if bytes.eq_ignore_ascii_case(b"nan") {
    Some(F::NAN)
  } else {
    None
  }
}

/// The significand bits and biased exponent of the float nearest the unsigned decimal `bytes`,
/// which [`Number::parse`] accepts, shifting its digits by powers of two until the binary exponent
/// is known.
fn long_mantissa<F: Float>(bytes: &[u8]) -> (u64, i32) {
  const MAX_SHIFT: usize = 60;
  const POWERS: [u8; 19] = [
    0, 3, 6, 9, 13, 16, 19, 23, 26, 29, 33, 36, 39, 43, 46, 49, 53, 56, 59,
  ];

  let shift_for = |n: usize| POWERS.get(n).map_or(MAX_SHIFT, |&shift| usize::from(shift));
  let zero = (0, 0);
  let infinity = (0, F::INFINITE_POWER);
  let mut decimal = Digits::parse(bytes);

  if decimal.count == 0 || decimal.point < -324 {
    return zero;
  }

  if decimal.point >= 310 {
    return infinity;
  }

  let mut exponent = 0_i32;

  while decimal.point > 0 {
    let shift = shift_for(decimal.point as usize);

    decimal.right_shift(shift);

    if decimal.point < -Digits::POINT_RANGE {
      return zero;
    }

    exponent += shift as i32;
  }

  while decimal.point <= 0 {
    let shift = if decimal.point == 0 {
      match decimal.digits[0] {
        5.. => break,
        0 | 1 => 2,
        _ => 1,
      }
    } else {
      shift_for((-decimal.point) as usize)
    };

    decimal.left_shift(shift);

    if decimal.point > Digits::POINT_RANGE {
      return infinity;
    }

    exponent -= shift as i32;
  }

  exponent -= 1;

  while F::EXP_MIN > exponent {
    let shift = ((F::EXP_MIN - exponent) as usize).min(MAX_SHIFT);

    decimal.right_shift(shift);
    exponent += shift as i32;
  }

  if exponent - F::EXP_MIN + 1 >= F::INFINITE_POWER {
    return infinity;
  }

  decimal.left_shift(F::SIG_BITS as usize + 1);

  let mut significand = decimal.round();

  if significand >= 1 << (F::SIG_BITS + 1) {
    decimal.right_shift(1);
    exponent += 1;
    significand = decimal.round();

    if exponent - F::EXP_MIN + 1 >= F::INFINITE_POWER {
      return infinity;
    }
  }

  let mut power = exponent - F::EXP_MIN + 1;

  if significand < 1 << F::SIG_BITS {
    power -= 1;
  }

  (significand & ((1 << F::SIG_BITS) - 1), power)
}

/// A decimal as up to 768 digits and the position of its point, which shifts by powers of two
/// without rounding until [`Digits::round`].
struct Digits {
  count: usize,
  point: i32,
  truncated: bool,
  digits: [u8; Self::MAX_DIGITS],
}

impl Digits {
  const MAX_DIGITS: usize = 768;
  const MAX_DIGITS_WITHOUT_OVERFLOW: usize = 19;
  const POINT_RANGE: i32 = 2047;

  fn parse(mut bytes: &[u8]) -> Self {
    let mut decimal = Self {
      count: 0,
      point: 0,
      truncated: false,
      digits: [0; Self::MAX_DIGITS],
    };
    let start = bytes;

    while let Some((b'0', rest)) = bytes.split_first() {
      bytes = rest;
    }

    (bytes, _) = read_digits(bytes, |digit| decimal.push(digit));

    if let Some((b'.', fraction)) = bytes.split_first() {
      bytes = fraction;

      if decimal.count == 0 {
        while let Some((b'0', rest)) = bytes.split_first() {
          bytes = rest;
        }
      }

      (bytes, _) = read_digits(bytes, |digit| decimal.push(digit));
      decimal.point = bytes.len() as i32 - fraction.len() as i32;
    }

    if decimal.count != 0 {
      let trailing_zeros = start[..start.len() - bytes.len()]
        .iter()
        .rev()
        .filter(|&&byte| byte != b'.')
        .take_while(|&&byte| byte == b'0')
        .count();

      decimal.point += trailing_zeros as i32;
      decimal.count -= trailing_zeros;
      decimal.point += decimal.count as i32;

      if decimal.count > Self::MAX_DIGITS {
        decimal.truncated = true;
        decimal.count = Self::MAX_DIGITS;
      }
    }

    if let Some((b'e' | b'E', power)) = bytes.split_first() {
      decimal.point += read_exponent(power).1 as i32;
    }

    decimal
  }

  fn push(&mut self, digit: u8) {
    if self.count < Self::MAX_DIGITS {
      self.digits[self.count] = digit;
    }

    self.count += 1;
  }

  fn trim(&mut self) {
    while self.count != 0 && self.digits[self.count - 1] == 0 {
      self.count -= 1;
    }
  }

  /// The integer part, rounded half to even.
  fn round(&self) -> u64 {
    if self.count == 0 || self.point < 0 {
      return 0;
    }

    if self.point >= Self::MAX_DIGITS_WITHOUT_OVERFLOW as i32 {
      return u64::MAX;
    }

    let point = self.point as usize;
    let integer = (0..point).fold(0_u64, |integer, index| {
      integer * 10 + u64::from(self.digits[..self.count].get(index).copied().unwrap_or(0))
    });
    let round_up = point < self.count
      && if self.digits[point] == 5 && point + 1 == self.count {
        self.truncated || (point != 0 && !self.digits[point - 1].is_multiple_of(2))
      } else {
        self.digits[point] >= 5
      };

    integer + u64::from(round_up)
  }

  /// Multiplies by `2^shift`.
  fn left_shift(&mut self, shift: usize) {
    if self.count == 0 {
      return;
    }

    let new_digits = self.left_shift_digits(shift);
    let mut read = self.count;
    let mut write = self.count + new_digits;
    let mut carry = 0_u64;

    while read != 0 {
      read -= 1;
      write -= 1;
      carry += u64::from(self.digits[read]) << shift;
      self.put(write, carry % 10);
      carry /= 10;
    }

    while carry > 0 {
      write -= 1;
      self.put(write, carry % 10);
      carry /= 10;
    }

    self.count = (self.count + new_digits).min(Self::MAX_DIGITS);
    self.point += new_digits as i32;
    self.trim();
  }

  /// Writes `digit` at `index`, or marks a nonzero digit past the end as lost.
  fn put(&mut self, index: usize, digit: u64) {
    if let Some(slot) = self.digits.get_mut(index) {
      *slot = digit as u8;
    } else if digit > 0 {
      self.truncated = true;
    }
  }

  /// Divides by `2^shift`.
  fn right_shift(&mut self, shift: usize) {
    let mut read = 0;
    let mut write = 0;
    let mut value = 0_u64;

    while value >> shift == 0 {
      if read < self.count {
        value = 10 * value + u64::from(self.digits[read]);
        read += 1;
      } else if value == 0 {
        return;
      } else {
        while value >> shift == 0 {
          value *= 10;
          read += 1;
        }

        break;
      }
    }

    self.point -= read as i32 - 1;

    if self.point < -Self::POINT_RANGE {
      self.count = 0;
      self.point = 0;
      self.truncated = false;

      return;
    }

    let mask = (1 << shift) - 1;

    while read < self.count {
      let digit = (value >> shift) as u8;

      value = 10 * (value & mask) + u64::from(self.digits[read]);
      read += 1;
      self.digits[write] = digit;
      write += 1;
    }

    while value > 0 {
      let digit = value >> shift;

      value = 10 * (value & mask);

      if write < Self::MAX_DIGITS {
        self.digits[write] = digit as u8;
        write += 1;
      } else if digit > 0 {
        self.truncated = true;
      }
    }

    self.count = write;
    self.trim();
  }

  /// How many digits multiplying by `2^shift` adds: the digits of `5^shift`, less one when the
  /// decimal's leading digits fall below them.
  fn left_shift_digits(&self, shift: usize) -> usize {
    #[rustfmt::skip]
    const TABLE: [u16; 65] = [
      0x0000, 0x0800, 0x0801, 0x0803, 0x1006, 0x1009, 0x100D, 0x1812, 0x1817, 0x181D, 0x2024,
      0x202B, 0x2033, 0x203C, 0x2846, 0x2850, 0x285B, 0x3067, 0x3073, 0x3080, 0x388E, 0x389C,
      0x38AB, 0x38BB, 0x40CC, 0x40DD, 0x40EF, 0x4902, 0x4915, 0x4929, 0x513E, 0x5153, 0x5169,
      0x5180, 0x5998, 0x59B0, 0x59C9, 0x61E3, 0x61FD, 0x6218, 0x6A34, 0x6A50, 0x6A6D, 0x6A8B,
      0x72AA, 0x72C9, 0x72E9, 0x7B0A, 0x7B2B, 0x7B4D, 0x8370, 0x8393, 0x83B7, 0x83DC, 0x8C02,
      0x8C28, 0x8C4F, 0x9477, 0x949F, 0x94C8, 0x9CF2, 0x051C, 0x051C, 0x051C, 0x051C,
    ];
    #[rustfmt::skip]
    const POW5: [u8; 0x051C] = [
      5, 2, 5, 1, 2, 5, 6, 2, 5, 3, 1, 2, 5, 1, 5, 6, 2, 5, 7, 8, 1, 2, 5, 3, 9, 0, 6, 2, 5, 1, 9,
      5, 3, 1, 2, 5, 9, 7, 6, 5, 6, 2, 5, 4, 8, 8, 2, 8, 1, 2, 5, 2, 4, 4, 1, 4, 0, 6, 2, 5, 1, 2,
      2, 0, 7, 0, 3, 1, 2, 5, 6, 1, 0, 3, 5, 1, 5, 6, 2, 5, 3, 0, 5, 1, 7, 5, 7, 8, 1, 2, 5, 1, 5,
      2, 5, 8, 7, 8, 9, 0, 6, 2, 5, 7, 6, 2, 9, 3, 9, 4, 5, 3, 1, 2, 5, 3, 8, 1, 4, 6, 9, 7, 2, 6,
      5, 6, 2, 5, 1, 9, 0, 7, 3, 4, 8, 6, 3, 2, 8, 1, 2, 5, 9, 5, 3, 6, 7, 4, 3, 1, 6, 4, 0, 6, 2,
      5, 4, 7, 6, 8, 3, 7, 1, 5, 8, 2, 0, 3, 1, 2, 5, 2, 3, 8, 4, 1, 8, 5, 7, 9, 1, 0, 1, 5, 6, 2,
      5, 1, 1, 9, 2, 0, 9, 2, 8, 9, 5, 5, 0, 7, 8, 1, 2, 5, 5, 9, 6, 0, 4, 6, 4, 4, 7, 7, 5, 3, 9,
      0, 6, 2, 5, 2, 9, 8, 0, 2, 3, 2, 2, 3, 8, 7, 6, 9, 5, 3, 1, 2, 5, 1, 4, 9, 0, 1, 1, 6, 1, 1,
      9, 3, 8, 4, 7, 6, 5, 6, 2, 5, 7, 4, 5, 0, 5, 8, 0, 5, 9, 6, 9, 2, 3, 8, 2, 8, 1, 2, 5, 3, 7,
      2, 5, 2, 9, 0, 2, 9, 8, 4, 6, 1, 9, 1, 4, 0, 6, 2, 5, 1, 8, 6, 2, 6, 4, 5, 1, 4, 9, 2, 3, 0,
      9, 5, 7, 0, 3, 1, 2, 5, 9, 3, 1, 3, 2, 2, 5, 7, 4, 6, 1, 5, 4, 7, 8, 5, 1, 5, 6, 2, 5, 4, 6,
      5, 6, 6, 1, 2, 8, 7, 3, 0, 7, 7, 3, 9, 2, 5, 7, 8, 1, 2, 5, 2, 3, 2, 8, 3, 0, 6, 4, 3, 6, 5,
      3, 8, 6, 9, 6, 2, 8, 9, 0, 6, 2, 5, 1, 1, 6, 4, 1, 5, 3, 2, 1, 8, 2, 6, 9, 3, 4, 8, 1, 4, 4,
      5, 3, 1, 2, 5, 5, 8, 2, 0, 7, 6, 6, 0, 9, 1, 3, 4, 6, 7, 4, 0, 7, 2, 2, 6, 5, 6, 2, 5, 2, 9,
      1, 0, 3, 8, 3, 0, 4, 5, 6, 7, 3, 3, 7, 0, 3, 6, 1, 3, 2, 8, 1, 2, 5, 1, 4, 5, 5, 1, 9, 1, 5,
      2, 2, 8, 3, 6, 6, 8, 5, 1, 8, 0, 6, 6, 4, 0, 6, 2, 5, 7, 2, 7, 5, 9, 5, 7, 6, 1, 4, 1, 8, 3,
      4, 2, 5, 9, 0, 3, 3, 2, 0, 3, 1, 2, 5, 3, 6, 3, 7, 9, 7, 8, 8, 0, 7, 0, 9, 1, 7, 1, 2, 9, 5,
      1, 6, 6, 0, 1, 5, 6, 2, 5, 1, 8, 1, 8, 9, 8, 9, 4, 0, 3, 5, 4, 5, 8, 5, 6, 4, 7, 5, 8, 3, 0,
      0, 7, 8, 1, 2, 5, 9, 0, 9, 4, 9, 4, 7, 0, 1, 7, 7, 2, 9, 2, 8, 2, 3, 7, 9, 1, 5, 0, 3, 9, 0,
      6, 2, 5, 4, 5, 4, 7, 4, 7, 3, 5, 0, 8, 8, 6, 4, 6, 4, 1, 1, 8, 9, 5, 7, 5, 1, 9, 5, 3, 1, 2,
      5, 2, 2, 7, 3, 7, 3, 6, 7, 5, 4, 4, 3, 2, 3, 2, 0, 5, 9, 4, 7, 8, 7, 5, 9, 7, 6, 5, 6, 2, 5,
      1, 1, 3, 6, 8, 6, 8, 3, 7, 7, 2, 1, 6, 1, 6, 0, 2, 9, 7, 3, 9, 3, 7, 9, 8, 8, 2, 8, 1, 2, 5,
      5, 6, 8, 4, 3, 4, 1, 8, 8, 6, 0, 8, 0, 8, 0, 1, 4, 8, 6, 9, 6, 8, 9, 9, 4, 1, 4, 0, 6, 2, 5,
      2, 8, 4, 2, 1, 7, 0, 9, 4, 3, 0, 4, 0, 4, 0, 0, 7, 4, 3, 4, 8, 4, 4, 9, 7, 0, 7, 0, 3, 1, 2,
      5, 1, 4, 2, 1, 0, 8, 5, 4, 7, 1, 5, 2, 0, 2, 0, 0, 3, 7, 1, 7, 4, 2, 2, 4, 8, 5, 3, 5, 1, 5,
      6, 2, 5, 7, 1, 0, 5, 4, 2, 7, 3, 5, 7, 6, 0, 1, 0, 0, 1, 8, 5, 8, 7, 1, 1, 2, 4, 2, 6, 7, 5,
      7, 8, 1, 2, 5, 3, 5, 5, 2, 7, 1, 3, 6, 7, 8, 8, 0, 0, 5, 0, 0, 9, 2, 9, 3, 5, 5, 6, 2, 1, 3,
      3, 7, 8, 9, 0, 6, 2, 5, 1, 7, 7, 6, 3, 5, 6, 8, 3, 9, 4, 0, 0, 2, 5, 0, 4, 6, 4, 6, 7, 7, 8,
      1, 0, 6, 6, 8, 9, 4, 5, 3, 1, 2, 5, 8, 8, 8, 1, 7, 8, 4, 1, 9, 7, 0, 0, 1, 2, 5, 2, 3, 2, 3,
      3, 8, 9, 0, 5, 3, 3, 4, 4, 7, 2, 6, 5, 6, 2, 5, 4, 4, 4, 0, 8, 9, 2, 0, 9, 8, 5, 0, 0, 6, 2,
      6, 1, 6, 1, 6, 9, 4, 5, 2, 6, 6, 7, 2, 3, 6, 3, 2, 8, 1, 2, 5, 2, 2, 2, 0, 4, 4, 6, 0, 4, 9,
      2, 5, 0, 3, 1, 3, 0, 8, 0, 8, 4, 7, 2, 6, 3, 3, 3, 6, 1, 8, 1, 6, 4, 0, 6, 2, 5, 1, 1, 1, 0,
      2, 2, 3, 0, 2, 4, 6, 2, 5, 1, 5, 6, 5, 4, 0, 4, 2, 3, 6, 3, 1, 6, 6, 8, 0, 9, 0, 8, 2, 0, 3,
      1, 2, 5, 5, 5, 5, 1, 1, 1, 5, 1, 2, 3, 1, 2, 5, 7, 8, 2, 7, 0, 2, 1, 1, 8, 1, 5, 8, 3, 4, 0,
      4, 5, 4, 1, 0, 1, 5, 6, 2, 5, 2, 7, 7, 5, 5, 5, 7, 5, 6, 1, 5, 6, 2, 8, 9, 1, 3, 5, 1, 0, 5,
      9, 0, 7, 9, 1, 7, 0, 2, 2, 7, 0, 5, 0, 7, 8, 1, 2, 5, 1, 3, 8, 7, 7, 7, 8, 7, 8, 0, 7, 8, 1,
      4, 4, 5, 6, 7, 5, 5, 2, 9, 5, 3, 9, 5, 8, 5, 1, 1, 3, 5, 2, 5, 3, 9, 0, 6, 2, 5, 6, 9, 3, 8,
      8, 9, 3, 9, 0, 3, 9, 0, 7, 2, 2, 8, 3, 7, 7, 6, 4, 7, 6, 9, 7, 9, 2, 5, 5, 6, 7, 6, 2, 6, 9,
      5, 3, 1, 2, 5, 3, 4, 6, 9, 4, 4, 6, 9, 5, 1, 9, 5, 3, 6, 1, 4, 1, 8, 8, 8, 2, 3, 8, 4, 8, 9,
      6, 2, 7, 8, 3, 8, 1, 3, 4, 7, 6, 5, 6, 2, 5, 1, 7, 3, 4, 7, 2, 3, 4, 7, 5, 9, 7, 6, 8, 0, 7,
      0, 9, 4, 4, 1, 1, 9, 2, 4, 4, 8, 1, 3, 9, 1, 9, 0, 6, 7, 3, 8, 2, 8, 1, 2, 5, 8, 6, 7, 3, 6,
      1, 7, 3, 7, 9, 8, 8, 4, 0, 3, 5, 4, 7, 2, 0, 5, 9, 6, 2, 2, 4, 0, 6, 9, 5, 9, 5, 3, 3, 6, 9,
      1, 4, 0, 6, 2, 5,
    ];

    let shift = shift & 63;
    let new_digits = usize::from(TABLE[shift] >> 11);
    let pow5 = &POW5[usize::from(TABLE[shift] & 0x7ff)..usize::from(TABLE[shift + 1] & 0x7ff)];

    for (index, &digit) in pow5.iter().enumerate() {
      if index >= self.count || self.digits[index] < digit {
        return new_digits - 1;
      }

      if self.digits[index] > digit {
        return new_digits;
      }
    }

    new_digits
  }
}

#[cfg(test)]
mod tests {
  use super::ParseDecimal;

  /// A float's bits, with every NaN of one sign the same.
  fn key<F: Into<f64>>(value: Option<F>) -> Option<(bool, u64)> {
    value.map(Into::into).map(|value: f64| {
      if value.is_nan() {
        (true, u64::from(value.is_sign_negative()))
      } else {
        (false, value.to_bits())
      }
    })
  }

  /// Checks `text` reads as `str::parse` reads it, into both float types.
  fn check(text: &str) {
    assert_eq!(
      key(f32::parse_decimal(text)),
      key(text.parse::<f32>().ok()),
      "f32 {text:?}"
    );
    assert_eq!(
      key(f64::parse_decimal(text)),
      key(text.parse::<f64>().ok()),
      "f64 {text:?}"
    );
  }

  #[test]
  fn reads_the_grammar_str_parse_reads() {
    for text in [
      "",
      "-",
      "+",
      ".",
      "-.",
      "e5",
      ".e5",
      "1e",
      "1e+",
      "1e-",
      "1.e5",
      ".5",
      "5.",
      "+.5",
      "-5.",
      "1_0",
      " 1",
      "1 ",
      "0x10",
      "1.2.3",
      "1e5e5",
      "inf",
      "-INF",
      "+Infinity",
      "infinit",
      "nan",
      "-NaN",
      "NAN",
      "nan(1)",
      "0",
      "-0",
      "+0",
      "0.0",
      "-0.0",
      "00001",
      "1e0",
      "1E+2",
      "1e-2",
      "1e99999999999",
      "1e-99999999999",
      "0e99999",
      "1.",
      "١",
      "--1",
      "+-1",
    ] {
      check(text);
    }
  }

  #[test]
  fn rounds_halfway_and_extreme_values_as_str_parse_does() {
    let long = format!("17976931348623157{}", "0".repeat(292));

    for text in [
      "16777216",
      "16777217",
      "16777218",
      "16777217.000000000000001",
      "9007199254740993",
      "9007199254740993.0000000000000000001",
      "2.4703282292062327e-324",
      "2.4703282292062328e-324",
      "4.9406564584124654e-324",
      "2.2250738585072011e-308",
      "1.7976931348623157e308",
      "1.7976931348623158e308",
      "1.7976931348623159e308",
      "3.4028235e38",
      "3.4028236e38",
      "1.17549435e-38",
      "1.4e-45",
      "7e-46",
      "0.1",
      "0.2",
      "0.3",
      "123456789012345678901234567890",
      "0.000000000000000000000000000000000000000000001",
      "1e22",
      "1e23",
      "1e37",
      "1e38",
      "123e15",
      "9e17",
      "1e17",
      "33.333333",
      "66.666667",
      "0.6666666666666666",
      &long,
    ] {
      check(text);
      check(&format!("-{text}"));
    }
  }

  #[test]
  fn reads_random_decimals_as_str_parse_does() {
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = |bound: u64| {
      state ^= state << 13;
      state ^= state >> 7;
      state ^= state << 17;
      state % bound
    };

    for _ in 0..300_000 {
      let mut text = String::new();
      let digits = 1 + next(40) as usize;
      let point = next(digits as u64 + 2) as usize;

      for index in 0..digits {
        if index == point {
          text.push('.');
        }

        text.push(char::from(b'0' + next(10) as u8));
      }

      if next(3) == 0 {
        text.push('e');
        text.push_str(&(next(800) as i64 - 400).to_string());
      }

      check(&text);
    }
  }
}
