//! Baseline JPEG with adaptive AC quantization and optimized Huffman tables, ITU T.81.
//! <https://www.w3.org/Graphics/JPEG/itu-t81.pdf>

use std::{
  array,
  io::{self, Write},
};

use takumi_core::cpu::dispatch;

use crate::{
  mul_div_255,
  write::{Sink, is_opaque_bytes},
};

/// Most tokens held before the Huffman tables are settled, 16 MB of them. A larger picture codes
/// the rest with the tables its first part gave, in constant memory.
const MAX_HELD_TOKENS: usize = 1 << 22;

const CONST_BITS: u32 = 13;
const PASS1_BITS: u32 = 2;

/// The index in its block of each coefficient of a zigzag scan.
const ZIGZAG: [u8; 64] = [
  0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
  13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52,
  45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

/// The place in the zigzag scan of each coefficient of a block.
const SCANNED: [u8; 64] = {
  let mut places = [0; 64];
  let mut place = 0;

  while place < 64 {
    places[ZIGZAG[place] as usize] = place as u8;
    place += 1;
  }
  places
};

/// T.81 Annex K's quantization tables for quality 50, in rows.
const LUMA_QUANT: [u8; 64] = [
  16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69, 56,
  14, 17, 22, 29, 51, 87, 80, 62, 18, 22, 37, 56, 68, 109, 103, 77, 24, 35, 55, 64, 81, 104, 113,
  92, 49, 64, 78, 87, 103, 121, 120, 101, 72, 92, 95, 98, 112, 100, 103, 99,
];
const CHROMA_QUANT: [u8; 64] = [
  17, 18, 24, 47, 99, 99, 99, 99, 18, 21, 26, 66, 99, 99, 99, 99, 24, 26, 56, 99, 99, 99, 99, 99,
  47, 66, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
  99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
];

/// Eight rows of eight values.
type Block = [i16; 64];

/// Writes `rgba`, rows of `width` pixels blended over black, at `quality` from 1 to 100.
pub(crate) fn write_jpeg(
  rgba: &[u8],
  (width, height): (u16, u16),
  quality: u8,
  destination: &mut Sink<'_>,
) -> io::Result<()> {
  write_holding(rgba, (width, height), quality, destination, MAX_HELD_TOKENS)
}

#[cfg_attr(target_arch = "wasm32", optimize(size))]
fn write_holding(
  rgba: &[u8],
  (width, height): (u16, u16),
  quality: u8,
  destination: &mut Sink<'_>,
  max_held_tokens: usize,
) -> io::Result<()> {
  let picture = Picture {
    pixels: rgba.as_chunks::<4>().0,
    width: width.into(),
    height: height.into(),
  };
  let quant = [LUMA_QUANT, CHROMA_QUANT].map(|table| QuantTable::new(&table, quality));
  let mut tokens = Tokens::default();
  let mut scan = None;
  let mut coder = BlockCoder::default();

  if picture.pixels.len() != picture.width * picture.height || rgba.is_empty() {
    return Err(io::Error::from(io::ErrorKind::InvalidInput));
  }

  let opaque = is_opaque_bytes(rgba);
  let mut blended = Vec::new();

  for y in (0..picture.height).step_by(8) {
    let blended_picture;
    let (source, row_y) = if opaque {
      (&picture, y)
    } else {
      let strip_end = (y + 8).min(picture.height);
      let strip = &picture.pixels[y * picture.width..strip_end * picture.width];

      if is_opaque_bytes(strip.as_flattened()) {
        (&picture, y)
      } else {
        blend_over_black(strip, &mut blended);
        blended_picture = Picture {
          pixels: &blended,
          width: picture.width,
          height: strip_end - y,
        };
        (&blended_picture, 0)
      }
    };
    dispatch(
      #[inline(always)]
      || coder.read_row(source, row_y, &quant, &mut tokens),
    );

    if scan.is_some() || tokens.list.len() > max_held_tokens {
      let scan = match &mut scan {
        Some(scan) => scan,
        None => {
          tokens.count_every_symbol();
          scan.insert(Scan::start(&tokens, (width, height), &quant))
        }
      };

      scan.write(&mut tokens);
      destination.write_all(&scan.bytes)?;
      scan.bytes.clear();
    }
  }

  let mut scan = scan.unwrap_or_else(|| Scan::start(&tokens, (width, height), &quant));

  scan.write(&mut tokens);
  scan.end();
  destination.write_all(&scan.bytes)
}

#[cold]
#[inline(never)]
fn blend_over_black(strip: &[[u8; 4]], blended: &mut Vec<[u8; 4]>) {
  blended.clear();
  blended.extend(
    strip
      .iter()
      .map(|&[r, g, b, a]| [mul_div_255(r, a), mul_div_255(g, a), mul_div_255(b, a), 255]),
  );
}

struct Picture<'a> {
  pixels: &'a [[u8; 4]],
  width: usize,
  height: usize,
}

