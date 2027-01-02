use crate::style::impl_css_enum;

/// The `position` property.
#[derive(Default, Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum Position {
  /// The element is laid out in the normal flow and is not a containing block.
  /// Offsets (top, right, bottom, left) have no effect.
  #[default]
  Static,
  /// The element is laid out in the normal flow, then offset relative to itself.
  /// Offsets (top, right, bottom, left) shift it without affecting other boxes.
  Relative,
  /// The element is laid out in the normal flow and stays there, since a render does not scroll.
  /// Offsets have no effect, unlike in a browser, where they can move the box at rest.
  Sticky,
  /// The element is removed from the normal document flow and positioned relative to its nearest positioned ancestor.
  /// Offsets (top, right, bottom, left) specify the distance from the ancestor.
  Absolute,
  /// The element is removed from the normal document flow and positioned relative to the viewport (root).
  Fixed,
}

impl_css_enum!(
  Position,
  "relative" => Position::Relative,
  "absolute" => Position::Absolute,
  "static" => Position::Static,
  "fixed" => Position::Fixed,
  "sticky" | "-webkit-sticky" => Position::Sticky,
);

impl Position {
  /// `position: relative`, which moves a box from where it lays out.
  pub(crate) const fn is_relative(self) -> bool {
    matches!(self, Self::Relative)
  }

  /// A positioned element (anything but `static`): establishes a containing
  /// block for absolutely-positioned descendants and honors `z-index`.
  pub(crate) const fn is_positioned(self) -> bool {
    !matches!(self, Self::Static)
  }

  /// Removed from normal flow.
  pub(crate) const fn is_out_of_flow(self) -> bool {
    matches!(self, Self::Absolute | Self::Fixed)
  }
}
