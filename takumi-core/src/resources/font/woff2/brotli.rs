//! Decodes the [Brotli](https://www.rfc-editor.org/rfc/rfc7932) stream of a WOFF2 file, whose decoded
//! length is known. The numbers in comments are the RFC's sections.

use std::mem::replace;

/// Lists of the RFC, one after another: the dictionary's words by length (appendix A), what goes around
/// a word, each up to the next `\0`, the transforms as the start of a prefix, a change and the start of a
/// suffix (appendix B), and what the last byte and the one before it add to a literal's context in each
/// mode (7.1).
static LISTS: &[u8; 125_403] = include_bytes!("brotli.bin");
const AFFIXES: usize = 122_784;
const TRANSFORMS: usize = AFFIXES + 208;
const CONTEXTS: usize = TRANSFORMS + 3 * 121;

/// The bits of a word's index for each word length.
const WORD_BITS: [u8; 25] = [
  0, 0, 0, 0, 10, 10, 11, 11, 10, 10, 10, 10, 10, 9, 9, 8, 7, 7, 8, 7, 7, 6, 6, 5, 5,
];
/// The extra bits of the codes for a block's length (6), the literals a command inserts and the bytes it
/// copies (5). The bases of the codes follow one another.
const BLOCK_BITS: [u8; 26] = [
  2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 6, 6, 7, 8, 9, 10, 11, 12, 13, 24,
];
const INSERT_BITS: [u8; 24] = [
  0, 0, 0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 7, 8, 9, 10, 12, 14, 24,
];
const COPY_BITS: [u8; 24] = [
  0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 7, 8, 9, 10, 24,
];
/// The first insert code and copy code of every 64 commands, over 8.
const COMMAND_CELLS: [u8; 11] = [
  0x00, 0x01, 0x00, 0x01, 0x10, 0x11, 0x02, 0x20, 0x12, 0x21, 0x22,
];
/// The order code lengths come in, and by their next four bits, what they are and how many bits that
/// took (3.5).
const LENGTH_ORDER: [u8; 18] = [1, 2, 3, 4, 0, 5, 17, 6, 16, 7, 8, 9, 10, 11, 12, 13, 14, 15];
const LENGTH_CODES: [u8; 16] = [0, 4, 3, 2, 0, 4, 3, 1, 0, 4, 3, 2, 0, 4, 3, 5];
const LENGTH_CODE_BITS: [u8; 16] = [2, 2, 2, 3, 2, 2, 2, 4, 2, 2, 2, 3, 2, 2, 2, 4];

const LONGEST_CODE: usize = 15;
/// The bits that index the first table of a code.
const ROOT: u32 = 8;
/// The same for the code of code lengths, whose longest code this is.
const LENGTH_ROOT: u32 = 5;
/// Marks an entry that leads to another table.
const FURTHER: u32 = 1 << 7;

/// The base of a code, and its extra bits.
type Extra = (u32, u8);

/// Decodes `input`, `None` when it is damaged or longer than `length` bytes.
pub(super) fn decompress(input: &[u8], length: usize) -> Option<Vec<u8>> {
  let mut bits = Bits::new(input);
  let mut out = vec![0; length];
  let mut at = 0;
  let mut recent = [16, 15, 11, 4];
  let commands = commands();
  // 9.1
  let window = match bits.take(1) {
    0 => 16,
    _ => match bits.take(3) {
      0 => match bits.take(3) {
        0 => 17,
        1 => return None,
        more => 8 + more,
      },
      more => 17 + more,
    },
  };
  let window = (1 << window) - 16;

  // 9.2
  loop {
    let is_last = bits.take(1) == 1;
    if is_last && bits.take(1) == 1 {
      break;
    }
    let nibbles = 4 + bits.take(2);

    if nibbles == 7 {
      let is_reserved = bits.take(1) == 1;
      let bytes = bits.take(2);
      let skipped = bits.take(8 * bytes) as usize;

      if is_reserved || bytes > 1 && skipped >> (8 * (bytes - 1)) == 0 {
        return None;
      }
      bits.bytes(if bytes == 0 { 0 } else { skipped + 1 })?;
    } else {
      let size = bits.take(4 * nibbles) as usize;
      let end = at + size + 1;

      if nibbles > 4 && size >> (4 * (nibbles - 1)) == 0 || end > length {
        return None;
      }
      if !is_last && bits.take(1) == 1 {
        out[at..end].copy_from_slice(bits.bytes(end - at)?);
      } else {
        let mut block = Block::read(&mut bits)?;
        let mut run = |at| {
          block.run(
            &mut bits,
            &mut out[..end],
            at,
            window,
            &commands,
            &mut recent,
          )
        };

        // Called from two places, since wasm-opt puts a function with one caller into it.
        at = run(at)?;
        while at < end {
          at = run(at)?;
        }
      }
      at = end;
    }
    if is_last || bits.is_past_end() {
      break;
    }
  }

  out.truncate(at);
  // What is left of the last byte is zero.
  (bits.take(bits.count % 8) == 0 && !bits.is_past_end()).then_some(out)
}

