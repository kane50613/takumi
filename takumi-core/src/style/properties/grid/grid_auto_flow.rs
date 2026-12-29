use crate::style::values::grammar::css_value;

/// Represents the direction of the grid auto flow.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub enum GridDirection {
  /// The grid auto flow is in the row direction.
  #[default]
  Row,
  /// The grid auto flow is in the column direction.
  Column,
}

css_value! {
  /// `grid-auto-flow: [row | column] || dense`
  #[derive(Debug, Clone, Copy, PartialEq, Default)]
  #[non_exhaustive]
  pub struct GridAutoFlow {
    /// The direction of the grid auto flow.
    direction: GridDirection = ["row" => GridDirection::Row, "column" => GridDirection::Column],
    /// Whether the grid auto flow is dense.
    dense: bool = ["dense" => true],
  }
  Repeated
}

impl GridAutoFlow {
  /// The grid auto flow is in the row direction.
  pub const fn row() -> Self {
    Self {
      direction: GridDirection::Row,
      dense: false,
    }
  }

  /// The grid auto flow is in the column direction.
  pub const fn column() -> Self {
    Self {
      direction: GridDirection::Column,
      dense: false,
    }
  }

  /// The grid auto flow is dense.
  pub const fn dense(self) -> Self {
    Self {
      dense: true,
      ..self
    }
  }
}
