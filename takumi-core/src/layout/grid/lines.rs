//! Blink's [`GridLineResolver`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/grid/grid_line_resolver.cc):
//! an item's `grid-row` and `grid-column` resolved to grid lines, a subgrid's merged with the line
//! names and areas of its parent grids.
//!
//! Follows Blink under the notice in LICENSE-CHROMIUM.

use std::{borrow::Cow, cell::RefCell, ops::RangeInclusive, rc::Rc};

use rustc_hash::FxHashMap;

use super::{
  Axes, Axis, GridPosition, GridStyle,
  line_names::{LineIndex, LinePositions},
  style::{GRID_MAX_TRACKS, TemplateTracks},
};
use crate::{layout::layout_style::LayoutStyle, style::Direction};

const MAX_LINE: i32 = GRID_MAX_TRACKS as i32;

/// Blink's `GridSpan`: the lines an item spans, or from zero how many before it is placed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct GridSpan {
  pub(super) start: i32,
  pub(super) end: i32,
  pub(super) is_definite: bool,
}

/// Blink's `GridArea`.
pub(super) type GridArea = Axes<GridSpan>;

impl Default for GridSpan {
  fn default() -> Self {
    Self::indefinite(1)
  }
}

impl GridSpan {
  pub(super) fn definite(start: i32, end: i32) -> Self {
    let start = start.clamp(-MAX_LINE, MAX_LINE - 1);

    Self {
      start,
      end: end.clamp(start + 1, MAX_LINE),
      is_definite: true,
    }
  }

  pub(super) fn from_start(start: usize, size: usize) -> Self {
    Self::definite(start as i32, (start + size) as i32)
  }

  pub(super) fn indefinite(size: usize) -> Self {
    Self {
      start: 0,
      end: (size as i32).clamp(1, MAX_LINE),
      is_definite: false,
    }
  }

  pub(super) fn size(&self) -> usize {
    (self.end - self.start) as usize
  }

  pub(super) fn start_line(&self) -> usize {
    self.start as usize
  }

  pub(super) fn end_line(&self) -> usize {
    self.end as usize
  }

  pub(super) fn moved_by(self, offset: i32) -> Self {
    Self::definite(self.start + offset, self.end + offset)
  }

  fn intersection(self, other: Self) -> Self {
    Self::definite(self.start.max(other.start), self.end.min(other.end))
  }
}

/// Blink's `GridNamedLineCollection`: where a line name falls in the explicit grid.
struct NamedLineCollection<'a> {
  own: Option<Cow<'a, LinePositions>>,
  auto_repeat: Option<&'a LinePositions>,
  /// The line the area a name belongs to starts or ends at.
  implicit: Option<usize>,
  insertion_point: usize,
  last_line: usize,
  auto_repeat_total: usize,
  auto_repeat_size: usize,
  is_standalone: bool,
}

impl NamedLineCollection<'_> {
  fn has_explicit(&self) -> bool {
    self.own.is_some() || self.auto_repeat.is_some()
  }

  fn is_empty(&self) -> bool {
    !self.has_explicit() && self.implicit.is_none()
  }

  /// A subgrid's auto repeater that repeats no times.
  fn has_collapsed_auto_repeat(&self) -> bool {
    !self.is_standalone && self.auto_repeat_size != 0 && self.auto_repeat_total == 0
  }

  /// The lines of the explicit grid that carry the name.
  fn lines(&self) -> LinePositions {
    let is_collapsed = self.has_collapsed_auto_repeat();
    // A collapsed repeater counts the lines after it one higher, so the last line moves with it.
    let end = self.last_line + usize::from(is_collapsed);
    let (ip, size, total) = (
      self.insertion_point,
      self.auto_repeat_size,
      self.auto_repeat_total,
    );
    let mut lines = LinePositions::default();
    let own = |range: RangeInclusive<usize>, shift: &dyn Fn(usize) -> usize| {
      self
        .own
        .as_deref()
        .map(|own| own.clip(range, shift))
        .unwrap_or_default()
    };

    if is_collapsed {
      if let Some(last) = ip.checked_sub(1) {
        lines.append(&own(0..=last.min(end), &|line| line));
      }
      lines.append(&own(ip + 1..=end + 1, &|line| line - 1));
    } else if let Some(repetitions) = total.checked_div(size) {
      if let Some(last) = ip.checked_sub(1) {
        lines.append(&own(0..=last, &|line| line));
      }
      if total > 0 {
        lines.append(&own(ip..=ip, &|line| line));
        if let Some(auto) = self.auto_repeat {
          for line in auto.clip(0..=size, |line| line).iter() {
            // The repeated set's last line is the next repetition's first one.
            let first = if line == 0 { ip } else { ip + line };

            lines.push_run(first, size, repetitions);
          }
        }
      }
      // With no repetition, the line at the insertion point carries no name.
      lines.append(&own(ip + 1 + usize::from(total == 0)..=end + 1, &|line| {
        line + total - 1
      }));
    } else {
      lines.append(&own(0..=end, &|line| line));
    }
    // No line stands for a collapsed repeater's own.
    let implicit = self.implicit.filter(|&line| !is_collapsed || line != ip);

    if let Some(line) = implicit {
      lines.push_run(line - usize::from(is_collapsed && line > ip), 1, 1);
    }
    lines.clip(0..=end, |line| line)
  }

  fn first(&self) -> usize {
    let own = self.own.as_deref().map(LinePositions::first);
    let explicit = match (own, self.auto_repeat) {
      (Some(own), _)
        if (self.is_standalone && self.auto_repeat_size == 0) || own <= self.insertion_point =>
      {
        own
      }
      (_, Some(auto)) => auto.first() + self.insertion_point,
      _ => own.unwrap_or(0) + self.auto_repeat_total.saturating_sub(1),
    };

    match self.implicit {
      Some(implicit) if self.has_explicit() => explicit.min(implicit),
      Some(implicit) => implicit,
      None => explicit,
    }
  }
}