/// The input as bits, lowest first, with zeros after its end.
struct Bits<'a> {
  whole: &'a [u8],
  /// What is not held yet.
  rest: &'a [u8],
  held: u64,
  count: u32,
  /// Zero bytes held after the end.
  zeros: usize,
}

impl<'a> Bits<'a> {
  fn new(input: &'a [u8]) -> Self {
    Self {
      whole: input,
      rest: input,
      held: 0,
      count: 0,
      zeros: 0,
    }
  }

  /// Holds 56 bits at least.
  #[inline(always)]
  fn fill(&mut self) {
    if let Some(next) = self.rest.first_chunk() {
      self.held |= u64::from_le_bytes(*next) << self.count;
      self.rest = &self.rest[(63 - self.count) as usize / 8..];
      self.count |= 56;
    } else {
      self.fill_last();
    }
  }

  #[cold]
  #[inline(never)]
  fn fill_last(&mut self) {
    while self.count < 56 {
      if let Some((byte, rest)) = self.rest.split_first() {
        self.held |= u64::from(*byte) << self.count;
        self.rest = rest;
      } else {
        self.zeros += 1;
      }
      self.count += 8;
    }
  }

  #[inline(always)]
  fn skip(&mut self, count: u32) {
    self.held >>= count;
    self.count -= count;
  }

  /// The next `count` bits, 24 at most.
  #[inline(always)]
  fn take(&mut self, count: u32) -> u32 {
    if self.count < count {
      self.fill();
    }
    self.next_bits(count)
  }

  /// The next `count` bits, which are held.
  #[inline(always)]
  fn next_bits(&mut self, count: u32) -> u32 {
    let bits = self.held as u32 & ((1 << count) - 1);

    self.skip(count);
    bits
  }

  /// What a code stands for with the extra bits that follow it.
  #[inline(always)]
  fn extra(&mut self, (base, extra): Extra) -> usize {
    (base + self.take(extra.into())) as usize
  }

  /// How many bytes of the input are taken, a begun one included.
  fn taken(&self) -> usize {
    self.whole.len() - self.rest.len() + self.zeros - self.count as usize / 8
  }

  /// The next `count` whole bytes, after bits that have to be zero.
  fn bytes(&mut self, count: usize) -> Option<&'a [u8]> {
    if self.take(self.count % 8) != 0 {
      return None;
    }
    let (bytes, rest) = self.whole.get(self.taken()..)?.split_at_checked(count)?;

    *self = Self::new(rest);
    Some(bytes)
  }

  fn is_past_end(&self) -> bool {
    self.taken() > self.whole.len()
  }
}

/// The base of each code with its extra bits, the first one `base`.
fn bases<const N: usize>(mut base: u32, extra: &[u8; N]) -> [Extra; N] {
  extra.map(|extra| {
    let next = base + (1 << extra);

    (replace(&mut base, next), extra)
  })
}

