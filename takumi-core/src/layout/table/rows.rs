//! Table row and section sizing after Blink's
//! [`table_layout_utils.cc`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/table/table_layout_utils.cc),
//! under the notice in LICENSE-CHROMIUM.

use std::{cell::OnceCell, cmp::Ordering, iter, rc::Rc, slice};

use crate::{layout_unit::LayoutUnit, sort_key::sort_by_key};

/// The rows, sections, and cells of one table layout, Blink's `TableTypes::Rows`, `Sections`, and
/// `CellBlockConstraints`.
#[derive(Clone, Default, PartialEq)]
pub(super) struct Rows {
  pub(super) rows: Vec<Row>,
  pub(super) sections: Vec<Section>,
  pub(super) cells: Vec<CellBlockConstraint>,
  /// Whether any row is collapsed, so a fragment need not look through every row to know.
  pub(super) has_collapsed_rows: bool,
  sums: RowSums,
}

impl Rows {
  /// The rows to change, which drops the sums of their sizes.
  pub(super) fn make_mut(rows: &mut Rc<Self>) -> &mut Self {
    let rows = Rc::make_mut(rows);

    rows.sums = RowSums::default();
    rows
  }

  /// Blink's `ComputeCellBlockSize`: the block size the rows a cell spans give it, and whether that
  /// size is indefinite for percentages inside it.
  pub(super) fn cell_block_size(
    &self,
    constraint: &CellBlockConstraint,
    row_index: usize,
    block_border_spacing: LayoutUnit,
    is_table_block_size_specified: bool,
  ) -> (LayoutUnit, bool) {
    let row = &self.rows[row_index];
    let block_size = if row.is_collapsed {
      // A cell spanning from a collapsed row has no block size, however far it spans.
      LayoutUnit::ZERO
    } else if constraint.effective_rowspan <= 1 {
      row.block_size
    } else {
      let sums = self.sums.of(&self.rows);
      let end = row_index
        .saturating_add(constraint.effective_rowspan)
        .min(self.rows.len());
      let size = sums[end].0 - sums[row_index].0;
      let spacings = (sums[end].1 - sums[row_index].1 - 1) as i64;
      let total = size + spacings * i64::from(block_border_spacing.raw_value());

      LayoutUnit::from_raw_value(total.min(i64::from(i32::MAX)) as i32)
    };

    let has_grown = block_size > constraint.min_block_size;
    let is_initial_block_size_definite =
      constraint.is_constrained || (has_grown && is_table_block_size_specified);

    (block_size, !is_initial_block_size_definite)
  }
}

/// One cell's measure-pass size and baseline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct CellMeasure {
  pub(super) block_size: LayoutUnit,
  pub(super) first_baseline: Option<LayoutUnit>,
}

/// What fills a cell at the width assigned by its columns.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Content {
  Line,
  Boxes,
}

/// What one cell asks of its rows, Blink's `TableTypes::CellBlockConstraint`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CellBlockConstraint {
  pub(super) content: Content,
  pub(super) min_block_size: LayoutUnit,
  pub(crate) effective_rowspan: usize,
  /// Whether the cell has a fixed `height`.
  pub(crate) is_constrained: bool,
  pub(crate) has_descendant_that_depends_on_percentage_block_size: bool,
}

/// A cell spanning several rows, Blink's `TableTypes::RowspanCell`.
#[derive(Clone, Copy, Debug)]
pub(super) struct RowspanCell {
  pub(super) start_row: usize,
  pub(super) effective_rowspan: usize,
  pub(super) min_block_size: LayoutUnit,
}

impl RowspanCell {
  /// Blink's `RowspanCell::operator<`: a span another encloses distributes first, and of two
  /// equal spans the taller one.
  pub(super) fn distribution_order(&self, other: &Self) -> Ordering {
    let is_enclosed = |inner: &Self, outer: &Self| {
      inner.start_row >= outer.start_row
        && inner.start_row + inner.effective_rowspan <= outer.start_row + outer.effective_rowspan
    };

    if self.start_row == other.start_row && self.effective_rowspan == other.effective_rowspan {
      other.min_block_size.cmp(&self.min_block_size)
    } else if is_enclosed(self, other) {
      Ordering::Less
    } else if is_enclosed(other, self) {
      Ordering::Greater
    } else {
      self.start_row.cmp(&other.start_row)
    }
  }
}

