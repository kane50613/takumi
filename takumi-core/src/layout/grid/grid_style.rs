//! A grid's track lists, line names, and areas as Blink's
//! [`GridTrackList`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/style/grid_track_list.h),
//! [`GridTrackSize`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/style/grid_track_size.h),
//! and [`GridPosition`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/style/grid_position.h)
//! hold them, built from takumi's computed style the way Blink's `StyleBuilderConverter` builds
//! them. Without `grid-lanes`.
//!
//! Follows Blink under the notice in LICENSE-CHROMIUM.

use std::ops::RangeInclusive;

use rustc_hash::FxHashMap;

use crate::{
  layout::{
    grid::grid_area::{GridArea, GridSpan},
    layout_style::LayoutLength,
  },
  style::{
    ComputedStyle, Gap, GridDirection, GridLength, GridPlacement, GridPlacementSpan,
    GridRepetitionCount, GridRepetitionKeyword, GridTemplateComponent,
    GridTrackSize as StyleTrackSize, SizingContext,
  },
};

/// Blink's `GridTrackSizingDirection`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum GridTrackSizingDirection {
  ForColumns,
  ForRows,
}

impl GridTrackSizingDirection {
  pub(crate) fn opposite(self) -> Self {
    match self {
      Self::ForColumns => Self::ForRows,
      Self::ForRows => Self::ForColumns,
    }
  }
}

/// A track breadth: a length or keyword, or a flexible `fr`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum TrackBreadth {
  Length(LayoutLength),
  Flex(f32),
}

impl TrackBreadth {
  pub(crate) const AUTO: Self = Self::Length(LayoutLength::Auto);

  pub(crate) fn is_auto(&self) -> bool {
    *self == Self::AUTO
  }

  pub(crate) fn is_flex(&self) -> bool {
    matches!(self, Self::Flex(_))
  }

  pub(crate) fn flex(&self) -> f32 {
    match self {
      Self::Flex(flex) => *flex,
      Self::Length(_) => 0.0,
    }
  }

  pub(crate) fn is_min_content(&self) -> bool {
    *self == Self::Length(LayoutLength::MinContent)
  }

  pub(crate) fn is_max_content(&self) -> bool {
    *self == Self::Length(LayoutLength::MaxContent)
  }

  /// Blink's `HasOnlyFixedAndPercent`.
  pub(crate) fn is_fixed(&self) -> bool {
    matches!(
      self,
      Self::Length(LayoutLength::Fixed(_) | LayoutLength::Percent(_) | LayoutLength::Calculated(_))
    )
  }

  pub(crate) fn has_percent(&self) -> bool {
    matches!(self, Self::Length(length) if length.has_percent())
  }

  /// The length a fixed breadth resolves to, its percentages of `basis`.
  pub(crate) fn length(&self) -> LayoutLength {
    match self {
      Self::Length(length) => length.clone(),
      Self::Flex(_) => LayoutLength::Auto,
    }
  }

  /// Blink's `IsTrackSizeIntrinsic` for a length or `minmax()` track.
  fn is_intrinsic(&self) -> bool {
    matches!(
      self,
      Self::Length(LayoutLength::Auto | LayoutLength::MinContent | LayoutLength::MaxContent)
    )
  }
}

/// Blink's `GridTrackSizeType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GridTrackSizeType {
  Length,
  MinMax,
  FitContent,
}

/// Blink's `GridTrackSize`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct GridTrackSize {
  pub(crate) min_track_breadth: TrackBreadth,
  pub(crate) max_track_breadth: TrackBreadth,
  pub(crate) fit_content_track_breadth: LayoutLength,
  pub(crate) kind: GridTrackSizeType,
}

impl GridTrackSize {
  pub(crate) const AUTO: Self = Self {
    min_track_breadth: TrackBreadth::AUTO,
    max_track_breadth: TrackBreadth::AUTO,
    fit_content_track_breadth: LayoutLength::Fixed(0.0),
    kind: GridTrackSizeType::Length,
  };

  pub(crate) fn length(breadth: TrackBreadth) -> Self {
    Self {
      min_track_breadth: breadth.clone(),
      max_track_breadth: breadth,
      fit_content_track_breadth: LayoutLength::Fixed(0.0),
      kind: GridTrackSizeType::Length,
    }
  }

