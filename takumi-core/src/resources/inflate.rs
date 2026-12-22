//! Inflates zlib streams held whole in memory, stopping whenever the output is full.
//! <https://www.rfc-editor.org/rfc/rfc1951>

use std::array;

use crate::resources::image_decoder::DecodeFailure::{self, Malformed, TooLarge, Truncated};

/// Bytes past the requested end of output that this writes at most: a literal for each bit read
/// ahead, then the longest match.
pub(crate) const OVERRUN: usize = 64 + 258 + CHUNK;

/// Farthest a match reaches back.
pub(crate) const WINDOW: usize = 32 * 1024;

/// Bytes a match copies at a time.
const CHUNK: usize = 16;

/// Longest code a table holds. A longer one is rare enough to walk bit by bit.
const TABLE_BITS: u32 = 10;

const MAX_CODE_LEN: usize = 15;

/// One literal in an entry. Two literals have twice this.
const LITERAL: u32 = 1 << 4;
const LITERALS: u32 = 3 * LITERAL;

/// The entry ending a block.
const END: u32 = 1 << 6;

/// What each symbol of literals and lengths stands for, as [`Code`] holds it.
const SYMBOLS: [u32; 288] = {
  let mut entries = [0; 288];
  let lengths = measures::<32>(3, 4, 28);
  let mut symbol = 0;

  while symbol < 256 {
    entries[symbol] = (symbol as u32) << 16 | LITERAL;
    symbol += 1;
  }
  entries[256] = END;
  while symbol < 284 {
    entries[symbol + 1] = lengths[symbol - 256];
    symbol += 1;
  }
  entries[285] = 258 << 16;
  entries
};

/// What each symbol of distances stands for.
const DISTANCES: [u32; 32] = measures(1, 2, 30);

/// Entries of `count` symbols that measure from `least` up, one more extra bit every `step`.
const fn measures<const N: usize>(least: u32, step: u32, count: usize) -> [u32; N] {
  let mut entries = [0; N];
  let mut next = least;
  let mut symbol = 0;

  while symbol < count {
    let extra = (symbol as u32 / step).saturating_sub(1);

    entries[symbol] = next << 16 | extra << 8;
    next += 1 << extra;
    symbol += 1;
  }
  entries
}