/// For each command, what it inserts and what it copies.
fn commands() -> [[Extra; 2]; 704] {
  let (inserts, copies) = (bases(0, &INSERT_BITS), bases(2, &COPY_BITS));

  std::array::from_fn(|command| {
    let cell = usize::from(COMMAND_CELLS[command / 64]);

    [
      inserts[cell / 16 * 8 + command / 8 % 8],
      copies[cell % 16 * 8 + command % 8],
    ]
  })
}

/// Prefix codes (3.2) in one list. An entry holds a symbol over the bits its code has left, or the
/// place of a further table over the bits that index it.
#[derive(Default)]
struct Codes {
  entries: Vec<u32>,
  /// Where the first table of each code starts.
  starts: Vec<u32>,
}

impl Codes {
  /// Reads `count` codes of `symbols` symbols.
  fn read(bits: &mut Bits<'_>, count: usize, symbols: usize) -> Option<Self> {
    let mut codes = Self::default();
    let mut lengths = vec![0; symbols];

    codes.entries.reserve(count << (ROOT + 1));
    for _ in 0..count {
      lengths.fill(0);
      read_lengths(bits, &mut lengths)?;
      codes.add(&lengths, ROOT);
    }
    Some(codes)
  }

  /// Adds a code of these lengths, which either fill the code space or are of one symbol.
  #[inline(never)]
  #[optimize(speed)]
  fn add(&mut self, lengths: &[u8], root: u32) {
    let start = self.entries.len();
    let mut ends = [0_usize; LONGEST_CODE + 2];

    self.starts.push(start as u32);
    for &length in lengths {
      ends[usize::from(length) + 1] += usize::from(length > 0);
    }
    let longest = ends.iter().rposition(|count| *count > 0).unwrap_or(1) as u32 - 1;
    for length in 1..ends.len() {
      ends[length] += ends[length - 1];
    }
    let mut sorted = vec![(0, 0); ends[LONGEST_CODE + 1]];
    for (symbol, &length) in (0..).zip(lengths).filter(|(_, length)| **length > 0) {
      sorted[ends[usize::from(length)]] = (symbol << 8, u32::from(length));
      ends[usize::from(length)] += 1;
    }

    if let [(symbol, _)] = sorted[..] {
      self.entries.resize(start + (1 << root), symbol);
      return;
    }
    self.entries.resize(start + (1 << root), 0);
    // Codes count up from their first bit, which comes first in the stream.
    let mut code = 0_u32;
    for (symbol, length) in sorted {
      let place = code.reverse_bits() as usize;
      // The last code overflows to 0.
      code = code.wrapping_add(1 << (32 - length));

      if length <= root {
        for place in (place..1 << root).step_by(1 << length) {
          self.entries[start + place] = symbol | length;
        }
        continue;
      }
      let (first, further) = (start + place % (1 << root), longest - root);
      if self.entries[first] == 0 {
        self.entries[first] = (self.entries.len() as u32) << 8 | FURTHER | further;
        self.entries.resize(self.entries.len() + (1 << further), 0);
      }
      let table = (self.entries[first] >> 8) as usize;
      for place in (place >> root..1 << further).step_by(1 << (length - root)) {
        self.entries[table + place] = symbol | (length - root);
      }
    }
  }

  /// Decodes a symbol of the code whose first table starts at `start` and takes `ROOT` bits.
  #[inline(always)]
  fn symbol<const ROOT: u32>(&self, bits: &mut Bits<'_>, start: u32) -> usize {
    if bits.count < LONGEST_CODE as u32 {
      bits.fill();
    }
    let mut entry = self.entries[start as usize + bits.held as usize % (1 << ROOT)];

    if entry & FURTHER != 0 {
      bits.skip(ROOT);
      entry = self.entries[(entry >> 8) as usize + bits.held as usize % (1 << (entry & 15))];
    }
    bits.skip(entry & 15);
    (entry >> 8) as usize
  }
}

