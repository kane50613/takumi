//! How a grid breaks over pages, as Blink's
//! [`GridLayoutAlgorithm`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/grid/grid_layout_algorithm.cc)
//! and [`GridBreakTokenData`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/grid/grid_break_token_data.h)
//! have it: the first page lays the grid out in one piece, and each page lays out from that the
//! items that start on it.
//!
//! Follows Blink under the notice in LICENSE-CHROMIUM.

use std::{mem::take, rc::Rc};

use super::{
  Axis, GridLayoutAlgorithm, baselines::GridBaselines, item::GridItem, layout::SizedGrid,
  tracks::TrackProperties,
};
use crate::{
  geometry::Point,
  layout::{
    break_token::BreakToken,
    break_token_algorithm_data::BreakTokenAlgorithmData,
    fragmentation_layout_input::ChildBreakToken,
    fragmentation_utils::{
      calculate_break_appeal_before, is_avoid_break_value, is_forced_break_value,
      join_fragmentainer_break_values, move_past_breakpoint_without_builder,
    },
    frame::LayoutFrame,
    layout_result::{LayoutResult, LayoutStatus},
    logical_rect::LogicalOffset,
  },
  layout_unit::LayoutUnit,
  style::{BoxDecorationBreak, BreakBetween},
};

/// Blink's `GridItemPlacementData`: where an item sits in the grid laid out in one piece.
#[derive(Debug, Clone, Copy, PartialEq)]
struct ItemPlacement {
  offset: LogicalOffset,
  relative_offset: Point<LayoutUnit>,
  /// Whether its row grows when a break pushes its content down.
  grows_row: bool,
}

/// What the pages of a grid know of the ones before.
#[derive(Clone, Default, PartialEq)]
pub(super) struct GridPages {
  /// Blink's `offset_in_stitched_container`: where this page starts in the grid.
  start: LayoutUnit,
  /// How much of the grid this page takes.
  size: LayoutUnit,
  items: Vec<ItemPlacement>,
  /// How far breaks moved each row and those after it.
  row_shifts: Vec<LayoutUnit>,
  /// The break values before each row and after the last.
  row_breaks: Vec<BreakBetween>,
}

/// Blink's `GridBreakTokenData`.
#[derive(Clone, PartialEq)]
pub(crate) struct GridBreakTokenData {
  grid: SizedGrid,
  pages: GridPages,
}

/// The items laid out on a page, and what they ask of its rows.
#[derive(Default)]
struct Page {
  placed: Vec<(usize, ChildBreakToken, LayoutUnit, Rc<LayoutResult>)>,
  baselines: GridBaselines,
  /// The row that grows, and by how much.
  growing_row: Option<(usize, LayoutUnit)>,
  /// The earliest row to break before.
  breakpoint: Option<usize>,
  max_block_end: LayoutUnit,
  has_subsequent_children: bool,
}

impl Page {
  fn break_before(&mut self, row: usize) {
    self.breakpoint = Some(
      self
        .breakpoint
        .map_or(row, |breakpoint| breakpoint.min(row)),
    );
  }
}

impl GridLayoutAlgorithm<'_, '_> {
  /// The grid laid out in one piece, by this page or an earlier one, and the items of this page
  /// placed.
  pub(super) fn lay_out_page(&mut self) -> (SizedGrid, GridBaselines) {
    if let Some(BreakTokenAlgorithmData::Grid(data)) = self.frame.resumed_data() {
      let GridBreakTokenData { mut grid, pages } = data.as_ref().clone();
      let is_at_block_end = LayoutFrame::is_child_at_block_end(&self.frame.input.break_token);

      self.pages = pages;
      // A cloned fragment repeats the border and padding the grid laid out in one piece once.
      if self.frame.style.breaks.box_decoration_break == BoxDecorationBreak::Clone
        && !is_at_block_end
      {
        grid.intrinsic_block_size += self.frame.builder.border_padding.block_sum();
      }

      let baselines = self.place_page(&mut grid);

      return (grid, baselines);
    }

    let mut grid = self.size();
    let set_count = grid.geometry.data.rows.tracks.set_count();

    if self.frame.space.should_propagate_child_break_values() {
      self.pages.row_breaks = vec![BreakBetween::Auto; set_count + 1];
    }
    self.pages.row_shifts = vec![LayoutUnit::ZERO; set_count + 1];

    let mut baselines = self.place_items(&grid);

    if self.frame.involved_in_block_fragmentation() {
      baselines = self.place_page(&mut grid);
    }
    (grid, baselines)
  }

