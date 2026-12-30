//! The lines a name stands for.

use std::ops::RangeInclusive;

use rustc_hash::FxHashMap;

/// Blink's `NamedGridLinesMap`: each line name's lines.
pub(super) type NamedLines = FxHashMap<String, LinePositions>;

/// Adds each of `names` at `repetitions` lines from `first`, `stride` apart.
pub(super) fn add_names(
  map: &mut NamedLines,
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
pub(super) struct LinePositions {
  runs: Vec<LineRun>,
  descending: bool,
}

impl LinePositions {
  pub(super) fn is_empty(&self) -> bool {
    self.runs.is_empty()
  }

  pub(super) fn contains(&self, line: usize) -> bool {
    self.runs.iter().any(|run| run.contains(line))
  }

  /// The line Blink stores first, as it reads `at(0)`, or 0 when there is none.
  pub(super) fn first(&self) -> usize {
    let ends = self.runs.iter();

    if self.descending {
      ends.map(|run| run.high()).max()
    } else {
      ends.map(|run| run.low).min()
    }
    .unwrap_or(0)
  }

  pub(super) fn iter(&self) -> impl Iterator<Item = usize> {
    self
      .runs
      .iter()
      .flat_map(|run| (0..run.count).map(move |index| run.low + index * run.stride))
  }

  /// Adds `count` lines from `first` up, `stride` apart.
  pub(super) fn push_run(&mut self, first: usize, stride: usize, count: usize) {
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
  pub(super) fn clip(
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
  pub(super) fn append(&mut self, other: &Self) {
    if self.runs.is_empty() {
      self.descending = other.descending;
    }
    self.runs.extend_from_slice(&other.runs);
  }

  /// Adds `existing`'s lines and sorts them, as Blink's merge of a colliding name does.
  pub(super) fn merge_sorted(&mut self, existing: &Self) {
    self.runs.extend_from_slice(&existing.runs);
    self.descending = false;
  }

  /// Stores the lines from the top when `descending`, as a subgrid opposite its parent does.
  pub(super) fn set_descending(&mut self, descending: bool) {
    self.descending = descending;
  }
}

#[cfg(test)]
mod tests {
  use super::LinePositions;

  impl FromIterator<usize> for LinePositions {
    fn from_iter<I: IntoIterator<Item = usize>>(lines: I) -> Self {
      let mut positions = Self::default();

      for line in lines {
        positions.push_run(line, 1, 1);
      }
      positions
    }
  }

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