/// Reads the lengths of a prefix code.
#[inline(never)]
#[optimize(speed)]
fn read_lengths(bits: &mut Bits<'_>, lengths: &mut [u8]) -> Option<()> {
  let skipped = bits.take(2) as usize;

  // 3.4
  if skipped == 1 {
    let count = bits.take(2) as usize + 1;
    let mut symbols = [0; 4];

    for symbol in &mut symbols[..count] {
      *symbol = bits.take((lengths.len() - 1).ilog2() + 1) as usize;
    }
    let of_symbols: &[u8] = match count {
      1 => &[1],
      2 => &[1, 1],
      3 => &[1, 2, 2],
      _ if bits.take(1) == 0 => &[2; 4],
      _ => &[1, 2, 3, 3],
    };
    for (symbol, length) in symbols.into_iter().zip(of_symbols) {
      // A symbol may not occur twice.
      *lengths.get_mut(symbol).filter(|place| **place == 0)? = *length;
    }
    return Some(());
  }

  // 3.5
  let mut of_lengths = [0; 18];
  let mut room = 32_i32;
  for &symbol in &LENGTH_ORDER[skipped..] {
    if room <= 0 {
      break;
    }
    bits.fill();
    let next = bits.held as usize % 16;

    bits.skip(LENGTH_CODE_BITS[next].into());
    of_lengths[usize::from(symbol)] = LENGTH_CODES[next];
    room -= (32 >> LENGTH_CODES[next]) & 31;
  }
  if room != 0 && of_lengths.iter().filter(|length| **length > 0).count() != 1 {
    return None;
  }
  let mut code = Codes::default();
  code.add(&of_lengths, LENGTH_ROOT);

  let mut room = 1_i32 << LONGEST_CODE;
  let (mut at, mut previous) = (0, 8);
  // The length that is repeated, and how often so far.
  let mut run = (0, 0);
  while at < lengths.len() && room > 0 {
    let symbol = code.symbol::<LENGTH_ROOT>(bits, 0);
    let (length, repeats) = if symbol < 16 {
      run.1 = 0;
      (symbol as u8, 1)
    } else {
      let length = if symbol == 16 { previous } else { 0 };
      let extra = symbol as u32 - 14;
      let before = if run.0 == length { run.1 } else { 0 };
      let total = ((before.max(2) - 2) << extra) + bits.take(extra) as usize + 3;

      run = (length, total);
      (length, total - before)
    };

    lengths.get_mut(at..at + repeats)?.fill(length);
    at += repeats;
    if length > 0 {
      previous = length;
      room -= (repeats as i32) << (LONGEST_CODE - usize::from(length));
    }
  }
  (room == 0).then_some(())
}

/// The types of the blocks of literals, commands or distances, and where they change (6).
struct Switch {
  types: usize,
  codes: Codes,
  lengths: Codes,
  current: usize,
  previous: usize,
  /// How many symbols the current block still has.
  left: usize,
}

impl Switch {
  fn read(bits: &mut Bits<'_>) -> Option<Self> {
    let types = read_count(bits);
    let mut switch = Self {
      types,
      codes: Codes::default(),
      lengths: Codes::default(),
      current: 0,
      previous: 1,
      left: usize::MAX,
    };

    if types > 1 {
      switch.codes = Codes::read(bits, 1, types + 2)?;
      switch.lengths = Codes::read(bits, 1, BLOCK_BITS.len())?;
      switch.left = switch.length(bits);
    }
    Some(switch)
  }

  fn length(&self, bits: &mut Bits<'_>) -> usize {
    let code = self.lengths.symbol::<ROOT>(bits, 0);

    bits.extra(bases(1, &BLOCK_BITS)[code])
  }

  /// Begins another block when this one is over, and returns whether it was.
  #[inline(always)]
  fn check(&mut self, bits: &mut Bits<'_>) -> bool {
    let is_over = self.left == 0;

    if is_over {
      self.change(bits);
    }
    is_over
  }

  #[cold]
  #[inline(never)]
  fn change(&mut self, bits: &mut Bits<'_>) {
    let next = match self.codes.symbol::<ROOT>(bits, 0) {
      0 => self.previous,
      1 => (self.current + 1) % self.types,
      code => code - 2,
    };

    self.previous = replace(&mut self.current, next);
    self.left = self.length(bits);
  }
}

