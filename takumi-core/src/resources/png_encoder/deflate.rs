//! DEFLATE over complete PNG scanlines. <https://www.rfc-editor.org/rfc/rfc1951>

use std::{cmp::Reverse, collections::BinaryHeap};

#[cfg(feature = "rayon")]
use rayon::prelude::*;
use simd_adler32::Adler32;

use super::Scanlines;

const WINDOW: usize = 1 << 15;
pub(super) const SEGMENT_BYTES: usize = 1 << 17;
const BLOCK_TOKENS: usize = 1 << 14;
const LONGEST: usize = 258;
const ORDER: [usize; 19] = [
  16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

#[derive(Default)]
struct Stream {
  bytes: Vec<u8>,
  bits: u64,
  count: u32,
}

impl Stream {
  #[inline]
  fn put(&mut self, value: u32, n: u32) {
    self.bits |= u64::from(value) << self.count;
    self.count += n;
    if self.count >= 32 {
      self
        .bytes
        .extend_from_slice(&(self.bits as u32).to_le_bytes());
      self.bits >>= 32;
      self.count -= 32;
    }
  }

  fn symbol(&mut self, code: Code) {
    self.put(u32::from(code.value), u32::from(code.len));
  }

  fn finish(mut self, last: bool) -> Vec<u8> {
    if !last {
      // An empty stored block aligns the next segment to a byte boundary.
      self.put(0, 3);
    }
    self
      .bytes
      .extend_from_slice(&self.bits.to_le_bytes()[..self.count.div_ceil(8) as usize]);
    if !last {
      self.bytes.extend_from_slice(&[0, 0, 255, 255]);
    }
    self.bytes
  }
}

#[derive(Clone, Copy, Default)]
struct Code {
  value: u16,
  len: u8,
}

#[optimize(speed)]
fn tree(freq: &[u32], limit: u8, minimum: usize) -> Vec<Code> {
  let n = freq
    .iter()
    .rposition(|&v| v != 0)
    .map_or(0, |i| i + 1)
    .max(minimum);
  let mut codes = vec![Code::default(); n];
  let mut parent = vec![0; 2 * n];
  let mut heap = BinaryHeap::with_capacity(n);
  let mut floor = 1;
  loop {
    for (i, &weight) in freq[..n].iter().enumerate() {
      if weight > 0 {
        heap.push(Reverse((weight.max(floor), i)));
      }
    }
    if heap.len() < 2 {
      codes[heap.pop().map_or(0, |Reverse((_, i))| i)].len = 1;
      return codes;
    }
    let mut root = n;
    while let (Some(Reverse((a, l))), Some(Reverse((b, r)))) = (heap.pop(), heap.pop()) {
      parent[l] = root;
      parent[r] = root;
      heap.push(Reverse((a + b, root)));
      root += 1;
    }
    parent[root - 1] = 0;
    for i in (0..root - 1).rev() {
      if i >= n || freq[i] > 0 {
        parent[i] = 1 + parent[parent[i]];
      }
    }
    if parent[..n].iter().all(|&l| l <= limit as usize) {
      break;
    }
    // Equal weights bound the depth even for a maximally skewed histogram.
    floor *= 2;
  }
  let mut counts = [0u16; 16];
  for (c, &l) in codes.iter_mut().zip(&parent) {
    c.len = l as u8;
    if l > 0 {
      counts[l] += 1;
    }
  }
  let mut next = 0;
  for count in &mut counts {
    let start = next;
    next = (next + *count) << 1;
    *count = start;
  }
  for c in &mut codes {
    if c.len != 0 {
      let v = &mut counts[c.len as usize];
      c.value = v.reverse_bits() >> (16 - c.len);
      *v += 1;
    }
  }
  codes
}

fn lengths(codes: &[Code], runs: &mut Vec<(u8, u8)>) {
  let mut i = 0;
  while i < codes.len() {
    let l = codes[i].len;
    let mut n = 1;
    while i + n < codes.len() && codes[i + n].len == l {
      n += 1;
    }
    i += n;
    if l != 0 {
      runs.push((l, 0));
      n -= 1;
    }
    while n >= 3 {
      let (sym, min, max) = if l != 0 {
        (16, 3, 6)
      } else if n < 11 {
        (17, 3, 10)
      } else {
        (18, 11, 138)
      };
      let k = n.min(max);
      runs.push((sym, (k - min) as u8));
      n -= k;
    }
    for _ in 0..n {
      runs.push((l, 0));
    }
  }
}

#[derive(Clone, Copy)]
struct Token {
  symbol: u16,
  extra: u8,
  distance: u8,
  offset: u16,
}

fn code_index(v: usize, shift: u32) -> (usize, u8) {
  let bits = v.checked_ilog2().unwrap_or(0).saturating_sub(shift);
  (((bits as usize) << shift) + (v >> bits), bits as u8)
}

struct Block {
  tokens: Vec<Token>,
  lit: [u32; 286],
  dist: [u32; 30],
}

impl Block {
  fn new() -> Self {
    Self {
      tokens: Vec::new(),
      lit: [0; 286],
      dist: [0; 30],
    }
  }

  fn push(&mut self, t: Token) {
    self.lit[t.symbol as usize] += 1;
    self.tokens.push(t);
  }

  fn literal(&mut self, b: u8) {
    self.push(Token {
      symbol: u16::from(b),
      extra: 0,
      distance: 0,
      offset: 0,
    });
  }

  fn repeat(&mut self, length: usize, distance: usize) {
    let (len, bits) = code_index(length - 3, 2);
    let (distance_code, distance_bits) = code_index(distance - 1, 1);
    self.dist[distance_code] += 1;
    self.push(Token {
      symbol: if length == LONGEST {
        285
      } else {
        257 + len as u16
      },
      extra: ((length - 3) & ((1 << bits) - 1)) as u8,
      distance: distance_code as u8,
      offset: ((distance - 1) & ((1 << distance_bits) - 1)) as u16,
    });
  }

  #[optimize(speed)]
  fn write(&mut self, stream: &mut Stream, last: bool) {
    self.lit[256] = 1;
    let lit = tree(&self.lit, 15, 257);
    let dist = tree(&self.dist, 15, 1);
    let mut runs = Vec::new();
    lengths(&lit, &mut runs);
    lengths(&dist, &mut runs);
    let mut hist = [0; 19];
    for &(symbol, _) in &runs {
      hist[symbol as usize] += 1;
    }
    let header = tree(&hist, 7, 19);
    let count = ORDER
      .iter()
      .rposition(|&i| hist[i] != 0)
      .unwrap_or(0)
      .max(3)
      + 1;
    stream.put(4 + u32::from(last), 3);
    stream.put(lit.len() as u32 - 257, 5);
    stream.put(dist.len() as u32 - 1, 5);
    stream.put(count as u32 - 4, 4);
    for &i in &ORDER[..count] {
      stream.put(header[i].len.into(), 3);
    }
    for (symbol, extra) in runs {
      stream.symbol(header[symbol as usize]);
      if symbol >= 16 {
        stream.put(extra.into(), [2, 3, 7][symbol as usize - 16]);
      }
    }
    for token in &self.tokens {
      stream.symbol(lit[token.symbol as usize]);
      if token.symbol > 256 {
        if token.symbol < 285 {
          stream.put(
            token.extra.into(),
            u32::from((token.symbol - 257) / 4).saturating_sub(1),
          );
        }
        stream.symbol(dist[token.distance as usize]);
        stream.put(
          token.offset.into(),
          u32::from(token.distance / 2).saturating_sub(1),
        );
      }
    }
    stream.symbol(lit[256]);
    self.tokens.clear();
    self.lit.fill(0);
    self.dist.fill(0);
  }
}

#[optimize(speed)]
fn common(a: &[u8], b: &[u8]) -> usize {
  let mut n = 0;
  for (x, y) in a.as_chunks::<8>().0.iter().zip(b.as_chunks::<8>().0) {
    let diff = u64::from_le_bytes(*x) ^ u64::from_le_bytes(*y);
    if diff != 0 {
      return n + diff.trailing_zeros() as usize / 8;
    }
    n += 8;
  }
  n + a[n..]
    .iter()
    .zip(&b[n..])
    .take_while(|(a, b)| a == b)
    .count()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Search {
  Photo,
  Narrow,
  Greedy,
  Full,
  Sparse,
}

struct Policy {
  /// Maximum number of hash chain entries visited at one position.
  depth: usize,
  /// A match this long ends the chain search.
  stop: usize,
  /// Try the previous byte, pixel, row and last distance before the chain.
  probe_neighbors: bool,
  /// Look one byte ahead for a longer match.
  lazy: bool,
  /// Mix the next four bytes into the hash for filtered gradients.
  wide: bool,
  /// Number of buckets in the match table.
  heads: usize,
}

impl Search {
  #[inline(always)]
  fn policy(self, pixel: usize, filtered: bool) -> Policy {
    let depth = match self {
      Self::Photo => {
        return Policy {
          depth: 6,
          stop: 16,
          probe_neighbors: false,
          lazy: false,
          wide: false,
          heads: 2 * WINDOW,
        };
      }
      Self::Narrow => 16,
      Self::Greedy if pixel == 1 => 8,
      Self::Greedy => 4,
      Self::Full if pixel == 1 => 128,
      Self::Full => 48,
      Self::Sparse => 1,
    };

    let wide = pixel != 1 && filtered && self != Self::Narrow;
    Policy {
      depth,
      stop: LONGEST,
      probe_neighbors: true,
      lazy: matches!(self, Self::Full | Self::Greedy)
        && (pixel == 1 || (self == Self::Full && !wide)),
      wide,
      heads: WINDOW,
    }
  }
}

fn word(data: &[u8], at: usize) -> u32 {
  u32::from_le_bytes(data[at..].first_chunk().copied().unwrap_or_default())
}

fn hash(value: u32) -> usize {
  (value.wrapping_mul(0x9e37_79b1) >> (32 - WINDOW.ilog2())) as usize
}

struct Matches<'a> {
  data: &'a [u8],
  stride: usize,
  pixel: usize,
  last: usize,
  heads: Vec<u16>,
  wide: bool,
  previous: Vec<u16>,
}

impl Matches<'_> {
  #[inline]
  fn key(&self, at: usize) -> usize {
    let mut value = word(self.data, at);
    // Filtered gradients often share four zero bytes before the residuals differ.
    if self.wide && self.data.len() - at >= 8 {
      value ^= word(self.data, at + 4).rotate_left(15);
    }

    if self.heads.len() > WINDOW {
      (value.wrapping_mul(0x9e37_79b1) >> 16) as usize
    } else {
      hash(value)
    }
  }

  #[inline]
  #[optimize(speed)]
  fn single(&mut self, at: usize) -> (usize, usize) {
    let tag = word(self.data, at);
    let slot = &mut self.heads[hash(tag)];
    let distance = (at as u16).wrapping_sub(*slot) as usize;
    *slot = at as u16;
    if distance == 0 || distance > WINDOW || distance > at || word(self.data, at - distance) != tag
    {
      return (0, 0);
    }

    let length = common(
      &self.data[at..(at + LONGEST).min(self.data.len())],
      &self.data[at - distance..],
    );
    if length < 8 {
      (0, 0)
    } else {
      (length, distance)
    }
  }

  #[inline]
  #[optimize(speed)]
  fn insert(&mut self, at: usize) {
    let key = self.key(at);
    let slot = &mut self.heads[key];
    self.previous[at % WINDOW] = *slot;
    *slot = at as u16;
  }

  #[inline(always)]
  #[optimize(speed)]
  fn find<const PROBE_NEIGHBORS: bool>(&self, at: usize, policy: &Policy) -> (usize, usize) {
    let data = self.data;
    let rest = &data[at..(at + LONGEST).min(data.len())];
    let Some(prefix) = rest.first_chunk::<4>() else {
      return (0, 0);
    };

    let head = if PROBE_NEIGHBORS {
      0
    } else {
      let Some(chunk) = rest.first_chunk::<8>() else {
        return (0, 0);
      };

      u64::from_le_bytes(*chunk)
    };

    let mut position = self.heads[self.key(at)];
    let mut best = if PROBE_NEIGHBORS {
      self.nearby(at, rest, u32::from_le_bytes(*prefix))
    } else {
      (0, 0)
    };

    if best.0 == rest.len() || (best.0 >= 64 && best.1 <= self.pixel) {
      return best;
    }

    // Positions wrap every two windows. Only follow links farther into this window.
    let mut previous = 0;
    let stop = policy.stop.min(rest.len());
    for _ in 0..policy.depth {
      let distance = (at as u16).wrapping_sub(position) as usize;
      if distance <= previous || distance > WINDOW || distance > at {
        break;
      }

      let candidate = at - distance;
      position = self.previous[candidate % WINDOW];
      previous = distance;
      let other = &data[candidate..];
      let length = if PROBE_NEIGHBORS {
        let end = best.0.saturating_sub(3);
        if word(other, end) != word(rest, end) || word(other, 0) != u32::from_le_bytes(*prefix) {
          continue;
        }

        common(rest, other)
      } else {
        let Some(chunk) = other.first_chunk::<8>() else {
          break;
        };

        let diff = head ^ u64::from_le_bytes(*chunk);
        if diff as u32 != 0 {
          continue;
        }

        if diff == 0 {
          8 + common(&rest[8..], &other[8..])
        } else {
          diff.trailing_zeros() as usize / 8
        }
      };

      if length > best.0 {
        best = (length, distance);
        if length >= stop {
          break;
        }
      }
    }

    best
  }

  #[inline]
  #[optimize(speed)]
  fn nearby(&self, at: usize, rest: &[u8], prefix: u32) -> (usize, usize) {
    let data = self.data;
    let mut best = (0, 0);
    for distance in [1, self.pixel, self.stride, self.last] {
      if distance == 0 || distance > WINDOW || distance > at || word(data, at - distance) != prefix
      {
        continue;
      }

      let length = common(rest, &data[at - distance..]);
      if length > best.0 {
        best = (length, distance);
        if length == rest.len() {
          return best;
        }
      }
    }

    best
  }
}