/// One row, Blink's `TableTypes::Row`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Row {
  pub(crate) block_size: LayoutUnit,
  pub(crate) start_cell_index: usize,
  pub(crate) baseline: Option<LayoutUnit>,
  /// 100% stored as 100.
  pub(crate) percent: Option<f32>,
  pub(crate) is_constrained: bool,
  /// Whether a cell spanning several rows starts here.
  pub(crate) has_rowspan_start: bool,
  pub(crate) is_collapsed: bool,
}

/// One row group, Blink's `TableTypes::Section`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Section {
  pub(crate) start_row: usize,
  pub(crate) row_count: usize,
  pub(crate) block_size: LayoutUnit,
  pub(crate) percent: Option<f32>,
  pub(crate) is_constrained: bool,
  pub(crate) is_tbody: bool,
}

/// The block size and number of the rows before each row, collapsed ones apart, made for the first
/// cell that spans several rows, so that no cell walks over its rows.
#[derive(Clone, Default)]
struct RowSums(OnceCell<Vec<(i64, usize)>>);

impl RowSums {
  fn of(&self, rows: &[Row]) -> &[(i64, usize)] {
    self.0.get_or_init(|| {
      let sums = rows.iter().scan((0_i64, 0), |sum, row| {
        if !row.is_collapsed {
          sum.0 += i64::from(row.block_size.raw_value());
          sum.1 += 1;
        }
        Some(*sum)
      });

      iter::once((0, 0)).chain(sums).collect()
    })
  }
}

impl PartialEq for RowSums {
  /// Always, as they follow from the rows they stand beside.
  fn eq(&self, _: &Self) -> bool {
    true
  }
}

/// Hands `amount` out to the `targets` among `boxes`, each its `share`, and what rounding leaves to
/// the last.
fn share_out<T>(
  boxes: &mut [T],
  targets: &[usize],
  amount: LayoutUnit,
  block_size: impl Fn(&mut T) -> &mut LayoutUnit,
  share: impl Fn(&T) -> LayoutUnit,
) {
  let Some(&last) = targets.last() else {
    return;
  };
  let mut remaining = amount;

  for &index in targets {
    let delta = share(&boxes[index]);

    *block_size(&mut boxes[index]) += delta;
    remaining -= delta;
  }
  *block_size(&mut boxes[last]) += remaining;
}