/// The order a block header lists code length code lengths in.
const LENGTH_ORDER: [u8; 19] = [
  16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

/// A canonical Huffman code. An entry holds the length of its code in the low four bits, then what
/// its symbol stands for: the kind, the number of extra bits from bit 8, and the value from bit 16.
struct Code {
  /// By the next [`TABLE_BITS`] bits, or 0 for a longer code.
  table: [u32; 1 << TABLE_BITS],
  /// How many codes have each length.
  counts: [u16; MAX_CODE_LEN + 1],
  /// Entries without their lengths, ordered by code.
  symbols: [u32; 288],
}

impl Code {
  const fn new() -> Self {
    Self {
      table: [0; 1 << TABLE_BITS],
      counts: [0; MAX_CODE_LEN + 1],
      symbols: [0; 288],
    }
  }

  /// Assigns codes of these `lengths` to `symbols`. Only a lone one-bit code may leave codes unused,
  /// and only where `sparse` allows it, as zlib decides.
  #[cfg_attr(takumi_wasm_release, optimize(speed), inline(never))]
  fn assign(&mut self, lengths: &[u8], symbols: &[u32], sparse: bool) -> Result<(), DecodeFailure> {
    let mut next = [0_u16; MAX_CODE_LEN + 2];

    self.counts = [0; MAX_CODE_LEN + 1];
    for &length in lengths {
      self.counts[usize::from(length & 15)] += 1;
    }
    self.counts[0] = 0;

    let mut unused = 1_i32;

    for (length, &count) in self.counts.iter().enumerate().skip(1) {
      unused = unused * 2 - i32::from(count);
      if unused < 0 {
        return Err(Malformed);
      }
      next[length + 1] = next[length] + count;
    }

    let total = next[MAX_CODE_LEN + 1];

    if unused > 0 && !(sparse && total == self.counts[1]) {
      return Err(Malformed);
    }

    let starts = next;

    for (&length, &symbol) in lengths.iter().zip(symbols) {
      if length > 0 {
        let index = &mut next[usize::from(length)];

        self.symbols[usize::from(*index)] = symbol;
        *index += 1;
      }
    }

    self.table[..2].fill(0);

    let mut code = 0_u32;

    for length in 1..=TABLE_BITS {
      let start = usize::from(starts[length as usize]);

      for &symbol in &self.symbols[start..][..usize::from(self.counts[length as usize])] {
        let reversed = code.reverse_bits() >> (u32::BITS - length);

        self.table[reversed as usize] = symbol | length;
        code += 1;
      }
      code <<= 1;
      // The bits past a code can be any, so what the table holds so far repeats for the next one.
      if length < TABLE_BITS {
        self.table.copy_within(..1 << length, 1 << length);
      }
    }
    Ok(())
  }

  /// The entry `bits` start with, or 0 for a code longer than [`TABLE_BITS`].
  #[inline(always)]
  fn entry(&self, bits: u64) -> u32 {
    self.table[bits as usize & ((1 << TABLE_BITS) - 1)]
  }

  /// Joins the literals of the table with the one after them where both codes fit, which doubles
  /// how many a look at the table gives.
  #[cfg_attr(takumi_wasm_release, optimize(speed), inline(never))]
  fn pair_literals(&mut self) {
    // An entry's second code is at a lower index, which is not joined yet.
    for index in (0..self.table.len()).rev() {
      let first = self.table[index];
      let second = self.table[index >> (first & 15)];
      let length = (first & 15) + (second & 15);

      if first & second & LITERAL != 0 && length <= TABLE_BITS {
        self.table[index] = ((second >> 16) << 24) | (first & 0x00ff_0000) | (2 * LITERAL) | length;
      }
    }
  }

  /// The entry of a code longer than [`TABLE_BITS`].
  #[cold]
  fn long_entry(&self, mut bits: u64) -> Result<u32, DecodeFailure> {
    let (mut code, mut first, mut index) = (0, 0, 0);

    for (length, &count) in self.counts.iter().enumerate().skip(1) {
      let count = u32::from(count);

      code |= (bits & 1) as u32;
      bits >>= 1;
      if code < first + count {
        return Ok(self.symbols[(index + code - first) as usize] | length as u32);
      }
      index += count;
      first = (first + count) << 1;
      code <<= 1;
    }
    Err(Malformed)
  }
}

/// What the next bits of a stream hold.
enum Block {
  Header,
  /// Bytes left of a block stored as they are.
  Stored(usize),
  Coded,
  Done,
}

/// The bits of a stream, read lowest first. Loops keep a copy, which the compiler holds in locals.
#[derive(Clone, Copy)]
struct Bits<'a> {
  input: &'a [u8],
  /// Bytes read into `ahead`, counting the zeros that stand in for input past its end.
  position: usize,
  /// The next 64 bits, `count` of them from bytes before `position`.
  ahead: u64,
  count: u32,
}

impl Bits<'_> {
  /// Reads ahead at least 56 bits, which leaves the low ones as they are.
  #[inline(always)]
  fn refill(&mut self) {
    let next = match self
      .input
      .get(self.position..)
      .and_then(<[u8]>::first_chunk)
    {
      Some(next) => *next,
      None => self.last_bytes(),
    };

    self.ahead |= u64::from_le_bytes(next) << self.count;
    self.position += (63 - self.count as usize) / 8;
    self.count |= 56;
  }

  #[cold]
  fn last_bytes(&self) -> [u8; 8] {
    let mut bytes = [0; 8];

    for (byte, &input) in bytes.iter_mut().zip(self.input.iter().skip(self.position)) {
      *byte = input;
    }
    bytes
  }

  #[inline(always)]
  fn take(&mut self, count: u32) -> usize {
    let bits = self.ahead & ((1 << count) - 1);

    self.ahead >>= count;
    self.count = self.count.wrapping_sub(count);
    bits as usize
  }

  /// Takes the code of `entry` with its extra bits, and returns its value with them added.
  #[inline(always)]
  fn value(&mut self, entry: u32) -> usize {
    self.take(entry & 15);
    (entry >> 16) as usize + self.take(entry >> 8 & 15)
  }

  /// Whether input ends before the bits read ahead.
  #[inline(always)]
  fn is_past_input(&self) -> bool {
    self.position > self.input.len()
  }

  /// Whether bits past the end of input were taken.
  #[inline(always)]
  fn has_overrun(&self) -> bool {
    self.is_past_input() && self.position * 8 - self.count as usize > self.input.len() * 8
  }

  /// Drops the bits read ahead, so the input goes on at its next whole byte.
  fn align(&mut self) -> Result<(), DecodeFailure> {
    if self.has_overrun() {
      return Err(Truncated);
    }
    self.position -= self.count as usize / 8;
    self.ahead = 0;
    self.count = 0;
    Ok(())
  }
}