pub(super) fn compress(data: &[u8], stride: usize, pixel: usize, search: Search) -> Vec<u8> {
  let (mut bytes, adler) = segment(data, stride, pixel, search, 0, true);
  bytes.extend_from_slice(&adler.to_be_bytes());
  bytes
}

/// The zlib stream of `lines`, holding no more than a segment of scanlines at a time on each thread.
pub(super) fn segmented(
  lines: &Scanlines<'_>,
  rows: usize,
  pixel: usize,
  search: Search,
) -> Vec<u8> {
  const MOD: u64 = 65521;
  // Fixed row boundaries keep the output independent of the thread count and of `rayon`.
  let per_segment = (SEGMENT_BYTES / lines.len()).max(1);
  let segments = 0..rows.div_ceil(per_segment);
  #[cfg(feature = "rayon")]
  let segments = segments.into_par_iter();
  let parts: Vec<_> = segments
    .map(|index| {
      let start = index * per_segment;
      let end = (start + per_segment).min(rows);
      let back = start.min(WINDOW.div_ceil(lines.len()));
      let prefix = back * lines.len();
      let len = (end - start) * lines.len();
      let mut data = Vec::with_capacity(prefix + len);
      lines.append(start - back..end, &mut data);
      let (body, checksum) = segment(&data, lines.len(), pixel, search, prefix, end == rows);
      (body, checksum, len)
    })
    .collect();
  let mut bytes = Vec::with_capacity(parts.iter().map(|p| p.0.len()).sum::<usize>() + 4);
  // RFC 1950 starts each segment's first sum at one. Each byte of the suffix
  // adds the preceding sum minus that initial one to the second sum.
  let (mut a, mut b) = (1_u64, 0_u64);
  for (body, checksum, len) in parts {
    bytes.extend_from_slice(&body);
    b = (b + u64::from(checksum >> 16) + (a + MOD - 1) * (len as u64 % MOD)) % MOD;
    a = (a + MOD - 1 + u64::from(checksum & 0xffff)) % MOD;
  }

  bytes.extend_from_slice(&((b << 16 | a) as u32).to_be_bytes());
  bytes
}

