//! Huffman tables and the entropy-coded bits they read, ITU T.81 Annexes C and F.

use super::header::ZIGZAG;
use crate::bytes::Bytes;

/// Codes up to this long are read with one lookup.
const LOOKUP_BITS: u32 = 10;

/// Minimum buffered bits kept before fast-path lookup.
/// Keeps refills to ~6 bytes at a time while covering almost all code+value pairs in one shot.
const REFILL_BITS: u32 = 16;

/// The bits a code of a broken file takes when it matches nothing, as in `jpeg_huff_decode`.
const UNKNOWN_CODE_BITS: u32 = 17;

/// One entry of the single-lookup Huffman table.
#[derive(Clone, Copy)]
struct FastEntry {
  /// Extended value when `total <= LOOKUP_BITS`, or the Huffman code length otherwise.
  value: i16,
  /// Huffman symbol (`(run << 4) | size`).
  symbol: u8,
  /// `code_len + size` (`1..=25`) when `code_len <= LOOKUP_BITS`, or `0` for longer codes.
  total: u8,
}

pub(super) struct HuffmanTable {
  /// Single-lookup table covering every code up to [`LOOKUP_BITS`] bits.
  fast: Box<[FastEntry; 1 << LOOKUP_BITS]>,
  /// For each longer length, the end of its codes, aligned to 16 bits, and what added to a code
  /// gives the index of its symbol.
  long: [(u32, i32); 17],
  symbols: [u8; 256],
}

impl HuffmanTable {
  /// The table with `counts[i]` codes of `i + 1` bits, or `None` when they do not fit.
  pub(super) fn new(counts: &[u8; 16], values: &[u8]) -> Option<Self> {
    let mut table = Self {
      fast: Box::new(
        [FastEntry {
          value: 0,
          symbol: 0,
          total: 0,
        }; 1 << LOOKUP_BITS],
      ),
      long: [(0, 0); 17],
      symbols: [0; 256],
    };
    let (mut code, mut index) = (0u32, 0usize);

    table
      .symbols
      .get_mut(..values.len())?
      .copy_from_slice(values);

    let mut symbols = Bytes::new(values);
    for (length, &count) in (1u32..).zip(counts) {
      let first = code;
      let group = symbols.take(count.into()).ok()?;

      if code + u32::from(count) > 1 << length {
        return None;
      }
      if length <= LOOKUP_BITS {
        let span = 1usize << (LOOKUP_BITS - length);

        for &symbol in group {
          let start = code as usize * span;
          let size = u32::from(symbol & 15);
          let total = length + size;

          if total <= LOOKUP_BITS {
            if size == 0 {
              table.fast.get_mut(start..start + span)?.fill(FastEntry {
                value: 0,
                symbol,
                total: length as u8,
              });
            } else {
              let sub_span = 1usize << (LOOKUP_BITS - total);
              for raw in 0..(1u32 << size) {
                let at = start + raw as usize * sub_span;
                table.fast.get_mut(at..at + sub_span)?.fill(FastEntry {
                  value: extend_nonzero(raw as i32, size) as i16,
                  symbol,
                  total: total as u8,
                });
              }
            }
          } else {
            table.fast.get_mut(start..start + span)?.fill(FastEntry {
              value: length as i16,
              symbol,
              total: total as u8,
            });
          }
          code += 1;
          index += 1;
        }
      } else {
        code += u32::from(count);
        *table.long.get_mut(length as usize)? =
          (code << (16 - length), index as i32 - first as i32);
        index += usize::from(count);
      }
      code <<= 1;
    }

    Some(table)
  }

  /// Whether every symbol is at most `limit`.
  pub(super) fn is_within(&self, limit: u8) -> bool {
    self.symbols.iter().all(|&symbol| symbol <= limit)
  }
}

/// The signed value `size` bits (`1..=15`) stand for, T.81's `EXTEND`, branchless.
#[inline(always)]
fn extend_nonzero(value: i32, size: u32) -> i32 {
  let mask = (value >> (size - 1)) - 1;
  value + (mask & ((-1i32 << size) + 1))
}

