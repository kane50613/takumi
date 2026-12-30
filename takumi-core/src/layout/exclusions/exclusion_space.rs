//! Blink's [`ExclusionSpace`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/exclusions/exclusion_space.cc),
//! without `shape-outside` or initial letters.

use std::{
  hash::{Hash, Hasher},
  iter::successors,
  mem::take,
  rc::Rc,
};

use xxhash_rust::xxh3::Xxh3Default;

use super::{exclusion_area::ExclusionArea, layout_opportunity::LayoutOpportunity};
use crate::{
  layout::{
    bfc_rect::{BfcOffset, BfcRect},
    floats_utils::{Clear, Float},
  },
  layout_unit::LayoutUnit,
  style::Direction as TextDirection,
};

/// The floats touching one side of an open shelf.
#[derive(Debug, Clone, Default)]
struct Edge(Vec<(LayoutUnit, LayoutUnit)>);

impl Edge {
  fn below(&self, top: LayoutUnit) -> Self {
    Self(self.0.iter().filter(|span| span.1 > top).copied().collect())
  }

  // A query may start anywhere above the last float that reaches this area.
  fn supported_until(&self, bottom: LayoutUnit) -> LayoutUnit {
    if self.0.is_empty() {
      return bottom;
    }
    self
      .0
      .iter()
      .filter(|span| span.0 < bottom)
      .map(|span| span.1)
      .max()
      .unwrap_or(LayoutUnit::MIN)
      .min(bottom)
  }
}

#[derive(Debug, Clone, Default)]
struct Shelf {
  space: LayoutOpportunity,
  left: Edge,
  right: Edge,
}

impl Shelf {
  fn below(&self, top: LayoutUnit) -> Self {
    let left = self.left.below(top);
    let right = self.right.below(top);
    let mut rect = LayoutOpportunity::default().rect;
    rect.start_offset.block_offset = top;
    if !left.0.is_empty() {
      rect.start_offset.line_offset = self.space.rect.line_start_offset();
    }
    if !right.0.is_empty() {
      rect.end_offset.line_offset = self.space.rect.line_end_offset();
    }
    Self {
      space: LayoutOpportunity::new(rect),
      left,
      right,
    }
  }

  fn supported_until(&self, bottom: LayoutUnit) -> LayoutUnit {
    self
      .left
      .supported_until(bottom)
      .min(self.right.supported_until(bottom))
  }

  fn cut(&mut self, float: &ExclusionArea, closed: &mut Vec<ClosedArea>) {
    let rect = float.rect;
    let top = rect.block_start_offset();
    let start = rect.line_start_offset();
    let end = rect.line_end_offset();
    let left = float.float_type == Float::Left;
    let mut area = self.space.rect;
    let line_start = area.line_start_offset();
    let line_end = area.line_end_offset();

    // Contact on the far side closes the space above a float, contact on its own side doesn't.
    let overlaps = if left {
      start <= line_end && end > line_start
    } else {
      start < line_end && end >= line_start
    };
    if top > area.block_start_offset() && overlaps {
      let until = self.supported_until(top);
      if until > area.block_start_offset() {
        area.end_offset.block_offset = top;
        let at = closed
          .partition_point(|other| other.rect.block_start_offset() <= area.block_start_offset());
        closed.insert(at, ClosedArea { rect: area, until });
      }
    }

    let (line, edge, position) = if left {
      (
        &mut self.space.rect.start_offset.line_offset,
        &mut self.left,
        line_start.max(end),
      )
    } else {
      (
        &mut self.space.rect.end_offset.line_offset,
        &mut self.right,
        line_end.min(start),
      )
    };
    if position != *line {
      edge.0.clear();
      *line = position;
    }
    if (left && end >= line_start) || (!left && start <= line_end) {
      edge.0.push((top, rect.block_end_offset()));
    }
  }
}

/// Once closed, the two lists of floats reduce to one exclusive bound on query starts.
#[derive(Debug, Clone, Copy)]
struct ClosedArea {
  rect: BfcRect,
  until: LayoutUnit,
}