  /// A `fit-content()` track: auto breadths, its content capped at `breadth`.
  pub(crate) const fn fit_content(breadth: LayoutLength) -> Self {
    Self {
      min_track_breadth: TrackBreadth::AUTO,
      max_track_breadth: TrackBreadth::AUTO,
      fit_content_track_breadth: breadth,
      kind: GridTrackSizeType::FitContent,
    }
  }

  pub(crate) const fn min_max(min: TrackBreadth, max: TrackBreadth) -> Self {
    Self {
      min_track_breadth: min,
      max_track_breadth: max,
      fit_content_track_breadth: LayoutLength::Fixed(0.0),
      kind: GridTrackSizeType::MinMax,
    }
  }

  pub(crate) fn is_fit_content(&self) -> bool {
    self.kind == GridTrackSizeType::FitContent
  }

  /// Blink's `IsTrackDefinitionIntrinsic`.
  pub(crate) fn is_track_definition_intrinsic(&self) -> bool {
    match self.kind {
      GridTrackSizeType::FitContent => true,
      GridTrackSizeType::Length => self.min_track_breadth.is_intrinsic(),
      GridTrackSizeType::MinMax => {
        self.min_track_breadth.is_intrinsic() && self.max_track_breadth.is_intrinsic()
      }
    }
  }

  pub(crate) fn has_percentage(&self) -> bool {
    if self.is_fit_content() {
      return self.fit_content_track_breadth.has_percent();
    }

    self.min_track_breadth.has_percent() || self.max_track_breadth.has_percent()
  }

  pub(crate) fn has_intrinsic_min_track_breadth(&self) -> bool {
    self.min_track_breadth.is_intrinsic() || self.is_fit_content()
  }

  pub(crate) fn has_intrinsic_max_track_breadth(&self) -> bool {
    self.max_track_breadth.is_intrinsic() || self.is_fit_content()
  }

  pub(crate) fn has_auto_min_track_breadth(&self) -> bool {
    self.min_track_breadth.is_auto()
  }

  pub(crate) fn has_auto_max_track_breadth(&self) -> bool {
    self.max_track_breadth.is_auto()
  }

  pub(crate) fn has_max_content_min_track_breadth(&self) -> bool {
    self.min_track_breadth.is_max_content()
  }

  pub(crate) fn has_min_content_min_track_breadth(&self) -> bool {
    self.min_track_breadth.is_min_content()
  }

  pub(crate) fn has_min_or_max_content_min_track_breadth(&self) -> bool {
    self.has_max_content_min_track_breadth() || self.has_min_content_min_track_breadth()
  }

  pub(crate) fn has_max_content_max_track_breadth(&self) -> bool {
    self.max_track_breadth.is_max_content()
  }

  pub(crate) fn has_max_content_or_auto_max_track_breadth(&self) -> bool {
    self.has_max_content_max_track_breadth() || self.has_auto_max_track_breadth()
  }

  pub(crate) fn has_fixed_min_track_breadth(&self) -> bool {
    self.min_track_breadth.is_fixed()
  }

  pub(crate) fn has_fixed_max_track_breadth(&self) -> bool {
    self.max_track_breadth.is_fixed()
  }

  pub(crate) fn has_flex_min_track_breadth(&self) -> bool {
    self.min_track_breadth.is_flex()
  }

  pub(crate) fn has_flex_max_track_breadth(&self) -> bool {
    self.max_track_breadth.is_flex()
  }

  /// Blink's `IsDefinite`.
  pub(crate) fn is_definite(&self) -> bool {
    self.has_fixed_min_track_breadth()
      && self.has_fixed_max_track_breadth()
      && self.min_track_breadth == self.max_track_breadth
  }

  /// The track size takumi's computed `size` is.
  fn of(size: &StyleTrackSize, sizing: &SizingContext) -> Self {
    let breadth = |length: &GridLength| match length {
      GridLength::Fr(flex) => TrackBreadth::Flex(*flex),
      GridLength::Unit(length) => TrackBreadth::Length(length.to_layout_length(sizing)),
      GridLength::MinContent => TrackBreadth::Length(LayoutLength::MinContent),
      GridLength::MaxContent => TrackBreadth::Length(LayoutLength::MaxContent),
    };

    match size {
      StyleTrackSize::Fixed(length) => Self::length(breadth(length)),
      StyleTrackSize::MinMax(min_max) => {
        Self::min_max(breadth(&min_max.min), breadth(&min_max.max))
      }
      StyleTrackSize::FitContent(length) => Self::fit_content(length.to_layout_length(sizing)),
    }
  }
}

