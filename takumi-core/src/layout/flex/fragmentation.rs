//! Flex containers that break over pages. The lines are laid out in one piece first, and each page
//! lays its items out from where they sit there.

use std::{
  mem::{swap, take},
  ops::ControlFlow,
  rc::Rc,
};

use crate::{
  layout::{
    block_break_token::BlockBreakToken,
    break_appeal::BreakAppeal,
    break_token::BreakToken,
    break_token_algorithm_data::BreakTokenAlgorithmData,
    constraint_space::ConstraintSpace,
    early_break::{EarlyBreak, EarlyBreakTarget},
    flex::{
      alignment::ItemPosition,
      item::{FlexItem, GivenSizes},
      layout::{Baselines, FlexLayoutAlgorithm},
    },
    fragmentation_layout_input::ChildBreakToken,
    fragmentation_utils::{
      attempt_soft_break, break_before_child, child_break_values,
      fragmentation_layout_input_for_child, is_avoid_break_value, is_break_inside,
      is_breakable_at_start_of_resumed_container, is_early_break_target, is_forced_break_value,
      join_fragmentainer_break_values,
    },
    frame::LayoutFrame,
    layout_result::{LayoutResult, LayoutStatus},
    layout_style::LayoutStyle,
    logical_rect::LogicalOffset,
    tree::BoxId,
  },
  layout_unit::LayoutUnit,
  style::{BoxDecorationBreak, BreakBetween},
};

/// Blink's `FlexBreakBeforeRow`: whether the container broke before a row, at its start or once
/// past it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum BreakBeforeRow {
  #[default]
  None,
  AtStart,
  PastStart,
}

/// Blink's `FlexBreakTokenData`: the container laid out in one piece, as far as the pages so far
/// have placed it.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct FlexBreakTokenData {
  lines: Vec<PagedLine>,
  /// The joined break values between each row, or before and after every column.
  row_breaks: Vec<BreakBetween>,
  out_of_flow: Vec<BoxId>,
  intrinsic_block_size: LayoutUnit,
  break_before_row: BreakBeforeRow,
  /// The gap between lines, with the space `align-content` puts there.
  pub(super) gap_between_lines: LayoutUnit,
}

#[derive(Debug, Clone, PartialEq)]
struct PagedLine {
  cross_offset: LayoutUnit,
  cross_size: LayoutUnit,
  /// How far breaks on earlier pages moved the line's items.
  adjustment: LayoutUnit,
  /// The gap after the line's first item, with the space `justify-content` puts there.
  gap_between_items: LayoutUnit,
  is_finished: bool,
  items: Vec<PagedItem>,
}

impl PagedLine {
  /// Blink's `LineCrossEnd`.
  fn cross_end(&self) -> LayoutUnit {
    self.cross_size + self.cross_offset + self.adjustment
  }
}

#[derive(Debug, Clone, PartialEq)]
struct PagedItem {
  node: BoxId,
  /// The border box's offset in the container laid out in one piece.
  offset: LogicalOffset,
  position: ItemPosition,
  main_size: LayoutUnit,
  margin_block_end: LayoutUnit,
  /// The block size the item has yet to lay out on later pages.
  remaining_block_size: LayoutUnit,
  is_initial_block_size_indefinite: bool,
  is_basis_indefinite: bool,
}

impl FlexBreakTokenData {
  /// Blink's `row_break_between_outputs` before the items join theirs in.
  pub(super) fn reset_row_breaks(
    &mut self,
    space: &ConstraintSpace,
    is_column: bool,
    line_count: usize,
  ) {
    if space.should_propagate_child_break_values() {
      self.row_breaks = vec![BreakBetween::Auto; if is_column { 2 } else { line_count + 1 }];
    }
  }

  /// Joins in the break values of an item laid out as `result`, the first or last of its line.
  pub(super) fn join_row_breaks(
    &mut self,
    space: &ConstraintSpace,
    is_column: bool,
    (line, is_first, is_last): (usize, bool, bool),
    (style, result): (&LayoutStyle, &LayoutResult),
  ) {
    if !space.should_propagate_child_break_values() {
      return;
    }

    let (before, after) = child_break_values(style, result);
    let index = if is_column { 0 } else { line };
    let mut join = |index: usize, value| {
      self.row_breaks[index] = join_fragmentainer_break_values(self.row_breaks[index], value);
    };

    if !is_column || is_first {
      join(index, before);
    }
    if !is_column || is_last {
      join(index + 1, after);
    }
  }

