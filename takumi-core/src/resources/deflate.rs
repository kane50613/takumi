//! DEFLATE ([RFC 1951](https://www.rfc-editor.org/rfc/rfc1951)) and the checksums of zlib and PNG.

use std::{
  mem::{replace, take},
  ops::Range,
  sync::OnceLock,
};

use crate::cpu::dispatch;

#[cfg(feature = "png")]
mod png;
mod zlib;
#[cfg(feature = "png")]
pub(crate) use png::PngDeflate;
pub(crate) use zlib::Segment;
#[doc(hidden)]
pub use zlib::compress_segmented;
#[cfg(feature = "png")]
pub(crate) use zlib::{SegmentCache, compress_segments};

/// How far back a match reaches.
pub const WINDOW: usize = 1 << 15;

pub(super) const MIN_MATCH: usize = 4;
pub(super) const MAX_MATCH: usize = 258;
const HASH_BITS: u32 = 16;
/// Literals and matches a block holds at most, zlib's `lit_bufsize` at its default memory level.
const BLOCK_SYMBOLS: usize = 1 << 14;
pub(super) const END_OF_BLOCK: usize = 256;
pub(super) const LENGTH_CODES: usize = 286;
pub(super) const DISTANCE_CODES: usize = 30;
/// The order a block header lists the lengths of its code length codes in.
const CODE_LENGTH_ORDER: [usize; 19] = [
  16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

/// The first bytes of a zlib stream: DEFLATE with this window.
pub const ZLIB_HEADER: [u8; 2] = [0x78, 0x9C];

/// How hard to look for a match, as zlib's `deflateTune` names it.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct Search {
  /// A match of this length makes the search for a better one after it four times shorter.
  pub good: usize,
  /// A match of this length is taken without looking for a better one after it, unless a run starts
  /// there. Four, the shortest match, never looks.
  pub lazy: usize,
  /// A match of this length ends the search.
  pub nice: usize,
  /// Candidates to compare.
  pub chain: usize,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Match {
  pub(super) length: usize,
  pub(super) distance: usize,
}

/// A raw DEFLATE stream, compressed as its input arrives.
pub struct Deflate {
  pub(crate) search: Search,
  /// The window and the input after it.
  input: Vec<u8>,
  /// The position of `input[0]`. Positions grow across streams, so a new one clears no table.
  base: u32,
  /// Where the stream, or the history it starts with, begins.
  start: u32,
  /// The next byte of `input` to look at.
  at: usize,
  /// The first byte of the block, unless it has left `input`.
  block_start: Option<usize>,
  /// The last position with each hash.
  head: Box<[u32; 1 << HASH_BITS]>,
  /// The position before each one in the window with the same hash.
  previous: Box<[u32; WINDOW]>,
  /// The match that starts at the byte before `at`, while the one after it is looked for.
  held: Option<Match>,
  /// Literals, and matches as a distance over a length.
  symbols: Vec<u32>,
  length_counts: [u32; LENGTH_CODES],
  distance_counts: [u32; DISTANCE_CODES],
  out: BitWriter,
}

impl Deflate {
  /// A compressor for one stream after another.
  pub fn new(search: Search) -> Self {
    Self {
      search,
      input: Vec::new(),
      base: 1,
      start: 1,
      at: 0,
      block_start: Some(0),
      head: zeros(),
      previous: zeros(),
      held: None,
      symbols: Vec::with_capacity(BLOCK_SYMBOLS),
      length_counts: [0; LENGTH_CODES],
      distance_counts: [0; DISTANCE_CODES],
      out: BitWriter::default(),
    }
  }

  /// Lets a stream that has not begun match into `history`.
  pub fn prime(&mut self, history: &[u8]) {
    self
      .input
      .extend_from_slice(&history[history.len().saturating_sub(WINDOW)..]);
    self.at = self.input.len();
    self.insert_all(0..self.at, 1);
    self.block_start = Some(self.at);
  }

  /// Compresses `input` as far as nothing after it can change the outcome.
  pub fn push(&mut self, input: &[u8]) {
    for part in input.chunks(2 * WINDOW) {
      self.slide();
      self.input.extend_from_slice(part);
      self.compress(self.input.len().saturating_sub(MAX_MATCH + MIN_MATCH));
    }
  }

  /// Ends the stream, or with more to follow from another one, ends on a whole byte. Returns what the
  /// stream compressed to and makes this ready for the next one.
  pub fn finish(&mut self, last: bool) -> Vec<u8> {
    self.compress(self.input.len());
    if last || !self.symbols.is_empty() {
      self.write_block(self.at, last);
    }

    // Far enough from the positions of this stream that none of them is in the window.
    self.start = self.position(self.input.len());
    self.advance(self.input.len());
    self.input.clear();
    self.at = 0;
    self.block_start = Some(0);
    self.out.finish_stream(last)
  }

  fn position(&self, at: usize) -> u32 {
    self.base + at as u32
  }

  /// Moves the position of `input[0]` on by `by`, and all positions back before they overflow.
  fn advance(&mut self, by: usize) {
    self.base += by as u32;
    if self.base > u32::MAX / 2 {
      // Whole windows, so that each position keeps its place in `previous`.
      let back = (self.base - 1) / WINDOW as u32 * WINDOW as u32;

      for position in self.head.iter_mut().chain(self.previous.iter_mut()) {
        *position = position.saturating_sub(back);
      }
      self.base -= back;
      self.start = self.start.saturating_sub(back).max(1);
    }
  }

  /// Drops what is behind the window, once it is worth the move.
  fn slide(&mut self) {
    let gone = self.at.saturating_sub(WINDOW + 1);

    if gone > 2 * WINDOW {
      self.input.drain(..gone);
      self.advance(gone);
      self.at -= gone;
      self.block_start = self.block_start.and_then(|start| start.checked_sub(gone));
    }
  }

  /// Makes `at` the last position of its hash and returns the one before.
  #[inline(always)]
  fn insert(&mut self, at: usize) -> u32 {
    let position = self.position(at);
    let Some(bytes) = self.input.get(at..).and_then(|rest| rest.first_chunk()) else {
      return 0;
    };
    let candidate = replace(&mut self.head[hash(*bytes)], position);

    self.previous[position as usize % WINDOW] = candidate;
    candidate
  }

  /// Inserts every `step`th position of `range`.
  #[inline(always)]
  fn insert_all(&mut self, range: Range<usize>, step: usize) {
    let end = self.input.len().min(range.end + MIN_MATCH - 1);
    let first = self.position(range.start);
    let input = self.input.get(range.start..end).unwrap_or_default();

    for (position, bytes) in (first..).zip(input.array_windows()).step_by(step) {
      self.previous[position as usize % WINDOW] = replace(&mut self.head[hash(*bytes)], position);
    }
  }

  /// Turns the input up to `end` into symbols. A match is held for a byte, since a longer one may start
  /// there.
  #[inline(never)]
  #[optimize(speed)]
  fn compress(&mut self, end: usize) {
    let mut at = self.at;

    while at < end {
      let candidate = self.insert(at);
      let Some(held) = self.held else {
        let found = self.longest(at, candidate, 0);

        if found.length == 0 {
          self.literal(at);
        } else {
          self.held = Some(found);
        }
        at += 1;
        continue;
      };

      let starts_run = candidate == self.position(at) - 1;
      let lazy = if starts_run && self.search.lazy > MIN_MATCH {
        MAX_MATCH
      } else {
        self.search.lazy
      };

      if held.length < lazy {
        let found = self.longest(at, candidate, held.length);

        if found.length > held.length {
          self.literal(at - 1);
          self.held = Some(found);
          at += 1;
          continue;
        }
      }

      let next = at - 1 + held.length;

      self.matched(held, next);
      self.held = None;
      // Of a match so long that it ended the search, the last bytes and every other position will do.
      // The inside of a run, which overlaps itself, looks the same everywhere.
      let ends_search = held.length >= self.search.nice;
      let tail = if ends_search {
        next - 2 * MIN_MATCH
      } else {
        at + 1
      };
      if ends_search && held.distance >= held.length {
        self.insert_all(at + 1..tail, 2);
      }
      self.insert_all(tail..next, 1);
      at = next;
    }
    self.at = at;
  }

  /// The longest match for the input at `at`, among the positions chained from `candidate`, that is
  /// longer than `best`.
  #[inline(always)]
  fn longest(&self, at: usize, mut candidate: u32, best: usize) -> Match {
    let position = self.position(at);
    let oldest = self.start.max(position.saturating_sub(WINDOW as u32));
    let input = &self.input[at..self.input.len().min(at + MAX_MATCH)];
    let nice = self.search.nice.min(input.len());
    let mut tries = if best >= self.search.good {
      self.search.chain / 4
    } else {
      self.search.chain
    };
    let mut found = Match {
      length: best.max(MIN_MATCH - 1),
      distance: 0,
    };
    // The last bytes that a longer match than `length` has to have, eight once it has as many. Fewer
    // other strings share eight.
    let tail = |bytes: &[u8], length: usize| match (length + 1).checked_sub(8) {
      Some(start) => bytes[start..]
        .first_chunk()
        .map(|&end| u64::from_le_bytes(end)),
      None => bytes[length + 1 - MIN_MATCH..]
        .first_chunk::<MIN_MATCH>()
        .map(|&end| u32::from_le_bytes(end).into()),
    };
    let mut wanted = if found.length < input.len() {
      tail(input, found.length)
    } else {
      None
    };

    while candidate >= oldest && candidate < position && tries > 0 && wanted.is_some() {
      let distance = (position - candidate) as usize;
      let earlier = &self.input[at - distance..][..input.len()];

      if tail(earlier, found.length) == wanted {
        let length = common_length(earlier, input);

        if length > found.length {
          found = Match { length, distance };
          if length >= nice {
            break;
          }
          wanted = tail(input, length);
        }
      }
      candidate = self.previous[candidate as usize % WINDOW];
      tries -= 1;
    }

    if found.distance == 0 {
      Match::default()
    } else {
      found
    }
  }

  #[inline(always)]
  fn literal(&mut self, at: usize) {
    let byte = self.input[at];

    self.length_counts[usize::from(byte)] += 1;
    self.symbol(u32::from(byte), at + 1);
  }

  /// Takes a match, the end of which is `end`.
  #[inline(always)]
  fn matched(&mut self, Match { length, distance }: Match, end: usize) {
    self.length_counts[length_code(length).0] += 1;
    self.distance_counts[distance_code(distance).0] += 1;
    self.symbol((distance as u32) << 16 | length as u32, end);
  }

  /// Adds a symbol that takes the input up to `end`.
  #[inline(always)]
  fn symbol(&mut self, symbol: u32, end: usize) {
    self.symbols.push(symbol);
    if self.symbols.len() == BLOCK_SYMBOLS {
      self.write_block(end, false);
    }
  }

  /// Writes the symbols as the smallest kind of block. They stand for the input up to `end`.
  #[inline(never)]
  fn write_block(&mut self, end: usize, last: bool) {
    self.length_counts[END_OF_BLOCK] = 1;
    let stored = self.block_start.map(|start| &self.input[start..end]);
    self.out.write_block(
      &self.symbols,
      &self.length_counts,
      &self.distance_counts,
      stored,
      last,
    );
    self.symbols.clear();
    self.length_counts.fill(0);
    self.distance_counts.fill(0);
    self.block_start = Some(end);
  }
}

/// A table of zeros, made on the heap since it is large for a stack.
fn zeros<const N: usize>() -> Box<[u32; N]> {
  vec![0; N]
    .into_boxed_slice()
    .try_into()
    .unwrap_or_else(|_| Box::new([0; N]))
}

#[inline(always)]
fn hash(bytes: [u8; MIN_MATCH]) -> usize {
  (u32::from_le_bytes(bytes).wrapping_mul(0x9E37_79B1) >> (32 - HASH_BITS)) as usize
}

/// The bytes that `a` and `b`, of the same length, start with alike.
#[inline(always)]
pub(super) fn common_length(a: &[u8], b: &[u8]) -> usize {
  let ((a_words, a_rest), (b_words, b_rest)) = (a.as_chunks::<8>(), b.as_chunks::<8>());

  for (i, (a, b)) in a_words.iter().zip(b_words).enumerate() {
    let different = u64::from_le_bytes(*a) ^ u64::from_le_bytes(*b);

    if different != 0 {
      return 8 * i + different.trailing_zeros() as usize / 8;
    }
  }
  8 * a_words.len()
    + a_rest
      .iter()
      .zip(b_rest)
      .take_while(|(a, b)| a == b)
      .count()
}

/// The code of a match length, with its extra bits and how many they are.
#[inline(always)]
pub(super) fn length_code(length: usize) -> (usize, u32, u32) {
  let length = length as u32 - 3;

  match length {
    0..8 => (257 + length as usize, 0, 0),
    255 => (285, 0, 0),
    _ => {
      let extra = length.ilog2() - 2;

      (
        257 + (extra as usize * 4) + (length >> extra) as usize,
        length & ((1 << extra) - 1),
        extra,
      )
    }
  }
}

/// The code of a match distance, with its extra bits and how many they are.
#[inline(always)]
pub(super) fn distance_code(distance: usize) -> (usize, u32, u32) {
  let distance = distance as u32 - 1;

  match distance {
    0..4 => (distance as usize, 0, 0),
    _ => {
      let extra = distance.ilog2() - 1;

      (
        (extra as usize * 2) + (distance >> extra) as usize,
        distance & ((1 << extra) - 1),
        extra,
      )
    }
  }
}

/// The extra bits of the length code `257 + index`.
pub(super) fn length_extra(index: usize) -> u32 {
  if index == 28 {
    0
  } else {
    (index as u32 / 4).saturating_sub(1)
  }
}

pub(super) fn distance_extra(code: usize) -> u32 {
  (code as u32 / 2).saturating_sub(1)
}

const MAX_CODE_SYMBOLS: usize = 288;
const MAX_HEADER_SYMBOLS: usize = LENGTH_CODES + DISTANCE_CODES;

/// A prefix code: the bits of each symbol, first bit lowest, and how many they are.
pub(super) struct Code {
  pub(super) bits: [u16; MAX_CODE_SYMBOLS],
  pub(super) lengths: [u8; MAX_CODE_SYMBOLS],
  len: usize,
}

impl Code {
  /// The shortest code for symbols that occur `counts` times, none longer than `limit` bits. It has
  /// two symbols at least, since some decoders reject one.
  pub(super) fn new(counts: &[u32], limit: usize) -> Self {
    let mut nodes = [0_u64; MAX_CODE_SYMBOLS];
    let mut node_len = 0;
    for (symbol, &count) in counts.iter().enumerate() {
      if count > 0 {
        nodes[node_len] = (u64::from(count) << 16) | symbol as u64;
        node_len += 1;
      }
    }
    for symbol in 0..2_u64 {
      if node_len < 2
        && nodes[..node_len]
          .iter()
          .all(|&other| (other & 0xFFFF) != symbol)
      {
        nodes[node_len] = (1 << 16) | symbol;
        node_len += 1;
      }
    }
    let nodes = &mut nodes[..node_len];
    nodes.sort_unstable();

    // Huffman's algorithm over two queues: the symbols by count, and the pairs in the order made.
    let mut pairs = [0_u32; MAX_CODE_SYMBOLS];
    let mut pair_len = 0;
    let mut parents = [0_u16; 2 * MAX_CODE_SYMBOLS];
    let (mut symbol, mut pair) = (0, 0);

    while pair_len + 1 < node_len {
      let mut sum = 0;

      for _ in 0..2 {
        let takes_symbol =
          symbol < node_len && (pair == pair_len || (nodes[symbol] >> 16) as u32 <= pairs[pair]);
        let child = if takes_symbol { &mut symbol } else { &mut pair };
        let (count, node) = if takes_symbol {
          ((nodes[*child] >> 16) as u32, *child)
        } else {
          (pairs[*child], node_len + *child)
        };

        sum += count;
        parents[node] = (node_len + pair_len) as u16;
        *child += 1;
      }
      pairs[pair_len] = sum;
      pair_len += 1;
    }

    let root = node_len + pair_len - 1;
    let mut depths = [0_u8; 2 * MAX_CODE_SYMBOLS];
    let mut of_length = [0_u32; 16];
    for node in (0..root).rev() {
      depths[node] = depths[usize::from(parents[node])] + 1;
      if node < node_len {
        of_length[usize::from(depths[node]).min(limit)] += 1;
      }
    }

    // Symbols cut to `limit` take more than the code has. Longer codes for others make up for it.
    let mut used: u32 = (1..=limit)
      .map(|length| of_length[length] << (limit - length))
      .sum();
    while used > 1 << limit {
      let length = (1..limit)
        .rev()
        .find(|&length| of_length[length] > 0)
        .unwrap_or(1);

      of_length[limit] -= 1;
      of_length[length] -= 1;
      of_length[length + 1] += 2;
      used -= 1;
    }

    let mut lengths = [0_u8; MAX_CODE_SYMBOLS];
    let mut rarest = nodes.iter();
    for (length, &count) in of_length[..=limit].iter().enumerate().rev() {
      for &node in rarest.by_ref().take(count as usize) {
        lengths[(node & 0xFFFF) as usize] = length as u8;
      }
    }
    Self::with_lengths(lengths, counts.len())
  }

  fn with_lengths(lengths: [u8; MAX_CODE_SYMBOLS], len: usize) -> Self {
    let mut next = [0_u16; 17];
    for &length in &lengths[..len] {
      next[usize::from(length) + 1] += u16::from(length > 0);
    }
    for length in 1..16 {
      next[length] = (next[length] + next[length - 1]) << 1;
    }
    // `next[n]` was counted one place up, so it now starts the codes of `n` bits.
    let mut bits = [0_u16; MAX_CODE_SYMBOLS];
    for (slot, &length) in bits[..len].iter_mut().zip(&lengths[..len]) {
      let code = next[usize::from(length)];

      next[usize::from(length)] += 1;
      if length != 0 {
        *slot = code.reverse_bits() >> (16 - length);
      }
    }

    Self { bits, lengths, len }
  }

  pub(super) fn fixed_lengths() -> Self {
    let mut lengths = [0_u8; MAX_CODE_SYMBOLS];
    for (symbol, slot) in lengths.iter_mut().enumerate() {
      *slot = match symbol {
        0..144 | 280.. => 8,
        144..256 => 9,
        _ => 7,
      };
    }
    Self::with_lengths(lengths, MAX_CODE_SYMBOLS)
  }

  pub(super) fn fixed_distances() -> Self {
    let mut lengths = [0_u8; MAX_CODE_SYMBOLS];
    lengths[..32].fill(5);
    Self::with_lengths(lengths, 32)
  }

  /// The bits that symbols which occur `counts` times take.
  pub(super) fn size(&self, counts: &[u32]) -> u32 {
    counts
      .iter()
      .zip(&self.lengths[..self.len])
      .map(|(count, length)| count * u32::from(*length))
      .sum()
  }

  fn used(&self, at_least: usize) -> &[u8] {
    let used = self.lengths[..self.len]
      .iter()
      .rposition(|length| *length > 0)
      .map_or(0, |last| last + 1);

    &self.lengths[..used.max(at_least)]
  }
}

/// The codes of a block as the block carries them.
pub(super) struct Header {
  /// The number of length codes, distance codes and code length codes.
  counts: [usize; 3],
  /// A code length or a run of them, and the run's extra bits.
  symbols: [(u8, u8); MAX_HEADER_SYMBOLS],
  symbol_len: usize,
  code: Code,
  symbol_counts: [u32; 19],
}

impl Header {
  pub(super) fn new(lengths: &Code, distances: &Code) -> Self {
    let (lengths, distances) = (lengths.used(257), distances.used(1));
    let mut all = [0_u8; MAX_HEADER_SYMBOLS];
    let all_len = lengths.len() + distances.len();
    all[..lengths.len()].copy_from_slice(lengths);
    all[lengths.len()..all_len].copy_from_slice(distances);
    let mut symbols = [(0_u8, 0_u8); MAX_HEADER_SYMBOLS];
    let mut symbol_len = 0;

    for run in all[..all_len].chunk_by(|a, b| a == b) {
      let (value, mut left) = (run[0], run.len());

      if value != 0 {
        symbols[symbol_len] = (value, 0);
        symbol_len += 1;
        left -= 1;
      }
      while left > 0 {
        let (symbol, shortest, longest) = match (value, left) {
          (0, 11..) => (18, 11, 138),
          (0, 3..) => (17, 3, 10),
          (1.., 3..) => (16, 3, 6),
          _ => (value, 0, 1),
        };
        let taken = left.min(longest);

        symbols[symbol_len] = (symbol, (taken - shortest.min(taken)) as u8);
        symbol_len += 1;
        left -= taken;
      }
    }

    let mut symbol_counts = [0; 19];
    for &(symbol, _) in &symbols[..symbol_len] {
      symbol_counts[usize::from(symbol)] += 1;
    }
    let code = Code::new(&symbol_counts, 7);
    let codes = CODE_LENGTH_ORDER
      .iter()
      .rposition(|&symbol| code.lengths[symbol] > 0)
      .map_or(4, |last| (last + 1).max(4));

    Self {
      counts: [lengths.len(), distances.len(), codes],
      symbols,
      symbol_len,
      code,
      symbol_counts,
    }
  }

  fn extra(symbol: usize) -> u32 {
    match symbol {
      16 => 2,
      17 => 3,
      18 => 7,
      _ => 0,
    }
  }

  pub(super) fn size(&self) -> u32 {
    let extra: u32 = (16..19)
      .map(|symbol| self.symbol_counts[symbol] * Self::extra(symbol))
      .sum();

    14 + 3 * self.counts[2] as u32 + self.code.size(&self.symbol_counts) + extra
  }

  pub(super) fn write(&self, out: &mut BitWriter) {
    let [lengths, distances, codes] = self.counts;

    out.put(
      (lengths - 257) as u32 | ((distances - 1) as u32) << 5 | ((codes - 4) as u32) << 10,
      14,
    );
    for &symbol in &CODE_LENGTH_ORDER[..codes] {
      out.put(u32::from(self.code.lengths[symbol]), 3);
    }
    for &(symbol, extra) in &self.symbols[..self.symbol_len] {
      let symbol = usize::from(symbol);
      out.put(
        u32::from(self.code.bits[symbol]),
        u32::from(self.code.lengths[symbol]),
      );
      out.put(
        u32::from(extra) & ((1 << Self::extra(symbol)) - 1),
        Self::extra(symbol),
      );
    }
  }
}

#[derive(Default)]
pub(super) struct BitWriter {
  pub(super) bytes: Vec<u8>,
  pub(super) bits: u64,
  pub(super) count: u32,
}

impl BitWriter {
  /// Writes the lowest `count` of `bits`, 32 at most.
  #[inline(always)]
  pub(super) fn put(&mut self, bits: u32, count: u32) {
    self.bits |= u64::from(bits) << self.count;
    self.count += count;
    if self.count >= 32 {
      self
        .bytes
        .extend_from_slice(&(self.bits as u32).to_le_bytes());
      self.bits >>= 32;
      self.count -= 32;
    }
  }

  pub(super) fn align(&mut self) {
    self
      .bytes
      .extend_from_slice(&self.bits.to_le_bytes()[..self.count.div_ceil(8) as usize]);
    self.bits = 0;
    self.count = 0;
  }

  pub(super) fn stored(&mut self, bytes: &[u8], last: bool) {
    let blocks = bytes.len().div_ceil(0xFFFF).max(1);

    for block in 0..blocks {
      let part = &bytes[block * 0xFFFF..bytes.len().min((block + 1) * 0xFFFF)];

      self.put(u32::from(last && block + 1 == blocks), 3);
      self.align();
      self
        .bytes
        .extend_from_slice(&(part.len() as u16).to_le_bytes());
      self
        .bytes
        .extend_from_slice(&(!(part.len() as u16)).to_le_bytes());
      self.bytes.extend_from_slice(part);
    }
  }

  pub(super) fn finish_stream(&mut self, last: bool) -> Vec<u8> {
    if !last {
      self.stored(&[], false);
    }
    self.align();
    take(&mut self.bytes)
  }

  /// Writes `symbols` as the smallest of a stored, fixed-Huffman, or dynamic-Huffman block.
  #[inline(never)]
  pub(super) fn write_block(
    &mut self,
    symbols: &[u32],
    length_counts: &[u32; LENGTH_CODES],
    distance_counts: &[u32; DISTANCE_CODES],
    stored_bytes: Option<&[u8]>,
    last: bool,
  ) {
    let lengths = Code::new(length_counts, 15);
    let distances = Code::new(distance_counts, 15);
    let header = Header::new(&lengths, &distances);
    let extra: u32 = length_counts[257..]
      .iter()
      .enumerate()
      .map(|(i, &c)| c * length_extra(i))
      .sum::<u32>()
      + distance_counts
        .iter()
        .enumerate()
        .map(|(i, &c)| c * distance_extra(i))
        .sum::<u32>();
    let dynamic_size =
      header.size() + extra + lengths.size(length_counts) + distances.size(distance_counts);
    let fixed_length_bits: u32 = length_counts
      .iter()
      .enumerate()
      .map(|(i, &c)| {
        c * match i {
          0..144 | 280.. => 8,
          144..256 => 9,
          _ => 7,
        }
      })
      .sum();
    let fixed_size = extra + fixed_length_bits + distance_counts.iter().sum::<u32>() * 5;
    if let Some(bytes) = stored_bytes
      && (bytes.len() as u32 + 5 * (bytes.len() as u32 / 0xFFFF + 1)) * 8
        <= dynamic_size.min(fixed_size)
    {
      self.stored(bytes, last);
      return;
    }

    if fixed_size <= dynamic_size {
      self.put(u32::from(last) | 1 << 1, 3);
      self.symbols(symbols, &Code::fixed_lengths(), &Code::fixed_distances());
    } else {
      self.put(u32::from(last) | 2 << 1, 3);
      header.write(self);
      self.symbols(symbols, &lengths, &distances);
    }
  }

  #[inline(never)]
  #[cfg_attr(not(target_arch = "wasm32"), optimize(speed))]
  fn symbols(&mut self, symbols: &[u32], lengths: &Code, distances: &Code) {
    let mut w = FastBitBuf::new(self, symbols.len() + 64);
    #[cfg(not(target_arch = "wasm32"))]
    {
      let mut lit_pack = [0_u32; 256];
      for (slot, (&bits, &len)) in lit_pack
        .iter_mut()
        .zip(lengths.bits.iter().zip(&lengths.lengths))
      {
        *slot = u32::from(bits) | (u32::from(len) << 24);
      }
      let mut len_pack = [0_u32; MAX_MATCH + 1];
      for (length, slot) in len_pack.iter_mut().enumerate().skip(3) {
        let (code, extra, extra_bits) = length_code(length);
        let code_bits = u32::from(lengths.bits[code]);
        let code_len = u32::from(lengths.lengths[code]);
        *slot = (code_bits | (extra << code_len)) | ((code_len + extra_bits) << 24);
      }
      for &symbol in symbols {
        let distance = (symbol >> 16) as usize;
        if distance == 0 {
          w.put_packed(lit_pack[symbol as usize & 0xFF]);
        } else {
          w.put_packed(len_pack[(symbol as usize & 0xFFFF).min(MAX_MATCH)]);
          let (dist_code, dist_extra, dist_extra_bits) = distance_code(distance);
          let dist_bits = u32::from(distances.bits[dist_code]);
          let dist_len = u32::from(distances.lengths[dist_code]);
          w.bits |= u64::from(dist_bits | (dist_extra << dist_len)) << w.count;
          w.count += dist_len + dist_extra_bits;
        }
        w.flush_bits();
      }
    }
    #[cfg(target_arch = "wasm32")]
    {
      for &symbol in symbols {
        let distance = (symbol >> 16) as usize;
        if distance == 0 {
          let idx = symbol as usize & 0xFF;
          w.bits |= u64::from(lengths.bits[idx]) << w.count;
          w.count += u32::from(lengths.lengths[idx]);
        } else {
          let (len_code, len_extra, len_extra_bits) =
            length_code((symbol as usize & 0xFFFF).min(MAX_MATCH));
          let len_bits = u32::from(lengths.bits[len_code]);
          let len_count = u32::from(lengths.lengths[len_code]);
          w.bits |= u64::from(len_bits | (len_extra << len_count)) << w.count;
          w.count += len_count + len_extra_bits;

          let (dist_code, dist_extra, dist_extra_bits) = distance_code(distance);
          let dist_bits = u32::from(distances.bits[dist_code]);
          let dist_count = u32::from(distances.lengths[dist_code]);
          w.bits |= u64::from(dist_bits | (dist_extra << dist_count)) << w.count;
          w.count += dist_count + dist_extra_bits;
        }
        w.flush_bits();
      }
    }
    w.finish(lengths);
  }
}

struct FastBitBuf<'a> {
  out: &'a mut BitWriter,
  bits: u64,
  count: u32,
  buf: [u8; 1024],
  pos: usize,
}