/// Blink's `GridTrackRepeater::RepeatType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RepeatType {
  NoRepeat,
  AutoFill,
  AutoFit,
  Integer,
}

/// Blink's `GridTrackRepeater`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GridTrackRepeater {
  pub(crate) repeat_index: usize,
  pub(crate) repeat_size: usize,
  pub(crate) repeat_count: usize,
  pub(crate) repeat_type: RepeatType,
}

/// Blink's `kGridMaxTracks`.
pub(crate) const GRID_MAX_TRACKS: usize = 10_000_000;

/// Blink's `CSSGridIntegerRepeatValue::ClampRepetitions`: `repetitions` of `repeated` tracks or
/// line name sets, at most [`GRID_MAX_TRACKS`] of them in all.
fn clamp_repetitions(repetitions: u32, repeated: usize) -> usize {
  usize::try_from(repetitions)
    .unwrap_or(usize::MAX)
    .min(GRID_MAX_TRACKS / repeated)
}

/// Blink's `GridTrackList`.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct GridTrackList {
  repeaters: Vec<GridTrackRepeater>,
  repeater_track_sizes: Vec<GridTrackSize>,
  auto_repeater_index: Option<usize>,
  track_count_without_auto_repeat: usize,
  has_intrinsic_sized_repeater: bool,
  /// Blink's `GridAxisType::kSubgriddedAxis`: a `subgrid` list, whose repeaters hold line names
  /// and no track sizes.
  is_subgridded_axis: bool,
  /// Blink's `NonAutoRepeatLineCount`.
  non_auto_repeat_line_count: usize,
}

impl GridTrackList {
  /// A list of one repeated `track_size`, as `grid-auto-rows` and `grid-auto-columns` default to.
  pub(crate) fn of_track(track_size: GridTrackSize) -> Self {
    let mut list = Self::default();

    list.add_repeater(&[track_size], RepeatType::NoRepeat, 1);
    list
  }

  pub(crate) fn repeat_count(&self, index: usize, auto_value: usize) -> usize {
    if Some(index) == self.auto_repeater_index {
      return auto_value;
    }

    self.repeaters[index].repeat_count
  }

  pub(crate) fn repeat_size(&self, index: usize) -> usize {
    self.repeaters[index].repeat_size
  }

  pub(crate) fn repeat_type(&self, index: usize) -> RepeatType {
    self.repeaters[index].repeat_type
  }

  pub(crate) fn repeat_track_size(&self, index: usize, n: usize) -> &GridTrackSize {
    &self.repeater_track_sizes[self.repeaters[index].repeat_index + n]
  }

  pub(crate) fn repeater_count(&self) -> usize {
    self.repeaters.len()
  }

  pub(crate) fn track_count_without_auto_repeat(&self) -> usize {
    self.track_count_without_auto_repeat
  }

  pub(crate) fn auto_repeat_track_count(&self) -> usize {
    self
      .auto_repeater_index
      .map_or(0, |index| self.repeaters[index].repeat_size)
  }

  pub(crate) fn has_auto_repeater(&self) -> bool {
    self.auto_repeater_index.is_some()
  }

  /// Blink's `IsSubgriddedAxis`.
  pub(crate) fn is_subgridded_axis(&self) -> bool {
    self.is_subgridded_axis
  }

  /// Blink's `NonAutoRepeatLineCount`.
  pub(crate) fn non_auto_repeat_line_count(&self) -> usize {
    self.non_auto_repeat_line_count
  }

  /// Blink's `AddRepeater` for a track list's track sizes: false when the repeater would hold no
  /// tracks or too many.
  pub(crate) fn add_repeater(
    &mut self,
    track_sizes: &[GridTrackSize],
    repeat_type: RepeatType,
    repeat_count: usize,
  ) -> bool {
    self.add_repeater_of_lines(track_sizes, repeat_type, repeat_count, 1)
  }

