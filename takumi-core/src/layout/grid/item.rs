//! A grid's items: how each aligns in its area, and the tracks it spans.
//!
//! Follows Blink's [`GridItemData`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/grid/grid_item.cc)
//! under the notice in LICENSE-CHROMIUM.

use std::ops::{Index, IndexMut};

use super::{
  Axes, Axis,
  lines::GridSpan,
  tracks::{GridTracks, TrackProperties},
};
use crate::{
  geometry::NodeId,
  layout::{constraint_space::AutoSizeBehavior, layout_style::LayoutStyle},
  layout_unit::LayoutUnit,
  style::AlignItems,
};

/// Blink's `AxisEdge`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AxisEdge {
  Start,
  Center,
  End,
  FirstBaseline,
}

impl AxisEdge {
  /// Where a box `free_space` smaller than its container sits in it.
  pub(super) fn offset(self, free_space: LayoutUnit) -> LayoutUnit {
    match self {
      Self::Start | Self::FirstBaseline => LayoutUnit::ZERO,
      Self::Center => free_space / 2,
      Self::End => free_space,
    }
  }
}

/// How an item aligns in one axis, from Blink's `AxisEdgeFromItemPosition`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Alignment {
  pub(super) edge: AxisEdge,
  pub(super) auto_behavior: AutoSizeBehavior,
  pub(super) is_overflow_safe: bool,
}

impl Alignment {
  /// A box styled `style` in the grid styled `grid`.
  pub(super) fn new(
    axis: Axis,
    style: &LayoutStyle,
    grid: &LayoutStyle,
    is_replaced: bool,
    is_subgridded: bool,
  ) -> Self {
    // A subgridded axis stretches to its area from the start.
    if is_subgridded {
      return Self {
        edge: AxisEdge::Start,
        auto_behavior: AutoSizeBehavior::StretchImplicit,
        is_overflow_safe: true,
      };
    }

    let (own, inherited, margins) = match axis {
      Axis::Columns => (
        style.justify_self,
        grid.justify_items,
        grid
          .direction
          .inline_sides(&style.margin.left, &style.margin.right),
      ),
      Axis::Rows => (
        style.align_self,
        grid.align_items,
        (&style.margin.top, &style.margin.bottom),
      ),
    };
    let value = if own == AlignItems::Normal {
      inherited
    } else {
      own
    };

    if !style.is_out_of_flow() {
      let edge = match (margins.0.is_auto(), margins.1.is_auto()) {
        (true, true) => Some(AxisEdge::Center),
        (true, false) => Some(AxisEdge::End),
        (false, true) => Some(AxisEdge::Start),
        (false, false) => None,
      };

      if let Some(edge) = edge {
        return Self {
          edge,
          auto_behavior: AutoSizeBehavior::FitContent,
          is_overflow_safe: true,
        };
      }
    }

    // An item's own block axis is its grid's. Its inline axis may run the other way.
    let flips = axis == Axis::Columns && style.direction != grid.direction;
    let (edge, is_overflow_safe) = match value {
      AlignItems::Normal | AlignItems::Stretch | AlignItems::Start | AlignItems::FlexStart => {
        (AxisEdge::Start, false)
      }
      AlignItems::SafeStart | AlignItems::SafeFlexStart => (AxisEdge::Start, true),
      AlignItems::End | AlignItems::FlexEnd => (AxisEdge::End, false),
      AlignItems::SafeEnd | AlignItems::SafeFlexEnd => (AxisEdge::End, true),
      AlignItems::Center => (AxisEdge::Center, false),
      AlignItems::SafeCenter => (AxisEdge::Center, true),
      AlignItems::Baseline => (AxisEdge::FirstBaseline, false),
      AlignItems::SelfStart if !flips => (AxisEdge::Start, false),
      AlignItems::SelfEnd if flips => (AxisEdge::Start, false),
      AlignItems::SelfStart | AlignItems::SelfEnd => (AxisEdge::End, false),
      AlignItems::SafeSelfStart if !flips => (AxisEdge::Start, true),
      AlignItems::SafeSelfEnd if flips => (AxisEdge::Start, true),
      AlignItems::SafeSelfStart | AlignItems::SafeSelfEnd => (AxisEdge::End, true),
    };

    Self {
      edge,
      auto_behavior: match value {
        AlignItems::Stretch => AutoSizeBehavior::StretchExplicit,
        AlignItems::Normal if !is_replaced => AutoSizeBehavior::StretchImplicit,
        _ => AutoSizeBehavior::FitContent,
      },
      is_overflow_safe,
    }
  }
}

