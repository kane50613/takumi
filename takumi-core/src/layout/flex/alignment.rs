//! How free space is handed out along the axes of a flex container.

use crate::{
  layout::{alignment::Edge, flex::layout::FlexLayoutAlgorithm, layout_style::LayoutStyle},
  layout_unit::LayoutUnit,
  style::{AlignItems, Direction, JustifyContent},
};

/// Blink's `ItemPosition`, resolved for a flex item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ItemPosition {
  FlowStart,
  FlowEnd,
  Center,
  Stretch,
  Baseline,
}

/// The four sides of a box in the axes of its flex container, as Blink's `PhysicalToFlex` gives
/// them.
#[derive(Debug, Clone, Copy)]
pub(super) struct FlexSides<T> {
  pub(super) main_start: T,
  pub(super) main_end: T,
  pub(super) cross_start: T,
  pub(super) cross_end: T,
}

/// Blink's `LayoutUnitDiffuser`: a size in shares that differ by at most a layout unit.
#[derive(Debug, Default)]
pub(super) struct Shares {
  size: u64,
  count: u64,
  taken: u64,
}

impl Shares {
  pub(super) fn new(size: LayoutUnit, count: usize) -> Self {
    Self {
      size: size.raw_value().max(0) as u64,
      count: count as u64,
      taken: 0,
    }
  }

  /// Where the share `index` starts, rounded to the nearest layout unit.
  fn start(&self, index: u64) -> u64 {
    (2 * self.size * index + self.count) / (2 * self.count)
  }

  pub(super) fn next(&mut self) -> LayoutUnit {
    if self.taken == self.count {
      return LayoutUnit::ZERO;
    }
    self.taken += 1;
    LayoutUnit::from_raw_value((self.start(self.taken) - self.start(self.taken - 1)) as i32)
  }

  /// The size of the smallest share.
  #[cfg(feature = "fragmentation")]
  pub(super) fn base_size(&self) -> LayoutUnit {
    LayoutUnit::from_raw_value(self.size.checked_div(self.count).unwrap_or(0) as i32)
  }
}

impl ItemPosition {
  fn end_if(is_end: bool) -> Self {
    if is_end {
      Self::FlowEnd
    } else {
      Self::FlowStart
    }
  }

  /// The edge of the line it puts a child at. `wrap-reverse` moves the start of `stretch` to the
  /// end.
  pub(super) fn edge(self, is_wrap_reverse: bool) -> Edge {
    match self {
      Self::Center => Edge::Center,
      Self::Stretch => Edge::end_if(is_wrap_reverse),
      Self::FlowEnd => Edge::End,
      Self::FlowStart | Self::Baseline => Edge::Start,
    }
  }
}

impl JustifyContent {
  /// Blink's `InitialContentPositionOffset`: where the first of `count` items or lines starts.
  pub(super) fn initial_offset(
    self,
    free_space: LayoutUnit,
    count: usize,
    is_reverse: bool,
  ) -> LayoutUnit {
    let has_space = free_space > LayoutUnit::ZERO;
    let flow_start = Edge::end_if(is_reverse).offset(free_space);
    let (value, is_safe) = self.split_overflow();

    match value {
      Self::SpaceBetween if has_space && count > 1 => LayoutUnit::ZERO,
      Self::SpaceAround if has_space && count > 0 => free_space / (2 * count as i32),
      Self::SpaceEvenly if has_space && count > 0 => free_space / (count as i32 + 1),
      Self::SpaceAround | Self::SpaceEvenly => (free_space / 2).clamp_negative_to_zero(),
      _ if !has_space && is_safe == Some(true) => LayoutUnit::ZERO,
      Self::Center => free_space / 2,
      Self::Start => LayoutUnit::ZERO,
      Self::End => free_space,
      Self::FlexEnd | Self::FlowEnd => free_space - flow_start,
      _ => flow_start,
    }
  }

  /// Blink's `ContentDistributionSpace`: the space after each of `count` items or lines.
  pub(super) fn space_between(self, free_space: LayoutUnit, count: usize) -> Shares {
    let shares = match self {
      _ if free_space <= LayoutUnit::ZERO || count <= 1 => return Shares::default(),
      Self::SpaceBetween => count - 1,
      Self::SpaceEvenly => count + 1,
      Self::SpaceAround => count,
      _ => return Shares::default(),
    };

    Shares::new(free_space, shares)
  }
}

impl FlexLayoutAlgorithm<'_, '_> {
  /// The physical sides of a box in the container's axes.
  pub(super) fn sides<T: Copy>(&self, top: T, right: T, bottom: T, left: T) -> FlexSides<T> {
    let (inline_start, inline_end) = match self.frame.space.direction {
      Direction::Ltr => (left, right),
      Direction::Rtl => (right, left),
    };

    if self.is_column {
      FlexSides {
        main_start: top,
        main_end: bottom,
        cross_start: inline_start,
        cross_end: inline_end,
      }
    } else {
      FlexSides {
        main_start: inline_start,
        main_end: inline_end,
        cross_start: top,
        cross_end: bottom,
      }
    }
  }

  pub(super) fn auto_margins(&self, style: &LayoutStyle) -> FlexSides<bool> {
    let margin = &style.margin;

    self.sides(
      margin.top.is_auto(),
      margin.right.is_auto(),
      margin.bottom.is_auto(),
      margin.left.is_auto(),
    )
  }

  /// The alignment a child asks for, the container's where it asks for none.
  fn align_self(&self, style: &LayoutStyle) -> AlignItems {
    // `-box-align` reaches takumi as the container's `align-items`.
    if self.is_webkit_box || style.align_self == AlignItems::Normal {
      self.frame.style.align_items
    } else {
      style.align_self
    }
  }

  /// Blink's `ResolvedAlignSelf`, before the auto margins of an in-flow item.
  pub(super) fn item_position(&self, style: &LayoutStyle) -> ItemPosition {
    let is_reversed = self.is_wrap_reverse && !self.is_webkit_box;
    // The cross axis is the block axis of a row, and the inline axis of a column.
    let is_flipped = self.is_column && style.direction != self.frame.space.direction;

    match self.align_self(style).split_overflow().0 {
      AlignItems::Start => ItemPosition::FlowStart,
      AlignItems::End => ItemPosition::FlowEnd,
      AlignItems::FlexStart => ItemPosition::end_if(is_reversed),
      AlignItems::FlexEnd => ItemPosition::end_if(!is_reversed),
      AlignItems::Center => ItemPosition::Center,
      AlignItems::Baseline => ItemPosition::Baseline,
      AlignItems::SelfStart if !self.is_webkit_box => ItemPosition::end_if(is_flipped),
      AlignItems::SelfEnd if !self.is_webkit_box => ItemPosition::end_if(!is_flipped),
      _ => ItemPosition::Stretch,
    }
  }

  /// The position of an in-flow item, whose auto margins in the cross axis align it to the start.
  pub(super) fn in_flow_position(
    &self,
    style: &LayoutStyle,
    auto_margins: FlexSides<bool>,
  ) -> ItemPosition {
    if auto_margins.cross_start || auto_margins.cross_end {
      ItemPosition::FlowStart
    } else {
      self.item_position(style)
    }
  }

  /// Whether a child stays at the start of a line it overflows.
  pub(super) fn is_align_self_safe(&self, style: &LayoutStyle) -> bool {
    !self.is_webkit_box && self.align_self(style).split_overflow().1 == Some(true)
  }
}