  /// Blink's `AddRepeater`, which in a subgridded axis repeats `repeat_number_of_lines` line names
  /// and no track sizes.
  fn add_repeater_of_lines(
    &mut self,
    track_sizes: &[GridTrackSize],
    repeat_type: RepeatType,
    repeat_count: usize,
    repeat_number_of_lines: usize,
  ) -> bool {
    if !self.is_subgridded_axis && (repeat_count == 0 || track_sizes.is_empty()) {
      return false;
    }

    let repeat_size = if self.is_subgridded_axis {
      repeat_number_of_lines
    } else {
      track_sizes.len()
    };
    let available_track_count = GRID_MAX_TRACKS - self.track_count_without_auto_repeat;

    match repeat_type {
      RepeatType::NoRepeat | RepeatType::Integer => {
        if repeat_count == 0 || repeat_size > available_track_count / repeat_count {
          return false;
        }
        // A subgrid's explicit grid is its span in the parent grid, which placement reads instead.
        if !self.is_subgridded_axis {
          self.track_count_without_auto_repeat += repeat_size * repeat_count;
        }
      }
      RepeatType::AutoFill | RepeatType::AutoFit => {
        self.has_intrinsic_sized_repeater = track_sizes
          .iter()
          .any(GridTrackSize::is_track_definition_intrinsic);

        if self.has_auto_repeater() || repeat_size > available_track_count {
          return false;
        }
        self.auto_repeater_index = Some(self.repeaters.len());
      }
    }

    self.repeaters.push(GridTrackRepeater {
      repeat_index: self.repeater_track_sizes.len(),
      repeat_size,
      repeat_count,
      repeat_type,
    });
    self.repeater_track_sizes.extend_from_slice(track_sizes);
    true
  }
}

/// Blink's `NamedGridLinesMap`: each line name's line indices.
pub(crate) type NamedGridLinesMap = FxHashMap<String, LinePositions>;

/// `count` line indices `stride` apart from `low` up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LineRun {
  low: usize,
  stride: usize,
  count: usize,
}

impl LineRun {
  fn high(self) -> usize {
    self.low + self.stride * (self.count - 1)
  }

  fn contains(self, line: usize) -> bool {
    line >= self.low
      && (line - self.low).is_multiple_of(self.stride)
      && (line - self.low) / self.stride < self.count
  }

  /// The run's lines in `lines`, each moved by `shift`, which keeps their order or reverses it.
  fn clip(self, lines: RangeInclusive<usize>, shift: impl Fn(usize) -> usize) -> Option<Self> {
    let skipped = lines.start().saturating_sub(self.low).div_ceil(self.stride);
    let kept_end = lines.end().checked_sub(self.low)? / self.stride + 1;
    let count = kept_end
      .min(self.count)
      .checked_sub(skipped)
      .filter(|&count| count > 0)?;
    let low = shift(self.low + skipped * self.stride);
    let high = shift(self.low + (skipped + count - 1) * self.stride);

    Some(Self {
      low: low.min(high),
      stride: self.stride,
      count,
    })
  }
}

/// One name's line indices, an integer repeat's lines kept as one arithmetic run per name in the
/// repeated set instead of one entry per repetition.
///
/// Blink keeps a name's lines in a vector whose order only its first entry reveals, and that
/// vector is ascending except after an opposite-direction subgrid merges it without a collision,
/// which leaves it descending. So the runs are a set, and `descending` says which end comes first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LinePositions {
  runs: Vec<LineRun>,
  descending: bool,
}

impl LinePositions {
  pub(crate) fn is_empty(&self) -> bool {
    self.runs.is_empty()
  }

  pub(crate) fn contains(&self, line: usize) -> bool {
    self.runs.iter().any(|run| run.contains(line))
  }

  /// The line Blink stores first, as it reads `at(0)`, or 0 when there is none.
  pub(crate) fn first(&self) -> usize {
    let ends = self.runs.iter();

    if self.descending {
      ends.map(|run| run.high()).max()
    } else {
      ends.map(|run| run.low).min()
    }
    .unwrap_or(0)
  }

  pub(crate) fn iter(&self) -> impl Iterator<Item = usize> {
    self
      .runs
      .iter()
      .flat_map(|run| (0..run.count).map(move |index| run.low + index * run.stride))
  }

  pub(crate) fn push(&mut self, line: usize) {
    self.push_run(line, 1, 1);
  }

  /// Adds `count` lines from `first` up, `stride` apart.
  pub(crate) fn push_run(&mut self, first: usize, stride: usize, count: usize) {
    if count == 0 {
      return;
    }
    if let Some(last) = self.runs.last_mut()
      && first > last.high()
      && (last.count == 1 || first - last.high() == last.stride)
      && (count == 1 || stride == first - last.high())
    {
      last.stride = first - last.high();
      last.count += count;
      return;
    }
    self.runs.push(LineRun {
      low: first,
      stride,
      count,
    });
  }