impl<'a> FastBitBuf<'a> {
  #[inline(always)]
  fn new(out: &'a mut BitWriter, reserve: usize) -> Self {
    out.bytes.reserve(reserve);
    let mut s = Self {
      bits: out.bits,
      count: out.count,
      out,
      buf: [0_u8; 1024],
      pos: 0,
    };
    s.flush_bits();
    s
  }

  #[cfg(not(target_arch = "wasm32"))]
  #[inline(always)]
  fn put_packed(&mut self, packed: u32) {
    self.bits |= u64::from(packed & 0x00FF_FFFF) << self.count;
    self.count += packed >> 24;
  }

  #[cold]
  #[inline(never)]
  fn drain(&mut self) {
    self.out.bytes.extend_from_slice(&self.buf[..self.pos]);
    self.pos = 0;
  }

  #[inline(always)]
  fn flush_bits(&mut self) {
    self.buf[self.pos..self.pos + 8].copy_from_slice(&self.bits.to_le_bytes());
    let emit = (self.count >> 3) as usize;
    self.pos += emit;
    self.bits >>= emit << 3;
    self.count &= 7;
    if self.pos >= 1008 {
      self.drain();
    }
  }

  fn finish(mut self, lengths: &Code) {
    self.bits |= u64::from(lengths.bits[END_OF_BLOCK]) << self.count;
    self.count += u32::from(lengths.lengths[END_OF_BLOCK]);
    let emit = (self.count >> 3) as usize;
    if let Some(slot) = self.buf.get_mut(self.pos..self.pos + 8) {
      slot.copy_from_slice(&self.bits.to_le_bytes());
    }
    self.pos += emit;
    self.bits >>= emit << 3;
    self.count &= 7;
    self.out.bytes.extend_from_slice(&self.buf[..self.pos]);
    self.out.bits = self.bits;
    self.out.count = self.count;
  }
}