#[derive(Debug)]
struct DerivedGeometry {
  shelves: Vec<Shelf>,
  areas: Vec<ClosedArea>,
  block_offset_limit: LayoutUnit,
}

impl DerivedGeometry {
  fn new(block_offset_limit: LayoutUnit) -> Self {
    Self {
      shelves: vec![Shelf::default()],
      areas: Vec::new(),
      block_offset_limit,
    }
  }

  /// A copy for the queries that start at `block_offset_limit` or below.
  fn below(&self, block_offset_limit: LayoutUnit) -> Self {
    Self {
      shelves: self.shelves.clone(),
      areas: self
        .areas
        .iter()
        .filter(|area| area.until > block_offset_limit)
        .copied()
        .collect(),
      block_offset_limit,
    }
  }

  fn add(&mut self, float: &ExclusionArea) {
    let rect = float.rect;
    debug_assert!(rect.block_start_offset() >= self.block_offset_limit);
    if rect.line_end_offset() <= rect.line_start_offset() {
      return;
    }

    // Split before narrowing so the lower shelf inherits only floats that extend past the cut.
    let bottom = rect.block_end_offset();
    let at = self
      .shelves
      .partition_point(|s| s.space.rect.block_start_offset() < bottom);
    if at > 0
      && self
        .shelves
        .get(at)
        .is_none_or(|s| s.space.rect.block_start_offset() != bottom)
    {
      self.shelves.insert(at, self.shelves[at - 1].below(bottom));
    }

    let mut previous = None;
    self.shelves.retain_mut(|shelf| {
      if shelf.space.rect.block_start_offset() >= bottom {
        return true;
      }
      shelf.cut(float, &mut self.areas);
      let rect = shelf.space.rect;
      let span = (rect.line_start_offset(), rect.line_end_offset());
      if span.0 > span.1 || previous == Some(span) {
        return false;
      }
      previous = Some(span);
      true
    });
  }

  fn opportunities(
    &self,
    offset: BfcOffset,
    width: LayoutUnit,
    direction: TextDirection,
  ) -> impl Iterator<Item = LayoutOpportunity> + '_ {
    debug_assert!(offset.block_offset >= self.block_offset_limit);
    let top = offset.block_offset;
    let left = offset.line_offset;
    let right = left + width;
    let mut shelves = self.shelves.iter().peekable();
    let mut areas = self.areas.iter().peekable();

    std::iter::from_fn(move || {
      loop {
        let shelf = shelves.peek()?;
        let start = shelf.space.rect.block_start_offset().max(top);
        // Closed areas go first at a tied start, even when clipping creates the tie.
        let mut rect = if let Some(area) = areas.next_if(|a| a.rect.block_start_offset() <= start) {
          if top >= area.until
            || area.rect.line_end_offset() < left
            || area.rect.line_start_offset() > right
          {
            continue;
          }
          area.rect
        } else {
          let shelf = shelves.next()?;
          if top >= shelf.supported_until(LayoutUnit::MAX) {
            continue;
          }
          shelf.space.rect
        };
        rect.start_offset.block_offset = rect.block_start_offset().max(top);
        let mut line_start = rect.line_start_offset().max(left);
        let mut end = rect.line_end_offset().min(right);
        match direction {
          TextDirection::Ltr => end = end.max(line_start),
          TextDirection::Rtl => line_start = line_start.min(end),
        }
        rect.start_offset.line_offset = line_start;
        rect.end_offset.line_offset = end;
        return Some(LayoutOpportunity::new(rect));
      }
    })
  }
}

/// The exclusions, the latest first. Copies of a space share the ones they both have, as copies of
/// Blink's `ExclusionSpaceInternal` do, and nothing changes one that is in.
#[derive(Debug, Clone, Default)]
struct Exclusions(Option<Rc<Exclusion>>);

#[derive(Debug)]
struct Exclusion {
  area: ExclusionArea,
  earlier: Exclusions,
  /// The hash of it and of every exclusion before it, by which spaces compare.
  digest: u64,
}

impl Exclusions {
  fn is_empty(&self) -> bool {
    self.0.is_none()
  }

