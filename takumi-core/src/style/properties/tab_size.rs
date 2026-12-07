use std::fmt;

use cssparser::Parser;

use crate::style::{
  AbsoluteColor, Animatable, FromCss, Length, MakeComputed, ParseMode, ParseResult, SizingContext,
  ToCss, ValueError, discrete, lerp,
};

/// `tab-size`, as Blink's `TabSize`: tab stops a number of space advances, or a length, apart.
#[derive(Debug, Clone, PartialEq)]
pub enum TabSize {
  /// A multiple of the space advance, including letter and word spacing.
  Spaces(f32),
  /// A distance between tab stops.
  Length(Length),
}

impl Default for TabSize {
  fn default() -> Self {
    Self::Spaces(8.0)
  }
}

impl From<f32> for TabSize {
  /// NaN becomes 0.
  fn from(spaces: f32) -> Self {
    Self::Spaces(if spaces.is_nan() { 0.0 } else { spaces })
  }
}

impl TabSize {
  /// Blink's `TabSize::GetPixelSize`: the distance between tab stops, in device pixels.
  pub(crate) fn to_px(&self, sizing: &SizingContext, space_advance: f32) -> f32 {
    match *self {
      Self::Spaces(spaces) => spaces.max(0.0) * space_advance,
      Self::Length(ref length) => length.to_px(sizing, 0.0).max(0.0),
    }
  }
}

impl MakeComputed for TabSize {
  fn make_computed(&mut self, sizing: &SizingContext) {
    if let Self::Length(length) = self {
      length.make_computed(sizing);
    }
  }
}

impl Animatable for TabSize {
  fn interpolate(
    &mut self,
    from: &Self,
    to: &Self,
    progress: f32,
    sizing: &SizingContext,
    current_color: AbsoluteColor,
  ) {
    *self = match (from, to) {
      (Self::Spaces(from), Self::Spaces(to)) => Self::Spaces(lerp(*from, *to, progress)),
      (Self::Length(from), Self::Length(to)) => Self::Length(Length::interpolated(
        from,
        to,
        progress,
        sizing,
        current_color,
      )),
      _ => discrete(from, to, progress),
    };
  }
}

impl<'i> FromCss<'i> for TabSize {
  /// Blink's `TabSize::ParseSingleValue`: a non-negative `<number>` or `<length>`.
  fn from_css_in(input: &mut Parser<'i>, mode: ParseMode) -> ParseResult<'i, Self> {
    if let Ok(spaces) = input.try_parse(Parser::expect_number) {
      if spaces < 0.0 {
        return Err(ValueError::invalid("tab-size must not be negative"));
      }

      return Ok(Self::Spaces(spaces));
    }

    let length = Length::from_css_in(input, mode)?;

    if matches!(length, Length::Auto) || length.has_percentage() || length.is_negative() {
      return Err(ValueError::invalid(
        "tab-size takes a non-negative number or length",
      ));
    }

    Ok(Self::Length(length))
  }

  const VALID_TOKENS: &'static [&'static str] = &["<number>", "<length>"];
}

impl ToCss for TabSize {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    match self {
      Self::Spaces(spaces) => spaces.to_css(dest),
      Self::Length(length) => length.to_css(dest),
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::{style::FromCssStr, viewport::Viewport};

  fn sizing() -> SizingContext {
    SizingContext::builder()
      .viewport(Viewport {
        size: (200, 100).into(),
        font_size: 16.0,
        device_pixel_ratio: 2.0,
        media_target: Default::default(),
        unit_reference: None,
        color_scheme: Default::default(),
      })
      .font_size(10.0)
      .line_height(0.0)
      .build()
  }

  #[test]
  fn test_parse_tab_size() {
    assert_eq!(TabSize::from_css_str("4"), Ok(TabSize::Spaces(4.0)));
    assert_eq!(TabSize::from_css_str("2.5"), Ok(TabSize::Spaces(2.5)));
    assert_eq!(TabSize::from_css_str("0"), Ok(TabSize::Spaces(0.0)));
    assert_eq!(
      TabSize::from_css_str("40px"),
      Ok(TabSize::Length(Length::Px(40.0)))
    );
    assert_eq!(
      TabSize::from_css_str("2em"),
      Ok(TabSize::Length(Length::Em(2.0)))
    );
  }

  #[test]
  fn test_parse_tab_size_invalid() {
    assert!(TabSize::from_css_str("-1").is_err());
    assert!(TabSize::from_css_str("-4px").is_err());
    assert!(TabSize::from_css_str("50%").is_err());
    // Blink's `ConsumeLength` parses math without `AllowPercent`, so a percentage anywhere in the
    // tree is invalid, as Chrome rejects these.
    assert!(TabSize::from_css_str("calc(10px * sign(10%))").is_err());
    assert!(TabSize::from_css_str("calc(10% / 1% * 1px)").is_err());
    assert!(TabSize::from_css_str("auto").is_err());
  }

  #[test]
  fn test_tab_size_to_px() {
    let sizing = sizing();

    assert_eq!(TabSize::Spaces(2.5).to_px(&sizing, 10.0), 25.0);
    assert_eq!(TabSize::from(f32::NAN).to_px(&sizing, 1.0), 0.0);
    assert_eq!(TabSize::Length(Length::Px(40.0)).to_px(&sizing, 10.0), 80.0);
  }
}
