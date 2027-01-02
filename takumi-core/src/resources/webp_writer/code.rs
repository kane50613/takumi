//! Bits, and the prefix codes of the symbols among them.

use std::cmp::Ordering;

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
  pub(super) index: u16,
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

#[cfg_attr(target_arch = "wasm32", optimize(size))]
fn sift_down(nodes: &mut [Node], mut i: usize) {
  let len = nodes.len();
  loop {
    let left = 2 * i + 1;
    if left >= len {
      break;
    }
    let right = left + 1;
    let best = if right < len && nodes[right] > nodes[left] {
      right
    } else {
      left
    };
    if nodes[i] >= nodes[best] {
      break;
    }
    nodes.swap(i, best);
    i = best;
  }
}

impl Code {
  /// A code for symbols that come as often as `counts` says, none longer than `limit`. A symbol
  /// alone takes no bits.
  #[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
  pub(super) fn new(counts: &[u32], limit: usize) -> Self {
    let mut code = Self {
      lengths: [0; SYMBOLS],
      codes: [0; SYMBOLS],
    };
    let mut nodes = [Node { count: 0, index: 0 }; SYMBOLS];
    let mut n_nodes = 0_usize;
    for (index, &count) in counts.iter().enumerate() {
      if count > 0 {
        nodes[n_nodes] = Node {
          count,
          index: index as u16,
        };
        n_nodes += 1;
      }
    }
    for i in (0..n_nodes / 2).rev() {
      sift_down(&mut nodes[..n_nodes], i);
    }

    let mut branches = [[0_u16; 2]; SYMBOLS];
    let mut n_branches = 0_usize;
    while n_nodes > 1 {
      let first = nodes[0];
      n_nodes -= 1;
      nodes[0] = nodes[n_nodes];
      sift_down(&mut nodes[..n_nodes], 0);
      let second = nodes[0];
      branches[n_branches] = [first.index, second.index];
      nodes[0] = Node {
        count: first.count + second.count,
        index: (counts.len() + n_branches) as u16,
      };
      n_branches += 1;
      sift_down(&mut nodes[..n_nodes], 0);
    }

    // A branch comes after those it holds, so its depth is known before theirs.
    let mut depths = [0_u8; SYMBOLS];
    for index in (0..n_branches).rev() {
      let depth = depths[index] + 1;
      for node in branches[index] {
        let node = usize::from(node);
        match node.checked_sub(counts.len()) {
          Some(branch) => depths[branch] = depth,
          None => code.lengths[node] = depth,
        }
      }
    }

    if code.lengths[..counts.len()]
      .iter()
      .any(|&length| usize::from(length) > limit)
    {
      code.shorten(&branches[..n_branches], counts.len(), limit);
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
        let slot = &mut next[usize::from(length)];
        *symbol = slot.reverse_bits() >> (16 - length);
        *slot = slot.wrapping_add(1);
      }
    }