  /// Joins the break values of `item` laid out as `result` into those around its rows, and keeps
  /// where it sits for the pages: whether the grid breaks, and so does not place it now.
  pub(super) fn keep_placement(
    &mut self,
    item: &GridItem,
    result: &LayoutResult,
    offset: LogicalOffset,
    relative_offset: Point<LayoutUnit>,
  ) -> bool {
    if !self.pages.row_breaks.is_empty() {
      let breaks = &self.frame.tree.layout_style(item.node).breaks;
      let info = &result.break_info;
      let (begin, end) = item[Axis::Rows].sets;

      for (row, own, inner) in [
        (begin, breaks.break_before, info.initial_break_before),
        (end, breaks.break_after, info.final_break_after),
      ] {
        let value = &mut self.pages.row_breaks[row];

        *value = join_fragmentainer_break_values(
          *value,
          join_fragmentainer_break_values(own, inner.unwrap_or_default()),
        );
      }
    }
    if !self.frame.involved_in_block_fragmentation() {
      return false;
    }
    self.pages.items.push(ItemPlacement {
      offset,
      relative_offset,
      grows_row: self.grows_row(item),
    });
    true
  }

  /// Blink's `MinBlockSizeShouldEncompassIntrinsicSize` for a grid item.
  fn grows_row(&self, item: &GridItem) -> bool {
    let tree = &self.frame.tree;
    let style = tree.layout_style(item.node);
    let rows = &item[Axis::Rows];
    let container = &self.frame.style.size.height;

    !tree.is_monolithic(item.node)
      && (style.size.height.is_auto()
        || style.size.height.is_content_or_intrinsic()
        || style.breaks.box_decoration_break == BoxDecorationBreak::Clone)
      && rows.span.size() == 1
      && (!rows.spans(TrackProperties::FIXED_MAXIMUM) || rows.spans(TrackProperties::INTRINSIC))
      && (!rows.spans(TrackProperties::FIXED_MINIMUM)
        || container.is_auto()
        || container.is_content_or_intrinsic())
      && !tree
        .render_node(item.node)
        .has_descendant_that_depends_on_percentage_block_size()
  }

  /// Blink's `PlaceGridItemsForFragmentation`: the items of this page placed, rows of `grid` grown
  /// to fit them and moved past a break.
  fn place_page(&mut self, grid: &mut SizedGrid) -> GridBaselines {
    let mut space_left = self.frame.fragmentainer_space_left();
    let cloned_start = if space_left.is_some() {
      self.frame.builder.cloned_block_start_decoration()
    } else {
      LayoutUnit::ZERO
    };

    if let Some(space) = &mut space_left {
      *space -= cloned_start;
    }

    let mut grown_row = None;
    let mut page = self.lay_out_items(grid, space_left, cloned_start, grown_row);

    // Blink's `ExpandRow`: a row grows to fit an item that ends lower, and the items lay out again.
    while let Some((row, growth)) = page
      .growing_row
      .filter(|&(_, growth)| growth > LayoutUnit::ZERO)
    {
      grid.intrinsic_block_size += growth;
      self.move_items(grid, row + 1, growth);
      Rc::make_mut(&mut grid.geometry)
        .data
        .rows
        .tracks
        .move_sets(row + 1, growth);
      grown_row = Some(row);
      page = self.lay_out_items(grid, space_left, cloned_start, grown_row);
    }

    // Blink's `ShiftBreakpointIntoNextFragmentainer`: the row the page breaks before moves to the
    // start of the next one.
    let breakpoint = page.breakpoint.map(|row| (row, self.row_offset(grid, row)));

    match (breakpoint, &mut space_left) {
      (Some((_, offset)), space @ None) => {
        *space = Some(offset);
        page = self.lay_out_items(grid, space_left, cloned_start, grown_row);
      }
      (Some((row, offset)), Some(space)) if *space > offset => {
        let shift = *space - offset;

        grid.intrinsic_block_size += shift;
        self.move_items(grid, row, shift);
        for row_shift in &mut self.pages.row_shifts[row..] {
          *row_shift += shift;
        }
        page = self.lay_out_items(grid, space_left, cloned_start, grown_row);
      }
      (_, Some(space)) => *space = (*space).max(page.max_block_end - cloned_start),
      (None, None) => {}
    }

    self.frame.builder.has_subsequent_children |= page.has_subsequent_children;
    self.pages.size = space_left.unwrap_or_default();
    for (index, token, block_offset, result) in take(&mut page.placed) {
      let placement = self.pages.items[index];
      let offset = LogicalOffset::new(placement.offset.inline_offset, block_offset);

      self.frame.place_moved(
        grid.items.own()[index].node,
        &token,
        offset.to_physical(
          self.direction(),
          self.inline_size.unwrap_or_default(),
          result.size.inline_size,
        ),
        placement.relative_offset,
        result,
      );
    }
    page.baselines
  }