  fn digest(&self) -> u64 {
    self.0.as_ref().map_or(0, |latest| latest.digest)
  }

  /// From the latest to the first, whose block starts only descend.
  fn iter(&self) -> impl Iterator<Item = &ExclusionArea> {
    successors(self.0.as_deref(), |exclusion| {
      exclusion.earlier.0.as_deref()
    })
    .map(|exclusion| &exclusion.area)
  }

  /// Blink's `ExclusionSpaceInternal::Add`.
  fn push(&mut self, area: ExclusionArea) {
    let mut hasher = Xxh3Default::new();

    hasher.write_u64(self.digest());
    area.hash(&mut hasher);
    self.0 = Some(Rc::new(Exclusion {
      area,
      digest: hasher.finish(),
      earlier: take(self),
    }));
  }
}

/// Drops the ones before it in a loop, since thousands of floats would nest too deep to recurse.
impl Drop for Exclusion {
  fn drop(&mut self) {
    let mut next = self.earlier.0.take();

    while let Some(mut exclusion) = next.and_then(|exclusion| Rc::try_unwrap(exclusion).ok()) {
      next = exclusion.earlier.0.take();
    }
  }
}

/// Blink's `ExclusionSpace`: the floats of a block formatting context, queried for the space
/// they leave.
#[derive(Debug, Clone, Default)]
pub(crate) struct ExclusionSpace {
  exclusions: Exclusions,
  /// The lowest block end of the left and right floats, for clearance.
  left_clear_offset: Option<LayoutUnit>,
  right_clear_offset: Option<LayoutUnit>,
  /// For the top edge alignment rule; floats may sit at negative offsets.
  last_float_block_start: Option<LayoutUnit>,
  /// Blink's `has_break_before_*_float_` and `has_break_inside_*_float_`: the left and right
  /// floats a page broke before or inside.
  #[cfg(feature = "fragmentation")]
  float_breaks: FloatBreaks,
  /// Blink's `derived_geometry_`, which copies share until one of them adds a float.
  derived_geometry: Option<Rc<DerivedGeometry>>,
}

/// The left and right floats a page broke before or inside.
#[cfg(feature = "fragmentation")]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct FloatBreaks {
  before_left: bool,
  before_right: bool,
  inside_left: bool,
  inside_right: bool,
}

/// Blink's `operator==`: the same exclusions, compared by their hash.
impl PartialEq for ExclusionSpace {
  fn eq(&self, other: &Self) -> bool {
    if self.exclusions.is_empty() && other.exclusions.is_empty() {
      return true;
    }
    #[cfg(feature = "fragmentation")]
    if self.float_breaks != other.float_breaks {
      return false;
    }
    self.exclusions.digest() == other.exclusions.digest()
  }
}

impl ExclusionSpace {
  /// Blink represents a space without floats or breaks by a null exclusion space.
  pub(crate) fn into_rc(self) -> Option<Rc<Self>> {
    #[cfg(feature = "fragmentation")]
    let has_float_breaks = self.float_breaks != FloatBreaks::default();
    #[cfg(not(feature = "fragmentation"))]
    let has_float_breaks = false;

    if self.exclusions.is_empty()
      && self.left_clear_offset.is_none()
      && self.right_clear_offset.is_none()
      && self.last_float_block_start.is_none()
      && !has_float_breaks
    {
      return None;
    }
    Some(Rc::new(self))
  }

  fn left_clear_offset(&self) -> LayoutUnit {
    self.left_clear_offset.unwrap_or(LayoutUnit::MIN)
  }

  fn right_clear_offset(&self) -> LayoutUnit {
    self.right_clear_offset.unwrap_or(LayoutUnit::MIN)
  }

