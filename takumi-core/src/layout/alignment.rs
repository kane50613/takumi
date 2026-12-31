//! Which end of its free space a box or its content goes to, for every kind of layout.
//!
//! Follows Blink's [`block_layout_algorithm_utils`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/block_layout_algorithm_utils.cc)
//! for block containers and table cells.

use crate::{
  layout_unit::LayoutUnit,
  style::{AlignItems, ComputedStyle, JustifyContent, VerticalAlign, VerticalAlignKeyword},
};

/// An end of an axis, or its middle.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Edge {
  #[default]
  Start,
  Center,
  End,
}

impl Edge {
  /// The end when `is_end`, or else the start.
  pub(crate) fn end_if(is_end: bool) -> Self {
    if is_end { Self::End } else { Self::Start }
  }

  /// How far from the start of `size` it is.
  pub(crate) fn offset(self, size: LayoutUnit) -> LayoutUnit {
    match self {
      Self::Start => LayoutUnit::ZERO,
      Self::Center => size / 2,
      Self::End => size,
    }
  }

  /// The same edge seen from the other end.
  pub(crate) fn mirrored(self) -> Self {
    match self {
      Self::Start => Self::End,
      Self::Center => Self::Center,
      Self::End => Self::Start,
    }
  }
}

/// The edge a box or its content goes to, and whether it stays at the start when it does not fit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Alignment {
  pub(crate) edge: Edge,
  pub(crate) is_safe: bool,
}

impl Alignment {
  /// Aligns the in-flow content within a cell, or its baseline with the row.
  pub(crate) fn cell_content_offset(
    row: Option<LayoutUnit>,
    alignment: Option<Alignment>,
    free: LayoutUnit,
    baseline: Option<LayoutUnit>,
  ) -> LayoutUnit {
    if let Some(alignment) = alignment {
      return alignment.offset(free);
    }
    row
      .zip(baseline)
      .map_or(LayoutUnit::ZERO, |(row, cell)| row - cell)
  }

  pub(crate) fn safe(edge: Edge) -> Self {
    Self {
      edge,
      is_safe: true,
    }
  }

  pub(crate) fn offset(self, free_space: LayoutUnit) -> LayoutUnit {
    self.edge.offset(if self.is_safe {
      free_space.clamp_negative_to_zero()
    } else {
      free_space
    })
  }

  /// Blink's `ComputeContentAlignmentForBlock`.
  pub(crate) fn of_block_content(align_content: JustifyContent) -> Self {
    let (value, is_safe) = align_content.split_overflow();

    Self {
      edge: match value {
        JustifyContent::Center | JustifyContent::SpaceAround | JustifyContent::SpaceEvenly => {
          Edge::Center
        }
        JustifyContent::End | JustifyContent::FlexEnd | JustifyContent::FlowEnd => Edge::End,
        _ => Edge::Start,
      },
      is_safe: is_safe != Some(false),
    }
  }

  /// Blink's `ComputeContentAlignmentForTableCell`, `None` for a cell that aligns its baseline.
  pub(crate) fn of_table_cell_content(style: &ComputedStyle) -> Option<Self> {
    let align_content = style.misc_data.align_content;

    if align_content != JustifyContent::Normal {
      return Some(Self::of_block_content(align_content));
    }
    match style.base_data.vertical_align {
      VerticalAlign::Keyword(VerticalAlignKeyword::Top) => Some(Self::safe(Edge::Start)),
      VerticalAlign::Keyword(VerticalAlignKeyword::Middle) => Some(Self::safe(Edge::Center)),
      VerticalAlign::Keyword(VerticalAlignKeyword::Bottom) => Some(Self::safe(Edge::End)),
      _ => None,
    }
  }
}

impl AlignItems {
  /// Where it puts a box, whose own start is the container's end when it `is_flipped`.
  pub(crate) fn alignment(self, is_flipped: bool) -> Alignment {
    let (value, is_safe) = self.split_overflow();

    Alignment {
      edge: match value {
        Self::Center => Edge::Center,
        Self::End | Self::FlexEnd => Edge::End,
        Self::SelfStart => Edge::end_if(is_flipped),
        Self::SelfEnd => Edge::end_if(!is_flipped),
        _ => Edge::Start,
      },
      is_safe: is_safe == Some(true),
    }
  }
}