/// The bits of a scan, up to the next marker.
pub(super) struct BitReader<'a> {
  pub(super) input: Bytes<'a>,
  /// The next bits, from the top down, and how many of them the data holds. The rest are zero
  /// or repeat what the next read adds.
  bits: u64,
  available: u32,
  /// Whether a read went past the data.
  pub exhausted: bool,
}

impl<'a> BitReader<'a> {
  pub(super) fn new(input: Bytes<'a>) -> Self {
    Self {
      input,
      bits: 0,
      available: 0,
      exhausted: false,
    }
  }

  /// Fills the reader, to at least 57 bits while the data lasts.
  #[cfg_attr(not(target_arch = "wasm32"), inline(always))]
  fn fill(&mut self) {
    if self.available > 32 {
      return;
    }
    self.refill();
  }

  /// Refills the reader, assuming `self.available <= 32`.
  #[cfg_attr(not(target_arch = "wasm32"), inline(always))]
  fn refill(&mut self) {
    if let Some(word) = {
      let mut peek = self.input;
      peek.u64_be().ok()
    }
    .filter(|&w| (!w).wrapping_sub(0x0101_0101_0101_0101) & w & 0x8080_8080_8080_8080 == 0)
    {
      let taken = (64 - self.available) / 8;

      self.bits |= word >> self.available;
      self.available += taken * 8;
      let _ = self.input.skip(taken);
      return;
    }
    self.fill_bytewise();
  }

  #[cold]
  fn fill_bytewise(&mut self) {
    // The bits past the ones available may repeat bytes that are read again below.
    if self.available == 0 {
      self.bits = 0;
    } else {
      self.bits &= u64::MAX << (64 - self.available);
    }

    while self.available <= 56 {
      let mut next = self.input;
      let Ok(byte) = next.u8() else {
        return;
      };
      if byte == 0xff && next.u8() != Ok(0) {
        return;
      }
      self.input = next;
      self.bits |= u64::from(byte) << (56 - self.available);
      self.available += 8;
    }
  }

  #[inline(always)]
  fn consume(&mut self, count: u32) {
    self.bits <<= count;
    if count > self.available {
      self.exhausted = true;
      self.available = 0;
    } else {
      self.available -= count;
    }
  }

  /// The next `count` bits, at most 16 and at least one.
  #[inline(always)]
  pub(super) fn bits(&mut self, count: u32) -> i32 {
    self.fill();
    let value = (self.bits >> (64 - count)) as i32;

    self.consume(count);
    value
  }

  #[inline(always)]
  pub(super) fn bit(&mut self) -> bool {
    self.bits(1) != 0
  }