    code
  }

  /// Limits the lengths, longest for the rarest symbols.
  #[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
  pub(super) fn shorten(&mut self, branches: &[[u16; 2]], symbols: usize, limit: usize) {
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
      let symbol = usize::from(symbol);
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
#[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
pub(super) fn evened(counts: &[u32], out: &mut [u32; SYMBOLS]) {
  /// Runs this long are cheap as they are.
  const ZEROS: usize = 5;
  const EQUALS: usize = 7;
  /// The greatest step from the average that is made level.
  const STEP: u32 = 4;

  let len = counts.len();
  out[..len].copy_from_slice(counts);
  let mut kept = [false; SYMBOLS];
  let mut start = 0;

  while start < len {
    let mut end = start + 1;
    while end < len && out[end] == out[start] {
      end += 1;
    }
    if end - start >= if out[start] == 0 { ZEROS } else { EQUALS } {
      kept[start..end].fill(true);
    }
    start = end;
  }

  let mut start = 0;
  while start < len {
    if kept[start] {
      start += 1;
      continue;
    }

    let mut ahead_sum = 0_u32;
    for &v in &out[start..len.min(start + 4)] {
      ahead_sum += v;
    }
    let mut average = (ahead_sum + 2) / 4;
    let mut end = start;
    let mut sum = 0_u32;

    while end < len && !kept[end] && out[end].abs_diff(average) < STEP {
      sum += out[end];
      end += 1;

      if end - start >= 4 {
        let length = (end - start) as u32;
        average = (sum + length / 2) / length;
      }
    }

    let length = end - start;
    if length >= 4 || (length == 3 && sum == 0) {
      // Round up so an occupied run stays occupied.
      out[start..end].fill(sum.div_ceil(length as u32));
    }
    start = end.max(start + 1);
  }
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
  #[cfg_attr(not(target_arch = "wasm32"), inline)]
  #[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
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
  #[cfg_attr(target_arch = "wasm32", optimize(size))]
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
  #[cfg_attr(target_arch = "wasm32", optimize(size))]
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
    let (mut n_used, mut first, mut second) = (0_usize, 0_usize, 0_usize);
    for (index, &count) in counts.iter().enumerate() {
      if count > 0 {
        if n_used == 0 {
          first = index;
        } else if n_used == 1 {
          second = index;
        }
        n_used += 1;
        if n_used == 3 {
          break;
        }
      }
    }

    if n_used <= 1 && first < 256 {
      self.write_lone_symbol(first);
      return code;
    }
    if n_used == 2 && second < 256 {
      self.write(3, 2);
      self.write((first > 1) as u32, 1);
      self.write(first as u32, if first > 1 { 8 } else { 1 });
      self.write(second as u32, 8);
      return code;
    }
    if n_used <= 1 {
      let mut lengths = code.lengths;
      lengths[first] = 1;
      self.write_lengths(&lengths[..counts.len()]);
      return code;
    }
    if skip_even {
      self.write_lengths(&code.lengths[..counts.len()]);
      return code;
    }

    #[cfg_attr(target_arch = "wasm32", optimize(size))]
    fn measure(counts: &[u32], candidate: &Code) -> (usize, Bits) {
      let mut header = Bits::new(Vec::new());
      header.write_lengths(&candidate.lengths[..counts.len()]);
      let mut size = header.len();
      for (&count, &length) in counts.iter().zip(&candidate.lengths) {
        size += count as usize * usize::from(length);
      }
      (size, header)
    }

    let (plain_size, plain_header) = measure(counts, &code);
    let mut leveled = [0_u32; SYMBOLS];
    evened(counts, &mut leveled);
    let even = Code::new(&leveled[..counts.len()], MAX_CODE_LENGTH);
    let (even_size, even_header) = measure(counts, &even);
    if even_size < plain_size {
      self.append(&even_header);
      even
    } else {
      self.append(&plain_header);
      code
    }
  }

  /// How many bits there are.
  pub(super) fn len(&self) -> usize {
    self.output.len() * 8 + self.count as usize
  }

  #[cfg_attr(target_arch = "wasm32", optimize(size))]
  pub(super) fn append(&mut self, other: &Self) {
    for &byte in &other.output {
      self.write(u32::from(byte), 8);
    }
    self.write(other.pending as u32, other.count.min(32));
    self.write((other.pending >> 32) as u32, other.count.saturating_sub(32));
  }

  /// Writes the lengths of a code's symbols, itself coded, with runs as one symbol.
  #[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
  pub(super) fn write_lengths(&mut self, lengths: &[u8]) {
    let mut sequence: Vec<(u8, u8, u8)> = Vec::new();
    let mut i = 0;

    while i < lengths.len() {
      let length = lengths[i];
      let mut end = i + 1;
      while end < lengths.len() && lengths[end] == length {
        end += 1;
      }
      let mut left = end - i;
      i = end;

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
        sequence.push((symbol, bits, (taken - first) as u8));
        left -= taken;
      }
    }

    // A count of the lengths costs about as much as two runs of zeros at the end.
    let mut kept = sequence.len();
    let mut tail_bits = 0_u32;
    while kept > 0 && matches!(sequence[kept - 1].0, 0 | 17 | 18) {
      kept -= 1;
      tail_bits += u32::from(sequence[kept].1) + 2;
    }
    let limited = kept >= 2 && tail_bits > 11;
    if limited {
      sequence.truncate(kept);
    }

    let mut frequencies = [0_u32; 19];
    for &(symbol, ..) in &sequence {
      frequencies[usize::from(symbol)] += 1;
    }

    let length_code = Code::new(&frequencies, MAX_LENGTH_CODE_LENGTH);
    let mut size = 4;
    for (pos, &symbol) in LENGTH_ORDER.iter().enumerate() {
      if frequencies[usize::from(symbol)] > 0 && pos + 1 > size {
        size = pos + 1;
      }
    }
    self.write(0, 1);
    self.write(size as u32 - 4, 4);

    for &symbol in &LENGTH_ORDER[..size] {
      let index = usize::from(symbol);
      self.write(
        u32::from(length_code.lengths[index].max(u8::from(frequencies[index] > 0))),
        3,
      );
    }

    self.write(u32::from(limited), 1);
    if limited {
      let count = kept as u32 - 2;
      let pairs = count.max(1).ilog2() / 2;
      self.write(pairs, 3);
      self.write(count, 2 + 2 * pairs);
    }

    for (symbol, bits, value) in sequence {
      self.symbol(&length_code, usize::from(symbol));
      self.write(u32::from(value), u32::from(bits));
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