/// The [Adler-32](https://www.rfc-editor.org/rfc/rfc1950) of `data` after data whose sum is `adler`, 1
/// for none.
#[inline(never)]
#[optimize(speed)]
pub fn adler32(adler: u32, data: &[u8]) -> u32 {
  dispatch(
    #[inline(always)]
    || adler32_lanes(adler, data),
  )
}

#[inline(always)]
fn adler32_lanes(adler: u32, data: &[u8]) -> u32 {
  const BASE: u32 = 65521;
  const LANES: usize = 64;

  let (mut a, mut b) = (adler & 0xFFFF, adler >> 16);

  // The most bytes before `b` can overflow.
  for part in data.chunks(5552 / LANES * LANES) {
    let (blocks, rest) = part.as_chunks::<LANES>();

    for block in blocks {
      let (mut sum, mut weighted) = (0, 0);

      for (i, &byte) in block.iter().enumerate() {
        sum += u32::from(byte);
        // Products of 16 bits, for which there are vector instructions.
        weighted += i32::from((LANES - i) as i16 * i16::from(byte));
      }
      b += LANES as u32 * a + weighted as u32;
      a += sum;
    }
    for &byte in rest {
      a += u32::from(byte);
      b += a;
    }
    a %= BASE;
    b %= BASE;
  }
  b << 16 | a
}

