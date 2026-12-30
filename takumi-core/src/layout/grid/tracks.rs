//! Blink's [`GridTrackCollection`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/grid/grid_track_collection.cc):
//! a grid's tracks in ranges of the same definition, each split into sets of tracks sized as one.
//!
//! Follows Blink under the notice in LICENSE-CHROMIUM.

use std::ops::{Range, RangeInclusive};

use bitflags::bitflags;

use super::{
  lines::GridSpan,
  style::{AxisStyle, Repeat, TrackBreadth, TrackSize},
};
use crate::{layout_unit::LayoutUnit, sort_key::sort_by_key};

bitflags! {
  /// Blink's `TrackSpanProperties`.
  #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
  pub(super) struct TrackProperties: u8 {
    const AUTO_MINIMUM = 1 << 0;
    const FIXED_MAXIMUM = 1 << 1;
    const FIXED_MINIMUM = 1 << 2;
    const FLEXIBLE = 1 << 3;
    const INTRINSIC = 1 << 4;
    const NON_DEFINITE = 1 << 5;
    const DEPENDS_ON_AVAILABLE_SIZE = 1 << 6;
  }
}

impl TrackProperties {
  fn of(size: &TrackSize) -> Self {
    let is_flexible = size.max.flex().is_some();
    let mut properties = Self::empty();

    properties.set(Self::AUTO_MINIMUM, size.min.is_auto());
    properties.set(Self::FIXED_MINIMUM, size.min.is_fixed());
    properties.set(Self::FIXED_MAXIMUM, size.max.is_fixed());
    properties.set(Self::FLEXIBLE, is_flexible);
    properties.set(
      Self::INTRINSIC,
      size.min.is_intrinsic() || size.max.is_intrinsic(),
    );
    properties.set(Self::NON_DEFINITE, !size.is_definite());
    properties.set(Self::DEPENDS_ON_AVAILABLE_SIZE, is_flexible);
    properties
  }
}

/// Which of a style's track lists defines a range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Definition {
  Explicit {
    repeater: usize,
    offset: usize,
  },
  Implicit {
    offset: usize,
  },
  /// A subgridded axis with no parent grid sizes its tracks as `auto`.
  Auto,
}

/// Blink's `GridRange`. One of no sets is collapsed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct GridRange {
  pub(super) start_line: usize,
  pub(super) track_count: usize,
  pub(super) first_set: usize,
  pub(super) set_count: usize,
  definition: Definition,
  pub(super) properties: TrackProperties,
}

/// Blink's `GridRangeBuilder`: the tracks of one axis cut at every repeater and at the lines of
/// each of `items`, the explicit grid starting at `start_offset`.
pub(super) fn build_ranges(
  style: &AxisStyle,
  area_track_count: usize,
  auto_repetitions: usize,
  start_offset: usize,
  items: impl Iterator<Item = GridSpan>,
) -> Vec<GridRange> {
  let explicit = &style.template.list;
  let (mut starts, mut ends): (Vec<_>, Vec<_>) = items
    .map(|span| (span.start_line(), span.end_line()))
    .unzip();
  let mut lines = vec![0];
  // Each repeater with tracks, and the lines before and after it.
  let mut repeaters: Vec<(usize, Range<usize>)> = Vec::new();
  let mut end = start_offset;

  if !explicit.is_subgridded {
    for (index, repeater) in explicit.repeaters.iter().enumerate() {
      let start = end;

      end += repeater.track_count(auto_repetitions);
      if start < end {
        repeaters.push((index, start..end));
        lines.extend([start, end]);
      }
    }
  }
  // The template areas may reach past the template tracks.
  if end < start_offset + area_track_count {
    lines.extend([end, start_offset + area_track_count]);
  }

  sort_by_key(&mut starts, |&line| line);
  sort_by_key(&mut ends, |&line| line);
  lines.extend(starts.iter().chain(&ends));
  sort_by_key(&mut lines, |&line| line);
  lines.dedup();

  let mut repeaters = repeaters.into_iter().peekable();
  let mut ranges = Vec::with_capacity(lines.len() - 1);
  let mut first_set = 0;

  for line in lines.windows(2) {
    let (start_line, track_count) = (line[0], line[1] - line[0]);

    while repeaters
      .next_if(|(_, lines)| lines.end <= start_line)
      .is_some()
    {}

    let mut is_collapsed = false;
    let (definition, size) = if explicit.is_subgridded {
      (Definition::Auto, 1)
    } else if let Some((index, lines)) = repeaters
      .peek()
      .filter(|(_, lines)| lines.contains(&start_line))
    {
      let repeater = &explicit.repeaters[*index];

      // An auto-fit range no item covers collapses.
      is_collapsed = repeater.repeat == Repeat::AutoFit
        && starts.partition_point(|&start| start <= start_line)
          == ends.partition_point(|&end| end <= start_line);
      (
        Definition::Explicit {
          repeater: *index,
          offset: (start_line - lines.start) % repeater.size,
        },
        repeater.size,
      )
    } else {
      let size = style.auto_tracks.repeaters.first().map_or(1, |r| r.size);
      let origin = if start_line < start_offset {
        start_offset
      } else {
        end
      };

      (
        Definition::Implicit {
          offset: (start_line + size - origin % size) % size,
        },
        size,
      )
    };
    let set_count = if is_collapsed {
      0
    } else {
      size.min(track_count)
    };

    ranges.push(GridRange {
      start_line,
      track_count,
      first_set,
      set_count,
      definition,
      properties: TrackProperties::empty(),
    });
    first_set += set_count;
  }
  ranges
}