impl LineIndex {
  /// Blink's `LookAheadForNamedGridLine`: the `count`th line of the name from `start` on, every
  /// line past the `explicit` grid carrying it.
  fn look_ahead(&self, start: i32, count: usize, explicit: usize) -> i32 {
    let start = start.max(0) as usize;
    let before = self.rank(start);

    match self.select(before + count - 1) {
      Some(line) if line <= explicit => line as i32,
      _ => {
        let found = self.rank(explicit + 1).saturating_sub(before);

        (start.max(explicit + 1) + count - found - 1) as i32
      }
    }
  }

  /// Blink's `LookBackForNamedGridLine`.
  fn look_back(&self, end: i32, count: usize, explicit: usize) -> i32 {
    let start = end.min(explicit as i32);
    let Ok(start_line) = usize::try_from(start) else {
      return start - count as i32 + 1;
    };
    // The lines counted down from `start`.
    let found = self.rank(start_line + 1);

    match found.checked_sub(count).and_then(|rank| self.select(rank)) {
      Some(line) => line as i32,
      None => -((count - found) as i32),
    }
  }
}

/// Puts `lines` in `own`, sorted together with any it has.
fn merge_lines(own: &mut Option<LinePositions>, mut lines: LinePositions) {
  if let Some(own) = own {
    lines.merge_sorted(own);
  }
  if !lines.is_empty() {
    *own = Some(lines);
  }
}

/// The grid a subgrid takes lines from, and the area it takes, definite in the subgridded axes.
#[derive(Debug, Clone)]
struct ParentGrid {
  lines: Rc<GridLineResolver>,
  area: GridArea,
}

/// Blink's `GridLineResolver`: a grid's lines as its auto repeaters repeat.
///
/// Blink merges every name of the parent grids into maps of each subgrid's own. This merges a name
/// when an item asks for it, so a subgrid costs the names its items use.
#[derive(Debug, Clone)]
pub(super) struct GridLineResolver {
  style: Rc<GridStyle>,
  direction: Direction,
  pub(super) auto_repetitions: Axes<usize>,
  parent: Option<ParentGrid>,
  indices: RefCell<Axes<FxHashMap<String, Rc<LineIndex>>>>,
}

impl PartialEq for GridLineResolver {
  /// Blink's `operator==`, which compares the inputs placement reads alone.
  fn eq(&self, other: &Self) -> bool {
    self.auto_repetitions == other.auto_repetitions
      && Axis::BOTH
        .into_iter()
        .all(|axis| self.subgrid_span_size(axis) == other.subgrid_span_size(axis))
  }
}

static AUTO: GridPosition = GridPosition::Auto;
static ONE_TRACK: GridPosition = GridPosition::Span {
  span: 1,
  name: None,
};

impl GridLineResolver {
  /// The lines of a grid laid out in `direction`, those of a subgrid in an area of its `parent`.
  pub(super) fn new(
    style: Rc<GridStyle>,
    direction: Direction,
    auto_repetitions: Axes<usize>,
    parent: Option<(Rc<GridLineResolver>, GridArea)>,
  ) -> Self {
    Self {
      style,
      direction,
      auto_repetitions,
      parent: parent.map(|(lines, area)| ParentGrid { lines, area }),
      indices: RefCell::default(),
    }
  }

