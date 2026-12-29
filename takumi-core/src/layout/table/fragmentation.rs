//! What a table alone does over pages: it repeats its header and footer. After Blink's
//! [`TableLayoutAlgorithm`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/table/table_layout_algorithm.cc),
//! under the notice in LICENSE-CHROMIUM.

use std::rc::Rc;

use crate::{
  geometry::{NodeId, Point},
  layout::{
    constraint_space::ConstraintSpace,
    fragmentation_layout_input::ChildBreakToken,
    layout_result::{LayoutResult, LayoutStatus},
    table::{
      TableBreakTokenData, TableLayoutAlgorithm, constraint_space_data::TableConstraintSpaceData,
    },
  },
  layout_unit::LayoutUnit,
};
#[cfg(feature = "fragmentation")]
use crate::{
  layout::{
    break_appeal::BreakAppeal,
    break_token_algorithm_data::BreakTokenAlgorithmData,
    fragmentation_utils::{
      FlexItemBreak, break_before_child, is_avoid_break_inside_value, is_break_inside,
      move_past_breakpoint,
    },
    table::{constraint_space_data::TablePart, structure::TableChild},
  },
  style::BoxDecorationBreak,
};

/// The table header and footer a fragment repeats: whether the header does, and the block size
/// a repeated footer reserves at the page end.
#[derive(Clone, Copy, Default)]
pub(super) struct RepeatedSections {
  pub(super) header: bool,
  pub(super) footer: Option<LayoutUnit>,
}

#[cfg(feature = "fragmentation")]
impl TableLayoutAlgorithm<'_, '_> {
  /// What the table's last fragment left for this one.
  pub(super) fn resumed(&self) -> Option<Rc<TableBreakTokenData>> {
    match self.frame.resumed_data()? {
      BreakTokenAlgorithmData::Table(data) => Some(Rc::clone(data)),
      _ => None,
    }
  }

  /// Whether `box-decoration-break: clone` repeats the table's border and padding on each fragment.
  pub(super) fn clones_box_decorations(&self) -> bool {
    self.frame.builder.box_decoration_break == BoxDecorationBreak::Clone
  }

  pub(super) fn clones_box_end(&self) -> bool {
    self.frame.builder.should_clone_box_end_decorations
  }

  /// The monolithic overflow an earlier page pushed into this one.
  pub(super) fn monolithic_overflow(&self) -> LayoutUnit {
    let token = self.frame.input.break_token.as_deref();

    token.map_or(LayoutUnit::ZERO, |token| token.monolithic_overflow)
  }

  /// Blink's search for repeatable table headers and footers in `entries`: a header or footer
  /// group repeats when it is at most a quarter of the page and its `break-inside` avoids breaks,
  /// as [css-tables-3](https://www.w3.org/TR/css-tables-3/#repeated-headers) allows. Repeating
  /// starts on the table box's first page.
  pub(super) fn repeated_sections(
    &self,
    entries: &[(usize, ChildBreakToken)],
    data: &TableConstraintSpaceData,
    has_entered_table_box: bool,
  ) -> RepeatedSections {
    let mut repeated = RepeatedSections::default();
    let Some(fragmentation) = self.frame.space.block_fragmentation else {
      return repeated;
    };
    let max_block_size = fragmentation.fragmentainer_block_size / 4;

    for (index, token) in entries {
      let (node, child) = self.structure.children[*index];
      let is_header = self.structure.is_header(child);
      let TableChild::Section(section) = child else {
        continue;
      };

      if !(is_header || self.structure.is_footer(child)) || is_break_inside(token.as_deref()) {
        continue;
      }

      let block_size = data.rows.sections[section].block_size;
      let break_inside = self.frame.tree.layout_style(node).breaks.break_inside;
      let starts_repeating = !has_entered_table_box
        && block_size <= max_block_size
        && is_avoid_break_inside_value(self.frame.space, break_inside);

      if !starts_repeating && !Self::is_repeated(token) {
        continue;
      }
      if is_header {
        repeated.header = true;
      } else {
        let border = if self.structure.borders.is_collapsed {
          self.border_padding.bottom
        } else {
          LayoutUnit::ZERO
        };

        repeated.footer = Some(block_size + data.spacing.1 + border);
      }
    }
    repeated
  }

