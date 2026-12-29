use crate::{
  layout::floats_utils::{Clear as PhysicalClear, Float as PhysicalFloat},
  style::{Direction, FromCssStr, impl_css_enum, tw::TailwindPropertyParser},
};

impl_css_enum! {
  /// Defines whether an element should be placed along the left or right side of its container.
  #[derive(Default, Debug, Clone, Copy, PartialEq)]
  #[non_exhaustive]
  pub enum Float {
    /// The element is not floated.
    #[default]
    None => "none",
    /// The element floats to the left.
    Left => "left",
    /// The element floats to the right.
    Right => "right",
    /// The element floats to the logical start side.
    InlineStart => "inline-start",
    /// The element floats to the logical end side.
    InlineEnd => "inline-end",
  }
}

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

impl_css_enum! {
  /// Defines whether an element must be moved below preceding floated elements.
  #[derive(Default, Debug, Clone, Copy, PartialEq)]
  #[non_exhaustive]
  pub enum Clear {
    /// The element is not moved down.
    #[default]
    None => "none",
    /// The element is moved below left-floated elements.
    Left => "left",
    /// The element is moved below right-floated elements.
    Right => "right",
    /// The element is moved below both left- and right-floated elements.
    Both => "both",
    /// The element is moved below logical start-floated elements.
    InlineStart => "inline-start",
    /// The element is moved below logical end-floated elements.
    InlineEnd => "inline-end",
  }
}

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

impl TailwindPropertyParser for Float {
  fn parse_tw(token: &str) -> Option<Self> {
    match token {
      "start" => Some(Float::InlineStart),
      "end" => Some(Float::InlineEnd),
      _ => Self::from_css_str(token).ok(),
    }
  }
}

impl TailwindPropertyParser for Clear {
  fn parse_tw(token: &str) -> Option<Self> {
    match token {
      "start" => Some(Clear::InlineStart),
      "end" => Some(Clear::InlineEnd),
      _ => Self::from_css_str(token).ok(),
    }
  }
}
