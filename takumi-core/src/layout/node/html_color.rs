//! HTML's rules for parsing a legacy color value: Blink's `HTMLElement::ParseColorWithLegacyRules`
//! (`third_party/blink/renderer/core/html/html_element.cc`).
//! <https://html.spec.whatwg.org/multipage/common-microsyntaxes.html#rules-for-parsing-a-legacy-colour-value>

use std::iter::repeat_n;

use cssparser::color::{parse_hash_color, parse_named_color};

use crate::style::Color;

/// The color an attribute such as `bgcolor` names, none for an empty value or `transparent`.
/// Anything but a named color or a 3 or 6 digit hex one reads as hex digits, any other character
/// standing for `0`.
pub(crate) fn parse_legacy_color(value: &str) -> Option<Color> {
  if value.is_empty() {
    return None;
  }

  let value = value.trim_ascii();

  if value.eq_ignore_ascii_case("transparent") {
    return None;
  }

  let hash = value
    .strip_prefix('#')
    .filter(|hex| matches!(hex.len(), 3 | 6))
    .and_then(|hex| parse_hash_color(hex.as_bytes()).ok())
    .map(|(red, green, blue, _)| (red, green, blue));
  let (red, green, blue) = hash
    .or_else(|| parse_named_color(value).ok())
    .unwrap_or_else(|| parse_hex_soup(value));

  Some(Color([red, green, blue, 255]))
}

/// Blink's `ParseColorStringWithCrazyLegacyRules`.
fn parse_hex_soup(value: &str) -> (u8, u8, u8) {
  let value = value.strip_prefix('#').unwrap_or(value);
  // A character outside the BMP counts twice, as its UTF-16 code units do.
  let mut digits: Vec<u8> = value
    .chars()
    .flat_map(|character| {
      let digit = character.to_digit(16).map_or(0, |digit| digit as u8);

      repeat_n(digit, character.len_utf16())
    })
    .take(128)
    .collect();

  if digits.is_empty() {
    return (0, 0, 0);
  }

  digits.extend([0, 0]);

  if digits.len() < 6 {
    return (digits[0], digits[1], digits[2]);
  }

  let length = digits.len() / 3;
  let mut start = length - length.min(8);

  while length - start > 2 && (0..3).all(|index| digits[length * index + start] == 0) {
    start += 1;
  }

  let component = |index: usize| {
    let at = length * index + start;

    digits[at] * 16 + digits[at + 1]
  };

  (component(0), component(1), component(2))
}

#[cfg(test)]
mod tests {
  use super::parse_legacy_color;
  use crate::style::Color;

  #[test]
  fn a_legacy_color_parses_as_blink_reads_it() {
    for (value, rgb) in [
      ("#fc8", [0xff, 0xcc, 0x88]),
      (" #FFCC88 ", [0xff, 0xcc, 0x88]),
      ("Red", [0xff, 0, 0]),
      ("ffcc88", [0xff, 0xcc, 0x88]),
      ("fc8", [0x0f, 0x0c, 0x08]),
      ("chucknorris", [0xc0, 0, 0]),
      ("#ffcc8800", [0xff, 0x88, 0]),
      ("z", [0, 0, 0]),
    ] {
      let [red, green, blue] = rgb;

      assert_eq!(
        parse_legacy_color(value),
        Some(Color([red, green, blue, 255])),
        "{value}"
      );
    }
    for value in ["", "transparent", " Transparent"] {
      assert_eq!(parse_legacy_color(value), None, "{value}");
    }
  }
}