  /// Blink's `Add`.
  pub(crate) fn add(&mut self, mut exclusion: ExclusionArea) {
    let exclusion_block_offset = exclusion.rect.block_start_offset();

    exclusion.is_past_other_exclusions = exclusion_block_offset
      >= self
        .left_clear_offset()
        .max(exclusion_block_offset)
        .max(self.right_clear_offset());

    // The offsets clearance reads.
    let clear_offset = exclusion.rect.block_end_offset();

    self.last_float_block_start = Some(self.last_float_block_start().max(exclusion_block_offset));

    match exclusion.float_type {
      Float::Left => self.left_clear_offset = Some(self.left_clear_offset().max(clear_offset)),
      Float::Right => self.right_clear_offset = Some(self.right_clear_offset().max(clear_offset)),
      Float::None => {}
    }

    if let Some(shared) = &mut self.derived_geometry {
      if let Some(geometry) = Rc::get_mut(shared) {
        geometry.add(&exclusion);
      } else {
        // Another space reads it too. No later float starts above this one, so what ends above it
        // stays behind.
        let mut geometry = shared.below(exclusion_block_offset);

        geometry.add(&exclusion);
        *shared = Rc::new(geometry);
      }
    }

    self.exclusions.push(exclusion);
  }

  /// Blink's `FindLayoutOpportunity`: within the area from `offset`, `available_inline_size`
  /// wide, the first opportunity at least `minimum_inline_size` wide.
  pub(crate) fn find_layout_opportunity(
    &mut self,
    offset: BfcOffset,
    available_inline_size: LayoutUnit,
    direction: TextDirection,
    minimum_inline_size: LayoutUnit,
  ) -> LayoutOpportunity {
    // Past every float, the whole area.
    if offset.block_offset >= self.left_clear_offset().max(self.right_clear_offset()) {
      return LayoutOpportunity::new(BfcRect::new(
        offset,
        BfcOffset::new(
          offset.line_offset + available_inline_size.clamp_negative_to_zero(),
          LayoutUnit::MAX,
        ),
      ));
    }

    self
      .derived_geometry(offset.block_offset)
      .opportunities(offset, available_inline_size, direction)
      .find(|o| {
        let width = o.rect.inline_size();
        width >= minimum_inline_size
          || (width == available_inline_size && o.rect.line_start_offset() == offset.line_offset)
      })
      .unwrap_or_default()
  }

  /// Blink's `AllLayoutOpportunities`.
  pub(crate) fn all_layout_opportunities(
    &mut self,
    offset: BfcOffset,
    available_inline_size: LayoutUnit,
    direction: TextDirection,
  ) -> Vec<LayoutOpportunity> {
    if offset.block_offset >= self.left_clear_offset().max(self.right_clear_offset()) {
      return vec![LayoutOpportunity::new(BfcRect::new(
        offset,
        BfcOffset::new(
          offset.line_offset + available_inline_size.clamp_negative_to_zero(),
          LayoutUnit::MAX,
        ),
      ))];
    }

    self
      .derived_geometry(offset.block_offset)
      .opportunities(offset, available_inline_size, direction)
      .collect()
  }

  /// Blink's `ClearanceOffset`.
  pub(crate) fn clearance_offset(&self, clear_type: Clear) -> LayoutUnit {
    match clear_type {
      Clear::None => LayoutUnit::MIN,
      Clear::Left => self.left_clear_offset(),
      Clear::Right => self.right_clear_offset(),
      Clear::Both => self.left_clear_offset().max(self.right_clear_offset()),
    }
  }

  /// Blink's `SetHasBreakBeforeFloat`: a page that ends at `page_end` broke before a float of
  /// `float_type`. An exclusion past everything on the page keeps later floats from starting above
  /// it, one for all the floats of the type.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn break_before_float(&mut self, float_type: Float, page_end: LayoutUnit) {
    let breaks_before = match float_type {
      Float::Left => &mut self.float_breaks.before_left,
      Float::Right => &mut self.float_breaks.before_right,
      Float::None => return,
    };

    if *breaks_before {
      return;
    }

    let past_everything = BfcOffset::new(LayoutUnit::ZERO, page_end);