  pub(super) fn add_line(
    &mut self,
    cross_offset: LayoutUnit,
    cross_size: LayoutUnit,
    item_count: usize,
  ) {
    self.lines.push(PagedLine {
      cross_offset,
      cross_size,
      adjustment: LayoutUnit::ZERO,
      gap_between_items: LayoutUnit::ZERO,
      is_finished: false,
      items: Vec::with_capacity(item_count),
    });
  }

  /// Blink's `FlexItemIterator`: the items this page lays out, those `token` resumes first.
  fn entries(&self, token: Option<&BlockBreakToken>, is_column: bool) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();

    for child in token
      .into_iter()
      .flat_map(|token| &token.child_break_tokens)
    {
      let BreakToken::Block(child) = child else {
        continue;
      };
      let found = self.lines.iter().enumerate().find_map(|(line, paged)| {
        let item = paged
          .items
          .iter()
          .position(|item| item.node == child.node)?;

        Some((line, item))
      });

      if let Some((line, item)) = found {
        entries.push(Entry {
          line,
          item,
          token: Some(Rc::clone(child)),
        });
      }
    }
    if token.is_some_and(|token| token.has_seen_all_children) {
      return entries;
    }

    // Each column resumes past its own last token. A row that broke has a token for each of its
    // items that goes on, unless the break came before the whole row.
    let mut first_items = vec![0; self.lines.len()];

    for entry in &entries {
      first_items[entry.line] = entry.item + 1;
    }

    let first_line = match entries.last() {
      Some(last) if !is_column => {
        let is_before_row = last.item == 0
          && self.break_before_row != BreakBeforeRow::None
          && last
            .token
            .as_ref()
            .is_some_and(|token| token.is_break_before);

        last.line + usize::from(!is_before_row)
      }
      _ => 0,
    };

    for (line, paged) in self.lines.iter().enumerate().skip(first_line) {
      if !paged.is_finished {
        entries.extend((first_items[line]..paged.items.len()).map(|item| Entry {
          line,
          item,
          token: None,
        }));
      }
    }
    entries
  }
}

/// An item to lay out on this page, and where it resumes.
struct Entry {
  line: usize,
  item: usize,
  token: ChildBreakToken,
}

/// What a layout found for the one after it, as Blink's `RelayoutAndBreakEarlierForFlex` and
/// `RelayoutWithNewRowSizes` pass it on.
#[derive(Default)]
pub(super) struct Relayout {
  /// Where each column breaks, none for a container whose columns do not break apart.
  column_early_breaks: Vec<Option<Rc<EarlyBreak>>>,
  /// How much each row grows to hold the items that a break pushed down.
  row_growth: Option<Vec<LayoutUnit>>,
}

/// A line as this page lays it out.
#[derive(Clone, Default)]
struct LineOnPage {
  has_entered: bool,
  broke_inside: bool,
  /// Whether a better breakpoint came before the one that did not fit.
  needs_earlier_break: bool,
  growth: LayoutUnit,
  /// How far the items of one of several columns reach.
  column_block_size: LayoutUnit,
  early_break: Option<Rc<EarlyBreak>>,
  break_after: BreakBetween,
}

/// The state of laying out one page.
struct Page {
  lines: Vec<LineOnPage>,
  /// Where the page starts in the container laid out in one piece.
  start: LayoutUnit,
  /// How far the items reach.
  block_size: LayoutUnit,
  early_break: Option<Rc<EarlyBreak>>,
  /// Whether the last page broke before a row.
  resumes_row: bool,
  has_finished_line: bool,
}

impl FlexLayoutAlgorithm<'_, '_> {
  /// Takes over what the last page left: the out-of-flow children to place, and the intrinsic block
  /// size.
  pub(super) fn resume(&mut self) -> Option<(Vec<BoxId>, LayoutUnit)> {
    let BreakTokenAlgorithmData::Flex(data) = self.frame.resumed_data()? else {
      return None;
    };

    self.pages = FlexBreakTokenData::clone(data);
    Some((
      take(&mut self.pages.out_of_flow),
      self.pages.intrinsic_block_size,
    ))
  }

