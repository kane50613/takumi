//! Writes JPEG images in sequential scans of 8-bit YCbCr at full size, as the
//! [specification](https://www.w3.org/Graphics/JPEG/itu-t81.pdf) describes them.

use crate::resources::jpeg_reader::{ZIGZAG, standard_code};

/// The quantization tables of Annex K, for luma and chroma, by rows.
const QUANTIZATION: [[u8; 64]; 2] = [
  [
    16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69, 56,
    14, 17, 22, 29, 51, 87, 80, 62, 18, 22, 37, 56, 68, 109, 103, 77, 24, 35, 55, 64, 81, 104, 113,
    92, 49, 64, 78, 87, 103, 121, 120, 101, 72, 92, 95, 98, 112, 100, 103, 99,
  ],
  [
    17, 18, 24, 47, 99, 99, 99, 99, 18, 21, 26, 66, 99, 99, 99, 99, 24, 26, 56, 99, 99, 99, 99, 99,
    47, 66, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
  ],
];

/// The bits of fraction in a reciprocal of a quantization step.
const RECIPROCAL_BITS: u32 = 15;

/// The coefficients of a block, in the order a scan gives them.
type Block = [i16; 64];

/// A JPEG file of rows of RGBA, whose alpha is ignored. `None` unless the rows have at least
/// one pixel across and down.
/// `optimizes` builds Huffman codes for the image, which holds all of its coefficients until then.
pub fn encode_jpeg(
  rgba: &[u8],
  (width, height): (u16, u16),
  quality: u8,
  optimizes: bool,
) -> Option<Vec<u8>> {
  let count = usize::from(width) * usize::from(height);

  if count == 0 || rgba.len() != count * 4 {
    return None;
  }

  let steps = QUANTIZATION.map(|table| Steps::new(&table, quality));
  let pixels = Pixels {
    pixels: rgba.as_chunks().0,
    width: usize::from(width),
    height: usize::from(height),
  };
  let mut codes = [0, 1].map(|index| {
    [false, true].map(|is_ac| {
      let (counts, symbols) = standard_code(is_ac, index).unwrap_or_default();

      Code::new(counts, symbols)
    })
  });
  let mut file = File(b"\xFF\xD8\xFF\xE0\0\x10JFIF\0\x01\x02\0\0\x01\0\x01\0\0".to_vec());

  if !optimizes {
    file.write_headers((width, height), &steps, &codes);
    file.write_scan_header(&[0, 1, 2]);

    let mut bits = Bits::new(file.0);
    let mut previous = [0; 3];

    pixels.for_each_block(&steps, |blocks| {
      for (component, block) in blocks.iter().enumerate() {
        bits.write_block(block, previous[component], &codes[component.min(1)]);
        previous[component] = block[0];
      }
    });
    file = File(bits.finish());
  } else {
    let mut blocks = Vec::with_capacity(pixels.width.div_ceil(8) * pixels.height.div_ceil(8));

    pixels.for_each_block(&steps, |block| blocks.push(*block));

    let component = |index: usize| {
      let mut previous = 0;

      blocks.iter().map(move |blocks| {
        let block = &blocks[index];

        (block, std::mem::replace(&mut previous, block[0]))
      })
    };

    for (codes, components) in codes.iter_mut().zip([0..1, 1..3]) {
      let mut counts = [[0; 257]; 2];

      for (block, previous) in components.flat_map(component) {
        for_each_symbol(block, previous, |is_ac, symbol, _, _| {
          counts[usize::from(is_ac)][usize::from(symbol)] += 1;
        });
      }
      *codes = counts.map(Code::for_counts);
    }

    file.write_headers((width, height), &steps, &codes);
    for index in 0..3 {
      file.write_scan_header(&[index]);

      let mut bits = Bits::new(file.0);

      for (block, previous) in component(usize::from(index)) {
        bits.write_block(block, previous, &codes[usize::from(index).min(1)]);
      }
      file = File(bits.finish());
    }
  }

  file.0.extend_from_slice(&[0xFF, 0xD9]);
  Some(file.0)
}

