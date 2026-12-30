//! Numbers written the two ways Blink writes them into CSS text: a numeric literal value through
//! `CSSNumericLiteralValue::Serialize`, and a colour parameter or easing point through
//! `StringBuilder::AppendNumber`. And the way CSS, HTML and SVG read them.

use std::fmt::{self, Display, Write};

/// The significant digits Blink writes a number with by default.
pub(crate) const DEFAULT_PRECISION: usize = 6;

/// The most significant digits the exact decimal expansion of an `f64` has.
const MAX_EXACT_DIGITS: usize = 767;

/// The number `text` starts with, `[+-]?[0-9]*(\.[0-9]*)?([eE][+-]?[0-9]+)?` with a digit before the
/// exponent, and its length.
///
/// Correctly rounded for up to 15 digits and a power of ten from -22 to 22. Past them the last places
/// of the `f64` can be off, and a power of ten below -308 gives zero. `str::parse` rounds every
/// number correctly, for 10 KB of powers in the WASM download.
pub(crate) fn read(text: &[u8]) -> Option<(f64, usize)> {
  /// Leaves room for one more digit in a `u64`.
  const MAX_MANTISSA: u64 = u64::MAX / 10 - 1;

  let digit = |at: usize| {
    text
      .get(at)
      .map(|byte| byte.wrapping_sub(b'0'))
      .filter(|&digit| digit < 10)
  };
  let sign = |at: usize| usize::from(matches!(text.get(at), Some(b'+' | b'-')));
  let mut end = sign(0);
  let (mut mantissa, mut power) = (0_u64, 0_i32);
  let (mut in_fraction, mut has_digits) = (false, false);

  loop {
    if let Some(digit) = digit(end) {
      has_digits = true;
      if mantissa <= MAX_MANTISSA {
        mantissa = mantissa * 10 + u64::from(digit);
        power -= i32::from(in_fraction);
      } else {
        power += i32::from(!in_fraction);
      }
    } else if !in_fraction && text.get(end) == Some(&b'.') {
      in_fraction = true;
    } else {
      break;
    }
    end += 1;
  }

  if !has_digits {
    return None;
  }

  if matches!(text.get(end), Some(b'e' | b'E')) {
    let mut at = end + 1 + sign(end + 1);
    let negative = text.get(end + 1) == Some(&b'-');
    let mut exponent = 0_i32;

    while let Some(digit) = digit(at) {
      exponent = exponent.saturating_mul(10).saturating_add(i32::from(digit));
      at += 1;
      end = at;
    }

    power = power.saturating_add(if negative { -exponent } else { exponent });
  }

  let magnitude = match mantissa {
    // Not `0 * infinity`.
    0 => 0.0,
    _ if power < 0 => mantissa as f64 / 10_f64.powi(power.saturating_neg()),
    _ => mantissa as f64 * 10_f64.powi(power),
  };

  Some((
    if text.first() == Some(&b'-') {
      -magnitude
    } else {
      magnitude
    },
    end,
  ))
}

/// The number that all of `text` spells: decimal digits with an optional sign, point and exponent.
pub fn parse(text: &str) -> Option<f64> {
  read(text.as_bytes()).and_then(|(number, end)| (end == text.len()).then_some(number))
}

/// Blink's `CSSNumericLiteralValue::Serialize` of a number with `unit`: an integer of up to six
/// digits as itself, any other finite value as `printf("%.6g")`, and a non-finite value as its
/// keyword times one `unit`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct NumericLiteral<'a> {
  value: f64,
  unit: &'a str,
}

impl<'a> NumericLiteral<'a> {
  pub(crate) const fn new(value: f64, unit: &'a str) -> Self {
    Self { value, unit }
  }
}

impl Display for NumericLiteral<'_> {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    const MAX_INTEGER: f64 = 999_999.0;

    let Self { value, unit } = *self;

    if value.is_nan() || value.is_infinite() {
      // Blink's `FormatInfinityOrNaN`.
      let keyword = if value.is_nan() {
        "NaN"
      } else if value < 0.0 {
        "-infinity"
      } else {
        "infinity"
      };

      f.write_str(keyword)?;

      if !unit.is_empty() {
        f.write_str(" * 1")?;
      }
    } else if value.abs() <= MAX_INTEGER && value.trunc() == value {
      write!(f, "{}", value as i32)?;
    } else {
      // Blink's `FormatNumber`, which rounds half to even.
      let (digits, exponent) = significant_digits(value, DEFAULT_PRECISION, Ties::Even);

      if value < 0.0 {
        f.write_char('-')?;
      }

      if (-4..DEFAULT_PRECISION as i32).contains(&exponent) {
        write_decimal(f, &digits, exponent)?;
      } else {
        write_decimal(f, &digits, 0)?;
        write!(
          f,
          "e{}{:02}",
          if exponent < 0 { '-' } else { '+' },
          exponent.abs()
        )?;
      }
    }

    f.write_str(unit)
  }
}

