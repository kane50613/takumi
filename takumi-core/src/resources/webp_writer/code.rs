//! Bits, and the prefix codes of the symbols among them.

use std::{cmp::Ordering, collections::BinaryHeap};

use super::{
  Pixel,
  tokens::{SYMBOLS, Tokens},
};
use crate::resources::vp8l::LENGTH_ORDER;

/// The longest code of a color, and of the length of one.
pub(super) const MAX_CODE_LENGTH: usize = 15;
pub(super) const MAX_LENGTH_CODE_LENGTH: usize = 7;

/// A Huffman code, all of whose bits are in the order they are written.
pub(super) struct Code {
  pub(super) lengths: [u8; SYMBOLS],
  pub(super) codes: [u16; SYMBOLS],
}

/// A tree of symbols by how often they come, the rarest first in a heap.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Node {
  pub(super) count: u32,
  pub(super) index: usize,
}

impl Ord for Node {
  fn cmp(&self, other: &Self) -> Ordering {
    // Adjacent symbols of equal frequency get adjacent depths, so the header can repeat them.
    other
      .count
      .cmp(&self.count)
      .then(other.index.cmp(&self.index))
  }
}

impl PartialOrd for Node {
  fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
    Some(self.cmp(other))
  }
}

impl Code {
  /// A code for symbols that come as often as `counts` says, none longer than `limit`. A symbol
  /// alone takes no bits.
  pub(super) fn new(counts: &[u32], limit: usize) -> Self {
    let mut code = Self {
      lengths: [0; SYMBOLS],
      codes: [0; SYMBOLS],
    };
    let mut nodes: BinaryHeap<Node> = counts
      .iter()
      .enumerate()
      .filter(|&(_, &count)| count > 0)
      .map(|(index, &count)| Node { count, index })
      .collect();
    let mut branches = Vec::new();

    while nodes.len() > 1 {
      if let (Some(first), Some(mut second)) = (nodes.pop(), nodes.peek_mut()) {
        branches.push([first.index, second.index]);
        *second = Node {
          count: first.count + second.count,
          index: counts.len() + branches.len() - 1,
        };
      }
    }

    // A branch comes after those it holds, so its depth is known before theirs.
    let mut depths = vec![0_u8; branches.len()];

    for (index, branch) in branches.iter().enumerate().rev() {
      let depth = depths[index] + 1;

      for &node in branch {
        match node.checked_sub(counts.len()) {
          Some(branch) => depths[branch] = depth,
          None => code.lengths[node] = depth,
        }
      }
    }

    if code
      .lengths
      .iter()
      .any(|&length| usize::from(length) > limit)
    {
      code.shorten(&branches, counts.len(), limit);
    }

    let mut with_length = [0_u16; MAX_CODE_LENGTH + 1];

    for &length in &code.lengths[..counts.len()] {
      with_length[usize::from(length)] += 1;
    }
    with_length[0] = 0;

    // The next code of each length, which come in the order of their symbols.
    let mut next = [0_u16; MAX_CODE_LENGTH + 1];

    for length in 1..next.len() {
      next[length] = (next[length - 1] + with_length[length - 1]) << 1;
    }
    for (&length, symbol) in code.lengths[..counts.len()].iter().zip(&mut code.codes) {
      if length > 0 {
        let next = &mut next[usize::from(length)];

        *symbol = next.reverse_bits() >> (16 - length);
        *next = next.wrapping_add(1);
      }
    }

    code
  }

  /// Limits the lengths, longest for the rarest symbols.
  #[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
  pub(super) fn shorten(&mut self, branches: &[[usize; 2]], symbols: usize, limit: usize) {
    let mut with_length = [0_u32; MAX_CODE_LENGTH + 1];

    for &length in &self.lengths[..symbols] {
      with_length[usize::from(length).min(limit)] += 1;
    }

    let mut used: u32 = (1..=limit)
      .map(|length| with_length[length] << (limit - length))
      .sum();

    while used > 1 << limit {
      let mut length = limit - 1;

      while with_length[length] == 0 {
        length -= 1;
      }
      with_length[length] -= 1;
      with_length[limit] -= 1;
      with_length[length + 1] += 2;
      used -= 1;
    }

    let mut length = limit;

    // Each pair records the two least frequent nodes removed from the heap.
    for &symbol in branches.as_flattened() {
      if symbol >= symbols {
        continue;
      }

      while with_length[length] == 0 {
        length -= 1;
      }
      with_length[length] -= 1;
      self.lengths[symbol] = length as u8;
    }
  }
}