/// The bytes of a file up to the data of a scan.
struct File(Vec<u8>);

impl File {
  fn write_segment(&mut self, marker: u8, parts: &[&[u8]]) {
    let length = 2 + parts.iter().map(|part| part.len()).sum::<usize>();

    self.0.extend_from_slice(&[0xFF, marker]);
    self.0.extend_from_slice(&(length as u16).to_be_bytes());
    for part in parts {
      self.0.extend_from_slice(part);
    }
  }

  fn write_headers(
    &mut self,
    (width, height): (u16, u16),
    steps: &[Steps; 2],
    codes: &[[Code; 2]; 2],
  ) {
    let [h0, h1] = height.to_be_bytes();
    let [w0, w1] = width.to_be_bytes();

    self.write_segment(
      0xC0,
      &[&[8, h0, h1, w0, w1, 3, 0, 0x11, 0, 1, 0x11, 1, 2, 0x11, 1]],
    );
    for (index, steps) in steps.iter().enumerate() {
      let steps = ZIGZAG.map(|place| steps.steps[usize::from(place)]);

      self.write_segment(0xDB, &[&[index as u8], &steps]);
    }
    for (index, codes) in codes.iter().enumerate() {
      for (class, code) in codes.iter().enumerate() {
        self.write_segment(
          0xC4,
          &[&[(class << 4 | index) as u8], &code.counts, &code.symbols],
        );
      }
    }
  }

  fn write_scan_header(&mut self, components: &[u8]) {
    let codes: Vec<u8> = components
      .iter()
      .flat_map(|&component| [component, component.min(1) * 0x11])
      .collect();

    self.write_segment(0xDA, &[&[components.len() as u8], &codes, &[0, 63, 0]]);
  }
}

/// How each coefficient is divided, by rows.
struct Steps {
  steps: [u8; 64],
  /// What is added before the reciprocal is multiplied, and the reciprocal.
  corrections: [i32; 64],
  reciprocals: [i32; 64],
}

impl Steps {
  fn new(table: &[u8; 64], quality: u8) -> Self {
    let quality = u32::from(quality.clamp(1, 100));
    let scale = if quality < 50 {
      5000 / quality
    } else {
      200 - quality * 2
    };
    let steps = table.map(|step| ((u32::from(step) * scale + 50) / 100).clamp(1, 255) as u8);
    // The transform leaves its results 8 times as large.
    let divisor = |index: usize| i32::from(steps[index]) * 8;
    let rest = |index| (1 << RECIPROCAL_BITS) % divisor(index);

    Self {
      steps,
      corrections: std::array::from_fn(|index| {
        let half = divisor(index) / 2;

        half + i32::from((1..=half).contains(&rest(index)))
      }),
      reciprocals: std::array::from_fn(|index| {
        (1 << RECIPROCAL_BITS) / divisor(index) + i32::from(rest(index) > divisor(index) / 2)
      }),
    }
  }

  #[inline(always)]
  fn quantize(&self, rows: &[[i32; 8]; 8], block: &mut Block) {
    let mut levels = [0; 64];

    for (((level, &value), &correction), &reciprocal) in levels
      .iter_mut()
      .zip(rows.as_flattened())
      .zip(&self.corrections)
      .zip(&self.reciprocals)
    {
      // The transform's results are kept in 16 bits.
      let value = i32::from(value as i16);
      let sign = value >> 31;
      let quotient = ((value.abs() + correction) * reciprocal) >> RECIPROCAL_BITS;

      *level = ((quotient ^ sign) - sign) as i16;
    }
    for (coefficient, place) in block.iter_mut().zip(ZIGZAG) {
      *coefficient = levels[usize::from(place & 63)];
    }
  }
}

struct Pixels<'a> {
  pixels: &'a [[u8; 4]],
  width: usize,
  height: usize,
}