impl Picture<'_> {
  /// Eight rows with the last repeated below the bottom edge.
  fn rows(&self, y: usize) -> [&[[u8; 4]]; 8] {
    array::from_fn(|row| {
      let start = (y + row).min(self.height - 1) * self.width;
      &self.pixels[start..start + self.width]
    })
  }
}

/// A quantization table, with what divides by its steps in 16-bit lanes.
struct QuantTable {
  steps: [u8; 64],
  /// `compute_reciprocal` of eight times each step, since the transform scales by eight.
  /// <https://github.com/libjpeg-turbo/libjpeg-turbo/blob/main/src/jcdctmgr.c>
  reciprocals: [u16; 64],
  corrections: [u16; 64],
  scales: [u16; 64],
  zero_limits: [[u16; 64]; 4],
}

impl QuantTable {
  #[cfg_attr(target_arch = "wasm32", optimize(size))]
  fn new(base: &[u8; 64], quality: u8) -> Self {
    let quality = u32::from(quality.clamp(1, 100));
    let scale = if quality < 50 {
      5000 / quality
    } else {
      200 - quality * 2
    };
    let steps = base.map(|step| ((u32::from(step) * scale + 50) / 100).clamp(1, 255) as u8);
    let mut table = Self {
      steps,
      reciprocals: [0; 64],
      corrections: [0; 64],
      scales: [0; 64],
      zero_limits: [[0; 64]; 4],
    };

    for (index, step) in steps.into_iter().enumerate() {
      let divisor = u32::from(step) * 8;
      let mut shift = 16 + divisor.ilog2();
      let mut reciprocal = (1 << shift) / divisor;
      let remainder = (1 << shift) % divisor;
      let mut correction = divisor / 2;

      if remainder == 0 {
        reciprocal >>= 1;
        shift -= 1;
      } else if remainder <= divisor / 2 {
        correction += 1;
      } else {
        reciprocal += 1;
      }

      table.reciprocals[index] = reciprocal as u16;
      table.corrections[index] = correction as u16;
      table.scales[index] = (1u32 << (32 - shift)) as u16;
      if index != 0 {
        for (class, limits) in table.zero_limits.iter_mut().enumerate() {
          limits[index] = (divisor / 2 + divisor * class as u32 / 24) as u16;
        }
      }
    }

    table
  }

  #[cfg_attr(target_arch = "wasm32", inline(never))]
  #[cfg_attr(not(target_arch = "wasm32"), inline(always))]
  #[optimize(speed)]
  fn quantize(&self, block: &mut Block) {
    let activity = block[1..8]
      .iter()
      .chain([&block[8], &block[16]])
      .map(|v| u32::from(v.unsigned_abs()))
      .sum::<u32>();
    let limits = &self.zero_limits[(activity / 128).min(3) as usize];
    let factors = self
      .reciprocals
      .iter()
      .zip(&self.corrections)
      .zip(&self.scales);

    for ((value, ((&reciprocal, &correction), &scale)), &limit) in
      block.iter_mut().zip(factors).zip(limits)
    {
      let high = |a: u16, b: u16| ((u32::from(a) * u32::from(b)) >> 16) as u16;
      let size = value.unsigned_abs().wrapping_add(correction);
      let quotient = high(high(size, reciprocal), scale) as i16;
      let sign = *value >> 15;

      *value = if value.unsigned_abs() < limit {
        0
      } else {
        (quotient ^ sign).wrapping_sub(sign)
      };
    }
  }
}