  /// Reads AC coefficients up to `spectral_end` into `block`, skips the rest of the 8x8 block,
  /// and returns the last nonzero zigzag index (or zero for DC alone).
  #[optimize(speed)]
  #[inline(always)]
  #[allow(
    clippy::indexing_slicing,
    reason = "lookup bits and zigzag runs address fixed padded tables"
  )]
  pub(super) fn read_ac(
    &mut self,
    table: &HuffmanTable,
    block: &mut [i16; 64],
    spectral_end: usize,
  ) -> usize {
    let mut last = 0;
    let mut index = 1;
    while index <= spectral_end {
      let (symbol, value) = self.symbol_and_value(table);
      let run = usize::from(symbol >> 4);
      if symbol & 15 == 0 {
        if run < 15 {
          return last;
        }
        index += 16;
        continue;
      }
      index += run;
      block[usize::from(ZIGZAG[index] & 63)] = value as i16;
      last = index;
      index += 1;
    }

    while index < 64 {
      if self.available < REFILL_BITS {
        self.refill();
      }
      let entry = table.fast[(self.bits >> (64 - LOOKUP_BITS)) as usize];
      let total = u32::from(entry.total);
      let symbol = if total.wrapping_sub(1) < self.available {
        self.bits <<= total;
        self.available -= total;
        entry.symbol
      } else {
        self.symbol_and_value_slow(table).0
      };
      if symbol & 15 == 0 && symbol != 0xf0 {
        break;
      }
      index += usize::from(symbol >> 4) + 1;
    }
    last
  }

  #[cold]
  #[inline(never)]
  #[allow(
    clippy::indexing_slicing,
    reason = "lookup bits and zigzag runs address fixed padded tables"
  )]
  fn long_symbol(&mut self, table: &HuffmanTable) -> u8 {
    let code = (self.bits >> 48) as u32;

    for length in LOOKUP_BITS + 1..=16 {
      let (end, offset) = table.long[length as usize];

      if code < end {
        self.consume(length);
        let index = (code >> (16 - length)) as i32 + offset;

        return usize::try_from(index)
          .ok()
          .and_then(|index| table.symbols.get(index))
          .copied()
          .unwrap_or(0);
      }
    }
    self.consume(UNKNOWN_CODE_BITS);
    0
  }

  /// The next symbol of `table`, and the value its low four bits give the size of.
  #[cfg_attr(not(target_arch = "wasm32"), inline(always))]
  #[allow(
    clippy::indexing_slicing,
    reason = "lookup bits and zigzag runs address fixed padded tables"
  )]
  pub(super) fn symbol_and_value(&mut self, table: &HuffmanTable) -> (u8, i32) {
    if self.available < REFILL_BITS {
      self.refill();
    }
    let entry = table.fast[(self.bits >> (64 - LOOKUP_BITS)) as usize];
    let total = u32::from(entry.total);

    if total.wrapping_sub(1) < self.available {
      if total <= LOOKUP_BITS {
        self.bits <<= total;
        self.available -= total;
        return (entry.symbol, i32::from(entry.value));
      }
      let code_len = entry.value as u32;
      let size = total - code_len;
      let shifted = self.bits << code_len;
      let raw = (shifted >> (64 - size)) as i32;
      let neg_mask = !((shifted as i64) >> 63) as i32;
      let value = raw + (neg_mask & ((-1i32 << size) + 1));
      self.bits <<= total;
      self.available -= total;
      return (entry.symbol, value);
    }

    self.symbol_and_value_slow(table)
  }

  #[cold]
  #[inline(never)]
  #[allow(
    clippy::indexing_slicing,
    reason = "lookup bits and zigzag runs address fixed padded tables"
  )]
  fn symbol_and_value_slow(&mut self, table: &HuffmanTable) -> (u8, i32) {
    self.fill();
    let entry = table.fast[(self.bits >> (64 - LOOKUP_BITS)) as usize];
    let total = u32::from(entry.total);

    if total != 0 {
      if total <= LOOKUP_BITS {
        self.consume(total);
        return (entry.symbol, i32::from(entry.value));
      }
      let code_len = entry.value as u32;
      let size = u32::from(entry.symbol & 15);
      self.consume(code_len);
      if size == 0 {
        return (entry.symbol, 0);
      }
      let raw = (self.bits >> (64 - size)) as i32;
      self.consume(size);
      return (entry.symbol, extend_nonzero(raw, size));
    }

    // A code and its value take 32 bits at most, so one fill covers both.
    let symbol = self.long_symbol(table);
    let size = u32::from(symbol & 15);

    if size == 0 {
      return (symbol, 0);
    }

    let raw = (self.bits >> (64 - size)) as i32;

    self.consume(size);
    (symbol, extend_nonzero(raw, size))
  }

  /// Moves past the restart marker that comes next, or returns false when another one does.
  pub(super) fn restart(&mut self) -> bool {
    let mut input = self.input;
    while let Ok(byte) = input.u8() {
      if byte == 0xff {
        let mut next = input;
        match next.u8() {
          Ok(0xd0..=0xd7) => {
            *self = Self::new(next);
            return true;
          }
          Ok(0) => input = next,
          Ok(0xff) => {}
          _ => return false,
        }
      }
    }
    false
  }
}
