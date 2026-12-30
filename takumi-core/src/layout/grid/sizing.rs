//! Blink's [`GridTrackSizingAlgorithm`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/grid/grid_track_sizing_algorithm.cc),
//! sets standing for the tracks they hold.
//! <https://drafts.csswg.org/css-grid-2/#algo-track-sizing>
//!
//! Follows Blink under the notice in LICENSE-CHROMIUM.

use super::{
  Axis,
  item::GridItem,
  tracks::{GridSet, GridTracks, TrackProperties},
};
use crate::{
  layout::content_alignment::{ContentAlignment, ContentDistribution, ContentPosition},
  layout_unit::LayoutUnit,
  sort_key::{sort_by, sort_by_key},
};

/// Blink's `GridItemContributionType`, in the order the sets grow by them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Contribution {
  IntrinsicMinimums,
  ContentBasedMinimums,
  MaxContentMinimums,
  IntrinsicMaximums,
  MaxContentMaximums,
  FreeSpace,
}

impl Contribution {
  const MINIMUMS: [Self; 3] = [
    Self::IntrinsicMinimums,
    Self::ContentBasedMinimums,
    Self::MaxContentMinimums,
  ];
  const MAXIMUMS: [Self; 2] = [Self::IntrinsicMaximums, Self::MaxContentMaximums];

  /// Whether it grows the growth limits rather than the base sizes.
  fn grows_limits(self) -> bool {
    Self::MAXIMUMS.contains(&self)
  }

  /// Blink's `IsContributionAppliedToSet`.
  fn grows(self, set: &GridSet) -> bool {
    let (min, max) = (&set.size.min, &set.size.max);

    match self {
      Self::IntrinsicMinimums => min.is_intrinsic(),
      Self::ContentBasedMinimums => min.is_min_or_max_content(),
      Self::MaxContentMinimums => min.is_max_content(),
      Self::IntrinsicMaximums => max.is_intrinsic(),
      Self::MaxContentMaximums => max.is_max_content() || max.is_auto(),
      Self::FreeSpace => true,
    }
  }

  /// Blink's `ShouldUsedSizeGrowBeyondLimit`.
  fn grows_beyond_limit(self, set: &GridSet) -> bool {
    let max = &set.size.max;

    match self {
      Self::IntrinsicMinimums | Self::ContentBasedMinimums => max.is_intrinsic(),
      Self::MaxContentMinimums => max.is_max_content() || max.is_auto(),
      _ => false,
    }
  }

  /// Blink's `GrowthPotentialForSet`, none for an infinite one.
  fn potential(self, set: &GridSet, enforces_infinitely_growable: bool) -> Option<LayoutUnit> {
    let increase = set.item_incurred_increase.unwrap_or_default();

    if self == Self::FreeSpace {
      return Some(set.definite_growth_limit() - set.base_size);
    }
    if !self.grows_limits() {
      return Some(set.growth_limit? - (set.base_size + increase));
    }
    if enforces_infinitely_growable && set.growth_limit.is_some() && !set.is_infinitely_growable {
      return Some(LayoutUnit::ZERO);
    }
    set
      .fit_content_limit
      .map(|limit| (limit - set.definite_growth_limit() - increase).clamp_negative_to_zero())
  }
}

/// Blink's `SizingConstraint`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SizingConstraint {
  Layout,
  MaxContent,
  MinContent,
}

fn are_equal(a: f32, b: f32) -> bool {
  (a - b).abs() < f32::EPSILON
}

/// Blink's `ExtraSpaceShare`: the space left to share out among sets by their part of `ratios`,
/// the tracks they hold or their flex factors.
struct Shares {
  extra: LayoutUnit,
  growable_tracks: usize,
  ratios: f32,
  is_by_flex: bool,
}