/// The symbols of a scan in order, before their codes are known.
struct Tokens {
  /// The value bits that follow the symbol, the symbol from bit 16, and its [`Table`] from bit 24.
  list: Vec<u32>,
  /// How often each symbol of each table comes, by bits 16 to 25 of its token.
  counts: Box<[u32; 1024]>,
}

/// The Huffman tables of luma and chroma.
#[derive(Clone, Copy)]
enum Table {
  LumaDc,
  LumaAc,
  ChromaDc,
  ChromaAc,
}

impl Table {
  #[inline(always)]
  fn component(index: usize) -> (Self, Self) {
    if index == 0 {
      (Self::LumaDc, Self::LumaAc)
    } else {
      (Self::ChromaDc, Self::ChromaAc)
    }
  }

  const ALL: [Self; 4] = [Self::LumaDc, Self::LumaAc, Self::ChromaDc, Self::ChromaAc];

  /// The class and slot a Huffman segment names the table by.
  fn id(self) -> u8 {
    match self {
      Self::LumaDc => 0x00,
      Self::LumaAc => 0x10,
      Self::ChromaDc => 0x01,
      Self::ChromaAc => 0x11,
    }
  }
}

impl Default for Tokens {
  fn default() -> Self {
    Self {
      list: Vec::new(),
      counts: Box::new([0; 1024]),
    }
  }
}

impl Tokens {
  /// Adds the symbol of `value`, after `run` zeros.
  #[inline(always)]
  fn push(&mut self, table: Table, run: u32, value: i32) {
    let size = 32 - value.unsigned_abs().leading_zeros();
    let bits = (value + (value >> 31)) as u32 & ((1 << size) - 1);
    let symbol = (table as u32) << 8 | run << 4 | size;

    self.counts[symbol as usize & 1023] += 1;
    self.list.push(symbol << 16 | bits);
  }

  /// Gives every symbol of an 8-bit picture a code, for blocks that are yet to come.
  #[cfg_attr(target_arch = "wasm32", optimize(size))]
  fn count_every_symbol(&mut self) {
    for table in Table::ALL {
      let most = match table {
        Table::LumaDc | Table::ChromaDc => (0, 11),
        Table::LumaAc | Table::ChromaAc => (15, 10),
      };

      for run in 0..=most.0 {
        for size in 0..=most.1 {
          self.counts[(table as usize) << 8 | run << 4 | size] += 1;
        }
      }
    }
  }
}

/// Turns blocks of pixels into tokens.
#[derive(Default)]
struct BlockCoder {
  /// The DC coefficients of the block before.
  dc: [i16; 3],
}

