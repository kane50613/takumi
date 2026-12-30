//! Blink's [`fragmentation_utils`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/fragmentation_utils.cc),
//! for pages alone: no columns, column balancing, page names, or space shortage.
//!
//! Follows Blink under the notice in LICENSE-CHROMIUM.

use std::{ops::Range, rc::Rc, vec::IntoIter};

use crate::{
  layout::{
    block_break_token::BlockBreakToken,
    box_fragment_builder::BoxFragmentBuilder,
    break_appeal::BreakAppeal,
    break_token::BreakToken,
    constraint_space::{BlockFragmentation, ConstraintSpace},
    early_break::{EarlyBreak, EarlyBreakTarget},
    fragmentation_layout_input::{ChildBreakToken, FragmentationLayoutInput},
    layout_result::{BreakInfo, LayoutResult, LayoutStatus},
    layout_style::LayoutStyle,
    length_utils::LengthResolver,
    logical_rect::LogicalBoxStrut,
    tree::BoxId,
  },
  layout_unit::LayoutUnit,
  style::{BoxDecorationBreak, BreakBetween, PageName},
};

/// A block child a box may break before, or the next line as `None`.
pub(crate) type BreakChild<'a> = Option<(BoxId, &'a LayoutStyle)>;

impl BreakBetween {
  /// Blink's `FragmentainerBreakPrecedence`.
  fn precedence(self) -> u8 {
    match self {
      Self::Auto => 0,
      Self::AvoidColumn => 1,
      Self::AvoidPage => 2,
      Self::Avoid => 3,
      Self::Column => 4,
      Self::Page => 5,
      Self::Left | Self::Right | Self::Recto | Self::Verso => 6,
    }
  }

  /// Blink's `JoinFragmentainerBreakValues`: the value that takes precedence, `other` on a tie.
  pub(crate) fn join(self, other: Self) -> Self {
    if other.precedence() >= self.precedence() {
      other
    } else {
      self
    }
  }
}

impl BreakInfo {
  /// The break values before and after a child of `style`, joined with those its content
  /// propagated, for children that sit side by side.
  pub(crate) fn joined_break_values(&self, style: &LayoutStyle) -> (BreakBetween, BreakBetween) {
    (
      style
        .breaks
        .break_before
        .join(self.initial_break_before.unwrap_or_default()),
      style.breaks.break_after.join(self.final_break_after),
    )
  }

  /// Blink's `CalculateBreakAppealInside`.
  pub(crate) fn appeal_inside(&self) -> BreakAppeal {
    self.appeal_of_break_inside(
      self.break_appeal,
      self.avoids_break_inside && is_break_inside(self.break_token.as_deref()),
    )
  }

  fn appeal_of_break_inside(&self, appeal: BreakAppeal, is_avoided: bool) -> BreakAppeal {
    if self.has_forced_break {
      BreakAppeal::Perfect
    } else if is_avoided {
      appeal.min(BreakAppeal::ViolatingBreakAvoid)
    } else {
      appeal
    }
  }
}

impl LayoutResult {
  /// Blink's `BlockSizeForFragmentation`: how far the box reaches for breaking, its border box
  /// where its layout gave none.
  pub(crate) fn block_size_for_fragmentation(&self) -> LayoutUnit {
    self
      .break_info
      .block_size_for_fragmentation
      .unwrap_or(self.size.block_size)
  }
}

/// Blink's `IsBreakInside`: the token resumes a box that made a fragment, rather than repeating
/// it.
pub(crate) fn is_break_inside(token: Option<&BlockBreakToken>) -> bool {
  token.is_some_and(|token| !token.is_break_before && !token.is_repeated)
}

/// Blink's `FragmentIndex`: which of the box's fragments a layout resuming at `token` makes.
pub(crate) fn fragment_index(token: Option<&BlockBreakToken>) -> usize {
  match token {
    Some(token) if !token.is_break_before => token.sequence_number as usize + 1,
    _ => 0,
  }
}

