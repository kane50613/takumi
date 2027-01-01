use std::{fmt, sync::Arc};

use cssparser::{Token, serialize_string};

use crate::style::{
  BackgroundImage, ComputedValue, Direction, FromCss, Holds, ParseResult, SizingContext, ToCss,
  ValueParser, impl_css_enum, merge_token_lists, merged_token_len, unexpected_token,
};

/// The `list-style-type` property.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub enum ListStyleType {
  /// No marker is generated.
  None,
  /// A filled circle, `•`.
  #[default]
  Disc,
  /// A hollow circle, `◦`.
  Circle,
  /// A filled square, `▪`.
  Square,
  /// Western decimal numbers.
  Decimal,
  /// Decimal numbers padded to two digits.
  DecimalLeadingZero,
  /// Lowercase ASCII letters.
  LowerAlpha,
  /// Uppercase ASCII letters.
  UpperAlpha,
  /// Lowercase roman numerals.
  LowerRoman,
  /// Uppercase roman numerals.
  UpperRoman,
  /// A triangle pointing at the closed disclosure widget's content.
  DisclosureClosed,
  /// A triangle pointing down at the open disclosure widget's content.
  DisclosureOpen,
  /// A literal string used for every item.
  String(Arc<str>),
}

/// The `list-style-image` property.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ListStyleImage(pub Option<Arc<BackgroundImage>>);

impl ListStyleImage {
  pub(crate) fn image(&self) -> Option<&BackgroundImage> {
    self.0.as_deref()
  }
}

impl ComputedValue for ListStyleImage {
  fn make_computed(&mut self, sizing: &SizingContext) {
    if let Some(image) = &mut self.0 {
      Arc::make_mut(image).make_computed(sizing);
    }
  }

  fn list_bytes(&self, held: &mut Holds) -> usize {
    self
      .0
      .as_ref()
      .map_or(0, |image| held.owned(image, ComputedValue::list_bytes))
  }
}

impl<'i> FromCss<'i> for ListStyleImage {
  fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    let image = BackgroundImage::from_css_in(input)?;

    Ok(Self(image.paints().then(|| Arc::new(image))))
  }

  const VALID_TOKENS: &'static [&'static str] = BackgroundImage::VALID_TOKENS;
}

impl ToCss for ListStyleImage {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    match &self.0 {
      Some(image) => image.to_css(dest),
      None => dest.write_str("none"),
    }
  }
}

impl_css_enum! {
  /// The `list-style-position` property.
  #[derive(Debug, Default, Copy, Clone, PartialEq)]
  #[non_exhaustive]
  pub enum ListStylePosition {
    /// The marker hangs outside the item's content box.
    #[default]
    Outside => "outside",
    /// The marker is the first inline content of the item.
    Inside => "inside",
  }
}

/// The `list-style` shorthand.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct ListStyleShorthand {
  /// The counter style.
  pub style_type: ListStyleType,
  /// The marker position.
  pub position: ListStylePosition,
  /// The marker image, which replaces the counter style when it loads.
  pub image: ListStyleImage,
}

/// Counts through an alphabet without a zero digit, so z is followed by aa.
pub fn alphabetic_counter(mut value: usize, alphabet: &str) -> String {
  let base = alphabet.chars().count();
  if value == 0 || base < 2 {
    return value.to_string();
  }
  let mut letters = Vec::new();
  while value > 0 {
    value -= 1;
    letters.extend(alphabet.chars().nth(value % base));
    value /= base;
  }
  letters.into_iter().rev().collect()
}

/// Roman digits for a positive counter. Legacy page hooks allow more than three thousands.
pub fn roman_counter(mut value: usize, upper: bool) -> String {
  let mut text = String::new();
  for (unit, digit) in [
    (1000, "M"),
    (900, "CM"),
    (500, "D"),
    (400, "CD"),
    (100, "C"),
    (90, "XC"),
    (50, "L"),
    (40, "XL"),
    (10, "X"),
    (9, "IX"),
    (5, "V"),
    (4, "IV"),
    (1, "I"),
  ] {
    while value >= unit {
      text.push_str(digit);
      value -= unit;
    }
  }
  if !upper {
    text.make_ascii_lowercase();
  }
  text
}