/// A zlib stream being inflated. <https://www.rfc-editor.org/rfc/rfc1950>
pub(crate) struct Inflater<'a> {
  bits: Bits<'a>,
  block: Block,
  is_last: bool,
  symbols: Code,
  distances: Code,
}

impl<'a> Inflater<'a> {
  pub(crate) fn new(input: &'a [u8]) -> Result<Self, DecodeFailure> {
    let &[method, flags, ..] = input else {
      return Err(Truncated);
    };

    if method & 0x0f != 8
      || method >> 4 > 7
      || flags & 0x20 != 0
      || !u16::from_be_bytes([method, flags]).is_multiple_of(31)
    {
      return Err(Malformed);
    }

    Ok(Self {
      bits: Bits {
        input,
        position: 2,
        ahead: 0,
        count: 0,
      },
      block: Block::Header,
      is_last: false,
      symbols: Code::new(),
      distances: Code::new(),
    })
  }

  /// Inflates into `output` from `at` until past `end` or the end of the stream, and returns where
  /// the data ends. `output` holds [`OVERRUN`] bytes past `end`, and before `at`, the last
  /// [`WINDOW`] bytes inflated.
  pub(crate) fn inflate(
    &mut self,
    output: &mut [u8],
    mut at: usize,
    end: usize,
  ) -> Result<usize, DecodeFailure> {
    while at < end && !matches!(self.block, Block::Done) {
      let step = match self.block {
        Block::Stored(left) => self.stored(output, &mut at, end, left),
        Block::Coded => self.coded(output, &mut at, end),
        Block::Header | Block::Done => self.header(),
      };

      // Zeros stand in for the input that is missing, so whatever went wrong follows from them.
      if self.bits.has_overrun() || (step.is_err() && self.bits.is_past_input()) {
        return Err(Truncated);
      }
      step?;
    }
    Ok(at)
  }

  /// Checks `output`, everything inflated, against the checksum after the stream.
  fn verify(&mut self, output: &[u8]) -> Result<(), DecodeFailure> {
    self.bits.align()?;

    let checksum = self.bits.input[self.bits.position..]
      .first_chunk()
      .ok_or(Truncated)?;

    if *checksum == adler32(output).to_be_bytes() {
      Ok(())
    } else {
      Err(Malformed)
    }
  }

  fn finish_block(&mut self) {
    self.block = if self.is_last {
      Block::Done
    } else {
      Block::Header
    };
  }

  fn header(&mut self) -> Result<(), DecodeFailure> {
    self.bits.refill();
    self.is_last = self.bits.take(1) == 1;

    match self.bits.take(2) {
      0 => {
        self.bits.align()?;

        let &[len, inverse] = self.bits.input[self.bits.position..]
          .as_chunks()
          .0
          .first_chunk()
          .ok_or(Truncated)?;

        if len != inverse.map(|byte: u8| !byte) {
          return Err(Malformed);
        }
        self.bits.position += 4;
        self.block = Block::Stored(usize::from(u16::from_le_bytes(len)));
      }
      1 => {
        let mut lengths = [8; 288];

        lengths[144..256].fill(9);
        lengths[256..280].fill(7);
        self.symbols.assign(&lengths, &SYMBOLS, false)?;
        self.distances.assign(&[5; 32], &DISTANCES, false)?;
        self.symbols.pair_literals();
        self.block = Block::Coded;
      }
      2 => self.code_lengths()?,
      _ => return Err(Malformed),
    }
    Ok(())
  }