/// The Adler-32 of two runs of data from the sums of each and the length of the second.
pub fn adler32_combine(first: u32, second: u32, second_len: u64) -> u32 {
  const BASE: u64 = 65521;

  let ((a1, b1), (a2, b2)) = (
    (first & 0xFFFF, first >> 16),
    (second & 0xFFFF, second >> 16),
  );
  let a = (u64::from(a1) + u64::from(a2) + BASE - 1) % BASE;
  let b = (u64::from(b1) + u64::from(b2) + second_len % BASE * (u64::from(a1) + BASE - 1)) % BASE;

  (b as u32) << 16 | a as u32
}

/// The [CRC-32](https://www.w3.org/TR/png-3/#D-CRCAppendix) of `data` after data whose CRC is `crc`, 0
/// for none.
#[inline(never)]
#[optimize(speed)]
pub fn crc32(crc: u32, data: &[u8]) -> u32 {
  // Made on the first call, since their 16 KB do not compress in the WASM download.
  static TABLES: OnceLock<Box<[[u32; 256]; 16]>> = OnceLock::new();

  let tables = TABLES.get_or_init(crc32_tables);
  let (blocks, rest) = data.as_chunks::<16>();
  let mut crc = !crc;

  for block in blocks {
    let mut block = *block;

    for (byte, crc) in block.iter_mut().zip(crc.to_le_bytes()) {
      *byte ^= crc;
    }
    crc = block
      .iter()
      .zip(tables.iter().rev())
      .fold(0, |crc, (&byte, table)| crc ^ table[usize::from(byte)]);
  }
  for &byte in rest {
    crc = tables[0][usize::from(crc as u8 ^ byte)] ^ (crc >> 8);
  }
  !crc
}