fn decimal_leading_zero(ordinal: i32) -> String {
  // css-counter-styles counts the sign against the pad length, which leaves a
  // negative value nothing to pad with.
  if ordinal < 0 {
    return ordinal.to_string();
  }

  format!("{ordinal:02}")
}

impl ListStyleType {
  /// Whether this style draws a bullet symbol rather than alphanumeric text.
  pub(crate) fn is_symbolic(&self) -> bool {
    matches!(
      self,
      ListStyleType::Disc
        | ListStyleType::Circle
        | ListStyleType::Square
        | ListStyleType::DisclosureClosed
        | ListStyleType::DisclosureOpen
    )
  }

  /// The marker text for `ordinal`, suffix included. `direction` turns `disclosure-closed`.
  pub(crate) fn marker_text(&self, ordinal: i32, direction: Direction) -> Option<String> {
    if let ListStyleType::String(value) = self {
      return Some(value.as_ref().to_owned());
    }

    let suffix = if self.is_symbolic() { " " } else { ". " };

    Some(self.representation(ordinal, direction)? + suffix)
  }

  /// Blink's `CounterStyle::GenerateRepresentation`: `value` in this style, without the suffix a
  /// marker adds, or `None` for `none` and a string.
  pub(crate) fn representation(&self, value: i32, direction: Direction) -> Option<String> {
    Some(match self {
      ListStyleType::None | ListStyleType::String(_) => return None,
      ListStyleType::Disc => "\u{2022}".to_owned(),
      ListStyleType::Circle => "\u{25e6}".to_owned(),
      ListStyleType::Square => "\u{25aa}".to_owned(),
      // Ref: https://drafts.csswg.org/css-counter-styles-3/#simple-symbolic
      ListStyleType::DisclosureClosed if direction == Direction::Rtl => "\u{25c2}".to_owned(),
      ListStyleType::DisclosureClosed => "\u{25b8}".to_owned(),
      ListStyleType::DisclosureOpen => "\u{25be}".to_owned(),
      ListStyleType::Decimal => value.to_string(),
      ListStyleType::DecimalLeadingZero => decimal_leading_zero(value),
      Self::LowerAlpha | Self::UpperAlpha if value > 0 => {
        let alphabet = if *self == Self::LowerAlpha {
          "abcdefghijklmnopqrstuvwxyz"
        } else {
          "ABCDEFGHIJKLMNOPQRSTUVWXYZ"
        };
        alphabetic_counter(value as usize, alphabet)
      }
      Self::LowerRoman | Self::UpperRoman if (1..=3999).contains(&value) => {
        roman_counter(value as usize, *self == Self::UpperRoman)
      }
      Self::LowerAlpha | Self::UpperAlpha | Self::LowerRoman | Self::UpperRoman => {
        value.to_string()
      }
    })
  }

  const KEYWORDS: &[(&str, Self)] = &[
    ("none", Self::None),
    ("disc", Self::Disc),
    ("circle", Self::Circle),
    ("square", Self::Square),
    ("decimal", Self::Decimal),
    ("decimal-leading-zero", Self::DecimalLeadingZero),
    ("lower-alpha", Self::LowerAlpha),
    ("lower-latin", Self::LowerAlpha),
    ("upper-alpha", Self::UpperAlpha),
    ("upper-latin", Self::UpperAlpha),
    ("lower-roman", Self::LowerRoman),
    ("upper-roman", Self::UpperRoman),
    ("disclosure-closed", Self::DisclosureClosed),
    ("disclosure-open", Self::DisclosureOpen),
  ];

  pub(crate) fn from_ident(ident: &str) -> Option<Self> {
    Self::KEYWORDS
      .iter()
      .find_map(|(kw, val)| ident.eq_ignore_ascii_case(kw).then(|| val.clone()))
  }
}

impl ComputedValue for ListStyleType {
  fn list_bytes(&self, held: &mut Holds) -> usize {
    match self {
      Self::String(text) => held.owned(text, |_, _| 0),
      _ => 0,
    }
  }
}