/// Blink's `GridSet`: tracks of one definition sized together.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct GridSet {
  pub(super) track_count: usize,
  pub(super) size: TrackSize,
  pub(super) base_size: LayoutUnit,
  pub(super) growth_limit: Option<LayoutUnit>,
  pub(super) fit_content_limit: Option<LayoutUnit>,
  pub(super) planned_increase: Option<LayoutUnit>,
  pub(super) item_incurred_increase: Option<LayoutUnit>,
  pub(super) is_infinitely_growable: bool,
}

impl GridSet {
  /// `track_count` tracks of `size` before sizing, a percentage of an indefinite `available` size
  /// or a flexible minimum as `auto`.
  fn new(track_count: usize, mut size: TrackSize, available: Option<LayoutUnit>) -> Self {
    if let Some(limit) = &size.fit_content {
      if available.is_none() && limit.has_percent() {
        size = TrackSize {
          max: TrackBreadth::MAX_CONTENT,
          ..TrackSize::AUTO
        };
      }
    } else {
      if size.min.flex().is_some() || (available.is_none() && size.min.has_percent()) {
        size.min = TrackBreadth::AUTO;
      }
      if available.is_none() && size.max.has_percent() {
        size.max = TrackBreadth::AUTO;
      }
    }

    let all = |size: LayoutUnit| size * track_count as i32;
    let base_size = size.min.resolve(available).map_or(LayoutUnit::ZERO, all);

    Self {
      track_count,
      base_size,
      growth_limit: size
        .max
        .resolve(available)
        .map(|limit| all(limit).max(base_size)),
      fit_content_limit: size
        .fit_content
        .as_ref()
        .map(|limit| all(limit.resolve_or_zero(available))),
      planned_increase: None,
      item_incurred_increase: None,
      is_infinitely_growable: false,
      size,
    }
  }

  pub(super) fn flex_factor(&self) -> f32 {
    self.size.max.flex().unwrap_or(0.0) * self.track_count as f32
  }

  pub(super) fn set_base_size(&mut self, size: LayoutUnit) {
    self.base_size = size;
    self.growth_limit = self.growth_limit.map(|limit| limit.max(size));
  }

  /// Blink's `DefiniteGrowthLimit`.
  pub(super) fn definite_growth_limit(&self) -> LayoutUnit {
    self.growth_limit.unwrap_or(self.base_size)
  }
}

/// A line between two sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SetEdge {
  offset: LayoutUnit,
  /// The tracks of the set before it.
  track_count: usize,
  /// The last set before it whose size is indefinite.
  last_indefinite: Option<usize>,
}

/// How a subgrid sits in the tracks of its parent grid in one axis.
pub(super) struct SubgridEdges {
  pub(super) ranges: RangeInclusive<usize>,
  pub(super) gutter: LayoutUnit,
  pub(super) margin: (LayoutUnit, LayoutUnit),
  pub(super) border_padding: (LayoutUnit, LayoutUnit),
  /// Whether the subgrid runs against its parent.
  pub(super) is_reversed: bool,
}

