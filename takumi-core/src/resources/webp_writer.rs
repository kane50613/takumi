//! Writes lossless WebP files, whose
//! [data](https://developers.google.com/speed/webp/docs/webp_lossless_bitstream_specification)
//! holds each pixel's difference from the one above.

use std::{cmp::Ordering, collections::BinaryHeap};

type Pixel = [u8; 4];

/// The symbols of green are 256 levels, then 24 lengths of runs.
const LEVELS: usize = 256;
const SYMBOLS: usize = LEVELS + 24;

/// The longest run one length stands for.
const MAX_RUN: usize = 4096;

/// The longest code of a color, and of the length of one.
const MAX_CODE_LENGTH: usize = 15;
const MAX_LENGTH_CODE_LENGTH: usize = 7;

/// The most pixels a file has across or down.
pub const MAX_SIDE: u32 = 1 << 14;

/// The order a code's header lists code length code lengths in.
const LENGTH_ORDER: [u8; 19] = [
  17, 18, 0, 1, 2, 3, 4, 5, 16, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15,
];

/// A WebP file of rows of RGBA, of which `has_alpha` says whether some pixels are not opaque. `None`
/// unless the rows have 1 to [`MAX_SIDE`] pixels across and down.
pub fn encode_webp_lossless(
  rgba: &[u8],
  (width, height): (u32, u32),
  has_alpha: bool,
) -> Option<Vec<u8>> {
  let sides = 1..=MAX_SIDE;

  if !sides.contains(&width)
    || !sides.contains(&height)
    || rgba.len() != width as usize * height as usize * 4
  {
    return None;
  }

  let mut bits = Bits::new(b"RIFF\0\0\0\0WEBPVP8L\0\0\0\0".to_vec());

  bits.write(0x2F, 8);
  bits.write(width - 1, 14);
  bits.write(height - 1, 14);
  // The version after this is 0.
  bits.write(u32::from(has_alpha), 4);
  // Green is taken from red and blue.
  bits.write(0b101, 3);
  // Each pixel is predicted by the one above, in blocks of 512 pixels, the largest there are.
  bits.write(0b11_1001, 6);
  bits.write(0, 1);
  for mode in [2, 0, 0, 0, 0] {
    bits.write_lone_symbol(mode);
  }
  // No more transforms, no cache of colors, and one set of codes.
  bits.write(0, 3);

  let pixels = residue(rgba.as_chunks().0, width as usize);
  let mut counts = [[0; SYMBOLS]; 4];

  for (pixel, length) in runs(&pixels) {
    for (counts, level) in counts.iter_mut().zip(pixel) {
      counts[usize::from(level)] += 1;
    }
    if length > 0 {
      counts[1][LEVELS + run_symbol(length).0] += 1;
    }
  }

  let green = bits.write_code(&counts[1]);
  let red = bits.write_code(&counts[0][..LEVELS]);
  let blue = bits.write_code(&counts[2][..LEVELS]);
  let alpha = bits.write_code(&counts[3][..LEVELS]);

  // Every run repeats the pixel before it, which is the second distance.
  bits.write_lone_symbol(1);
  bits.write_pixels(&pixels, [&red, &green, &blue, &alpha]);

  let mut file = bits.finish();
  let data = file.len() - 20;

  if data % 2 == 1 {
    file.push(0);
  }

  let size = file.len() - 8;

  file[4..8].copy_from_slice(&(size as u32).to_le_bytes());
  file[16..20].copy_from_slice(&(data as u32).to_le_bytes());
  Some(file)
}

/// Each pixel less the one above, or in the first row the one to the left, both with green taken
/// from red and blue.
#[cfg_attr(takumi_wasm_release, optimize(speed), inline(never))]
fn residue(pixels: &[Pixel], width: usize) -> Vec<Pixel> {
  let without_green = |[red, green, blue, alpha]: Pixel| {
    [
      red.wrapping_sub(green),
      green,
      blue.wrapping_sub(green),
      alpha,
    ]
  };
  let difference = |(&pixel, &other): (&Pixel, &Pixel)| {
    let (pixel, other) = (without_green(pixel), without_green(other));

    std::array::from_fn(|index| pixel[index].wrapping_sub(other[index]))
  };
  let mut residue = Vec::with_capacity(pixels.len());

  residue.push(difference((&pixels[0], &[0, 0, 0, 255])));
  residue.extend(pixels[1..width].iter().zip(pixels).map(difference));
  residue.extend(pixels[width..].iter().zip(pixels).map(difference));
  residue
}

/// Each pixel that differs from the one before it, and how often it repeats.
#[inline]
fn runs(pixels: &[Pixel]) -> impl Iterator<Item = (Pixel, usize)> {
  let mut rest = pixels;

  std::iter::from_fn(move || {
    let (&pixel, after) = rest.split_first()?;
    let length = after
      .iter()
      .take(MAX_RUN)
      .take_while(|&&next| next == pixel)
      .count();

    rest = &after[length..];
    Some((pixel, length))
  })
}

