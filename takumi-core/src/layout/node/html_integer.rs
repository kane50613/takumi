//! HTML's rules for parsing integers: Blink's `ParseHTMLInteger`, `ParseHTMLNonNegativeInteger`
//! and `ParseHTMLClampedNonNegativeInteger`
//! (`third_party/blink/renderer/core/html/parser/html_parser_idioms.cc`).
//! <https://html.spec.whatwg.org/multipage/common-microsyntaxes.html#signed-integers>

/// The integer `value` starts with, none when it starts with none or one past `i32`'s range.
pub(crate) fn parse_integer(value: &str) -> Option<i32> {
  let (negative, digits) = sign_and_digits(value)?;
  let magnitude: i64 = digits.parse().ok()?;

  i32::try_from(if negative { -magnitude } else { magnitude }).ok()
}

/// The non-negative integer `value` starts with, none when it starts with none, a negative one, or
/// one past `u32`'s range.
pub(crate) fn parse_non_negative_integer(value: &str) -> Option<u32> {
  non_negative_digits(value)?.parse().ok()
}

/// [`parse_non_negative_integer`] clamped to `min..=max`, a number past `u32`'s range taking `max`.
pub(crate) fn parse_clamped_non_negative_integer(value: &str, min: u32, max: u32) -> Option<u32> {
  let digits = non_negative_digits(value)?;

  Some(
    digits
      .parse()
      .map_or(max, |number: u32| number.clamp(min, max)),
  )
}

/// The digits of a non-negative integer, whose only negative spelling is zero.
fn non_negative_digits(value: &str) -> Option<&str> {
  let (negative, digits) = sign_and_digits(value)?;

  (!negative || digits.bytes().all(|digit| digit == b'0')).then_some(digits)
}

/// Whether the number `value` starts with is negative, and its digits. Anything after them is
/// ignored.
fn sign_and_digits(value: &str) -> Option<(bool, &str)> {
  let value = value.trim_ascii_start();
  let (negative, unsigned) = match value.strip_prefix('-') {
    Some(rest) => (true, rest),
    None => (false, value.strip_prefix('+').unwrap_or(value)),
  };
  let end = unsigned
    .find(|character: char| !character.is_ascii_digit())
    .unwrap_or(unsigned.len());

  (end > 0).then(|| (negative, &unsigned[..end]))
}

#[cfg(test)]
mod tests {
  use super::{parse_clamped_non_negative_integer, parse_integer, parse_non_negative_integer};

  #[test]
  fn an_integer_parses_as_blink_reads_it() {
    for (value, integer) in [
      (" \t\n\x0C\r3.", Some(3)),
      ("2px", Some(2)),
      ("+12", Some(12)),
      ("-12", Some(-12)),
      ("-2147483648", Some(i32::MIN)),
      ("2147483648", None),
      ("\x0B1", None),
      ("+-1", None),
      ("-", None),
      (".5", None),
      ("", None),
    ] {
      assert_eq!(parse_integer(value), integer, "{value:?}");
    }
  }

  #[test]
  fn a_non_negative_integer_parses_as_blink_reads_it() {
    for (value, integer) in [
      (" +12px", Some(12)),
      ("-0", Some(0)),
      ("-1", None),
      ("4294967295", Some(u32::MAX)),
      ("99999999999", None),
      ("x", None),
    ] {
      assert_eq!(parse_non_negative_integer(value), integer, "{value:?}");
    }
  }

  #[test]
  fn a_clamped_integer_takes_the_bound_it_passes() {
    for (value, integer) in [
      ("0", Some(1)),
      ("3px", Some(3)),
      ("5000", Some(1000)),
      ("99999999999999", Some(1000)),
      ("-2", None),
    ] {
      assert_eq!(
        parse_clamped_non_negative_integer(value, 1, 1000),
        integer,
        "{value:?}"
      );
    }
  }
}