impl SubgridEdges {
  fn insets(&self) -> (LayoutUnit, LayoutUnit) {
    (
      self.margin.0 + self.border_padding.0,
      self.margin.1 + self.border_padding.1,
    )
  }
}

/// The tracks of one axis, the default being those of a subgridded axis before its parent grid
/// gives it any.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct GridTracks {
  /// Whether the grid sizes these tracks itself, Blink's `IsForSizing`.
  pub(super) is_own: bool,
  pub(super) gutter: LayoutUnit,
  pub(super) ranges: Vec<GridRange>,
  pub(super) properties: TrackProperties,
  /// The tracks that are not collapsed.
  pub(super) track_count: usize,
  pub(super) sets: Vec<GridSet>,
  edges: Vec<SetEdge>,
  /// The margin, border, and padding of the subgrids these tracks lie in, on each edge, and the
  /// gutter they add, which their items' contributions add.
  extra_gutter: LayoutUnit,
  extra_margins: (LayoutUnit, LayoutUnit),
}

impl GridTracks {
  pub(super) fn new(ranges: Vec<GridRange>) -> Self {
    Self {
      is_own: true,
      track_count: count_tracks(&ranges),
      ranges,
      ..Self::default()
    }
  }

  /// Blink's `BuildSets`: each range's sets and what they are, before sizing in `available`.
  pub(super) fn build_sets(
    &mut self,
    style: &AxisStyle,
    available: Option<LayoutUnit>,
    gutter: LayoutUnit,
  ) {
    self.gutter = gutter;
    self.properties = TrackProperties::empty();
    self.sets.clear();

    for range in &mut self.ranges {
      let (definition, offset) = match range.definition {
        Definition::Explicit { repeater, offset } => {
          let list = &style.template.list;

          (Some((list, &list.repeaters[repeater])), offset)
        }
        Definition::Implicit { offset } => {
          let list = &style.auto_tracks;

          (list.repeaters.first().map(|first| (list, first)), offset)
        }
        Definition::Auto => (None, 0),
      };
      let repeat_size = definition.map_or(1, |(_, repeater)| repeater.size);

      range.properties = TrackProperties::empty();
      for index in 0..range.set_count {
        let track_count =
          range.track_count / repeat_size + usize::from(index < range.track_count % repeat_size);
        let size = definition.map_or(&TrackSize::AUTO, |(list, repeater)| {
          list.track(repeater, (offset + index) % repeat_size)
        });
        let has_percent = size.has_percent();
        let set = GridSet::new(track_count, size.clone(), available);

        range.properties |= TrackProperties::of(&set.size);
        if has_percent {
          range.properties |= TrackProperties::DEPENDS_ON_AVAILABLE_SIZE;
        }
        self.sets.push(set);
      }
      self.properties |= range.properties;
    }
  }

  /// Blink's `RangeIndexFromGridLine`.
  pub(super) fn range_at(&self, line: usize) -> usize {
    self
      .ranges
      .partition_point(|range| range.start_line + range.track_count <= line)
  }

  /// The ranges `span` covers.
  pub(super) fn ranges_of(&self, span: GridSpan) -> RangeInclusive<usize> {
    self.range_at(span.start_line())..=self.range_at(span.end_line() - 1)
  }

  /// The first set of `ranges`, and the one after the last.
  pub(super) fn sets_of(&self, ranges: RangeInclusive<usize>) -> (usize, usize) {
    let last = &self.ranges[*ranges.end()];

    (
      self.ranges[*ranges.start()].first_set,
      last.first_set + last.set_count,
    )
  }

  /// The last line of the implicit grid.
  pub(super) fn end_line(&self) -> usize {
    self
      .ranges
      .last()
      .map_or(0, |range| range.start_line + range.track_count)
  }

  pub(super) fn set_count(&self) -> usize {
    self
      .ranges
      .last()
      .map_or(0, |range| range.first_set + range.set_count)
  }

  pub(super) fn has(&self, properties: TrackProperties) -> bool {
    self.properties.intersects(properties)
  }