  pub(super) fn keep_item_for_pages(
    &mut self,
    item: &FlexItem,
    offset: LogicalOffset,
    margin_block_end: LayoutUnit,
    gap: LayoutUnit,
    result: &LayoutResult,
  ) {
    let Some(line) = self.pages.lines.last_mut() else {
      return;
    };

    if line.items.is_empty() {
      line.gap_between_items = gap;
    }
    line.items.push(PagedItem {
      node: item.node,
      offset,
      position: item.position,
      main_size: item.flexed_border_box_size(),
      margin_block_end,
      remaining_block_size: result.size.block_size,
      is_initial_block_size_indefinite: item.is_initial_block_size_indefinite,
      is_basis_indefinite: item.is_basis_indefinite,
    });
  }

  /// Whether this page has the block center and the block end of the container, for its out-of-flow
  /// children.
  pub(super) fn block_edges_on_page(&mut self, intrinsic_block_size: LayoutUnit) -> (bool, bool) {
    if !self.frame.builder.should_break() {
      self.block_size = self.block_size_for(intrinsic_block_size);
      return (true, true);
    }

    let center = self.block_size / 2 - self.frame.previously_consumed_block_size();

    (
      self
        .frame
        .builder
        .fragmentainer_capacity(true)
        .is_none_or(|capacity| center <= capacity),
      false,
    )
  }

  /// Hands the break values of the first and last row to the container, and what is left to the
  /// next page.
  pub(super) fn end_page(&mut self, out_of_flow: Vec<BoxId>, intrinsic_block_size: LayoutUnit) {
    let builder = &mut self.frame.builder;

    if self.frame.space.should_propagate_child_break_values()
      && let (Some(&first), Some(&last)) =
        (self.pages.row_breaks.first(), self.pages.row_breaks.last())
    {
      builder.initial_break_before = Some(first);
      builder.previous_break_after = last;
    }
    if self.frame.space.has_block_fragmentation() {
      self.pages.out_of_flow = out_of_flow;
      self.pages.intrinsic_block_size = intrinsic_block_size;
      builder.break_token_data = Some(BreakTokenAlgorithmData::Flex(Rc::new(take(
        &mut self.pages,
      ))));
    }
  }

  /// Blink's `GiveItemsFinalPositionAndSizeForFragmentation` and `FinishFragmentation`: the block
  /// size and the intrinsic block size of this fragment.
  pub(super) fn lay_out_page(
    &mut self,
    intrinsic_block_size: &mut LayoutUnit,
  ) -> Result<(LayoutUnit, LayoutUnit), LayoutStatus> {
    let input = self.frame.input;
    let token = input.break_token.as_ref();
    let consumed = LayoutFrame::consumed_by_child(&input.break_token).unwrap_or(LayoutUnit::ZERO);
    let border_padding = self.frame.builder.border_padding;
    let entries = self.pages.entries(
      self.frame.tree.without_out_of_flow_tokens(token).as_deref(),
      self.is_column,
    );
    let line_count = self.pages.lines.len();
    let has_columns = self.is_column && line_count > 1;
    let mut page = Page {
      lines: vec![LineOnPage::default(); line_count],
      start: consumed,
      block_size: border_padding.block_start,
      early_break: input.early_break.clone(),
      resumes_row: self.pages.break_before_row != BreakBeforeRow::None,
      has_finished_line: false,
    };

    // The cloned border and padding of the earlier fragments are not part of the content.
    if let Some(token) = token
      && self.frame.style.breaks.box_decoration_break == BoxDecorationBreak::Clone
      && is_break_inside(Some(token))
      && page.start != LayoutUnit::MAX
    {
      page.start -= (token.sequence_number as i32 + 1) * border_padding.block_sum()
        - border_padding.block_start;
    }
    self.baselines = Baselines::default();

    for (index, entry) in entries.iter().enumerate() {
      let line = entry.line;

      if self.is_column {
        if let Some(early_break) = self.relayout.column_early_breaks.get(line) {
          page.early_break = early_break.clone();
        } else if line != 0 {
          page.early_break = None;
        }
        if page.lines[line].broke_inside || page.lines[line].needs_earlier_break {
          continue;
        }
      } else if line != 0 && page.lines[line - 1].broke_inside {
        break;
      }

      // Each of several columns breaks on its own.
      if has_columns {
        self.swap_column(&mut page.lines[line]);
      }

      let flow = self.lay_out_entry(entry, entries.get(index + 1), &mut page);

      if has_columns {
        self.swap_column(&mut page.lines[line]);
      }
      match flow {
        Ok(ControlFlow::Continue(())) => {}
        Ok(ControlFlow::Break(())) => break,
        Err(_) if has_columns => page.lines[line].needs_earlier_break = true,
        Err(status) => return Err(status),
      }
    }

    if page.lines.iter().any(|line| line.needs_earlier_break) {
      self.next_relayout.column_early_breaks = page
        .lines
        .into_iter()
        .map(|line| line.early_break.filter(|_| line.needs_earlier_break))
        .collect();
      self.frame.builder.early_break = self
        .next_relayout
        .column_early_breaks
        .iter()
        .find_map(Clone::clone);
      return Err(LayoutStatus::NeedsEarlierBreak);
    }
    if (self.is_multi_line || !self.is_cross_size_definite())
      && page.lines.iter().any(|line| line.growth > LayoutUnit::ZERO)
    {
      self.next_relayout = Relayout {
        column_early_breaks: take(&mut self.relayout.column_early_breaks),
        row_growth: Some(page.lines.iter().map(|line| line.growth).collect()),
      };
      return Err(LayoutStatus::NeedsRelayoutWithRowCrossSizeChanges);
    }
    if !self.frame.builder.has_inflow_child_break_inside {
      self.frame.see_all_children();
    }
    *intrinsic_block_size = (*intrinsic_block_size).max(page.block_size + consumed);

    let fragment_intrinsic_block_size = page.block_size + border_padding.block_end;
    let block_size = self
      .block_size_for(self.frame.previously_consumed_block_size() + fragment_intrinsic_block_size);

    self
      .frame
      .finish_fragmentation(block_size, fragment_intrinsic_block_size)
  }

