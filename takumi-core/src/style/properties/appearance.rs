use std::fmt;

use crate::style::{ColorInput, ComputedValue, FromCss, ParseResult, ToCss, impl_css_enum};

impl_css_enum! {
  /// The `appearance` property: whether a control keeps the look its theme paints.
  #[derive(Debug, Clone, Copy, PartialEq, Default)]
  #[non_exhaustive]
  pub enum Appearance {
    /// The box is drawn by its CSS alone.
    #[default]
    None => "none",
    /// A control is drawn by the theme. The compatibility keywords compute to this.
    Auto => "auto" | "base-select" | "button" | "checkbox" | "listbox" | "menulist"
      | "menulist-button" | "meter" | "progress-bar" | "radio" | "searchfield" | "textarea"
      | "textfield",
  }
}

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