impl Shares {
  /// The share of `set`, which may grow by `potential`.
  fn take(&mut self, set: &GridSet, potential: Option<LayoutUnit>) -> LayoutUnit {
    if potential == Some(LayoutUnit::ZERO) {
      return LayoutUnit::ZERO;
    }

    let mut track_count = set.track_count;
    let ratio = if self.is_by_flex {
      set.flex_factor()
    } else {
      track_count as f32
    }
    .min(self.ratios);
    let extra = self.extra.raw_value();
    let mut share = if are_equal(ratio, self.ratios) {
      track_count = self.growable_tracks;
      self.extra
    } else if self.is_by_flex {
      LayoutUnit::from_raw_value((extra as f32 * ratio / self.ratios) as i32)
    } else {
      LayoutUnit::from_raw_value((i64::from(extra) * ratio as i64 / self.ratios as i64) as i32)
    };

    if let Some(potential) = potential {
      share = share.min(potential);
    }
    self.growable_tracks = self.growable_tracks.saturating_sub(track_count);
    self.ratios -= ratio;
    self.extra -= share;
    share
  }
}

/// Blink's `DistributeExtraSpaceToSets`: `extra` space, infinite when none, over the sets `growing`,
/// by flex factor when `flex_factors` has their sum, and what is left over those in `beyond_limit`.
fn distribute(
  sets: &mut [GridSet],
  extra: Option<LayoutUnit>,
  flex_factors: Option<f32>,
  contribution: Contribution,
  growing: &[usize],
  beyond_limit: &[usize],
) {
  let Some(extra) = extra else {
    for &index in growing {
      sets[index].item_incurred_increase = contribution.potential(&sets[index], true);
    }
    return;
  };
  let mut growable_tracks = 0;

  for &index in growing {
    let set = &mut sets[index];

    set.item_incurred_increase = Some(LayoutUnit::ZERO);
    // An infinite potential counts as room too.
    if contribution.potential(set, true) != Some(LayoutUnit::ZERO) {
      growable_tracks += set.track_count;
    }
  }

  let mut shares = Shares {
    extra,
    growable_tracks,
    ratios: flex_factors.unwrap_or(growable_tracks as f32),
    is_by_flex: flex_factors.is_some(),
  };
  let mut growing = growing.to_vec();

  if (growable_tracks > 0 || contribution.grows_limits())
    && flex_factors.is_none_or(|sum| are_equal(sum, 0.0))
  {
    // Sets with the least room take their share first, infinite ones last.
    sort_by_key(&mut growing, |&index| {
      let potential = contribution.potential(&sets[index], false);

      (potential.is_none(), potential.map(LayoutUnit::raw_value))
    });
  }
  for index in growing {
    if shares.growable_tracks == 0 {
      break;
    }

    let potential = contribution.potential(&sets[index], true);

    sets[index].item_incurred_increase = Some(shares.take(&sets[index], potential));
  }

  if beyond_limit.is_empty() || shares.extra == LayoutUnit::ZERO {
    return;
  }

  let potential = |set: &GridSet| {
    contribution
      .grows_limits()
      .then(|| contribution.potential(set, false))
      .flatten()
  };

  for &index in beyond_limit {
    if potential(&sets[index]) != Some(LayoutUnit::ZERO) {
      shares.growable_tracks += sets[index].track_count;
    }
  }
  shares.ratios = shares.growable_tracks as f32;
  for &index in beyond_limit {
    if shares.growable_tracks == 0 {
      break;
    }

    let share = shares.take(&sets[index], potential(&sets[index]));

    sets[index].item_incurred_increase =
      Some(sets[index].item_incurred_increase.unwrap_or_default() + share);
  }
}

/// Grows the base size of each of `sets` by what [`distribute`] gave it.
fn grow_base_sizes<'s>(sets: impl Iterator<Item = &'s mut GridSet>) {
  for set in sets {
    set.set_base_size(set.base_size + set.item_incurred_increase.unwrap_or_default());
  }
}