  /// Exchanges the builder's breakpoint and break value with those of a column.
  fn swap_column(&mut self, column: &mut LineOnPage) {
    let builder = &mut self.frame.builder;

    swap(&mut builder.early_break, &mut column.early_break);
    swap(&mut builder.previous_break_after, &mut column.break_after);
  }

  /// Lays one item out on `page`, with the entry after it, and whether to go on.
  fn lay_out_entry(
    &mut self,
    entry: &Entry,
    next: Option<&Entry>,
    page: &mut Page,
  ) -> Result<ControlFlow<()>, LayoutStatus> {
    let &Entry { line, item, .. } = entry;
    let token = entry.token.as_deref();
    let is_column = self.is_column;
    let line_count = self.pages.lines.len();
    let is_last_item = item + 1 == self.pages.lines[line].items.len();
    let starts_row = !is_column
      && item == 0
      && token.is_none_or(|token| token.is_break_before && page.resumes_row);
    let PagedItem {
      node,
      offset: LogicalOffset { inline_offset, .. },
      ..
    } = self.pages.lines[line].items[item];
    let style = self.frame.tree.layout_style(node);
    let (mut offset, mut row_offset) = self.offset_on_page(entry, starts_row, page);

    if is_break_inside(token) {
      offset = self.frame.builder.border_padding.block_start;
      row_offset = self.pages.lines[line].cross_offset;
    }
    if let Some(early_break) = &page.early_break {
      if !is_column {
        self.frame.builder.line_count = line;
      }
      if is_early_break_target(early_break, &self.frame.builder, Some(node)) {
        if matches!(early_break.target, EarlyBreakTarget::Line(_)) {
          self.pages.break_before_row = BreakBeforeRow::AtStart;
        }
        self
          .frame
          .builder
          .add_break_before_child(Some(node), BreakAppeal::Perfect, false);
        return Ok(self.break_line(page, line, is_last_item));
      }
    }
    if let Some(row_growth) = &self.relayout.row_growth
      && !page.lines[line].has_entered
    {
      self.pages.lines[line].cross_size += row_growth[line];
      self.move_next_line(line, row_growth[line]);
    }

    let result = self.lay_out_item_on_page(entry, offset, page);

    if page.early_break.is_none() && self.frame.space.has_block_fragmentation() {
      if starts_row && self.break_before_row_if_needed(line, row_offset, node, page)? {
        return Ok(ControlFlow::Break(()));
      }

      let has_container_separation = if is_column {
        token.is_none() && (page.lines[line].has_entered || offset > LayoutUnit::ZERO)
      } else {
        (token.is_none() || starts_row) && offset > row_offset
      };

      if self.frame.break_before_child(
        node,
        &result,
        offset,
        has_container_separation,
        !is_column,
      )? {
        if is_column && item > 0 {
          self.suppress_gap(
            line,
            self.pages.lines[line].gap_between_items,
            page.block_size,
          );
        }
        return Ok(self.break_line(page, line, is_last_item));
      }
    }

    let is_at_block_end = result
      .break_info
      .break_token
      .as_deref()
      .is_none_or(|token| token.is_at_block_end);
    let mut block_end = offset + result.size.block_size;

    if is_at_block_end {
      block_end += take(&mut self.pages.lines[line].items[item].margin_block_end);
    } else {
      page.lines[line].broke_inside = true;
    }
    if is_column {
      self.consume_column_item(entry, &result, style, is_at_block_end);
      page.lines[line].column_block_size = page.lines[line].column_block_size.max(block_end);
    } else if self.relayout.row_growth.is_none()
      && !self
        .frame
        .tree
        .layout_box(node)
        .has_descendant_that_depends_on_percentage_block_size()
    {
      self.grow_row(line, block_end, is_at_block_end, page);
    }
    page.block_size = page.block_size.max(block_end);
    self
      .baselines
      .add_item(&result, offset, (line == 0, line + 1 == line_count));

    let has_broken = result.break_info.break_token.is_some();

    self.place(
      node,
      &entry.token,
      LogicalOffset::new(inline_offset, offset),
      result,
    );

    // A row ends at the last of its items that goes on.
    let ends_line = is_last_item
      || (!is_column && next.is_none_or(|next| next.line != line || next.token.is_some()));

    if ends_line {
      self.pages.lines[line].is_finished |= !page.lines[line].broke_inside;
      page.has_finished_line = true;
      if !is_column
        && (!has_broken || self.pages.lines[line].is_finished)
        && next.is_none_or(|next| next.token.is_none())
      {
        self.move_next_line(line, self.pages.lines[line].adjustment);
      }
    }
    page.lines[line].has_entered = true;
    Ok(ControlFlow::Continue(()))
  }

