//! Blink's [`GridPlacement`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/grid/grid_placement.cc):
//! the areas of a grid's items, auto-placed where their style leaves them open, a subgrid's clamped
//! to its span in the parent grid.
//!
//! Follows Blink under the notice in LICENSE-CHROMIUM.

use std::{cmp::Reverse, collections::BinaryHeap, rc::Rc};

use rustc_hash::FxHashMap;
use smallvec::SmallVec;
#[cfg(test)]
use std::cell::Cell;

use super::{
  Axes, Axis, GridStyle,
  lines::{GridArea, GridLineResolver, GridSpan},
  style::GRID_MAX_TRACKS,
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

/// Free runs of minor tracks under the items crossing the current major span.
#[derive(Default)]
struct Tracks {
  covers: usize,
  prefix: usize,
  suffix: usize,
  longest: usize,
  halves: Option<Box<[Tracks; 2]>>,
}

impl Tracks {
  fn free(len: usize) -> Self {
    Self {
      prefix: len,
      suffix: len,
      longest: len,
      ..Self::default()
    }
  }

  fn cover(&mut self, len: usize, start: usize, end: usize, add: bool) {
    let mid = len / 2;
    if start == 0 && end == len {
      if add {
        self.covers += 1;
      } else {
        self.covers -= 1;
      }
    } else {
      let [left, right] = self
        .halves
        .get_or_insert_with(|| Box::new([Self::free(mid), Self::free(len - mid)]))
        .as_mut();
      if start < mid {
        left.cover(mid, start, end.min(mid), add);
      }
      if end > mid {
        right.cover(len - mid, start.saturating_sub(mid), end - mid, add);
      }
    }
    if self.covers != 0 {
      self.prefix = 0;
      self.suffix = 0;
      self.longest = 0;
    } else if let Some([left, right]) = self.halves.as_deref() {
      self.prefix = if left.prefix == mid {
        mid + right.prefix
      } else {
        left.prefix
      };
      self.suffix = if right.suffix == len - mid {
        len - mid + left.suffix
      } else {
        right.suffix
      };
      self.longest = left
        .longest
        .max(right.longest)
        .max(left.suffix + right.prefix);
    } else {
      *self = Self::free(len);
    }
  }

  fn first_fit(&self, len: usize, from: usize, span: usize) -> Option<usize> {
    if self.longest < span || from + span > len {
      return None;
    }
    if from + span <= self.prefix {
      return Some(from);
    }
    let [left, right] = self.halves.as_deref()?;
    let mid = len / 2;
    if let Some(line) = left.first_fit(mid, from, span) {
      return Some(line);
    }
    let line = from.max(mid - left.suffix);
    if line + span <= mid + right.prefix {
      return Some(line);
    }
    right
      .first_fit(len - mid, from.saturating_sub(mid), span)
      .map(|line| mid + line)
  }
}

/// Disjoint, sorted minor runs. A contiguous projection needs no allocation.
#[derive(Default)]
struct Runs(SmallVec<[Position; 1]>);

impl Runs {
  fn cover(&mut self, (mut start, mut end): Position) {
    let first = self.0.partition_point(|&(_, b)| b < start);
    let mut last = first;
    while let Some(&(a, b)) = self.0.get(last) {
      #[cfg(test)]
      WORK.update(|x| x + 1);
      if a > end {
        break;
      }
      start = start.min(a);
      end = end.max(b);
      last += 1;
    }
    if first == last {
      #[cfg(test)]
      WORK.update(|x| x + self.0.len() - first);
      self.0.insert(first, (start, end));
    } else {
      self.0[first] = (start, end);
      if last > first + 1 {
        #[cfg(test)]
        WORK.update(|x| x + self.0.len() - last);
        self.0.drain(first + 1..last);
      }
    }
  }
}

/// A query spanning the whole band sees every item touching it. A partial
/// query sees items covering the band plus the matching descendants.
#[derive(Default)]
struct Band {
  any: Runs,
  all: Runs,
}

#[cfg(test)]
thread_local! {
  static WORK: Cell<usize> = const { Cell::new(0) };
}

/// The minor runs covered between the major lines that items start or end at, in a tree of bands.
struct Bands {
  lines: Vec<usize>,
  nodes: Vec<Band>,
  path: Vec<(usize, bool)>,
}

impl Bands {
  fn open(mut lines: Vec<usize>) -> Self {
    lines.sort_unstable();
    lines.dedup();
    let n = if lines.is_empty() {
      0
    } else {
      (lines.len() - 1).next_power_of_two()
    };
    Self {
      lines,
      nodes: (0..2 * n).map(|_| Band::default()).collect(),
      path: Vec::new(),
    }
  }
  fn select(&mut self, (start, end): Position) {
    if self.nodes.is_empty() {
      return;
    }
    self.path.clear();
    self.visit(1, 0, self.nodes.len() / 2, start, end);
  }
  fn visit(&mut self, i: usize, lo: usize, hi: usize, start: usize, end: usize) {
    let full = start <= self.lines[lo] && self.lines.get(hi).is_some_and(|&x| x <= end);
    self.path.push((i, full));
    if full {
      return;
    }
    let mid = (lo + hi) / 2;
    if self.lines.get(mid).is_none_or(|&x| start < x) {
      self.visit(i * 2, lo, mid, start, end);
    }
    if self.lines.get(mid).is_some_and(|&x| x < end) {
      self.visit(i * 2 + 1, mid, hi, start, end);
    }
  }
  fn cover(&mut self, cols: Position) {
    for &(i, full) in &self.path {
      #[cfg(test)]
      WORK.update(|x| x + 1);
      self.nodes[i].any.cover(cols);
      if full && i < self.nodes.len() / 2 {
        self.nodes[i].all.cover(cols);
      }
    }
  }
  fn first_fit(&self, mut from: usize, size: usize) -> usize {
    let mut queue = BinaryHeap::new();
    for &(i, full) in &self.path {
      let node = &self.nodes[i];
      let runs = if full { &node.any } else { &node.all };
      let next = runs.0.partition_point(|&(_, end)| end <= from);
      if let Some(&(start, _)) = runs.0.get(next) {
        queue.push(Reverse((start, i, full, next)));
      }
    }
    while let Some(Reverse((start, i, full, next))) = queue.pop() {
      #[cfg(test)]
      WORK.update(|x| x + 1);
      if start >= from + size {
        break;
      }
      let node = &self.nodes[i];
      let runs = if full { &node.any } else { &node.all };
      from = from.max(runs.0[next].1);
      if let Some(&(start, _)) = runs.0.get(next + 1) {
        queue.push(Reverse((start, i, full, next + 1)));
      }
    }
    from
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
      self.order_placed();
      if locked.is_empty() || !self.data.lines.has_standalone_axis(minor) {
        self.place_locked(&locked);
      } else if locked
        .iter()
        .all(|&index| self.data.areas[index][major].size() == 1)
      {
        self.place_by_line(&mut locked, !open.is_empty());
      } else {
        self.place_spanning(&locked, !open.is_empty());
      }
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

  /// Single-track items on different major lines are independent. Within a line,
  /// source order decides which item gets the first gap.
  fn place_by_line(&mut self, items: &mut [usize], has_open: bool) {
    let (major, minor) = (self.major, self.minor);
    sort_by_key(items, |&index| self.data.areas[index][major].start);
    let width = items.iter().fold(self.minor_end, |width, &index| {
      (width + self.data.areas[index][minor].size()).min(GRID_MAX_TRACKS)
    });
    let mut tracks = Tracks::free(width);
    let mut active = BinaryHeap::new();
    let mut next = 0;
    let mut from = 0;
    for (i, &index) in items.iter().enumerate() {
      let line = self.data.areas[index][major].start_line();
      while let Some(&Reverse((end, start, stop))) = active.peek() {
        if end > line {
          break;
        }
        active.pop();
        tracks.cover(width, start, stop, false);
      }
      while let Some(&index) = self.ordered.get(next) {
        let item = self.placed[index];
        if item.start.0 > line {
          break;
        }
        next += 1;
        if item.end.0 > line {
          tracks.cover(width, item.start.1, item.end.1, true);
          active.push(Reverse((item.end.0, item.start.1, item.end.1)));
        }
      }

      let span = &mut self.data.areas[index][minor];
      let size = span.size();
      let start = tracks.first_fit(width, from, size).unwrap_or(width);
      *span = GridSpan::from_start(start, size);
      let end = span.end_line();
      self.minor_end = self.minor_end.max(end);
      if has_open {
        self.placed.push(PlacedItem {
          start: (line, span.start_line()),
          end: (line + 1, end),
        });
      }
      let start = span.start_line();
      if items
        .get(i + 1)
        .is_none_or(|&next| self.data.areas[next][major].start_line() != line)
      {
        from = 0;
      } else if self.is_sparse {
        from = end;
      } else {
        tracks.cover(width, start, end, true);
        active.push(Reverse((line + 1, start, end)));
      }
    }
    if has_open {
      self.order_placed();
    }
  }

  /// Places items in source order, some over several major lines.
  fn place_spanning(&mut self, items: &[usize], has_open: bool) {
    let (major, minor) = (self.major, self.minor);
    let mut fixed: Vec<(Position, Position)> = self
      .placed
      .iter()
      .map(|item| ((item.start.1, item.end.1), (item.start.0, item.end.0)))
      .collect();
    let mut lines = Vec::with_capacity(2 * (items.len() + fixed.len()));

    // In minor order, each run goes behind the ones before it.
    sort_by_key(&mut fixed, |&(columns, _)| columns);
    lines.extend(fixed.iter().flat_map(|&(_, (start, end))| [start, end]));
    for &index in items {
      let span = self.data.areas[index][major];

      lines.extend([span.start_line(), span.end_line()]);
    }

    let mut bands = Bands::open(lines);

    for (columns, rows) in fixed {
      bands.select(rows);
      bands.cover(columns);
    }

    // Runs only grow, so in dense flow an item finds no room before the end of the last one of its
    // size on the same lines.
    let same_start = |&item: &usize| {
      let area = self.data.areas[items[item]];

      if self.is_sparse {
        (area[major].start_line(), 0, 0)
      } else {
        (
          area[major].start_line(),
          area[major].end_line(),
          area[minor].size(),
        )
      }
    };
    let mut order: Vec<usize> = (0..items.len()).collect();
    let mut previous = vec![None; items.len()];

    sort_by_key(&mut order, same_start);
    for pair in order.windows(2) {
      if same_start(&pair[0]) == same_start(&pair[1]) {
        previous[pair[1]] = Some(items[pair[0]]);
      }
    }

    for (&index, previous) in items.iter().zip(previous) {
      let from = previous.map_or(0, |item: usize| self.data.areas[item][minor].end_line());
      let span = self.data.areas[index][major];
      let rows = (span.start_line(), span.end_line());
      let span = &mut self.data.areas[index][minor];
      let size = span.size();

      bands.select(rows);
      *span = GridSpan::from_start(bands.first_fit(from, size), size);

      let columns = (span.start_line(), span.end_line());

      self.minor_end = self.minor_end.max(columns.1);
      bands.cover(columns);
      if has_open {
        self.placed.push(PlacedItem {
          start: (rows.0, columns.0),
          end: (rows.1, columns.1),
        });
      }
    }
    if has_open {
      self.order_placed();
    }
  }

  fn order_placed(&mut self) {
    self.ordered.clear();
    self.ordered.extend(0..self.placed.len());
    sort_by_key(&mut self.ordered, |&index| self.placed[index].start);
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

    let auto_major = !area[major].is_definite;
    if auto_major {
      area[major] = GridSpan::from_start(cursor.position.0, size.0);
    }
    if !area[minor].is_definite {
      area[minor] = GridSpan::from_start(cursor.position.1, size.1);
    }
    self.data.areas[index] = area;

    // In sparse flow the cursor has already passed an auto-placed item
    // that ends on this line. Only a span into a later line can block it.
    if self.is_sparse && auto_major && size.0 == 1 {
      cursor.stays_near_overlapping = true;
    } else {
      cursor.next = cursor.next.min(self.ordered.len());
      self.ordered.insert(cursor.next, self.placed.len());
      self.placed.push(PlacedItem {
        start: (area[major].start_line(), area[minor].start_line()),
        end: (area[major].end_line(), area[minor].end_line()),
      });
    }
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

#[cfg(test)]
mod tests {
  use std::rc::Rc;

  use super::{Axes, Axis, GridLineResolver, GridSpan, GridStyle, LayoutStyle, place_items};
  use crate::{layout::grid::GridPosition, style::Direction};

  fn line(integer: i32) -> GridPosition {
    GridPosition::Explicit {
      integer,
      name: None,
    }
  }

  #[test]
  fn locked_rows_find_the_first_gap_between_spanning_items() {
    let style = Rc::new(GridStyle::default());
    let lines = Rc::new(GridLineResolver::new(
      style.clone(),
      Direction::default(),
      Axes::default(),
      None,
    ));
    let n = 1600;
    let spanning = (1..=n).map(|row| LayoutStyle {
      grid_row_start: line(row),
      grid_row_end: line(row + 3 * n),
      grid_column_start: line(n + 1 - row),
      ..LayoutStyle::default()
    });
    let locked = (1..=2 * n).rev().map(|row| LayoutStyle {
      grid_row_start: line(row),
      ..LayoutStyle::default()
    });
    let items: Vec<_> = spanning.chain(locked).collect();
    let refs: Vec<_> = items.iter().collect();
    let data = place_items(&style, lines, &refs);
    for (area, row) in data.areas[n as usize..].iter().zip((1..=2 * n).rev()) {
      let column = if row < n { 0 } else { n };
      assert_eq!(area[Axis::Columns], GridSpan::definite(column, column + 1));
    }
  }

  #[test]
  fn dense_items_share_the_first_free_column_across_both_rows() {
    let style = Rc::new(GridStyle {
      is_dense: true,
      ..GridStyle::default()
    });
    let lines = Rc::new(GridLineResolver::new(
      style.clone(),
      Direction::default(),
      Axes::default(),
      None,
    ));
    let items: Vec<_> = (0..8000)
      .map(|i| LayoutStyle {
        grid_row_start: line(1 + i % 4),
        grid_row_end: GridPosition::Span {
          span: 2,
          name: None,
        },
        ..LayoutStyle::default()
      })
      .collect();
    let refs: Vec<_> = items.iter().collect();
    let data = place_items(&style, lines, &refs);
    for (i, area) in data.areas.iter().enumerate() {
      let column = i / 4 * 2 + i % 2;
      assert_eq!(area[Axis::Columns], GridSpan::from_start(column, 1));
    }
  }

  #[test]
  fn interleaved_spans_visit_each_run_once() {
    for random in [false, true] {
      let mut previous = 0;
      for n in [512usize, 1024, 2048] {
        let mut seed = 88172645463325252u64;
        let mut next = || {
          seed ^= seed << 13;
          seed ^= seed >> 7;
          seed ^= seed << 17;
          seed as usize
        };
        let rows: Vec<_> = (0..n)
          .map(|i| {
            let (start, len) = if random {
              (next() % n, 1 + next() % (n / 2))
            } else if i < n / 2 {
              (n - 2 * i, 3 * n / 4)
            } else {
              (2 * (n - i) + 1, 1)
            };
            (start, start + len)
          })
          .collect();
        let mut bands = super::Bands::open(rows.iter().flat_map(|&(a, b)| [a, b]).collect());
        super::WORK.set(0);
        for span in rows {
          bands.select(span);
          let col = bands.first_fit(0, 1);
          bands.cover((col, col + 1));
        }
        let work = super::WORK.get();
        assert!(previous == 0 || work <= 5 * previous);
        previous = work;
      }
    }
  }

  #[test]
  fn many_short_gaps_are_passed_once() {
    let mut previous = 0;

    for n in [500, 1000, 2000] {
      let style = Rc::new(GridStyle {
        is_dense: true,
        ..GridStyle::default()
      });
      let lines = Rc::new(GridLineResolver::new(
        style.clone(),
        Direction::default(),
        Axes::default(),
        None,
      ));
      let two = || GridPosition::Span {
        span: 2,
        name: None,
      };
      let fixed = (1..=n).rev().map(|column| LayoutStyle {
        grid_row_start: line(1),
        grid_column_start: line(2 * column),
        ..LayoutStyle::default()
      });
      let locked = (0..n).map(|_| LayoutStyle {
        grid_row_start: line(1),
        grid_row_end: two(),
        grid_column_end: two(),
        ..LayoutStyle::default()
      });
      let items: Vec<_> = fixed.chain(locked).collect();
      let refs: Vec<_> = items.iter().collect();

      super::WORK.set(0);

      let data = place_items(&style, lines, &refs);
      let work = super::WORK.get();

      for (index, area) in data.areas[n as usize..].iter().enumerate() {
        let column = 2 * (n + index as i32);

        assert_eq!(area[Axis::Columns], GridSpan::definite(column, column + 2));
      }
      assert!(
        previous == 0 || work <= 3 * previous,
        "{previous} then {work}"
      );
      previous = work;
    }
  }
}