    *breaks_before = true;
    self.add(ExclusionArea::new(
      BfcRect::new(past_everything, past_everything),
      float_type,
    ));
  }

  /// Blink's `SetHasBreakInsideFloat`: a page broke inside a float of `float_type`.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn set_has_break_inside_float(&mut self, float_type: Float) {
    match float_type {
      Float::Left => self.float_breaks.inside_left = true,
      Float::Right => self.float_breaks.inside_right = true,
      Float::None => {}
    }
  }

  /// Blink's `NeedsClearancePastFragmentainer`: whether a box that clears `clear_type` clears a
  /// float that continues on the next page, so it has to go there too.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn needs_clearance_past_fragmentainer(&self, clear_type: Clear) -> bool {
    let breaks = self.float_breaks;
    let left = breaks.inside_left || breaks.before_left;
    let right = breaks.inside_right || breaks.before_right;

    match clear_type {
      Clear::None => false,
      Clear::Left => left,
      Clear::Right => right,
      Clear::Both => left || right,
    }
  }

  /// Blink's `NeedsBreakBeforeFloat`: a float cannot start above an earlier one, so once a page
  /// pushed a float to the next, every later float follows.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn needs_break_before_float(&self, clear_type: Clear) -> bool {
    self.float_breaks.before_left
      || self.float_breaks.before_right
      || self.needs_clearance_past_fragmentainer(clear_type)
  }

  /// Blink's `HasFragmentainerBreak`: a float broke before or inside on this page.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn has_fragmentainer_break(&self) -> bool {
    self.needs_clearance_past_fragmentainer(Clear::Both)
  }

  /// Blink's `LastFloatBlockStart`.
  pub(crate) fn last_float_block_start(&self) -> LayoutUnit {
    self.last_float_block_start.unwrap_or(LayoutUnit::MIN)
  }

  /// Blink's `GetDerivedGeometry`: the geometry valid from `block_offset_limit`, rebuilt from the
  /// highest exclusion past the others above it.
  fn derived_geometry(&mut self, block_offset_limit: LayoutUnit) -> &DerivedGeometry {
    // Built for a higher limit, it does not cover this one.
    if self
      .derived_geometry
      .as_ref()
      .is_some_and(|geometry| block_offset_limit < geometry.block_offset_limit)
    {
      self.derived_geometry = None;
    }

    self.derived_geometry.get_or_insert_with(|| {
      let mut exclusions = Vec::new();
      let mut limit = LayoutUnit::MIN;

      for exclusion in self.exclusions.iter() {
        exclusions.push(exclusion);
        if exclusion.rect.block_start_offset() < block_offset_limit {
          limit = exclusion.rect.block_start_offset();
          if exclusion.is_past_other_exclusions {
            break;
          }
        }
      }

      let mut geometry = DerivedGeometry::new(limit);

      for exclusion in exclusions.into_iter().rev() {
        geometry.add(exclusion);
      }

      Rc::new(geometry)
    })
  }
}

#[cfg(test)]
mod tests {
  use crate::layout::floats_utils::Float;

  #[cfg(feature = "fragmentation")]
  use super::Clear;
  use super::ExclusionSpace;
  use crate::{
    layout::{
      bfc_rect::{BfcOffset, BfcRect},
      exclusions::{exclusion_area::ExclusionArea, layout_opportunity::LayoutOpportunity},
    },
    layout_unit::LayoutUnit,
    style::Direction as TextDirection,
  };

  const MAX: i32 = i32::MAX;

  fn unit(value: i32) -> LayoutUnit {
    if value == MAX {
      LayoutUnit::MAX
    } else {
      LayoutUnit::from_int(value)
    }
  }

  fn offset(line: i32, block: i32) -> BfcOffset {
    BfcOffset::new(unit(line), unit(block))
  }

  fn add(space: &mut ExclusionSpace, start: (i32, i32), end: (i32, i32), float_type: Float) {
    space.add(ExclusionArea::new(
      BfcRect::new(offset(start.0, start.1), offset(end.0, end.1)),
      float_type,
    ));
  }

