//! Blink's [`GridPlacement`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/grid/grid_placement.cc):
//! the areas of a grid's items, auto-placed where their style leaves them open, a subgrid's clamped
//! to its span in the parent grid.
//!
//! Follows Blink under the notice in LICENSE-CHROMIUM.

use std::{cmp::Reverse, collections::BinaryHeap, rc::Rc};

use rustc_hash::FxHashMap;

use super::{
  Axes, Axis, GridStyle,
  lines::{GridArea, GridLineResolver, GridSpan},
};
use crate::{layout::layout_style::LayoutStyle, sort_key::sort_by_key};

/// Blink's `GridPlacementData`: each item's area, and how far placement moved the lines.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct GridPlacementData {
  pub(super) lines: Rc<GridLineResolver>,
  pub(super) areas: Vec<GridArea>,
  pub(super) start_offset: Axes<usize>,
}

/// A point in the grid, its line in the major axis first.
type Position = (usize, usize);

#[derive(Clone, Copy)]
struct PlacedItem {
  start: Position,
  end: Position,
}

impl PlacedItem {
  fn end_on_previous_major_line(&self) -> Position {
    (self.end.0 - 1, self.end.1)
  }
}

/// Blink's `AutoPlacementCursor`.
#[derive(Default)]
struct Cursor {
  position: Position,
  /// The items over the current major line, the one ending first on top.
  overlapping: BinaryHeap<Reverse<(Position, usize)>>,
  stays_near_overlapping: bool,
  /// The position in the ordered list of the next placed item.
  next: usize,
}

impl Cursor {
  fn move_to_minor_line(&mut self, line: usize) {
    if line < self.position.1 {
      self.position.0 += 1;
    }
    self.position.1 = line;
  }

  fn move_to_next_major_line(&mut self, keeps_minor_line: bool) {
    self.position.0 += 1;
    if !self.stays_near_overlapping
      && let Some(Reverse((end, _))) = self.overlapping.peek()
    {
      self.position.0 = end.0;
    }
    if !keeps_minor_line {
      self.position.1 = 0;
    }
    self.stays_near_overlapping = false;
  }
}

/// Blink's `GridPlacement`.
struct Placer {
  data: GridPlacementData,
  is_sparse: bool,
  major: Axis,
  minor: Axis,
  minor_end: usize,
  placed: Vec<PlacedItem>,
  /// The placed items by start position.
  ordered: Vec<usize>,
}

/// Blink's `RunAutoPlacementAlgorithm` for items styled `items`.
pub(super) fn place_items(
  style: &GridStyle,
  lines: Rc<GridLineResolver>,
  items: &[&LayoutStyle],
) -> GridPlacementData {
  let major = if style.fills_columns {
    Axis::Columns
  } else {
    Axis::Rows
  };
  let areas: Vec<_> = items
    .iter()
    .map(|style| Axes::of(|axis| lines.resolve(style, axis)))
    .collect();
  let start_offset = Axes::of(|axis| {
    let first = areas
      .iter()
      .map(|area: &GridArea| area[axis])
      .filter(|span| span.is_definite)
      .map(|span| span.start)
      .min();

    -first.unwrap_or(0).min(0) as usize
  });

  Placer {
    data: GridPlacementData {
      lines,
      areas,
      start_offset,
    },
    is_sparse: !style.is_dense,
    major,
    minor: major.opposite(),
    minor_end: 0,
    placed: Vec::new(),
    ordered: Vec::new(),
  }
  .place()
}

impl Placer {
  fn place(mut self) -> GridPlacementData {
    let (mut locked, mut open) = (Vec::new(), Vec::new());
    let (major, minor) = (self.major, self.minor);

    self.minor_end = self.explicit_minor_end();
    for (index, area) in self.data.areas.iter_mut().enumerate() {
      for axis in Axis::BOTH {
        if area[axis].is_definite {
          area[axis] = area[axis].moved_by(self.data.start_offset[axis] as i32);
        }
      }
      self.minor_end = self.minor_end.max(area[minor].end_line());
      if !area[major].is_definite {
        open.push(index);
      } else if !area[minor].is_definite {
        locked.push(index);
      } else {
        self.placed.push(PlacedItem {
          start: (area[major].start_line(), area[minor].start_line()),
          end: (area[major].end_line(), area[minor].end_line()),
        });
      }
    }
    self.clamp_minor_end();

    if !locked.is_empty() || !open.is_empty() {
      self.ordered = (0..self.placed.len()).collect();
      sort_by_key(&mut self.ordered, |&index| self.placed[index].start);
      self.place_locked(&locked);
      // Auto-placement places the remaining items against the clamped positions.
      self.clamp_to_subgrid();

      let mut cursor = Cursor::default();

      for index in open {
        let area = self.data.areas[index];

        if area[minor].is_definite {
          cursor.move_to_minor_line(area[minor].start_line());
        }
        self.place_at_cursor(index, &mut cursor);
        if !self.is_sparse {
          cursor = Cursor::default();
        }
      }
    }
    self.clamp_to_subgrid();
    self.data
  }

  fn explicit_minor_end(&self) -> usize {
    self.data.start_offset[self.minor] + self.data.lines.explicit_track_count(self.minor)
  }

  /// Blink's `ClampMinorMaxToSubgridArea`: intrinsic tracks don't overflow a subgrid.
  fn clamp_minor_end(&mut self) {
    if !self.data.lines.has_standalone_axis(self.minor) {
      self.minor_end = self.minor_end.min(self.explicit_minor_end());
    }
  }