/// The axes in which a box styled `style` subgrids the grid around it. A grid that is forced to
/// establish an independent formatting context does in none.
/// <https://drafts.csswg.org/css-grid-2/#subgrid-listing>
pub(super) fn subgridded_axes(style: &LayoutStyle, is_replaced: bool) -> Axes<bool> {
  let grid = style
    .grid
    .as_deref()
    .filter(|_| style.display.is_grid() && !is_replaced && !style.applies_layout_containment());

  Axes::of(|axis| grid.is_some_and(|grid| grid.axes[axis].template.list.is_subgridded))
}

/// What an item is in one axis.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct ItemAxis {
  pub(super) span: GridSpan,
  alignment: Alignment,
  /// Whether the item asks for its baseline and cannot take part in aligning it.
  falls_back: bool,
  pub(super) is_subgridded: bool,
  /// Whether the grid sizes its tracks by this item.
  pub(super) is_sized: bool,
  /// Whether the grid sizes its tracks by the items of this subgrid instead.
  pub(super) sizes_items: bool,
  /// What the tracks the item spans are.
  pub(super) properties: TrackProperties,
  /// The first set the item spans, and the one after the last.
  pub(super) sets: (usize, usize),
}

impl ItemAxis {
  /// The edge a baseline-aligned item falls back to is the start, which overflows safely.
  pub(super) fn edge(&self) -> AxisEdge {
    if self.falls_back {
      AxisEdge::Start
    } else {
      self.alignment.edge
    }
  }

  pub(super) fn is_overflow_safe(&self) -> bool {
    self.falls_back || self.alignment.is_overflow_safe
  }

  pub(super) fn auto_behavior(&self) -> AutoSizeBehavior {
    self.alignment.auto_behavior
  }

  pub(super) fn asks_for_baseline(&self) -> bool {
    self.alignment.edge == AxisEdge::FirstBaseline
  }

  pub(super) fn aligns_baseline(&self) -> bool {
    self.edge() == AxisEdge::FirstBaseline
  }

  pub(super) fn spans(&self, tracks: TrackProperties) -> bool {
    self.properties.intersects(tracks)
  }

  /// Blink's `CacheGridItemsProperties`: the sets of `tracks` the item spans, and what they are.
  pub(super) fn locate_in(&mut self, tracks: &GridTracks) {
    let ranges = tracks.ranges_of(self.span);

    self.sets = tracks.sets_of(ranges.clone());
    self.properties = tracks.ranges[ranges]
      .iter()
      .fold(TrackProperties::empty(), |all, range| {
        all | range.properties
      });
  }
}

/// Where a sizing tree holds an item: the index of its grid, and its own in it.
pub(super) type ItemPlace = (usize, usize);

/// Blink's `GridItemData`.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct GridItem {
  pub(super) node: NodeId,
  axes: Axes<ItemAxis>,
  pub(super) is_scroll_container: bool,
  /// Whether its inline axis runs against that of the grid that sizes it.
  pub(super) is_reversed: bool,
  pub(super) depends_on_block_size: bool,
  /// The item of a subgrid this one stands for in a grid around it.
  pub(super) stands_for: Option<ItemPlace>,
  /// The index of a subgrid in the sizing tree.
  pub(super) subgrid_index: usize,
}

impl Index<Axis> for GridItem {
  type Output = ItemAxis;

  fn index(&self, axis: Axis) -> &ItemAxis {
    &self.axes[axis]
  }
}

impl IndexMut<Axis> for GridItem {
  fn index_mut(&mut self, axis: Axis) -> &mut ItemAxis {
    &mut self.axes[axis]
  }
}