  /// Where an item and its row start on `page`, the line moved by the break that `entry` resumes
  /// past.
  fn offset_on_page(
    &mut self,
    entry: &Entry,
    starts_row: bool,
    page: &Page,
  ) -> (LayoutUnit, LayoutUnit) {
    let previous_row_end = entry
      .line
      .checked_sub(1)
      .map_or(LayoutUnit::ZERO, |previous| {
        self.pages.lines[previous].cross_end()
      });
    let line = &mut self.pages.lines[entry.line];
    let mut offset = line.items[entry.item].offset.block_offset;
    let mut row_offset = if self.is_column {
      LayoutUnit::ZERO
    } else {
      line.cross_offset
    };
    let mut item_adjustment = LayoutUnit::ZERO;

    if let Some(token) = entry.token.as_deref().filter(|token| token.is_break_before) {
      if token.is_forced_break {
        line.adjustment += page.start;
      } else if starts_row {
        if self.pages.break_before_row == BreakBeforeRow::AtStart {
          // The gap before the row already took what the last page had left.
          let unused = (page.start - previous_row_end).clamp_negative_to_zero();
          let consumed_gap = if unused == LayoutUnit::ZERO {
            LayoutUnit::ZERO
          } else {
            (row_offset + line.adjustment - previous_row_end).min(unused)
          };

          line.adjustment += page.start - previous_row_end - consumed_gap;
        }
      } else {
        item_adjustment = (page.start - (offset + line.adjustment)).clamp_negative_to_zero();
        if self.is_column {
          line.adjustment += item_adjustment;
        }
      }
    }
    if is_break_inside(self.frame.input.break_token.as_deref()) {
      let shift = page.start - line.adjustment - self.frame.builder.border_padding.block_start;

      offset -= shift;
      if !self.is_column {
        offset += item_adjustment;
        row_offset -= shift;
      }
    }
    (offset, row_offset)
  }

  fn lay_out_item_on_page(
    &mut self,
    entry: &Entry,
    offset: LayoutUnit,
    page: &Page,
  ) -> Rc<LayoutResult> {
    let line = &self.pages.lines[entry.line];
    let item = &line.items[entry.item];
    let mut cross_size = line.cross_size;

    if !self.is_column
      && let Some(token) = entry.token.as_deref()
    {
      cross_size = (cross_size
        - (page.start - (item.offset.block_offset + line.adjustment) - token.consumed_block_size))
        .clamp_negative_to_zero();
    }

    let mut space = self.space_for_layout(
      self.frame.tree.layout_style(item.node),
      item.position,
      item.is_initial_block_size_indefinite,
      GivenSizes {
        main: Some(item.main_size),
        line_cross: Some(cross_size),
        ..GivenSizes::default()
      },
    );

    self.frame.set_up_child_space(item.node, offset, &mut space);
    if self.frame.is_breakable(item.node) && self.grows_with_content(item) {
      space.encompass_intrinsic_block_size();
    }

    let input = fragmentation_layout_input_for_child(
      item.node,
      entry.token.clone(),
      page.early_break.as_deref(),
    );

    self.frame.tree.layout_fragment(item.node, &space, &input)
  }

