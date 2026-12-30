//! What a grid container's style says of its tracks, lines, and areas, as Blink's
//! `StyleBuilderConverter` builds them.
//!
//! Follows Blink under the notice in LICENSE-CHROMIUM.

use rustc_hash::FxHashMap;

use super::{
  Axes, Axis,
  line_names::{NamedLines, add_names},
  lines::{GridArea, GridSpan},
};
use crate::{
  layout::layout_style::LayoutLength,
  layout_unit::LayoutUnit,
  style::{
    ComputedStyle, Gap, GridDirection, GridLength, GridPlacement, GridPlacementSpan,
    GridRepetitionCount, GridRepetitionKeyword, GridTemplateComponent,
    GridTrackSize as StyleTrackSize, SizingContext,
  },
};

/// Blink's `kGridMaxTracks`.
pub(super) const GRID_MAX_TRACKS: usize = 10_000_000;

/// A track breadth: a length or keyword, or a flexible `fr`.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum TrackBreadth {
  Length(LayoutLength),
  Flex(f32),
}

impl TrackBreadth {
  pub(super) const AUTO: Self = Self::Length(LayoutLength::Auto);
  pub(super) const MAX_CONTENT: Self = Self::Length(LayoutLength::MaxContent);

  fn of(length: &GridLength, sizing: &SizingContext) -> Self {
    match length {
      GridLength::Fr(flex) => Self::Flex(*flex),
      GridLength::Unit(length) => Self::Length(length.to_layout_length(sizing)),
      GridLength::MinContent => Self::Length(LayoutLength::MinContent),
      GridLength::MaxContent => Self::MAX_CONTENT,
    }
  }

  pub(super) fn is_auto(&self) -> bool {
    *self == Self::AUTO
  }

  pub(super) fn is_max_content(&self) -> bool {
    *self == Self::MAX_CONTENT
  }

  pub(super) fn is_min_or_max_content(&self) -> bool {
    self.is_max_content() || *self == Self::Length(LayoutLength::MinContent)
  }

  /// Blink's `IsTrackSizeIntrinsic`.
  pub(super) fn is_intrinsic(&self) -> bool {
    self.is_auto() || self.is_min_or_max_content()
  }

  /// The factor of a flexible breadth.
  pub(super) fn flex(&self) -> Option<f32> {
    match self {
      Self::Flex(flex) => Some(*flex),
      Self::Length(_) => None,
    }
  }

  pub(super) fn has_percent(&self) -> bool {
    matches!(self, Self::Length(length) if length.has_percent())
  }

  /// Blink's `HasOnlyFixedAndPercent`.
  pub(super) fn is_fixed(&self) -> bool {
    matches!(
      self,
      Self::Length(LayoutLength::Fixed(_) | LayoutLength::Percent(_) | LayoutLength::Calculated(_))
    )
  }

  /// The size of a fixed breadth, its percentages of `basis`.
  pub(super) fn resolve(&self, basis: Option<LayoutUnit>) -> Option<LayoutUnit> {
    match self {
      Self::Length(length) if self.is_fixed() => Some(length.resolve_or_zero(basis)),
      _ => None,
    }
  }
}

/// Blink's `GridTrackSize`. A `fit-content()` track has `auto` breadths and a limit.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct TrackSize {
  pub(super) min: TrackBreadth,
  pub(super) max: TrackBreadth,
  pub(super) fit_content: Option<LayoutLength>,
}

impl TrackSize {
  pub(super) const AUTO: Self = Self {
    min: TrackBreadth::AUTO,
    max: TrackBreadth::AUTO,
    fit_content: None,
  };

  fn of(size: &StyleTrackSize, sizing: &SizingContext) -> Self {
    let (min, max) = match size {
      StyleTrackSize::Fixed(length) => (length, length),
      StyleTrackSize::MinMax(sizes) => (&sizes.min, &sizes.max),
      StyleTrackSize::FitContent(length) => {
        return Self {
          fit_content: Some(length.to_layout_length(sizing)),
          ..Self::AUTO
        };
      }
    };

    Self {
      min: TrackBreadth::of(min, sizing),
      max: TrackBreadth::of(max, sizing),
      fit_content: None,
    }
  }

  /// Blink's `IsTrackDefinitionIntrinsic`.
  pub(super) fn is_intrinsic(&self) -> bool {
    self.min.is_intrinsic() && self.max.is_intrinsic()
  }

  pub(super) fn is_definite(&self) -> bool {
    self.min.is_fixed() && self.min == self.max
  }

  pub(super) fn has_percent(&self) -> bool {
    self.min.has_percent()
      || self.max.has_percent()
      || self
        .fit_content
        .as_ref()
        .is_some_and(LayoutLength::has_percent)
  }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Repeat {
  Count(usize),
  AutoFill,
  AutoFit,
}

/// Blink's `GridTrackRepeater`: `size` tracks from `first_track` of the list, or line name sets in
/// a subgridded axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Repeater {
  first_track: usize,
  pub(super) size: usize,
  pub(super) repeat: Repeat,
}

