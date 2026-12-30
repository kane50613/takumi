//! The two axes of a grid.

use std::ops::{Index, IndexMut};

use crate::{layout::logical_rect::LogicalBoxStrut, layout_unit::LayoutUnit};

/// Blink's `GridTrackSizingDirection`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Axis {
  Columns,
  Rows,
}

impl Axis {
  pub(super) const BOTH: [Self; 2] = [Self::Columns, Self::Rows];

  pub(super) fn opposite(self) -> Self {
    match self {
      Self::Columns => Self::Rows,
      Self::Rows => Self::Columns,
    }
  }

  /// The start and end of `strut` in this axis.
  pub(super) fn edges(self, strut: LogicalBoxStrut) -> (LayoutUnit, LayoutUnit) {
    match self {
      Self::Columns => (strut.inline_start, strut.inline_end),
      Self::Rows => (strut.block_start, strut.block_end),
    }
  }

  pub(super) fn sum(self, strut: LogicalBoxStrut) -> LayoutUnit {
    let (start, end) = self.edges(strut);

    start + end
  }
}

/// One `T` for each axis.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Axes<T> {
  pub(super) columns: T,
  pub(super) rows: T,
}

impl<T> Axes<T> {
  pub(super) fn of(mut each: impl FnMut(Axis) -> T) -> Self {
    Self {
      columns: each(Axis::Columns),
      rows: each(Axis::Rows),
    }
  }
}

impl<T> Index<Axis> for Axes<T> {
  type Output = T;

  fn index(&self, axis: Axis) -> &T {
    match axis {
      Axis::Columns => &self.columns,
      Axis::Rows => &self.rows,
    }
  }
}

impl<T> IndexMut<Axis> for Axes<T> {
  fn index_mut(&mut self, axis: Axis) -> &mut T {
    match axis {
      Axis::Columns => &mut self.columns,
      Axis::Rows => &mut self.rows,
    }
  }
}
