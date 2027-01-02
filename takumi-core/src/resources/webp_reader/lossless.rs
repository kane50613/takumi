//! Lossless WebP data, as its
//! [specification](https://developers.google.com/speed/webp/docs/webp_lossless_bitstream_specification)
//! describes it.

use std::{array, ops::Range};

use crate::resources::{
  bits::Bits,
  image_decoder::DecodeFailure::{self, Malformed, Truncated},
  vp8l::{LENGTH_ORDER, NEAREST},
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
#[cfg(test)]
pub(super) fn read_bare(data: &[u8], size: (usize, usize)) -> Result<Vec<Pixel>, DecodeFailure> {
  Decoder::new(data).read_image(size)
}

/// Reads the green channel of a headerless lossless image, as an `ALPH` chunk holds it, using one
/// byte per pixel when the stream has no color cache and no transform other than a palette.
pub(super) fn read_alpha(data: &[u8], size: (usize, usize)) -> Result<Vec<u8>, DecodeFailure> {
  Decoder::new(data).read_alpha(size)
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
  #[cfg_attr(not(target_arch = "wasm32"), optimize(speed))]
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
  #[cfg_attr(not(target_arch = "wasm32"), inline(always))]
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
  #[cfg_attr(not(target_arch = "wasm32"), inline(always))]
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

/// Decoded storage: four bytes per pixel for a full image, or one byte per pixel for an alpha
/// plane without color cache or color/predictor transforms.
enum Plane {
  Rgba(Vec<Pixel>),
  Alpha(Vec<u8>),
}

impl Plane {
  fn len(&self) -> usize {
    match self {
      Self::Rgba(pixels) => pixels.len(),
      Self::Alpha(alpha) => alpha.len(),
    }
  }

  fn resize(&mut self, len: usize) {
    match self {
      Self::Rgba(pixels) => pixels.resize(len, [0; 4]),
      Self::Alpha(alpha) => alpha.resize(len, 0),
    }
  }

  fn green_at(&self, at: usize) -> u8 {
    match self {
      Self::Rgba(pixels) => pixels[at][1],
      Self::Alpha(alpha) => alpha[at],
    }
  }

  fn fill_range(&mut self, range: Range<usize>, pixel: Pixel) {
    match self {
      Self::Rgba(pixels) => pixels[range].fill(pixel),
      Self::Alpha(alpha) => alpha[range].fill(pixel[1]),
    }
  }

  fn set(&mut self, at: usize, pixel: Pixel) {
    match self {
      Self::Rgba(pixels) => pixels[at] = pixel,
      Self::Alpha(alpha) => alpha[at] = pixel[1],
    }
  }

  fn copy_back(&mut self, at: usize, distance: usize, length: usize) {
    match self {
      Self::Rgba(pixels) => {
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
      }
      Self::Alpha(alpha) => {
        if distance == 1 {
          let previous = alpha[at - 1];
          alpha[at..at + length].fill(previous);
        } else if distance >= length {
          alpha.copy_within(at - distance..at - distance + length, at);
        } else {
          for index in at..at + length {
            alpha[index] = alpha[index - distance];
          }
        }
      }
    }
  }
}

struct ImageHeader {
  cache_bits: u32,
  block: u32,
  group_of_block: Vec<u16>,
  pool: Vec<u16>,
  groups: Vec<Group>,
}

impl<'a> Decoder<'a> {
  fn new(input: &'a [u8]) -> Self {
    Self {
      bits: Bits::new(input),
    }
  }

  /// The next `count` bits, at most 56.
  fn read_bits(&mut self, count: u32) -> usize {
    self.bits.refill();
    self.bits.take(count)
  }

  fn read_transforms(
    &mut self,
    (width, height): (usize, usize),
  ) -> Result<(Vec<Transform>, usize), DecodeFailure> {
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
    Ok((transforms, packed_width))
  }

  fn apply_transforms(
    plane: &mut Plane,
    transforms: &[Transform],
    mut packed_width: usize,
    (width, height): (usize, usize),
  ) {
    for transform in transforms.iter().rev() {
      match transform {
        Transform::Predict(block, modes) => {
          if let Plane::Rgba(pixels) = plane {
            predict(pixels, packed_width, *block, modes);
          }
        }
        Transform::Color(block, factors) => {
          if let Plane::Rgba(pixels) = plane {
            move_colors(pixels, packed_width, *block, factors);
          }
        }
        Transform::AddGreen => {
          if let Plane::Rgba(pixels) = plane {
            for pixel in pixels.iter_mut() {
              pixel[0] = pixel[0].wrapping_add(pixel[1]);
              pixel[2] = pixel[2].wrapping_add(pixel[1]);
            }
          }
        }
        Transform::Palette(packing, palette) => {
          unpack(plane, (packed_width, width, height), *packing, palette);
          packed_width = width;
        }
      }
    }
  }

  fn read_image(&mut self, (width, height): (usize, usize)) -> Result<Vec<Pixel>, DecodeFailure> {
    let (transforms, packed_width) = self.read_transforms((width, height))?;
    let mut plane = Plane::Rgba(self.read_pixels((packed_width, height), true)?);
    Self::apply_transforms(&mut plane, &transforms, packed_width, (width, height));
    match plane {
      Plane::Rgba(pixels) => Ok(pixels),
      Plane::Alpha(_) => Err(Malformed),
    }
  }

  fn read_alpha(&mut self, (width, height): (usize, usize)) -> Result<Vec<u8>, DecodeFailure> {
    let (transforms, packed_width) = self.read_transforms((width, height))?;
    let header = self.read_image_header((packed_width, height), true)?;
    let alpha_only = header.cache_bits == 0
      && transforms
        .iter()
        .all(|transform| matches!(transform, Transform::Palette(..)));
    let mut plane = self.decode_plane((packed_width, height), header, alpha_only)?;
    Self::apply_transforms(&mut plane, &transforms, packed_width, (width, height));
    Ok(match plane {
      Plane::Alpha(alpha) => alpha,
      Plane::Rgba(pixels) => pixels.into_iter().map(|pixel| pixel[1]).collect(),
    })
  }

  /// Reads the Huffman groups and optional cache/meta-Huffman header of an image.
  fn read_image_header(
    &mut self,
    (width, height): (usize, usize),
    is_image: bool,
  ) -> Result<ImageHeader, DecodeFailure> {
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

    Ok(ImageHeader {
      cache_bits,
      block,
      group_of_block,
      pool,
      groups,
    })
  }

  /// Reads the pixels of an image, or of a smaller one that serves it.
  fn read_pixels(
    &mut self,
    size: (usize, usize),
    is_image: bool,
  ) -> Result<Vec<Pixel>, DecodeFailure> {
    let header = self.read_image_header(size, is_image)?;
    match self.decode_plane(size, header, false)? {
      Plane::Rgba(pixels) => Ok(pixels),
      Plane::Alpha(_) => Err(Malformed),
    }
  }

  fn decode_plane(
    &mut self,
    (width, height): (usize, usize),
    header: ImageHeader,
    alpha_only: bool,
  ) -> Result<Plane, DecodeFailure> {
    let cache_size = if header.cache_bits > 0 {
      1 << header.cache_bits
    } else {
      0
    };
    let mut cache = Cache {
      colors: vec![[0; 4]; cache_size],
      shift: (32 - header.cache_bits) & 31,
    };
    let mut plane = if alpha_only {
      Plane::Alpha(vec![0; width * height])
    } else {
      Plane::Rgba(vec![[0; 4]; width * height])
    };
    let across = blocks(width, header.block);
    let mut at = 0;

    // A run of pixels that share their codes, or the rest of a row.
    while at < plane.len() {
      let (x, y) = (at % width, at / width);
      let (group, end) = if header.group_of_block.is_empty() {
        (0, plane.len())
      } else {
        let end = ((x >> header.block) + 1) << header.block;

        (
          header.group_of_block[(y >> header.block) * across + (x >> header.block)],
          y * width + end.min(width),
        )
      };

      at = self.read_run(
        &header.groups[usize::from(group)],
        &header.pool,
        &mut cache,
        &mut plane,
        (at, end, width),
      )?;
    }
    Ok(plane)
  }

  /// Reads pixels from `at` until past `end`, and returns where they end.
  #[cfg_attr(not(target_arch = "wasm32"), optimize(speed))]
  fn read_run(
    &mut self,
    [green, red, blue, alpha, distances]: &Group,
    pool: &[u16],
    cache: &mut Cache,
    plane: &mut Plane,
    (mut at, end, width): (usize, usize, usize),
  ) -> Result<usize, DecodeFailure> {
    let mut bits = self.bits;
    // Alpha comes as green alone, so its other codes have one symbol, which takes no bits.
    let fixed = [red, blue, alpha].iter().all(|code| code.mask == 0);
    let [fixed_red, fixed_blue, fixed_alpha] =
      [red, blue, alpha].map(|code| pool[code.table] as u8);

    if fixed && green.mask == 0 && pool[green.table] < 256 {
      let pixel = [fixed_red, pool[green.table] as u8, fixed_blue, fixed_alpha];
      plane.fill_range(at..end, pixel);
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

        plane.set(at, pixel);
        at += 1;
      } else if symbol < LEVELS + LENGTHS {
        // The two codes and the length's extra bits use at most 15 + 15 + 10 of the 56 bits ahead.
        let length = measure(symbol - LEVELS, &mut bits);
        let distance = distances.read(pool, &mut bits);

        if bits.count < extra_bits(DISTANCES - 1) {
          bits.refill();
        }

        let distance = pixels_back(measure(distance, &mut bits), width);

        if distance > at || length > plane.len() - at {
          return Err(if bits.has_overrun() {
            Truncated
          } else {
            Malformed
          });
        }
        plane.copy_back(at, distance, length);
        at += length;
        // Earlier repetitions can only overwrite the same slots as the final period.
        start = start.max(at - distance);
      } else {
        let pixel = *cache
          .colors
          .get(symbol - LEVELS - LENGTHS)
          .ok_or(Malformed)?;
        plane.set(at, pixel);
        at += 1;
      }

      // An unused cache slot reads as transparent black, which hashes to slot zero.
      if !cache.colors.is_empty()
        && let Plane::Rgba(pixels) = plane
      {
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
#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
fn measure(symbol: usize, bits: &mut Bits<'_>) -> usize {
  if symbol < 4 {
    return symbol + 1;
  }

  let extra = extra_bits(symbol);

  ((2 + (symbol & 1)) << extra) + bits.take(extra) + 1
}

/// The pixels a match reaches back, where the first codes stand for those nearest above.
#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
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
#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
fn add(a: Pixel, b: Pixel) -> Pixel {
  array::from_fn(|i| a[i].wrapping_add(b[i]))
}

/// The average of each channel, rounded down.
#[cfg(not(target_arch = "wasm32"))]
#[inline(always)]
fn average(a: Pixel, b: Pixel) -> Pixel {
  let (a, b) = (u32::from_le_bytes(a), u32::from_le_bytes(b));

  ((a & b) + (((a ^ b) & 0xFEFE_FEFE) >> 1)).to_le_bytes()
}

/// The low bit of each lane of 16 bits, one for each channel.
#[cfg(not(target_arch = "wasm32"))]
const ONES: u64 = 0x0001_0001_0001_0001;

/// A pixel with a lane of 16 bits for each channel.
#[cfg(not(target_arch = "wasm32"))]
#[inline(always)]
fn lanes(pixel: Pixel) -> u64 {
  let pairs = u64::from(u32::from_le_bytes(pixel));
  let pairs = (pairs | (pairs << 16)) & 0x0000_FFFF_0000_FFFF;

  (pairs | (pairs << 8)) & (ONES * 0xFF)
}

/// The pixel, left or above, that is nearer to the gradient of the three around.
#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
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

#[cfg(target_arch = "wasm32")]
fn predict_run(pixels: &mut [Pixel], run: Range<usize>, width: usize, mode: u8) {
  predict_run_scalar(pixels, run, width, mode);
}

#[cfg(any(target_arch = "wasm32", test))]
fn predict_run_scalar(pixels: &mut [Pixel], run: Range<usize>, width: usize, mode: u8) {
  if mode == 0 || mode > 13 {
    for pixel in &mut pixels[run] {
      pixel[3] = pixel[3].wrapping_add(255);
    }
    return;
  }
  for index in run {
    let left = pixels[index - 1];
    if mode == 1 {
      pixels[index] = add(pixels[index], left);
      continue;
    }
    let above = pixels[index - width];
    let corner = pixels[index - width - 1];
    let right = pixels[index - width + 1];
    let predicted = if mode == 11 {
      select(left, above, corner)
    } else {
      array::from_fn(|c| predict_channel(left[c], above[c], corner[c], right[c], mode))
    };
    pixels[index] = add(pixels[index], predicted);
  }
}

#[cfg(not(target_arch = "wasm32"))]
#[optimize(speed)]
fn predict_run(pixels: &mut [Pixel], run: Range<usize>, width: usize, mode: u8) {
  /// Goes through the run with the pixels to the left, above, above to the left and to the right.
  #[cfg_attr(not(target_arch = "wasm32"), inline(always))]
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
#[cfg_attr(not(target_arch = "wasm32"), optimize(speed))]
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

/// Predicts a single channel for WebP lossless predictor modes `2..=10`, `12`, and `13`.
#[cfg(any(target_arch = "wasm32", test))]
fn predict_channel(left: u8, above: u8, corner: u8, right: u8, mode: u8) -> u8 {
  let avg = |a: u8, b: u8| ((u16::from(a) + u16::from(b)) >> 1) as u8;
  match mode {
    2 => above,
    3 => right,
    4 => corner,
    5..=10 => {
      const MEAN: [[u8; 4]; 6] = [
        [0, 3, 1, 1],
        [0, 0, 2, 2],
        [0, 0, 1, 1],
        [2, 2, 1, 1],
        [1, 1, 3, 3],
        [0, 2, 1, 3],
      ];
      let around = [left, above, corner, right];
      let [a, b, c, d] = MEAN[usize::from(mode - 5)];
      avg(
        avg(around[usize::from(a)], around[usize::from(b)]),
        avg(around[usize::from(c)], around[usize::from(d)]),
      )
    }
    12 => (i16::from(left) + i16::from(above) - i16::from(corner)).clamp(0, 255) as u8,
    13 => {
      let mean = i32::from(avg(left, above));
      (mean + (mean - i32::from(corner)) / 2).clamp(0, 255) as u8
    }
    _ => 0,
  }
}

/// Replaces the indices in green with their colors, which spreads the pixels to their full width.
#[cfg_attr(not(target_arch = "wasm32"), optimize(speed))]
fn unpack(
  plane: &mut Plane,
  (packed_width, width, height): (usize, usize, usize),
  packing: u32,
  palette: &[Pixel],
) {
  let bits = 8 >> packing;
  let mask = (1 << bits) - 1;
  if packing == 0 {
    for index in 0..plane.len() {
      let color = palette[usize::from(plane.green_at(index))];
      plane.set(index, color);
    }
    return;
  }

  plane.resize(width * height);
  // From the end, no pixel is written before the indices it lies on are read.
  for y in (0..height).rev() {
    for x in (0..width).rev() {
      let indices = u32::from(plane.green_at(y * packed_width + (x >> packing)));
      let shift = (x as u32 & ((1 << packing) - 1)) * bits;

      plane.set(y * width + x, palette[(indices >> shift & mask) as usize]);
    }
  }
}

#[cfg(test)]
mod tests {
  use super::{Pixel, predict, predict_run, predict_run_scalar, read_alpha, read_bare};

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

  struct BitWriter {
    bytes: Vec<u8>,
    acc: u64,
    bits: u32,
  }

  impl BitWriter {
    fn new() -> Self {
      Self {
        bytes: Vec::new(),
        acc: 0,
        bits: 0,
      }
    }

    fn write(&mut self, value: u64, count: u32) {
      self.acc |= (value & ((1u64 << count) - 1)) << self.bits;
      self.bits += count;
      while self.bits >= 8 {
        self.bytes.push(self.acc as u8);
        self.acc >>= 8;
        self.bits -= 8;
      }
    }

    fn write_simple_code(&mut self, symbols: &[u16]) {
      self.write(1, 1); // simple code
      match symbols {
        [a] => {
          self.write(0, 1); // 1 symbol
          if *a < 2 {
            self.write(0, 1);
            self.write(u64::from(*a), 1);
          } else {
            self.write(1, 1);
            self.write(u64::from(*a), 8);
          }
        }
        [a, b] => {
          self.write(1, 1); // 2 symbols
          if *a < 2 {
            self.write(0, 1);
            self.write(u64::from(*a), 1);
          } else {
            self.write(1, 1);
            self.write(u64::from(*a), 8);
          }
          self.write(u64::from(*b), 8);
        }
        _ => unreachable!(),
      }
    }

    fn finish(mut self) -> Vec<u8> {
      if self.bits > 0 {
        self.bytes.push(self.acc as u8);
      }
      self.bytes
    }
  }

  fn write_single_group_header(
    w: &mut BitWriter,
    cache_bits: u32,
    green_syms: &[u16],
    rba: [u16; 3],
  ) {
    if cache_bits > 0 {
      w.write(1, 1);
      w.write(u64::from(cache_bits), 4);
    } else {
      w.write(0, 1);
    }
    w.write(0, 1); // no meta-Huffman
    w.write_simple_code(green_syms);
    w.write_simple_code(&[rba[0]]);
    w.write_simple_code(&[rba[1]]);
    w.write_simple_code(&[rba[2]]);
    w.write_simple_code(&[0]); // distances
  }

  #[test]
  fn read_alpha_matches_full_decode_with_color_cache() {
    // 3x1 lossless stream with color cache (cache_bits = 1) and varying red channel (0 vs 128).
    // Pixel 0 writes [128, 17, 0, 255] into the cache, pixel 1 reads cache slot 0, and pixel 2
    // writes [0, 17, 0, 255]. Discarding red/blue/alpha would hash pixel 0 into the wrong slot.
    let mut w = BitWriter::new();
    w.write(0, 1); // no transforms
    w.write(1, 1); // has cache
    w.write(1, 4); // cache_bits = 1 (symbols 280 and 281)
    w.write(0, 1); // no meta-Huffman

    // Normal Huffman code for green (alphabet 282): give literal 17 and cache slot 0 (280) len 1.
    w.write(0, 1); // normal code for green
    w.write(0, 4); // 4 code-length symbols: 17, 18, 0, 1
    w.write(0, 3); // len(17) = 0
    w.write(2, 3); // len(18) = 2 (code 0b11)
    w.write(2, 3); // len(0) = 2 (code 0b01)
    w.write(1, 3); // len(1) = 1 (code 0b0)
    w.write(0, 1); // no max_symbol limit
    // 17 zeros, len 1 (sym 17), 138 zeros, 124 zeros, len 1 (sym 280), 1 zero (sym 281) = 282.
    w.write(0b11, 2);
    w.write(17 - 11, 7);
    w.write(0, 1);
    w.write(0b11, 2);
    w.write(138 - 11, 7);
    w.write(0b11, 2);
    w.write(124 - 11, 7);
    w.write(0, 1);
    w.write(0b01, 2);

    w.write_simple_code(&[0, 128]); // red: 0 or 128
    w.write_simple_code(&[0]); // blue: 0
    w.write_simple_code(&[255]); // alpha: 255
    w.write_simple_code(&[0]); // distances

    // Pixel 0: green=17 (0), red=128 (1); Pixel 1: cache slot 0 (1); Pixel 2: green=17 (0), red=0 (0).
    w.write(0, 1);
    w.write(1, 1);
    w.write(1, 1);
    w.write(0, 1);
    w.write(0, 1);
    let data = w.finish();

    let expected: Vec<u8> = read_bare(&data, (3, 1))
      .unwrap()
      .into_iter()
      .map(|pixel| pixel[1])
      .collect();
    let actual = read_alpha(&data, (3, 1)).unwrap();
    assert_eq!(actual, expected);
  }

  #[test]
  fn read_alpha_matches_full_decode_with_palette_and_predictor_11() {
    // Inverse order applies Palette first, then Predictor mode 11 (Select) on unpacked RGBA pixels.
    // Palette colors: 0=[0,10,0,255], 1=[0,30,0,255], 2=[200,40,0,255].
    // With corner=1, above=0, left=2: green-only picks above (g=10), full RGBA picks left (g=40).
    let mut w = BitWriter::new();

    // Transform 1: Predictor (block_bits = 2, mode = 11)
    w.write(1, 1);
    w.write(0, 2);
    w.write(0, 3);
    w.write(0, 1);
    w.write_simple_code(&[11]);
    w.write_simple_code(&[0]);
    w.write_simple_code(&[0]);
    w.write_simple_code(&[255]);
    w.write_simple_code(&[0]);

    // Transform 2: Palette with 3 colors (packing = 2 -> 4 pixels per packed pixel)
    w.write(1, 1);
    w.write(3, 2);
    w.write(2, 8);
    w.write(0, 1); // no cache
    w.write_simple_code(&[10, 20]); // green deltas
    w.write_simple_code(&[0, 200]); // red deltas
    w.write_simple_code(&[0]); // blue deltas
    w.write_simple_code(&[255, 0]); // alpha deltas
    w.write_simple_code(&[0]); // distances
    // Color 0: g=10, r=0, a=255; Color 1: g+=20, r+=0, a+=0; Color 2: g+=10, r+=200, a+=0.
    w.write(0, 1);
    w.write(0, 1);
    w.write(0, 1);
    w.write(1, 1);
    w.write(0, 1);
    w.write(1, 1);
    w.write(0, 1);
    w.write(1, 1);
    w.write(1, 1);

    w.write(0, 1); // no more transforms
    // 2x2 unpacked -> 1x2 packed: row 0 = (color 1, color 0) -> 1; row 1 = (color 2, color 0) -> 2.
    write_single_group_header(&mut w, 0, &[1, 2], [0, 0, 255]);
    w.write(0, 1);
    w.write(1, 1);
    let data = w.finish();

    let expected: Vec<u8> = read_bare(&data, (2, 2))
      .unwrap()
      .into_iter()
      .map(|pixel| pixel[1])
      .collect();
    let actual = read_alpha(&data, (2, 2)).unwrap();
    assert_eq!(actual, expected);
  }

  #[test]
  fn wasm_predict_run_matches_native_for_all_16_modes() {
    let width = 4;
    let initial: Vec<Pixel> = (0..12)
      .map(|i| {
        let v = (i * 37 + 13) as u8;
        [v, v.wrapping_mul(3), v.wrapping_add(91), v ^ 0x5a]
      })
      .collect();

    for mode in 0u8..16 {
      let mut native = initial.clone();
      let mut wasm = initial.clone();
      // Row 1 columns 1..4 (includes last column where `index - width + 1` wraps to row 1 col 0)
      predict_run(&mut native, width + 1..2 * width, width, mode);
      predict_run_scalar(&mut wasm, width + 1..2 * width, width, mode);
      assert_eq!(wasm, native, "mode={mode}");
    }
  }
}