/// A number from 1 to 256.
fn read_count(bits: &mut Bits<'_>) -> usize {
  if bits.take(1) == 0 {
    return 1;
  }
  let extra = bits.take(3);

  (1 << extra) + bits.take(extra) as usize + 1
}

/// Reads how many codes there are and which one each of `length` contexts has (7.3).
fn read_context_map(bits: &mut Bits<'_>, length: usize) -> Option<(usize, Vec<u8>)> {
  let codes = read_count(bits);
  let mut map = vec![0; length];
  if codes == 1 {
    return Some((codes, map));
  }

  let runs = if bits.take(1) == 1 {
    bits.take(4) as usize + 1
  } else {
    0
  };
  let code = Codes::read(bits, 1, codes + runs)?;
  let mut at = 0;
  while at < length {
    let symbol = code.symbol::<ROOT>(bits, 0);

    if (1..=runs).contains(&symbol) {
      at += (1 << symbol) + bits.take(symbol as u32) as usize;
    } else {
      map[at] = symbol.saturating_sub(runs) as u8;
      at += 1;
    }
  }
  if bits.take(1) == 1 {
    // The map holds places in a list that each use moves to the front.
    let mut recent: Vec<u8> = (0..=255).collect();

    for value in &mut map {
      let place = usize::from(*value);

      *value = recent[place];
      recent[..=place].rotate_right(1);
    }
  }
  (at == length).then_some((codes, map))
}

/// A meta-block's header (9.2).
struct Block {
  literals: Switch,
  commands: Switch,
  distances: Switch,
  postfix: u32,
  direct: usize,
  /// The context mode of each type of literal block.
  modes: Vec<usize>,
  literal_codes: Codes,
  command_codes: Codes,
  distance_codes: Codes,
  /// Where the code of each context starts, 64 for each type of literal block and 4 for each type of
  /// distance block.
  literal_starts: Vec<u32>,
  distance_starts: Vec<u32>,
}

impl Block {
  fn read(bits: &mut Bits<'_>) -> Option<Self> {
    let [literals, commands, distances] = [
      Switch::read(bits)?,
      Switch::read(bits)?,
      Switch::read(bits)?,
    ];
    let postfix = bits.take(2);
    let direct = (bits.take(4) << postfix) as usize;
    let modes = (0..literals.types).map(|_| bits.take(2) as usize).collect();
    let (literal_count, literal_map) = read_context_map(bits, 64 * literals.types)?;
    let (distance_count, distance_map) = read_context_map(bits, 4 * distances.types)?;
    let literal_codes = Codes::read(bits, literal_count, 256)?;
    let command_codes = Codes::read(bits, commands.types, 704)?;
    let distance_codes = Codes::read(bits, distance_count, 16 + direct + (48 << postfix))?;
    let starts = |map: Vec<u8>, codes: &Codes| -> Option<Vec<u32>> {
      let start = |code| codes.starts.get(usize::from(code)).copied();

      map.into_iter().map(start).collect()
    };

    Some(Self {
      literal_starts: starts(literal_map, &literal_codes)?,
      distance_starts: starts(distance_map, &distance_codes)?,
      literals,
      commands,
      distances,
      postfix,
      direct,
      modes,
      literal_codes,
      command_codes,
      distance_codes,
    })
  }

  /// The code of each context in the current block of literals, and the contexts' list.
  fn literal_block(&self) -> Option<([u32; 64], &'static [u8; 512])> {
    let block = self.literals.current;
    let starts = self.literal_starts.get(64 * block..)?.first_chunk()?;

    Some((
      *starts,
      LISTS[CONTEXTS + 512 * self.modes[block]..].first_chunk()?,
    ))
  }

