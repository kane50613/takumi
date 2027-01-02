//! Fast greedy and run-length DEFLATE encoders for PNG streams.

use std::mem::{replace, take};

use super::{
  BitWriter, Code, DISTANCE_CODES, END_OF_BLOCK, Header, LENGTH_CODES, MAX_MATCH, MIN_MATCH, Match,
  Search, WINDOW, common_length, distance_code, distance_extra, length_code, length_extra,
};

pub(super) const PRIME_WINDOW: usize = 16384;
pub(super) const SUB_PRIME_WINDOW: usize = 8192;
const FAST_H4_BITS: u32 = 13;
const FAST_H4_LEN: usize = 1 << FAST_H4_BITS;
const FAST_H3_BITS: u32 = 12;
const FAST_H3_LEN: usize = 1 << FAST_H3_BITS;
const FAST_MAX_DIST3: usize = 1 << 13;
const FAST_INSERT_LIMIT: usize = 6;
const RLE_MIN_RUN: usize = 6;
const FAST_BLOCK_SYMBOLS: usize = 1 << 15;
const RLE_BLOCK_SYMBOLS: usize = 1 << 16;

/// Fast DEFLATE compressor for PNG scanlines, supporting uniform-byte RLE (`chain == 0`) and
/// greedy 2-slot tagged hash matching (`chain > 0`).
pub(crate) struct PngDeflate {
  pub(crate) search: Search,
  input: Vec<u8>,
  base: u32,
  start: u32,
  at: usize,
  block_start: Option<usize>,
  h4: Box<[[u64; 2]]>,
  h3: Box<[u64]>,
  recent: [usize; 2],
  pub(crate) row_len: usize,
  symbols: Vec<u32>,
  length_counts: [u32; LENGTH_CODES],
  distance_counts: [u32; DISTANCE_CODES],
  out: BitWriter,
}

impl PngDeflate {
  pub(crate) fn new(search: Search) -> Self {
    let mut deflate = Self {
      search,
      input: Vec::new(),
      base: 1,
      start: 1,
      at: 0,
      block_start: Some(0),
      h4: Box::default(),
      h3: Box::default(),
      recent: [0; 2],
      row_len: 0,
      symbols: Vec::new(),
      length_counts: [0; LENGTH_CODES],
      distance_counts: [0; DISTANCE_CODES],
      out: BitWriter::default(),
    };
    deflate.prepare_tables();
    deflate
  }

  pub(crate) fn prepare_tables(&mut self) {
    if self.symbols.capacity() < 4096 {
      self.symbols.reserve(4096);
    }
    if self.search.chain == 0 {
      return;
    }
    if self.h4.is_empty() {
      self.h4 = vec![[0_u64; 2]; FAST_H4_LEN].into_boxed_slice();
    }
    if self.search.nice > 8 && self.h3.is_empty() {
      self.h3 = vec![0_u64; FAST_H3_LEN].into_boxed_slice();
    }
  }

  pub(crate) fn reusable_bytes(&self) -> Option<usize> {
    let ok = self.input.is_empty() && self.symbols.is_empty();
    let cap = self.symbols.capacity() <= (256 << 10) && self.input.capacity() <= (128 << 10);
    let tables = size_of_val(&*self.h4) + size_of_val(&*self.h3);
    let bufs = self.input.capacity() + self.symbols.capacity() * 4 + self.out.bytes.capacity();
    (ok && cap).then_some(tables + bufs)
  }

  /// Lets a stream that has not begun match into `bytes` without writing them out.
  pub(crate) fn prime(&mut self, bytes: &[u8]) {
    if self.search.chain == 0 || bytes.is_empty() {
      return;
    }
    let tail = &bytes[bytes.len().saturating_sub(WINDOW)..];
    self.input.extend_from_slice(tail);
    self.at = self.input.len();
    self.prime_fast_tables();
    self.block_start = Some(self.at);
  }

  /// Appends `bytes` and compresses as far as safe before the stream end.
  pub(crate) fn push(&mut self, bytes: &[u8]) {
    if bytes.is_empty() {
      return;
    }
    self.slide();
    self.input.extend_from_slice(bytes);
    let end = self.input.len().saturating_sub(MAX_MATCH + MIN_MATCH);
    if self.search.chain == 0 {
      self.compress_rle(end);
    } else {
      self.compress_greedy(end);
    }
  }

