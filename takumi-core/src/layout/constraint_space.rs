//! Blink's [`ConstraintSpace`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/constraint_space.h):
//! the constraints a box lays out under, without writing modes or columns.

use std::rc::Rc;

use bitflags::bitflags;

#[cfg(feature = "fragmentation")]
use crate::{layout::break_appeal::BreakAppeal, style::PageName};
use crate::{
  layout::{
    bfc_rect::BfcOffset,
    exclusions::exclusion_space::ExclusionSpace,
    grid::grid_sizing_tree::GridLayoutSubtree,
    layout_style::{LayoutLength, LayoutStyle},
    line_clamp_data::{LineClampAncestorChain, LineClampData},
    logical_rect::AvailableLogicalSize,
    margin_strut::MarginStrut,
    table::TablePartSpace,
  },
  layout_unit::LayoutUnit,
  style::Direction,
};

/// Blink's `AutoSizeBehavior`: what an `auto` size resolves to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum AutoSizeBehavior {
  /// Shrink to fit the content.
  #[default]
  FitContent,
  /// Stretch to the available size, unless an aspect-ratio applies.
  StretchImplicit,
  /// Stretch to the available size.
  StretchExplicit,
}

/// Blink's `LayoutResultCacheSlot`: a layout that places the boxes it lays out, or one that only
/// measures. A measure lays out its children to measure too, so it never moves them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum CacheSlot {
  #[default]
  Layout,
  Measure,
}

/// Blink's `BaselineAlgorithmType`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum BaselineAlgorithmType {
  #[default]
  Default,
  /// An inline-block's baselines: the last line's, or the block-end margin edge.
  InlineBlock,
}

bitflags! {
  /// Blink's `AdjoiningObjectTypes`: what precedes a box in its block formatting context while
  /// its block offset is unknown.
  #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
  pub(crate) struct AdjoiningObjectTypes: u8 {
    const FLOAT_LEFT = 0b001;
    const FLOAT_RIGHT = 0b010;
    const FLOAT_BOTH = 0b011;
    const INLINE_OUT_OF_FLOW = 0b100;
  }
}