  fn template(&self, axis: Axis) -> &TemplateTracks {
    &self.style.axes[axis].template
  }

  fn auto_repeat_track_count(&self, axis: Axis) -> usize {
    self.auto_repetitions[axis] * self.template(axis).list.auto_repeat_size.unwrap_or(0)
  }

  pub(super) fn explicit_track_count(&self, axis: Axis) -> usize {
    self.subgrid_span_size(axis).unwrap_or_else(|| {
      let areas = self.style.areas.as_ref();
      let tracks = self.template(axis).list.track_count_without_auto_repeat
        + self.auto_repeat_track_count(axis);

      tracks
        .max(areas.map_or(0, |areas| areas.track_count[axis]))
        .min(GRID_MAX_TRACKS)
    })
  }

  /// The parent grid and the span the subgrid takes in it, when `axis` is subgridded.
  fn parent_in(&self, axis: Axis) -> Option<(&GridLineResolver, GridSpan)> {
    let parent = self.parent.as_ref()?;

    parent.area[axis]
      .is_definite
      .then_some((&*parent.lines, parent.area[axis]))
  }

  /// Blink's `SubgridSpanSize`, none for a standalone axis.
  pub(super) fn subgrid_span_size(&self, axis: Axis) -> Option<usize> {
    self.parent_in(axis).map(|(_, span)| span.size())
  }

  pub(super) fn has_standalone_axis(&self, axis: Axis) -> bool {
    self.parent_in(axis).is_none()
  }

  fn own_area(&self, name: &str) -> Option<GridArea> {
    self.style.areas.as_ref()?.named.get(name).copied()
  }

  /// The area Blink's `NamedAreasMap` holds for `name`, a subgrid's clamped to it and merged with
  /// its parent's. <https://www.w3.org/TR/css-grid-2/#subgrid-area-inheritance>
  fn named_area(&self, name: &str) -> Option<GridArea> {
    let mut own = self.own_area(name);
    let Some(ParentGrid { lines, area }) = &self.parent else {
      return own;
    };

    if let Some(own) = &mut own {
      for axis in Axis::BOTH {
        if area[axis].is_definite {
          own[axis] = own[axis].intersection(GridSpan::from_start(0, area[axis].size()));
        }
      }
    }

    let Some(mut merged) = lines.named_area(name) else {
      return own;
    };
    let intersects = |axis: Axis| {
      let (span, other) = (area[axis], merged[axis]);

      span.is_definite && span.start < other.end && span.end >= other.start
    };

    if !intersects(Axis::Columns) && !intersects(Axis::Rows) {
      return own;
    }
    for axis in Axis::BOTH {
      let span = area[axis];

      if !span.is_definite {
        continue;
      }
      merged[axis] = merged[axis].intersection(span).moved_by(-span.start);
      if let Some(own) = &own {
        merged[axis] = GridSpan::definite(
          merged[axis].start.min(own[axis].start),
          merged[axis].end.min(own[axis].end),
        );
      }
    }
    Some(merged)
  }

  /// The line Blink's `ImplicitNamedLinesMap` holds for `name`: the start or end of the area it
  /// names.
  fn implicit_line(&self, name: &str, axis: Axis) -> Option<usize> {
    let area = |name| match self.parent_in(axis) {
      Some(_) => self.named_area(name),
      None => self.own_area(name),
    };

    match name.strip_suffix("-start") {
      Some(name) => Some(area(name)?[axis].start_line()),
      None => Some(area(name.strip_suffix("-end")?)?[axis].end_line()),
    }
  }

  /// The lines Blink's `ExplicitNamedLinesMap` holds for `name`, those of the parent grid numbered
  /// from the subgrid's first line.
  fn explicit_lines(&self, name: &str, axis: Axis) -> Option<Cow<'_, LinePositions>> {
    let own = self.template(axis).named_lines.get(name);
    let Some((parent, span)) = self.parent_in(axis) else {
      return own.map(Cow::Borrowed);
    };
    let (start, end) = (span.start_line(), span.end_line());
    let is_reversed = self.direction != parent.direction;
    let mut merged = own.cloned();