#[optimize(speed)]
fn segment(
  data: &[u8],
  stride: usize,
  pixel: usize,
  search: Search,
  prefix: usize,
  last: bool,
) -> (Vec<u8>, u32) {
  let policy = search.policy(pixel, data.first().is_some_and(|&f| f != 0));
  if policy.probe_neighbors {
    encode::<true>(data, stride, pixel, search, prefix, last, policy)
  } else {
    encode::<false>(data, stride, pixel, search, prefix, last, policy)
  }
}

#[inline(always)]
#[optimize(speed)]
fn encode<const PROBE_NEIGHBORS: bool>(
  data: &[u8],
  stride: usize,
  pixel: usize,
  search: Search,
  prefix: usize,
  last: bool,
  policy: Policy,
) -> (Vec<u8>, u32) {
  let sparse = PROBE_NEIGHBORS && search == Search::Sparse;
  let mut stream = Stream::default();
  if prefix == 0 {
    stream.bytes.extend_from_slice(&[0x78, 0x9c]);
  }

  let mut block = Block::new();
  let mut matches = Matches {
    data,
    stride,
    pixel,
    last: 0,
    wide: policy.wide,
    heads: vec![0; policy.heads],
    previous: if sparse { Vec::new() } else { vec![0; WINDOW] },
  };

  // The prefix is already in the stream. Index every fourth byte in the preceding window.
  for at in (prefix.saturating_sub(WINDOW)..prefix.min(data.len().saturating_sub(3))).step_by(4) {
    if sparse {
      let key = hash(word(data, at));
      matches.heads[key] = at as u16;
    } else {
      matches.insert(at);
    }
  }

  let mut at = prefix;
  let mut next = None;
  let mut misses = 0usize;
  while data.len() - at >= 8 {
    let (mut length, distance) = if sparse {
      matches.single(at)
    } else {
      let found = next
        .take()
        .unwrap_or_else(|| matches.find::<PROBE_NEIGHBORS>(at, &policy));
      if found.0 != LONGEST || found.1 > pixel {
        matches.insert(at);
      }

      found
    };

    if PROBE_NEIGHBORS && policy.lazy && (4..12).contains(&length) {
      let alternative = matches.find::<PROBE_NEIGHBORS>(at + 1, &policy);
      if alternative.0 > length {
        next = Some(alternative);
        length = 0;
      }
    }

    if length == 0 {
      let mut count = 1;
      if sparse {
        misses += 1;
        count = (1 + misses / 4).min(8).min(data.len() - at);
      }

      for &byte in &data[at..at + count] {
        block.literal(byte);
      }

      at += count;
    } else {
      misses = 0;
      block.repeat(length, distance);
      if !sparse && (!PROBE_NEIGHBORS || distance > pixel) {
        if distance != stride {
          matches.last = distance;
        }

        if length < LONGEST || (distance != stride && search == Search::Full) {
          let end = (at + length).min(data.len() - 3);
          let start = if (search != Search::Full && length > 16) || length >= 64 {
            end - 5
          } else {
            at + 1
          };

          for i in start..end {
            matches.insert(i);
          }
        }
      }

      at += length;
    }

    if block.tokens.len() >= BLOCK_TOKENS && at < data.len() {
      block.write(&mut stream, false);
    }
  }

  for &byte in &data[at..] {
    block.literal(byte);
  }

  block.write(&mut stream, last);
  let mut checksum = Adler32::new();
  checksum.write(&data[prefix..]);
  (stream.finish(last), checksum.finish())
}

