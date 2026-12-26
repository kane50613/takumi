use std::fmt;

use cssparser::Parser;

use crate::style::{
  AbsoluteColor, Animatable, ColorInput, FromCss, MakeComputed, ParseMode, ParseResult,
  SizingContext, ToCss, discrete, impl_css_enum,
  tw::{Namespace, TailwindPropertyParser, extract_arbitrary_value},
};

/// The `appearance` property: whether a control keeps the look its theme paints.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub enum Appearance {
  /// The box is drawn by its CSS alone.
  #[default]
  None,
  /// A control is drawn by the theme. The compatibility keywords compute to this.
  Auto,
}

impl_css_enum!(
  Appearance,
  "none" => Appearance::None,
  "auto" | "base-select" | "button" | "checkbox" | "listbox" | "menulist" | "menulist-button"
    | "meter" | "progress-bar" | "radio" | "searchfield" | "textarea" | "textfield" => Appearance::Auto,
);

/// The `accent-color` property, the color of a checked or filled control.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub enum AccentColor {
  /// The theme's own accent.
  #[default]
  Auto,
  /// This color.
  Color(ColorInput),
}

impl MakeComputed for AccentColor {
  fn make_computed(&mut self, sizing: &SizingContext) {
    if let Self::Color(color) = self {
      color.make_computed(sizing);
    }
  }
}

impl Animatable for AccentColor {
  fn interpolate(
    &mut self,
    from: &Self,
    to: &Self,
    progress: f32,
    sizing: &SizingContext,
    current_color: AbsoluteColor,
  ) {
    *self = match (from, to) {
      (Self::Color(from), Self::Color(to)) => Self::Color(ColorInput::interpolated(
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

impl<'i> FromCss<'i> for AccentColor {
  fn from_css_in(input: &mut Parser<'i>, mode: ParseMode) -> ParseResult<'i, Self> {
    if input
      .try_parse(|input| input.expect_ident_matching("auto"))
      .is_ok()
    {
      return Ok(Self::Auto);
    }

    ColorInput::from_css_in(input, mode).map(Self::Color)
  }

  const VALID_TOKENS: &'static [&'static str] = &["auto", "<color>"];
}

impl ToCss for AccentColor {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    match self {
      Self::Auto => dest.write_str("auto"),
      Self::Color(color) => color.to_css(dest),
    }
  }
}

impl TailwindPropertyParser for AccentColor {
  const NAMESPACES: &'static [Namespace] = ColorInput::NAMESPACES;

  fn parse_tw(token: &str) -> Option<Self> {
    match token {
      "auto" => Some(Self::Auto),
      _ => ColorInput::parse_tw(token).map(Self::Color),
    }
  }

  fn parse_tw_with_arbitrary(token: &str) -> Option<Self> {
    match extract_arbitrary_value(token).as_deref().unwrap_or(token) {
      "auto" => Some(Self::Auto),
      _ => ColorInput::parse_tw_with_arbitrary(token).map(Self::Color),
    }
  }
}
