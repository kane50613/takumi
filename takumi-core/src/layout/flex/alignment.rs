//! How free space is handed out along the axes of a flex container.

use crate::{
  layout::{
    content_alignment::{ContentAlignment, ContentDistribution, ContentPosition},
    flex::layout::FlexLayoutAlgorithm,
    layout_style::LayoutStyle,
  },
  layout_unit::LayoutUnit,
  style::{AlignItems, Direction},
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

impl ContentAlignment {
  /// Blink's `InitialContentPositionOffset`: where the first of `count` items or lines starts.
  pub(super) fn initial_offset(
    self,
    free_space: LayoutUnit,
    count: usize,
    is_reverse: bool,
  ) -> LayoutUnit {
    let has_space = free_space > LayoutUnit::ZERO;
    let flow_start = if is_reverse {
      free_space
    } else {
      LayoutUnit::ZERO
    };

    match self.distribution {
      ContentDistribution::SpaceBetween if has_space && count > 1 => return LayoutUnit::ZERO,
      ContentDistribution::SpaceBetween | ContentDistribution::Stretch => return flow_start,
      ContentDistribution::SpaceAround if has_space && count > 0 => {
        return free_space / (2 * count as i32);
      }
      ContentDistribution::SpaceEvenly if has_space && count > 0 => {
        return free_space / (count as i32 + 1);
      }
      ContentDistribution::SpaceAround | ContentDistribution::SpaceEvenly => {
        return (free_space / 2).clamp_negative_to_zero();
      }
      ContentDistribution::Default => {}
    }
    if !has_space && self.is_safe() {
      return LayoutUnit::ZERO;
    }

    match self.position {
      ContentPosition::Center => free_space / 2,
      ContentPosition::Start => LayoutUnit::ZERO,
      ContentPosition::End => free_space,
      ContentPosition::FlowEnd => free_space - flow_start,
      ContentPosition::FlowStart | ContentPosition::Normal => flow_start,
    }
  }

  /// Blink's `ContentDistributionSpace`: the space after each of `count` items or lines.
  pub(super) fn space_between(self, free_space: LayoutUnit, count: usize) -> Shares {
    if free_space <= LayoutUnit::ZERO || count <= 1 {
      return Shares::default();
    }

    match self.distribution {
      ContentDistribution::Default | ContentDistribution::Stretch => Shares::default(),
      ContentDistribution::SpaceBetween => Shares::new(free_space, count - 1),
      ContentDistribution::SpaceEvenly => Shares::new(free_space, count + 1),
      ContentDistribution::SpaceAround => Shares::new(free_space, count),
    }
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
    let at_start = |is_start: bool| {
      if is_start {
        ItemPosition::FlowStart
      } else {
        ItemPosition::FlowEnd
      }
    };
    let is_reversed = self.is_wrap_reverse && !self.is_webkit_box;
    // The cross axis is the block axis of a row, and the inline axis of a column.
    let is_flipped = self.is_column && style.direction != self.frame.space.direction;

    match self.align_self(style) {
      AlignItems::Start | AlignItems::SafeStart => ItemPosition::FlowStart,
      AlignItems::End | AlignItems::SafeEnd => ItemPosition::FlowEnd,
      AlignItems::FlexStart | AlignItems::SafeFlexStart => at_start(!is_reversed),
      AlignItems::FlexEnd | AlignItems::SafeFlexEnd => at_start(is_reversed),
      AlignItems::Center | AlignItems::SafeCenter => ItemPosition::Center,
      AlignItems::Baseline => ItemPosition::Baseline,
      AlignItems::SelfStart | AlignItems::SafeSelfStart if !self.is_webkit_box => {
        at_start(!is_flipped)
      }
      AlignItems::SelfEnd | AlignItems::SafeSelfEnd if !self.is_webkit_box => at_start(is_flipped),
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
    !self.is_webkit_box
      && matches!(
        self.align_self(style),
        AlignItems::SafeStart
          | AlignItems::SafeEnd
          | AlignItems::SafeFlexStart
          | AlignItems::SafeFlexEnd
          | AlignItems::SafeSelfStart
          | AlignItems::SafeSelfEnd
          | AlignItems::SafeCenter
      )
  }
}