impl Pixels<'_> {
  /// Gives the blocks of the three components at each place, whose last pixels repeat past the
  /// image's edges.
  fn for_each_block(&self, steps: &[Steps; 2], mut each: impl FnMut(&[Block; 3])) {
    let mut blocks = [[0; 64]; 3];

    for y in (0..self.height).step_by(8) {
      for x in (0..self.width).step_by(8) {
        self.read_blocks(x, y, steps, &mut blocks);
        each(&blocks);
      }
    }
  }

  #[cfg_attr(takumi_wasm_release, optimize(speed), inline(never))]
  fn read_blocks(&self, x: usize, y: usize, steps: &[Steps; 2], blocks: &mut [Block; 3]) {
    // Each row holds a column of the image, which the transform goes through first.
    let mut columns = [[[0; 4]; 8]; 8];

    for index in 0..8 {
      let start = (y + index).min(self.height - 1) * self.width;
      let row = &self.pixels[start + x..start + self.width];

      if let Some(row) = row.first_chunk::<8>() {
        for (column, &pixel) in columns.iter_mut().zip(row) {
          column[index] = pixel;
        }
      } else {
        for (x, column) in columns.iter_mut().enumerate() {
          column[index] = row[x.min(row.len() - 1)];
        }
      }
    }

    // Weights of red, green and blue with 16 bits of fraction, and what is added with them.
    let components = [
      ([19595, 38470, 7471], -128 << 16),
      ([-11059, -21709, 32768], 0),
      ([32768, -27439, -5329], 0),
    ];

    for (index, (block, ([red, green, blue], offset))) in
      blocks.iter_mut().zip(components).enumerate()
    {
      let mut rows = [[0; 8]; 8];

      for (row, pixels) in rows.iter_mut().zip(&columns) {
        for (sample, &[r, g, b, _]) in row.iter_mut().zip(pixels) {
          let sum = red * i32::from(r) + green * i32::from(g) + blue * i32::from(b);

          *sample = (sum + offset + 0x7FFF) >> 16;
        }
      }
      transform::<11>(&mut rows);
      rows = std::array::from_fn(|y| std::array::from_fn(|x| rows[x][y]));
      transform::<15>(&mut rows);
      steps[index.min(1)].quantize(&rows, block);
    }
  }
}

/// The cosine transform of each column, as
/// [libjpeg](https://github.com/libjpeg-turbo/libjpeg-turbo/blob/main/src/jfdctint.c) computes it.
/// The results in both directions, first with 11 bits less and then with 15, are 8 times as large.
#[inline(always)]
fn transform<const SHIFT: u32>(rows: &mut [[i32; 8]; 8]) {
  let rounded = |sum: i32| (sum + (1 << (SHIFT - 1))) >> SHIFT;
  let [r0, r1, r2, r3, r4, r5, r6, r7] = rows;

  // Without a loop inside it, this one vectorizes.
  for x in 0..8 {
    let (a0, d0) = (r0[x] + r7[x], r0[x] - r7[x]);
    let (a1, d1) = (r1[x] + r6[x], r1[x] - r6[x]);
    let (a2, d2) = (r2[x] + r5[x], r2[x] - r5[x]);
    let (a3, d3) = (r3[x] + r4[x], r3[x] - r4[x]);
    let (outer, outer_difference) = (a0 + a3, a0 - a3);
    let (inner, inner_difference) = (a1 + a2, a1 - a2);
    let shared = (outer_difference + inner_difference) * 4433;

    r0[x] = rounded((outer + inner) << 13);
    r2[x] = rounded(shared + outer_difference * 6270);
    r4[x] = rounded((outer - inner) << 13);
    r6[x] = rounded(shared - inner_difference * 15137);

    let z1 = (d3 + d0) * -7373;
    let z2 = (d2 + d1) * -20995;
    let z5 = (d3 + d1 + d2 + d0) * 9633;
    let z3 = (d3 + d1) * -16069 + z5;
    let z4 = (d2 + d0) * -3196 + z5;

    r1[x] = rounded(d0 * 12299 + z1 + z4);
    r3[x] = rounded(d1 * 25172 + z2 + z3);
    r5[x] = rounded(d2 * 16819 + z2 + z4);
    r7[x] = rounded(d3 * 2446 + z1 + z3);
  }
}