/// Blink's `DistributeExcessBlockSizeToRows`: grows `rows` to `desired_block_size` with the spacing
/// between them. Percentages resolve against `percentage_basis`, none for a cell that spans them.
/// <https://www.w3.org/TR/css-tables-3/#height-distribution-algorithm>
fn distribute_excess_block_size_to_rows(
  rows: &mut [Row],
  desired_block_size: LayoutUnit,
  block_border_spacing: LayoutUnit,
  percentage_basis: Option<LayoutUnit>,
) {
  let is_rowspan_distribution = percentage_basis.is_none();
  let deficit = |row: &Row| match (row.percent, percentage_basis) {
    (Some(percent), Some(basis)) => (LayoutUnit::from_float(percent * basis.to_float() / 100.0)
      - row.block_size)
      .clamp_negative_to_zero(),
    _ => LayoutUnit::ZERO,
  };
  let is_empty = |row: &Row| row.block_size == LayoutUnit::ZERO && deficit(row) == LayoutUnit::ZERO;
  // Only percent rows that resolve count as constrained.
  let is_constrained =
    |row: &Row| row.is_constrained && (row.percent.is_none() || percentage_basis.is_some());
  let rows_that = |rows: &[Row], holds: &dyn Fn(usize, &Row) -> bool| -> Vec<usize> {
    let matching = rows
      .iter()
      .enumerate()
      .filter(|&(index, row)| holds(index, row));

    matching.map(|(index, _)| index).collect()
  };
  let sum = |rows: &[Row], indices: &[usize], size: &dyn Fn(&Row) -> LayoutUnit| {
    indices
      .iter()
      .fold(LayoutUnit::ZERO, |total, &index| total + size(&rows[index]))
  };
  let size = |row: &Row| row.block_size;
  let grow = |rows: &mut [Row], targets: &[usize], amount, share: &dyn Fn(&Row) -> LayoutUnit| {
    share_out(rows, targets, amount, |row| &mut row.block_size, share);
  };
  let total = rows
    .iter()
    .fold(LayoutUnit::ZERO, |total, row| total + row.block_size);
  let spacing = block_border_spacing * (rows.len() as i32 - 1);
  let mut distributable = desired_block_size - spacing - total;

  if rows.is_empty() || distributable <= LayoutUnit::ZERO {
    return;
  }

  let non_empty = rows_that(rows, &|_, row| !is_empty(row));
  let unconstrained = rows_that(rows, &|_, row| !is_empty(row) && !is_constrained(row));
  let unconstrained_size = sum(rows, &unconstrained, &size);
  let empty = rows_that(rows, &|_, row| is_empty(row));
  let percent = rows_that(rows, &|_, row| deficit(row) != LayoutUnit::ZERO);

  // Step 1: percentage rows grow to no more than their percentage size.
  if !percent.is_empty() {
    let total_deficit = sum(rows, &percent, &deficit);
    let amount = total_deficit.min(distributable);

    grow(rows, &percent, amount, &|row| {
      amount.mul_div(deficit(row), total_deficit)
    });
    distributable -= amount;
    if distributable <= LayoutUnit::ZERO {
      return;
    }
  }

  // Step 2: rows a rowspan starts in.
  let spanned = rows_that(rows, &|index, row| {
    is_rowspan_distribution && index != 0 && row.has_rowspan_start
  });

  if !spanned.is_empty() {
    let share = distributable / spanned.len() as i32;

    return grow(rows, &spanned, distributable, &|_| share);
  }

  // Step 3: unconstrained rows with content, in proportion to their block size.
  if !unconstrained.is_empty() {
    return grow(rows, &unconstrained, distributable, &|row| {
      distributable.mul_div(row.block_size, unconstrained_size)
    });
  }

  // Step 4: empty rows, once every row is empty or constrained. A rowspan over only empty rows hands
  // everything to the last of them. Of constrained and unconstrained empty rows, only the
  // unconstrained ones grow.
  if !empty.is_empty() && (!is_rowspan_distribution || non_empty.is_empty()) {
    let unconstrained = rows_that(rows, &|_, row| is_empty(row) && !is_constrained(row));
    let targets = match empty.last() {
      Some(last) if is_rowspan_distribution => slice::from_ref(last),
      _ if unconstrained.is_empty() => &empty,
      _ => &unconstrained,
    };
    let share = distributable / targets.len() as i32;

    return grow(rows, targets, distributable, &|_| share);
  }

  // Rows of only a percentage had no size before step 1 gave them one.
  let total = if total == LayoutUnit::ZERO {
    sum(rows, &non_empty, &size)
  } else {
    total
  };

  // Step 5: every row with content, constrained or not, in proportion to its block size.
  grow(rows, &non_empty, distributable, &|row| {
    distributable.mul_div(row.block_size, total)
  });
}

/// Blink's `DistributeRowspanCellToRows` for each of `cells` in turn, passing over one whose rows
/// are tall enough already without a walk over them.
pub(super) fn distribute_rowspan_cells_to_rows(
  cells: &[RowspanCell],
  block_border_spacing: LayoutUnit,
  rows: &mut [Row],
) {
  let Some(first) = cells.iter().map(|cell| cell.start_row).min() else {
    return;
  };
  // The block size of the rows from `first` to each row, as far down as a cell has reached. A cell
  // that grows its rows leaves those above it as they were.
  let mut sums: Vec<i64> = vec![0];

  for cell in cells {
    let start = cell.start_row - first;
    let end = start + cell.effective_rowspan;
    let known = sums.len() - 1;

    if known < end {
      let mut sum = sums[known];

      sums.extend(rows[first + known..first + end].iter().map(|row| {
        sum += i64::from(row.block_size.raw_value());
        sum
      }));
      #[cfg(test)]
      ROWSPAN_ROW_VISITS.set(ROWSPAN_ROW_VISITS.get() + end - known);
    }

    let spanned = sums[end] - sums[start]
      + (cell.effective_rowspan as i64 - 1) * i64::from(block_border_spacing.raw_value());

    if spanned >= i64::from(cell.min_block_size.raw_value()) {
      continue;
    }
    distribute_excess_block_size_to_rows(
      &mut rows[cell.start_row..][..cell.effective_rowspan],
      cell.min_block_size,
      block_border_spacing,
      None,
    );
    sums.truncate(start + 1);
  }
}

