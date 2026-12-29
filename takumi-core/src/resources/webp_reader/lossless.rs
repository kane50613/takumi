//! Lossless WebP data, as its
//! [specification](https://developers.google.com/speed/webp/docs/webp_lossless_bitstream_specification)
//! describes it.

use std::{array, ops::Range};

use crate::resources::{
  bits::Bits,
  image_decoder::DecodeFailure::{self, Malformed, Truncated},
};

/// The bits that index a code's table at most. A longer code is rare enough to walk bit by bit.
const TABLE_BITS: u32 = 10;

const MAX_CODE_LENGTH: usize = 15;

/// The entry of a code longer than its table's index.
const LONG: u16 = 0xFFFF;

/// The symbols of green are 256 levels, 24 lengths, then the colors of the cache.
const LEVELS: usize = 256;
const LENGTHS: usize = 24;
const DISTANCES: usize = 40;

/// The order a code's header lists code length code lengths in.
const LENGTH_ORDER: [u8; 19] = [
  17, 18, 0, 1, 2, 3, 4, 5, 16, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15,
];

/// The offset of each of the nearest pixels, as rows up in the high four bits and 8 less the
/// columns to the left in the low ones.
const NEAREST: [u8; 120] = [
  0x18, 0x07, 0x17, 0x19, 0x28, 0x06, 0x27, 0x29, 0x16, 0x1A, 0x26, 0x2A, 0x38, 0x05, 0x37, 0x39,
  0x15, 0x1B, 0x36, 0x3A, 0x25, 0x2B, 0x48, 0x04, 0x47, 0x49, 0x14, 0x1C, 0x35, 0x3B, 0x46, 0x4A,
  0x24, 0x2C, 0x58, 0x45, 0x4B, 0x34, 0x3C, 0x03, 0x57, 0x59, 0x13, 0x1D, 0x56, 0x5A, 0x23, 0x2D,
  0x44, 0x4C, 0x55, 0x5B, 0x33, 0x3D, 0x68, 0x02, 0x67, 0x69, 0x12, 0x1E, 0x66, 0x6A, 0x22, 0x2E,
  0x54, 0x5C, 0x43, 0x4D, 0x65, 0x6B, 0x32, 0x3E, 0x78, 0x01, 0x77, 0x79, 0x53, 0x5D, 0x11, 0x1F,
  0x64, 0x6C, 0x42, 0x4E, 0x76, 0x7A, 0x21, 0x2F, 0x75, 0x7B, 0x31, 0x3F, 0x63, 0x6D, 0x52, 0x5E,
  0x00, 0x74, 0x7C, 0x41, 0x4F, 0x10, 0x20, 0x62, 0x6E, 0x30, 0x73, 0x7D, 0x51, 0x5F, 0x40, 0x72,
  0x7E, 0x61, 0x6F, 0x50, 0x71, 0x7F, 0x60, 0x70,
];

pub(super) type Pixel = [u8; 4];

/// Reads the pixels of a `VP8L` chunk, whose header gives a size to match.
pub(super) fn read(
  data: &[u8],
  (width, height): (usize, usize),
) -> Result<Vec<Pixel>, DecodeFailure> {
  let (header, data) = Header::read(data)?;

  if (header.width, header.height) != (width, height) {
    return Err(Malformed);
  }
  Decoder::new(data).read_image((width, height))
}

/// Reads an image without a header, as an `ALPH` chunk holds it.
pub(super) fn read_bare(data: &[u8], size: (usize, usize)) -> Result<Vec<Pixel>, DecodeFailure> {
  Decoder::new(data).read_image(size)
}

pub(super) struct Header {
  pub(super) width: usize,
  pub(super) height: usize,
  pub(super) has_alpha: bool,
}

impl Header {
  pub(super) fn read(data: &[u8]) -> Result<(Self, &[u8]), DecodeFailure> {
    let (&[signature, a, b, c, d], rest) = data.split_first_chunk().ok_or(Truncated)?;
    let fields = u32::from_le_bytes([a, b, c, d]);

    if signature != 0x2F || fields >> 29 != 0 {
      return Err(Malformed);
    }

    let header = Self {
      width: (fields & 0x3FFF) as usize + 1,
      height: (fields >> 14 & 0x3FFF) as usize + 1,
      has_alpha: fields >> 28 & 1 != 0,
    };

    Ok((header, rest))
  }
}