/// Blink's `FindFrSize` over `sets` filling `space`.
fn find_fr_size(sets: &[GridSet], gutter: LayoutUnit, mut space: LayoutUnit) -> f32 {
  let mut factors = 0.0_f32;
  let mut track_count = 0;
  let mut flexible = Vec::new();

  for set in sets {
    if are_equal(set.flex_factor(), 0.0) {
      space -= set.base_size;
    } else {
      factors += set.flex_factor();
      flexible.push(set);
    }
    track_count += set.track_count;
  }
  space -= gutter * (track_count as i32 - 1);
  if space < LayoutUnit::ZERO {
    return 0.0;
  }

  sort_by(&mut flexible, |left, right| {
    let left_ratio = left.base_size.raw_value() as f32 * right.flex_factor();
    let right_ratio = right.base_size.raw_value() as f32 * left.flex_factor();

    right_ratio.total_cmp(&left_ratio)
  });

  let mut flexible = &flexible[..];

  // The sets whose base size is more than their share take it, which leaves the others less.
  while space > LayoutUnit::ZERO && !flexible.is_empty() {
    factors = factors.max(1.0);

    let inflexible = flexible
      .iter()
      .take_while(|set| {
        set.flex_factor() * (space.raw_value() as f32) < set.base_size.raw_value() as f32 * factors
      })
      .count();

    if inflexible == 0 {
      return space.raw_value() as f32 / factors;
    }
    for set in &flexible[..inflexible] {
      factors -= set.flex_factor();
      space -= set.base_size;
    }
    flexible = &flexible[inflexible..];
  }
  0.0
}

/// Blink's `GridTrackSizingAlgorithm` in one axis.
pub(super) struct TrackSizing {
  pub(super) axis: Axis,
  pub(super) available: Option<LayoutUnit>,
  pub(super) min_available: LayoutUnit,
  pub(super) constraint: SizingConstraint,
  pub(super) alignment: ContentAlignment,
}

impl TrackSizing {
  /// Blink's `ComputeUsedTrackSizes`, `measure` giving what an item contributes.
  pub(super) fn run(
    &self,
    tracks: &mut GridTracks,
    items: &mut [GridItem],
    mut measure: impl FnMut(Contribution, &mut GridItem) -> LayoutUnit,
  ) {
    let measure: &mut dyn FnMut(Contribution, &mut GridItem) -> LayoutUnit = &mut measure;

    if tracks.has(TrackProperties::INTRINSIC) {
      self.resolve_intrinsic_sizes(tracks, items, measure);
    }
    for set in &mut tracks.sets {
      set.growth_limit = Some(set.definite_growth_limit());
    }
    self.maximize(tracks);
    if tracks.has(TrackProperties::FLEXIBLE) {
      self.expand_flexible_tracks(tracks, items, measure);
    }
    self.stretch_auto_tracks(tracks);
  }

  /// Blink's `DetermineFreeSpace`, none where infinite.
  fn free_space(&self, tracks: &GridTracks) -> Option<LayoutUnit> {
    match self.constraint {
      SizingConstraint::MaxContent if self.axis == Axis::Columns => None,
      SizingConstraint::MinContent if self.axis == Axis::Columns => Some(LayoutUnit::ZERO),
      _ => self
        .available
        .map(|size| (size - tracks.total_size()).clamp_negative_to_zero()),
    }
  }

  /// Blink's `ResolveIntrinsicTrackSizes`: items spanning no flexible track first, by span.
  fn resolve_intrinsic_sizes(
    &self,
    tracks: &mut GridTracks,
    items: &mut [GridItem],
    measure: &mut dyn FnMut(Contribution, &mut GridItem) -> LayoutUnit,
  ) {
    let group = |item: &GridItem| {
      let item = &item[self.axis];

      if item.spans(TrackProperties::FLEXIBLE) {
        usize::MAX
      } else {
        item.span.size()
      }
    };
    let mut order: Vec<_> = (0..items.len())
      .filter(|&index| {
        let item = &items[index][self.axis];

        item.is_sized && item.spans(TrackProperties::INTRINSIC)
      })
      .map(|index| (group(&items[index]), index))
      .collect();

    sort_by_key(&mut order, |&(group, _)| group);
    for group in order.chunk_by(|left, right| left.0 == right.0) {
      let is_flexible = group[0].0 == usize::MAX;
      let maximums = if is_flexible {
        &[][..]
      } else {
        &Contribution::MAXIMUMS
      };

      for &contribution in Contribution::MINIMUMS.iter().chain(maximums) {
        self.fit_items(tracks, items, group, contribution, is_flexible, measure);
      }
    }
  }

