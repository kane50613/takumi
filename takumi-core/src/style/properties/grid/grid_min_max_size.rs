use std::fmt;

use crate::style::{GridLength, ToCss, impl_computed_fields};

/// Represents a grid minmax()
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct GridMinMaxSize {
  /// The minimum size of the grid item
  pub min: GridLength,
  /// The maximum size of the grid item
  pub max: GridLength,
}

impl_computed_fields!(GridMinMaxSize => min, max);

impl ToCss for GridMinMaxSize {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    dest.write_str("minmax(")?;
    self.min.to_css(dest)?;
    dest.write_str(", ")?;
    self.max.to_css(dest)?;
    dest.write_str(")")
  }
}