  /// Ends the stream and returns its raw DEFLATE bytes, leaving the compressor clean for reuse.
  pub(crate) fn finish(&mut self, last: bool) -> Vec<u8> {
    let end = self.input.len();
    if self.search.chain == 0 {
      self.compress_rle(end);
    } else {
      self.compress_greedy(end);
      self.recent = [0; 2];
    }
    self.row_len = 0;

    if last || !self.symbols.is_empty() {
      self.write_block(self.at, last);
      self.block_start = Some(self.at);
    }

    let old_len = self.input.len();
    self.start = self.base;
    if self.search.chain > 0 {
      self.start += old_len as u32;
      self.advance(old_len);
    }
    self.input.clear();
    self.at = 0;
    self.block_start = Some(0);
    finish_bit_stream(&mut self.out, last)
  }

  fn prime_fast_tables(&mut self) {
    let Ok(h4) = <&mut [[u64; 2]; FAST_H4_LEN]>::try_from(&mut *self.h4) else {
      return;
    };
    let mut h3 = if self.search.nice > 8 {
      <&mut [u64; FAST_H3_LEN]>::try_from(&mut *self.h3).ok()
    } else {
      None
    };
    let window = if self.search.nice <= 8 {
      SUB_PRIME_WINDOW
    } else {
      PRIME_WINDOW
    };
    let tail_start = self.at.saturating_sub(window);
    let first = self.base + tail_start as u32;
    let mut prev4 = u32::MAX;
    let mut has_prev = false;
    for (position, bytes) in (first..).zip(self.input[tail_start..self.at].array_windows::<4>()) {
      let cur4 = u32::from_le_bytes(*bytes);
      if has_prev && cur4 == prev4 {
        continue;
      }
      prev4 = cur4;
      has_prev = true;
      let bucket = &mut h4[hash4_fast(cur4)];
      bucket[1] = bucket[0];
      bucket[0] = (u64::from(cur4) << 32) | u64::from(position);
      if let Some(h3) = h3.as_deref_mut() {
        let cur3 = cur4 & 0x00FF_FFFF;
        h3[hash3(cur3)] = (u64::from(cur3) << 32) | u64::from(position);
      }
    }
  }

  fn advance(&mut self, by: usize) {
    self.base += by as u32;
    if self.base > u32::MAX / 2 {
      let back = (self.base - 1) / WINDOW as u32 * WINDOW as u32;
      for entry in self
        .h4
        .as_flattened_mut()
        .iter_mut()
        .chain(self.h3.iter_mut())
      {
        let pos = (*entry as u32).saturating_sub(back);
        *entry = if pos == 0 {
          0
        } else {
          (*entry & 0xFFFF_FFFF_0000_0000) | u64::from(pos)
        };
      }
      self.base -= back;
      self.start = self.start.saturating_sub(back).max(1);
    }
  }

  fn slide(&mut self) {
    let gone = self.at.saturating_sub(WINDOW + 1);
    if gone > 2 * WINDOW {
      self.input.drain(..gone);
      if self.search.chain > 0 {
        self.advance(gone);
      }
      self.at -= gone;
      self.block_start = self.block_start.and_then(|start| start.checked_sub(gone));
    }
  }

  #[inline(never)]
  fn write_block(&mut self, end: usize, last: bool) {
    self.length_counts[END_OF_BLOCK] = 1;
    let stored = self.block_start.map(|start| &self.input[start..end]);
    choose_and_write_block(
      &mut self.out,
      &self.symbols,
      &self.length_counts,
      &self.distance_counts,
      stored,
      last,
    );
    self.symbols.clear();
    self.length_counts.fill(0);
    self.distance_counts.fill(0);
  }