/// For each byte, the CRC of it alone, of it and one zero byte, and so on.
fn crc32_tables() -> Box<[[u32; 256]; 16]> {
  let mut tables = Box::new([[0; 256]; 16]);
  let [alone, followed @ ..] = &mut *tables;

  for (byte, entry) in (0..).zip(&mut *alone) {
    *entry = (0..8).fold(byte, |crc, _| {
      (crc >> 1) ^ if crc & 1 == 0 { 0 } else { 0xEDB8_8320 }
    });
  }
  for (byte, &crc) in alone.iter().enumerate() {
    followed.iter_mut().fold(crc, |crc, table| {
      table[byte] = alone[crc as usize & 0xFF] ^ (crc >> 8);
      table[byte]
    });
  }
  tables
}

#[cfg(all(test, feature = "png"))]
mod tests {
  use super::*;

  const SEARCHES: [Search; 2] = [
    Search {
      good: 4,
      lazy: 8,
      nice: 258,
      chain: 128,
    },
    Search {
      good: 4,
      lazy: 4,
      nice: 16,
      chain: 6,
    },
  ];

  /// `length` bytes of noise, copies of what came before and runs, as `state` has it.
  fn sample(state: &mut u64, length: usize) -> Vec<u8> {
    let mut random = |below: usize| {
      *state ^= *state << 13;
      *state ^= *state >> 7;
      *state ^= *state << 17;
      *state as usize % below
    };
    let letters = 1 + random(256);
    let mut data = vec![0];

    while data.len() < length {
      match random(4) {
        0 => {
          let distance = 1 + random(data.len().min(WINDOW + 100));
          for _ in 0..random(600) {
            data.push(data[data.len() - distance]);
          }
        }
        1 => data.extend(vec![random(letters) as u8; random(700)]),
        _ => data.push(random(letters) as u8),
      }
    }
    data
  }