  /// The lines in `lines`, each moved by `shift`, which reverses their order when it maps the
  /// range's start past its end.
  pub(crate) fn clip(
    &self,
    lines: RangeInclusive<usize>,
    shift: impl Fn(usize) -> usize + Copy,
  ) -> Self {
    Self {
      descending: self.descending != (shift(*lines.start()) > shift(*lines.end())),
      runs: self
        .runs
        .iter()
        .filter_map(|run| run.clip(lines.clone(), shift))
        .collect(),
    }
  }

  /// Adds `other`'s lines, which come in the same order, or sets the order when none came before.
  pub(crate) fn append(&mut self, other: &Self) {
    if self.runs.is_empty() {
      self.descending = other.descending;
    }
    self.runs.extend_from_slice(&other.runs);
  }

  /// Adds `existing`'s lines and sorts them, as Blink's merge of a colliding name does.
  pub(crate) fn merge_sorted(&mut self, existing: &Self) {
    self.runs.extend_from_slice(&existing.runs);
    self.descending = false;
  }

  /// Stores the lines from the top when `descending`, as a subgrid opposite its parent does.
  pub(crate) fn set_descending(&mut self, descending: bool) {
    self.descending = descending;
  }
}

impl FromIterator<usize> for LinePositions {
  fn from_iter<I: IntoIterator<Item = usize>>(lines: I) -> Self {
    let mut positions = Self::default();

    for line in lines {
      positions.push(line);
    }
    positions
  }
}

/// Blink's `ComputedGridTrackList`: a track list with its line names.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct ComputedGridTrackList {
  pub(crate) track_list: GridTrackList,
  pub(crate) named_grid_lines: NamedGridLinesMap,
  /// The line names inside the auto repeater, by index in one repetition.
  pub(crate) auto_repeat_named_grid_lines: NamedGridLinesMap,
  /// The line index the auto repeater stands at among the explicit named lines.
  pub(crate) auto_repeat_insertion_point: usize,
}

impl ComputedGridTrackList {
  /// Blink's `IsSubgriddedAxis`.
  pub(crate) fn is_subgridded_axis(&self) -> bool {
    self.track_list.is_subgridded_axis()
  }

  /// Blink's `StyleBuilderConverter::ConvertGridTrackList`.
  fn of(components: Option<&[GridTemplateComponent]>, sizing: &SizingContext) -> Self {
    let mut list = Self::default();
    let Some(components) = components else {
      return list;
    };
    let mut current_named_grid_line = 0;
    let add_names = |map: &mut NamedGridLinesMap, names: &[String], line: usize| {
      add_repeated_names(map, names, line, 1, 1);
    };

    for component in components {
      match component {
        GridTemplateComponent::Subgrid => list.track_list.is_subgridded_axis = true,
        GridTemplateComponent::LineNames(names) => {
          add_names(&mut list.named_grid_lines, names, current_named_grid_line);
          if list.is_subgridded_axis() {
            current_named_grid_line += 1;
            list.track_list.non_auto_repeat_line_count += 1;
            list
              .track_list
              .add_repeater_of_lines(&[], RepeatType::NoRepeat, 1, 1);
          }
        }
        GridTemplateComponent::NameRepeat(GridRepetitionCount::Keyword(_), line_names) => {
          for (index, names) in line_names.iter().enumerate() {
            add_names(&mut list.auto_repeat_named_grid_lines, names, index);
          }
          list
            .track_list
            .add_repeater_of_lines(&[], RepeatType::AutoFill, 1, line_names.len());
          list.auto_repeat_insertion_point = current_named_grid_line;
          current_named_grid_line += 1;
        }
        GridTemplateComponent::NameRepeat(GridRepetitionCount::Count(repetitions), line_names) => {
          let repetitions = clamp_repetitions(*repetitions, line_names.len());

          for (index, names) in line_names.iter().enumerate() {
            add_repeated_names(
              &mut list.named_grid_lines,
              names,
              current_named_grid_line + index,
              line_names.len(),
              repetitions,
            );
          }
          current_named_grid_line += repetitions * line_names.len();
          list.track_list.non_auto_repeat_line_count += repetitions * line_names.len();
          list.track_list.add_repeater_of_lines(
            &[],
            RepeatType::Integer,
            repetitions,
            line_names.len(),
          );
        }
        GridTemplateComponent::Single(size) => {
          current_named_grid_line += 1;
          list
            .track_list
            .add_repeater(&[GridTrackSize::of(size, sizing)], RepeatType::NoRepeat, 1);
        }
        GridTemplateComponent::Repeat(GridRepetitionCount::Keyword(keyword), tracks) => {
          let mut track_sizes = Vec::with_capacity(tracks.len());

          for (index, track) in tracks.iter().enumerate() {
            add_names(&mut list.auto_repeat_named_grid_lines, &track.names, index);
            track_sizes.push(GridTrackSize::of(&track.size, sizing));
          }
          if let Some(end_names) = tracks.last().and_then(|track| track.end_names.as_deref()) {
            add_names(
              &mut list.auto_repeat_named_grid_lines,
              end_names,
              tracks.len(),
            );
          }

          let repeat_type = match keyword {
            GridRepetitionKeyword::AutoFill => RepeatType::AutoFill,
            GridRepetitionKeyword::AutoFit => RepeatType::AutoFit,
          };

          list.track_list.add_repeater(&track_sizes, repeat_type, 1);
          list.auto_repeat_insertion_point = current_named_grid_line;
          current_named_grid_line += 1;
        }
        GridTemplateComponent::Repeat(GridRepetitionCount::Count(repetitions), tracks) => {
          let repetitions = clamp_repetitions(*repetitions, tracks.len());

          for (index, track) in tracks.iter().enumerate() {
            add_repeated_names(
              &mut list.named_grid_lines,
              &track.names,
              current_named_grid_line + index,
              tracks.len(),
              repetitions,
            );
          }
          if let Some(end_names) = tracks.last().and_then(|track| track.end_names.as_deref()) {
            add_repeated_names(
              &mut list.named_grid_lines,
              end_names,
              current_named_grid_line + tracks.len(),
              tracks.len(),
              repetitions,
            );
          }
          current_named_grid_line += repetitions * tracks.len();

          let track_sizes: Vec<_> = tracks
            .iter()
            .map(|track| GridTrackSize::of(&track.size, sizing))
            .collect();

          list
            .track_list
            .add_repeater(&track_sizes, RepeatType::Integer, repetitions);
        }
      }
    }

    list
  }
}