  /// Blink's `MinBlockSizeShouldEncompassIntrinsicSize`: whether the item grows past its block size
  /// when a break pushes its content down.
  fn grows_with_content(&self, item: &PagedItem) -> bool {
    let tree = &self.frame.tree;

    if tree
      .layout_box(item.node)
      .has_descendant_that_depends_on_percentage_block_size()
    {
      return false;
    }

    let style = tree.layout_style(item.node);
    let height = &style.size.height;

    if self.is_column {
      let can_shrink = style.flex_shrink != 0.0 && self.available_size.block_size.is_some();

      return (item.is_basis_indefinite && !can_shrink)
        || ((height.is_auto() || height.is_content_or_intrinsic())
          && (!can_shrink || self.should_apply_auto_min_size(style)));
    }

    let container_height = &self.frame.style.size.height;
    let takes_container_height = !self.is_multi_line
      && self.is_cross_size_definite()
      && item.position == ItemPosition::Stretch
      && !(container_height.is_auto() || container_height.is_content_or_intrinsic());

    height.is_auto() && !takes_container_height
  }

  /// Blink's `ConsumeRemainingFragmentainerSpace` where the line broke: the fragment fills the rest
  /// of the page, and a forced break moves the line's later items up to the next page's start.
  fn fill_page(&mut self, page: &mut Page, line: usize) {
    let builder = &self.frame.builder;

    if builder
      .last_child_break_token()
      .is_some_and(|token| token.is_forced_break)
    {
      let block_size = if self.is_column && page.lines.len() > 1 {
        page.lines[line].column_block_size
      } else {
        page.block_size
      };

      self.pages.lines[line].adjustment -=
        block_size + page.start - builder.cloned_block_start_decoration();
    }
    if self.frame.space.has_block_fragmentation() {
      page.block_size += self.space_after(page.block_size);
    }
  }

  /// Ends a line before the item the page broke at. The other items of a row still go on it.
  fn break_line(&mut self, page: &mut Page, line: usize, is_last_item: bool) -> ControlFlow<()> {
    self.fill_page(page, line);
    page.lines[line].broke_inside = true;
    page.lines[line].has_entered = true;
    if is_last_item && !self.is_column {
      ControlFlow::Break(())
    } else {
      ControlFlow::Continue(())
    }
  }

  /// Blink's `FragmentainerSpaceAvailable`: what the page has left after `block_offset`.
  fn space_after(&self, block_offset: LayoutUnit) -> LayoutUnit {
    (self.frame.builder.fragmentainer_space_left(true) - block_offset).clamp_negative_to_zero()
  }

  /// Blink's `UpdateOffsetAdjustmentForSuppressedRowGap`: the part of `gap` past the break moves
  /// the line's items up, since a gap that coincides with a break disappears.
  /// <https://drafts.csswg.org/css-gaps-1/#gaps>
  fn suppress_gap(&mut self, line: usize, gap: LayoutUnit, content_end: LayoutUnit) {
    let is_forced = self
      .frame
      .builder
      .last_child_break_token()
      .is_some_and(|token| token.is_forced_break);
    let space = if is_forced {
      LayoutUnit::ZERO
    } else {
      self.space_after(content_end)
    };

    // A column's gap may fit whole before an item that does not, and then nothing moves.
    if gap > space {
      self.pages.lines[line].adjustment -= gap - space;
    }
  }

  /// Blink's `AdjustOffsetForNextLine`.
  fn move_next_line(&mut self, line: usize, distance: LayoutUnit) {
    if let Some(next) = self.pages.lines.get_mut(line + 1) {
      next.adjustment += distance;
    }
  }