/// The symbol of a run's length, with the number of extra bits and their value.
#[inline]
fn run_symbol(length: usize) -> (usize, u32, u32) {
  let length = length as u32 - 1;

  if length < 4 {
    return (length as usize, 0, 0);
  }

  let extra = length.ilog2() - 1;

  (
    (2 * extra + (length >> extra)) as usize,
    extra,
    length & ((1 << extra) - 1),
  )
}

/// A Huffman code, all of whose bits are in the order they are written.
struct Code {
  lengths: [u8; SYMBOLS],
  codes: [u16; SYMBOLS],
}

/// A tree of symbols by how often they come, the rarest first in a heap.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Node {
  count: u32,
  index: usize,
}

impl Ord for Node {
  fn cmp(&self, other: &Self) -> Ordering {
    other.count.cmp(&self.count)
  }
}

impl PartialOrd for Node {
  fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
    Some(self.cmp(other))
  }
}

impl Code {
  /// A code for symbols that come as often as `counts` says, none longer than `limit`. A symbol
  /// alone takes no bits.
  fn new(counts: &[u32], limit: usize) -> Self {
    let mut code = Self {
      lengths: [0; SYMBOLS],
      codes: [0; SYMBOLS],
    };
    let mut nodes: BinaryHeap<Node> = counts
      .iter()
      .enumerate()
      .filter(|&(_, &count)| count > 0)
      .map(|(index, &count)| Node { count, index })
      .collect();
    let mut branches = Vec::new();

    while nodes.len() > 1 {
      if let (Some(first), Some(mut second)) = (nodes.pop(), nodes.peek_mut()) {
        branches.push([first.index, second.index]);
        *second = Node {
          count: first.count + second.count,
          index: counts.len() + branches.len() - 1,
        };
      }
    }

    // A branch comes after those it holds, so its depth is known before theirs.
    let mut depths = vec![0_u8; branches.len()];

    for (index, branch) in branches.iter().enumerate().rev() {
      let depth = depths[index] + 1;

      for &node in branch {
        match node.checked_sub(counts.len()) {
          Some(branch) => depths[branch] = depth,
          None => code.lengths[node] = depth,
        }
      }
    }

    if code
      .lengths
      .iter()
      .any(|&length| usize::from(length) > limit)
    {
      code.shorten(counts, limit);
    }

    let mut next = 0_u16;

    for length in 1..=limit as u8 {
      for (symbol, _) in code
        .lengths
        .iter()
        .enumerate()
        .filter(|&(_, &symbol_length)| symbol_length == length)
      {
        code.codes[symbol] = next.reverse_bits() >> (16 - length);
        next = next.wrapping_add(1);
      }
      next = next.wrapping_shl(1);
    }
    code
  }

  /// Limits the lengths, longest for the rarest symbols.
  fn shorten(&mut self, counts: &[u32], limit: usize) {
    let mut with_length = [0_u32; MAX_CODE_LENGTH + 1];

    for &length in &self.lengths[..counts.len()] {
      with_length[usize::from(length).min(limit)] += 1;
    }

    let mut used: u32 = (1..=limit)
      .map(|length| with_length[length] << (limit - length))
      .sum();

    while used > 1 << limit {
      let mut length = limit - 1;

      while with_length[length] == 0 {
        length -= 1;
      }
      with_length[length] -= 1;
      with_length[limit] -= 1;
      with_length[length + 1] += 2;
      used -= 1;
    }

    let mut symbols: Vec<usize> = (0..counts.len())
      .filter(|&symbol| counts[symbol] > 0)
      .collect();
    let mut length = limit;

    symbols.sort_by_key(|&symbol| counts[symbol]);
    for symbol in symbols {
      while with_length[length] == 0 {
        length -= 1;
      }
      with_length[length] -= 1;
      self.lengths[symbol] = length as u8;
    }
  }
}

/// Bits written after the bytes of `output`, lowest first.
struct Bits {
  output: Vec<u8>,
  pending: u64,
  /// How many bits are pending, less than 32 between writes.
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
  #[inline]
  fn write(&mut self, bits: u32, count: u32) {
    self.pending |= u64::from(bits) << self.count;
    self.count += count;
    if self.count >= 32 {
      self
        .output
        .extend_from_slice(&(self.pending as u32).to_le_bytes());
      self.pending >>= 32;
      self.count -= 32;
    }
  }

  fn finish(mut self) -> Vec<u8> {
    let bytes = self.count.div_ceil(8) as usize;

    self
      .output
      .extend_from_slice(&self.pending.to_le_bytes()[..bytes]);
    self.output
  }

  /// Writes a code of one symbol below 256.
  fn write_lone_symbol(&mut self, symbol: usize) {
    self.write(1, 2);
    if symbol <= 1 {
      self.write((symbol as u32) << 1, 2);
    } else {
      self.write((symbol as u32) << 1 | 1, 9);
    }
  }