/// A canonical Huffman code in a pool of tables.
#[derive(Clone, Copy, Default)]
struct Code {
  /// Where the table starts, whose entries hold the symbol and, from bit 12, the code's length.
  table: usize,
  mask: usize,
  /// Where the symbols start, ordered by code.
  symbols: usize,
  counts: [u16; MAX_CODE_LENGTH + 1],
}

impl Code {
  /// A code of `lengths`, where a lone symbol takes no bits.
  #[optimize(speed)]
  fn new(lengths: &[u8], pool: &mut Vec<u16>) -> Result<Self, DecodeFailure> {
    let mut counts = [0_u16; MAX_CODE_LENGTH + 1];

    for &length in lengths {
      counts[usize::from(length & 15)] += 1;
    }
    counts[0] = 0;

    let mut starts = [0_u16; MAX_CODE_LENGTH + 2];
    let mut unused = 1_i32;

    for length in 1..=MAX_CODE_LENGTH {
      unused = unused * 2 - i32::from(counts[length]);
      if unused < 0 {
        return Err(Malformed);
      }
      starts[length + 1] = starts[length] + counts[length];
    }

    let total = starts[MAX_CODE_LENGTH + 1];
    let symbols = pool.len();
    let mut next = starts;

    pool.resize(symbols + usize::from(total), 0);
    for (symbol, &length) in lengths.iter().enumerate() {
      if length > 0 {
        let place = &mut next[usize::from(length)];

        pool[symbols + usize::from(*place)] = symbol as u16;
        *place += 1;
      }
    }

    let table = pool.len();

    if total == 1 {
      pool.push(pool[symbols]);
      return Ok(Self {
        table,
        mask: 0,
        symbols,
        counts,
      });
    }
    if unused > 0 {
      return Err(Malformed);
    }

    let longest = counts.iter().rposition(|&count| count > 0).unwrap_or(0) as u32;
    let bits = longest.min(TABLE_BITS);

    pool.resize(table + (1 << bits), LONG);

    let mut code = 0_u32;

    for length in 1..=bits {
      let start = usize::from(starts[length as usize]);

      for place in start..start + usize::from(counts[length as usize]) {
        let reversed = code.reverse_bits() >> (32 - length);
        let entry = pool[symbols + place] | (length as u16) << 12;

        for index in (reversed as usize..1 << bits).step_by(1 << length) {
          pool[table + index] = entry;
        }
        code += 1;
      }
      code <<= 1;
    }
    Ok(Self {
      table,
      mask: (1 << bits) - 1,
      symbols,
      counts,
    })
  }

  /// Reads a symbol with at least 15 bits ahead.
  #[inline(always)]
  fn read(&self, pool: &[u16], bits: &mut Bits<'_>) -> usize {
    let mut entry = pool[self.table + (bits.ahead as usize & self.mask)];

    if entry == LONG {
      let (symbol, length) = self.long(pool, bits.ahead);

      bits.take(length);
      return symbol;
    }
    bits.take(u32::from(entry >> 12));
    entry &= 0xFFF;
    usize::from(entry)
  }

  /// The symbol of a code longer than the table's index, and the code's length.
  #[cold]
  #[inline(never)]
  fn long(&self, pool: &[u16], mut bits: u64) -> (usize, u32) {
    let (mut code, mut first, mut place) = (0, 0, self.symbols);

    for (length, &count) in self.counts.iter().enumerate().skip(1) {
      let count = usize::from(count);

      code |= (bits & 1) as usize;
      bits >>= 1;
      if code < first + count {
        return (usize::from(pool[place + code - first]), length as u32);
      }
      place += count;
      first = (first + count) << 1;
      code <<= 1;
    }
    // A complete code covers all bits, so no others come here.
    (0, 0)
  }
}

/// The codes of green with lengths and cached colors, red, blue, alpha, and distances.
type Group = [Code; 5];

/// The colors last seen, by a hash of each.
struct Cache {
  colors: Vec<Pixel>,
  shift: u32,
}

