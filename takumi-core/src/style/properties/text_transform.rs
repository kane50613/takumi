use crate::style::values::grammar::css_value;

/// The case `text-transform` maps text to.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub enum TextTransformCase {
  /// Leave the case.
  #[default]
  None,
  /// Transform all characters to uppercase
  Uppercase,
  /// Transform all characters to lowercase
  Lowercase,
  /// Uppercase the first letter of each word
  Capitalize,
}

css_value! {
  /// `text-transform: none | [capitalize | uppercase | lowercase] || full-width || full-size-kana`
  #[derive(Debug, Clone, Copy, PartialEq, Default)]
  #[non_exhaustive]
  pub struct TextTransform {
    /// The case it maps text to.
    case: TextTransformCase = ["uppercase" => TextTransformCase::Uppercase, "lowercase" => TextTransformCase::Lowercase, "capitalize" => TextTransformCase::Capitalize],
    /// Whether it puts characters in their full-width forms.
    full_width: bool = ["full-width" => true],
    /// Whether it puts small kana in their full-size forms.
    full_size_kana: bool = ["full-size-kana" => true],
  }
  "none" | Any
}

impl From<TextTransformCase> for TextTransform {
  fn from(case: TextTransformCase) -> Self {
    Self {
      case,
      ..Self::default()
    }
  }
}

#[cfg(test)]
mod tests {
  use crate::style::{FromCssStr, TextTransform, TextTransformCase, ToCss};

  #[test]
  fn parses_a_case_full_width_and_full_size_kana_in_any_order() {
    let transform = TextTransform::from_css_str("full-size-kana uppercase full-width").unwrap();

    assert_eq!(
      transform,
      TextTransform {
        case: TextTransformCase::Uppercase,
        full_width: true,
        full_size_kana: true,
      }
    );
    assert_eq!(
      transform.to_css_string(),
      "uppercase full-width full-size-kana"
    );
    assert_eq!(
      TextTransform::from_css_str("none").unwrap().to_css_string(),
      "none"
    );
  }

  #[test]
  fn rejects_a_repeated_part() {
    for value in [
      "uppercase lowercase",
      "full-width full-width",
      "full-size-kana capitalize full-size-kana",
      "",
    ] {
      assert!(TextTransform::from_css_str(value).is_err(), "{value:?}");
    }
  }
}
