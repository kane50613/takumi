use crate::style::impl_css_enum;

impl_css_enum! {
  /// Defines whether an element creates a new stacking context.
  #[derive(Debug, Clone, Copy, PartialEq, Default)]
  #[non_exhaustive]
  pub enum Isolation {
    /// The element creates a new stacking context.
    Isolate => "isolate",
    /// Determine by other properties.
    #[default]
    Auto => "auto",
  }
}
