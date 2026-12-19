//! HTML's rules for parsing dimension values: Blink's `ParseDimensionValue`
//! (`third_party/blink/renderer/core/html/html_dimension.cc`).
//! <https://html.spec.whatwg.org/multipage/common-microsyntaxes.html#rules-for-parsing-dimension-values>

use crate::decimal::ParseDecimal;
use crate::style::Length;

/// Blink's `ParseDimensionValue` as `AddHTMLLengthToStyle` maps it: a number of pixels or a
/// percentage, none for a relative `*` dimension. A number past `f32`'s range clamps to it, as
/// `CSSValueClampingUtils::ClampDouble` clamps a double.
pub(crate) fn parse_dimension_value(value: &str) -> Option<Length> {
  let value = value.trim_start_matches(is_html_space);
  let integer_end = ascii_digits_len(value);

  if integer_end == 0 {
    return None;
  }

  // A point is consumed even without a digit after it, and anything past the number is ignored.
  let number_end = match value[integer_end..].strip_prefix('.') {
    Some(fraction) => integer_end + 1 + ascii_digits_len(fraction),
    None => integer_end,
  };
  let number = f64::parse_decimal(&value[..number_end])?;
  let number = number.min(f64::from(f32::MAX)) as f32;

  match value[number_end..].chars().next() {
    Some('%') => Some(Length::Percentage(number)),
    Some('*') => None,
    _ => Some(Length::Px(number)),
  }
}

/// HTML's ASCII whitespace, which Blink's `IsHTMLSpace` matches.
fn is_html_space(character: char) -> bool {
  matches!(character, ' ' | '\t' | '\n' | '\x0C' | '\r')
}

/// The length of the ASCII digits `text` starts with.
fn ascii_digits_len(text: &str) -> usize {
  text
    .find(|character: char| !character.is_ascii_digit())
    .unwrap_or(text.len())
}

#[cfg(test)]
mod tests {
  use super::parse_dimension_value;
  use crate::style::Length;

  #[test]
  fn a_dimension_parses_as_blink_maps_it_to_style() {
    assert_eq!(parse_dimension_value(" \t50"), Some(Length::Px(50.0)));
    assert_eq!(
      parse_dimension_value("50.%"),
      Some(Length::Percentage(50.0))
    );
    assert_eq!(
      parse_dimension_value("50.5%"),
      Some(Length::Percentage(50.5))
    );
    assert_eq!(parse_dimension_value("24px"), Some(Length::Px(24.0)));
    assert_eq!(parse_dimension_value("3*"), None);
    assert_eq!(parse_dimension_value("\u{A0}50"), None);
    assert_eq!(parse_dimension_value("-5"), None);
    assert_eq!(parse_dimension_value(""), None);
    assert_eq!(
      parse_dimension_value(&"9".repeat(60)),
      Some(Length::Px(f32::MAX))
    );
  }
}