impl BlockCoder {
  #[cfg_attr(target_arch = "wasm32", optimize(speed), inline(never))]
  #[cfg_attr(not(target_arch = "wasm32"), inline(always))]
  fn read_row(
    &mut self,
    picture: &Picture,
    y: usize,
    quant: &[QuantTable; 2],
    tokens: &mut Tokens,
  ) {
    let rows = picture.rows(y);
    let mut previous = None;

    for x in (0..picture.width).step_by(8) {
      let mut edge = [[[0; 4]; 8]; 8];
      let block = if x + 8 <= picture.width {
        rows.map(|row| &row.as_chunks::<8>().0[x / 8])
      } else {
        for (out, row) in edge.iter_mut().zip(rows) {
          let tail = &row[x..];
          out.fill(tail[tail.len() - 1]);
          out[..tail.len()].copy_from_slice(tail);
        }
        edge.each_ref()
      };
      let color = u32::from_le_bytes(block[0][0]) << 8;
      let mut difference = 0;
      for row in block {
        for &pixel in row {
          difference |= u32::from_le_bytes(pixel) << 8 ^ color;
        }
      }

      if difference == 0 {
        let values = ycc_from_rgb(&[block[0][0]]);
        for (component, [sample]) in values.into_iter().enumerate() {
          let (dc, ac) = Table::component(component);
          let delta = if previous == Some(color) {
            0
          } else {
            let step = i32::from(quant[component.min(1)].steps[0]);
            let value = i32::from(sample) * 8;
            let value = value.signum() * ((value.abs() + step / 2) / step);
            let delta = value - i32::from(self.dc[component]);
            self.dc[component] = value as i16;
            delta
          };
          tokens.push(dc, 0, delta);
          tokens.push(ac, 0, 0);
        }
        previous = Some(color);
        continue;
      }
      previous = None;
      let mut planes = [[0; 64]; 3];
      for (row, pixels) in block.into_iter().enumerate() {
        for (plane, values) in planes.iter_mut().zip(ycc_from_rgb(pixels)) {
          plane[row * 8..][..8].copy_from_slice(&values);
        }
      }
      for (component, plane) in planes.iter_mut().enumerate() {
        transform(plane);
        quant[component.min(1)].quantize(plane);
        self.push_block(component, plane, tokens);
      }
    }
  }

  #[inline(always)]
  fn push_block(&mut self, component: usize, block: &Block, tokens: &mut Tokens) {
    let (dc, ac) = Table::component(component);
    tokens.push(dc, 0, i32::from(block[0]) - i32::from(self.dc[component]));
    self.dc[component] = block[0];

    let mut left = nonzero_in_zigzag(block) & !1;
    let mut next = 1;

    while left != 0 {
      let index = left.trailing_zeros();
      let mut run = index - next;

      while run > 15 {
        tokens.push(ac, 15, 0);
        run -= 16;
      }
      tokens.push(ac, run, block[usize::from(ZIGZAG[index as usize])].into());
      next = index + 1;
      left &= left - 1;
    }
    if next < 64 {
      tokens.push(ac, 0, 0);
    }
  }
}

/// A bit for each coefficient that is not zero, the first of the zigzag scan lowest.
#[inline(always)]
fn nonzero_in_zigzag(block: &Block) -> u64 {
  let mut left = 0;

  for (row, values) in (0..).zip(block.as_chunks::<8>().0) {
    // The product gathers the lowest bit of each byte in the top one.
    let bytes = u64::from_le_bytes(values.map(|value| u8::from(value != 0)));

    left |= (bytes.wrapping_mul(0x0102_0408_1020_4080) >> 56) << (row * 8);
  }

  let mut bits = 0;

  while left != 0 {
    bits |= 1 << SCANNED[left.trailing_zeros() as usize];
    left &= left - 1;
  }
  bits
}

/// `jccolor.c`'s conversion, less the 128 the transform takes off.
/// <https://github.com/libjpeg-turbo/libjpeg-turbo/blob/main/src/jccolor.c>
#[inline(always)]
fn ycc_from_rgb<const N: usize>(pixels: &[[u8; 4]; N]) -> [[i16; N]; 3] {
  let (mut luma, mut blue, mut red) = ([0; N], [0; N], [0; N]);

  for index in 0..N {
    let [r, g, b, _] = pixels[index].map(i16::from);
    // Each factor fits 16 bits, so those of 2^15 and more are split in two.
    let mul = |value: i16, by: i16| i32::from(value) * i32::from(by);

    luma[index] = ((mul(r, 19595) + mul(g, 19235) + mul(g, 19235) + mul(b, 7471) + (1 << 15)) >> 16)
      as i16
      - 128;
    blue[index] = ((mul(r, -11059) + mul(g, -21709) + mul(b, 16384) + mul(b, 16384) + (1 << 15)
      - 1)
      >> 16) as i16;
    red[index] = ((mul(r, 16384) + mul(r, 16384) + mul(g, -27439) + mul(b, -5329) + (1 << 15) - 1)
      >> 16) as i16;
  }

  [luma, blue, red]
}

