use crate::style::impl_css_enum;

impl_css_enum! {
  /// The `visibility` property.
  keywords Visibility {
    /// The element is visible.
    #[default]
    Visible => "visible",
    /// The element is invisible (not rendered) but still takes up space.
    Hidden => "hidden",
    /// A table row, row group, column, or column group takes no space; anything else is `hidden`.
    Collapse => "collapse",
  }
}
