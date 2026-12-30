//! The layouts and intrinsic sizes a box keeps, as Blink's
//! [`MeasureCache`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/measure_cache.h)
//! and `MinMaxSizesCache` do.
//!
//! Follows Blink under the notice in LICENSE-CHROMIUM.

use std::rc::Rc;

use crate::{
  layout::{
    constraint_space::{CacheSlot, ConstraintSpace},
    fragmentation_layout_input::{FragmentationLayoutInput, KeptBreakToken},
    grid::GridSubtree,
    layout_result::LayoutResult,
    min_max_sizes::{MinMaxSizesResult, SizeType},
    tree::push_tight,
  },
  layout_unit::LayoutUnit,
};

/// Layout can reuse a candidate for the same inputs. Parents retain their own selections.
#[derive(Default)]
pub(crate) struct LayoutCache {
  #[cfg(all(feature = "fragmentation", any(debug_assertions, test)))]
  released: bool,
  /// Boxed, as most boxes of a long document keep nothing while layout is on other pages.
  entries: Option<Box<CacheEntries>>,
}

#[derive(Default)]
struct CacheEntries {
  layout: Option<(ConstraintSpace, KeptBreakToken, Rc<LayoutResult>)>,
  measures: Vec<(ConstraintSpace, Rc<LayoutResult>)>,
  min_max_sizes: Vec<((MinMaxKey, SizeType), MinMaxSizesResult)>,
}

/// What a box's intrinsic inline sizes depend on in the space it is sized in.
#[derive(Clone, PartialEq)]
pub(super) struct MinMaxKey {
  percentage_resolution_inline_size: Option<LayoutUnit>,
  percentage_resolution_block_size: Option<LayoutUnit>,
  available_block_size: Option<LayoutUnit>,
  is_new_formatting_context: bool,
  grid_layout_subtree: Option<Rc<GridSubtree>>,
}

impl MinMaxKey {
  pub(super) fn of(space: &ConstraintSpace) -> Self {
    Self {
      percentage_resolution_inline_size: space.percentage_resolution_inline_size,
      percentage_resolution_block_size: space.percentage_resolution_block_size,
      available_block_size: space.available_block_size,
      is_new_formatting_context: space.is_new_formatting_context,
      grid_layout_subtree: space.grid_layout_subtree.clone(),
    }
  }
}

impl LayoutCache {
  const MEASURES: usize = 8;

  /// The layout for `space` resumed as `input` says: the last layout of that fragment from the
  /// same break token, which serves a measure too, or a measure of a fresh layout.
  #[inline(never)]
  pub(super) fn get(
    &self,
    space: &ConstraintSpace,
    input: &FragmentationLayoutInput,
  ) -> Option<Rc<LayoutResult>> {
    #[cfg(all(feature = "fragmentation", debug_assertions))]
    debug_assert!(!self.released, "layout read after release");
    if !input.is_cacheable() {
      return None;
    }
    let entries = self.entries.as_deref()?;
    if let Some((cached, break_token, result)) = &entries.layout
      && input.resumes_at(break_token)
      && cached.lays_out_like(space)
    {
      return Some(Rc::clone(result));
    }
    if space.cache_slot == CacheSlot::Layout || !input.is_fresh() {
      return None;
    }

    entries
      .measures
      .iter()
      .find(|(cached, _)| cached == space)
      .map(|(_, result)| Rc::clone(result))
  }

  #[inline(never)]
  pub(super) fn store(
    &mut self,
    space: &ConstraintSpace,
    input: &FragmentationLayoutInput,
    result: &Rc<LayoutResult>,
  ) {
    if !input.is_cacheable() {
      return;
    }
    if space.cache_slot == CacheSlot::Layout {
      self.entries.get_or_insert_default().layout =
        Some((space.clone(), input.kept_break_token(), Rc::clone(result)));
      return;
    }
    if !input.is_fresh() {
      return;
    }

    let measures = &mut self.entries.get_or_insert_default().measures;

    if measures.len() == Self::MEASURES {
      measures.remove(0);
    }
    push_tight(measures, (space.clone(), Rc::clone(result)));
  }