  /// Where `row` starts on this page.
  fn row_offset(&self, grid: &SizedGrid, row: usize) -> LayoutUnit {
    grid.geometry.data.rows.tracks.set_offset(row) + self.pages.row_shifts[row] - self.pages.start
  }

  /// Blink's `AdjustItemOffsets`: the items from `row` on move by `delta`.
  fn move_items(&mut self, grid: &SizedGrid, row: usize, delta: LayoutUnit) {
    for (placement, item) in self.pages.items.iter_mut().zip(grid.items.own()) {
      if item[Axis::Rows].sets.0 >= row {
        placement.offset.block_offset += delta;
      }
    }
  }

  /// Blink's `PlaceItems` in `PlaceGridItemsForFragmentation`: each item that starts on this page
  /// laid out at its place. No row up to `grown_row` grows again.
  fn lay_out_items(
    &mut self,
    grid: &SizedGrid,
    space_left: Option<LayoutUnit>,
    cloned_start: LayoutUnit,
    grown_row: Option<usize>,
  ) -> Page {
    let mut page = Page::default();
    let (space, start) = (self.frame.space, self.pages.start);
    let capacity = self.capacity();
    let is_resuming = self.frame.is_resuming();
    let own_token = self
      .frame
      .tree
      .without_out_of_flow_tokens(self.frame.input.break_token.as_ref());
    let mut tokens = own_token
      .as_deref()
      .map_or(&[][..], |token| &token.child_break_tokens)
      .iter()
      .peekable();

    for (index, (item, subtree)) in grid.items().enumerate() {
      let placement = self.pages.items[index];
      let row = item[Axis::Rows].sets.0;
      let token: ChildBreakToken = tokens
        .next_if(|token| matches!(token, BreakToken::Block(token) if token.node == item.node))
        .and_then(|token| match token {
          BreakToken::Block(token) => Some(Rc::clone(token)),
          _ => None,
        });
      let consumed = LayoutFrame::consumed_by_child(&token);
      let offset = if consumed.is_some() {
        self.frame.builder.border_padding.block_start
      } else {
        placement.offset.block_offset - start + cloned_start
      };
      let (mut item_space, area) = self.item_space(item, &grid.geometry.data, None, subtree);
      let area_start = self.row_offset(grid, row);

      if let Some(consumed) = consumed.filter(|_| is_resuming) {
        let unavailable = start - (placement.offset.block_offset + consumed);

        for size in [
          &mut item_space.available_block_size,
          &mut item_space.percentage_resolution_block_size,
        ] {
          *size = size.map(|size| size - unavailable);
        }
      }
      self
        .frame
        .set_up_child_space(item.node, offset, &mut item_space);
      if placement.grows_row
        && let Some(fragmentation) = &mut item_space.block_fragmentation
      {
        fragmentation.min_block_size_should_encompass_intrinsic_size = true;
      }

      // An item that starts on a later page waits for it, and one an earlier page laid out whole is
      // done.
      if space_left.is_some_and(|space| area_start >= space) {
        page.has_subsequent_children = true;
        continue;
      }
      if area_start < LayoutUnit::ZERO && token.is_none() && is_resuming {
        continue;
      }

      let result = self.frame.lay_out_child(item.node, &item_space, &token);

      page.baselines.add(item, &result, offset);
      page.placed.push((index, token, offset, Rc::clone(&result)));

      if area_start > LayoutUnit::ZERO && page.breakpoint.is_none_or(|breakpoint| row < breakpoint)
      {
        let break_between = self.pages.row_breaks.get(row).copied().unwrap_or_default();

        if is_forced_break_value(space, break_between) {
          self.frame.builder.has_forced_break = true;
          page.break_before(row);
          continue;
        }
        self.frame.builder.previous_break_after = break_between;

        let style = self.frame.tree.layout_style(item.node);
        let builder = &self.frame.builder;
        let appeal = calculate_break_appeal_before(space, Some(style), &result, builder, true);

        if !move_past_breakpoint_without_builder(
          (capacity, space.min_break_appeal()),
          (item.node, style),
          &result,
          builder.fragmentainer_offset(true) + offset,
          appeal,
        ) {
          page.break_before(row);
          // A break before a row that avoids one goes before an earlier row that does not.
          if is_avoid_break_value(space, break_between)
            && let Some(row) = (0..row)
              .rev()
              .take_while(|&row| self.row_offset(grid, row) > LayoutUnit::ZERO)
              .find(|&row| self.pages.row_breaks.get(row) == Some(&BreakBetween::Auto))
          {
            page.break_before(row);
          }
          continue;
        }
      }

      let area_end = area_start + area.size.block_size;

      if placement.grows_row
        && page.growing_row.is_none_or(|(growing, _)| row <= growing)
        && grown_row.is_none_or(|grown| row > grown)
        && let Some(space) = space_left.filter(|&space| area_end <= space)
      {
        let growth = if result.break_info.break_token.is_some() {
          (space - area_end).add_epsilon()
        } else {
          result.size.block_size - area_end
        };
        let previous = page.growing_row.filter(|&(growing, _)| growing == row);

        page.growing_row = Some((
          row,
          growth.max(previous.map_or(LayoutUnit::ZERO, |(_, growth)| growth)),
        ));
      }
      page.max_block_end = page.max_block_end.max(offset + result.size.block_size);
    }
    page
  }