impl Cache {
  #[inline(always)]
  fn insert(&mut self, [red, green, blue, alpha]: Pixel) {
    if !self.colors.is_empty() {
      let hash = u32::from_be_bytes([alpha, red, green, blue]).wrapping_mul(0x1E35_A7BD);

      self.colors[(hash >> self.shift) as usize] = [red, green, blue, alpha];
    }
  }
}

enum Transform {
  /// The mode in green, for each block of `1 << .0` pixels across and down.
  Predict(u32, Vec<Pixel>),
  /// How far green moves red and blue, and red moves blue, for each such block.
  Color(u32, Vec<Pixel>),
  AddGreen,
  /// Colors by index, with `1 << .0` indices in each pixel.
  Palette(u32, Vec<Pixel>),
}

struct Decoder<'a> {
  bits: Bits<'a>,
}

impl<'a> Decoder<'a> {
  fn new(input: &'a [u8]) -> Self {
    Self {
      bits: Bits::new(input, 0),
    }
  }

  /// The next `count` bits, at most 56.
  fn read_bits(&mut self, count: u32) -> usize {
    self.bits.refill();
    self.bits.take(count)
  }

  fn read_image(&mut self, (width, height): (usize, usize)) -> Result<Vec<Pixel>, DecodeFailure> {
    let mut transforms: Vec<Transform> = Vec::new();
    let mut packed_width = width;
    let mut seen = 0;

    while self.read_bits(1) == 1 {
      let kind = self.bits.take(2);

      if seen >> kind & 1 == 1 {
        return Err(Malformed);
      }
      seen |= 1 << kind;

      transforms.push(match kind {
        0 | 1 => {
          let block = self.bits.take(3) as u32 + 2;
          let data =
            self.read_pixels((blocks(packed_width, block), blocks(height, block)), false)?;

          if kind == 0 {
            Transform::Predict(block, data)
          } else {
            Transform::Color(block, data)
          }
        }
        2 => Transform::AddGreen,
        _ => {
          let colors = self.bits.take(8) + 1;
          let packing = match colors {
            1..=2 => 3,
            3..=4 => 2,
            5..=16 => 1,
            _ => 0,
          };
          let mut palette = self.read_pixels((colors, 1), false)?;

          for index in 1..palette.len() {
            palette[index] = add(palette[index], palette[index - 1]);
          }
          palette.resize(256, [0; 4]);
          packed_width = blocks(packed_width, packing);
          Transform::Palette(packing, palette)
        }
      });
    }

    let mut pixels = self.read_pixels((packed_width, height), true)?;

    for transform in transforms.iter().rev() {
      match transform {
        Transform::Predict(block, modes) => predict(&mut pixels, packed_width, *block, modes),
        Transform::Color(block, factors) => move_colors(&mut pixels, packed_width, *block, factors),
        Transform::AddGreen => {
          for pixel in &mut pixels {
            pixel[0] = pixel[0].wrapping_add(pixel[1]);
            pixel[2] = pixel[2].wrapping_add(pixel[1]);
          }
        }
        Transform::Palette(packing, palette) => {
          unpack(
            &mut pixels,
            (packed_width, width, height),
            *packing,
            palette,
          );
          packed_width = width;
        }
      }
    }
    Ok(pixels)
  }