  fn inflated(body: &[u8], adler: u32) -> Vec<u8> {
    let stream = [&ZLIB_HEADER, body, &adler.to_be_bytes()].concat();

    fdeflate::decompress_to_vec(&stream).expect("a valid stream")
  }

  #[test]
  fn streams_inflate_to_their_input() {
    let mut state = 0x9E37_79B9_7F4A_7C15;
    let mut compressors = SEARCHES.map(Deflate::new);

    for round in 0..400 {
      let data = sample(
        &mut state,
        if round % 40 == 0 { 250_000 } else { round * 10 },
      );
      let deflate = &mut compressors[round % 2];
      let (first, second) = data.split_at(state as usize % (data.len() + 1));

      for part in first.chunks(1 + round * 37) {
        deflate.push(part);
      }
      let mut body = deflate.finish(false);
      deflate.prime(first);
      deflate.push(second);
      body.extend(deflate.finish(true));

      let adler = adler32_combine(adler32(1, first), adler32(1, second), second.len() as u64);
      assert_eq!(adler, adler32(1, &data));
      assert!(inflated(&body, adler) == data, "round {round}");
    }
  }

  #[test]
  fn positions_that_start_over_change_nothing() {
    let data = sample(&mut 0x1234_5678_9ABC_DEF1, 400_000);

    for search in SEARCHES {
      let mut fresh = Deflate::new(search);
      let mut old = Deflate::new(search);

      old.base = u32::MAX / 2 - 200_000;
      old.start = old.base;
      for deflate in [&mut fresh, &mut old] {
        deflate.push(&data);
      }
      assert!(old.base <= WINDOW as u32 + data.len() as u32);
      assert!(old.finish(true) == fresh.finish(true));
    }
  }

