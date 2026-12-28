use std::fmt;

use cssparser::{Parser, match_ignore_ascii_case};

use crate::style::{
  AbsoluteColor, Animatable, FromCss, FromCssStr, MakeComputed, ParseMode, ParseResult,
  SizingContext, ToCss, discrete, lerp,
  tw::{Namespace, TailwindPropertyParser},
};

#[derive(Default, Debug, Clone, Copy, PartialEq)]
/// Represents a aspect ratio.
#[non_exhaustive]
pub enum AspectRatio {
  /// The aspect ratio is determined by the content.
  #[default]
  Auto,
  /// The aspect ratio is a fixed ratio.
  Ratio(f32),
  /// `auto && <ratio>`: the natural ratio of replaced content, else this one, on the content box.
  AutoRatio(f32),
}

impl AspectRatio {
  /// A degenerate ratio (zero, negative, or non-finite) behaves as `auto`.
  fn ratio(value: f32) -> Self {
    if value.is_finite() && value > 0.0 {
      Self::Ratio(value)
    } else {
      Self::Auto
    }
  }

  /// Ratios [interpolate by their logarithms](https://drafts.csswg.org/css-values-4/#combine-ratio).
  fn mix(from: f32, to: f32, progress: f32) -> f32 {
    lerp(from.ln(), to.ln(), progress).exp()
  }

  /// A `<ratio>`, `auto` when degenerate.
  fn parse_ratio<'i>(input: &mut Parser<'i>) -> ParseResult<'i, Self> {
    let first_ratio = input.expect_number()?;

    if input.try_parse(|input| input.expect_delim('/')).is_err() {
      return Ok(Self::ratio(first_ratio));
    }

    let second_ratio = input.expect_number()?;

    if first_ratio < 0.0 || second_ratio < 0.0 {
      return Ok(Self::Auto);
    }

    Ok(Self::ratio(first_ratio / second_ratio))
  }
}

impl MakeComputed for AspectRatio {}

impl Animatable for AspectRatio {
  fn interpolate(
    &mut self,
    from: &Self,
    to: &Self,
    progress: f32,
    _sizing: &SizingContext,
    _current_color: AbsoluteColor,
  ) {
    *self = match (*from, *to) {
      (AspectRatio::Ratio(lhs), AspectRatio::Ratio(rhs)) => {
        AspectRatio::Ratio(Self::mix(lhs, rhs, progress))
      }
      (AspectRatio::AutoRatio(lhs), AspectRatio::AutoRatio(rhs)) => {
        AspectRatio::AutoRatio(Self::mix(lhs, rhs, progress))
      }
      _ => discrete(from, to, progress),
    };
  }
}

impl TailwindPropertyParser for AspectRatio {
  const NAMESPACES: &'static [Namespace] = &[Namespace::Aspect];

  /// `square` is a static ratio upstream, `video` a variable token whose built-in
  /// value this stands in for.
  fn parse_tw(token: &str) -> Option<Self> {
    match_ignore_ascii_case! {token,
      "square" => return Some(AspectRatio::Ratio(1.0)),
      "video" => return Some(AspectRatio::Ratio(16.0 / 9.0)),
      _ => {}
    }

    Self::from_css_str(token).ok()
  }
}

impl From<AspectRatio> for Option<f32> {
  fn from(value: AspectRatio) -> Self {
    match value {
      AspectRatio::Auto => None,
      AspectRatio::Ratio(ratio) | AspectRatio::AutoRatio(ratio) => Some(ratio),
    }
  }
}

impl<'i> FromCss<'i> for AspectRatio {
  fn from_css_in(input: &mut Parser<'i>, _mode: ParseMode) -> ParseResult<'i, Self> {
    let auto = |input: &mut Parser<'i>| input.expect_ident_matching("auto");
    let leading_auto = input.try_parse(auto).is_ok();
    let ratio = match input.try_parse(Self::parse_ratio) {
      Ok(ratio) => ratio,
      Err(_) if leading_auto => return Ok(AspectRatio::Auto),
      Err(error) => return Err(error),
    };

    if leading_auto || input.try_parse(auto).is_ok() {
      return Ok(match ratio {
        Self::Ratio(ratio) => Self::AutoRatio(ratio),
        other => other,
      });
    }

    Ok(ratio)
  }

  const VALID_TOKENS: &'static [&'static str] = &["auto", "<number>"];
}

impl ToCss for AspectRatio {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    match self {
      Self::Auto => dest.write_str("auto"),
      Self::Ratio(v) => write!(dest, "{v}"),
      Self::AutoRatio(v) => write!(dest, "auto {v}"),
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn degenerate_ratios_behave_as_auto() {
    assert_eq!(AspectRatio::from_css_str("1/0"), Ok(AspectRatio::Auto));
    assert_eq!(AspectRatio::from_css_str("0/0"), Ok(AspectRatio::Auto));
    assert_eq!(AspectRatio::from_css_str("0"), Ok(AspectRatio::Auto));
    assert_eq!(AspectRatio::from_css_str("-2"), Ok(AspectRatio::Auto));
    assert_eq!(AspectRatio::from_css_str("-2/-3"), Ok(AspectRatio::Auto));
  }

  #[test]
  fn parses_auto_keyword() {
    assert_eq!(AspectRatio::from_css_str("auto"), Ok(AspectRatio::Auto));
  }

  #[test]
  fn parses_single_number_as_ratio() {
    assert_eq!(
      AspectRatio::from_css_str("1.5"),
      Ok(AspectRatio::Ratio(1.5))
    );
  }

  #[test]
  fn parses_ratio_with_slash() {
    assert_eq!(
      AspectRatio::from_css_str("16/9"),
      Ok(AspectRatio::Ratio(16.0 / 9.0))
    );
  }

  #[test]
  fn parses_ratio_with_decimal_values() {
    assert_eq!(
      AspectRatio::from_css_str("1.777/1"),
      Ok(AspectRatio::Ratio(1.777))
    );
  }

  #[test]
  fn parses_auto_with_a_ratio_in_either_order() {
    for css in ["auto 2/1", "2 / 1 auto"] {
      assert_eq!(
        AspectRatio::from_css_str(css),
        Ok(AspectRatio::AutoRatio(2.0)),
        "{css}"
      );
    }
    assert_eq!(AspectRatio::from_css_str("auto 1/0"), Ok(AspectRatio::Auto));
  }

  #[test]
  fn errors_on_invalid_input() {
    assert!(AspectRatio::from_css_str("invalid").is_err());
  }

  #[test]
  fn errors_on_empty_slash() {
    assert!(AspectRatio::from_css_str("16/").is_err());
  }
}
