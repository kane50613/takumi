use crate::style::impl_css_enum;

impl_css_enum! {
  [ident]
  /// `font-optical-sizing`.
  #[derive(Debug, Clone, Copy, PartialEq, Default)]
  pub enum FontOpticalSizing {
    /// Sets the `opsz` axis to the font size.
    #[default]
    Auto => "auto",
    /// Leaves the `opsz` axis at its default.
    None => "none",
  }
}