  #[test]
  fn nothing_and_noise_take_little_more_than_their_length() {
    let mut deflate = Deflate::new(SEARCHES[0]);

    assert!(inflated(&deflate.finish(true), 1).is_empty());

    let mut state = 1_u64;
    let noise: Vec<u8> = (0..200_000)
      .map(|_| {
        state = state
          .wrapping_mul(6_364_136_223_846_793_005)
          .wrapping_add(1);
        (state >> 56) as u8
      })
      .collect();
    deflate.push(&noise);
    let body = deflate.finish(true);

    assert!(body.len() < noise.len() + 100);
    assert!(inflated(&body, adler32(1, &noise)) == noise);
  }

  #[test]
  fn codes_stay_within_their_limit() {
    // Counts that grow as Fibonacci numbers give the deepest tree.
    let mut counts = vec![1, 1];
    while counts.len() < 40 {
      counts.push(counts[counts.len() - 1] + counts[counts.len() - 2]);
    }
    for limit in [7, 15] {
      let code = Code::new(&counts, limit);
      let used: u32 = code.lengths[..counts.len()]
        .iter()
        .map(|&length| 1 << (limit - usize::from(length)))
        .sum();

      assert_eq!(used, 1 << limit);
    }
  }

  #[test]
  fn checksums_match_their_standards() {
    assert_eq!(crc32(0, b"123456789"), 0xCBF4_3926);
    assert_eq!(
      crc32(
        crc32(0, b"The quick brown fox jumps"),
        b" over the lazy dog"
      ),
      0x414F_A339
    );
    assert_eq!(adler32(1, b"Wikipedia"), 0x11E6_0398);
  }
}
