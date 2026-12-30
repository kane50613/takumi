//! The lines a name stands for.

use std::{cmp::Reverse, collections::HashMap, ops::RangeInclusive};

use xxhash_rust::xxh3::Xxh3DefaultBuilder;

/// Blink's `NamedGridLinesMap`: each line name's lines.
pub(super) type NamedLines = HashMap<String, LinePositions, Xxh3DefaultBuilder>;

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

  /// The first line from `line` on, for a `line` no higher than the last.
  fn next(self, line: usize) -> usize {
    self.low + line.saturating_sub(self.low).div_ceil(self.stride) * self.stride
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

  /// The `count`th distinct line from `from` on, or how many of the count the lines don't hold.
  ///
  /// Runs of one stride hold the same lines in each stride, so it counts those strides at once and
  /// costs the runs, not the lines.
  pub(super) fn nth_from(&self, from: usize, mut count: usize) -> Result<usize, usize> {
    let mut pending: Vec<_> = self
      .runs
      .iter()
      .filter(|run| run.high() >= from)
      .copied()
      .collect();

    pending.sort_unstable_by_key(|run| Reverse(run.low));

    let mut active: Vec<LineRun> = Vec::new();
    let mut residues = Vec::new();
    let mut line = from;

    loop {
      while let Some(run) = pending.pop_if(|run| run.low <= line) {
        active.push(run);
      }
      active.retain(|run| run.high() >= line);

      let upcoming = pending.last().map(|run| run.low);
      let Some(stride) = active.first().map(|run| run.stride) else {
        let Some(low) = upcoming else {
          return Err(count);
        };

        line = low;
        continue;
      };
      // Up to here the active runs stay the same.
      let boundary = active
        .iter()
        .map(|run| run.high() + 1)
        .chain(upcoming)
        .min()
        .unwrap_or(line);
      let strides = (boundary - line) / stride;

      if strides > 1 && count > active.len() && active.iter().all(|run| run.stride == stride) {
        residues.clear();
        residues.extend(active.iter().map(|run| run.low % stride));
        residues.sort_unstable();
        residues.dedup();

        let skipped = strides.min((count - 1) / residues.len());

        line += skipped * stride;
        count -= skipped * residues.len();
      }

      match active.iter().map(|run| run.next(line)).min() {
        Some(next) if next < boundary => {
          count -= 1;
          if count == 0 {
            return Ok(next);
          }
          line = next + 1;
        }
        _ => line = boundary,
      }
    }
  }

  /// How many distinct lines there are from `from` on.
  fn count_from(&self, from: usize) -> usize {
    match self.nth_from(from, usize::MAX) {
      Ok(_) => usize::MAX,
      Err(left) => usize::MAX - left,
    }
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

/// A name's lines counted up to each stretch of them, so that a look-up reads only the stretch it
/// lands in.
#[derive(Debug)]
pub(super) struct LineIndex {
  /// The runs whose ranges overlap, by first line, with their last line and the lines before them.
  groups: Vec<(LinePositions, usize, usize)>,
  total: usize,
}

impl LineIndex {
  pub(super) fn new(lines: &LinePositions) -> Self {
    let mut runs = lines.runs.clone();

    runs.sort_unstable_by_key(|run| run.low);

    let mut groups: Vec<(LinePositions, usize, usize)> = Vec::new();

    for run in runs {
      match groups.last_mut() {
        Some((group, high, _)) if run.low <= *high => {
          group.runs.push(run);
          *high = run.high().max(*high);
        }
        _ => {
          let group = LinePositions {
            runs: vec![run],
            descending: false,
          };

          groups.push((group, run.high(), 0));
        }
      }
    }

    let mut total = 0;

    for (group, _, before) in &mut groups {
      *before = total;
      total += group.count_from(0);
    }
    Self { groups, total }
  }

  /// How many lines come before `line`.
  pub(super) fn rank(&self, line: usize) -> usize {
    let next = self.groups.partition_point(|&(_, high, _)| high < line);

    match self.groups.get(next) {
      Some((group, _, before)) => before + group.count_from(0) - group.count_from(line),
      None => self.total,
    }
  }

  /// The line `rank` lines come before.
  pub(super) fn select(&self, rank: usize) -> Option<usize> {
    let next = self.groups.partition_point(|&(.., before)| before <= rank);
    let (group, _, before) = self.groups.get(next.checked_sub(1)?)?;

    group.nth_from(0, rank - before + 1).ok()
  }
}

#[cfg(test)]
mod tests {
  use std::hash::BuildHasher;

  use xxhash_rust::xxh3::Xxh3DefaultBuilder;

  use super::{LineIndex, LinePositions};

  impl LinePositions {
    pub(crate) fn contains(&self, line: usize) -> bool {
      self.nth_from(line, 1) == Ok(line)
    }
  }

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
  fn the_nth_line_is_the_nth_distinct_one() {
    let mut positions = LinePositions::default();

    for (first, stride, count) in [(0, 3, 40), (1, 3, 40), (0, 3, 10), (5, 1, 2), (200, 7, 3)] {
      positions.runs.push(super::LineRun {
        low: first,
        stride,
        count,
      });
    }

    let mut lines: Vec<_> = positions.iter().collect();

    lines.sort_unstable();
    lines.dedup();

    let index = LineIndex::new(&positions);

    for from in 0..220 {
      let rest: Vec<_> = lines.iter().filter(|&&line| line >= from).collect();

      for count in 1..rest.len() + 3 {
        let expected = rest
          .get(count - 1)
          .map(|&&line| line)
          .ok_or_else(|| count - rest.len());

        assert_eq!(positions.nth_from(from, count), expected, "{from} {count}");
        assert_eq!(
          index.select(index.rank(from) + count - 1),
          expected.ok(),
          "{from} {count}"
        );
      }
    }
  }

  #[test]
  fn consecutive_lines_join_into_one_run() {
    let positions: LinePositions = [2, 4, 6, 8].into_iter().collect();

    assert_eq!(positions.runs.len(), 1);
    assert_eq!(positions.iter().collect::<Vec<_>>(), [2, 4, 6, 8]);
  }

  #[test]
  fn named_lines_use_xxh3() {
    let names = super::NamedLines::default();
    let name = "content-start";

    assert_eq!(
      names.hasher().hash_one(name),
      Xxh3DefaultBuilder::new().hash_one(name)
    );
  }

  #[test]
  fn names_with_a_shared_prefix_keep_their_own_lines() {
    let mut names = super::NamedLines::default();
    let start = String::from("content-start");
    let end = String::from("content-end");

    super::add_names(&mut names, &[start], 1, 3, 3);
    super::add_names(&mut names, &[end], 3, 3, 3);

    assert_eq!(names["content-start"].iter().collect::<Vec<_>>(), [1, 4, 7]);
    assert_eq!(names["content-end"].iter().collect::<Vec<_>>(), [3, 6, 9]);
    assert!(!names.contains_key("content"));
  }
}
