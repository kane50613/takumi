use crate::style::{FontFeature, Tag, impl_css_enum};

impl_css_enum! {
  [ident]
  /// `font-kerning`. The shaper kerns by default, so only `normal`/`none` emit a `kern` tag.
  #[derive(Debug, Clone, Copy, PartialEq, Default)]
  pub enum FontKerning {
    /// Shaper default (kerning enabled).
    #[default]
    Auto => "auto",
    /// Kerning explicitly enabled (`kern` 1).
    Normal => "normal",
    /// Kerning disabled (`kern` 0), including the shaper's fallback kerning.
    None => "none",
  }
}

impl FontKerning {
  pub(crate) fn append_features(&self, out: &mut Vec<FontFeature>) {
    match self {
      Self::Auto => {}
      Self::Normal => out.push(FontFeature::new(Tag::new(b"kern"), 1)),
      Self::None => out.push(FontFeature::new(Tag::new(b"kern"), 0)),
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::style::{FromCssStr, ToCss};

  #[test]
  fn keyword_parsing_is_case_insensitive_and_canonical() {
    let parsed = FontKerning::from_css_str("NORMAL").unwrap();

    assert_eq!(parsed, FontKerning::Normal);
    assert_eq!(parsed.to_css_string(), "normal");
  }

  /// Only a keyword error names its token; `cssparser` reports any other token without it.
  #[test]
  fn keyword_errors_name_only_an_ident_token() {
    let keyword = FontKerning::from_css_str("kern").unwrap_err();
    let number = FontKerning::from_css_str("1").unwrap_err();
    let string = FontKerning::from_css_str("\"normal\"").unwrap_err();
    let function = FontKerning::from_css_str("kern()").unwrap_err();

    assert_eq!(
      keyword.to_string(),
      "Unexpected token: kern, expected a value of 'auto', 'normal' or 'none'"
    );
    assert_eq!(number.to_string(), "unexpected token");
    assert_eq!(string.to_string(), "unexpected token");
    assert_eq!(function.to_string(), "unexpected token");
  }
}