  #[inline(never)]
  #[optimize(speed)]
  fn compress_greedy(&mut self, end: usize) {
    let search_nice = self.search.nice;
    let search_lazy = self.search.lazy;
    let fast_sub = search_nice <= 8;
    let take_len = if fast_sub {
      MIN_MATCH
    } else if search_nice > 16 {
      search_nice
    } else {
      12
    };
    let insert_limit = if search_nice > 16 {
      12
    } else {
      FAST_INSERT_LIMIT
    };
    let len = self.input.len();
    let base = self.base;
    let stream_start = self.start;
    let mut at = self.at;
    let mut rec = self.recent;
    let row_len = if self.row_len <= WINDOW {
      self.row_len
    } else {
      0
    };
    let mut misses = 0_usize;

    while at < end {
      let mut flush_end = 0usize;
      {
        let Ok(h4) = <&mut [[u64; 2]; FAST_H4_LEN]>::try_from(&mut *self.h4) else {
          return;
        };
        let mut h3 = if self.search.nice > 8 {
          <&mut [u64; FAST_H3_LEN]>::try_from(&mut *self.h3).ok()
        } else {
          None
        };
        let input = self.input.as_slice();
        let symbols = &mut self.symbols;
        let length_counts = &mut self.length_counts;
        let distance_counts = &mut self.distance_counts;

        while at < end {
          if at + MIN_MATCH > len {
            let byte = input[at];
            length_counts[usize::from(byte)] += 1;
            symbols.push(u32::from(byte));
            at += 1;
            if symbols.len() == FAST_BLOCK_SYMBOLS {
              flush_end = at;
              break;
            }
            continue;
          }

          let max_len = (len - at).min(MAX_MATCH);
          let cur4 = read_u32(&input[at..]);
          let probe = Probe {
            input,
            cur: &input[at..at + max_len],
            at,
            max_len,
            cur4,
          };
          let mut found = if at > 0 {
            probe.recent(rec, row_len, !fast_sub, misses == 0)
          } else {
            Match::default()
          };

          if found.length < take_len && !(found.length >= MIN_MATCH && found.length == max_len) {
            let position = base + at as u32;
            let oldest = stream_start.max(position.saturating_sub(WINDOW as u32));
            let bucket = &mut h4[hash4_fast(cur4)];
            let (b0, b1) = (bucket[0], bucket[1]);
            bucket[1] = b0;
            bucket[0] = (u64::from(cur4) << 32) | u64::from(position);

            for entry in [b0, b1] {
              probe.check_tagged(position, oldest, entry, &mut found);
              if found.length >= search_nice || found.length >= max_len {
                break;
              }
            }

            if let Some(h3) = h3.as_deref_mut() {
              let cur3 = cur4 & 0x00FF_FFFF;
              let e3 = replace(
                &mut h3[hash3(cur3)],
                (u64::from(cur3) << 32) | u64::from(position),
              );
              if found.length == 0 && (e3 >> 32) as u32 == cur3 {
                let c3 = e3 as u32;
                if c3 >= oldest && c3 < position {
                  let dist = (position - c3) as usize;
                  if dist <= FAST_MAX_DIST3 {
                    found = Match {
                      length: 3,
                      distance: dist,
                    };
                  }
                }
              }
            }
          }

          if search_lazy > 0
            && found.length >= MIN_MATCH
            && found.length < search_lazy
            && at + 1 + MIN_MATCH <= len
            && has_better_next(input, h4, base, stream_start, at + 1, found.length)
          {
            found.length = 0;
          }

          if found.length == 0 {
            let step = if fast_sub {
              (1 + (misses >> 3))
                .min(end - at)
                .min(FAST_BLOCK_SYMBOLS - symbols.len())
            } else {
              1
            };
            for &byte in &input[at..at + step] {
              length_counts[usize::from(byte)] += 1;
              symbols.push(u32::from(byte));
            }
            at += step;
            misses += step;
          } else {
            misses = 0;
            let next = at + found.length;
            length_counts[length_code(found.length).0] += 1;
            distance_counts[distance_code_idx(found.distance)] += 1;
            symbols.push(((found.distance as u32) << 16) | found.length as u32);
            if found.distance > 4 && found.length >= 16 && found.distance != rec[0] {
              rec[1] = rec[0];
              rec[0] = found.distance;
            }
            if !fast_sub {
              if found.length < insert_limit {
                insert_fast_range(input, h4, h3.as_deref_mut(), base, at + 1, next);
              } else if next > at + 1 {
                insert_fast_range(input, h4, None, base, next - 1, next);
              }
            }
            at = next;
          }

          if symbols.len() == FAST_BLOCK_SYMBOLS {
            flush_end = at;
            break;
          }
        }
      }
      if flush_end > 0 {
        self.write_block(flush_end, false);
        self.block_start = Some(flush_end);
      }
    }

    self.at = at;
    self.recent = rec;
  }