const LIST_STYLE_TYPE_TOKENS: &[&str] = &[
  "none",
  "disc",
  "circle",
  "square",
  "decimal",
  "decimal-leading-zero",
  "lower-alpha",
  "lower-latin",
  "upper-alpha",
  "upper-latin",
  "lower-roman",
  "upper-roman",
  "<string>",
];

impl<'i> FromCss<'i> for ListStyleType {
  fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    let token = input.next()?;

    match token {
      Token::QuotedString(value) => Ok(ListStyleType::String(value.as_ref().into())),
      Token::Ident(ident) => Self::from_ident(ident).ok_or_else(|| unexpected_token!(Self, token)),
      other => Err(unexpected_token!(Self, other)),
    }
  }

  const VALID_TOKENS: &'static [&'static str] = &LIST_STYLE_TOKENS;
}

impl ToCss for ListStyleType {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    if let Self::String(value) = self {
      return serialize_string(value, dest);
    }
    dest.write_str(
      Self::KEYWORDS
        .iter()
        .find_map(|(kw, val)| (val == self).then_some(*kw))
        .unwrap_or_default(),
    )
  }
}

const LIST_STYLE_TOKEN_LISTS: &[&[&str]] = &[
  LIST_STYLE_TYPE_TOKENS,
  ListStylePosition::VALID_TOKENS,
  BackgroundImage::VALID_TOKENS,
];

const LIST_STYLE_TOKENS: [&str; merged_token_len(LIST_STYLE_TOKEN_LISTS)] =
  merge_token_lists(LIST_STYLE_TOKEN_LISTS);

