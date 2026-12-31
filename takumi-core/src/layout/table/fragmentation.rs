//! What a table alone does over pages: it repeats its header and footer. After Blink's
//! [`TableLayoutAlgorithm`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/table/table_layout_algorithm.cc),
//! under the notice in LICENSE-CHROMIUM.

use std::rc::Rc;

use crate::{
  geometry::Point,
  layout::{
    constraint_space::ConstraintSpace,
    fragmentation_layout_input::ChildBreakToken,
    frame::ChildEntries,
    layout_result::{LayoutResult, LayoutStatus},
    table::{TableBreakTokenData, TableLayoutAlgorithm, grid::Grid},
    tree::BoxId,
  },
  layout_unit::LayoutUnit,
};
#[cfg(feature = "fragmentation")]
use crate::{
  layout::{
    break_appeal::BreakAppeal,
    break_token_algorithm_data::BreakTokenAlgorithmData,
    fragmentation_utils::is_break_inside,
    table::{grid::TablePart, structure::TableChild},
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

/// The location, relative offset, and block size of a footer that a broken fragment still repeats.
type PendingFooter = (Point<LayoutUnit>, Point<LayoutUnit>, LayoutUnit);

#[cfg(feature = "fragmentation")]
impl<'t> TableLayoutAlgorithm<'t, '_> {
  /// What the table's last fragment left for this one.
  pub(super) fn resumed(&self) -> Option<&'t TableBreakTokenData> {
    match self.frame.resumed_data()? {
      BreakTokenAlgorithmData::Table(data) => Some(data),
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
    let token = self.frame.input.break_token.map(Rc::as_ref);

    token.map_or(LayoutUnit::ZERO, |token| token.monolithic_overflow)
  }

  /// Blink's search for repeatable table headers and footers in `entries`: a header or footer
  /// group repeats when it is at most a quarter of the page and its `break-inside` avoids breaks,
  /// as [css-tables-3](https://www.w3.org/TR/css-tables-3/#repeated-headers) allows. Repeating
  /// starts on the table box's first page.
  pub(super) fn repeated_sections(
    &self,
    entries: &ChildEntries<'_>,
    data: &Grid,
    has_entered_table_box: bool,
  ) -> RepeatedSections {
    let mut repeated = RepeatedSections::default();
    let Some(fragmentation) = self.frame.space.block_fragmentation else {
      return repeated;
    };
    let max_block_size = fragmentation.fragmentainer_block_size / 4;

    let children = &self.structure.children;
    let first = children.partition_point(|(_, child)| matches!(child, TableChild::TopCaption));
    for (index, token) in entries.in_range(first..first + self.structure.sections.len()) {
      let (node, child) = self.structure.children[index];
      let is_header = self.structure.is_header(child);
      let TableChild::Section(section) = child else {
        continue;
      };

      if !(is_header || self.structure.is_footer(child)) || is_break_inside(token.map(Rc::as_ref)) {
        continue;
      }

      let block_size = data.rows.sections[section].block_size;
      let break_inside = self.frame.tree.layout_style(node).breaks.break_inside;
      let starts_repeating =
        !has_entered_table_box && block_size <= max_block_size && break_inside.avoids_page_break();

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
    section: BoxId,
    space: &mut ConstraintSpace,
    token: ChildBreakToken<'_>,
    may_repeat_again: bool,
  ) -> Rc<LayoutResult> {
    space.should_repeat = may_repeat_again;
    space.should_propagate_child_break_values = false;
    self
      .frame
      .tree
      .lay_out_repeatable_root(section, space, token.map(Rc::as_ref))
  }

  pub(super) fn is_repeated(token: ChildBreakToken<'_>) -> bool {
    token.is_some_and(|token| token.is_repeated)
  }

  /// Whether a layout that ended with `status` found that the table box ends in its fragment.
  pub(super) fn ends_table_box(status: LayoutStatus) -> bool {
    status == LayoutStatus::NeedsRelayoutAsLastTableBox
  }

  /// Takes in the `entries` the fragment did not reach, with the `pending_footer` it still repeats
  /// at that location, moved by that relative offset, and of that block size: whether no child is left for the next fragment.
  pub(super) fn finish_children(
    &mut self,
    data: &Rc<Grid>,
    mut entries: ChildEntries<'_>,
    pending_footer: Option<PendingFooter>,
    has_entered_non_repeated_section: bool,
  ) -> bool {
    if let Some(footer) = pending_footer {
      self.add_pending_repeated_footer(
        data,
        &mut entries,
        footer,
        has_entered_non_repeated_section,
      );
    }
    // A break before the table box can skip a footer that already repeated. Its sequence number
    // stays, along with any other continuation left.
    for (_, token) in entries {
      let Some(token) = token else {
        return false;
      };
      self.frame.builder.resume_child(token);
    }
    true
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
    builder.token.algorithm_data = Some(BreakTokenAlgorithmData::Table(Rc::new(progress)));
    Ok(())
  }

  /// The repeated footer of a broken fragment, found in `entries` and placed at `location`, or at
  /// the page end where monolithic content overflows it.
  fn add_pending_repeated_footer(
    &mut self,
    data: &Rc<Grid>,
    entries: &mut ChildEntries<'_>,
    (mut location, relative_offset, footer_block_size): PendingFooter,
    has_entered_non_repeated_section: bool,
  ) {
    for (index, token) in entries {
      let (node, child) = self.structure.children[index];
      let TableChild::Section(section) = child else {
        self.frame.builder.add_break_token_before(node, false);
        continue;
      };

      if !self.structure.is_footer(child) {
        self.frame.builder.add_break_token_before(node, false);
        continue;
      }
      if has_entered_non_repeated_section && let Some(space_left) = self.space_left_past_offset() {
        location.y = location.y.min(space_left - footer_block_size);
      }

      let mut space = data.space(self.frame.space, TablePart::Section(section));
      let result = self.lay_out_repeated_section(node, &mut space, token, true);
      let builder = &mut self.frame.builder;
      let child = Some((node, self.frame.tree.layout_style(node)));
      let appeal = BreakAppeal::LastResort;
      let fits = token.is_some_and(|token| !token.is_break_before)
        // The builder stays as the sections left it.
        || builder
          .clone()
          .move_past_breakpoint(child, &result, location.y, appeal);

      if fits {
        self
          .frame
          .place_moved(node, token, location, relative_offset, result);
      } else {
        builder.break_before_child(child, Some(&result), appeal, false);
      }
      return;
    }
  }

  /// Blink's `FragmentainerCapacityForChildren` less the space's own offset.
  fn space_left_past_offset(&self) -> Option<LayoutUnit> {
    let fragmentation = self.frame.space.block_fragmentation?;

    Some(self.frame.builder.fragmentainer_capacity(true)? - fragmentation.fragmentainer_offset)
  }
}

/// A table that never breaks repeats nothing.
#[cfg(not(feature = "fragmentation"))]
impl<'t> TableLayoutAlgorithm<'t, '_> {
  pub(super) fn resumed(&self) -> Option<&'t TableBreakTokenData> {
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
    _: &ChildEntries<'_>,
    _: &Grid,
    _: bool,
  ) -> RepeatedSections {
    RepeatedSections::default()
  }

  pub(super) fn reserve_space_in_fragmentainer(_: &mut ConstraintSpace, _: LayoutUnit) {}

  pub(super) fn lay_out_repeated_section(
    &mut self,
    section: BoxId,
    space: &mut ConstraintSpace,
    _: ChildBreakToken<'_>,
    _: bool,
  ) -> Rc<LayoutResult> {
    self.frame.tree.layout(section, space)
  }

  pub(super) fn is_repeated(_: ChildBreakToken<'_>) -> bool {
    false
  }

  pub(super) fn ends_table_box(_: LayoutStatus) -> bool {
    false
  }

  pub(super) fn finish_children(
    &mut self,
    _: &Rc<Grid>,
    mut entries: ChildEntries<'_>,
    _: Option<PendingFooter>,
    _: bool,
  ) -> bool {
    entries.next().is_none()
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
