use crate::style::impl_css_enum;

impl_css_enum! {
  /// Defines whether an element creates a new stacking context.
  keywords Isolation {
    /// The element creates a new stacking context.
    Isolate => "isolate",
    /// Determine by other properties.
    #[default]
    Auto => "auto",
  }
}