/// Blink's `ConstraintSpace`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ConstraintSpace {
  /// Blink's `AvailableSize().inline_size`, none while computing intrinsic sizes.
  pub(crate) available_inline_size: Option<LayoutUnit>,
  /// Blink's `AvailableSize().block_size`, none where indefinite.
  pub(crate) available_block_size: Option<LayoutUnit>,
  /// Blink's `GetBfcOffset`: the border box's offset in its block formatting context.
  pub(crate) bfc_offset: BfcOffset,
  /// Blink's `Direction`: the box's own, which its content lays out in.
  pub(crate) direction: Direction,
  /// Blink's `PercentageResolutionSize`, none where indefinite.
  pub(crate) percentage_resolution_inline_size: Option<LayoutUnit>,
  pub(crate) percentage_resolution_block_size: Option<LayoutUnit>,
  /// Blink's `GetLineClampData`.
  pub(crate) line_clamp_data: LineClampData,
  /// Blink's `GetLineClampAncestorChain`.
  pub(crate) line_clamp_ancestor_chain: Option<Rc<LineClampAncestorChain>>,
  /// Blink's `IsLineClampClippedFloat`: a float a line-clamp container clips.
  pub(crate) is_line_clamp_clipped_float: bool,
  /// Blink's `IsHiddenDueToLayout`: the box is past its `line-clamp` point.
  pub(crate) is_hidden_due_to_layout: bool,
  pub(crate) is_fixed_inline_size: bool,
  pub(crate) is_fixed_block_size: bool,
  pub(crate) inline_auto_behavior: AutoSizeBehavior,
  pub(crate) block_auto_behavior: AutoSizeBehavior,
  pub(crate) is_initial_block_size_indefinite: bool,
  pub(crate) is_new_formatting_context: bool,
  /// Blink's `IsTableCell`.
  pub(crate) is_table_cell: bool,
  /// Blink's `TableCellAlignmentBaseline`: the baseline of the row a baseline-aligned cell
  /// aligns its own to.
  pub(crate) table_cell_alignment_baseline: Option<LayoutUnit>,
  /// The floats placed so far in the block formatting context.
  pub(crate) exclusion_space: Rc<ExclusionSpace>,
  /// The margins adjoining the box's block start.
  pub(crate) margin_strut: MarginStrut,
  /// Blink's `ClearanceOffset`, `LayoutUnit::MIN` for none.
  pub(crate) clearance_offset: LayoutUnit,
  pub(crate) forced_bfc_block_offset: Option<LayoutUnit>,
  pub(crate) optimistic_bfc_block_offset: Option<LayoutUnit>,
  pub(crate) adjoining_object_types: AdjoiningObjectTypes,
  pub(crate) ancestor_has_clearance_past_adjoining_floats: bool,
  pub(crate) is_pushed_by_floats: bool,
  pub(crate) baseline_algorithm: BaselineAlgorithmType,
  pub(crate) cache_slot: CacheSlot,
  /// When true on a `CacheSlot::Measure` space, a flex container does not need baselines from the
  /// measurement and can skip the final item-positioning pass.
  pub(crate) skip_measure_baselines: bool,
  /// Blink's `IgnoreMarginsForStretch` on the block start and end.
  pub(crate) ignore_block_margins_for_stretch: (bool, bool),
  /// The table section or row the space lays out, with the grid its table computed.
  pub(crate) table_part: Option<TablePartSpace>,
  /// Blink's `GridLayoutSubtree`: the tracks a subgrid's root grid sized, which it lays out in.
  pub(crate) grid_layout_subtree: Option<GridLayoutSubtree>,
  /// Blink's block fragmentation fields, none outside a fragmentation context.
  #[cfg(feature = "fragmentation")]
  pub(crate) block_fragmentation: Option<BlockFragmentation>,
  /// Blink's `ShouldRepeat`: a repeated table header or footer repeats again on the next page.
  #[cfg(feature = "fragmentation")]
  pub(crate) should_repeat: bool,
  /// Blink's `ShouldPropagateChildBreakValues`, which a space keeps without fragmentation too, so
  /// a flex or grid row learns its items' break values before it fragments.
  pub(crate) should_propagate_child_break_values: bool,
  /// Blink's `PageName`: the named page the box is on, which its children without one take.
  #[cfg(feature = "fragmentation")]
  pub(crate) page_name: PageName,
}

/// The fields Blink's `ConstraintSpace` keeps for block fragmentation, for pages alone: a space
/// that has them is Blink's `kFragmentPage`.
#[cfg(feature = "fragmentation")]
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct BlockFragmentation {
  /// Blink's `FragmentainerBlockSize`.
  pub(crate) fragmentainer_block_size: LayoutUnit,
  /// Blink's `FragmentainerOffset`: the border box's block offset from the page's block start.
  pub(crate) fragmentainer_offset: LayoutUnit,
  /// Blink's `RequiresContentBeforeBreaking`.
  pub(crate) requires_content_before_breaking: bool,
  /// Blink's `MinBreakAppeal`.
  pub(crate) min_break_appeal: BreakAppeal,
  /// Blink's `MinBlockSizeShouldEncompassIntrinsicSize`: a fixed block size grows to the content
  /// a break pushed down.
  pub(crate) min_block_size_should_encompass_intrinsic_size: bool,
}