  /// Each opportunity's start and end, as Blink's `TEST_OPPORTUNITY` compares them.
  fn all(
    space: &mut ExclusionSpace,
    start: (i32, i32),
    available_size: i32,
    direction: TextDirection,
  ) -> Vec<((i32, i32), (i32, i32))> {
    let raw = |unit: LayoutUnit| {
      if unit == LayoutUnit::MAX {
        MAX
      } else {
        unit.to_int()
      }
    };

    space
      .all_layout_opportunities(offset(start.0, start.1), unit(available_size), direction)
      .into_iter()
      .map(|opportunity| {
        let rect = opportunity.rect;

        (
          (
            raw(rect.start_offset.line_offset),
            raw(rect.start_offset.block_offset),
          ),
          (
            raw(rect.end_offset.line_offset),
            raw(rect.end_offset.block_offset),
          ),
        )
      })
      .collect()
  }

  #[test]
  fn empty() {
    let mut space = ExclusionSpace::default();

    assert_eq!(
      all(&mut space, (0, 0), 100, TextDirection::Ltr),
      [((0, 0), (100, MAX))]
    );
    assert_eq!(
      all(&mut space, (-30, -100), 50, TextDirection::Ltr),
      [((-30, -100), (20, MAX))]
    );
    assert_eq!(
      all(&mut space, (30, 100), 50, TextDirection::Ltr),
      [((30, 100), (80, MAX))]
    );
  }

  #[test]
  fn line_layout_opportunity_clamps_non_dominant_side() {
    let opportunity = |start: (i32, i32), end: (i32, i32)| {
      LayoutOpportunity::new(BfcRect::new(offset(start.0, start.1), offset(end.0, end.1)))
    };
    let line = |opportunity: LayoutOpportunity, direction| {
      let line = opportunity.compute_line_layout_opportunity(
        unit(10),
        unit(100),
        direction,
        unit(10),
        LayoutUnit::ZERO,
      );

      (
        line.line_left_offset.to_int(),
        line.line_right_offset.to_int(),
      )
    };

    assert_eq!(
      line(opportunity((20, 0), (150, 100)), TextDirection::Ltr),
      (20, 110)
    );
    assert_eq!(
      line(opportunity((120, 0), (150, 100)), TextDirection::Ltr),
      (120, 120)
    );
    assert_eq!(
      line(opportunity((-50, 0), (100, 100)), TextDirection::Rtl),
      (10, 100)
    );
    assert_eq!(
      line(opportunity((-50, 0), (0, 100)), TextDirection::Rtl),
      (0, 0)
    );
  }

  #[test]
  fn single_exclusion() {
    let mut space = ExclusionSpace::default();

    add(&mut space, (10, 20), (60, 90), Float::Left);

    assert_eq!(
      all(&mut space, (0, 0), 100, TextDirection::Ltr),
      [
        ((0, 0), (100, 20)),
        ((60, 0), (100, MAX)),
        ((0, 90), (100, MAX))
      ]
    );
    assert_eq!(
      all(&mut space, (-10, -100), 100, TextDirection::Ltr),
      [
        ((-10, -100), (90, 20)),
        ((60, -100), (90, MAX)),
        ((-10, 90), (90, MAX))
      ]
    );
    // A zero-width opportunity on the right.
    assert_eq!(
      all(&mut space, (10, 10), 50, TextDirection::Ltr),
      [
        ((10, 10), (60, 20)),
        ((60, 10), (60, MAX)),
        ((10, 90), (60, MAX))
      ]
    );
    // The right opportunity outside the area is zero-width too.
    assert_eq!(
      all(&mut space, (10, 10), 49, TextDirection::Ltr),
      [
        ((10, 10), (59, 20)),
        ((60, 10), (60, MAX)),
        ((10, 90), (59, MAX))
      ]
    );
  }

  #[test]
  fn two_exclusions() {
    let mut space = ExclusionSpace::default();

    add(&mut space, (0, 0), (150, 75), Float::Left);
    add(&mut space, (100, 75), (400, 150), Float::Right);

    assert_eq!(
      all(&mut space, (0, 0), 400, TextDirection::Ltr),
      [
        ((150, 0), (400, 75)),
        ((0, 75), (100, MAX)),
        ((0, 150), (400, MAX))
      ]
    );
  }