  /// Writes the code for symbols that come as often as `counts` says.
  fn write_code(&mut self, counts: &[u32]) -> Code {
    let code = Code::new(counts, MAX_CODE_LENGTH);
    let lengths = &code.lengths[..counts.len()];

    if lengths.iter().all(|&length| length == 0) {
      self.write_lone_symbol(counts.iter().position(|&count| count > 0).unwrap_or(0));
      return code;
    }

    let mut length_counts = [0; MAX_CODE_LENGTH + 1];

    for &length in lengths {
      length_counts[usize::from(length)] += 1;
    }

    let length_code = Code::new(&length_counts, MAX_LENGTH_CODE_LENGTH);
    let is_lone = length_code.lengths.iter().all(|&length| length == 0);

    self.write(0, 1);
    self.write(LENGTH_ORDER.len() as u32 - 4, 4);
    for length in LENGTH_ORDER {
      let length = usize::from(length);
      let is_used = length_counts.get(length).is_some_and(|&count| count > 0);

      self.write(
        if is_used && is_lone {
          1
        } else {
          u32::from(length_code.lengths[length])
        },
        3,
      );
    }

    // Whether fewer lengths follow than there are symbols, and then how many.
    if counts.len() == LEVELS {
      self.write(1 | 3 << 1 | (LEVELS as u32 - 2) << 4, 12);
    } else {
      self.write(0, 1);
    }
    for &length in lengths {
      let length = usize::from(length);

      self.write(
        u32::from(length_code.codes[length]),
        u32::from(length_code.lengths[length]),
      );
    }
    code
  }

  /// Writes each run as the codes of its pixel and of how often it repeats.
  #[cfg_attr(takumi_wasm_release, optimize(speed), inline(never))]
  fn write_pixels(&mut self, pixels: &[Pixel], [red, green, blue, alpha]: [&Code; 4]) {
    for (pixel, length) in runs(pixels) {
      let [r, g, b, a] = pixel.map(usize::from);
      let of =
        |code: &Code, level: usize| (u32::from(code.codes[level]), u32::from(code.lengths[level]));
      let pair = |(first, first_count): (u32, u32), (second, second_count): (u32, u32)| {
        (first | second << first_count, first_count + second_count)
      };
      let (bits, count) = pair(of(green, g), of(red, r));

      self.write(bits, count);

      let (bits, count) = pair(of(blue, b), of(alpha, a));

      self.write(bits, count);
      if length > 0 {
        let (symbol, extra_count, extra) = run_symbol(length);
        let (bits, count) = pair(of(green, LEVELS + symbol), (extra, extra_count));

        self.write(bits, count);
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use image_webp::{ColorType, EncoderParams, WebPEncoder};

  use super::{MAX_RUN, MAX_SIDE, encode_webp_lossless};

  /// What the image-webp crate writes, whose bytes this module repeats.
  fn encode_by_crate(rgba: &[u8], (width, height): (u32, u32), has_alpha: bool) -> Vec<u8> {
    let mut output = Vec::new();
    let mut encoder = WebPEncoder::new(&mut output);
    let mut params = EncoderParams::default();

    params.use_predictor_transform = true;
    encoder.set_params(params);
    if has_alpha {
      encoder
        .encode(rgba, width, height, ColorType::Rgba8)
        .unwrap();
    } else {
      let rgb: Vec<u8> = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|pixel| pixel[..3].to_vec())
        .collect();

      encoder
        .encode(&rgb, width, height, ColorType::Rgb8)
        .unwrap();
    }
    output
  }

  #[test]
  fn files_have_the_bytes_the_crate_writes() {
    let noise = |index: usize| (index as u32).wrapping_mul(2_654_435_761) >> 11;
    // Numbers whose levels come ever half as often, which need the longest codes there are.
    let rare = |index: usize| (noise(index) | 1 << 24).trailing_zeros() * 9;
    let patterns: [&dyn Fn(usize) -> u32; 6] = [
      &|_| 0x4080_C0FF,
      &|index| (index as u32 / 9).wrapping_mul(0x0102_0304),
      &|index| if index % 5000 < 4600 { 7 } else { noise(index) },
      &noise,
      &|index| rare(index) | rare(index * 3) << 8 | rare(index * 7) << 16,
      &|index| [0x00FF_FFFF, 0x7F00_0000][index / 3 % 2],
    ];

    for (pattern, pixel) in patterns.iter().enumerate() {
      for size in [
        (1, 1),
        (7, 1),
        (1, 9),
        (61, 43),
        (MAX_RUN as u32 + 90, 3),
        (640, 400),
      ] {
        let count = size.0 as usize * size.1 as usize;

        for has_alpha in [true, false] {
          let rgba: Vec<u8> = (0..count)
            .flat_map(|index| {
              let [r, g, b, a] = pixel(index).to_le_bytes();

              [r, g, b, if has_alpha { a } else { 255 }]
            })
            .collect();

          assert!(
            encode_webp_lossless(&rgba, size, has_alpha).unwrap()
              == encode_by_crate(&rgba, size, has_alpha),
            "pattern {pattern}, {size:?}, alpha {has_alpha}"
          );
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
      (4 * (MAX_SIDE as usize + 1), (MAX_SIDE + 1, 1)),
    ] {
      assert!(encode_webp_lossless(&vec![0; length], size, true).is_none());
    }
  }
}