  /// Puts the sets one after the other from `offset`, each as large as `size` says, an indefinite
  /// one taking no room.
  pub(super) fn place_sets(
    &mut self,
    mut offset: LayoutUnit,
    size: impl Fn(&GridSet) -> Option<LayoutUnit>,
  ) {
    let mut last_indefinite = None;

    self.edges.clear();
    self.edges.push(SetEdge {
      offset,
      track_count: 0,
      last_indefinite,
    });
    for (index, set) in self.sets.iter().enumerate() {
      match size(set) {
        Some(size) => offset += size + self.gutter * set.track_count as i32,
        None => last_indefinite = Some(index),
      }
      self.edges.push(SetEdge {
        offset,
        track_count: set.track_count,
        last_indefinite,
      });
    }
  }

  pub(super) fn has_indefinite_set(&self) -> bool {
    self
      .edges
      .last()
      .is_some_and(|edge| edge.last_indefinite.is_some())
  }

  pub(super) fn set_offset(&self, set: usize) -> LayoutUnit {
    self.edges[set].offset
  }

  /// Blink's `AdjustSetOffsets`: the sets from `set` on move by `delta`.
  #[cfg(feature = "fragmentation")]
  pub(super) fn move_sets(&mut self, set: usize, delta: LayoutUnit) {
    for edge in self.edges.iter_mut().skip(set) {
      edge.offset += delta;
    }
  }

  /// Blink's `CalculateSetSpanSize`: none when the sets hold one whose size is indefinite.
  pub(super) fn span_size(&self, (begin, end): (usize, usize)) -> Option<LayoutUnit> {
    if begin == end {
      return Some(LayoutUnit::ZERO);
    }

    let last = &self.edges[end];

    last
      .last_indefinite
      .is_none_or(|indefinite| indefinite < begin)
      .then(|| (last.offset - self.gutter - self.set_offset(begin)).clamp_negative_to_zero())
  }

  pub(super) fn total_span_size(&self) -> Option<LayoutUnit> {
    self.span_size((0, self.set_count()))
  }

  /// Blink's `TotalTrackSize`, before the sets have offsets.
  pub(super) fn total_size(&self) -> LayoutUnit {
    if self.sets.is_empty() {
      return LayoutUnit::ZERO;
    }

    self.sets.iter().fold(LayoutUnit::ZERO, |total, set| {
      total + set.base_size + self.gutter * set.track_count as i32
    }) - self.gutter
  }

  /// What the subgrids these tracks lie in add before set `begin` and after the one before `end`.
  pub(super) fn extra_margins(&self, (begin, end): (usize, usize)) -> (LayoutUnit, LayoutUnit) {
    let between = self.extra_gutter / 2;

    (
      if begin == 0 {
        self.extra_margins.0
      } else {
        between
      },
      if end + 1 < self.edges.len() {
        between
      } else {
        self.extra_margins.1
      },
    )
  }

  /// Blink's `CreateSubgridTrackCollection`: these tracks as a subgrid at `subgrid` sees them, from
  /// its border box start.
  pub(super) fn for_subgrid(&self, subgrid: &SubgridEdges) -> Self {
    let sets = self.sets_of(subgrid.ranges.clone());
    let (begin, end) = sets;
    let set_count = end - begin;
    let delta = subgrid.gutter - self.gutter;
    let insets = subgrid.insets();
    let outer = self.extra_margins(sets);
    let mut ranges = self.ranges[subgrid.ranges.clone()].to_vec();
    let (mut start_line, mut first_set) = (0, 0);

    if subgrid.is_reversed {
      ranges.reverse();
    }
    for range in &mut ranges {
      range.start_line = start_line;
      range.first_set = first_set;
      start_line += range.track_count;
      first_set += range.set_count;
    }

    let mut edges = Vec::with_capacity(set_count + 1);
    let mut last_indefinite = None;

    edges.push(SetEdge {
      offset: subgrid.border_padding.0,
      track_count: 0,
      last_indefinite,
    });
    for index in 0..set_count {
      let (set, offset) = if subgrid.is_reversed {
        let set = end - index - 1;

        (set, self.set_offset(end) - self.set_offset(set))
      } else {
        let set = begin + index;

        (set, self.set_offset(set + 1) - self.set_offset(begin))
      };

      if self.edges[set + 1].last_indefinite == Some(set) {
        last_indefinite = Some(index);
      }
      edges.push(SetEdge {
        offset: offset - subgrid.margin.0
          + if index + 1 < set_count {
            delta / 2
          } else {
            delta - insets.1
          },
        track_count: self.edges[set + 1].track_count,
        last_indefinite,
      });
    }

    Self {
      is_own: false,
      gutter: subgrid.gutter,
      properties: ranges.iter().fold(TrackProperties::empty(), |all, range| {
        all | range.properties
      }),
      track_count: count_tracks(&ranges),
      ranges,
      sets: Vec::new(),
      edges,
      extra_gutter: delta + self.extra_gutter,
      extra_margins: if subgrid.is_reversed {
        (insets.0 + outer.1, insets.1 + outer.0)
      } else {
        (insets.0 + outer.0, insets.1 + outer.1)
      },
    }
  }

