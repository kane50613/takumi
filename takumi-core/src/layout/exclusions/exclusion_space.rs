//! Blink's [`ExclusionSpace`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/exclusions/exclusion_space.cc),
//! without `shape-outside` or initial letters.

use std::{
  cell::{Ref, RefCell},
  rc::Rc,
};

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
#[derive(Debug, Default)]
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

#[derive(Debug, Default)]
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
#[derive(Debug)]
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

/// The first `len` exclusions of an array copies share, as Blink's `ExclusionSpaceInternal` does.
#[derive(Debug, Clone, Default)]
struct Exclusions {
  /// In ascending block start order.
  shared: Option<Rc<RefCell<Vec<ExclusionArea>>>>,
  len: usize,
}

impl Exclusions {
  fn is_empty(&self) -> bool {
    self.len == 0
  }

  fn get(&self) -> Option<Ref<'_, [ExclusionArea]>> {
    let shared = self.shared.as_ref()?;

    Some(Ref::map(shared.borrow(), |areas| &areas[..self.len]))
  }

  /// Blink's `ExclusionSpaceInternal::Add` of `exclusion` to the array: in place at its end, as the
  /// one an earlier layout pass added there, or else onto a copy of what this one sees.
  fn push(&mut self, exclusion: ExclusionArea) {
    let Some(shared) = &self.shared else {
      self.shared = Some(Rc::new(RefCell::new(vec![exclusion])));
      self.len = 1;
      return;
    };
    let mut areas = shared.borrow_mut();

    if areas.len() == self.len {
      areas.push(exclusion);
    } else if areas[self.len] != exclusion {
      let mut copy = areas[..self.len].to_vec();

      copy.push(exclusion);
      drop(areas);
      self.shared = Some(Rc::new(RefCell::new(copy)));
    }
    self.len += 1;
  }
}

/// Blink's `ExclusionSpace`: the floats of a block formatting context, queried for the space
/// they leave.
#[derive(Debug, Default)]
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
  derived_geometry: RefCell<Option<DerivedGeometry>>,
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

/// Blink's copy constructor, which moves the derived geometry to the copy, where it is more likely
/// to be used next.
impl Clone for ExclusionSpace {
  fn clone(&self) -> Self {
    Self {
      exclusions: self.exclusions.clone(),
      left_clear_offset: self.left_clear_offset,
      right_clear_offset: self.right_clear_offset,
      last_float_block_start: self.last_float_block_start,
      #[cfg(feature = "fragmentation")]
      float_breaks: self.float_breaks,
      derived_geometry: RefCell::new(self.derived_geometry.take()),
    }
  }
}

/// Blink's `operator==`: copies of the same exclusions, compared by the array they share.
impl PartialEq for ExclusionSpace {
  fn eq(&self, other: &Self) -> bool {
    if self.exclusions.is_empty() && other.exclusions.is_empty() {
      return true;
    }
    #[cfg(feature = "fragmentation")]
    if self.float_breaks != other.float_breaks {
      return false;
    }
    self.exclusions.len == other.exclusions.len
      && match (&self.exclusions.shared, &other.exclusions.shared) {
        (Some(shared), Some(other_shared)) => Rc::ptr_eq(shared, other_shared),
        _ => false,
      }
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

    if let Some(derived_geometry) = self.derived_geometry.get_mut() {
      derived_geometry.add(&exclusion);
    }

    self.exclusions.push(exclusion);
  }

  /// Blink's `FindLayoutOpportunity`: within the area from `offset`, `available_inline_size`
  /// wide, the first opportunity at least `minimum_inline_size` wide.
  pub(crate) fn find_layout_opportunity(
    &self,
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

    self.with_derived_geometry(offset.block_offset, |geometry| {
      geometry
        .opportunities(offset, available_inline_size, direction)
        .find(|o| {
          let width = o.rect.inline_size();
          width >= minimum_inline_size
            || (width == available_inline_size && o.rect.line_start_offset() == offset.line_offset)
        })
        .unwrap_or_default()
    })
  }