#[cfg(test)]
mod tests {
  use zlib_rs::{InflateConfig, ReturnCode, decompress_slice};

  use super::{BLOCK_TOKENS, LONGEST, Search, WINDOW, compress, tree};

  fn assert_searches(bytes: &[u8]) {
    for search in [
      Search::Full,
      Search::Greedy,
      Search::Sparse,
      Search::Photo,
      Search::Narrow,
    ] {
      let encoded = compress(bytes, bytes.len(), 1, search);
      let mut buffer = vec![0; bytes.len()];
      let (decoded, status) = decompress_slice(&mut buffer, &encoded, InflateConfig::default());
      assert_eq!(status, ReturnCode::Ok);
      assert_eq!(decoded, bytes);
    }
  }

  #[test]
  fn short_tail_round_trips() {
    let mut seed = 1_u32;
    for tail in 0..=16 {
      for mask in [0, 7] {
        let mut data = vec![0; 256 + tail];
        for byte in &mut data {
          seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
          if seed & mask == 0 {
            *byte = (seed >> 24) as u8;
          }
        }
        assert_searches(&data);
      }
    }
  }

  #[test]
  fn short_tail_hash_collision() {
    let value = 112_044_u32;
    assert_eq!(value.wrapping_mul(0x9e37_79b1) >> 16, 0);
    for tail in 4..8 {
      let mut data = vec![0; 256 + tail];
      data[256..260].copy_from_slice(&value.to_le_bytes());
      assert_searches(&data);
      let matches = super::Matches {
        data: &data,
        stride: 16,
        pixel: 1,
        last: 0,
        heads: vec![0; 2 * WINDOW],
        wide: false,
        previous: vec![0; WINDOW],
      };
      assert_eq!(
        matches.find::<false>(256, &Search::Photo.policy(1, false)),
        (0, 0)
      );
    }
  }