impl GridItem {
  /// The box `node` styled `style` in the grid styled `grid`, which sizes its own tracks in the
  /// `standalone` axes.
  pub(super) fn new(
    node: NodeId,
    style: &LayoutStyle,
    grid: &LayoutStyle,
    is_replaced: bool,
    standalone: Axes<bool>,
  ) -> Self {
    let subgridded = subgridded_axes(style, is_replaced);

    Self {
      node,
      axes: Axes::of(|axis| ItemAxis {
        span: GridSpan::default(),
        alignment: Alignment::new(axis, style, grid, is_replaced, subgridded[axis]),
        falls_back: false,
        is_subgridded: subgridded[axis],
        // A subgrid acts as if it were empty in the axes it subgrids, its items sizing the tracks.
        // <https://drafts.csswg.org/css-grid-2/#subgrid-size-contribution>
        is_sized: standalone[axis] && !subgridded[axis],
        sizes_items: standalone[axis] && subgridded[axis],
        properties: TrackProperties::empty(),
        sets: (0, 0),
      }),
      is_scroll_container: style.is_scroll_container(),
      is_reversed: style.direction != grid.direction,
      depends_on_block_size: false,
      stands_for: None,
      subgrid_index: 0,
    }
  }

  /// This item of `subgrid`, at `place` in the sizing tree, as an item of the grid around it, whose
  /// inline axis it runs against when `is_reversed`.
  pub(super) fn in_parent_grid(&self, subgrid: &Self, place: ItemPlace, is_reversed: bool) -> Self {
    let mut item = Self {
      stands_for: Some(place),
      is_reversed,
      ..self.clone()
    };

    for axis in Axis::BOTH {
      let (own, outer) = (&mut item.axes[axis], &subgrid[axis]);

      own.is_sized = outer.sizes_items && !own.is_subgridded;
      own.sizes_items = outer.sizes_items && own.is_subgridded;
      if !outer.sizes_items {
        continue;
      }
      // Blink's `AdjustSubgriddedItemSpan`.
      if subgrid.runs_against(axis) {
        let size = outer.span.size() as i32;

        own.span = GridSpan::definite(size - own.span.end, size - own.span.start);
      }
      own.span = own.span.moved_by(outer.span.start);
    }
    item
  }

  pub(super) fn is_subgrid(&self) -> bool {
    self.axes.columns.is_subgridded || self.axes.rows.is_subgridded
  }

  /// Blink's `IsOppositeDirectionInRootGrid`.
  pub(super) fn runs_against(&self, axis: Axis) -> bool {
    axis == Axis::Columns && self.is_reversed
  }

  /// Blink's `MustCachePlacementIndices`: whether its span is in the lines of the grid's tracks.
  pub(super) fn is_in_tracks(&self, axis: Axis) -> bool {
    self.stands_for.is_none() || self.axes[axis].is_sized || self.axes[axis].sizes_items
  }

  /// Blink's `SetAlignmentFallback`: a baseline-aligned item that cannot take part in baseline
  /// alignment aligns to the edge of its baseline-sharing group.
  pub(super) fn set_alignment_fallback(
    &mut self,
    axis: Axis,
    style: &LayoutStyle,
    has_synthesized_baseline: bool,
  ) {
    let sizes = match axis {
      Axis::Columns => [
        &style.size.width,
        &style.min_size.width,
        &style.max_size.width,
      ],
      Axis::Rows => [
        &style.size.height,
        &style.min_size.height,
        &style.max_size.height,
      ],
    };
    let axis = &mut self.axes[axis];

    axis.falls_back = axis.asks_for_baseline()
      && has_synthesized_baseline
      && axis.spans(TrackProperties::INTRINSIC | TrackProperties::FLEXIBLE)
      && sizes.iter().any(|size| size.has_percent_or_stretch());
  }
}

/// Blink's `GridItems`: a grid's `own` items first, then the items of its subgrids it sizes.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct GridItems {
  pub(super) all: Vec<GridItem>,
  own_count: usize,
}

impl GridItems {
  pub(super) fn new(own: Vec<GridItem>) -> Self {
    Self {
      own_count: own.len(),
      all: own,
    }
  }

  pub(super) fn own(&self) -> &[GridItem] {
    &self.all[..self.own_count]
  }

  pub(super) fn own_mut(&mut self) -> &mut [GridItem] {
    &mut self.all[..self.own_count]
  }

  pub(super) fn locate_in(&mut self, tracks: &GridTracks, axis: Axis) {
    for item in self.all.iter_mut().filter(|item| item.is_in_tracks(axis)) {
      item[axis].locate_in(tracks);
    }
  }
}