  /// Runs commands (10) that fill `out` from `at` on, and returns how far they came. `recent` holds the
  /// last four distances, the latest last.
  ///
  /// It stops now and then, since V8 changes to its optimized code only where a function is called.
  #[inline(never)]
  #[optimize(speed)]
  fn run(
    &mut self,
    bits: &mut Bits<'_>,
    out: &mut [u8],
    mut at: usize,
    window: usize,
    commands: &[[Extra; 2]; 704],
    recent: &mut [usize; 4],
  ) -> Option<usize> {
    let mut command_start = *self.command_codes.starts.get(self.commands.current)?;
    let (mut starts, mut context) = self.literal_block()?;

    for _ in 0..1 << 12 {
      if self.commands.check(bits) {
        command_start = *self.command_codes.starts.get(self.commands.current)?;
      }
      self.commands.left -= 1;
      let command = self.command_codes.symbol::<ROOT>(bits, command_start);
      let [insert, copy] = commands[command];
      // 48 bits at most.
      bits.fill();
      let mut inserted = insert.0 as usize + bits.next_bits(insert.1.into()) as usize;
      let copied = copy.0 as usize + bits.next_bits(copy.1.into()) as usize;

      if inserted > out.len() - at {
        return None;
      }
      let mut last = match &out[..at] {
        [.., before, last] => [usize::from(*last), usize::from(*before)],
        [last] => [usize::from(*last), 0],
        [] => [0; 2],
      };
      while inserted > 0 {
        if self.literals.check(bits) {
          (starts, context) = self.literal_block()?;
        }
        let run = inserted.min(self.literals.left);

        let (near, far) = (context.first_chunk::<256>()?, context.last_chunk::<256>()?);
        for byte in &mut out[at..at + run] {
          let class = near[last[0] % 256] | far[last[1] % 256];
          let literal = self
            .literal_codes
            .symbol::<ROOT>(bits, starts[usize::from(class) % 64])
            % 256;

          *byte = literal as u8;
          last = [literal, last[0]];
        }
        self.literals.left -= run;
        inserted -= run;
        at += run;
      }
      if at == out.len() {
        break;
      }

      // The first two cells of commands repeat the last distance.
      let mut code = 0;
      if command >= 128 {
        self.distances.check(bits);
        self.distances.left -= 1;
        let start = self
          .distance_starts
          .get(4 * self.distances.current + copied.min(5) - 2)?;

        code = self.distance_codes.symbol::<ROOT>(bits, *start);
      }
      // 4
      let distance = match code {
        0..4 => recent[3 - code],
        4..10 => nudged(recent[3], code - 4)?,
        10..16 => nudged(recent[2], code - 10)?,
        _ if code < 16 + self.direct => code - 15,
        _ => {
          let code = code - 16 - self.direct;
          let (high, low) = (code >> self.postfix, code % (1 << self.postfix));
          let extra = 1 + high as u32 / 2;
          let high = ((2 + high % 2) << extra) - 4 + bits.take(extra) as usize;

          (high << self.postfix) + low + self.direct + 1
        }
      };

      let farthest = window.min(at);
      if distance > farthest {
        let word = write_word(&mut out[at..], copied, distance - farthest - 1)?;

        // Every command adds to `out` or takes from the input, where the bits of its distance are.
        if word == 0 && bits.is_past_end() {
          return None;
        }
        at += word;
      } else {
        if code != 0 {
          *recent = [recent[1], recent[2], recent[3], distance];
        }
        if copied > out.len() - at {
          return None;
        }
        repeat(&mut out[at - distance..], distance, copied);
        at += copied;
      }
      if at == out.len() {
        break;
      }
    }
    Some(at)
  }
}

/// `distance` less 1, more 1, less 2 and so on, by `index`.
fn nudged(distance: usize, index: usize) -> Option<usize> {
  let by = index / 2 + 1;

  if index % 2 == 0 {
    distance.checked_sub(by).filter(|distance| *distance > 0)
  } else {
    Some(distance + by)
  }
}