  /// Blink's `ClampGridItemsToFitSubgridArea`: in a subgridded axis, the definite positions within
  /// the subgrid's explicit grid, which starts at line zero.
  fn clamp_to_subgrid(&mut self) {
    for axis in Axis::BOTH {
      let Some(size) = self.data.lines.subgrid_span_size(axis) else {
        continue;
      };
      let (size, offset) = (size as i32, self.data.start_offset[axis] as i32);

      for span in self.data.areas.iter_mut().map(|area| &mut area[axis]) {
        if span.is_definite {
          *span = GridSpan::definite(
            (span.start - offset).clamp(0, size - 1),
            (span.end - offset).clamp(1, size),
          );
        }
      }
      self.data.start_offset[axis] = 0;
    }
  }

  /// Blink's `PlaceGridItemsLockedToMajorAxis`.
  fn place_locked(&mut self, items: &[usize]) {
    let mut minor_lines: FxHashMap<usize, usize> = FxHashMap::default();

    for &index in items {
      let line = self.data.areas[index][self.major].start_line();
      let mut cursor = Cursor {
        position: (line, 0),
        ..Cursor::default()
      };

      if self.is_sparse
        && let Some(&minor_line) = minor_lines.get(&line)
      {
        cursor.move_to_minor_line(minor_line);
      }
      self.place_at_cursor(index, &mut cursor);

      let minor_end = self.data.areas[index][self.minor].end_line();

      minor_lines.insert(line, minor_end);
      self.minor_end = self.minor_end.max(minor_end);
      self.clamp_minor_end();
    }
  }

  /// Places the item in the first free area from `cursor` on, in the axes its style leaves open.
  fn place_at_cursor(&mut self, index: usize, cursor: &mut Cursor) {
    let (major, minor) = (self.major, self.minor);
    let mut area = self.data.areas[index];
    let mut size = (area[major].size(), area[minor].size());

    if !area[minor].is_definite {
      size.1 = size.1.min(self.minor_end);
    }
    self.move_cursor_to_fit(
      cursor,
      size,
      area[major].is_definite,
      area[minor].is_definite,
    );

    if !area[major].is_definite {
      area[major] = GridSpan::from_start(cursor.position.0, size.0);
    }
    if !area[minor].is_definite {
      area[minor] = GridSpan::from_start(cursor.position.1, size.1);
    }
    self.data.areas[index] = area;

    // Blink's `PlaceGridItemAtCursor`.
    cursor.next = cursor.next.min(self.ordered.len());
    self.ordered.insert(cursor.next, self.placed.len());
    self.placed.push(PlacedItem {
      start: (area[major].start_line(), area[minor].start_line()),
      end: (area[major].end_line(), area[minor].end_line()),
    });
    cursor.move_to_minor_line(area[minor].end_line());
    self.update_overlapping(cursor);
  }

  /// Blink's `UpdateItemsOverlappingMajorLine`.
  fn update_overlapping(&self, cursor: &mut Cursor) {
    while let Some(&Reverse((_, item))) = cursor.overlapping.peek() {
      let last = self.placed[item].end_on_previous_major_line();

      if cursor.position < last {
        break;
      }
      cursor.stays_near_overlapping |= cursor.position.0 == last.0;
      cursor.overlapping.pop();
    }
    while let Some(&item) = self.ordered.get(cursor.next) {
      let placed = self.placed[item];
      let last = placed.end_on_previous_major_line();

      if placed.start > cursor.position {
        break;
      }
      cursor.stays_near_overlapping |= cursor.position.0 <= last.0;
      if cursor.position < last {
        cursor.overlapping.push(Reverse((placed.end, item)));
      }
      cursor.next += 1;
    }
  }

  /// Blink's `MoveCursorToFitGridSpan`: `size` in the major and minor axis, either of which may be
  /// fixed to the line the cursor stands at.
  fn move_cursor_to_fit(
    &self,
    cursor: &mut Cursor,
    size: (usize, usize),
    is_major_fixed: bool,
    is_minor_fixed: bool,
  ) {
    let last_start = if is_major_fixed {
      self.minor_end
    } else {
      self.minor_end.saturating_sub(size.1)
    };
    let leaves_line = |cursor: &Cursor, line: usize| {
      line > last_start || (is_minor_fixed && line != cursor.position.1)
    };
    let fits = |cursor: &mut Cursor, line: usize| {
      if leaves_line(cursor, line) {
        cursor.move_to_next_major_line(is_minor_fixed);
        return false;
      }
      if cursor.position.1 == line {
        return true;
      }
      cursor.move_to_minor_line(line);
      false
    };

    if cursor.position.1 > last_start {
      cursor.move_to_next_major_line(is_minor_fixed);
    }
    loop {
      self.update_overlapping(cursor);

      let mut line = cursor.position.1;

      for Reverse((_, item)) in &cursor.overlapping {
        let placed = self.placed[*item];

        if line < placed.end.1 && placed.start.1 < line + size.1 {
          line = placed.end.1;
          if leaves_line(cursor, line) {
            break;
          }
        }
      }
      if !fits(cursor, line) {
        continue;
      }
      for &item in &self.ordered[cursor.next.min(self.ordered.len())..] {
        let placed = self.placed[item];

        if line < placed.end.1
          && cursor.position.0 < placed.end.0
          && placed.start.0 < cursor.position.0 + size.0
          && placed.start.1 < line + size.1
        {
          line = placed.end.1;
          if leaves_line(cursor, line) {
            break;
          }
        }
      }
      if fits(cursor, line) {
        break;
      }
    }
  }
}
