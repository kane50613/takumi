//! Flex items broken into lines, and the flexible lengths of a line, as Blink's
//! [`flex_line_breaker`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/flex/flex_line_breaker.cc)
//! and [`LineFlexer`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/flex/line_flexer.cc)
//! find them.

use std::ops::Range;

use crate::{layout::flex::item::FlexItem, layout_unit::LayoutUnit};

/// Items that share a line, and the sum of their hypothetical main sizes with the gaps between.
pub(super) struct LineItems {
  pub(super) items: Range<usize>,
  pub(super) hypothetical_main_size: LayoutUnit,
}

/// Breaks `items` into lines `line_size` long, balanced into at least `balance_min_line_count` lines
/// for `flex-wrap: balance`.
pub(super) fn break_into_lines(
  items: &[FlexItem],
  line_size: LayoutUnit,
  gap: LayoutUnit,
  is_multi_line: bool,
  balance_min_line_count: Option<usize>,
) -> Vec<LineItems> {
  let Some(min_line_count) = balance_min_line_count.filter(|_| !items.is_empty()) else {
    return lines(items, gap, |index, start, size| {
      is_multi_line && index > start && size > line_size
    });
  };
  let starts = balanced_line_starts(items, line_size, gap, min_line_count);

  lines(items, gap, |index, _, _| {
    starts.binary_search(&index).is_ok()
  })
}

/// `items` in lines, one ending before the item `starts_line` is true for, given its index, the
/// line's first, and the size it would bring the line to.
fn lines(
  items: &[FlexItem],
  gap: LayoutUnit,
  starts_line: impl Fn(usize, usize, LayoutUnit) -> bool,
) -> Vec<LineItems> {
  let mut lines = Vec::new();
  let mut start = 0;
  let mut size = LayoutUnit::ZERO;

  for (index, item) in items.iter().enumerate() {
    let item_size = item.hypothetical_margin_box_size();

    if starts_line(index, start, size + item_size) {
      lines.push(LineItems {
        items: start..index,
        hypothetical_main_size: size - gap,
      });
      start = index;
      size = LayoutUnit::ZERO;
    }
    size += item_size + gap;
  }
  if start < items.len() {
    lines.push(LineItems {
      items: start..items.len(),
      hypothetical_main_size: size - gap,
    });
  }
  lines
}

/// The items' outer sizes summed from the first, each with the gap after it.
struct Sums {
  sums: Vec<u64>,
  gap: u64,
}

impl Sums {
  /// The size of the items `start..=end` on one line.
  fn length(&self, start: usize, end: usize) -> u64 {
    let before = if start == 0 { 0 } else { self.sums[start - 1] };

    self.sums[end]
      .saturating_sub(before)
      .saturating_sub(self.gap)
  }

  /// Blink's `GreedyLineCount`: how many lines greedy packing makes of `line_size`.
  fn greedy_line_count(&self, line_size: u64) -> usize {
    let mut index = 0;
    let mut previous_sum: u64 = 0;
    let mut line_count = 1;

    loop {
      let bound = previous_sum
        .saturating_add(line_size)
        .saturating_add(self.gap);
      let next = index + self.sums[index..].partition_point(|&sum| sum <= bound);

      if next == self.sums.len() {
        return line_count;
      }

      // A single item past the break stays; otherwise the line backs off one item.
      let is_single_item = usize::from(line_count == 1) + (next - index) <= 1;

      index = if is_single_item { next } else { next - 1 };
      previous_sum = self.sums[index];
      if index + 1 != self.sums.len() {
        line_count += 1;
      }
    }
  }

  /// Blink's `ApplyMinLineCount`: the longest line that packs the items into `min_line_count`
  /// lines, items that fit it exactly grown to move to the next line where no length does.
  fn line_size_for(&mut self, line_size: u64, min_line_count: usize) -> u64 {
    let (mut low, mut high) = (0, line_size.min(self.length(0, self.sums.len() - 1)));

    while low < high {
      let middle = low + (high - low) / 2;

      if self.greedy_line_count(middle) > min_line_count {
        low = middle + 1;
      } else {
        high = middle;
      }
    }
    if self.greedy_line_count(high) >= min_line_count {
      return high;
    }

    let mut exact_fits = Vec::new();
    let mut start = 0;
    let mut has_content = false;

    for index in 0..self.sums.len() {
      let length = self.length(start, index);

      if length == high {
        exact_fits.push(index);
      }
      if length > high {
        start = if has_content { index } else { index + 1 };
      }
      has_content = length <= high;
    }
    for index in exact_fits.into_iter().rev() {
      for sum in &mut self.sums[index..] {
        *sum += 1;
      }
      if self.greedy_line_count(high) >= min_line_count {
        break;
      }
    }
    high
  }
}

