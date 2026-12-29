use crate::{
  layout::floats_utils::{Clear as PhysicalClear, Float as PhysicalFloat},
  style::{Direction, impl_css_enum},
};

/// Defines whether an element should be placed along the left or right side of its container.
#[derive(Default, Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum Float {
  /// The element is not floated.
  #[default]
  None,
  /// The element floats to the left.
  Left,
  /// The element floats to the right.
  Right,
  /// The element floats to the logical start side.
  InlineStart,
  /// The element floats to the logical end side.
  InlineEnd,
}

impl_css_enum!(
  Float,
  "none" => Float::None,
  "left" => Float::Left,
  "right" => Float::Right,
  "inline-start" => Float::InlineStart,
  "inline-end" => Float::InlineEnd,
);

impl Float {
  /// Resolves the floating direction based on the layout direction.
  pub(crate) fn resolve(self, direction: Direction) -> PhysicalFloat {
    let (start, end) = direction.inline_sides(PhysicalFloat::Left, PhysicalFloat::Right);

    match self {
      Self::None => PhysicalFloat::None,
      Self::Left => PhysicalFloat::Left,
      Self::Right => PhysicalFloat::Right,
      Self::InlineStart => start,
      Self::InlineEnd => end,
    }
  }
}

/// Defines whether an element must be moved below preceding floated elements.
#[derive(Default, Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum Clear {
  /// The element is not moved down.
  #[default]
  None,
  /// The element is moved below left-floated elements.
  Left,
  /// The element is moved below right-floated elements.
  Right,
  /// The element is moved below both left- and right-floated elements.
  Both,
  /// The element is moved below logical start-floated elements.
  InlineStart,
  /// The element is moved below logical end-floated elements.
  InlineEnd,
}

impl_css_enum!(
  Clear,
  "none" => Clear::None,
  "left" => Clear::Left,
  "right" => Clear::Right,
  "both" => Clear::Both,
  "inline-start" => Clear::InlineStart,
  "inline-end" => Clear::InlineEnd,
);

impl Clear {
  /// Resolves the clearing direction based on the layout direction.
  pub(crate) fn resolve(self, direction: Direction) -> PhysicalClear {
    let (start, end) = direction.inline_sides(PhysicalClear::Left, PhysicalClear::Right);

    match self {
      Self::None => PhysicalClear::None,
      Self::Left => PhysicalClear::Left,
      Self::Right => PhysicalClear::Right,
      Self::Both => PhysicalClear::Both,
      Self::InlineStart => start,
      Self::InlineEnd => end,
    }
  }
}