  /// Single-pass uniform-4 RLE encoder emitting literals and distance-1 runs into `self.symbols`.
  #[inline(never)]
  #[cfg_attr(not(target_arch = "wasm32"), optimize(speed))]
  fn compress_rle(&mut self, end: usize) {
    let mut i = self.at;
    while i < end {
      let mut flush_end = 0usize;
      {
        let input = self.input.as_slice();
        let symbols = &mut self.symbols;
        let length_counts = &mut self.length_counts;
        let distance_counts = &mut self.distance_counts;
        while i < end {
          let mut pushed = false;
          if i + 4 <= end && symbols.len() + 4 <= RLE_BLOCK_SYMBOLS {
            let cur4 = read_u32(&input[i..]);
            let b0 = cur4 as u8;
            if cur4 == u32::from_ne_bytes([b0; 4]) {
              if i == 0 || input[i - 1] != b0 {
                length_counts[usize::from(b0)] += 1;
                symbols.push(u32::from(b0));
                i += 1;
              }
              let max_run = (end - i).min(MAX_MATCH);
              if max_run >= RLE_MIN_RUN {
                let run = run1_length(&input[i..i + max_run], b0);
                if run >= RLE_MIN_RUN {
                  length_counts[length_code(run).0] += 1;
                  distance_counts[0] += 1;
                  symbols.push((1 << 16) | run as u32);
                  i += run;
                  pushed = true;
                }
              }
            } else {
              for byte in cur4.to_le_bytes() {
                length_counts[usize::from(byte)] += 1;
                symbols.push(u32::from(byte));
              }
              i += 4;
              pushed = true;
            }
          }
          if !pushed {
            let byte = input[i];
            length_counts[usize::from(byte)] += 1;
            symbols.push(u32::from(byte));
            i += 1;
          }
          if symbols.len() >= RLE_BLOCK_SYMBOLS {
            flush_end = i;
            break;
          }
        }
      }
      if flush_end > 0 {
        self.write_block(flush_end, false);
        self.block_start = Some(flush_end);
      }
    }
    self.at = i;
  }
}

struct Probe<'a> {
  input: &'a [u8],
  cur: &'a [u8],
  at: usize,
  max_len: usize,
  cur4: u32,
}

impl Probe<'_> {
  #[cfg_attr(target_arch = "wasm32", inline(never))]
  #[cfg_attr(not(target_arch = "wasm32"), inline(always), optimize(speed))]
  fn extend_4(&self, start: usize, dist: usize, best: &mut Match) {
    let min_check = best.length.max(MIN_MATCH);
    if min_check < self.max_len && self.input[start + min_check] == self.cur[min_check] {
      let m = MIN_MATCH
        + common_length(
          &self.input[start + MIN_MATCH..start + self.max_len],
          &self.cur[MIN_MATCH..],
        );
      if m > best.length {
        *best = Match {
          length: m,
          distance: dist,
        };
      }
    } else if best.length < MIN_MATCH {
      *best = Match {
        length: MIN_MATCH,
        distance: dist,
      };
    }
  }

  #[inline(always)]
  fn check_tagged(&self, position: u32, oldest: u32, entry: u64, found: &mut Match) {
    if (entry >> 32) as u32 == self.cur4 {
      let cand = entry as u32;
      if cand >= oldest && cand < position {
        let dist = (position - cand) as usize;
        self.extend_4(self.at - dist, dist, found);
      }
    }
  }

  #[inline(always)]
  fn dist(&self, dist: usize, best: &mut Match) {
    if dist > 0
      && dist <= WINDOW
      && self.at >= dist
      && read_u32(&self.input[self.at - dist..]) == self.cur4
    {
      self.extend_4(self.at - dist, dist, best);
    }
  }

  #[inline(always)]
  fn recent(
    &self,
    recent: [usize; 2],
    row_len: usize,
    check_short: bool,
    check_second: bool,
  ) -> Match {
    let prev_byte = self.input[self.at - 1];
    let mut best = if self.cur4 == u32::from_ne_bytes([prev_byte; 4]) {
      let length = if self.max_len > 4 && self.cur[4] == prev_byte {
        5 + run1_length(&self.cur[5..], prev_byte)
      } else {
        4
      };
      Match {
        length,
        distance: 1,
      }
    } else {
      Match::default()
    };

    if best.length < self.max_len {
      let try_short = check_short && best.length == 0;
      for dist in [
        if try_short { 4 } else { 0 },
        if try_short { 3 } else { 0 },
        if check_short { row_len } else { 0 },
        recent[0],
        if check_short || check_second {
          recent[1]
        } else {
          0
        },
      ] {
        if dist > 0 && best.length < self.max_len {
          self.dist(dist, &mut best);
        }
      }
    }
    best
  }
}

fn finish_bit_stream(out: &mut BitWriter, last: bool) -> Vec<u8> {
  if !last {
    out.stored(&[], false);
  }
  out.align();
  take(&mut out.bytes)
}