  /// Reads the codes a block of its own ones starts with.
  fn code_lengths(&mut self) -> Result<(), DecodeFailure> {
    let symbols = self.bits.take(5) + 257;
    let total = symbols + self.bits.take(5) + 1;
    let listed = self.bits.take(4) + 4;
    let mut lengths = [0; 19];

    self.bits.refill();
    for &symbol in &LENGTH_ORDER[..listed] {
      if self.bits.count < 3 {
        self.bits.refill();
      }
      lengths[usize::from(symbol)] = self.bits.take(3) as u8;
    }
    self.symbols.assign(
      &lengths,
      &array::from_fn::<_, 19, _>(|symbol| (symbol as u32) << 16),
      false,
    )?;

    let mut lengths = [0; 286 + 32];
    let mut at = 0;

    if symbols > 286 {
      return Err(Malformed);
    }
    while at < total {
      self.bits.refill();

      let (length, repeat) = match self.bits.value(self.symbols.entry(self.bits.ahead)) {
        16 if at > 0 => (lengths[at - 1], 3 + self.bits.take(2)),
        16 => return Err(Malformed),
        17 => (0, 3 + self.bits.take(3)),
        18 => (0, 11 + self.bits.take(7)),
        length => (length as u8, 1),
      };

      lengths[..total]
        .get_mut(at..at + repeat)
        .ok_or(Malformed)?
        .fill(length);
      at += repeat;
    }

    if lengths[256] == 0 {
      return Err(Malformed);
    }
    self.symbols.assign(&lengths[..symbols], &SYMBOLS, true)?;
    self.symbols.pair_literals();
    self
      .distances
      .assign(&lengths[symbols..total], &DISTANCES, true)?;
    self.block = Block::Coded;
    Ok(())
  }

  fn stored(
    &mut self,
    output: &mut [u8],
    at: &mut usize,
    end: usize,
    left: usize,
  ) -> Result<(), DecodeFailure> {
    let input = &self.bits.input[self.bits.position..];
    let len = left.min(end - *at).min(input.len());

    output[*at..][..len].copy_from_slice(&input[..len]);
    *at += len;
    self.bits.position += len;
    self.block = Block::Stored(left - len);
    if len == left {
      self.finish_block();
    } else if len == input.len() {
      return Err(Truncated);
    }
    Ok(())
  }

  #[cfg_attr(takumi_wasm_release, optimize(speed), inline(never))]
  fn coded(&mut self, output: &mut [u8], at: &mut usize, end: usize) -> Result<(), DecodeFailure> {
    let mut bits = self.bits;
    let mut to = *at;
    let ends = coded(
      (&self.symbols, &self.distances),
      &mut bits,
      output,
      &mut to,
      end,
    );

    self.bits = bits;
    *at = to;
    if ends? {
      self.finish_block();
    }
    Ok(())
  }
}

/// Inflates a coded block until past `end` or the end of the block, and returns whether it ended.
#[inline(always)]
fn coded(
  (symbols, distances): (&Code, &Code),
  bits: &mut Bits<'_>,
  output: &mut [u8],
  at: &mut usize,
  end: usize,
) -> Result<bool, DecodeFailure> {
  bits.refill();

  let mut entry = symbols.entry(bits.ahead);

  while *at < end {
    while entry & LITERALS != 0 && bits.count >= 2 * TABLE_BITS {
      output[*at..][..2].copy_from_slice(&((entry >> 16) as u16).to_le_bytes());
      *at += ((entry / LITERAL) & 3) as usize;
      bits.take(entry & 15);
      entry = symbols.entry(bits.ahead);
    }
    if bits.has_overrun() {
      return Err(Truncated);
    }
    // A match takes at most 48 bits.
    if bits.count < 48 {
      bits.refill();
    }
    if entry & LITERALS != 0 {
      continue;
    }
    if entry == 0 {
      entry = symbols.long_entry(bits.ahead)?;
      if entry & LITERALS != 0 {
        output[*at] = bits.value(entry) as u8;
        *at += 1;
        entry = symbols.entry(bits.ahead);
        continue;
      }
    }

    let len = bits.value(entry);

    if entry & END != 0 {
      return Ok(true);
    }

    let distance = match distances.entry(bits.ahead) {
      0 => distances.long_entry(bits.ahead)?,
      entry => entry,
    };
    let distance = bits.value(distance);

    bits.refill();
    entry = symbols.entry(bits.ahead);
    // The symbols that stand for nothing give 0.
    if len == 0 || distance == 0 || distance > *at {
      return Err(Malformed);
    }
    repeat(output, *at, distance, len);
    *at += len;
  }
  Ok(false)
}

/// Inflates the zlib stream `input` into the first `len` bytes of `output`, which it has to fill
/// exactly. Past them, `output` has room for [`OVERRUN`] bytes and one more.
#[cfg(feature = "woff")]
pub(crate) fn inflate_exact(
  input: &[u8],
  output: &mut [u8],
  len: usize,
) -> Result<(), DecodeFailure> {
  let mut inflater = Inflater::new(input)?;

  if inflater.inflate(output, 0, len + 1)? != len {
    return Err(Malformed);
  }
  inflater.verify(&output[..len])
}