/// Adds each of `names` at `repetitions` lines from `first`, `stride` apart.
fn add_repeated_names(
  map: &mut NamedGridLinesMap,
  names: &[String],
  first: usize,
  stride: usize,
  repetitions: usize,
) {
  for name in names {
    map
      .entry(name.clone())
      .or_default()
      .push_run(first, stride, repetitions);
  }
}

/// Blink's `NamedGridAreaMap`.
pub(crate) type NamedGridAreaMap = FxHashMap<String, GridArea>;

/// Blink's `ComputedGridTemplateAreas`.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct GridTemplateAreas {
  pub(crate) named_areas: NamedGridAreaMap,
  pub(crate) row_count: usize,
  pub(crate) column_count: usize,
  pub(crate) implicit_named_grid_column_lines: NamedGridLinesMap,
  pub(crate) implicit_named_grid_row_lines: NamedGridLinesMap,
}

impl GridTemplateAreas {
  fn of(rows: &[Vec<String>]) -> Option<Self> {
    if rows.is_empty() {
      return None;
    }

    let mut areas = Self {
      row_count: rows.len(),
      column_count: rows.iter().map(Vec::len).max().unwrap_or(0),
      ..Self::default()
    };
    let mut bounds: FxHashMap<&str, (usize, usize, usize, usize)> = FxHashMap::default();

    for (row, cells) in rows.iter().enumerate() {
      for (column, cell) in cells.iter().enumerate() {
        if cell == "." {
          continue;
        }

        let bound = bounds
          .entry(cell.as_str())
          .or_insert((row, row, column, column));

        bound.0 = bound.0.min(row);
        bound.1 = bound.1.max(row);
        bound.2 = bound.2.min(column);
        bound.3 = bound.3.max(column);
      }
    }

    for (name, (row_start, row_end, column_start, column_end)) in bounds {
      areas.named_areas.insert(
        name.to_owned(),
        GridArea {
          rows: GridSpan::translated_definite(row_start, row_end + 1),
          columns: GridSpan::translated_definite(column_start, column_end + 1),
        },
      );
    }
    areas.implicit_named_grid_row_lines = Self::create_implicit_named_grid_lines_from_grid_area(
      &areas.named_areas,
      GridTrackSizingDirection::ForRows,
    );
    areas.implicit_named_grid_column_lines = Self::create_implicit_named_grid_lines_from_grid_area(
      &areas.named_areas,
      GridTrackSizingDirection::ForColumns,
    );

    Some(areas)
  }