  /// Blink's `TrackOffset`: how far `line` lies in, before its gutter when `snaps_to_end`.
  pub(super) fn line_offset(&self, line: usize, index: usize, snaps_to_end: bool) -> LayoutUnit {
    let Some(range) = self.ranges.get(index) else {
      return self.set_offset(0);
    };
    let tracks = line - range.start_line;
    let past_last = range.first_set + range.set_count;
    let mut offset = if tracks == range.track_count {
      self.set_offset(past_last)
    } else {
      self.set_offset(range.first_set)
    };

    // Blink's `ComputeTrackOffsetInRange`: the tracks of a set share its size, the first ones
    // taking what division leaves.
    if tracks != range.track_count && tracks != 0 && range.set_count != 0 {
      offset += self.gutter * tracks as i32;
      for set in range.first_set..past_last {
        let count = self.edges[set + 1].track_count as i32;
        let size = (self.set_offset(set + 1) - self.set_offset(set) - self.gutter * count)
          .clamp_negative_to_zero()
          .raw_value();
        let before = (tracks / range.set_count
          + usize::from(tracks % range.set_count > set - range.first_set))
          as i32;

        offset += LayoutUnit::from_raw_value(before.min(size % count) + before * (size / count));
      }
    }
    if snaps_to_end && (range.set_count > 0 || index > 0) {
      offset -= self.gutter;
    }
    offset
  }
}

fn count_tracks(ranges: &[GridRange]) -> usize {
  ranges
    .iter()
    .filter(|range| range.set_count > 0)
    .map(|range| range.track_count)
    .sum()
}

/// Blink's `GridTrackBaselines`: the baseline each set's items share, none where none aligns one.
/// <https://www.w3.org/TR/css-align-3/#baseline-sharing-group>
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct TrackBaselines {
  sets: Vec<Option<LayoutUnit>>,
  /// Whether they count from the end of each set, as they do in a subgrid that runs against the
  /// grid that aligned them. No item aligns to those.
  is_reversed: bool,
}

impl TrackBaselines {
  pub(super) fn new(set_count: usize) -> Self {
    Self {
      sets: vec![None; set_count],
      is_reversed: false,
    }
  }

  pub(super) fn get(&self, set: usize) -> Option<LayoutUnit> {
    let baseline = self.sets.get(set).copied().flatten();

    baseline.filter(|_| !self.is_reversed)
  }

  pub(super) fn grow(&mut self, set: usize, baseline: LayoutUnit) {
    if let Some(shared) = self.sets.get_mut(set) {
      *shared = (*shared).max(Some(baseline));
    }
  }

  /// Blink's `CreateSubgridBaselines`: these as a subgrid at `subgrid` of `tracks` sees them, from
  /// its border box start.
  pub(super) fn for_subgrid(&self, tracks: &GridTracks, subgrid: &SubgridEdges) -> Self {
    let (begin, end) = tracks.sets_of(subgrid.ranges.clone());
    let between = (subgrid.gutter - tracks.gutter) / 2;
    let is_reversed = self.is_reversed != subgrid.is_reversed;
    let (outermost, inset) = if is_reversed {
      (end.saturating_sub(begin + 1), subgrid.insets().1)
    } else {
      (0, subgrid.insets().0)
    };

    Self {
      sets: (0..end - begin)
        .map(|index| {
          let set = if subgrid.is_reversed {
            end - index - 1
          } else {
            begin + index
          };
          let baseline = self.sets.get(set).copied().flatten();

          baseline.map(|baseline| baseline - if index == outermost { inset } else { between })
        })
        .collect(),
      is_reversed,
    }
  }
}