/// Copies the `length` bytes from the start of `bytes` to `distance` after it. They may reach into what
/// this writes.
#[inline(always)]
fn repeat(bytes: &mut [u8], distance: usize, length: usize) {
  const CHUNK: usize = 16;

  if distance >= CHUNK && distance + length + CHUNK <= bytes.len() {
    // Most copies are short. One that runs over is written over by what follows.
    let mut done = 0;

    while done < length {
      if let Some(chunk) = bytes[done..].first_chunk::<CHUNK>().copied() {
        bytes[distance + done..][..CHUNK].copy_from_slice(&chunk);
      }
      done += CHUNK;
    }
    return;
  }

  let mut done = 0;
  while done < length {
    // Every round has twice as much to copy from.
    let part = (length - done).min(distance + done);

    bytes.copy_within(..part, distance + done);
    done += part;
  }
}

/// Writes the dictionary word of `length` bytes that `id` stands for, transformed, to the start of
/// `out`, and returns how long that is (8).
fn write_word(out: &mut [u8], length: usize, id: usize) -> Option<usize> {
  let bits = *WORD_BITS.get(length).filter(|bits| **bits > 0)?;
  let transform = Some(id >> bits).filter(|transform| *transform < 121)?;
  let [prefix, change, suffix] =
    [0, 1, 2].map(|i| usize::from(LISTS[TRANSFORMS + 3 * transform + i]));
  let start: usize = (4..length).map(|length| length << WORD_BITS[length]).sum();
  let word = &LISTS[start + id % (1 << bits) * length..][..length];
  let affix = |start| {
    LISTS[AFFIXES + start..]
      .split(|byte| *byte == 0)
      .next()
      .unwrap_or_default()
  };
  let (prefix, suffix) = (affix(prefix), affix(suffix));
  let mut end = 0;

  let word = match change {
    dropped @ 0..10 => &word[..length.saturating_sub(dropped)],
    10 | 11 => word,
    dropped => &word[length.min(dropped - 11)..],
  };
  for part in [prefix, word, suffix] {
    out.get_mut(end..end + part.len())?.copy_from_slice(part);
    end += part.len();
  }

  // Raises the first letter, or all of them.
  let raised = [0, 1, length][if (10..12).contains(&change) {
    change - 9
  } else {
    0
  }];
  let mut word = &mut out[prefix.len()..][..word.len()];
  let mut letters = 0;
  while letters < raised && !word.is_empty() {
    let (place, by, size) = match word[0] {
      b'a'..=b'z' => (0, 32, 1),
      0..0xC0 => (0, 0, 1),
      0xC0..0xE0 => (1, 32, 2),
      0xE0.. => (2, 5, 3),
    };

    if let Some(byte) = word.get_mut(place) {
      *byte ^= by;
    }
    word = word.get_mut(size..).unwrap_or_default();
    letters += 1;
  }
  Some(end)
}

/// The tables of a WOFF2 file, one after another.
pub(super) struct Stream {
  data: Vec<u8>,
  at: usize,
}

impl Stream {
  /// The stream `input` when it decodes to `length` bytes.
  pub(super) fn new(input: &[u8], length: usize) -> Option<Self> {
    decompress(input, length)
      .filter(|data| data.len() == length)
      .map(|data| Self { data, at: 0 })
  }

  /// Fills `out` with what comes next.
  pub(super) fn fill(&mut self, out: &mut [u8]) -> Option<()> {
    let start = self.at;

    self.at += out.len();
    out.copy_from_slice(self.data.get(start..self.at)?);
    Some(())
  }

  /// Checks that nothing is left.
  pub(super) fn finish(&mut self) -> Option<()> {
    (self.at == self.data.len()).then_some(())
  }
}

#[cfg(test)]
mod tests {
  use std::fs;

  use super::{Stream, decompress};
  use crate::resources::font::woff2::{Woff2, stream};