  fn capacity(&self) -> LayoutUnit {
    self
      .frame
      .builder
      .fragmentainer_capacity(true)
      .unwrap_or(LayoutUnit::MAX)
  }

  /// Whether an out-of-flow child at `offset` waits for a later page, the grid going on there.
  pub(super) fn starts_on_later_page(&self, offset: LayoutUnit) -> bool {
    self.frame.involved_in_block_fragmentation()
      && self.frame.should_break()
      && offset > self.capacity()
  }

  /// Ends the fragment of a grid `block_size` tall in one piece: its block size and its intrinsic
  /// one.
  pub(super) fn finish_page(
    &mut self,
    grid: &SizedGrid,
    block_size: LayoutUnit,
  ) -> Result<(LayoutUnit, LayoutUnit), LayoutStatus> {
    let builder = &mut self.frame.builder;

    if self.frame.space.should_propagate_child_break_values()
      && let [first, .., last] = self.pages.row_breaks[..]
    {
      builder.initial_break_before = Some(first);
      builder.previous_break_after = last;
    }

    let intrinsic_block_size = if builder.involved_in_block_fragmentation() {
      self.pages.size + builder.border_padding.block_end
    } else {
      grid.intrinsic_block_size
    };

    self
      .frame
      .finish_fragmentation(block_size, intrinsic_block_size)
  }

  /// Keeps `grid` in the break token for the next page to resume from.
  pub(super) fn keep_for_next_page(&mut self, grid: SizedGrid) {
    if self.frame.space.has_block_fragmentation() {
      let mut pages = take(&mut self.pages);

      pages.start += take(&mut pages.size);
      self.frame.builder.break_token_data =
        Some(BreakTokenAlgorithmData::Grid(Rc::new(GridBreakTokenData {
          grid,
          pages,
        })));
    }
  }
}