  /// Blink's `ReserveSpaceInFragmentainer`: the page a section lays out in, less the space the
  /// repeated header and footer take.
  pub(super) fn reserve_space_in_fragmentainer(space: &mut ConstraintSpace, reserved: LayoutUnit) {
    if let Some(fragmentation) = space.block_fragmentation.as_mut() {
      fragmentation.fragmentainer_block_size =
        (fragmentation.fragmentainer_block_size - reserved).clamp_negative_to_zero();
    }
  }

  /// The repeated `section` laid out at `token` with no fragmentation, so nothing inside it breaks
  /// and it propagates no break values, to repeat on the next page when `may_repeat_again`.
  pub(super) fn lay_out_repeated_section(
    &mut self,
    section: NodeId,
    space: &mut ConstraintSpace,
    token: &ChildBreakToken,
    may_repeat_again: bool,
  ) -> Rc<LayoutResult> {
    space.should_repeat = may_repeat_again;
    space.should_propagate_child_break_values = false;
    self
      .frame
      .tree
      .lay_out_repeatable_root(section, space, token.as_deref())
  }

  pub(super) fn is_repeated(token: &ChildBreakToken) -> bool {
    token.as_deref().is_some_and(|token| token.is_repeated)
  }

  /// Whether a layout that ended with `status` found that the table box ends in its fragment.
  pub(super) fn ends_table_box(status: LayoutStatus) -> bool {
    status == LayoutStatus::NeedsRelayoutAsLastTableBox
  }

  /// Takes in the `entries` the fragment did not reach, with the `pending_footer` it still repeats
  /// at that location and of that block size: whether no child is left for the next fragment.
  pub(super) fn finish_children(
    &mut self,
    data: &Rc<TableConstraintSpaceData>,
    mut entries: &[(usize, ChildBreakToken)],
    pending_footer: Option<(Point<LayoutUnit>, LayoutUnit)>,
    has_entered_non_repeated_section: bool,
  ) -> bool {
    if let Some((location, block_size)) = pending_footer {
      let count = self.add_pending_repeated_footer(
        data,
        entries,
        location,
        block_size,
        has_entered_non_repeated_section,
      );

      entries = &entries[count..];
    }
    // A break before the table box can skip a footer that already repeated. Its sequence number
    // stays, along with any other continuation left.
    while let [(_, Some(token)), rest @ ..] = entries {
      self.frame.builder.resume_child(token);
      entries = rest;
    }
    entries.is_empty()
  }

  /// Keeps what the next fragment resumes from, and the `sides` of the box this one includes. A
  /// table box that ends here with a header laid out to repeat, or with cloned block-end
  /// decorations, has to lay out again without them.
  pub(super) fn keep_for_next_fragment(
    &mut self,
    progress: TableBreakTokenData,
    ends_table_box: bool,
    repeats_header: bool,
    sides: (bool, bool),
  ) -> Result<(), LayoutStatus> {
    if !self.frame.involved_in_block_fragmentation() {
      return Ok(());
    }
    if ends_table_box
      && progress.has_entered_table_box
      && (repeats_header || self.clones_box_end())
      && !self.is_known_to_be_last_table_box
    {
      return Err(LayoutStatus::NeedsRelayoutAsLastTableBox);
    }

    let builder = &mut self.frame.builder;

    (builder.includes_block_start, builder.includes_block_end) = sides;
    builder.break_token_data = Some(BreakTokenAlgorithmData::Table(Rc::new(progress)));
    Ok(())
  }