impl ConstraintSpace {
  /// A space for a container of `direction`, its percentages against an indefinite block size
  /// until the caller knows one.
  pub(crate) fn new(available_inline_size: Option<LayoutUnit>, direction: Direction) -> Self {
    Self {
      available_inline_size,
      available_block_size: None,
      bfc_offset: BfcOffset::default(),
      direction,
      percentage_resolution_inline_size: available_inline_size,
      percentage_resolution_block_size: None,
      line_clamp_data: LineClampData::default(),
      line_clamp_ancestor_chain: None,
      is_line_clamp_clipped_float: false,
      is_hidden_due_to_layout: false,
      is_fixed_inline_size: false,
      is_fixed_block_size: false,
      inline_auto_behavior: AutoSizeBehavior::FitContent,
      block_auto_behavior: AutoSizeBehavior::FitContent,
      is_initial_block_size_indefinite: false,
      is_new_formatting_context: false,
      is_table_cell: false,
      table_cell_alignment_baseline: None,
      exclusion_space: ExclusionSpace::empty(),
      margin_strut: MarginStrut::default(),
      clearance_offset: LayoutUnit::MIN,
      forced_bfc_block_offset: None,
      optimistic_bfc_block_offset: None,
      adjoining_object_types: AdjoiningObjectTypes::empty(),
      ancestor_has_clearance_past_adjoining_floats: false,
      is_pushed_by_floats: false,
      baseline_algorithm: BaselineAlgorithmType::Default,
      cache_slot: CacheSlot::Layout,
      skip_measure_baselines: false,
      ignore_block_margins_for_stretch: (false, false),
      table_part: None,
      grid_layout_subtree: None,
      #[cfg(feature = "fragmentation")]
      block_fragmentation: None,
      #[cfg(feature = "fragmentation")]
      should_repeat: false,
      should_propagate_child_break_values: false,
      #[cfg(feature = "fragmentation")]
      page_name: PageName::default(),
    }
  }

  /// A space for a child of the box `parent` lays out, which takes its break-value propagation,
  /// as Blink's `ConstraintSpaceBuilder` for a parent space does.
  pub(crate) fn for_child(
    parent: &Self,
    available_inline_size: Option<LayoutUnit>,
    direction: Direction,
  ) -> Self {
    Self {
      should_propagate_child_break_values: parent.should_propagate_child_break_values,
      ..Self::new(available_inline_size, direction)
    }
  }

  /// Blink's `CloneWithoutFragmentation`: the space with no pages to break across.
  pub(crate) fn without_fragmentation(&self) -> Self {
    Self {
      #[cfg(feature = "fragmentation")]
      block_fragmentation: None,
      ..self.clone()
    }
  }

  /// Blink's `HasBlockFragmentation`, which for pages is `HasKnownFragmentainerBlockSize` too.
  pub(crate) fn has_block_fragmentation(&self) -> bool {
    #[cfg(feature = "fragmentation")]
    {
      self.block_fragmentation.is_some()
    }
    #[cfg(not(feature = "fragmentation"))]
    {
      false
    }
  }

  /// Blink's `MinBlockSizeShouldEncompassIntrinsicSize`.
  pub(crate) fn min_block_size_should_encompass_intrinsic_size(&self) -> bool {
    #[cfg(feature = "fragmentation")]
    {
      self
        .block_fragmentation
        .is_some_and(|fragmentation| fragmentation.min_block_size_should_encompass_intrinsic_size)
    }
    #[cfg(not(feature = "fragmentation"))]
    {
      false
    }
  }