impl Repeater {
  /// The tracks of every repetition, an auto repeater repeating `auto_repetitions` times.
  pub(super) fn track_count(&self, auto_repetitions: usize) -> usize {
    match self.repeat {
      Repeat::Count(count) => count * self.size,
      Repeat::AutoFill | Repeat::AutoFit => auto_repetitions * self.size,
    }
  }
}

/// Blink's `GridTrackList`.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct TrackList {
  pub(super) repeaters: Vec<Repeater>,
  tracks: Vec<TrackSize>,
  /// The tracks or line name sets in one repetition of the auto repeater.
  pub(super) auto_repeat_size: Option<usize>,
  pub(super) track_count_without_auto_repeat: usize,
  /// Whether the list is a `subgrid` one, which names lines and holds no tracks.
  pub(super) is_subgridded: bool,
}

impl TrackList {
  fn auto_tracks(sizes: Option<&[StyleTrackSize]>, sizing: &SizingContext) -> Self {
    let sizes: Vec<_> = sizes
      .unwrap_or_default()
      .iter()
      .map(|size| TrackSize::of(size, sizing))
      .collect();
    let mut list = Self::default();

    list.add(Repeat::Count(1), sizes.len(), sizes);
    if list.repeaters.is_empty() {
      list.add(Repeat::Count(1), 1, vec![TrackSize::AUTO]);
    }
    list
  }

  /// The size of track `index` in a repetition of `repeater`.
  pub(super) fn track(&self, repeater: &Repeater, index: usize) -> &TrackSize {
    &self.tracks[repeater.first_track + index]
  }

  /// Blink's `AddRepeater`, which leaves out one with no tracks or too many.
  fn add(&mut self, repeat: Repeat, size: usize, tracks: Vec<TrackSize>) {
    let available = GRID_MAX_TRACKS - self.track_count_without_auto_repeat;

    if !self.is_subgridded && tracks.is_empty() {
      return;
    }
    if let Repeat::Count(count) = repeat {
      if count == 0 || size > available / count {
        return;
      }
      // A subgrid's explicit grid is its span in the parent grid, which placement reads instead.
      if !self.is_subgridded {
        self.track_count_without_auto_repeat += size * count;
      }
    } else if self.auto_repeat_size.is_some() || size > available {
      return;
    } else {
      self.auto_repeat_size = Some(size);
    }

    self.repeaters.push(Repeater {
      first_track: self.tracks.len(),
      size,
      repeat,
    });
    self.tracks.extend(tracks);
  }
}

/// Blink's `ComputedGridTrackList`: a track list with its line names.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct TemplateTracks {
  pub(super) list: TrackList,
  pub(super) named_lines: NamedLines,
  /// The line names inside the auto repeater, by index in one repetition.
  pub(super) auto_repeat_named_lines: NamedLines,
  /// The line the auto repeater stands at, itself counted as one track.
  pub(super) insertion_point: usize,
  /// The lines outside the auto repeater.
  pub(super) line_count: usize,
}

impl TemplateTracks {
  /// Blink's `ConvertGridTrackList`.
  fn of(components: Option<&[GridTemplateComponent]>, sizing: &SizingContext) -> Self {
    let mut list = Self::default();
    let mut line = 0;

    for component in components.unwrap_or_default() {
      match component {
        GridTemplateComponent::Subgrid => list.list.is_subgridded = true,
        GridTemplateComponent::LineNames(names) => {
          add_names(&mut list.named_lines, names, line, 1, 1);
          if list.list.is_subgridded {
            line += 1;
            list.line_count += 1;
          }
        }
        GridTemplateComponent::NameRepeat(repetitions, names) => {
          let names = names.iter().map(Vec::as_slice).enumerate();

          list.repeat(repetitions, names.len(), names, Vec::new(), &mut line);
        }
        GridTemplateComponent::Single(size) => {
          list
            .list
            .add(Repeat::Count(1), 1, vec![TrackSize::of(size, sizing)]);
          line += 1;
        }
        GridTemplateComponent::Repeat(repetitions, tracks) => {
          let end_names = tracks.last().and_then(|track| track.end_names.as_deref());
          let names = tracks
            .iter()
            .map(|track| track.names.as_slice())
            .chain(end_names)
            .enumerate();
          let sizes = tracks
            .iter()
            .map(|track| TrackSize::of(&track.size, sizing))
            .collect();

          list.repeat(repetitions, tracks.len(), names, sizes, &mut line);
        }
      }
    }
    list
  }