#[cfg(test)]
thread_local! {
  /// The rows summed for spanning cells.
  pub(super) static ROWSPAN_ROW_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Section {
  /// Blink's `DistributeSectionFixedBlockSizeToRows`: grows the section's rows to its block size.
  pub(super) fn distribute_to_rows(&self, block_border_spacing: LayoutUnit, rows: &mut [Row]) {
    distribute_excess_block_size_to_rows(
      &mut rows[self.start_row..][..self.row_count],
      self.block_size,
      block_border_spacing,
      Some(self.block_size),
    );
  }

  /// Which sections grow first: auto ones, then fixed ones, then percent ones.
  fn growth_rank(&self) -> u8 {
    match self.percent {
      Some(_) => 2,
      None => u8::from(self.is_constrained),
    }
  }
}

/// Blink's `DistributeTableBlockSizeToSections`.
pub(super) fn distribute_table_block_size_to_sections(
  block_border_spacing: LayoutUnit,
  table_block_size: LayoutUnit,
  sections: &mut [Section],
  rows: &mut [Row],
) {
  let undistributable = block_border_spacing * (sections.len() as i32 + 1);
  let available = (table_block_size - undistributable).clamp_negative_to_zero();
  let total = |sections: &[Section], size: &dyn Fn(&Section) -> LayoutUnit| {
    sections
      .iter()
      .fold(LayoutUnit::ZERO, |total, section| total + size(section))
  };
  let deficit = |section: &Section| {
    let percent = section.percent.unwrap_or_default();

    (LayoutUnit::from_float(percent * available.to_float() / 100.0) - section.block_size)
      .clamp_negative_to_zero()
  };
  let minimum_size = total(sections, &|section| section.block_size);
  let mut distributable = available - minimum_size;

  // No free space past the sections' minimums.
  if distributable <= LayoutUnit::ZERO {
    return;
  }

  // Percent sections grow to their percentage, in proportion to how far that is past their minimum.
  let total_deficit = total(sections, &deficit);
  let mut grown = Vec::new();

  if total_deficit > LayoutUnit::ZERO {
    let amount = total_deficit.min(distributable);

    grown = (0..sections.len())
      .filter(|&index| sections[index].percent.is_some())
      .collect();
    share_out(
      sections,
      &grown,
      amount,
      |section| &mut section.block_size,
      |section| amount.mul_div(deficit(section), total_deficit),
    );
    distributable -= amount;
  }

  // Bodies grow before headers and footers.
  let has_tbody = sections.iter().any(|section| section.is_tbody);
  let may_grow = |section: &Section| section.is_tbody || !has_tbody;
  let first_rank = sections
    .iter()
    .filter(|section| may_grow(section))
    .map(Section::growth_rank)
    .min();

  if distributable > LayoutUnit::ZERO {
    let targets: Vec<usize> = (0..sections.len())
      .filter(|&index| {
        may_grow(&sections[index]) && Some(sections[index].growth_rank()) == first_rank
      })
      .collect();
    // Percent sections already past their percentage share evenly, as Blink sizes only those it
    // grew.
    let size = if first_rank == Some(2) && grown.is_empty() {
      LayoutUnit::ZERO
    } else {
      targets.iter().fold(LayoutUnit::ZERO, |total, &index| {
        total + sections[index].block_size
      })
    };

    share_out(
      sections,
      &targets,
      distributable,
      |section| &mut section.block_size,
      |section| {
        if size > LayoutUnit::ZERO {
          distributable.mul_div(section.block_size, size)
        } else {
          distributable / targets.len() as i32
        }
      },
    );
    grown.extend(targets);
  }

  grown.sort_unstable();
  grown.dedup();
  for index in grown {
    sections[index].distribute_to_rows(block_border_spacing, rows);
  }
}

/// Blink's `ColspanCellTabulator`: the column each cell of a row group starts in, past the cells
/// rows above it still span.
#[derive(Default)]
pub(super) struct ColspanCellTabulator {
  current_column: usize,
  /// The rows ended so far.
  row: usize,
  /// Each spanning cell's first column, span, and the row it ends before, by first column but for
  /// those this row added.
  spanning_cells: Vec<(usize, usize, usize)>,
  /// How many of them this row has moved past.
  passed: usize,
  /// The first row any of them ends before.
  first_end: Option<usize>,
  has_new_cells: bool,
}

impl ColspanCellTabulator {
  pub(super) fn current_column(&self) -> usize {
    self.current_column
  }

  pub(super) fn start_row(&mut self) {
    self.current_column = 0;
    self.passed = 0;
  }

  /// Drops the cells that span no more rows.
  pub(super) fn end_row(&mut self) {
    self.row += 1;

    let has_ended = self.first_end.is_some_and(|end| end <= self.row);

    if has_ended {
      self.spanning_cells.retain(|&(.., end)| end > self.row);
    }
    if self.has_new_cells {
      sort_by_key(&mut self.spanning_cells, |(start, ..)| *start);
      self.has_new_cells = false;
    }
    if has_ended {
      self.first_end = self.spanning_cells.iter().map(|&(.., end)| end).min();
    }
  }

  /// Moves past the columns a cell from an earlier row still covers.
  pub(super) fn find_next_free_column(&mut self) {
    while let Some(&(start, span, _)) = self.spanning_cells.get(self.passed)
      && start <= self.current_column
    {
      self.current_column = self.current_column.max(start + span);
      self.passed += 1;
    }
  }

  pub(super) fn process_cell(&mut self, colspan: usize, rowspan: usize) {
    if rowspan > 1 {
      let end = self.row.saturating_add(rowspan);

      self
        .spanning_cells
        .push((self.current_column, colspan, end));
      self.first_end = Some(self.first_end.map_or(end, |first| first.min(end)));
      self.has_new_cells = true;
    }
    self.current_column += colspan;
  }
}

/// Blink's `RowBaselineTabulator`: a row's block size and baseline from its cells' baselines.
#[derive(Default)]
pub(super) struct RowBaselineTabulator {
  max_cell_ascent: Option<LayoutUnit>,
  max_cell_descent: Option<LayoutUnit>,
  fallback_cell_descent: Option<LayoutUnit>,
  max_cell_baseline_depends_on_percentage_block_descendant: bool,
  fallback_cell_depends_on_percentage_block_descendant: bool,
}

impl RowBaselineTabulator {
  /// A cell laid out as `cell`.
  pub(super) fn process_cell(
    &mut self,
    cell: CellMeasure,
    block_end_border_padding: LayoutUnit,
    aligns_baseline: bool,
    has_descendants: bool,
    is_rowspanned: bool,
    depends_on_percentage: bool,
  ) {
    let CellMeasure {
      block_size,
      first_baseline,
    } = cell;

    if aligns_baseline
      && has_descendants
      && let Some(baseline) = first_baseline
    {
      self.max_cell_baseline_depends_on_percentage_block_descendant |= depends_on_percentage;
      self.max_cell_ascent = Some(
        self
          .max_cell_ascent
          .unwrap_or(LayoutUnit::MIN)
          .max(baseline),
      );
      self.max_cell_descent = Some(if is_rowspanned {
        self.max_cell_descent.unwrap_or_default()
      } else {
        self
          .max_cell_descent
          .unwrap_or(LayoutUnit::MIN)
          .max(block_size - baseline)
      });
    }

    // css-tables-3 §row-layout: without a line box, the baseline is the bottom of the cell's
    // content edge.
    if self.max_cell_ascent.is_none() {
      self.fallback_cell_depends_on_percentage_block_descendant |= depends_on_percentage;
      self.fallback_cell_descent = Some(
        self
          .fallback_cell_descent
          .unwrap_or(LayoutUnit::MAX)
          .min(block_end_border_padding),
      );
    }
  }

  pub(super) fn row_block_size(&self, max_cell_block_size: LayoutUnit) -> LayoutUnit {
    match (self.max_cell_ascent, self.max_cell_descent) {
      (Some(ascent), Some(descent)) => max_cell_block_size.max(ascent + descent),
      _ => max_cell_block_size,
    }
  }

  pub(super) fn baseline(&self, row_block_size: LayoutUnit) -> LayoutUnit {
    match (self.max_cell_ascent, self.fallback_cell_descent) {
      (Some(ascent), _) => ascent,
      (None, Some(descent)) => (row_block_size - descent).clamp_negative_to_zero(),
      // An empty row's baseline is its top.
      (None, None) => LayoutUnit::ZERO,
    }
  }

  /// Blink's `BaselineDependsOnPercentageBlockDescendant`: whether the cell the baseline comes
  /// from has a descendant whose percentage block size may move it once the rows grow.
  pub(super) fn baseline_depends_on_percentage_block_descendant(&self) -> bool {
    if self.max_cell_ascent.is_some() {
      self.max_cell_baseline_depends_on_percentage_block_descendant
    } else {
      self.fallback_cell_descent.is_some()
        && self.fallback_cell_depends_on_percentage_block_descendant
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn px(value: i32) -> LayoutUnit {
    LayoutUnit::from_int(value)
  }

  fn row(block_size: i32) -> Row {
    Row {
      block_size: px(block_size),
      start_cell_index: 0,
      baseline: None,
      percent: None,
      is_constrained: false,
      has_rowspan_start: false,
      is_collapsed: false,
    }
  }

  #[test]
  fn a_rowspan_grows_the_rows_it_covers_in_proportion() {
    let mut rows = [row(10), row(30)];

    distribute_rowspan_cells_to_rows(
      &[RowspanCell {
        start_row: 0,
        effective_rowspan: 2,
        min_block_size: px(82),
      }],
      px(2),
      &mut rows,
    );

    // 40 to share, past 40 of rows and 2 of spacing.
    assert_eq!([rows[0].block_size, rows[1].block_size], [px(20), px(60)]);
  }

  /// Two empty rows of 10% and 30% in 80px take 8px and 24px, then the 48px left in proportion.
  #[test]
  fn empty_percentage_rows_share_what_their_percentages_leave() {
    let mut rows = [10.0, 30.0].map(|percent| Row {
      percent: Some(percent),
      is_constrained: true,
      ..row(0)
    });

    distribute_excess_block_size_to_rows(&mut rows, px(80), px(0), Some(px(80)));

    assert_eq!(rows.map(|row| row.block_size), [px(20), px(60)]);
  }

  #[test]
  fn a_table_height_grows_body_rows_before_headers() {
    let mut rows = [row(10), row(10)];
    let mut sections = [
      Section {
        start_row: 0,
        row_count: 1,
        block_size: px(10),
        percent: None,
        is_constrained: false,
        is_tbody: false,
      },
      Section {
        start_row: 1,
        row_count: 1,
        block_size: px(10),
        percent: None,
        is_constrained: false,
        is_tbody: true,
      },
    ];

    distribute_table_block_size_to_sections(px(0), px(100), &mut sections, &mut rows);

    assert_eq!([rows[0].block_size, rows[1].block_size], [px(10), px(90)]);
  }

  #[test]
  fn a_spanning_cell_pushes_the_next_rows_cells_past_its_columns() {
    let mut tabulator = ColspanCellTabulator::default();

    tabulator.start_row();
    tabulator.find_next_free_column();
    tabulator.process_cell(2, 2);
    tabulator.end_row();
    tabulator.start_row();
    tabulator.find_next_free_column();

    assert_eq!(tabulator.current_column(), 2);
  }
  #[test]
  fn rows_drop_their_sums_when_a_size_changes() {
    let mut rows = Rc::new(Rows {
      rows: vec![row(10), row(30), row(5)],
      ..Rows::default()
    });
    let size = |rows: &Rows, effective_rowspan| {
      let cell = CellBlockConstraint {
        content: Content::Boxes,
        min_block_size: LayoutUnit::ZERO,
        effective_rowspan,
        is_constrained: false,
        has_descendant_that_depends_on_percentage_block_size: false,
      };

      rows.cell_block_size(&cell, 0, px(2), false).0
    };

    assert_eq!(size(&rows, 1), px(10));
    assert!(rows.sums.0.get().is_none());

    let earlier = Rc::clone(&rows);

    assert_eq!(size(&rows, 2), px(42));
    Rows::make_mut(&mut rows).rows[1].block_size = px(50);
    assert_eq!(size(&rows, 3), px(69));
    assert_eq!(size(&earlier, 3), px(49));
  }
}