  /// Reads the pixels of an image, or of a smaller one that serves it.
  fn read_pixels(
    &mut self,
    (width, height): (usize, usize),
    is_image: bool,
  ) -> Result<Vec<Pixel>, DecodeFailure> {
    let cache_bits = if self.read_bits(1) == 1 {
      self.bits.take(4) as u32
    } else {
      0
    };

    if cache_bits > 11 {
      return Err(Malformed);
    }

    let cache_size = if cache_bits > 0 { 1 << cache_bits } else { 0 };
    let mut block = 0;
    let mut group_of_block = Vec::new();

    if is_image && self.read_bits(1) == 1 {
      block = self.bits.take(3) as u32 + 2;
      group_of_block = self
        .read_pixels((blocks(width, block), blocks(height, block)), false)?
        .iter()
        .map(|pixel| u16::from_be_bytes([pixel[0], pixel[1]]))
        .collect();
    }

    let count = usize::from(group_of_block.iter().copied().max().unwrap_or(0)) + 1;
    let mut is_used = vec![group_of_block.is_empty(); count];

    for &group in &group_of_block {
      is_used[usize::from(group)] = true;
    }

    let mut pool = Vec::new();
    let mut groups: Vec<Group> = Vec::with_capacity(count);

    for is_used in is_used {
      let mut group = Group::default();
      let start = pool.len();
      let symbols = [
        LEVELS + LENGTHS + cache_size,
        LEVELS,
        LEVELS,
        LEVELS,
        DISTANCES,
      ];

      for (code, symbols) in group.iter_mut().zip(symbols) {
        *code = self.read_code(symbols, &mut pool)?;
      }
      // A block may skip many groups, whose tables would take memory for nothing.
      if !is_used {
        pool.truncate(start);
      }
      groups.push(group);
    }

    let mut cache = Cache {
      colors: vec![[0; 4]; cache_size],
      shift: (32 - cache_bits) & 31,
    };
    let mut pixels = vec![[0; 4]; width * height];
    let across = blocks(width, block);
    let mut at = 0;

    // A run of pixels that share their codes, or the rest of a row.
    while at < pixels.len() {
      let (x, y) = (at % width, at / width);
      let (group, end) = if group_of_block.is_empty() {
        (0, pixels.len())
      } else {
        let end = ((x >> block) + 1) << block;

        (
          group_of_block[(y >> block) * across + (x >> block)],
          y * width + end.min(width),
        )
      };

      at = self.read_run(
        &groups[usize::from(group)],
        &pool,
        &mut cache,
        &mut pixels,
        (at, end, width),
      )?;
    }
    Ok(pixels)
  }

  /// Reads pixels from `at` until past `end`, and returns where they end.
  #[optimize(speed)]
  fn read_run(
    &mut self,
    [green, red, blue, alpha, distances]: &Group,
    pool: &[u16],
    cache: &mut Cache,
    pixels: &mut [Pixel],
    (mut at, end, width): (usize, usize, usize),
  ) -> Result<usize, DecodeFailure> {
    let mut bits = self.bits;
    // Alpha comes as green alone, so its other codes have one symbol, which takes no bits.
    let fixed = [red, blue, alpha].iter().all(|code| code.mask == 0);
    let [fixed_red, fixed_blue, fixed_alpha] =
      [red, blue, alpha].map(|code| pool[code.table] as u8);

    if fixed && green.mask == 0 && pool[green.table] < 256 {
      let pixel = [fixed_red, pool[green.table] as u8, fixed_blue, fixed_alpha];
      pixels[at..end].fill(pixel);
      cache.insert(pixel);
      return Ok(end);
    }

    while at < end {
      bits.refill();

      let mut start = at;
      let symbol = green.read(pool, &mut bits);

      if symbol < LEVELS {
        let pixel = if fixed {
          [fixed_red, symbol as u8, fixed_blue, fixed_alpha]
        } else {
          let red = red.read(pool, &mut bits) as u8;
          let blue = blue.read(pool, &mut bits) as u8;
          let opacity = if alpha.mask == 0 {
            fixed_alpha
          } else {
            bits.refill();
            alpha.read(pool, &mut bits) as u8
          };

          [red, symbol as u8, blue, opacity]
        };

        pixels[at] = pixel;
        at += 1;
      } else if symbol < LEVELS + LENGTHS {
        // The two codes and the length's extra bits use at most 15 + 15 + 10 of the 56 bits ahead.
        let length = measure(symbol - LEVELS, &mut bits);
        let distance = distances.read(pool, &mut bits);

        if bits.count < extra_bits(DISTANCES - 1) {
          bits.refill();
        }

        let distance = pixels_back(measure(distance, &mut bits), width);

        if distance > at || length > pixels.len() - at {
          return Err(if bits.has_overrun() {
            Truncated
          } else {
            Malformed
          });
        }
        if distance == 1 {
          let previous = pixels[at - 1];
          pixels[at..at + length].fill(previous);
        } else if distance >= length {
          pixels.copy_within(at - distance..at - distance + length, at);
        } else {
          for index in at..at + length {
            pixels[index] = pixels[index - distance];
          }
        }
        at += length;
        // Earlier repetitions can only overwrite the same slots as the final period.
        start = start.max(at - distance);
      } else {
        pixels[at] = *cache
          .colors
          .get(symbol - LEVELS - LENGTHS)
          .ok_or(Malformed)?;
        at += 1;
      }

      // An unused cache slot reads as transparent black, which hashes to slot zero.
      if !cache.colors.is_empty() {
        for &pixel in &pixels[start..at] {
          cache.insert(pixel);
        }
      }

      if bits.has_overrun() {
        return Err(Truncated);
      }
    }
    self.bits = bits;
    Ok(at)
  }