  /// The repeated footer of a broken fragment, found in `entries` and placed at `location`, or at
  /// the page end where monolithic content overflows it: how many entries that took.
  fn add_pending_repeated_footer(
    &mut self,
    data: &Rc<TableConstraintSpaceData>,
    entries: &[(usize, ChildBreakToken)],
    mut location: Point<LayoutUnit>,
    footer_block_size: LayoutUnit,
    has_entered_non_repeated_section: bool,
  ) -> usize {
    for (count, (index, token)) in entries.iter().enumerate() {
      let (node, child) = self.structure.children[*index];
      let TableChild::Section(section) = child else {
        self.frame.builder.add_break_token_before(node);
        continue;
      };

      if !self.structure.is_footer(child) {
        self.frame.builder.add_break_token_before(node);
        continue;
      }
      if has_entered_non_repeated_section && let Some(space_left) = self.space_left_past_offset() {
        location.y = location.y.min(space_left - footer_block_size);
      }

      let mut space = data.space(self.frame.space, TablePart::Section(section));
      let result = self.lay_out_repeated_section(node, &mut space, token, true);
      let builder = &mut self.frame.builder;
      let child = Some((node, self.frame.tree.layout_style(node)));
      let fits = token.as_deref().is_some_and(|token| !token.is_break_before) || {
        let offset = builder.fragmentainer_offset(true) + location.y;

        // The builder's own early break stays as the sections left it.
        move_past_breakpoint(
          self.frame.space,
          &mut builder.clone(),
          child,
          &result,
          offset,
          BreakAppeal::LastResort,
          &mut FlexItemBreak::default(),
        )
      };

      if fits {
        self.frame.place(node, token, location, result);
      } else {
        break_before_child(
          self.frame.space,
          builder,
          child,
          Some(&result),
          BreakAppeal::LastResort,
          false,
        );
      }
      return count + 1;
    }
    entries.len()
  }

  /// Blink's `FragmentainerCapacityForChildren` less the space's own offset.
  fn space_left_past_offset(&self) -> Option<LayoutUnit> {
    let fragmentation = self.frame.space.block_fragmentation?;

    Some(self.frame.builder.fragmentainer_capacity(true)? - fragmentation.fragmentainer_offset)
  }
}

/// A table that never breaks repeats nothing.
#[cfg(not(feature = "fragmentation"))]
impl TableLayoutAlgorithm<'_, '_> {
  pub(super) fn resumed(&self) -> Option<Rc<TableBreakTokenData>> {
    None
  }

  pub(super) fn clones_box_decorations(&self) -> bool {
    false
  }

  pub(super) fn clones_box_end(&self) -> bool {
    false
  }

  pub(super) fn monolithic_overflow(&self) -> LayoutUnit {
    LayoutUnit::ZERO
  }

  pub(super) fn repeated_sections(
    &self,
    _: &[(usize, ChildBreakToken)],
    _: &TableConstraintSpaceData,
    _: bool,
  ) -> RepeatedSections {
    RepeatedSections::default()
  }

  pub(super) fn reserve_space_in_fragmentainer(_: &mut ConstraintSpace, _: LayoutUnit) {}

  pub(super) fn lay_out_repeated_section(
    &mut self,
    section: NodeId,
    space: &mut ConstraintSpace,
    (): &ChildBreakToken,
    _: bool,
  ) -> Rc<LayoutResult> {
    self.frame.tree.layout(section, space)
  }

  pub(super) fn is_repeated((): &ChildBreakToken) -> bool {
    false
  }

  pub(super) fn ends_table_box(_: LayoutStatus) -> bool {
    false
  }

  pub(super) fn finish_children(
    &mut self,
    _: &Rc<TableConstraintSpaceData>,
    entries: &[(usize, ChildBreakToken)],
    _: Option<(Point<LayoutUnit>, LayoutUnit)>,
    _: bool,
  ) -> bool {
    entries.is_empty()
  }

  pub(super) fn keep_for_next_fragment(
    &mut self,
    _: TableBreakTokenData,
    _: bool,
    _: bool,
    _: (bool, bool),
  ) -> Result<(), LayoutStatus> {
    Ok(())
  }
}