  /// Adds a `repeat()` of `size` tracks or line name sets at `line`, `names` by line in it.
  fn repeat<'a>(
    &mut self,
    repetitions: &GridRepetitionCount,
    size: usize,
    names: impl Iterator<Item = (usize, &'a [String])>,
    tracks: Vec<TrackSize>,
    line: &mut usize,
  ) {
    let repeat = match repetitions {
      GridRepetitionCount::Keyword(GridRepetitionKeyword::AutoFill) => Repeat::AutoFill,
      GridRepetitionCount::Keyword(GridRepetitionKeyword::AutoFit) => Repeat::AutoFit,
      // Blink's `ClampRepetitions`.
      GridRepetitionCount::Count(count) => Repeat::Count(
        usize::try_from(*count)
          .unwrap_or(usize::MAX)
          .min(GRID_MAX_TRACKS / size),
      ),
    };

    self.list.add(repeat, size, tracks);
    if let Repeat::Count(count) = repeat {
      for (index, names) in names {
        add_names(&mut self.named_lines, names, *line + index, size, count);
      }
      *line += count * size;
      self.line_count += count * size;
    } else {
      for (index, names) in names {
        add_names(&mut self.auto_repeat_named_lines, names, index, 1, 1);
      }
      self.insertion_point = *line;
      *line += 1;
    }
  }
}

/// Blink's `ComputedGridTemplateAreas`.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct TemplateAreas {
  pub(super) named: FxHashMap<String, GridArea>,
  pub(super) track_count: Axes<usize>,
}

impl TemplateAreas {
  fn of(rows: &[Vec<String>]) -> Option<Self> {
    let mut named: FxHashMap<String, GridArea> = FxHashMap::default();
    let cells = rows.iter().enumerate().flat_map(|(row, cells)| {
      let cells = cells.iter().enumerate();

      cells.map(move |(column, name)| (row as i32, column as i32, name))
    });

    for (row, column, name) in cells.filter(|(.., name)| *name != ".") {
      let cell = Axes {
        columns: GridSpan::definite(column, column + 1),
        rows: GridSpan::definite(row, row + 1),
      };

      if let Some(area) = named.get_mut(name) {
        *area = Axes::of(|axis| {
          GridSpan::definite(
            area[axis].start.min(cell[axis].start),
            area[axis].end.max(cell[axis].end),
          )
        });
      } else {
        named.insert(name.clone(), cell);
      }
    }

    (!rows.is_empty()).then(|| Self {
      named,
      track_count: Axes {
        columns: rows.iter().map(Vec::len).max().unwrap_or(0),
        rows: rows.len(),
      },
    })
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
    let explicit = |line: i16, name| Self::Explicit {
      integer: i32::from(line),
      name,
    };

    match placement {
      GridPlacement::Auto => Self::Auto,
      GridPlacement::Line(line) => explicit(*line, None),
      GridPlacement::NamedLine(line, name) => explicit(*line, Some(name.clone())),
      GridPlacement::Span(GridPlacementSpan::Span(span)) => Self::Span {
        span: i32::from(*span),
        name: None,
      },
      GridPlacement::NamedSpan(span, name) => Self::Span {
        span: i32::from(*span),
        name: Some(name.clone()),
      },
      GridPlacement::Named(name) => Self::NamedArea(name.clone()),
    }
  }
}

/// What a grid container's style says of one axis.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct AxisStyle {
  pub(super) template: TemplateTracks,
  pub(super) auto_tracks: TrackList,
  /// Whether the gap is `normal`, which a subgrid reads as its parent's.
  pub(super) is_gap_normal: bool,
}

/// What a grid container's style says of its grid.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct GridStyle {
  pub(super) axes: Axes<AxisStyle>,
  pub(super) areas: Option<TemplateAreas>,
  /// Whether auto-placement fills columns before rows.
  pub(super) fills_columns: bool,
  pub(super) is_dense: bool,
}

impl GridStyle {
  pub(crate) fn of(style: &ComputedStyle, sizing: &SizingContext) -> Self {
    let grid = &style.misc2_data;

    Self {
      axes: Axes::of(|axis| {
        let (template, auto_tracks, gap) = match axis {
          Axis::Columns => (
            &grid.grid_template_columns,
            &grid.grid_auto_columns,
            &style.misc1_data.column_gap,
          ),
          Axis::Rows => (
            &grid.grid_template_rows,
            &grid.grid_auto_rows,
            &style.misc3_data.row_gap,
          ),
        };

        AxisStyle {
          template: TemplateTracks::of(template.as_deref(), sizing),
          auto_tracks: TrackList::auto_tracks(auto_tracks.as_deref(), sizing),
          is_gap_normal: *gap == Gap::Normal,
        }
      }),
      areas: grid
        .grid_template_areas
        .as_ref()
        .and_then(|areas| TemplateAreas::of(&areas.0)),
      fills_columns: grid.grid_auto_flow.direction == GridDirection::Column,
      is_dense: grid.grid_auto_flow.dense,
    }
  }
}