  fn read_code(&mut self, symbols: usize, pool: &mut Vec<u16>) -> Result<Code, DecodeFailure> {
    let mut lengths = vec![0; symbols];

    if self.read_bits(1) == 1 {
      let has_two = self.bits.take(1) == 1;
      let bits = if self.bits.take(1) == 1 { 8 } else { 1 };

      *lengths.get_mut(self.bits.take(bits)).ok_or(Malformed)? = 1;
      if has_two {
        *lengths.get_mut(self.bits.take(8)).ok_or(Malformed)? = 1;
      }
      if self.bits.has_overrun() {
        return Err(Truncated);
      }
      return Code::new(&lengths, pool);
    }

    let mut length_lengths = [0; LENGTH_ORDER.len()];
    let count = self.bits.take(4) + 4;

    for &place in LENGTH_ORDER.iter().take(count) {
      length_lengths[usize::from(place)] = self.read_bits(3) as u8;
    }

    let mut length_pool = Vec::new();
    let code = Code::new(&length_lengths, &mut length_pool)?;
    let mut codes_left = if self.read_bits(1) == 1 {
      let bits = 2 + 2 * self.bits.take(3) as u32;

      2 + self.bits.take(bits)
    } else {
      symbols
    };
    let mut at = 0;
    let mut previous = 8;

    while at < symbols && codes_left > 0 {
      self.bits.refill();
      codes_left -= 1;

      let (length, repeat) = match code.read(&length_pool, &mut self.bits) {
        16 => (previous, 3 + self.bits.take(2)),
        17 => (0, 3 + self.bits.take(3)),
        18 => (0, 11 + self.bits.take(7)),
        length => (length as u8, 1),
      };

      lengths
        .get_mut(at..at + repeat)
        .ok_or(Malformed)?
        .fill(length);
      at += repeat;
      if length > 0 {
        previous = length;
      }
    }
    if self.bits.has_overrun() {
      return Err(Truncated);
    }
    Code::new(&lengths, pool)
  }
}

/// The blocks of `1 << bits` that cover `size`.
fn blocks(size: usize, bits: u32) -> usize {
  size.div_ceil(1 << bits)
}

/// Bits following a length or distance symbol of four or more.
fn extra_bits(symbol: usize) -> u32 {
  (symbol as u32 - 2) >> 1
}

/// The length or distance that `symbol` and the bits after it give.
#[inline(always)]
fn measure(symbol: usize, bits: &mut Bits<'_>) -> usize {
  if symbol < 4 {
    return symbol + 1;
  }

  let extra = extra_bits(symbol);

  ((2 + (symbol & 1)) << extra) + bits.take(extra) + 1
}

/// The pixels a match reaches back, where the first codes stand for those nearest above.
#[inline(always)]
fn pixels_back(code: usize, width: usize) -> usize {
  match NEAREST.get(code - 1) {
    Some(&near) => {
      let rows = usize::from(near >> 4) * width;

      (rows + 8).saturating_sub(usize::from(near & 15)).max(1)
    }
    None => code - NEAREST.len(),
  }
}

/// The channels of two pixels added, each modulo 256.
#[inline(always)]
fn add(a: Pixel, b: Pixel) -> Pixel {
  array::from_fn(|i| a[i].wrapping_add(b[i]))
}

/// The average of each channel, rounded down.
#[inline(always)]
fn average(a: Pixel, b: Pixel) -> Pixel {
  let (a, b) = (u32::from_le_bytes(a), u32::from_le_bytes(b));

  ((a & b) + (((a ^ b) & 0xFEFE_FEFE) >> 1)).to_le_bytes()
}

/// The low bit of each lane of 16 bits, one for each channel.
const ONES: u64 = 0x0001_0001_0001_0001;

/// A pixel with a lane of 16 bits for each channel.
#[inline(always)]
fn lanes(pixel: Pixel) -> u64 {
  let pairs = u64::from(u32::from_le_bytes(pixel));
  let pairs = (pairs | (pairs << 16)) & 0x0000_FFFF_0000_FFFF;

  (pairs | (pairs << 8)) & (ONES * 0xFF)
}