  /// Whether a box laid out in `self` lays out as in `other`, which may only measure it.
  pub(crate) fn lays_out_like(&self, other: &Self) -> bool {
    let Self {
      available_inline_size,
      available_block_size,
      bfc_offset,
      direction,
      percentage_resolution_inline_size,
      percentage_resolution_block_size,
      line_clamp_data,
      line_clamp_ancestor_chain,
      is_line_clamp_clipped_float,
      is_hidden_due_to_layout,
      is_fixed_inline_size,
      is_fixed_block_size,
      inline_auto_behavior,
      block_auto_behavior,
      is_initial_block_size_indefinite,
      is_new_formatting_context,
      is_table_cell,
      table_cell_alignment_baseline,
      exclusion_space,
      margin_strut,
      clearance_offset,
      forced_bfc_block_offset,
      optimistic_bfc_block_offset,
      adjoining_object_types,
      ancestor_has_clearance_past_adjoining_floats,
      is_pushed_by_floats,
      baseline_algorithm,
      cache_slot: _,
      skip_measure_baselines: _,
      ignore_block_margins_for_stretch,
      table_part,
      grid_layout_subtree,
      #[cfg(feature = "fragmentation")]
      block_fragmentation,
      #[cfg(feature = "fragmentation")]
      should_repeat,
      should_propagate_child_break_values,
      #[cfg(feature = "fragmentation")]
      page_name,
    } = self;

    *available_inline_size == other.available_inline_size
      && *available_block_size == other.available_block_size
      && *bfc_offset == other.bfc_offset
      && *is_fixed_inline_size == other.is_fixed_inline_size
      && *is_fixed_block_size == other.is_fixed_block_size
      && *percentage_resolution_inline_size == other.percentage_resolution_inline_size
      && *percentage_resolution_block_size == other.percentage_resolution_block_size
      && *inline_auto_behavior == other.inline_auto_behavior
      && *block_auto_behavior == other.block_auto_behavior
      && *is_initial_block_size_indefinite == other.is_initial_block_size_indefinite
      && *direction == other.direction
      && *is_new_formatting_context == other.is_new_formatting_context
      && *margin_strut == other.margin_strut
      && *forced_bfc_block_offset == other.forced_bfc_block_offset
      && *optimistic_bfc_block_offset == other.optimistic_bfc_block_offset
      && *clearance_offset == other.clearance_offset
      && *adjoining_object_types == other.adjoining_object_types
      && *ancestor_has_clearance_past_adjoining_floats
        == other.ancestor_has_clearance_past_adjoining_floats
      && *is_pushed_by_floats == other.is_pushed_by_floats
      && *baseline_algorithm == other.baseline_algorithm
      && *ignore_block_margins_for_stretch == other.ignore_block_margins_for_stretch
      && *is_table_cell == other.is_table_cell
      && *table_cell_alignment_baseline == other.table_cell_alignment_baseline
      && *line_clamp_data == other.line_clamp_data
      && *is_line_clamp_clipped_float == other.is_line_clamp_clipped_float
      && *is_hidden_due_to_layout == other.is_hidden_due_to_layout
      && *should_propagate_child_break_values == other.should_propagate_child_break_values
      && {
        #[cfg(feature = "fragmentation")]
        {
          *block_fragmentation == other.block_fragmentation
            && *should_repeat == other.should_repeat
            && *page_name == other.page_name
        }
        #[cfg(not(feature = "fragmentation"))]
        {
          true
        }
      }
      && (Rc::ptr_eq(exclusion_space, &other.exclusion_space)
        || *exclusion_space == other.exclusion_space)
      && *line_clamp_ancestor_chain == other.line_clamp_ancestor_chain
      && *table_part == other.table_part
      && *grid_layout_subtree == other.grid_layout_subtree
  }

