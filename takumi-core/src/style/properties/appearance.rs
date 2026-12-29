use std::fmt;

use cssparser::Parser;

use crate::style::{
  ColorInput, ComputedValue, FromCss, ParseMode, ParseResult, ToCss, impl_css_enum,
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

crate::style::impl_css_enum! {
  /// The `accent-color` property, the color of a checked or filled control.
  #[derive(Debug, Clone, PartialEq, Default)]
  #[non_exhaustive]
  pub enum AccentColor {
    /// The theme's own accent.
    #[default]
    Auto => "auto",
    ;
    /// This color.
    Color(ColorInput) => &["<color>"],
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