/// The pixel, left or above, that is nearer to the gradient of the three around.
#[inline(always)]
fn select(left: Pixel, above: Pixel, corner: Pixel) -> Pixel {
  let mut lean = 0;

  for index in 0..4 {
    let corner = i32::from(corner[index]);

    lean += (i32::from(above[index]) - corner).abs() - (i32::from(left[index]) - corner).abs();
  }
  if lean < 0 { left } else { above }
}

/// Adds to each pixel what the mode of its block predicts from those before it.
fn predict(pixels: &mut [Pixel], width: usize, block: u32, modes: &[Pixel]) {
  let across = blocks(width, block);

  pixels[0] = add(pixels[0], [0, 0, 0, 255]);
  predict_run(pixels, 1..width, width, 1);
  for start in (width..pixels.len()).step_by(width) {
    let row = &modes[((start / width) >> block) * across..][..across];

    pixels[start] = add(pixels[start], pixels[start - width]);
    for (column, mode) in row.iter().enumerate() {
      let from = (column << block).max(1);
      let to = ((column + 1) << block).min(width);

      predict_run(pixels, start + from..start + to, width, mode[1] & 0x0f);
    }
  }
}

#[optimize(speed)]
fn predict_run(pixels: &mut [Pixel], run: Range<usize>, width: usize, mode: u8) {
  /// Goes through the run with the pixels to the left, above, above to the left and to the right.
  #[inline(always)]
  fn each(
    pixels: &mut [Pixel],
    run: Range<usize>,
    width: usize,
    value: impl Fn(Pixel, Pixel, Pixel, Pixel) -> Pixel,
  ) {
    let (before, run_pixels) = pixels[..run.end].split_at_mut(run.start);
    let above = &before[run.start - width - 1..][..run.len() + 2];
    let mut left = before[run.start - 1];

    for (pixel, above) in run_pixels.iter_mut().zip(above.windows(3)) {
      left = add(*pixel, value(left, above[1], above[0], above[2]));
      *pixel = left;
    }
  }

  if matches!(mode, 1 | 2)
    && pixels[run.clone()]
      .iter()
      .fold(0, |acc, p| acc | u32::from_ne_bytes(*p))
      == 0
  {
    if mode == 1 {
      let left = pixels[run.start - 1];
      pixels[run].fill(left);
    } else {
      pixels.copy_within(run.start - width..run.end - width, run.start);
    }
    return;
  }
  if mode == 1 {
    let mut left = pixels[run.start - 1];
    for pixel in &mut pixels[run] {
      left = add(left, *pixel);
      *pixel = left;
    }
    return;
  }

  match mode {
    2..=4 => {
      let (above, run_pixels) = pixels[..run.end].split_at_mut(run.start);
      let shift = [1, 2, 0][usize::from(mode - 2)];

      for (pixel, &above) in run_pixels
        .iter_mut()
        .zip(&above[run.start - width - 1 + shift..])
      {
        *pixel = add(*pixel, above);
      }
    }
    5..=10 => {
      // The average of a pixel with itself is that pixel, so one mean of four serves these modes.
      let [a, b, c, d]: [usize; 4] = match mode {
        5 => [0, 3, 1, 1],
        6 => [0, 0, 2, 2],
        7 => [0, 0, 1, 1],
        8 => [2, 2, 1, 1],
        9 => [1, 1, 3, 3],
        _ => [0, 2, 1, 3],
      };

      each(pixels, run, width, |left, above, corner, right| {
        let around = [left, above, corner, right];

        average(
          average(around[a & 3], around[b & 3]),
          average(around[c & 3], around[d & 3]),
        )
      });
    }
    11 => each(pixels, run, width, |left, above, corner, _| {
      select(left, above, corner)
    }),
    12 => {
      let (before, run_pixels) = pixels[..run.end].split_at_mut(run.start);
      let above = &before[run.start - width - 1..];
      let mut left = lanes(before[run.start - 1]);
      let mut corner = lanes(above[0]);

      for (pixel, &above) in run_pixels.iter_mut().zip(&above[1..]) {
        let above = lanes(above);
        // The left one and the one above less the corner. Raised by 256, every sum is positive.
        let sums = left + above + (ONES << 8) - corner;
        let limited = (sums & (((sums >> 8) & ONES) * 0xFF)) | (((sums >> 9) & ONES) * 0xFF);

        left = (limited + lanes(*pixel)) & (ONES * 0xFF);
        corner = above;

        let pairs = (left | (left >> 8)) & 0x0000_FFFF_0000_FFFF;

        *pixel = ((pairs | (pairs >> 16)) as u32).to_le_bytes();
      }
    }
    13 => each(pixels, run, width, |left, above, corner, _| {
      let mean = average(left, above);

      array::from_fn(|index| {
        let (mean, corner) = (i32::from(mean[index]), i32::from(corner[index]));

        (mean + (mean - corner) / 2).clamp(0, 255) as u8
      })
    }),
    _ => {
      for pixel in &mut pixels[run] {
        pixel[3] = pixel[3].wrapping_add(255);
      }
    }
  }
}

