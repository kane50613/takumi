use crate::style::impl_css_enum;

impl_css_enum! {
  /// The `box-sizing` property.
  #[derive(Default, Debug, Clone, Copy, PartialEq)]
  #[non_exhaustive]
  pub enum BoxSizing {
    /// The width and height properties include padding and border, but not the content area
    ContentBox => "content-box",
    /// The width and height properties include the content area, but not padding and border
    #[default]
    BorderBox => "border-box",
  }
}