/// Blink's `AdjustMarginsForFragmentation`: a box's block-start margin before its first fragment,
/// kept after a forced break alone, and its block-end margin once.
pub(crate) fn adjust_margins_for_fragmentation(
  break_token: Option<&BlockBreakToken>,
  is_floating: bool,
  margins: &mut LogicalBoxStrut,
) {
  let Some(break_token) = break_token else {
    return;
  };

  if !break_token.is_break_before || (!break_token.is_forced_break && !is_floating) {
    margins.block_start = LayoutUnit::ZERO;
  }
  if break_token.is_at_block_end {
    margins.block_end = LayoutUnit::ZERO;
  }
}

/// Blink's `BlockChildIterator`. Resume broken children first, then start the rest.
/// Only tokens need to carry an index. A fresh table row just walks a range.
pub(crate) struct BlockChildIterator<'t> {
  tokens: IntoIter<(Option<usize>, &'t Rc<BlockBreakToken>)>,
  fresh: Range<usize>,
}

impl<'t> BlockChildIterator<'t> {
  /// Remaining children in a contiguous group, including those resumed at a break.
  pub(crate) fn in_range(
    &self,
    range: Range<usize>,
  ) -> impl Iterator<Item = (usize, ChildBreakToken<'t>)> + '_ {
    let fresh = self.fresh.start.max(range.start)..self.fresh.end.min(range.end);
    self
      .tokens
      .as_slice()
      .iter()
      .filter_map(move |&(index, token)| {
        index
          .filter(|index| range.contains(index))
          .map(|index| (index, Some(token)))
      })
      .chain(fresh.map(|index| (index, None)))
  }

  pub(crate) fn new<T>(
    children: &[T],
    node: impl Fn(&T) -> BoxId,
    break_token: Option<&'t BlockBreakToken>,
    is_child: impl Fn(BoxId) -> bool,
  ) -> Self {
    let index = |id: BoxId| {
      // Sections and rows follow tree order. Children reordered by CSS may not.
      children
        .binary_search_by_key(&id, &node)
        .ok()
        .or_else(|| children.iter().position(|child| node(child) == id))
    };
    let tokens: Vec<_> = break_token
      .into_iter()
      .flat_map(|parent| &parent.child_break_tokens)
      .filter_map(|token| match token {
        BreakToken::Block(token) if is_child(token.node) => Some((index(token.node), token)),
        _ => None,
      })
      .collect();
    let first = match tokens.last() {
      _ if break_token.is_some_and(|parent| parent.has_seen_all_children) => children.len(),
      Some((last, _)) => last.map_or(children.len(), |index| index + 1),
      None => 0,
    };
    Self {
      tokens: tokens.into_iter(),
      fresh: first..children.len(),
    }
  }
}

impl<'t> Iterator for BlockChildIterator<'t> {
  type Item = (usize, ChildBreakToken<'t>);

  fn next(&mut self) -> Option<Self::Item> {
    for (index, token) in self.tokens.by_ref() {
      if let Some(index) = index {
        return Some((index, Some(token)));
      }
    }
    self.fresh.next().map(|index| (index, None))
  }
}

/// Blink's `GetFragmentationLayoutInputForChild`: `child` resumed at `token`, with the breakpoint
/// inside it that `early_break` names.
pub(crate) fn fragmentation_layout_input_for_child<'t>(
  child: BoxId,
  token: ChildBreakToken<'t>,
  early_break: Option<&'t EarlyBreak>,
) -> FragmentationLayoutInput<'t> {
  FragmentationLayoutInput {
    break_token: token,
    early_break: early_break.and_then(|early_break| match &early_break.target {
      EarlyBreakTarget::Block { node, break_inside } if *node == child => break_inside.as_deref(),
      _ => None,
    }),
  }
}

/// What Blink's `SetupSpaceBuilderForFragmentation` reads off the child, a line by default.
#[derive(Clone, Copy, Default)]
pub(crate) struct FragmentationChild<'a> {
  /// Blink's `IsMonolithic`.
  pub(crate) is_monolithic: bool,
  /// Blink's `LayoutInputNode::PageName`, none for a line.
  pub(crate) page_name: Option<&'a PageName>,
}