/// Gives each symbol of a block, whether it stands for a coefficient after the first, and the bits
/// after it with their count.
#[inline(always)]
fn for_each_symbol(block: &Block, previous: i16, mut each: impl FnMut(bool, u8, u32, u32)) {
  // How many bits a value takes, and those bits.
  let bits_of = |value: i16| {
    let count = u16::BITS - value.unsigned_abs().leading_zeros();
    let bits = (value - i16::from(value < 0)) as u32 & ((1 << count) - 1);

    (count, bits)
  };
  let (count, bits) = bits_of(block[0] - previous);
  let mut zeros = 0;

  each(false, count as u8, bits, count);
  for &value in &block[1..] {
    if value == 0 {
      zeros += 1;
      continue;
    }
    while zeros > 15 {
      each(true, 0xF0, 0, 0);
      zeros -= 16;
    }

    let (count, bits) = bits_of(value);

    each(true, zeros << 4 | count as u8, bits, count);
    zeros = 0;
  }
  if zeros > 0 {
    each(true, 0, 0, 0);
  }
}

/// A Huffman code as a file describes it, by how many codes have each length and their symbols.
struct Code {
  counts: [u8; 16],
  symbols: Vec<u8>,
  /// The length of each symbol's code and, from bit 8, the code.
  codes: [u32; 256],
}

impl Code {
  fn new(counts: [u8; 16], symbols: Vec<u8>) -> Self {
    let mut codes = [0; 256];
    let mut next = 0;
    let mut rest = symbols.iter();

    for (length, &count) in (1..).zip(&counts) {
      for &symbol in rest.by_ref().take(usize::from(count)) {
        codes[usize::from(symbol)] = next << 8 | length;
        next += 1;
      }
      next <<= 1;
    }
    Self {
      counts,
      symbols,
      codes,
    }
  }

  /// The code for symbols that come as often as `counts` says, as Annex K.2 makes it. The last
  /// count is that of a symbol that takes the code of ones, which no file may use.
  fn for_counts(mut counts: [u32; 257]) -> Self {
    // Symbols that share the start of their codes are in a list.
    let mut next = [None; 257];
    let mut lengths = [0_usize; 257];

    counts[256] = 1;

    let rarest = |counts: &[u32; 257], other: Option<usize>| {
      (0..counts.len())
        .rev()
        .filter(|&symbol| counts[symbol] > 0 && Some(symbol) != other)
        .min_by_key(|&symbol| counts[symbol])
    };

    while let Some(first) = rarest(&counts, None)
      && let Some(second) = rarest(&counts, Some(first))
    {
      counts[first] += std::mem::take(&mut counts[second]);

      let mut last = first;

      while let Some(after) = next[last] {
        last = after;
      }
      next[last] = Some(second);

      let mut symbol = Some(first);

      while let Some(of_list) = symbol {
        lengths[of_list] += 1;
        symbol = next[of_list];
      }
    }

    let mut with_length = [0_u8; 64];

    for &length in lengths.iter().filter(|&&length| length > 0) {
      with_length[length] += 1;
    }
    for length in (17..with_length.len()).rev() {
      while with_length[length] > 0 {
        let mut shorter = length - 2;

        while with_length[shorter] == 0 {
          shorter -= 1;
        }
        with_length[length] -= 2;
        with_length[length - 1] += 1;
        with_length[shorter + 1] += 2;
        with_length[shorter] -= 1;
      }
    }
    if let Some(longest) = with_length.iter_mut().rfind(|count| **count > 0) {
      *longest -= 1;
    }

    let symbols = (1..with_length.len())
      .flat_map(|length| (0..=255).filter(move |&symbol| lengths[usize::from(symbol)] == length))
      .collect();

    Self::new(std::array::from_fn(|index| with_length[index + 1]), symbols)
  }
}

/// Bits written after the bytes of `output`, highest first.
struct Bits {
  output: Vec<u8>,
  /// The bits not yet written, at the bottom, less than 32 of them between writes.
  pending: u64,
  count: u32,
}

impl Bits {
  fn new(output: Vec<u8>) -> Self {
    Self {
      output,
      pending: 0,
      count: 0,
    }
  }