  /// Blink's `AllLayoutOpportunities`.
  pub(crate) fn all_layout_opportunities(
    &self,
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

    self.with_derived_geometry(offset.block_offset, |geometry| {
      geometry
        .opportunities(offset, available_inline_size, direction)
        .collect()
    })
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

  /// Blink's `SetHasBreakBeforeFloat`: a page broke before a float of `float_type`.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn set_has_break_before_float(&mut self, float_type: Float) {
    match float_type {
      Float::Left => self.float_breaks.before_left = true,
      Float::Right => self.float_breaks.before_right = true,
      Float::None => {}
    }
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
  fn with_derived_geometry<R>(
    &self,
    block_offset_limit: LayoutUnit,
    query: impl FnOnce(&DerivedGeometry) -> R,
  ) -> R {
    let mut derived_geometry = self.derived_geometry.borrow_mut();

    // Built for a higher limit, it does not cover this one.
    if derived_geometry
      .as_ref()
      .is_some_and(|geometry| block_offset_limit < geometry.block_offset_limit)
    {
      *derived_geometry = None;
    }

    let geometry = derived_geometry.get_or_insert_with(|| {
      let shared = self.exclusions.get();
      let exclusions = shared.as_deref().unwrap_or_default();
      // The first exclusion starting at or after the limit.
      let mut index = exclusions
        .partition_point(|exclusion| exclusion.rect.block_start_offset() < block_offset_limit);
      let limit = if index == 0 {
        LayoutUnit::MIN
      } else {
        // The highest exclusion past the others.
        loop {
          index -= 1;

          if index == 0 || exclusions[index].is_past_other_exclusions {
            break;
          }
        }

        debug_assert!(exclusions[index].rect.block_start_offset() <= block_offset_limit);

        exclusions[index].rect.block_start_offset()
      };
      let mut geometry = DerivedGeometry::new(limit);

      for exclusion in &exclusions[index..] {
        geometry.add(exclusion);
      }

      geometry
    });

    query(geometry)
  }
}

#[cfg(test)]
mod tests {
  use crate::layout::floats_utils::Float;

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
    space: &ExclusionSpace,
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
    let space = ExclusionSpace::default();

    assert_eq!(
      all(&space, (0, 0), 100, TextDirection::Ltr),
      [((0, 0), (100, MAX))]
    );
    assert_eq!(
      all(&space, (-30, -100), 50, TextDirection::Ltr),
      [((-30, -100), (20, MAX))]
    );
    assert_eq!(
      all(&space, (30, 100), 50, TextDirection::Ltr),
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
      all(&space, (0, 0), 100, TextDirection::Ltr),
      [
        ((0, 0), (100, 20)),
        ((60, 0), (100, MAX)),
        ((0, 90), (100, MAX))
      ]
    );
    assert_eq!(
      all(&space, (-10, -100), 100, TextDirection::Ltr),
      [
        ((-10, -100), (90, 20)),
        ((60, -100), (90, MAX)),
        ((-10, 90), (90, MAX))
      ]
    );
    // A zero-width opportunity on the right.
    assert_eq!(
      all(&space, (10, 10), 50, TextDirection::Ltr),
      [
        ((10, 10), (60, 20)),
        ((60, 10), (60, MAX)),
        ((10, 90), (60, MAX))
      ]
    );
    // The right opportunity outside the area is zero-width too.
    assert_eq!(
      all(&space, (10, 10), 49, TextDirection::Ltr),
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
      all(&space, (0, 0), 400, TextDirection::Ltr),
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
      all(&space, (0, 0), 80, TextDirection::Ltr),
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
      all(&space, (0, 0), 80, TextDirection::Ltr),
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
      all(&space, (30, 15), 30, TextDirection::Ltr),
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
      all(&space, (0, 0), 100, TextDirection::Ltr),
      [((100, 0), (100, MAX)), ((0, 10), (100, MAX))]
    );
  }

  #[test]
  fn negative_inline_size_opportunity_left() {
    let mut space = ExclusionSpace::default();

    add(&mut space, (0, 0), (120, 10), Float::Left);

    assert_eq!(
      all(&space, (0, 0), 100, TextDirection::Ltr),
      [((120, 0), (120, MAX)), ((0, 10), (100, MAX))]
    );
    assert_eq!(
      all(&space, (0, 0), 100, TextDirection::Rtl),
      [((100, 0), (100, MAX)), ((0, 10), (100, MAX))]
    );
  }

  #[test]
  fn negative_inline_size_opportunity_right() {
    let mut space = ExclusionSpace::default();

    add(&mut space, (-20, 0), (100, 10), Float::Right);

    assert_eq!(
      all(&space, (0, 0), 100, TextDirection::Ltr),
      [((0, 0), (0, MAX)), ((0, 10), (100, MAX))]
    );
    assert_eq!(
      all(&space, (0, 0), 100, TextDirection::Rtl),
      [((-20, 0), (-20, MAX)), ((0, 10), (100, MAX))]
    );
  }
}