/// Counts with small steps between them made level, so that the lengths of their codes run on.
pub(super) fn evened(counts: &[u32]) -> Vec<u32> {
  /// Runs this long are cheap as they are.
  const ZEROS: usize = 5;
  const EQUALS: usize = 7;
  /// The greatest step from the average that is made level.
  const STEP: u32 = 4;

  let mut counts = counts.to_vec();
  let mut kept = vec![false; counts.len()];
  let mut start = 0;

  for run in counts.chunk_by(|a, b| a == b) {
    let end = start + run.len();

    kept[start..end].fill(run.len() >= if run[0] == 0 { ZEROS } else { EQUALS });
    start = end;
  }

  let mut start = 0;

  while start < counts.len() {
    if kept[start] {
      start += 1;
      continue;
    }

    let ahead = &counts[start..counts.len().min(start + 4)];
    let mut average = (ahead.iter().sum::<u32>() + 2) / 4;
    let mut end = start;
    let mut sum = 0;

    while end < counts.len() && !kept[end] && counts[end].abs_diff(average) < STEP {
      sum += counts[end];
      end += 1;

      if end - start >= 4 {
        let length = (end - start) as u32;

        average = (sum + length / 2) / length;
      }
    }

    let length = end - start;

    if length >= 4 || (length == 3 && sum == 0) {
      // Round up so an occupied run stays occupied.
      counts[start..end].fill(sum.div_ceil(length as u32));
    }
    start = end.max(start + 1);
  }

  counts
}

/// Bits written after the bytes of `output`, lowest first.
#[derive(Clone)]
pub(super) struct Bits {
  pub(super) output: Vec<u8>,
  pub(super) pending: u64,
  /// How many bits are pending, less than 64 between writes.
  pub(super) count: u32,
}

impl Bits {
  pub(super) fn new(output: Vec<u8>) -> Self {
    Self {
      output,
      pending: 0,
      count: 0,
    }
  }

  /// Writes the low `count` bits of `bits`, whose others are 0, at most 32.
  #[inline]
  pub(super) fn write(&mut self, bits: u32, count: u32) {
    self.pending |= u64::from(bits) << self.count;

    #[cfg(target_arch = "wasm32")]
    {
      self.count += count;
      if self.count >= 32 {
        self
          .output
          .extend_from_slice(&(self.pending as u32).to_le_bytes());
        self.pending >>= 32;
        self.count -= 32;
      }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
      let total = self.count + count;

      if total >= 64 {
        self.output.extend_from_slice(&self.pending.to_le_bytes());
        // More than 31 bits were pending, so this shifts by less than 33.
        self.pending = u64::from(bits) >> (64 - self.count);
        self.count = total - 64;
      } else {
        self.count = total;
      }
    }
  }

  pub(super) fn finish(mut self) -> Vec<u8> {
    let bytes = self.count.div_ceil(8) as usize;

    self
      .output
      .extend_from_slice(&self.pending.to_le_bytes()[..bytes]);
    self.output
  }

  /// Writes a code of one symbol below 256.
  pub(super) fn write_lone_symbol(&mut self, symbol: usize) {
    self.write(1, 2);

    if symbol <= 1 {
      self.write((symbol as u32) << 1, 2);
    } else {
      self.write((symbol as u32) << 1 | 1, 9);
    }
  }

  /// Writes a picture that a transform or the groups need, which has no groups or cache of its own.
  pub(super) fn picture(&mut self, pixels: &[Pixel], width: usize) {
    Tokens::new(pixels, width).write(self, width, false);
  }

  /// Writes one symbol of an already declared code.
  pub(super) fn symbol(&mut self, code: &Code, symbol: usize) {
    self.write(
      u32::from(code.codes[symbol]),
      u32::from(code.lengths[symbol]),
    );
  }