/// Blink's `DoubleToStringConverter::ToStringWithFixedPrecision`, which `AppendNumber` writes
/// with: double-conversion's `ToPrecision` of the ECMAScript converter, rounding half up, then
/// trailing zeros stripped unless the number has an exponent.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FixedPrecision {
  value: f64,
  precision: usize,
}

impl FixedPrecision {
  pub(crate) const fn new(value: f64, precision: usize) -> Self {
    Self { value, precision }
  }
}

impl Display for FixedPrecision {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    /// The ECMAScript converter's `max_leading_padding_zeroes_in_precision_mode`.
    const MAX_LEADING_PADDING_ZEROES: i32 = 6;

    let Self { value, precision } = *self;

    if value.is_nan() {
      return f.write_str("NaN");
    }

    if value.is_infinite() {
      return f.write_str(if value < 0.0 { "-Infinity" } else { "Infinity" });
    }

    let (digits, exponent) = significant_digits(value, precision, Ties::Up);

    // The converter's `UNIQUE_ZERO` drops the sign of zero.
    if value < 0.0 {
      f.write_char('-')?;
    }

    let as_exponential = -exponent > MAX_LEADING_PADDING_ZEROES || exponent >= precision as i32;

    if !as_exponential {
      return write_decimal(f, &digits, exponent);
    }

    let (first, rest) = digits.split_at(1);

    f.write_str(first)?;

    if !rest.is_empty() {
      write!(f, ".{rest}")?;
    }

    write!(
      f,
      "e{}{}",
      if exponent < 0 { '-' } else { '+' },
      exponent.abs()
    )
  }
}

/// How a digit string rounds a value exactly half way between two of its last digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ties {
  /// To the even digit, as `printf` rounds.
  Even,
  /// Away from zero, as double-conversion's `BignumDtoa` rounds.
  Up,
}

/// The first `precision` significant digits of `value`, padded with zeros, and the power of ten
/// of the first, rounded with `ties`.
fn significant_digits(value: f64, precision: usize, ties: Ties) -> (String, i32) {
  let magnitude = value.abs();
  let (mut digits, mut exponent) = split_exponential(&format!("{magnitude:.*e}", precision - 1));

  if ties == Ties::Up {
    let (longer, _) = split_exponential(&format!("{magnitude:.precision$e}"));

    // Only a tie, whose exact digits end in a single 5 one place past `precision`, rounds
    // differently, and then the digits one place longer end in 5 too.
    if longer.ends_with('5') {
      let (exact, exact_exponent) =
        split_exponential(&format!("{magnitude:.*e}", MAX_EXACT_DIGITS - 1));
      let (kept, dropped) = exact.split_at(precision);

      if dropped.trim_end_matches('0') == "5" {
        (digits, exponent) = round_up(kept, exact_exponent);
      }
    }
  }

  (digits, exponent)
}

/// The mantissa digits and exponent of Rust's `{:e}` output.
fn split_exponential(exponential: &str) -> (String, i32) {
  let (mantissa, exponent) = exponential.split_once('e').unwrap_or((exponential, "0"));

  (
    mantissa.replace('.', ""),
    exponent.parse().unwrap_or_default(),
  )
}

/// `digits` with one added to the last, carrying into a new leading digit and a higher exponent.
fn round_up(digits: &str, exponent: i32) -> (String, i32) {
  let mut bytes = digits.as_bytes().to_vec();

  for byte in bytes.iter_mut().rev() {
    if *byte == b'9' {
      *byte = b'0';
    } else {
      *byte += 1;

      return (String::from_utf8_lossy(&bytes).into_owned(), exponent);
    }
  }

  bytes.insert(0, b'1');
  bytes.pop();

  (String::from_utf8_lossy(&bytes).into_owned(), exponent + 1)
}