  /// No opportunity above the last float, whose left edge has no float against it.
  #[test]
  fn solid_edges() {
    let mut space = ExclusionSpace::default();

    add(&mut space, (0, 0), (20, 15), Float::Left);
    add(&mut space, (65, 0), (85, 15), Float::Right);
    add(&mut space, (10, 25), (30, 40), Float::Left);
    add(&mut space, (50, 25), (70, 35), Float::Right);

    assert_eq!(
      all(&mut space, (0, 0), 80, TextDirection::Ltr),
      [
        ((20, 0), (65, 25)),
        ((30, 0), (50, MAX)),
        ((0, 15), (80, 25)),
        ((30, 35), (80, MAX)),
        ((0, 40), (80, MAX)),
      ]
    );
  }

  /// An exclusion past the shelf's extent closes no area.
  #[test]
  fn overlapping_with_shelf() {
    let mut space = ExclusionSpace::default();

    add(&mut space, (0, 0), (20, 15), Float::Left);
    add(&mut space, (65, 0), (85, 15), Float::Right);
    add(&mut space, (70, 25), (90, 35), Float::Right);

    assert_eq!(
      all(&mut space, (0, 0), 80, TextDirection::Ltr),
      [
        ((20, 0), (65, MAX)),
        ((0, 15), (80, 25)),
        ((0, 15), (70, MAX)),
        ((0, 35), (80, MAX)),
      ]
    );
  }

  /// Opportunities of the same size repeat, which those reading them tolerate.
  #[test]
  fn insert_between_shelves() {
    let mut space = ExclusionSpace::default();

    add(&mut space, (0, 0), (30, 10), Float::Left);
    add(&mut space, (65, 0), (85, 35), Float::Right);
    add(&mut space, (10, 15), (30, 25), Float::Left);

    assert_eq!(
      all(&mut space, (30, 15), 30, TextDirection::Ltr),
      [
        ((30, 15), (60, MAX)),
        ((30, 25), (60, MAX)),
        ((30, 35), (60, MAX))
      ]
    );
  }

  #[test]
  fn zero_inline_size_opportunity() {
    let mut space = ExclusionSpace::default();

    add(&mut space, (0, 0), (100, 10), Float::Left);

    assert_eq!(
      all(&mut space, (0, 0), 100, TextDirection::Ltr),
      [((100, 0), (100, MAX)), ((0, 10), (100, MAX))]
    );
  }

  #[test]
  fn negative_inline_size_opportunity_left() {
    let mut space = ExclusionSpace::default();

    add(&mut space, (0, 0), (120, 10), Float::Left);

    assert_eq!(
      all(&mut space, (0, 0), 100, TextDirection::Ltr),
      [((120, 0), (120, MAX)), ((0, 10), (100, MAX))]
    );
    assert_eq!(
      all(&mut space, (0, 0), 100, TextDirection::Rtl),
      [((100, 0), (100, MAX)), ((0, 10), (100, MAX))]
    );
  }

  #[test]
  fn negative_inline_size_opportunity_right() {
    let mut space = ExclusionSpace::default();

    add(&mut space, (-20, 0), (100, 10), Float::Right);

    assert_eq!(
      all(&mut space, (0, 0), 100, TextDirection::Ltr),
      [((0, 0), (0, MAX)), ((0, 10), (100, MAX))]
    );
    assert_eq!(
      all(&mut space, (0, 0), 100, TextDirection::Rtl),
      [((-20, 0), (-20, MAX)), ((0, 10), (100, MAX))]
    );
  }

  /// Every float after the first a page pushes to the next starts at the page's end too.
  #[cfg(feature = "fragmentation")]
  #[test]
  fn a_page_break_before_many_floats_adds_one_exclusion_a_side() {
    let mut space = ExclusionSpace::default();

    for _ in 0..3 {
      space.break_before_float(Float::Left, unit(100));
      space.break_before_float(Float::Right, unit(100));
    }

    assert_eq!(space.exclusions.iter().count(), 2);
    assert!(space.needs_break_before_float(Clear::None));
    assert_eq!(space.last_float_block_start(), unit(100));
  }
}