/// Blink's `BalanceBreakFlexItemsIntoLines`: the items that start a line after the first where the
/// squares of the space each line leaves free sum to the least, in order.
fn balanced_line_starts(
  items: &[FlexItem],
  line_size: LayoutUnit,
  gap: LayoutUnit,
  min_line_count: usize,
) -> Vec<usize> {
  let raw = |size: LayoutUnit| size.raw_value().max(0) as u64;
  let min_line_count = min_line_count.clamp(1, items.len());
  let mut line_size = raw(line_size);
  let mut sum = 0;
  let mut sums = Sums {
    // The sums only grow, so a negative margin box counts as zero.
    sums: items
      .iter()
      .map(|item| {
        sum += raw(item.hypothetical_margin_box_size().clamp_negative_to_zero() + gap);
        sum
      })
      .collect(),
    gap: raw(gap),
  };

  if sums.greedy_line_count(line_size) < min_line_count {
    line_size = sums.line_size_for(line_size, min_line_count);
  }

  // The least score of the lines up to each item, and where the last of them starts.
  let mut best: Vec<(u64, usize)> = Vec::with_capacity(items.len());
  let mut first_start = 0;

  for end in 0..items.len() {
    while first_start < end && sums.length(first_start, end) > line_size {
      first_start += 1;
    }

    let mut least = (u64::MAX, first_start);

    for start in first_start..=end {
      // An item longer than the line leaves nothing free.
      let free = line_size.saturating_sub(sums.length(start, end));
      let line_score = free.saturating_mul(free);

      // A later start leaves more free, so nothing after this one is better.
      if line_score > least.0 {
        break;
      }

      let before = if start == 0 { 0 } else { best[start - 1].0 };
      let score = line_score.saturating_add(before);

      if score <= least.0 {
        least = (score, start);
      }
    }
    best.push(least);
    if first_start == end && sums.length(first_start, end) > line_size {
      first_start += 1;
    }
  }

  let mut starts = Vec::new();
  let mut start = best[items.len() - 1].1;

  while start > 0 {
    starts.push(start);
    start = best[start - 1].1;
  }
  starts.reverse();
  starts
}

/// Resolves the main sizes of the items of a line with `main_size` between them, `gap` apart.
/// <https://drafts.csswg.org/css-flexbox/#resolve-flexible-lengths>
pub(super) fn resolve_flexible_lengths(
  items: &mut [FlexItem],
  main_size: LayoutUnit,
  hypothetical_main_size: LayoutUnit,
  gap: LayoutUnit,
) {
  let grows = hypothetical_main_size < main_size;
  let factor = |item: &FlexItem| {
    f64::from(if grows {
      item.flex_grow
    } else {
      item.flex_shrink
    })
  };
  let mut initial_free_space = None;

  for item in items.iter_mut() {
    item.is_frozen = factor(item) == 0.0
      || if grows {
        item.base_size > item.hypothetical_size
      } else {
        item.base_size < item.hypothetical_size
      };
  }

  loop {
    let mut total_factor = 0.0;
    let mut total_weight = 0.0;
    let mut free_space = main_size;

    for item in items.iter_mut() {
      if item.is_frozen {
        free_space -= item.flexed_margin_box_size() + gap;
        continue;
      }

      let factor = factor(item);
      let weight = if grows {
        factor
      } else {
        factor * item.base_size.to_double()
      };

      total_factor += factor;
      total_weight += weight;
      item.flexed_size = item.hypothetical_size;
      item.free_space_fraction = weight / total_weight;
      free_space -= item.base_margin_box_size() + gap;
    }
    free_space += gap;

    let initial_free_space = *initial_free_space.get_or_insert(free_space);

    // Flex factors summing below one distribute only that fraction of the free space.
    if total_factor > 0.0 && total_factor < 1.0 {
      let fractional = LayoutUnit::from_double(initial_free_space.to_double() * total_factor);

      if fractional.abs() < free_space.abs() {
        free_space = fractional;
      }
    }
    if free_space == LayoutUnit::ZERO || (free_space > LayoutUnit::ZERO) != grows {
      return;
    }

    // Each item takes its fraction of what the items after it leave, which converges without
    // rounding error.
    let mut total_violation = LayoutUnit::ZERO;

    for item in items.iter_mut().rev().filter(|item| !item.is_frozen) {
      let extra = free_space.to_double() * item.free_space_fraction;
      let extra = if item.free_space_fraction == 1.0 {
        free_space
      } else if extra.is_finite() {
        LayoutUnit::from_double_round(extra)
      } else {
        LayoutUnit::ZERO
      };
      let size = item.base_size + extra;

      free_space -= extra;
      item.flexed_size = item.min_max_sizes.clamp_size_to_min_and_max(size);
      item.violation = item.flexed_size - size;
      total_violation += item.violation;
    }
    if total_violation == LayoutUnit::ZERO {
      return;
    }

    let freezes_max = total_violation < LayoutUnit::ZERO;

    for item in items.iter_mut() {
      item.is_frozen |=
        item.violation != LayoutUnit::ZERO && (item.violation < LayoutUnit::ZERO) == freezes_max;
    }
  }
}