    if let Some(lines) = parent.explicit_lines(name, axis) {
      merge_lines(
        &mut merged,
        lines.clip(start..=end, |line| {
          if is_reversed {
            end - line
          } else {
            line - start
          }
        }),
      );
    }
    parent.expand_auto_repeat(&mut merged, name, axis, span, is_reversed);
    merged.map(Cow::Owned)
  }

  /// Blink's `ExpandAutoRepeatTracksFromParent`: this grid's lines for `name` in its auto repeater,
  /// in `span`, merged into the `lines` of the subgrid there, after those past the repeater move by
  /// its tracks.
  fn expand_auto_repeat(
    &self,
    lines: &mut Option<LinePositions>,
    name: &str,
    axis: Axis,
    span: GridSpan,
    is_reversed: bool,
  ) {
    let total = self.auto_repeat_track_count(axis);
    let template = self.template(axis);
    let insertion_point = template.insertion_point;
    let (start, end) = (span.start_line(), span.end_line());

    if total == 0 {
      return;
    }
    // A nested subgrid's lines past the insertion point stay, as Blink leaves them: moving them
    // here too would move them twice.
    if self.parent.is_none()
      && let Some(lines) = lines
    {
      let mut kept = match insertion_point.checked_sub(1) {
        Some(last_before) => lines.clip(0..=last_before, |line| line),
        None => LinePositions::default(),
      };

      if let Some(last) = end.checked_sub(total) {
        let first = insertion_point.max(start.saturating_sub(total));

        kept.append(&lines.clip(first..=last, |line| line + total));
      }
      *lines = kept;
    }

    let Some(repeated) = template.auto_repeat_named_lines.get(name) else {
      return;
    };
    let mut expanded = LinePositions::default();
    // Blink adds the repetition index and the track index. Their sums cover one continuous range,
    // including both ends, even when several pairs give the same line.
    let last_offset =
      self.auto_repetitions[axis] - 1 + template.list.auto_repeat_size.unwrap_or(1) - 1;

    for line in repeated.iter() {
      let last = (insertion_point + line + last_offset).min(end);
      let first = (insertion_point + line).max(start);

      if first <= last {
        let low = if is_reversed {
          end - last
        } else {
          first - start
        };

        expanded.push_run(low, 1, last - first + 1);
      }
    }
    expanded.set_descending(is_reversed);
    merge_lines(lines, expanded);
  }

  fn named_lines(&self, name: &str, axis: Axis) -> NamedLineCollection<'_> {
    let template = self.template(axis);
    let is_standalone = !template.list.is_subgridded;
    // A subgridded axis has its line names only when a parent grid subgrids it.
    // <https://www.w3.org/TR/css-grid-2/#subgrid-listing>
    let is_valid = is_standalone || self.parent.is_some();

    NamedLineCollection {
      own: self
        .explicit_lines(name, axis)
        .filter(|lines| is_valid && !lines.is_empty()),
      auto_repeat: template
        .auto_repeat_named_lines
        .get(name)
        .filter(|lines| is_valid && !lines.is_empty()),
      implicit: self.implicit_line(name, axis),
      insertion_point: template.insertion_point,
      last_line: self.explicit_track_count(axis),
      auto_repeat_total: self.auto_repeat_track_count(axis),
      auto_repeat_size: template.list.auto_repeat_size.unwrap_or(0),
      is_standalone,
    }
  }

  /// The lines of [`Self::named_lines`], indexed once for all the items that count them.
  fn line_index(&self, name: &str, axis: Axis) -> Rc<LineIndex> {
    if let Some(index) = self.indices.borrow()[axis].get(name) {
      return Rc::clone(index);
    }

    let index = Rc::new(LineIndex::new(&self.named_lines(name, axis).lines()));

    self.indices.borrow_mut()[axis].insert(name.to_owned(), Rc::clone(&index));
    index
  }

  /// Blink's `ResolveGridPosition`: the line of a start or end `position` that names one.
  fn line(&self, position: &GridPosition, axis: Axis, is_start: bool) -> i32 {
    let explicit = self.explicit_track_count(axis);

    match position {
      GridPosition::Explicit {
        integer,
        name: Some(name),
      } => {
        let lines = self.line_index(name, axis);
        let count = integer.unsigned_abs().max(1) as usize;

        if *integer >= 0 {
          lines.look_ahead(0, count, explicit)
        } else {
          lines.look_back(explicit as i32, count, explicit)
        }
      }
      GridPosition::Explicit { integer, .. } if *integer > 0 => integer - 1,
      GridPosition::Explicit { integer, .. } => {
        explicit as i32 - (integer.unsigned_abs() as i32 - 1)
      }
      GridPosition::NamedArea(name) => {
        let suffix = if is_start { "-start" } else { "-end" };
        let mut lines = self.named_lines(&format!("{name}{suffix}"), axis);

        if lines.is_empty() {
          lines = self.named_lines(name, axis);
        }
        if lines.is_empty() {
          explicit as i32 + 1
        } else {
          lines.first() as i32
        }
      }
      GridPosition::Auto | GridPosition::Span { .. } => 0,
    }
  }

  /// Blink's `ResolveGridPositionAgainstOppositePosition`: the span from `line` to the start or end
  /// `position` counted from it.
  fn span_from(&self, line: i32, position: &GridPosition, axis: Axis, is_start: bool) -> GridSpan {
    let (count, name) = match position {
      GridPosition::Span { span, name } => (*span, name.as_deref()),
      _ => (1, None),
    };
    let named = name.map(|name| {
      (
        self.line_index(name, axis),
        count.max(1) as usize,
        self.explicit_track_count(axis),
      )
    });

    if is_start {
      let start = named.map_or(line - count, |(lines, count, explicit)| {
        lines.look_back(line - 1, count, explicit)
      });

      GridSpan::definite(start, line)
    } else {
      let end = named.map_or(line + count, |(lines, count, explicit)| {
        lines.look_ahead(line + 1, count, explicit)
      });

      GridSpan::definite(line, end)
    }
  }

  /// The `grid-column` or `grid-row` start and end of `style`.
  pub(super) fn positions(style: &LayoutStyle, axis: Axis) -> (&GridPosition, &GridPosition) {
    match axis {
      Axis::Columns => (&style.grid_column_start, &style.grid_column_end),
      Axis::Rows => (&style.grid_row_start, &style.grid_row_end),
    }
  }

  /// Blink's `ResolveGridPositionsFromStyle`.
  pub(super) fn resolve(&self, style: &LayoutStyle, axis: Axis) -> GridSpan {
    let is_named_span =
      |position: &GridPosition| matches!(position, GridPosition::Span { name: Some(_), .. });
    let is_span = |position: &GridPosition| matches!(position, GridPosition::Span { .. });
    let is_open = |position: &GridPosition| *position == GridPosition::Auto || is_span(position);
    let (mut start, mut end) = Self::positions(style, axis);

    // Blink's `InitialAndFinalPositionsFromStyle`.
    if is_span(start) && is_span(end) {
      end = &AUTO;
    }
    if *start == GridPosition::Auto && is_named_span(end) {
      end = &ONE_TRACK;
    }
    if *end == GridPosition::Auto && is_named_span(start) {
      start = &ONE_TRACK;
    }

    match (is_open(start), is_open(end)) {
      (true, true) => {
        let span = [start, end]
          .into_iter()
          .find_map(|position| match position {
            GridPosition::Span { span, .. } => Some(*span as usize),
            _ => None,
          });

        GridSpan::indefinite(span.unwrap_or(1))
      }
      (true, false) => self.span_from(self.line(end, axis, false), start, axis, true),
      (false, true) => self.span_from(self.line(start, axis, true), end, axis, false),
      (false, false) => {
        let (start, end) = (self.line(start, axis, true), self.line(end, axis, false));

        GridSpan::definite(start.min(end), end.max(start).max(start.min(end) + 1))
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use std::borrow::Cow;

  use super::{LineIndex, LinePositions, NamedLineCollection};

  #[test]
  fn line_after_an_auto_repeater_with_no_repetitions() {
    let mut named_lines = LinePositions::default();

    named_lines.push_run(2, 1, 2);

    let collection = NamedLineCollection {
      own: Some(Cow::Borrowed(&named_lines)),
      auto_repeat: None,
      implicit: None,
      insertion_point: 1,
      last_line: 4,
      auto_repeat_total: 0,
      auto_repeat_size: 1,
      is_standalone: true,
    };

    assert!(collection.lines().contains(2));
    assert!(!collection.lines().contains(collection.insertion_point));
  }

  /// The count runs out 9,000 names into ten million lines, so the rest are implicit ones.
  #[test]
  fn a_far_named_line_is_found_without_a_walk_of_the_lines() {
    let mut named_lines = LinePositions::default();

    for line in 0..3000 {
      named_lines.push_run(line * 3 + line % 2, 1, 1);
    }

    let collection = NamedLineCollection {
      own: Some(Cow::Borrowed(&named_lines)),
      auto_repeat: None,
      implicit: None,
      insertion_point: 0,
      last_line: 10_000_000,
      auto_repeat_total: 0,
      auto_repeat_size: 0,
      is_standalone: true,
    };

    let index = LineIndex::new(&collection.lines());

    for _ in 0..10_000 {
      assert_eq!(index.look_ahead(0, 10_000, 10_000_000), 10_007_000);
      assert_eq!(index.look_back(10_000_000, 1, 10_000_000), 8998);
    }
  }
}