/// Moves red by green, and blue by green and red, as far as each block's factors say.
#[optimize(speed)]
fn move_colors(pixels: &mut [Pixel], width: usize, block: u32, factors: &[Pixel]) {
  let across = blocks(width, block);
  let part =
    |factor: u8, level: u8| ((i32::from(factor as i8) * i32::from(level as i8)) >> 5) as u8;

  for (y, row) in pixels.chunks_exact_mut(width).enumerate() {
    let factors = &factors[(y >> block) * across..];

    for (pixels, &[red_to_blue, green_to_blue, green_to_red, _]) in
      row.chunks_mut(1 << block).zip(factors)
    {
      if red_to_blue | green_to_blue | green_to_red == 0 {
        continue;
      }
      for pixel in pixels {
        let [red, green, blue, alpha] = *pixel;
        let red = red.wrapping_add(part(green_to_red, green));
        let blue = blue
          .wrapping_add(part(green_to_blue, green))
          .wrapping_add(part(red_to_blue, red));

        *pixel = [red, green, blue, alpha];
      }
    }
  }
}

/// Replaces the indices in green with their colors, which spreads the pixels to their full width.
#[optimize(speed)]
fn unpack(
  pixels: &mut Vec<Pixel>,
  (packed_width, width, height): (usize, usize, usize),
  packing: u32,
  palette: &[Pixel],
) {
  let bits = 8 >> packing;
  if packing == 0 {
    for pixel in pixels {
      *pixel = palette[usize::from(pixel[1])];
    }
    return;
  }

  pixels.resize(width * height, [0; 4]);
  // From the end, no pixel is written before the indices it lies on are read.
  for y in (0..height).rev() {
    for x in (0..width).rev() {
      let indices = u32::from(pixels[y * packed_width + (x >> packing)][1]);
      let shift = (x as u32 & ((1 << packing) - 1)) * bits;

      pixels[y * width + x] = palette[(indices >> shift & ((1 << bits) - 1)) as usize];
    }
  }
}

#[cfg(test)]
mod tests {
  use super::{predict, read_bare};

  #[test]
  fn an_empty_cache_entry_replaces_the_color_in_slot_zero() {
    // Opaque black hashes to zero. The next two tokens read slots one and zero.
    let data = [6, 1, 73, 226, 255, 255, 64, 69, 244, 63, 28];

    assert_eq!(
      read_bare(&data, (3, 1)).unwrap(),
      [[0, 0, 0, 255], [0; 4], [0; 4]]
    );
  }

  #[test]
  fn a_picture_of_one_color_ends_with_its_last_code() {
    let data = [232, 127, 255, 251, 223, 255, 0];

    assert_eq!(read_bare(&data, (1, 1)).unwrap(), [[255; 4]]);
    assert!(read_bare(&data[..6], (1, 1)).is_err());
  }

  #[test]
  fn predictor_uses_only_the_low_four_bits_of_green() {
    let decode = |mode| {
      let mut pixels = [[0; 4]; 4];
      pixels[2] = [12, 34, 56, 0];
      predict(&mut pixels, 2, 2, &[[0, mode, 0, 255]]);
      pixels
    };

    let left = decode(1);
    assert_eq!(left[3], [12, 34, 56, 255]);
    assert_eq!(decode(17), left);
  }
}