/// The cosine transform of `jpeg_fdct_islow`, along the rows and then the columns.
/// <https://github.com/libjpeg-turbo/libjpeg-turbo/blob/main/src/jfdctint.c>
#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
#[cfg_attr(target_arch = "wasm32", optimize(speed), inline(never))]
fn transform(block: &mut Block) {
  let rows = transform_columns(&transpose(*block), true);

  *block = transform_columns(&transpose(rows), false);
}

/// The factors are those of `jpeg_fdct_islow`, each pair that shares an input multiplied out as in
/// `jsimd_fdct_islow`. The loop over the columns is outermost so that it vectorizes.
#[inline(always)]
fn transform_columns(block: &Block, is_first: bool) -> Block {
  let mut out = [0; 64];
  let shift = if is_first {
    CONST_BITS - PASS1_BITS
  } else {
    CONST_BITS + PASS1_BITS
  };
  let narrow = |value: i32| ((value + (1 << (shift - 1))) >> shift) as i16;
  let scale = |value: i16| {
    if is_first {
      value << PASS1_BITS
    } else {
      (value + (1 << (PASS1_BITS - 1))) >> PASS1_BITS
    }
  };
  let dot = |a: i16, by_a: i16, b: i16, by_b: i16| {
    i32::from(a) * i32::from(by_a) + i32::from(b) * i32::from(by_b)
  };

  for x in 0..8 {
    let row = |y: usize| block[y * 8 + x];
    let (sum0, sum1, sum2, sum3) = (
      row(0) + row(7),
      row(1) + row(6),
      row(2) + row(5),
      row(3) + row(4),
    );
    let (odd0, odd1, odd2, odd3) = (
      row(0) - row(7),
      row(1) - row(6),
      row(2) - row(5),
      row(3) - row(4),
    );
    let (even0, even1, even2, even3) = (sum0 + sum3, sum1 + sum2, sum1 - sum2, sum0 - sum3);

    out[x] = scale(even0 + even1);
    out[32 + x] = scale(even0 - even1);
    out[16 + x] = narrow(dot(even3, 4433 + 6270, even2, 4433));
    out[48 + x] = narrow(dot(even3, 4433, even2, 4433 - 15137));

    let (z3, z4) = (odd3 + odd1, odd2 + odd0);
    let (z3, z4) = (
      dot(z3, 9633 - 16069, z4, 9633),
      dot(z3, 9633, z4, 9633 - 3196),
    );

    out[8 + x] = narrow(dot(odd0, 12299 - 7373, odd3, -7373) + z4);
    out[24 + x] = narrow(dot(odd1, 25172 - 20995, odd2, -20995) + z3);
    out[40 + x] = narrow(dot(odd2, 16819 - 20995, odd1, -20995) + z4);
    out[56 + x] = narrow(dot(odd3, 2446 - 7373, odd0, -7373) + z3);
  }

  out
}

/// Swaps rows and columns, by interleaving the halves of the block three times.
#[inline(always)]
fn transpose(mut block: Block) -> Block {
  for _ in 0..3 {
    let mut out = [0; 64];

    for row in 0..4 {
      for x in 0..8 {
        out[row * 16 + x * 2] = block[row * 8 + x];
        out[row * 16 + x * 2 + 1] = block[32 + row * 8 + x];
      }
    }
    block = out;
  }

  block
}

/// The file as written so far, up to its coded blocks.
struct Scan {
  bytes: Vec<u8>,
  /// A code shifted past its value bits, with the total length from bit 26.
  /// AC has up to 16 code and 10 value bits. DC has only 12 symbols and up to 11 value bits.
  codes: Box<[u32; 1024]>,
  /// The last `count` bits are yet to be written.
  bits: u64,
  count: u32,
}

