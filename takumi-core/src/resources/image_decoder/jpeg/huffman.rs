//! Huffman tables and the entropy-coded bits they read, ITU T.81 Annexes C and F.

/// Codes up to this long are read with one lookup.
const LOOKUP_BITS: u32 = 10;

/// The bits a code of a broken file takes when it matches nothing, as in `jpeg_huff_decode`.
const UNKNOWN_CODE_BITS: u32 = 17;

pub(super) struct HuffmanTable {
  /// The length and the symbol of the code each run of [`LOOKUP_BITS`] starts with, or zero.
  lookup: Box<[(u8, u8); 1 << LOOKUP_BITS]>,
  /// For each run of [`LOOKUP_BITS`] that holds a whole code and the value after it, the value,
  /// the symbol, and the length of both. The length is zero for the others.
  values: Box<[(i16, u8, u8); 1 << LOOKUP_BITS]>,
  /// For each longer length, the end of its codes, aligned to 16 bits, and what added to a code
  /// gives the index of its symbol.
  long: [(u32, i32); 17],
  symbols: [u8; 256],
}

impl HuffmanTable {
  /// The table with `counts[i]` codes of `i + 1` bits, or `None` when they do not fit.
  pub(super) fn new(counts: &[u8; 16], values: &[u8]) -> Option<Self> {
    let mut table = Self {
      lookup: Box::new([(0, 0); 1 << LOOKUP_BITS]),
      values: Box::new([(0, 0, 0); 1 << LOOKUP_BITS]),
      long: [(0, 0); 17],
      symbols: [0; 256],
    };
    let (mut code, mut index) = (0u32, 0usize);

    table
      .symbols
      .get_mut(..values.len())?
      .copy_from_slice(values);

    for (length, &count) in (1u32..).zip(counts) {
      let first = code;

      if code + u32::from(count) > 1 << length {
        return None;
      }
      if length <= LOOKUP_BITS {
        let span = 1usize << (LOOKUP_BITS - length);

        for &symbol in values.get(index..index + usize::from(count))? {
          let start = code as usize * span;

          table
            .lookup
            .get_mut(start..start + span)?
            .fill((length as u8, symbol));
          code += 1;
          index += 1;
        }
      } else {
        code += u32::from(count);
        table.long[length as usize] = (code << (16 - length), index as i32 - first as i32);
        index += usize::from(count);
      }
      code <<= 1;
    }

    for (bits, (value, &(length, symbol))) in
      (0u32..).zip(table.values.iter_mut().zip(table.lookup.iter()))
    {
      let (length, size) = (u32::from(length), u32::from(symbol & 15));

      if length > 0 && length + size <= LOOKUP_BITS {
        let raw = bits >> (LOOKUP_BITS - length - size) & ((1 << size) - 1);

        *value = (
          extend(raw as i32, size) as i16,
          symbol,
          (length + size) as u8,
        );
      }
    }

    Some(table)
  }

  /// Whether every symbol is at most `limit`.
  pub(super) fn is_within(&self, limit: u8) -> bool {
    self.symbols.iter().all(|&symbol| symbol <= limit)
  }
}

/// The signed value `size` bits stand for, T.81's `EXTEND`.
#[inline(always)]
fn extend(value: i32, size: u32) -> i32 {
  if size == 0 {
    0
  } else if value < 1 << (size - 1) {
    value - (1 << size) + 1
  } else {
    value
  }
}

/// The bits of a scan, up to the next marker.
pub(super) struct BitReader<'a> {
  bytes: &'a [u8],
  position: usize,
  /// The next bits, from the top down, and how many of them the data holds. The rest are zero
  /// or repeat what the next read adds.
  bits: u64,
  available: u32,
  /// Whether a read went past the data.
  pub exhausted: bool,
}

impl<'a> BitReader<'a> {
  pub(super) fn new(bytes: &'a [u8], position: usize) -> Self {
    Self {
      bytes,
      position,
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
    if let Some(chunk) = self
      .bytes
      .get(self.position..)
      .and_then(|rest| rest.first_chunk::<8>())
    {
      let word = u64::from_be_bytes(*chunk);

      // No byte is 0xFF when none of the inverted bytes is zero.
      if (!word).wrapping_sub(0x0101_0101_0101_0101) & word & 0x8080_8080_8080_8080 == 0 {
        let taken = (64 - self.available) / 8;

        self.bits |= word >> self.available;
        self.available += taken * 8;
        self.position += taken as usize;
        return;
      }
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
      let Some(&byte) = self.bytes.get(self.position) else {
        return;
      };

      if byte == 0xFF {
        // A zero after 0xFF makes it data. Anything else is a marker, where the scan stops.
        if self.bytes.get(self.position + 1) != Some(&0) {
          return;
        }
        self.position += 1;
      }
      self.position += 1;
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

  /// [`Self::symbol_and_value`], refilling only when the buffered bits may not hold the whole code.
  #[inline(always)]
  pub(super) fn ac_value(&mut self, table: &HuffmanTable) -> (u8, i32) {
    if self.available >= LOOKUP_BITS {
      let (value, symbol, length) = table.values[(self.bits >> (64 - LOOKUP_BITS)) as usize];
      if length != 0 {
        self.bits <<= length;
        self.available -= u32::from(length);
        return (symbol, value.into());
      }
    }
    self.symbol_and_value(table)
  }

  /// Skips the amplitude bits of a coefficient outside a reduced IDCT.
  #[inline(always)]
  pub(super) fn skip_ac(&mut self, table: &HuffmanTable) -> u8 {
    self.fill();
    let symbol = self.filled_symbol(table);
    self.consume(u32::from(symbol & 15));
    symbol
  }

  /// The next symbol of `table`, or zero for a code it does not have, once the reader is filled.
  #[inline(always)]
  fn filled_symbol(&mut self, table: &HuffmanTable) -> u8 {
    let (length, symbol) = table.lookup[(self.bits >> (64 - LOOKUP_BITS)) as usize];

    if length != 0 {
      self.consume(length.into());
      return symbol;
    }

    self.long_symbol(table)
  }

  #[inline(never)]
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
  #[inline(always)]
  pub(super) fn symbol_and_value(&mut self, table: &HuffmanTable) -> (u8, i32) {
    self.fill();
    let (value, symbol, length) = table.values[(self.bits >> (64 - LOOKUP_BITS)) as usize];

    if length != 0 {
      self.consume(length.into());
      return (symbol, value.into());
    }

    // A code and its value take 32 bits at most, so one fill covers both.
    let symbol = self.filled_symbol(table);
    let size = u32::from(symbol & 15);

    if size == 0 {
      return (symbol, 0);
    }

    let value = (self.bits >> (64 - size)) as i32;

    self.consume(size);
    (symbol, extend(value, size))
  }

  /// Moves past the restart marker that comes next, or returns false when another one does.
  pub(super) fn restart(&mut self) -> bool {
    let mut position = self.position;

    while let Some(rest) = self.bytes.get(position..) {
      match rest {
        [0xFF, 0xD0..=0xD7, ..] => {
          *self = Self::new(self.bytes, position + 2);
          return true;
        }
        [0xFF, 0x00, ..] => position += 2,
        [0xFF, 0xFF, ..] => position += 1,
        [0xFF, ..] | [] => return false,
        _ => position += 1,
      }
    }

    false
  }

  /// Where the data stops, at or before the next marker.
  pub(super) fn position(&self) -> usize {
    self.position
  }
}