  /// Writes the low `count` bits of `bits`, whose others are 0, at most 32.
  #[inline(always)]
  fn write(&mut self, bits: u32, count: u32) {
    self.pending = self.pending << count | u64::from(bits);
    self.count += count;
    if self.count >= 32 {
      self.count -= 32;
      self.write_bytes((self.pending >> self.count) as u32);
    }
  }

  #[inline(never)]
  fn write_bytes(&mut self, word: u32) {
    let bytes = word.to_be_bytes();

    if (!word).wrapping_sub(0x0101_0101) & word & 0x8080_8080 == 0 {
      self.output.extend_from_slice(&bytes);
      return;
    }
    for byte in bytes {
      self.write_byte(byte);
    }
  }

  /// Writes a byte of a scan, where a zero sets one of ones apart from a marker.
  fn write_byte(&mut self, byte: u8) {
    self.output.push(byte);
    if byte == 0xFF {
      self.output.push(0);
    }
  }

  #[cfg_attr(takumi_wasm_release, optimize(speed), inline(never))]
  fn write_block(&mut self, block: &Block, previous: i16, codes: &[Code; 2]) {
    for_each_symbol(block, previous, |is_ac, symbol, bits, count| {
      let code = codes[usize::from(is_ac)].codes[usize::from(symbol)];

      self.write((code >> 8) << count | bits, (code & 0xFF) + count);
    });
  }

  /// Fills the last byte with ones.
  fn finish(mut self) -> Vec<u8> {
    self.write(0x7F, 7);
    while self.count >= 8 {
      self.count -= 8;
      self.write_byte((self.pending >> self.count) as u8);
    }
    self.output
  }
}

#[cfg(test)]
mod tests {
  use jpeg_encoder::{ColorType, Encoder, SamplingFactor};

  use super::encode_jpeg;

  /// What the jpeg-encoder crate writes, whose bytes this module repeats.
  fn encode_by_crate(
    rgba: &[u8],
    (width, height): (u16, u16),
    quality: u8,
    optimizes: bool,
  ) -> Vec<u8> {
    let mut output = Vec::new();
    let mut encoder = Encoder::new(&mut output, quality);

    encoder.set_sampling_factor(SamplingFactor::R_4_4_4);
    encoder.set_optimized_huffman_tables(optimizes);
    encoder
      .encode(rgba, width, height, ColorType::Rgba)
      .unwrap();
    output
  }

  #[test]
  fn files_have_the_bytes_the_crate_writes() {
    let noise = |index: usize| (index as u32).wrapping_mul(2_654_435_761) >> 9;
    let patterns: [&dyn Fn(usize) -> u32; 5] = [
      &|_| 0x4080_C0FF,
      &|index| (index as u32 / 9).wrapping_mul(0x0102_0304),
      &|index| if index % 5000 < 4600 { 7 } else { noise(index) },
      &noise,
      &|index| [0x00FF_FFFF, 0x7F00_0000][index / 3 % 2],
    ];

    for (pattern, pixel) in patterns.iter().enumerate() {
      for size in [(1, 1), (8, 8), (9, 1), (3, 17), (61, 43), (320, 200)] {
        let rgba: Vec<u8> = (0..usize::from(size.0) * usize::from(size.1))
          .flat_map(|index| pixel(index).to_le_bytes())
          .collect();

        for quality in [1, 30, 50, 75, 90, 99] {
          for optimizes in [false, true] {
            assert!(
              encode_jpeg(&rgba, size, quality, optimizes).unwrap()
                == encode_by_crate(&rgba, size, quality, optimizes),
              "pattern {pattern}, {size:?}, quality {quality}, optimizes {optimizes}"
            );
          }
        }
      }
    }
  }

  #[test]
  fn rows_that_do_not_fill_an_image_give_no_file() {
    for (length, size) in [
      (0, (1, 1)),
      (0, (0, 0)),
      (4, (0, 1)),
      (7, (2, 1)),
      (12, (2, 1)),
    ] {
      assert!(encode_jpeg(&vec![0; length], size, 80, true).is_none());
    }
  }
}