  /// The measures kept from a space that differs from `space` only in its sizes, the latest first.
  pub(super) fn measures_sized_apart(
    &self,
    space: &ConstraintSpace,
  ) -> Vec<(ConstraintSpace, Rc<LayoutResult>)> {
    self
      .entries
      .as_deref()
      .into_iter()
      .flat_map(|entries| entries.measures.iter().rev())
      .filter(|(cached, _)| cached.differs_only_in_size(space))
      .cloned()
      .collect()
  }

  pub(super) fn store_min_max_sizes(
    &mut self,
    key: (MinMaxKey, SizeType),
    sizes: MinMaxSizesResult,
  ) {
    push_tight(
      &mut self.entries.get_or_insert_default().min_max_sizes,
      (key, sizes),
    );
  }

  pub(super) fn min_max_sizes(&self, key: &(MinMaxKey, SizeType)) -> Option<MinMaxSizesResult> {
    #[cfg(all(feature = "fragmentation", debug_assertions))]
    debug_assert!(
      !self.released,
      "the intrinsic sizes of a box were read after it ended and they were released"
    );

    self
      .entries
      .as_deref()?
      .min_max_sizes
      .iter()
      .find(|(cached, _)| cached == key)
      .map(|&(_, sizes)| sizes)
  }
}

#[cfg(feature = "fragmentation")]
impl LayoutCache {
  #[cfg(any(debug_assertions, test))]
  pub(crate) fn is_released(&self) -> bool {
    self.released
  }

  /// Whether the box keeps a measure.
  #[cfg(test)]
  pub(crate) fn has_measures(&self) -> bool {
    self
      .entries
      .as_deref()
      .is_some_and(|entries| !entries.measures.is_empty())
  }

  /// Drops the measures and intrinsic sizes, which the box computes again when asked.
  pub(crate) fn release_measures(&mut self) {
    let Some(entries) = self.entries.as_deref_mut() else {
      return;
    };

    if entries.layout.is_none() {
      self.entries = None;
    } else {
      entries.measures = Vec::new();
      entries.min_max_sizes = Vec::new();
    }
  }

  /// Drops every layout, measure, and intrinsic size, for a box with no fragment to come.
  pub(crate) fn release_all(&mut self) {
    #[cfg(any(debug_assertions, test))]
    {
      self.released = true;
    }
    self.entries = None;
  }
}

#[cfg(all(test, feature = "fragmentation"))]
mod tests {
  use super::*;
  use crate::{
    layout::{block_break_token::BlockBreakToken, logical_rect::LogicalSize, tree::BoxId},
    style::Direction,
  };

  /// A layout resumed after the first fragment, which took `consumed_block_size`.
  fn resumed_after(consumed_block_size: i32) -> Rc<BlockBreakToken> {
    Rc::new(BlockBreakToken {
      consumed_block_size: LayoutUnit::from_int(consumed_block_size),
      ..BlockBreakToken::new(BoxId::ROOT)
    })
  }

  fn resuming(token: &Rc<BlockBreakToken>) -> FragmentationLayoutInput<'_> {
    FragmentationLayoutInput {
      break_token: Some(token),
      early_break: None,
    }
  }

  #[test]
  fn a_fragment_layout_is_kept_for_the_break_token_it_resumed_at() {
    let space = ConstraintSpace::new(Some(LayoutUnit::from_int(100)), Direction::Ltr);
    let fresh = FragmentationLayoutInput::default();
    let first = Rc::new(LayoutResult::new(LogicalSize::default()));
    let second = Rc::new(LayoutResult::new(LogicalSize::default()));
    let mut cache = LayoutCache::default();

    cache.store(&space, &fresh, &first);
    cache.store(&space, &resuming(&resumed_after(200)), &second);

    assert!(
      cache
        .get(&space, &resuming(&resumed_after(200)))
        .is_some_and(|result| Rc::ptr_eq(&result, &second))
    );
    // A fragment resumed elsewhere lays out anew.
    assert!(cache.get(&space, &resuming(&resumed_after(150))).is_none());

    // Replacing a candidate leaves the parent's previous selection intact.
    cache.store(&space, &fresh, &first);
    assert_eq!(Rc::strong_count(&second), 1);
    assert!(cache.get(&space, &resuming(&resumed_after(200))).is_none());
  }
}