// <list-style-position> || <list-style-type> || <list-style-image>
crate::style::values::grammar::css_value! {
  unordered ListStyleShorthand Any LIST_STYLE_TYPE_TOKENS, {
    position = ListStylePosition::from_css,
    style_type = ListStyleType::from_css,
    image = ListStyleImage::from_css_in,
  }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
  use super::*;
  use crate::style::FromCssStr;

  /// Every character the predefined counter styles generate, mirrored by `LIST_MARKER_CHARACTERS`.
  const MARKER_CHARACTERS: &str = "\u{2022}\u{25e6}\u{25a0}\u{25aa}\u{25b8}\u{25c2}\u{25be} 0123456789.-abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";

  #[test]
  fn parses_keywords_and_strings() {
    assert_eq!(
      ListStyleType::from_css_str("upper-roman"),
      Ok(ListStyleType::UpperRoman)
    );
    assert_eq!(
      ListStyleType::from_css_str("lower-latin"),
      Ok(ListStyleType::LowerAlpha)
    );
    assert_eq!(
      ListStyleType::from_css_str("\"-\""),
      Ok(ListStyleType::String("-".into()))
    );
    assert_eq!(
      ListStyleType::from_css_str("disclosure-closed"),
      Ok(ListStyleType::DisclosureClosed)
    );
    assert_eq!(
      ListStyleType::from_css_str("disclosure-open"),
      Ok(ListStyleType::DisclosureOpen)
    );
    assert!(ListStyleType::from_css_str("bogus").is_err());
  }

  #[test]
  fn parses_shorthand_in_any_order() {
    assert_eq!(
      ListStyleShorthand::from_css_str("inside square"),
      Ok(ListStyleShorthand {
        style_type: ListStyleType::Square,
        position: ListStylePosition::Inside,
        image: ListStyleImage::default(),
      })
    );
    assert_eq!(
      ListStyleShorthand::from_css_str("none"),
      Ok(ListStyleShorthand {
        style_type: ListStyleType::None,
        position: ListStylePosition::Outside,
        image: ListStyleImage::default(),
      })
    );
    assert_eq!(
      ListStyleShorthand::from_css_str("url(bullet.png) inside"),
      Ok(ListStyleShorthand {
        style_type: ListStyleType::Disc,
        position: ListStylePosition::Inside,
        image: ListStyleImage(Some(Arc::new(BackgroundImage::Url("bullet.png".into())))),
      })
    );
  }

  #[test]
  fn numbers_the_marker_per_counter_style() {
    assert_eq!(
      ListStyleType::Decimal
        .marker_text(3, Direction::Ltr)
        .as_deref(),
      Some("3. ")
    );
    assert_eq!(
      ListStyleType::DecimalLeadingZero
        .marker_text(7, Direction::Ltr)
        .as_deref(),
      Some("07. ")
    );
    assert_eq!(
      ListStyleType::LowerAlpha
        .marker_text(28, Direction::Ltr)
        .as_deref(),
      Some("ab. ")
    );
    assert_eq!(
      ListStyleType::UpperRoman
        .marker_text(1994, Direction::Ltr)
        .as_deref(),
      Some("MCMXCIV. ")
    );
    assert_eq!(
      ListStyleType::DisclosureClosed
        .marker_text(1, Direction::Ltr)
        .as_deref(),
      Some("\u{25b8} ")
    );
    assert_eq!(
      ListStyleType::DisclosureClosed
        .marker_text(1, Direction::Rtl)
        .as_deref(),
      Some("\u{25c2} ")
    );
    assert_eq!(
      ListStyleType::DisclosureOpen
        .marker_text(1, Direction::Ltr)
        .as_deref(),
      Some("\u{25be} ")
    );
    assert_eq!(
      ListStyleType::DisclosureOpen
        .marker_text(9, Direction::Rtl)
        .as_deref(),
      Some("\u{25be} ")
    );
    assert_eq!(
      ListStyleType::Disc
        .marker_text(1, Direction::Ltr)
        .as_deref(),
      Some("\u{2022} ")
    );
    assert_eq!(ListStyleType::None.marker_text(1, Direction::Ltr), None);
  }

  #[test]
  fn a_negative_value_spends_its_padding_on_the_sign() {
    assert_eq!(
      ListStyleType::DecimalLeadingZero
        .marker_text(-7, Direction::Ltr)
        .as_deref(),
      Some("-7. ")
    );
  }

  /// Exhaustive, so a new counter style fails to compile until `MARKER_CHARACTERS` covers it.
  #[test]
  fn the_character_set_covers_every_counter_style() {
    let styles = [
      ListStyleType::None,
      ListStyleType::Disc,
      ListStyleType::Circle,
      ListStyleType::Square,
      ListStyleType::Decimal,
      ListStyleType::DecimalLeadingZero,
      ListStyleType::LowerAlpha,
      ListStyleType::UpperAlpha,
      ListStyleType::LowerRoman,
      ListStyleType::UpperRoman,
      ListStyleType::DisclosureClosed,
      ListStyleType::DisclosureOpen,
      ListStyleType::String("marker".into()),
    ];

    for style in styles {
      // A `String` marker carries its own text; every other style draws from
      // the shared character set.
      let covered: &[i32] = match style {
        ListStyleType::None | ListStyleType::String(_) => &[],
        ListStyleType::Disc
        | ListStyleType::Circle
        | ListStyleType::Square
        | ListStyleType::DisclosureClosed
        | ListStyleType::DisclosureOpen => &[1, 100],
        ListStyleType::Decimal
        | ListStyleType::DecimalLeadingZero
        | ListStyleType::LowerAlpha
        | ListStyleType::UpperAlpha
        | ListStyleType::LowerRoman
        | ListStyleType::UpperRoman => &[i32::MIN, -7, 0, 1, 9, 26, 27, 3999, 4000, i32::MAX],
      };

      for ordinal in covered {
        for direction in [Direction::Ltr, Direction::Rtl] {
          let marker = style.marker_text(*ordinal, direction).expect("marker text");

          for character in marker.chars() {
            assert!(
              MARKER_CHARACTERS.contains(character),
              "{style:?} at {ordinal} generates {character:?} outside MARKER_CHARACTERS"
            );
          }
        }
      }
    }
  }

  #[test]
  fn falls_back_to_decimal_outside_the_counter_range() {
    assert_eq!(
      ListStyleType::LowerAlpha
        .marker_text(0, Direction::Ltr)
        .as_deref(),
      Some("0. ")
    );
    assert_eq!(
      ListStyleType::LowerRoman
        .marker_text(-2, Direction::Ltr)
        .as_deref(),
      Some("-2. ")
    );
  }
}