  fn round_trip(bytes: &[u8], stride: usize, pixel: usize) {
    let encoded = compress(bytes, stride, pixel, Search::Full);
    let mut buffer = vec![0; bytes.len()];
    let (decoded, status) = decompress_slice(&mut buffer, &encoded, InflateConfig::default());
    assert_eq!(status, ReturnCode::Ok);
    assert_eq!(decoded, bytes);
  }

  #[test]
  fn short_rows_and_overlapping_runs() {
    for length in [
      2,
      7,
      8,
      9,
      LONGEST,
      LONGEST + 1,
      LONGEST + 2,
      BLOCK_TOKENS * LONGEST + 1,
    ] {
      round_trip(&vec![0; length], length, 1);
    }
  }

  #[test]
  fn a_repeated_row_at_the_window_boundary() {
    let mut seed = 1_u32;
    for stride in [WINDOW - 1, WINDOW, WINDOW + 1] {
      let mut row = vec![0; stride];
      for byte in &mut row[1..] {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        *byte = (seed >> 24) as u8;
      }
      round_trip(&row.repeat(2), stride, 1);
    }
  }

  #[test]
  fn skewed_code_length_histogram_fits_seven_bits() {
    let codes = tree(&[1, 1, 2, 3, 5, 8, 13, 21, 34, 55, 89], 7, 1);
    assert!(codes.iter().all(|code| (1..=7).contains(&code.len)));
    assert_eq!(
      codes.iter().map(|code| 1u32 << (7 - code.len)).sum::<u32>(),
      1 << 7
    );
  }
}