/// Inflates the zlib stream `input` to at most `max` bytes.
#[cfg(feature = "png")]
pub(crate) fn inflate_to_vec(input: &[u8], max: usize) -> Result<Vec<u8>, DecodeFailure> {
  let mut inflater = Inflater::new(input)?;
  let mut output = Vec::new();
  let mut len = 0;

  while !matches!(inflater.block, Block::Done) {
    let end = (len + WINDOW).next_power_of_two().min(max + 1);

    output.resize(end + OVERRUN, 0);
    len = inflater.inflate(&mut output, len, end)?;
    if len > max {
      return Err(TooLarge);
    }
  }
  output.truncate(len);
  inflater.verify(&output)?;
  Ok(output)
}

/// The checksum a zlib stream ends with. <https://www.rfc-editor.org/rfc/rfc1950#section-9>
fn adler32(data: &[u8]) -> u32 {
  const MODULUS: u32 = 65521;
  let (mut low, mut high) = (1, 0);

  // The most bytes whose sums fit in 32 bits.
  for data in data.chunks(5552) {
    for &byte in data {
      low += u32::from(byte);
      high += low;
    }
    low %= MODULUS;
    high %= MODULUS;
  }
  high << 16 | low
}

/// Repeats the `distance` bytes before `at` for `len` bytes, and up to [`CHUNK`] more.
#[inline(always)]
fn repeat(output: &mut [u8], at: usize, distance: usize, len: usize) {
  let output = &mut output[at - distance..at + len + CHUNK];
  let mut from = 0;
  let mut to = distance;

  if distance == 1 {
    let byte = output[0];

    output[1..=len].fill(byte);
    return;
  }
  if distance < CHUNK {
    for index in 0..CHUNK {
      output[distance + index] = output[index];
    }
    // What is written so far repeats every `distance` bytes, so any multiple of it does.
    to += CHUNK;
    from = to - distance * CHUNK.div_ceil(distance);
  }
  while to < distance + len {
    let chunk: [u8; CHUNK] = output[from..from + CHUNK].try_into().unwrap_or_default();

    output[to..to + CHUNK].copy_from_slice(&chunk);
    from += CHUNK;
    to += CHUNK;
  }
}

#[cfg(all(test, feature = "png"))]
mod tests {
  use std::io::Write;

  use flate2::{Compression, write::ZlibEncoder};

  use super::{DecodeFailure, inflate_to_vec};

  fn deflate(data: &[u8], level: u32) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::new(level));

    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
  }

  /// Runs at every short distance, then text, then noise, which deflate codes in different ways.
  fn data() -> Vec<u8> {
    let mut data = Vec::new();

    for distance in 1..40 {
      data.extend((0..distance).cycle().take(300));
    }
    data.extend(b"takumi draws ".repeat(9000));
    data.extend((0..90_000_u32).map(|index| (index.wrapping_mul(2_654_435_761) >> 13) as u8));
    data
  }

  #[test]
  fn every_level_inflates_to_its_data() {
    let data = data();

    for level in 0..=9 {
      assert!(inflate_to_vec(&deflate(&data, level), data.len()).unwrap() == data);
    }
    assert_eq!(inflate_to_vec(&deflate(&[], 6), 0), Ok(Vec::new()));
  }

  #[test]
  fn a_stream_cut_short_or_altered_is_an_error() {
    let data = &data()[..9000];

    for level in [0, 6] {
      let mut stream = deflate(data, level);

      for len in 0..stream.len() {
        assert_eq!(
          inflate_to_vec(&stream[..len], data.len()),
          Err(DecodeFailure::Truncated),
          "{len}"
        );
      }
      *stream.last_mut().unwrap() ^= 1;
      assert_eq!(
        inflate_to_vec(&stream, data.len()),
        Err(DecodeFailure::Malformed)
      );
    }
  }

  #[test]
  fn data_past_the_limit_is_too_large() {
    let data = vec![0; 1 << 17];

    for level in [0, 9] {
      let stream = deflate(&data, level);

      for max in [1 << 10, data.len() - 1] {
        assert_eq!(inflate_to_vec(&stream, max), Err(DecodeFailure::TooLarge));
      }
      assert_eq!(inflate_to_vec(&stream, data.len()), Ok(data.clone()));
    }
  }
}