  /// Blink's `MaySkipLayout`, with the BFC position and the floats equal too: whether this space
  /// and `other` differ at most in the sizes `CalculateSizeBasedLayoutCacheStatus` compares.
  pub(crate) fn differs_only_in_size(&self, other: &Self) -> bool {
    let Self {
      available_inline_size: _,
      available_block_size: _,
      bfc_offset,
      direction,
      percentage_resolution_inline_size: _,
      percentage_resolution_block_size: _,
      line_clamp_data,
      line_clamp_ancestor_chain,
      is_line_clamp_clipped_float,
      is_hidden_due_to_layout,
      is_fixed_inline_size: _,
      is_fixed_block_size: _,
      inline_auto_behavior: _,
      block_auto_behavior: _,
      is_initial_block_size_indefinite: _,
      is_new_formatting_context,
      is_table_cell,
      table_cell_alignment_baseline: _,
      exclusion_space,
      margin_strut,
      clearance_offset,
      forced_bfc_block_offset,
      optimistic_bfc_block_offset,
      adjoining_object_types,
      ancestor_has_clearance_past_adjoining_floats,
      is_pushed_by_floats,
      baseline_algorithm,
      cache_slot,
      skip_measure_baselines,
      ignore_block_margins_for_stretch,
      table_part,
      grid_layout_subtree,
      #[cfg(feature = "fragmentation")]
      block_fragmentation,
      #[cfg(feature = "fragmentation")]
      should_repeat,
      should_propagate_child_break_values,
      #[cfg(feature = "fragmentation")]
      page_name,
    } = self;

    *cache_slot == other.cache_slot
      && *skip_measure_baselines == other.skip_measure_baselines
      && *bfc_offset == other.bfc_offset
      && *direction == other.direction
      && *is_new_formatting_context == other.is_new_formatting_context
      && *margin_strut == other.margin_strut
      && *forced_bfc_block_offset == other.forced_bfc_block_offset
      && *optimistic_bfc_block_offset == other.optimistic_bfc_block_offset
      && *clearance_offset == other.clearance_offset
      && *adjoining_object_types == other.adjoining_object_types
      && *ancestor_has_clearance_past_adjoining_floats
        == other.ancestor_has_clearance_past_adjoining_floats
      && *is_pushed_by_floats == other.is_pushed_by_floats
      && *baseline_algorithm == other.baseline_algorithm
      && *ignore_block_margins_for_stretch == other.ignore_block_margins_for_stretch
      && *is_table_cell == other.is_table_cell
      && *line_clamp_data == other.line_clamp_data
      && *is_line_clamp_clipped_float == other.is_line_clamp_clipped_float
      && *is_hidden_due_to_layout == other.is_hidden_due_to_layout
      && *should_propagate_child_break_values == other.should_propagate_child_break_values
      && {
        #[cfg(feature = "fragmentation")]
        {
          *block_fragmentation == other.block_fragmentation
            && *should_repeat == other.should_repeat
            && *page_name == other.page_name
        }
        #[cfg(not(feature = "fragmentation"))]
        {
          true
        }
      }
      && (Rc::ptr_eq(exclusion_space, &other.exclusion_space)
        || *exclusion_space == other.exclusion_space)
      && *line_clamp_ancestor_chain == other.line_clamp_ancestor_chain
      && *table_part == other.table_part
      && *grid_layout_subtree == other.grid_layout_subtree
  }

  /// Blink's `AreBlockSizeConstraintsEqual`.
  pub(crate) fn are_block_size_constraints_equal(&self, other: &Self) -> bool {
    self.block_auto_behavior == other.block_auto_behavior
      && self.is_fixed_block_size == other.is_fixed_block_size
      && self.is_initial_block_size_indefinite == other.is_initial_block_size_indefinite
      && self.table_cell_alignment_baseline == other.table_cell_alignment_baseline
  }

  /// Blink's `BlockSizeMayChange` for a box laid out in `other` with `style`, whose fragment
  /// `depends_on_percentage_block_size`.
  pub(crate) fn block_size_may_change(
    &self,
    other: &Self,
    style: &LayoutStyle,
    depends_on_percentage_block_size: bool,
  ) -> bool {
    let available_block_size_changed = self.available_block_size != other.available_block_size;

    if self.is_fixed_block_size {
      return available_block_size_changed;
    }

    let may_change = |length: LayoutLength| {
      available_block_size_changed
        && (length == LayoutLength::Stretch
          || (length.is_auto() && self.is_block_auto_behavior_stretch()))
    };

    may_change(style.size.height)
      || may_change(style.min_size.height)
      // A `max-height: none` lays out as `auto`, which Blink's `HasAuto` doesn't count.
      || (available_block_size_changed && style.max_size.height == LayoutLength::Stretch)
      || (depends_on_percentage_block_size
        && self.percentage_resolution_block_size != other.percentage_resolution_block_size)
  }

