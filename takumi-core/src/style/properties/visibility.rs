use crate::style::impl_css_enum;

/// The `visibility` property.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub enum Visibility {
  /// The element is visible.
  #[default]
  Visible,
  /// The element is invisible (not rendered) but still takes up space.
  Hidden,
  /// A table row, row group, column, or column group takes no space; anything else is `hidden`.
  Collapse,
}

impl_css_enum!(
  Visibility,
  "visible" => Visibility::Visible,
  "hidden" => Visibility::Hidden,
  "collapse" => Visibility::Collapse
);