/// `digits` as a decimal whose first digit is in the `exponent` power of ten, without trailing
/// zeros after the point.
fn write_decimal(f: &mut fmt::Formatter<'_>, digits: &str, exponent: i32) -> fmt::Result {
  let point = exponent + 1;

  if point <= 0 {
    let fraction = digits.trim_end_matches('0');

    if fraction.is_empty() {
      return f.write_char('0');
    }

    return write!(
      f,
      "0.{:0>width$}",
      fraction,
      width = fraction.len() + (-point) as usize
    );
  }

  let point = point as usize;

  if point >= digits.len() {
    return write!(f, "{digits:0<point$}");
  }

  let (integer, fraction) = digits.split_at(point);
  let fraction = fraction.trim_end_matches('0');

  if fraction.is_empty() {
    f.write_str(integer)
  } else {
    write!(f, "{integer}.{fraction}")
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn literal(value: f64) -> String {
    NumericLiteral::new(value, "").to_string()
  }

  fn fixed(value: f32) -> String {
    FixedPrecision::new(f64::from(value), DEFAULT_PRECISION).to_string()
  }

  #[test]
  fn reads_the_number_a_text_starts_with() {
    for (text, expected) in [
      ("12px", Some((12.0, 2))),
      ("-.5e1,", Some((-5.0, 5))),
      ("+1.", Some((1.0, 3))),
      ("1.2.3", Some((1.2, 3))),
      ("3em", Some((3.0, 1))),
      ("1e+", Some((1.0, 1))),
      ("0e999", Some((0.0, 5))),
      ("1e999", Some((f64::INFINITY, 5))),
      ("1e-999", Some((0.0, 6))),
      ("1e99999999999", Some((f64::INFINITY, 13))),
      ("", None),
      (".", None),
      ("-e5", None),
      ("inf", None),
    ] {
      assert_eq!(read(text.as_bytes()), expected, "{text}");
    }
  }

  #[test]
  fn reads_as_the_standard_library_does() {
    let mut state = 0x2545_F491_4F6C_DD1D_u64;

    for _ in 0..200_000 {
      state ^= state << 13;
      state ^= state >> 7;
      state ^= state << 17;

      let digits = state % 1_000_000_000_000_000;
      let exponent = state >> 60;
      let short = format!(
        "{}.{:06}e-{exponent}",
        digits / 1_000_000,
        digits % 1_000_000
      );

      assert_eq!(parse(&short), short.parse().ok(), "{short}");

      let long = f64::from_bits(state);

      if long.is_finite() && long.abs() > 1e-290 {
        let read = parse(&long.to_string()).expect("a number");

        assert!(
          ((read - long) / long).abs() < 1e-14,
          "{long} reads as {read}"
        );
      }
    }
  }

  #[test]
  fn a_numeric_literal_serializes_as_blink_does() {
    for (value, expected) in [
      (0.0, "0"),
      (-0.0, "0"),
      (999_999.0, "999999"),
      (1_000_000.0, "1e+06"),
      (1_234_567.0, "1.23457e+06"),
      (1e36, "1e+36"),
      (f64::from(f32::MAX), "3.40282e+38"),
      (1e-7, "1e-07"),
      (0.0001, "0.0001"),
      (0.00001234, "1.234e-05"),
      (0.5, "0.5"),
      (-2.5, "-2.5"),
      (1.0 / 3.0, "0.333333"),
      (123_456.5, "123456"),
      (123_457.5, "123458"),
      (999_999.5, "1e+06"),
    ] {
      assert_eq!(literal(value), expected, "{value}");
    }

    assert_eq!(
      NumericLiteral::new(f64::NEG_INFINITY, "deg").to_string(),
      "-infinity * 1deg"
    );
  }

  #[test]
  fn a_fixed_precision_number_serializes_as_blink_does() {
    // The expected values are Chrome's `getComputedStyle` of colours with these parameters, which
    // it holds as floats.
    for (value, expected) in [
      (0.0, "0"),
      (-0.0, "0"),
      (1_000_000.0, "1.00000e+6"),
      (1_234_567.0, "1.23457e+6"),
      (100_000.0, "100000"),
      (999_999.5, "1.00000e+6"),
      (1e36, "1.00000e+36"),
      (-1e36, "-1.00000e+36"),
      (1.5e10, "1.50000e+10"),
      (1e-7, "1.00000e-7"),
      (0.000_001, "0.000001"),
      (0.000_001_25, "0.00000125"),
      (0.000_012_34, "0.00001234"),
      (0.123_456_5, "0.123457"),
      (0.123_456_25, "0.123456"),
      (2.5, "2.5"),
      (123_456.5, "123457"),
    ] {
      assert_eq!(fixed(value), expected, "{value}");
    }
  }
}