impl FragmentationChild<'_> {
  /// Blink's `SetupSpaceBuilderForFragmentation`: the child's `space` in a box laid out in
  /// `parent`, breaking as `fragmentation` says.
  pub(crate) fn set_up_space(
    self,
    parent: &ConstraintSpace,
    fragmentation: BlockFragmentation,
    space: &mut ConstraintSpace,
  ) {
    space.should_propagate_child_break_values = !self.is_monolithic;
    if self.is_monolithic {
      return;
    }

    space.block_fragmentation = Some(BlockFragmentation {
      min_block_size_should_encompass_intrinsic_size: false,
      ..fragmentation
    });
    space.page_name = self
      .page_name
      .filter(|name| name.is_named())
      .unwrap_or(&parent.page_name)
      .clone();
  }
}

/// Whether `child`, laid out as `result`, stays where it is, `offset` into a page
/// `fragmentainer_block_size` tall whose breaks take at least `min_break_appeal`.
pub(crate) fn stays_on_page(
  (fragmentainer_block_size, min_break_appeal): (LayoutUnit, BreakAppeal),
  child: (BoxId, &LayoutStyle),
  result: &LayoutResult,
  offset: LayoutUnit,
  appeal_before: BreakAppeal,
) -> bool {
  let mut space = ConstraintSpace::new(None, child.1.direction);

  space.block_fragmentation = Some(BlockFragmentation {
    fragmentainer_block_size,
    min_break_appeal,
    ..BlockFragmentation::default()
  });
  BoxFragmentBuilder::new(child.0, &space, child.1, None).move_past_breakpoint(
    Some(child),
    result,
    offset,
    appeal_before,
  )
}