  /// Blink's `BreakBeforeRowIfNeeded`: whether the page broke before the row `line` at `offset`,
  /// whose first item is `child`.
  fn break_before_row_if_needed(
    &mut self,
    line: usize,
    offset: LayoutUnit,
    child: BoxId,
    page: &mut Page,
  ) -> Result<bool, LayoutStatus> {
    let space = self.frame.space;
    let builder = &mut self.frame.builder;
    let child = Some((child, self.frame.tree.layout_style(child)));
    let break_between = self.pages.row_breaks.get(line).copied().unwrap_or_default();
    let has_container_separation = page.has_finished_line;

    if has_container_separation && is_forced_break_value(space, break_between) {
      break_before_child(space, builder, child, None, BreakAppeal::Perfect, true);
    } else {
      let is_breakable_at_start = is_breakable_at_start_of_resumed_container(space, builder, true);
      let mut appeal = if has_container_separation {
        BreakAppeal::Perfect
      } else if is_breakable_at_start {
        space.min_break_appeal()
      } else {
        BreakAppeal::LastResort
      };

      if appeal != BreakAppeal::LastResort && is_avoid_break_value(space, break_between) {
        appeal = appeal.min(BreakAppeal::ViolatingBreakAvoid);
      }

      // Blink's `MovePastRowBreakPoint`.
      let row_size = self.pages.lines[line].cross_size;
      let fits = builder.fragmentainer_capacity(true).is_none_or(|capacity| {
        let space_left = capacity - (builder.fragmentainer_offset(true) + offset);

        space_left > LayoutUnit::ZERO
          || (space_left == LayoutUnit::ZERO && row_size == LayoutUnit::ZERO)
      });

      if fits {
        if builder.has_block_fragmentation()
          && (has_container_separation || is_breakable_at_start)
          && builder
            .early_break_appeal()
            .is_none_or(|early_appeal| appeal >= early_appeal)
        {
          builder.early_break = Some(Rc::new(EarlyBreak::line(line, appeal)));
        }
        self.pages.break_before_row = BreakBeforeRow::None;
        return Ok(false);
      }
      if !attempt_soft_break(space, builder, child, None, appeal) {
        return Err(LayoutStatus::NeedsEarlierBreak);
      }
    }

    if let Some(previous) = line.checked_sub(1) {
      let previous_end = self.pages.lines[previous].cross_end() - page.start;

      self.suppress_gap(line, self.pages.gap_between_lines, previous_end);
    }
    self.fill_page(page, line);
    self.pages.break_before_row = if page.resumes_row {
      BreakBeforeRow::PastStart
    } else {
      BreakBeforeRow::AtStart
    };
    Ok(true)
  }

  /// Takes what a column's item laid out as `result` off what it has left, and moves the items
  /// after one that grew.
  fn consume_column_item(
    &mut self,
    entry: &Entry,
    result: &LayoutResult,
    style: &LayoutStyle,
    is_at_block_end: bool,
  ) {
    let line = &mut self.pages.lines[entry.line];
    let item = &mut line.items[entry.item];

    if !is_at_block_end && style.breaks.box_decoration_break == BoxDecorationBreak::Clone {
      item.main_size += LayoutUnit::from_float(
        result.border.top + result.border.bottom + result.padding.top + result.padding.bottom,
      );
    }
    // Blink's `PlaceFlexItems` leaves the cloned decorations out here, so the items after a
    // cloned item that broke overlap it by them, as Chrome 159 renders.
    item.remaining_block_size -= result.size.block_size;
    if item.remaining_block_size < LayoutUnit::ZERO
      && is_at_block_end
      && !LayoutFrame::is_child_at_block_end(&entry.token)
    {
      line.adjustment -= item.remaining_block_size;
    }
  }

  /// Records how far the row `line` grows for an item that ends at `block_end`, and moves the row
  /// after it.
  fn grow_row(
    &mut self,
    line: usize,
    block_end: LayoutUnit,
    is_at_block_end: bool,
    page: &mut Page,
  ) {
    let builder = &self.frame.builder;
    let space_left = builder.fragmentainer_space_left(true);
    let row_end =
      self.pages.lines[line].cross_end() - page.start + builder.cloned_block_start_decoration();

    if row_end > space_left || row_end < LayoutUnit::ZERO || page.start == LayoutUnit::MAX {
      return;
    }

    let growth = if is_at_block_end {
      block_end - row_end
    } else {
      (space_left - row_end).add_epsilon()
    };
    let previous = page.lines[line].growth;

    if growth > previous {
      page.lines[line].growth = growth;
      self.move_next_line(line, growth - previous);
    }
  }
}