  /// Blink's `CreateImplicitNamedGridLinesFromGridArea`.
  pub(crate) fn create_implicit_named_grid_lines_from_grid_area(
    named_areas: &NamedGridAreaMap,
    direction: GridTrackSizingDirection,
  ) -> NamedGridLinesMap {
    let mut named_grid_lines = NamedGridLinesMap::default();

    for (name, area) in named_areas {
      let span = area.span(direction);

      named_grid_lines
        .entry(format!("{name}-start"))
        .or_default()
        .push(span.start_line());
      named_grid_lines
        .entry(format!("{name}-end"))
        .or_default()
        .push(span.end_line());
    }
    named_grid_lines
  }
}

/// Blink's `GridPosition`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum GridPosition {
  #[default]
  Auto,
  /// `<integer> || <custom-ident>`.
  Explicit { integer: i32, name: Option<String> },
  /// `span && [ <integer> || <custom-ident> ]`.
  Span { span: i32, name: Option<String> },
  /// A lone `<custom-ident>`.
  NamedArea(String),
}

impl GridPosition {
  pub(crate) fn of(placement: &GridPlacement) -> Self {
    match placement {
      GridPlacement::Auto => Self::Auto,
      GridPlacement::Line(line) => Self::Explicit {
        integer: i32::from(*line),
        name: None,
      },
      GridPlacement::Span(GridPlacementSpan::Span(span)) => Self::Span {
        span: i32::from(*span),
        name: None,
      },
      GridPlacement::Named(name) => Self::NamedArea(name.clone()),
      GridPlacement::NamedLine(line, name) => Self::Explicit {
        integer: i32::from(*line),
        name: Some(name.clone()),
      },
      GridPlacement::NamedSpan(span, name) => Self::Span {
        span: i32::from(*span),
        name: Some(name.clone()),
      },
    }
  }

  pub(crate) fn is_auto(&self) -> bool {
    *self == Self::Auto
  }

  pub(crate) fn is_span(&self) -> bool {
    matches!(self, Self::Span { .. })
  }

  /// Blink's `ShouldBeResolvedAgainstOppositePosition`.
  pub(crate) fn should_be_resolved_against_opposite_position(&self) -> bool {
    self.is_auto() || self.is_span()
  }
}

/// What a grid container's style says of its grid.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct GridStyle {
  pub(crate) template_columns: ComputedGridTrackList,
  pub(crate) template_rows: ComputedGridTrackList,
  pub(crate) auto_columns: GridTrackList,
  pub(crate) auto_rows: GridTrackList,
  pub(crate) template_areas: Option<GridTemplateAreas>,
  /// Whether auto-placement fills columns before rows.
  pub(crate) is_column_auto_flow: bool,
  pub(crate) is_dense_auto_flow: bool,
  /// Whether `column-gap` and `row-gap` are `normal`, Blink's `ColumnGap` and `RowGap` being
  /// none, which a subgrid reads as its parent's gap.
  pub(crate) is_column_gap_normal: bool,
  pub(crate) is_row_gap_normal: bool,
}

impl GridStyle {
  pub(crate) fn of(style: &ComputedStyle, sizing: &SizingContext) -> Self {
    let auto_tracks = |sizes: Option<&[StyleTrackSize]>| {
      let mut list = GridTrackList::default();
      let sizes: Vec<_> = sizes
        .unwrap_or_default()
        .iter()
        .map(|size| GridTrackSize::of(size, sizing))
        .collect();

      if !list.add_repeater(&sizes, RepeatType::NoRepeat, 1) {
        list = GridTrackList::of_track(GridTrackSize::AUTO);
      }
      list
    };
    let grid = &style.misc2_data;

    Self {
      template_columns: ComputedGridTrackList::of(grid.grid_template_columns.as_deref(), sizing),
      template_rows: ComputedGridTrackList::of(grid.grid_template_rows.as_deref(), sizing),
      auto_columns: auto_tracks(grid.grid_auto_columns.as_deref()),
      auto_rows: auto_tracks(grid.grid_auto_rows.as_deref()),
      template_areas: grid
        .grid_template_areas
        .as_ref()
        .and_then(|areas| GridTemplateAreas::of(&areas.0)),
      is_column_auto_flow: grid.grid_auto_flow.direction == GridDirection::Column,
      is_dense_auto_flow: grid.grid_auto_flow.dense,
      is_column_gap_normal: style.misc1_data.column_gap == Gap::Normal,
      is_row_gap_normal: style.misc3_data.row_gap == Gap::Normal,
    }
  }