  /// Writes a short code directly or run-length encodes the symbol lengths.
  #[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
  pub(super) fn write_code(&mut self, counts: &[u32], skip_even: bool) -> Code {
    let code = Code::new(counts, MAX_CODE_LENGTH);
    let mut symbols = counts
      .iter()
      .enumerate()
      .filter(|&(_, &length)| length > 0)
      .map(|(index, _)| index);
    let first = symbols.next().unwrap_or(0);
    let second = symbols.next();

    if first < 256 && second.is_none() {
      self.write_lone_symbol(first);
      return code;
    }

    if let Some(other) = second
      && other < 256
      && symbols.next().is_none()
    {
      self.write(3, 2);
      self.write((first > 1) as u32, 1);
      self.write(first as u32, if first > 1 { 8 } else { 1 });
      self.write(other as u32, 8);
      return code;
    }

    if second.is_none() {
      let mut lengths = code.lengths;

      lengths[first] = 1;
      self.write_lengths(&lengths[..counts.len()]);
      return code;
    }

    if skip_even {
      self.write_lengths(&code.lengths[..counts.len()]);
      return code;
    }

    let even = Code::new(&evened(counts), MAX_CODE_LENGTH);
    let [plain, even] = [code, even].map(|code| {
      let mut header = Bits::new(Vec::new());

      header.write_lengths(&code.lengths[..counts.len()]);

      let size = counts
        .iter()
        .zip(&code.lengths)
        .map(|(&count, &length)| count as usize * usize::from(length))
        .sum::<usize>()
        + header.len();

      (size, header, code)
    });
    let (_, header, code) = if even.0 < plain.0 { even } else { plain };

    self.append(&header);
    code
  }

  /// How many bits there are.
  pub(super) fn len(&self) -> usize {
    self.output.len() * 8 + self.count as usize
  }

  pub(super) fn append(&mut self, other: &Self) {
    let (words, rest) = other.output.as_chunks::<4>();

    for &word in words {
      self.write(u32::from_le_bytes(word), 32);
    }
    for &byte in rest {
      self.write(u32::from(byte), 8);
    }
    self.write(other.pending as u32, other.count.min(32));
    self.write((other.pending >> 32) as u32, other.count.saturating_sub(32));
  }

  /// Writes the lengths of a code's symbols, itself coded, with runs as one symbol.
  #[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
  pub(super) fn write_lengths(&mut self, lengths: &[u8]) {
    let mut sequence = Vec::new();

    for run in lengths.chunk_by(|a, b| a == b) {
      let length = usize::from(run[0]);
      let mut left = run.len();

      if length != 0 {
        sequence.push((length, 0, 0));
        left -= 1;
      }
      while left > 0 {
        let (symbol, bits, first, most) = match (length, left) {
          (0, 11..) => (18, 7, 11, 138),
          (0, 3..) => (17, 3, 3, 10),
          (1.., 3..) => (16, 2, 3, 6),
          _ => (length, 0, 1, 1),
        };
        let taken = left.min(most);

        sequence.push((symbol, bits, taken - first));
        left -= taken;
      }
    }

    // A count of the lengths costs about as much as two runs of zeros at the end.
    let is_zero = |&(symbol, ..): &(usize, u32, usize)| matches!(symbol, 0 | 17 | 18);
    let kept = sequence.len() - sequence.iter().rev().take_while(|run| is_zero(run)).count();
    let limit = (kept >= 2 && sequence[kept..].iter().map(|run| run.1 + 2).sum::<u32>() > 11)
      .then(|| sequence.truncate(kept));
    let mut frequencies = [0; 19];

    for &(symbol, ..) in &sequence {
      frequencies[symbol] += 1;
    }

    let length_code = Code::new(&frequencies, MAX_LENGTH_CODE_LENGTH);
    let size = LENGTH_ORDER
      .iter()
      .rposition(|&length| frequencies[length as usize] > 0)
      .unwrap_or_default()
      .max(3)
      + 1;
    self.write(0, 1);
    self.write(size as u32 - 4, 4);

    for &symbol in &LENGTH_ORDER[..size] {
      let index = symbol as usize;
      self.write(
        length_code.lengths[index].max((frequencies[index] > 0) as u8) as u32,
        3,
      );
    }

    self.write(u32::from(limit.is_some()), 1);

    if limit.is_some() {
      let count = kept as u32 - 2;
      let pairs = count.max(1).ilog2() / 2;

      self.write(pairs, 3);
      self.write(count, 2 + 2 * pairs);
    }

    for (symbol, bits, value) in sequence {
      self.symbol(&length_code, symbol);
      self.write(value as u32, bits);
    }
  }
}

#[cfg(test)]
mod tests {
  use super::{Code, MAX_CODE_LENGTH};

  #[test]
  fn equal_frequencies_keep_equal_lengths_together() {
    let code = Code::new(&[1; 149], MAX_CODE_LENGTH);
    assert_eq!(code.lengths[..149].chunk_by(|a, b| a == b).count(), 2);
  }
}