  /// Blink's `IncreaseTrackSizesToAccommodateGridItems` for the items `group`.
  fn fit_items(
    &self,
    tracks: &mut GridTracks,
    items: &mut [GridItem],
    group: &[(usize, usize)],
    contribution: Contribution,
    is_flexible: bool,
    measure: &mut dyn FnMut(Contribution, &mut GridItem) -> LayoutUnit,
  ) {
    let gutter = tracks.gutter;
    let sets = &mut tracks.sets;
    let (mut growing, mut beyond_limit) = (Vec::new(), Vec::new());

    for set in sets.iter_mut() {
      set.planned_increase = None;
    }
    for &(_, index) in group {
      let item = &mut items[index];
      let (begin, end) = item[self.axis].sets;
      let mut spanned = gutter * (item[self.axis].span.size() as i32 - 1);
      let mut factors = 0.0_f32;

      growing.clear();
      beyond_limit.clear();
      for (index, set) in sets.iter_mut().enumerate().take(end).skip(begin) {
        spanned += if contribution.grows_limits() {
          set.definite_growth_limit()
        } else {
          set.base_size
        };
        if (is_flexible && set.size.max.flex().is_none()) || !contribution.grows(set) {
          continue;
        }
        set.planned_increase.get_or_insert_default();
        if is_flexible {
          factors = (factors + set.flex_factor()).min(f32::MAX);
        }
        growing.push(index);
        if contribution.grows_beyond_limit(set) {
          beyond_limit.push(index);
        }
      }
      if growing.is_empty() {
        continue;
      }

      let extra = (measure(contribution, item) - spanned).clamp_negative_to_zero();

      if extra == LayoutUnit::ZERO {
        continue;
      }

      let is_by_flex = is_flexible && !are_equal(factors, 0.0);

      distribute(
        sets,
        Some(extra),
        is_by_flex.then_some(factors),
        contribution,
        &growing,
        match () {
          () if is_by_flex => &[],
          () if beyond_limit.is_empty() => &growing,
          () => &beyond_limit,
        },
      );
      for &index in &growing {
        let set = &mut sets[index];

        set.planned_increase = set
          .planned_increase
          .max(Some(set.item_incurred_increase.unwrap_or_default()));
      }
    }

    // Blink's `GrowAffectedSizeByPlannedIncrease`.
    for set in sets.iter_mut() {
      set.is_infinitely_growable = false;

      let Some(increase) = set.planned_increase else {
        continue;
      };

      if contribution.grows_limits() {
        set.is_infinitely_growable =
          contribution == Contribution::IntrinsicMaximums && set.growth_limit.is_none();
        set.growth_limit = Some(set.definite_growth_limit() + increase);
      } else {
        set.set_base_size(set.base_size + increase);
      }
    }
  }

  /// Blink's `MaximizeTracks`.
  fn maximize(&self, tracks: &mut GridTracks) {
    let free_space = self.free_space(tracks);

    if free_space != Some(LayoutUnit::ZERO) {
      let all: Vec<_> = (0..tracks.sets.len()).collect();

      distribute(
        &mut tracks.sets,
        free_space,
        None,
        Contribution::FreeSpace,
        &all,
        &[],
      );
      grow_base_sizes(tracks.sets.iter_mut());
    }
  }

  /// Blink's `StretchAutoTracks`.
  fn stretch_auto_tracks(&self, tracks: &mut GridTracks) {
    let stretches = match self.alignment.distribution {
      ContentDistribution::Stretch => true,
      ContentDistribution::Default => self.alignment.position == ContentPosition::Normal,
      _ => false,
    };
    let growing: Vec<_> = (0..tracks.sets.len())
      .filter(|&index| {
        let size = &tracks.sets[index].size;

        size.max.is_auto() && size.fit_content.is_none()
      })
      .collect();

    if !stretches || growing.is_empty() {
      return;
    }

    let free_space = self
      .free_space(tracks)
      .unwrap_or_else(|| self.min_available - tracks.total_size());

    if free_space > LayoutUnit::ZERO {
      distribute(
        &mut tracks.sets,
        Some(free_space),
        None,
        Contribution::FreeSpace,
        &growing,
        &growing,
      );
      for index in growing {
        grow_base_sizes(tracks.sets.get_mut(index).into_iter());
      }
    }
  }

