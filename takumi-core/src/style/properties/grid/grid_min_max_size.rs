use std::fmt;

use crate::style::{ComputedValue, GridLength, Holds, SizingContext, ToCss};

/// Represents a grid minmax()
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct GridMinMaxSize {
  /// The minimum size of the grid item
  pub min: GridLength,
  /// The maximum size of the grid item
  pub max: GridLength,
}

impl ComputedValue for GridMinMaxSize {
  fn make_computed(&mut self, sizing: &SizingContext) {
    self.min.make_computed(sizing);
    self.max.make_computed(sizing);
  }

  fn list_bytes(&self, held: &mut Holds) -> usize {
    self.min.list_bytes(held) + self.max.list_bytes(held)
  }
}

impl ToCss for GridMinMaxSize {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    dest.write_str("minmax(")?;
    self.min.to_css(dest)?;
    dest.write_str(", ")?;
    self.max.to_css(dest)?;
    dest.write_str(")")
  }
}