  const TEXT: &str = "The Time of the Download. This is not the Government, and THE HISTORY of International Development with Information about Management.\nСодержание и Правила — українська мова. 文章 中文 ";
  /// [`TEXT`] by the reference encoder at its highest quality, in words of the dictionary.
  const COMPRESSED: &[u8] = &[
    27, 221, 0, 192, 173, 143, 119, 92, 15, 181, 97, 22, 166, 86, 201, 229, 139, 244, 53, 52, 8,
    149, 203, 132, 6, 137, 118, 27, 59, 107, 70, 227, 137, 100, 8, 85, 173, 16, 246, 6, 168, 168,
    210, 186, 8, 169, 12, 77, 153, 185, 37, 136, 11, 25, 212, 228, 56, 96, 201, 2, 73, 60, 11, 110,
    31, 88, 20, 107, 80, 59, 28, 218, 150, 226, 166, 231, 72, 186, 63, 5, 223, 207, 155, 21, 149,
    110, 38, 61, 213, 35, 143, 133, 185, 165, 1, 110, 35, 163, 145, 195, 200, 207, 144, 94, 209,
    107, 112, 76, 113, 226, 203, 152, 3, 88, 143, 88, 116, 235, 17, 22, 169, 41, 227, 24,
  ];

  #[test]
  fn dictionary_words_are_transformed() {
    assert_eq!(decompress(COMPRESSED, TEXT.len()).unwrap(), TEXT.as_bytes());
  }

  #[test]
  fn a_stream_longer_than_it_says_or_cut_short_is_refused() {
    assert!(decompress(COMPRESSED, TEXT.len() - 1).is_none());
    for length in 0..COMPRESSED.len() - 1 {
      assert!(
        decompress(&COMPRESSED[..length], TEXT.len()).is_none(),
        "{length}"
      );
    }
  }

  /// An empty stream with a 2^30 window, which only Brotli's large window extension has.
  #[test]
  fn a_window_brotli_does_not_have_is_refused() {
    assert!(decompress(&[0x11, 0xde], 0).is_none());
  }

  #[test]
  fn damaged_streams_end() {
    for at in 0..8 * COMPRESSED.len() {
      let mut damaged = COMPRESSED.to_vec();

      damaged[at / 8] ^= 1 << (at % 8);
      decompress(&damaged, TEXT.len());
    }
  }
  /// Fields as the format packs them, each a value and how many bits it takes.
  fn packed(fields: &[(u32, u32)]) -> Vec<u8> {
    let (mut bits, mut count) = (0_u128, 0);

    for &(value, size) in fields {
      bits |= u128::from(value) << count;
      count += size;
    }
    bits.to_le_bytes()[..count.div_ceil(8) as usize].to_vec()
  }

  #[test]
  fn a_stream_that_ends_among_commands_that_add_nothing_is_refused() {
    let one_symbol = (1, 4);
    // A 64 KB window, a last block of 10 bytes with one type and one code of everything.
    let header = [
      (0, 1),
      (1, 2),
      (0, 2),
      (9, 16),
      (0, 3),
      (0, 6),
      (0, 2),
      (0, 2),
    ];
    // Every command takes a word of four letters and leaves all of them out.
    let codes = [
      one_symbol,
      (0, 8),
      one_symbol,
      (130, 10),
      one_symbol,
      (44, 6),
    ];

    assert!(decompress(&packed(&[&header[..], &codes].concat()), 10).is_none());
  }

  #[test]
  fn fonts_decode_as_the_brotli_crate_decodes_them() {
    for font in [
      "geist/geist-latin-wght-300-800.woff2",
      "cjk-locl-test/CJKLoclTest.woff2",
      "inter/inter-latin-opsz-wght-normal.woff2",
      "sil/scheherazade-new-v17-arabic-regular.woff2",
    ] {
      let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../assets/fonts/");
      let file = fs::read(format!("{path}{font}")).unwrap();
      let compressed = Woff2::parse(&file).unwrap().compressed;
      let length = Woff2::parse(&file).unwrap().stream_len();
      let (mut ours, mut theirs) = (vec![0; length], vec![0; length]);

      let mut stream = Stream::new(compressed, length).unwrap();
      stream
        .fill(&mut ours)
        .and_then(|()| stream.finish())
        .unwrap();
      let mut stream = stream::Stream::new(compressed, length).unwrap();
      stream
        .fill(&mut theirs)
        .and_then(|()| stream.finish())
        .unwrap();
      assert!(ours == theirs, "{font}");
    }
  }
}