impl Scan {
  /// Writes the segments ahead of the coded blocks, with Huffman tables made for `tokens`.
  #[cfg_attr(target_arch = "wasm32", optimize(size))]
  fn start(tokens: &Tokens, (width, height): (u16, u16), quant: &[QuantTable; 2]) -> Self {
    let mut scan = Self {
      bytes: vec![0xFF, 0xD8],
      codes: Box::new([0; 1024]),
      bits: 0,
      count: 0,
    };

    // JFIF 1.01, of pixels as wide as they are high.
    scan.segment(0xE0, &[b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0"]);
    for (slot, table) in (0..).zip(quant) {
      scan.segment(
        0xDB,
        &[
          &[slot],
          &ZIGZAG.map(|place| table.steps[usize::from(place)]),
        ],
      );
    }

    let ([h1, h0], [w1, w0]) = (height.to_be_bytes(), width.to_be_bytes());

    // Three components, none subsampled, chroma with the second quantization table.
    scan.segment(
      0xC0,
      &[&[8, h1, h0, w1, w0, 3, 1, 0x11, 0, 2, 0x11, 1, 3, 0x11, 1]],
    );
    for table in Table::ALL {
      let base = (table as usize) << 8;
      let (lengths, symbols) = huffman_code(&tokens.counts[base..base + 256]);
      let mut code = 0;
      let mut next = symbols.iter();

      for (length, &count) in (1..).zip(&lengths) {
        for &symbol in next.by_ref().take(count.into()) {
          let size = u32::from(symbol & 15);
          scan.codes[base + usize::from(symbol)] = (length + size) << 26 | code << size;
          code += 1;
        }
        code <<= 1;
      }
      scan.segment(0xC4, &[&[table.id()], &lengths, &symbols]);
    }
    scan.segment(0xDA, &[&[3, 1, 0x00, 2, 0x11, 3, 0x11, 0, 63, 0]]);
    scan
  }

  #[cfg_attr(target_arch = "wasm32", optimize(size))]
  fn segment(&mut self, marker: u8, parts: &[&[u8]]) {
    let length = parts.iter().map(|part| part.len()).sum::<usize>() + 2;

    self.bytes.extend([0xFF, marker]);
    self.bytes.extend((length as u16).to_be_bytes());
    for part in parts {
      self.bytes.extend_from_slice(part);
    }
  }

  /// Codes `tokens`, and leaves them empty.
  #[optimize(speed)]
  fn write(&mut self, tokens: &mut Tokens) {
    self.bytes.reserve(tokens.list.len());

    for token in tokens.list.drain(..) {
      let code = self.codes[(token >> 16) as usize & 1023];

      self.put((code & ((1 << 26) - 1)) | token & 0xFFFF, code >> 26);
    }
  }

  /// Adds the low `count` bits of `value`, 32 at most.
  #[inline(always)]
  fn put(&mut self, value: u32, count: u32) {
    self.bits = self.bits << count | u64::from(value);
    self.count += count;

    if self.count >= 32 {
      self.count -= 32;

      let word = (self.bits >> self.count) as u32;

      // No byte is 0xFF when none of the inverted bytes is zero.
      if (!word).wrapping_sub(0x0101_0101) & word & 0x8080_8080 == 0 {
        self.bytes.extend_from_slice(&word.to_be_bytes());
      } else {
        self.put_bytes(&word.to_be_bytes());
      }
    }
  }

  /// Adds bytes of the scan, where a zero tells 0xFF from a marker.
  fn put_bytes(&mut self, bytes: &[u8]) {
    for &byte in bytes {
      self.bytes.push(byte);
      if byte == 0xFF {
        self.bytes.push(0);
      }
    }
  }

  /// Fills the last byte with ones, and ends the picture.
  #[cfg_attr(target_arch = "wasm32", optimize(size))]
  fn end(&mut self) {
    let padding = (8 - self.count % 8) % 8;
    let count = (self.count + padding) / 8;
    let bits = self.bits << padding | ((1 << padding) - 1);
    let bytes = (bits as u32).to_be_bytes();

    self.put_bytes(&bytes[4 - count as usize..]);
    self.bytes.extend([0xFF, 0xD9]);
  }
}

/// `jpeg_gen_optimal_table`, how many codes have each length from 1 to 16, and the symbols in the
/// order of their codes.
/// <https://github.com/libjpeg-turbo/libjpeg-turbo/blob/main/src/jchuff.c>
#[cfg_attr(target_arch = "wasm32", optimize(size))]
fn huffman_code(counts: &[u32]) -> ([u8; 16], Vec<u8>) {
  /// Longer than any code 257 symbols can take before it is cut to 16 bits.
  const MAX_LENGTH: usize = 257;

  // Symbol 256 takes the code of all ones, which T.81 leaves unused.
  let mut weights = [0u64; MAX_LENGTH];
  let mut lengths = [0usize; MAX_LENGTH];
  let mut next = [MAX_LENGTH; MAX_LENGTH];

  for (weight, &count) in weights.iter_mut().zip(counts) {
    *weight = u64::from(count);
  }
  weights[256] = 1;
  loop {
    // Break ties in favor of the higher symbol.
    let (mut first, mut second) = (MAX_LENGTH, MAX_LENGTH);
    let (mut lightest, mut runner_up) = (u64::MAX, u64::MAX);
    for (index, &weight) in weights.iter().enumerate() {
      if weight == 0 {
        continue;
      }
      if weight <= lightest {
        (second, runner_up) = (first, lightest);
        (first, lightest) = (index, weight);
      } else if weight <= runner_up {
        (second, runner_up) = (index, weight);
      }
    }
    if second == MAX_LENGTH {
      break;
    }
    weights[first] += weights[second];
    weights[second] = 0;

    // Each tree is a list of symbols rooted at its first symbol.
    while next[first] != MAX_LENGTH {
      lengths[first] += 1;
      first = next[first];
    }
    lengths[first] += 1;
    next[first] = second;
    while second != MAX_LENGTH {
      lengths[second] += 1;
      second = next[second];
    }
  }

  let mut per_length = [0u32; MAX_LENGTH + 1];

  for &length in lengths.iter().filter(|&&length| length > 0) {
    per_length[length] += 1;
  }

  // T.81 K.2's figure K.3: a pair of codes too long becomes one shorter, and the other takes half
  // of a still shorter one.
  for length in (17..=MAX_LENGTH).rev() {
    while per_length[length] > 0 {
      let mut shorter = length - 2;

      while per_length[shorter] == 0 {
        shorter -= 1;
      }
      per_length[length] -= 2;
      per_length[length - 1] += 1;
      per_length[shorter + 1] += 2;
      per_length[shorter] -= 1;
    }
  }
  // Symbol 256 has the longest code, which goes.
  if let Some(count) = per_length[..=16].iter_mut().rev().find(|count| **count > 0) {
    *count -= 1;
  }

  let mut symbols: Vec<usize> = (0..256).filter(|&symbol| lengths[symbol] > 0).collect();

  symbols.sort_by_key(|&symbol| lengths[symbol]);

  let mut out = [0; 16];

  for (out, &count) in out.iter_mut().zip(&per_length[1..]) {
    *out = count as u8;
  }
  (
    out,
    symbols.into_iter().map(|symbol| symbol as u8).collect(),
  )
}

#[cfg(test)]
mod tests {
  use takumi_core::resources::image::ImageSource;

  use super::{
    BlockCoder, CHROMA_QUANT, LUMA_QUANT, Picture, QuantTable, Sink, Tokens, transform,
    write_holding, ycc_from_rgb,
  };

  /// The RGBA of a file the `cjpeg` references were made from.
  fn rgba() -> Vec<u8> {
    include_bytes!("../../takumi-core/tests/jpeg/444.ppm")[b"P6\n35 21\n255\n".len()..]
      .as_chunks::<3>()
      .0
      .iter()
      .flat_map(|&[red, green, blue]| [red, green, blue, 255])
      .collect()
  }

  fn write(max_held_tokens: usize) -> Vec<u8> {
    let mut bytes = Vec::new();

    write_holding(
      &rgba(),
      (35, 21),
      75,
      &mut Sink(&mut |part| {
        bytes.extend_from_slice(part);
        Ok(())
      }),
      max_held_tokens,
    )
    .unwrap();
    bytes
  }

  #[test]
  fn adaptive_quantization_matches_reference() {
    assert!(write(usize::MAX) == include_bytes!("../../takumi-core/tests/jpeg/adaptive.jpg"));
  }

  #[test]
  fn solid_blocks_match_the_full_transform_at_every_quality() {
    let mut coder = BlockCoder::default();
    let pixels = [[17, 64, 230, 255]; 64];
    let picture = Picture {
      pixels: &pixels,
      width: 8,
      height: 8,
    };
    for quality in 1..=100 {
      let quant = [LUMA_QUANT, CHROMA_QUANT].map(|table| QuantTable::new(&table, quality));
      let mut reference = BlockCoder { dc: coder.dc };
      let mut expected = Tokens::default();
      let mut actual = Tokens::default();
      for (component, mut block) in ycc_from_rgb(&pixels).into_iter().enumerate() {
        transform(&mut block);
        quant[component.min(1)].quantize(&mut block);
        reference.push_block(component, &block, &mut expected);
      }
      coder.read_row(&picture, 0, &quant, &mut actual);
      assert_eq!(actual.list, expected.list, "quality {quality}");
    }
  }

  #[test]
  fn tables_settled_early_keep_every_pixel() {
    let pixels = |bytes: Vec<u8>| {
      let Ok(ImageSource::Bitmap(picture)) = ImageSource::from_bytes(&bytes) else {
        panic!("not a still picture");
      };

      picture.data().to_vec()
    };

    for held in [0, 500] {
      assert!(pixels(write(held)) == pixels(write(usize::MAX)));
    }
  }

  #[test]
  fn translucent_pixels_blend_over_black() {
    let encode = |rgba: &[u8], size: (u16, u16)| {
      let mut bytes = Vec::new();
      write_holding(
        rgba,
        size,
        95,
        &mut Sink(&mut |part| {
          bytes.extend_from_slice(part);
          Ok(())
        }),
        usize::MAX,
      )
      .unwrap();
      let Ok(ImageSource::Bitmap(picture)) = ImageSource::from_bytes(&bytes) else {
        panic!("not a still picture");
      };
      picture.data().to_vec()
    };

    // Transparent colored pixels encode as black, not their straight RGB channels.
    let transparent: Vec<u8> = [[255, 0, 0, 0], [0, 255, 0, 0]]
      .into_iter()
      .cycle()
      .take(16 * 16)
      .flatten()
      .collect();
    let decoded_transparent = encode(&transparent, (16, 16));
    assert!(
      decoded_transparent
        .as_chunks::<4>()
        .0
        .iter()
        .all(|p| p[0] <= 2 && p[1] <= 2 && p[2] <= 2),
      "transparent pixels should decode as black"
    );

    // A block where RGB is identical across all pixels but alpha varies must not collapse into
    // a solid white block; the 10% alpha half should decode near 26, not 255.
    let mut split = Vec::with_capacity(16 * 16 * 4);
    for y in 0..16 {
      for x in 0..16 {
        let alpha = if x < 8 { 255 } else { 26 };
        let _ = y;
        split.extend_from_slice(&[255, 255, 255, alpha]);
      }
    }
    let decoded_split = encode(&split, (16, 16));
    let left = decoded_split.as_chunks::<4>().0[4 * 16 + 4];
    let right = decoded_split.as_chunks::<4>().0[4 * 16 + 12];
    assert!(left[0] > 240, "opaque half should stay bright: {left:?}");
    assert!(
      (16..=36).contains(&right[0]),
      "10% white over black should decode near 26: {right:?}"
    );
  }
}