  /// Whether `direction`'s gap is `normal`.
  pub(crate) fn is_gap_normal(&self, direction: GridTrackSizingDirection) -> bool {
    match direction {
      GridTrackSizingDirection::ForColumns => self.is_column_gap_normal,
      GridTrackSizingDirection::ForRows => self.is_row_gap_normal,
    }
  }

  /// Blink's `TemplateTracks`.
  pub(crate) fn template_tracks(
    &self,
    direction: GridTrackSizingDirection,
  ) -> &ComputedGridTrackList {
    match direction {
      GridTrackSizingDirection::ForColumns => &self.template_columns,
      GridTrackSizingDirection::ForRows => &self.template_rows,
    }
  }

  /// Blink's `AutoTracks`.
  pub(crate) fn auto_tracks(&self, direction: GridTrackSizingDirection) -> &GridTrackList {
    match direction {
      GridTrackSizingDirection::ForColumns => &self.auto_columns,
      GridTrackSizingDirection::ForRows => &self.auto_rows,
    }
  }
}

#[cfg(test)]
mod tests {
  use super::LinePositions;

  #[test]
  fn a_repeated_name_is_one_run() {
    let mut positions = LinePositions::default();

    positions.push_run(3, 6, 10_000_000);
    positions.push_run(4, 6, 10_000_000);

    assert_eq!(positions.runs.len(), 2);
    assert!(positions.contains(3 + 6 * 9_999_999));
    assert!(!positions.contains(3 + 6 * 10_000_000));
    assert!(!positions.contains(5));
    assert_eq!(positions.first(), 3);
  }

  /// `10px repeat(2, [a] 10px) 10px` names lines 1 and 2. An opposite-direction subgrid over all
  /// four tracks stores them as 3 then 2, and Blink resolves the first stored line, 3. A colliding
  /// subgrid name sorts the merge, so the lowest line comes first.
  #[test]
  fn a_reversed_merge_keeps_blinks_order() {
    let parent: LinePositions = [1, 2].into_iter().collect();
    let mut merged = parent.clip(0..=4, |line| 4 - line);

    assert_eq!(merged.first(), 3);

    merged.merge_sorted(&[0].into_iter().collect());
    assert_eq!(merged.first(), 0);
    assert!(merged.contains(2) && merged.contains(0) && !merged.contains(1));
  }

  /// `repeat(3, [a] 10px [a] 10px)` stores `a` as lines 0 to 5, two runs interleaved. A subgrid on
  /// lines 1 to 4 keeps 1 to 4 as its 0 to 3, and Blink's first is the lowest, 0.
  #[test]
  fn interleaved_runs_keep_the_lowest_first() {
    let mut positions = LinePositions::default();

    positions.push_run(0, 2, 3);
    positions.push_run(1, 2, 3);
    assert_eq!(positions.clip(1..=4, |line| line - 1).first(), 0);
  }

  /// An inherited `[0, 2, 4]` merged with a local `a` at 1 sorts to Blink's `[0, 1, 2, 4]`. A
  /// same-direction nested subgrid on lines 1 to 4 keeps them as its 0, 1, and 3, and resolves the
  /// lowest, 0.
  #[test]
  fn a_nested_subgrid_clips_a_sorted_merge_to_its_lowest_line() {
    let mut merged = LinePositions::default();

    merged.push_run(0, 2, 3);
    merged.merge_sorted(&[1].into_iter().collect());
    assert_eq!(merged.first(), 0);
    assert_eq!(merged.clip(1..=4, |line| line - 1).first(), 0);
  }

  /// A reversed `[5, 2]` split at an auto repeater's insertion point 3, with one auto track, is
  /// Blink's `[6, 2]`, so its first line is 6, not 2.
  #[test]
  fn a_reversed_list_split_around_auto_tracks_keeps_its_order() {
    let parent: LinePositions = [1, 4].into_iter().collect();
    let inherited = parent.clip(0..=6, |line| 6 - line);
    let mut kept = inherited.clip(0..=2, |line| line);

    assert_eq!(inherited.first(), 5);
    kept.append(&inherited.clip(3..=5, |line| line + 1));
    assert_eq!(kept.first(), 6);
  }

  #[test]
  fn consecutive_lines_join_into_one_run() {
    let positions: LinePositions = [2, 4, 6, 8].into_iter().collect();

    assert_eq!(positions.runs.len(), 1);
    assert_eq!(positions.iter().collect::<Vec<_>>(), [2, 4, 6, 8]);
  }
}