/// Where the box breaks. A child's offset is in the box.
impl BoxFragmentBuilder<'_> {
  /// Blink's `SetupFragmentBuilderForFragmentation` for a box of `style` laid out `inline_size` wide
  /// in `space`: whether the fragment leaves its block-start border and padding out.
  pub(crate) fn set_up(
    &mut self,
    space: &ConstraintSpace,
    style: &LayoutStyle,
    inline_size: LayoutUnit,
  ) -> bool {
    if !self.involved_in_block_fragmentation() {
      return false;
    }

    let is_resuming = is_break_inside(self.previous());

    if let Some(sequence_number) = self.resumed().map(|token| token.sequence_number) {
      self.token.sequence_number = sequence_number + 1;
      self.info.is_first_for_node = false;
    }

    let clones_block_start = self.should_clone_block_start_border_padding();

    // Blink's `UpdateBorderPaddingForClonedBoxDecorations`.
    if clones_block_start && is_resuming {
      self.cloned_decorations_fragment_count = self.token.sequence_number as i32 + 1;
    }

    if self.has_block_fragmentation() {
      let mut resolver = LengthResolver::new(space, style);

      resolver.border_padding = self.border_padding_for_size(resolver.border_padding);
      self.is_known_to_fit_in_fragmentainer = resolver
        .block_size_for_fragment(Some(LayoutUnit::MAX), Some(inline_size))
        .is_some_and(|max_block_size| {
          max_block_size != LayoutUnit::MAX
            && max_block_size - self.previously_consumed_block_size()
              <= self.fragmentainer_space_left(false)
        });

      if self.is_known_to_fit_in_fragmentainer {
        // Blink's `MustStayInCurrentFragmentainer`.
        self.requires_content_before_breaking |= self.info.is_first_for_node;
      } else if clones_block_start {
        self.should_clone_box_end_decorations = true;
        self.should_prevent_break_before_block_end_decorations = true;
      }
    }

    let leaves_block_start_out = is_resuming && !clones_block_start;

    if leaves_block_start_out {
      self.border_padding.block_start = LayoutUnit::ZERO;
    }
    leaves_block_start_out
  }

  /// How a child at `offset` breaks, none where nothing does.
  pub(crate) fn fragmentation_for_child(&self, offset: LayoutUnit) -> Option<BlockFragmentation> {
    Some(BlockFragmentation {
      fragmentainer_block_size: self.fragmentainer_capacity(true)?,
      fragmentainer_offset: self.fragmentainer_offset(true) + offset,
      requires_content_before_breaking: self.requires_content_before_breaking,
      ..self.block_fragmentation?
    })
  }

  /// Blink's `IsForcedBreakValue`, for pages.
  pub(crate) fn forces_break(&self, value: BreakBetween) -> bool {
    self.has_block_fragmentation() && value.forces_page_break()
  }

  /// Whether the box may go back to a breakpoint better than one of `appeal`.
  pub(crate) fn has_better_early_break(&self, appeal: BreakAppeal) -> bool {
    self
      .info
      .early_break
      .as_ref()
      .is_some_and(|early_break| early_break.break_appeal > appeal)
  }

  /// Keeps `early_break` to go back to.
  pub(crate) fn keep_early_break(&mut self, early_break: EarlyBreak) {
    self.info.early_break = Some(Rc::new(early_break));
  }

  /// Blink's `IsEarlyBreakTarget` for a block child, or for the next line as `None`.
  pub(crate) fn is_early_break_target(
    &self,
    early_break: &EarlyBreak,
    child: Option<BoxId>,
  ) -> bool {
    match (&early_break.target, child) {
      // A line, or a row of a flex container.
      (EarlyBreakTarget::Line(line_number), _) => *line_number == self.line_count,
      (EarlyBreakTarget::Block { node, .. }, Some(child)) => {
        early_break.is_break_before() && *node == child
      }
      _ => false,
    }
  }

  /// Blink's `CalculateBreakBetweenValue` for `child` laid out as `result`.
  pub(crate) fn break_between(&self, child: BreakChild<'_>, result: &LayoutResult) -> BreakBetween {
    let initial_break_before = result.break_info.initial_break_before.unwrap_or_default();
    let Some((_, style)) = child else {
      return self.joined_break_between_value(initial_break_before);
    };
    let is_laid_out = result.status == LayoutStatus::Success;

    if is_laid_out && !result.break_info.is_first_for_node {
      return BreakBetween::Auto;
    }

    let break_before =
      self.joined_break_between_value(style.breaks.break_before.join(initial_break_before));

    // A child on another named page than the one so far starts a new page.
    if self.has_block_fragmentation()
      && is_laid_out
      && !break_before.forces_page_break()
      && self.page_name_for_child_fragment(result, style) != self.current_page_name()
    {
      return BreakBetween::Page;
    }
    break_before
  }

  /// Blink's `IsBreakableAtStartOfResumedContainer`.
  pub(crate) fn is_breakable_at_start(&self, is_first_for_node: bool) -> bool {
    self.min_break_appeal() != BreakAppeal::LastResort
      && is_break_inside(self.previous())
      && is_first_for_node
  }

  /// How good a break of value `break_between` before a child is, `is_first_for_node` where the
  /// child starts there.
  pub(crate) fn appeal_of_break_between(
    &self,
    break_between: BreakBetween,
    has_container_separation: bool,
    is_first_for_node: bool,
  ) -> BreakAppeal {
    let appeal = if has_container_separation {
      BreakAppeal::Perfect
    } else if self.is_breakable_at_start(is_first_for_node) {
      self.min_break_appeal()
    } else {
      return BreakAppeal::LastResort;
    };

    if self.has_block_fragmentation() && break_between.avoids_page_break() {
      appeal.min(BreakAppeal::ViolatingBreakAvoid)
    } else {
      appeal
    }
  }

  /// Blink's `CalculateBreakAppealBefore` for `child` laid out as `result`.
  pub(crate) fn appeal_before(
    &self,
    child: BreakChild<'_>,
    result: &LayoutResult,
    has_container_separation: bool,
  ) -> BreakAppeal {
    self.appeal_of_break_between(
      self.break_between(child, result),
      has_container_separation || result.status != LayoutStatus::Success,
      result.break_info.is_first_for_node,
    )
  }

  /// Blink's `BreakBeforeChildIfNeeded` for a block-level `child` laid out as `result` at `offset`:
  /// whether the layout broke before it. The row a child `is_row_item` of keeps the breakpoint
  /// before it.
  pub(crate) fn break_before_child_if_needed(
    &mut self,
    child: (BoxId, &LayoutStyle),
    result: &LayoutResult,
    offset: LayoutUnit,
    has_container_separation: bool,
    is_row_item: bool,
  ) -> Result<bool, LayoutStatus> {
    if has_container_separation
      && !is_row_item
      && self.forces_break(self.break_between(Some(child), result))
    {
      self.break_before_child(Some(child), Some(result), BreakAppeal::Perfect, true);
      return Ok(true);
    }

    let appeal = self.appeal_before(Some(child), result, has_container_separation);

    if self.move_past_breakpoint(Some(child), result, offset, appeal) {
      if !is_row_item {
        self.update_early_break(child, result, appeal);
      }
      return Ok(false);
    }
    self.attempt_soft_break(Some(child), Some(result), appeal)?;
    Ok(true)
  }

  /// Blink's `BreakBeforeChild`, for `child` laid out as `result`, none for a flex row.
  pub(crate) fn break_before_child(
    &mut self,
    child: BreakChild<'_>,
    result: Option<&LayoutResult>,
    appeal: BreakAppeal,
    is_forced_break: bool,
  ) {
    if self.propagates_break_values
      && !is_forced_break
      && let (Some((_, style)), Some(result)) = (child, result)
    {
      self.propagate_child_break_values(result, style);
    }
    self.add_break_before_child(child.map(|(node, _)| node), appeal, is_forced_break);
  }

  /// Blink's `AttemptSoftBreak`: breaks before `child`, unless a breakpoint seen earlier is better.
  pub(crate) fn attempt_soft_break(
    &mut self,
    child: BreakChild<'_>,
    result: Option<&LayoutResult>,
    appeal: BreakAppeal,
  ) -> Result<(), LayoutStatus> {
    if self.has_better_early_break(appeal) {
      return Err(LayoutStatus::NeedsEarlierBreak);
    }
    self.break_before_child(child, result, appeal, false);
    Ok(())
  }

  /// Blink's `MovePastBreakpoint`: whether `child` laid out as `result` at `offset` fits, or
  /// breaking before it is no better than going on. A caller that goes on with a block child keeps
  /// its breakpoints with [`Self::update_early_break`].
  pub(crate) fn move_past_breakpoint(
    &mut self,
    child: BreakChild<'_>,
    result: &LayoutResult,
    offset: LayoutUnit,
    appeal_before: BreakAppeal,
  ) -> bool {
    let info = &result.break_info;

    if result.status != LayoutStatus::Success {
      return false;
    }
    if child.is_some() && !info.is_first_for_node {
      return true;
    }

    let Some(capacity) = self.fragmentainer_capacity(true) else {
      return true;
    };
    let token = info.break_token.as_deref();
    let breaks_inside = is_break_inside(token);
    let space_left = capacity - (self.fragmentainer_offset(true) + offset);

    if space_left < LayoutUnit::ZERO
      || (space_left == LayoutUnit::ZERO
        && breaks_inside
        && !token.is_some_and(|token| token.is_at_block_end))
    {
      return false;
    }
    // Breaking at the page start makes no progress.
    if space_left >= capacity && !self.is_breakable_at_start(info.is_first_for_node) {
      return true;
    }
    if result.block_size_for_fragmentation() <= space_left {
      let appeal_inside = info.appeal_inside();

      // Breaking inside is better than before only where it is as good.
      return (!breaks_inside && appeal_inside == BreakAppeal::Perfect)
        || (appeal_inside >= appeal_before && !self.has_better_early_break(appeal_inside));
    }

    let must_stay =
      appeal_before == BreakAppeal::LastResort && self.requires_content_before_breaking;

    self.info.is_block_size_for_fragmentation_clamped |= must_stay;
    must_stay
  }

  /// Blink's `UpdateEarlyBreakAtBlockChild`: keeps the breakpoint before or inside `child` the
  /// layout may come back to.
  pub(crate) fn update_early_break(
    &mut self,
    (child, style): (BoxId, &LayoutStyle),
    result: &LayoutResult,
    appeal_before: BreakAppeal,
  ) {
    let info = &result.break_info;

    if !self.has_block_fragmentation() || !info.is_first_for_node {
      return;
    }

    let mut appeal_inside = BreakAppeal::LastResort;

    if let Some(breakpoint) = &info.early_break {
      appeal_inside = info.appeal_of_break_inside(
        breakpoint.break_appeal,
        style.breaks.break_inside.avoids_page_break(),
      );
      if !self.has_better_early_break(breakpoint.break_appeal) {
        self.keep_early_break(EarlyBreak::block(
          child,
          appeal_inside,
          Some(Rc::clone(breakpoint)),
        ));
      }
    }
    if appeal_before > appeal_inside && !self.has_better_early_break(appeal_before) {
      self.keep_early_break(EarlyBreak::block(child, appeal_before, None));
    }
  }

  /// Blink's `FinishFragmentation` for a box `block_size` tall across its fragments: the block size
  /// and the intrinsic block size of this one.
  pub(crate) fn finish_fragmentation(
    &mut self,
    block_size: LayoutUnit,
    intrinsic_block_size: LayoutUnit,
  ) -> Result<(LayoutUnit, LayoutUnit), LayoutStatus> {
    self.fragments_total_block_size = block_size;

    let consumed_block_size = self.previously_consumed_block_size();
    let is_past_end = self.is_past_block_end();
    let earlier_overflow = self
      .previous()
      .map_or(LayoutUnit::ZERO, |token| token.monolithic_overflow);
    let desired_block_size = (block_size - consumed_block_size).clamp_negative_to_zero();
    let block_end = self.border_padding.block_end;
    // A last-resort breakpoint before the trailing border and padding, progress guaranteed.
    let breakable_block_end = if !self.should_prevent_break_before_block_end_decorations
      && (desired_block_size > block_end || earlier_overflow > LayoutUnit::ZERO)
    {
      block_end
    } else {
      LayoutUnit::ZERO
    };
    // Tall unbreakable content inside lets the fragment take more space than is left.
    let space_left = self
      .fragmentainer_space_left(false)
      .max(intrinsic_block_size - breakable_block_end);
    let overflows = self.has_block_fragmentation() && desired_block_size > space_left;
    let mut sizes = (desired_block_size, intrinsic_block_size);

    if is_past_end {
      sizes.0 = LayoutUnit::ZERO;
    } else if overflows {
      sizes = (
        (desired_block_size - breakable_block_end).min(space_left),
        space_left,
      );
      self.did_break_self = true;
    }

    if consumed_block_size > LayoutUnit::ZERO
      && (self.box_decoration_break == BoxDecorationBreak::Slice || is_past_end)
    {
      self.includes_block_start = false;
    }
    if (self.did_break_self && !self.should_clone_box_end_decorations) || is_past_end {
      self.includes_block_end = false;
    }
    self.token.consumed_block_size = consumed_block_size + sizes.0;
    self.fragment_block_size = sizes.0;

    if !self.has_block_fragmentation() {
      return Ok(sizes);
    }
    if sizes.0 == LayoutUnit::ZERO {
      // Steer clear of the monolithic overflow an earlier page left on the next one too.
      self.reserve_space_for_monolithic_overflow(
        earlier_overflow - self.fragmentainer_capacity(false).unwrap_or_default(),
      );
    }

    if self.should_break_inside_for_content() {
      let was_broken_by_child = self.has_inflow_child_break_inside || self.has_float_break;
      let ends_here = !overflows && (!was_broken_by_child || self.is_known_to_fit_in_fragmentainer);

      if !is_past_end && ends_here && self.has_non_visible_block_overflow {
        return Err(LayoutStatus::DisableFragmentation);
      }
      if is_past_end || ends_here {
        self.token.is_at_block_end = true;
        self.token.consumed_block_size = consumed_block_size + sizes.0.max(space_left);
      } else if !self.should_clone_box_end_decorations {
        self.includes_block_end = false;
      }
    } else if overflows {
      if desired_block_size <= intrinsic_block_size {
        if self.info.early_break.is_some() {
          return Err(LayoutStatus::NeedsEarlierBreak);
        }
        self.clamp_break_appeal(BreakAppeal::LastResort);
      }
      // The block-start border and padding do not fit: breaking here is a last resort.
      if consumed_block_size == LayoutUnit::ZERO && space_left < self.border_padding.block_start {
        self.clamp_break_appeal(BreakAppeal::LastResort);
      }
    } else {
      self.token.is_at_block_end = true;
    }
    Ok(sizes)
  }
}