  /// Blink's `AvailableSize` and `PercentageResolutionSize`.
  pub(crate) fn available_and_percentage_sizes(
    &self,
  ) -> (AvailableLogicalSize, AvailableLogicalSize) {
    (
      AvailableLogicalSize {
        inline_size: self.available_inline_size,
        block_size: self.available_block_size,
      },
      AvailableLogicalSize {
        inline_size: self.percentage_resolution_inline_size,
        block_size: self.percentage_resolution_block_size,
      },
    )
  }

  /// The available inline size, zero while computing intrinsic sizes.
  pub(crate) fn inline_size(&self) -> LayoutUnit {
    self.available_inline_size.unwrap_or(LayoutUnit::ZERO)
  }

  /// Blink's `HasClearanceOffset`.
  pub(crate) fn has_clearance_offset(&self) -> bool {
    self.clearance_offset != LayoutUnit::MIN
  }

  /// Blink's `ExpectedBfcBlockOffset`: where the box expects its block offset to resolve.
  pub(crate) fn expected_bfc_block_offset(&self) -> LayoutUnit {
    self
      .forced_bfc_block_offset
      .or(self.optimistic_bfc_block_offset)
      .unwrap_or(self.bfc_offset.block_offset)
  }

  pub(crate) fn is_inline_auto_behavior_stretch(&self) -> bool {
    self.inline_auto_behavior != AutoSizeBehavior::FitContent
  }

  pub(crate) fn is_block_auto_behavior_stretch(&self) -> bool {
    self.block_auto_behavior != AutoSizeBehavior::FitContent
  }
}

#[cfg(feature = "fragmentation")]
impl ConstraintSpace {
  /// Blink's `RequiresContentBeforeBreaking`.
  pub(crate) fn requires_content_before_breaking(&self) -> bool {
    self
      .block_fragmentation
      .is_some_and(|fragmentation| fragmentation.requires_content_before_breaking)
  }

  /// Blink's `MinBreakAppeal`.
  pub(crate) fn min_break_appeal(&self) -> BreakAppeal {
    self
      .block_fragmentation
      .map_or(BreakAppeal::LastResort, |fragmentation| {
        fragmentation.min_break_appeal
      })
  }

  /// Blink's `ShouldPropagateChildBreakValues`.
  pub(crate) fn should_propagate_child_break_values(&self) -> bool {
    self.should_propagate_child_break_values
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn a_block_size_may_change_only_with_what_it_resolves_against() {
    let space = |available_block_size: f32| ConstraintSpace {
      available_block_size: Some(LayoutUnit::from_float(available_block_size)),
      block_auto_behavior: AutoSizeBehavior::StretchImplicit,
      ..ConstraintSpace::new(Some(LayoutUnit::from_float(100.0)), Direction::Ltr)
    };
    let style = |height: LayoutLength, max_height: LayoutLength| {
      let mut style = LayoutStyle::default();

      style.size.height = height;
      style.min_size.height = LayoutLength::Fixed(0.0);
      style.max_size.height = max_height;
      style
    };
    let (short, tall) = (space(100.0), space(200.0));

    assert!(tall.block_size_may_change(
      &short,
      &style(LayoutLength::Auto, LayoutLength::Auto),
      false
    ));
    assert!(!tall.block_size_may_change(
      &short,
      &style(LayoutLength::Fixed(50.0), LayoutLength::Auto),
      false
    ));
    assert!(tall.block_size_may_change(
      &short,
      &style(LayoutLength::Fixed(50.0), LayoutLength::Stretch),
      false
    ));
    assert!(!tall.block_size_may_change(
      &tall,
      &style(LayoutLength::Auto, LayoutLength::Auto),
      false
    ));
  }
}