#[inline(never)]
fn choose_and_write_block(
  out: &mut BitWriter,
  symbols: &[u32],
  length_counts: &[u32; LENGTH_CODES],
  distance_counts: &[u32; DISTANCE_CODES],
  stored_bytes: Option<&[u8]>,
  last: bool,
) {
  let lengths = Code::new(length_counts, 15);
  let distances = Code::new(distance_counts, 15);
  let header = Header::new(&lengths, &distances);
  let mut extra = 0_u32;
  for (i, &count) in length_counts[257..].iter().enumerate() {
    extra += count * length_extra(i);
  }
  for (i, &count) in distance_counts.iter().enumerate() {
    extra += count * distance_extra(i);
  }
  let dynamic_size =
    header.size() + extra + lengths.size(length_counts) + distances.size(distance_counts);
  let mut fixed_length_bits = 0_u32;
  for (i, &count) in length_counts.iter().enumerate() {
    let bits = match i {
      0..144 | 280.. => 8,
      144..256 => 9,
      _ => 7,
    };
    fixed_length_bits += count * bits;
  }
  let fixed_distance_bits = distance_counts.iter().sum::<u32>() * 5;
  let fixed_size = extra + fixed_length_bits + fixed_distance_bits;
  if let Some(bytes) = stored_bytes
    && (bytes.len() as u32 + 5 * (bytes.len() as u32 / 0xFFFF + 1)) * 8
      <= dynamic_size.min(fixed_size)
  {
    out.stored(bytes, last);
    return;
  }

  if fixed_size <= dynamic_size {
    out.put(u32::from(last) | 1 << 1, 3);
    let fixed_lengths = Code::fixed_lengths();
    let fixed_distances = Code::fixed_distances();
    write_packed_symbols(out, symbols, &fixed_lengths, &fixed_distances);
  } else {
    out.put(u32::from(last) | 2 << 1, 3);
    header.write(out);
    write_packed_symbols(out, symbols, &lengths, &distances);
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

  #[inline(never)]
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

#[inline(never)]
#[cfg_attr(not(target_arch = "wasm32"), optimize(speed))]
fn write_packed_symbols(out: &mut BitWriter, symbols: &[u32], lengths: &Code, distances: &Code) {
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
    let mut w = FastBitBuf::new(out, symbols.len() + 64);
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
    w.finish(lengths);
  }
  #[cfg(target_arch = "wasm32")]
  {
    let mut w = FastBitBuf::new(out, symbols.len() + 64);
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
    w.finish(lengths);
  }
}

#[inline(always)]
fn read_u32(bytes: &[u8]) -> u32 {
  let Some((chunk, _)) = bytes.split_first_chunk::<4>() else {
    return 0;
  };
  u32::from_le_bytes(*chunk)
}

#[inline(always)]
fn hash4_fast(value: u32) -> usize {
  (value.wrapping_mul(0x1E35_A7BD) >> (32 - FAST_H4_BITS)) as usize
}

#[inline(always)]
fn hash3(value: u32) -> usize {
  (value.wrapping_mul(0x1E35_A7BD) >> (32 - FAST_H3_BITS)) as usize
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
#[cfg_attr(not(target_arch = "wasm32"), inline(always), optimize(speed))]
fn run1_length(bytes: &[u8], byte: u8) -> usize {
  let pattern = u64::from_ne_bytes([byte; 8]);
  let (words, rest) = bytes.as_chunks::<8>();
  for (i, word) in words.iter().enumerate() {
    let diff = u64::from_le_bytes(*word) ^ pattern;
    if diff != 0 {
      return i * 8 + (diff.trailing_zeros() / 8) as usize;
    }
  }
  let mut matched = words.len() * 8;
  for &b in rest {
    if b != byte {
      break;
    }
    matched += 1;
  }
  matched
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
fn has_better_next(
  input: &[u8],
  h4: &[[u64; 2]; FAST_H4_LEN],
  base: u32,
  stream_start: u32,
  next_at: usize,
  cur_len: usize,
) -> bool {
  let next_max = (input.len() - next_at).min(MAX_MATCH);
  let next4 = read_u32(&input[next_at..]);
  let next_pos = base + next_at as u32;
  let next_oldest = stream_start.max(next_pos.saturating_sub(WINDOW as u32));
  let next_probe = Probe {
    input,
    cur: &input[next_at..next_at + next_max],
    at: next_at,
    max_len: next_max,
    cur4: next4,
  };
  let mut better = Match {
    length: cur_len,
    distance: 0,
  };
  next_probe.check_tagged(next_pos, next_oldest, h4[hash4_fast(next4)][0], &mut better);
  better.length > cur_len
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
fn insert_fast_range(
  input: &[u8],
  h4: &mut [[u64; 2]; FAST_H4_LEN],
  mut h3: Option<&mut [u64; FAST_H3_LEN]>,
  base: u32,
  from: usize,
  to: usize,
) {
  let limit = to.min(input.len().saturating_sub(3));
  for pos in from..limit {
    let v = read_u32(&input[pos..]);
    let p = base + pos as u32;
    let bucket = &mut h4[hash4_fast(v)];
    bucket[1] = bucket[0];
    bucket[0] = (u64::from(v) << 32) | u64::from(p);
    if let Some(h3) = h3.as_deref_mut() {
      let cur3 = v & 0x00FF_FFFF;
      h3[hash3(cur3)] = (u64::from(cur3) << 32) | u64::from(p);
    }
  }
}

#[inline(always)]
fn distance_code_idx(distance: usize) -> usize {
  let offset = distance - 1;
  if offset < 4 {
    offset
  } else {
    let msb = usize::BITS - 1 - offset.leading_zeros();
    ((msb as usize) << 1) + ((offset >> (msb - 1)) & 1)
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::resources::deflate::{ZLIB_HEADER, adler32};

  fn wrap_zlib(raw: &[u8], data: &[u8]) -> Vec<u8> {
    let mut zlib = Vec::with_capacity(ZLIB_HEADER.len() + raw.len() + 4);
    zlib.extend_from_slice(&ZLIB_HEADER);
    zlib.extend_from_slice(raw);
    zlib.extend_from_slice(&adler32(1, data).to_be_bytes());
    zlib
  }

  fn png_compress(data: &[u8], search: Search) -> Vec<u8> {
    let mut d = PngDeflate::new(search);
    d.push(data);
    wrap_zlib(&d.finish(true), data)
  }

  #[test]
  fn png_compressors_inflate_to_their_input() {
    let mut pattern = Vec::new();
    for i in 0..80_000_usize {
      pattern.push(((i * 31 + i / 257) & 0xFF) as u8);
      if i % 19 == 0 {
        pattern.extend_from_slice(&[7; 12]);
      }
    }
    let searches = [
      Search {
        good: 0,
        lazy: 0,
        nice: 0,
        chain: 0,
      },
      Search {
        good: 8,
        lazy: 0,
        nice: 8,
        chain: 2,
      },
      Search {
        good: 3,
        lazy: 0,
        nice: 16,
        chain: 2,
      },
      Search {
        good: 4,
        lazy: 12,
        nice: 32,
        chain: 2,
      },
    ];
    for search in searches {
      let compressed = png_compress(&pattern, search);
      assert_eq!(fdeflate::decompress_to_vec(&compressed).unwrap(), pattern);
    }
  }

  #[test]
  fn png_positions_that_start_over_change_nothing() {
    let data: Vec<u8> = (0..100_000).map(|i| (i % 251) as u8).collect();
    let search = Search {
      good: 3,
      lazy: 0,
      nice: 16,
      chain: 2,
    };
    let mut fresh = PngDeflate::new(search);
    fresh.push(&data);
    let expected = fresh.finish(true);

    let mut wrapped = PngDeflate::new(search);
    wrapped.base = u32::MAX / 2 + 1;
    wrapped.start = wrapped.base;
    wrapped.push(&data);
    let got = wrapped.finish(true);
    assert_eq!(got, expected);
    assert_eq!(
      fdeflate::decompress_to_vec(&wrap_zlib(&got, &data)).unwrap(),
      data
    );
  }

  #[test]
  fn png_nothing_and_noise_take_little_more_than_their_length() {
    let search = Search {
      good: 0,
      lazy: 0,
      nice: 0,
      chain: 0,
    };
    assert_eq!(
      fdeflate::decompress_to_vec(&png_compress(&[], search)).unwrap(),
      Vec::<u8>::new()
    );
    let mut state = 0x1234_5678_9ABC_DEF0_u64;
    let noise: Vec<u8> = (0..100_000)
      .map(|_| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state as u8
      })
      .collect();
    let compressed = png_compress(&noise, search);
    assert!(compressed.len() <= noise.len() + 64);
    assert_eq!(fdeflate::decompress_to_vec(&compressed).unwrap(), noise);
  }
}