  /// Blink's `ExpandFlexibleTracks`.
  fn expand_flexible_tracks(
    &self,
    tracks: &mut GridTracks,
    items: &mut [GridItem],
    measure: &mut dyn FnMut(Contribution, &mut GridItem) -> LayoutUnit,
  ) {
    let fr_size = match self.free_space(tracks) {
      Some(LayoutUnit::ZERO) => return,
      Some(_) => find_fr_size(
        &tracks.sets,
        tracks.gutter,
        self.available.unwrap_or_default(),
      ),
      None => {
        let mut fr_size = 0.0_f32;

        for item in items.iter_mut() {
          let axis = &item[self.axis];

          if axis.is_sized && axis.spans(TrackProperties::FLEXIBLE) {
            let sets = axis.sets.0..axis.sets.1;
            let contribution = measure(Contribution::MaxContentMaximums, item);

            fr_size = fr_size.max(find_fr_size(
              &tracks.sets[sets],
              tracks.gutter,
              contribution,
            ));
          }
        }
        for set in &tracks.sets {
          if set.size.max.flex().is_some() {
            let factor = set.flex_factor().max(set.track_count as f32);

            fr_size = fr_size.max(set.base_size.raw_value() as f32 / factor);
          }
        }
        fr_size
      }
    };
    let mut leftover = 0.0_f32;

    for set in &mut tracks.sets {
      if set.size.max.flex().is_none() {
        continue;
      }

      let share = (fr_size * set.flex_factor() + leftover).clamp(i32::MIN as f32, i32::MAX as f32);
      let size = LayoutUnit::from_raw_value((share + f32::EPSILON) as i32);

      if !size.might_be_saturated() && size >= set.base_size {
        set.set_base_size(size);
        leftover = (share - size.raw_value() as f32).max(0.0);
      }
    }
  }
}

/// Blink's `ComputeFirstSetGeometry`: the offset of the first set and the gutter `alignment` gives
/// `tracks` in `available` space.
pub(super) fn align_tracks(
  tracks: &GridTracks,
  alignment: ContentAlignment,
  available: Option<LayoutUnit>,
) -> (LayoutUnit, LayoutUnit) {
  let Some(available) = available else {
    return (LayoutUnit::ZERO, tracks.gutter);
  };
  let mut free_space = available - tracks.total_size();
  let count = tracks.track_count as i32;

  if alignment.is_safe() {
    free_space = free_space.clamp_negative_to_zero();
  }

  let (start, between) = match alignment.distribution {
    ContentDistribution::Stretch | ContentDistribution::Default => (
      match alignment.position {
        ContentPosition::Center => free_space / 2,
        ContentPosition::End | ContentPosition::FlowEnd => free_space,
        ContentPosition::Start | ContentPosition::FlowStart | ContentPosition::Normal => {
          LayoutUnit::ZERO
        }
      },
      LayoutUnit::ZERO,
    ),
    _ if free_space < LayoutUnit::ZERO => (LayoutUnit::ZERO, LayoutUnit::ZERO),
    ContentDistribution::SpaceBetween if count < 2 => (LayoutUnit::ZERO, LayoutUnit::ZERO),
    ContentDistribution::SpaceBetween => (LayoutUnit::ZERO, free_space / (count - 1)),
    ContentDistribution::SpaceAround if count < 1 => (free_space / 2, LayoutUnit::ZERO),
    ContentDistribution::SpaceAround => (free_space / count / 2, free_space / count),
    ContentDistribution::SpaceEvenly => (free_space / (count + 1), free_space / (count + 1)),
  };

  (start, tracks.gutter + between)
}
