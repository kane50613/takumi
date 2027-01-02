//! Writes WebP files. The lossless
//! [data](https://developers.google.com/speed/webp/docs/webp_lossless_bitstream_specification)
//! uses transforms, color caches and backward references.

mod code;
mod matches;
mod tokens;
mod transforms;

use crate::{parallel::join, resources::vp8l::NEAREST};
use code::Bits;
use tokens::{Histogram, Token, Tokens, channel_bits};
use transforms::{
  Palette, block_modes, color_factors, difference, green_explains, less_green, select,
  subtract_colors, subtract_green, subtract_predictions,
};

type Pixel = [u8; 4];

/// The symbols of green are 256 levels, then 24 lengths of runs.
const LEVELS: usize = 256;
/// The side of the squares with predictors, color factors and codes of their own.
const BLOCK: usize = 32;

/// Whether to search all transforms, color caches and prefix-code groups. WebAssembly skips those
/// to stay small and fast, keeping row-above prediction and hash-chain copies.
const THOROUGH: bool = !cfg!(target_arch = "wasm32");

/// Splits `bytes` into chunks of `chunk` bytes and runs `f(chunk_index, slice)` on each,
/// using binary `join` when `parallel` is true and there is more than one chunk.
/// Non-generic so `rayon::join` is instantiated only once across the module.
#[inline(never)]
pub(super) fn par_chunks_mut_bytes(
  bytes: &mut [u8],
  chunk: usize,
  parallel: bool,
  f: &(dyn Fn(usize, &mut [u8]) + Sync),
) {
  fn split(bytes: &mut [u8], base: usize, chunk: usize, f: &(dyn Fn(usize, &mut [u8]) + Sync)) {
    let chunks = bytes.len().div_ceil(chunk);
    if chunks <= 1 {
      if !bytes.is_empty() {
        f(base, bytes);
      }
      return;
    }
    let mid = chunks / 2;
    let (left, right) = bytes.split_at_mut(mid * chunk);
    join(
      || split(left, base, chunk, f),
      || split(right, base + mid, chunk, f),
    );
  }

  if parallel && bytes.len() > chunk {
    split(bytes, 0, chunk, f);
  } else {
    for (index, slice) in bytes.chunks_mut(chunk).enumerate() {
      f(index, slice);
    }
  }
}

/// Runs `f(i)` for `0..count` in parallel using `par_chunks_mut_bytes` (no extra `join` instance).
pub(super) fn par_index(count: usize, parallel: bool, f: &(dyn Fn(usize) + Sync)) {
  let mut dummy = vec![0_u8; count];
  par_chunks_mut_bytes(&mut dummy, 1, parallel, &|idx, _| f(idx));
}

/// The most pixels a file has across or down.
pub const MAX_SIDE: u32 = 1 << 14;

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

  let solid = rgba[4..] == rgba[..rgba.len() - 4];
  let source = if solid { &rgba[..4] } else { rgba };
  let pixels = source.as_chunks::<4>().0;

  let width = width as usize;
  let mut bits = Bits::new(b"RIFF\0\0\0\0WEBPVP8L\0\0\0\0".to_vec());

  bits.write(0x2F | ((width as u32 - 1) << 8), 22);
  bits.write((height - 1) | (u32::from(has_alpha) << 14), 18);

  // A one-symbol prefix code consumes no bits, so one literal fills the entire canvas.
  if solid {
    bits.write(0, 1);
    Tokens::new(pixels, 1).write(&mut bits, width, true);
    return Some(seal(bits));
  }

  let Trial {
    mut bits,
    width,
    tokens,
  } = Trial::best(bits, pixels, width);

  bits.write(0, 1);
  tokens.write(&mut bits, width, true);
  Some(seal(bits))
}

/// What the colors of a picture are written as, which changes no copy.
enum Names<'a> {
  Plain,
  /// Red and blue as differences from green.
  LessGreen,
  /// Indices into a palette.
  Palette(&'a Palette),
}

impl<'a> Names<'a> {
  /// The way of those that only give colors other names that takes the fewest bits, and whether
  /// predictors may take fewer. `copies` has the tokens of the plain pixels, whose copies stay. A
  /// sample of the literals stands for all. Returns None if the sample favors block prediction
  /// even after allowing for the loss of distant copies.
  #[cfg_attr(not(target_arch = "wasm32"), optimize(speed))]
  fn renaming(
    copies: &Tokens,
    pixels: &[Pixel],
    width: usize,
    palette: Option<&'a Palette>,
  ) -> Option<(Self, bool)> {
    /// About how many literals are looked at.
    const SAMPLE: usize = 1 << 16;
    /// Residuals repeat less than pixels do, so they lose copies that this does not count.
    const WORTH: f64 = 0.9;

    let mut exposed = pixels.len();
    let mut copied = Histogram::new();
    let mut literals = Vec::new();
    let mut at = 0;

    for &token in &copies.tokens {
      if let Token::Literal(_) = token {
        literals.push(at);
      } else {
        if let Token::Copy { distance, .. } = token
          && distance as usize <= NEAREST.len()
        {
          exposed -= token.length();
        }
        copied.add(token);
      }
      at += token.length();
    }

    let mut ways = [(); 5].map(|()| copied.clone());
    let step = literals.len().div_ceil(SAMPLE).max(1);

    for &at in literals.iter().step_by(step) {
      let pixel = pixels[at];
      let index = palette.map_or(0, |palette| palette.index(pixel)) as u8;
      let near = |back| at.checked_sub(back).map_or([0, 0, 0, 255], |at| pixels[at]);
      let residual = difference(pixel, select(near(1), near(width), near(width + 1)));

      for (way, value) in ways.iter_mut().zip([
        pixel,
        less_green(pixel),
        [0, index, 0, 255],
        residual,
        less_green(residual),
      ]) {
        way.add_times(Token::Literal(value), step as u32);
      }
    }

    let [plain, less_green, indices, residuals, less_green_residuals] = ways.map(|way| way.bits());
    let (best, way) = if less_green < plain {
      (less_green, Self::LessGreen)
    } else {
      (plain, Self::Plain)
    };
    let copy_bits = copied.bits();
    let res_total = residuals.min(less_green_residuals);
    let res_lit = (res_total - copy_bits).max(0.0);
    let predicts = res_total < best * WORTH;

    if let Some(palette) = palette {
      let mut colors = Bits::new(Vec::new());

      palette.write(&mut colors);
      if indices + (colors.len() as f64) < best {
        return Some((Self::Palette(palette), predicts));
      }
    }
    if predicts {
      // Nearby copies often survive prediction. Price the rest as extra literals.
      // When copies cost more than the literals, compare the actual token streams.
      if res_lit > copy_bits
        && res_lit * (exposed as f64) < (best - copy_bits) * literals.len() as f64
      {
        return None;
      }
    }
    Some((way, predicts))
  }

  /// The picture that `copies` holds, with these names.
  fn apply(self, mut bits: Bits, pixels: &[Pixel], width: usize, mut copies: Tokens) -> Trial {
    let tokens = match self {
      Self::Plain => {
        copies.cache(pixels, width, std::convert::identity);
        copies
      }
      Self::LessGreen => {
        bits.write(0b101, 3);
        copies.renamed(pixels, width, less_green)
      }
      Self::Palette(palette) => {
        palette.write(&mut bits);
        copies.renamed(pixels, width, |pixel| {
          [0, palette.index(pixel) as u8, 0, 255]
        })
      }
    };

    Trial {
      bits,
      width,
      tokens,
    }
  }
}

/// Estimates from a strided pixel sample whether block prediction clearly beats raw pixels.
/// Skips full-image LZ77 on raw pixels for photographs, gradients and mixed photo cards.
#[inline(never)]
#[cfg_attr(not(target_arch = "wasm32"), optimize(speed))]
fn prefers_prediction(pixels: &[Pixel], width: usize) -> bool {
  const SAMPLE: usize = 1 << 12;
  let total = pixels.len();
  if total < 131_072 || width < 2 || total <= width * 2 {
    return false;
  }

  let step = (total / SAMPLE).max(1) | 1;
  let mut sampled = 0_usize;
  let mut non_exact = 0_usize;
  let mut raw = [[0_u32; LEVELS]; 4];
  let mut raw_lg = [[0_u32; LEVELS]; 4];
  let mut pred = [[0_u32; LEVELS]; 4];
  let mut pred_lg = [[0_u32; LEVELS]; 4];

  let mut at = width + 1;
  while at < total {
    if !at.is_multiple_of(width) {
      sampled += 1;
      let pixel = pixels[at];
      let left = pixels[at - 1];
      let above = pixels[at - width];
      if pixel != left && pixel != above {
        non_exact += 1;
        let corner = pixels[at - width - 1];
        let residual = difference(pixel, select(left, above, corner));
        let p_lg = less_green(pixel);
        let r_lg = less_green(residual);
        for ch in 0..4 {
          raw[ch][usize::from(pixel[ch])] += 1;
          raw_lg[ch][usize::from(p_lg[ch])] += 1;
          pred[ch][usize::from(residual[ch])] += 1;
          pred_lg[ch][usize::from(r_lg[ch])] += 1;
        }
      }
    }
    at += step;
  }

  if non_exact < 64 || non_exact * 10 < sampled {
    return false;
  }

  let bits = |h: &[[u32; LEVELS]; 4]| -> f64 { h.iter().map(|c| channel_bits(c)).sum() };
  let raw_bits = bits(&raw).min(bits(&raw_lg));
  let pred_bits = bits(&pred).min(bits(&pred_lg));

  if pred_bits >= raw_bits * 0.78 {
    return false;
  }
  Tokens::sample_repeats(pixels, width).is_none_or(|sample| !sample.has_repeats())
}

/// A picture after its transforms, which `bits` holds.
struct Trial {
  bits: Bits,
  width: usize,
  tokens: Tokens,
}

impl Trial {
  /// The tokens of pixels that have gone through the transforms in `bits`.
  fn new(bits: Bits, pixels: &[Pixel], width: usize) -> Self {
    Self::new_with(bits, pixels, width, false)
  }

  fn new_with(bits: Bits, pixels: &[Pixel], width: usize, predicted: bool) -> Self {
    let mut tokens = Tokens::new_with(pixels, width, predicted);

    tokens.cache(pixels, width, std::convert::identity);
    Self {
      bits,
      width,
      tokens,
    }
  }

  /// Several pixels to a byte.
  fn packed(mut bits: Bits, palette: &Palette, pixels: &[Pixel], width: usize) -> Self {
    palette.write(&mut bits);
    Self::new(
      bits,
      &palette.indices(pixels, width),
      width.div_ceil(1 << palette.packing()),
    )
  }

  /// Residuals of a predictor for each block, less what their colors share where that pays. Or of
  /// one for the whole picture, which keeps repeated differences in one run across block boundaries.
  fn predicted(mut bits: Bits, pixels: &[Pixel], width: usize, by_block: bool, fast: bool) -> Self {
    let by_block = THOROUGH && by_block;
    let owned_modes;
    let modes: &[Pixel] = if by_block {
      owned_modes = block_modes(pixels, width, fast);
      &owned_modes
    } else {
      &[[0, 2, 0, 255]]
    };
    let stride = width.div_ceil(BLOCK);

    // A single-symbol code repeats the same predictor over the entire map.
    bits.write(1 | ((BLOCK.ilog2() - 2) << 3), 6);
    bits.picture(modes, stride.min(modes.len()));
    let mut pixels = subtract_predictions(pixels, width, modes);

    let (use_green, zero_per_mille) = green_explains(&pixels);
    if use_green {
      subtract_green(&mut pixels, &mut bits);
    }
    if by_block && let Some(factors) = color_factors(&pixels, width, fast) {
      bits.write(0b011 | ((BLOCK.ilog2() - 2) << 3), 6);
      bits.picture(&factors, stride);
      subtract_colors(&mut pixels, width, &factors);
    }
    if THOROUGH {
      if !fast {
        return Self::new(bits, &pixels, width);
      }
      if let Some(sample) = Tokens::sample_repeats(&pixels, width) {
        if sample.has_repeats() {
          return Self::new(bits, &pixels, width);
        }
        if sample.neighbor_per_mille < 350 {
          if sample.neighbor_per_mille < 60 && sample.hash_extra_per_mille < 40 {
            return Self {
              bits,
              width,
              tokens: Tokens::from_literals(pixels),
            };
          }
          let mut tokens = Tokens::from_neighbors(&pixels, width);
          tokens.cache(&pixels, width, |p| p);
          return Self {
            bits,
            width,
            tokens,
          };
        }
      }
      return Self::new_with(bits, &pixels, width, true);
    }
    if pixels.len() >= 131_072
      && zero_per_mille < 450
      && let Some(sample) = Tokens::sample_repeats(&pixels, width)
      && !sample.has_repeats()
      && sample.neighbor_per_mille < 200
    {
      if sample.neighbor_per_mille < 60 && sample.hash_extra_per_mille < 40 {
        return Self {
          bits,
          width,
          tokens: Tokens::from_literals(pixels),
        };
      }
      return Self {
        bits,
        width,
        tokens: Tokens::from_neighbors(&pixels, width),
      };
    }
    Self::new(bits, &pixels, width)
  }

  fn best(bits: Bits, pixels: &[Pixel], width: usize) -> Self {
    if !THOROUGH {
      return Self::predicted(bits, pixels, width, false, false);
    }

    let palette = Palette::new(pixels);
    let palette = palette.as_ref();

    // Bytes that hold several pixels win over every other way.
    if let Some(palette) = palette
      && palette.packing() > 0
    {
      return Self::packed(bits, palette, pixels, width);
    }

    if palette.is_none() && prefers_prediction(pixels, width) {
      return Self::predicted(bits, pixels, width, true, true);
    }

    let copies = Tokens::new(pixels, width);
    let Some((names, predicts)) = Names::renaming(&copies, pixels, width, palette) else {
      drop(copies);
      return Self::predicted(bits, pixels, width, true, false);
    };

    if !predicts {
      return names.apply(bits, pixels, width, copies);
    }

    let ((renamed, least), (above, cost)) = join(
      || names.apply(bits.clone(), pixels, width, copies).with_cost(),
      || Self::predicted(bits.clone(), pixels, width, false, false).with_cost(),
    );
    let (best, least) = if cost < least {
      (above, cost)
    } else {
      (renamed, least)
    };

    // Predictors for each block seldom save more than this over one for the whole picture.
    if cost > least * 1.2 {
      return best;
    }

    let blocks = Self::predicted(bits, pixels, width, true, false);

    if blocks.cost() < least { blocks } else { best }
  }

  fn with_cost(self) -> (Self, f64) {
    let cost = self.cost();

    (self, cost)
  }

  /// The bits this takes, by estimate.
  fn cost(&self) -> f64 {
    self.bits.len() as f64 + self.tokens.histogram().bits()
  }
}

/// Fills in the sizes in the headers.
fn seal(bits: Bits) -> Vec<u8> {
  let mut file = bits.finish();
  let data = file.len() - 20;

  if data % 2 == 1 {
    file.push(0);
  }

  let size = file.len() - 8;

  file[4..8].copy_from_slice(&(size as u32).to_le_bytes());
  file[16..20].copy_from_slice(&(data as u32).to_le_bytes());
  file
}

#[cfg(feature = "webp-reader")]
pub use super::webp_reader::lossy::writer::encode_webp_lossy;

#[cfg(feature = "webp-reader")]
pub(crate) fn alpha_stream(rgba: &[Pixel], width: usize) -> Vec<u8> {
  let pixels: Vec<_> = rgba.iter().map(|pixel| [0, pixel[3], 0, 255]).collect();
  let mut bits = Bits::new(vec![1]);
  bits.write(0, 1);
  let mut tokens = Tokens::new(&pixels, width);
  tokens.cache(&pixels, width, std::convert::identity);
  tokens.write(&mut bits, width, true);
  bits.finish()
}

#[cfg(feature = "rayon")]
pub(super) fn is_parallel() -> bool {
  rayon::current_num_threads() > 1
}

#[cfg(not(feature = "rayon"))]
pub(super) fn is_parallel() -> bool {
  false
}

#[cfg(test)]
mod tests {
  #[cfg(feature = "webp-reader")]
  use super::tokens::MAX_RUN;
  use super::{MAX_SIDE, encode_webp_lossless};
  #[cfg(feature = "webp-reader")]
  use crate::resources::webp_reader::WebpReader;

  #[cfg(feature = "rayon")]
  #[test]
  fn threads_do_not_change_the_file() {
    // Text over a gradient, which tries every way.
    let (width, height) = (300_u32, 200_u32);
    let rgba: Vec<u8> = (0..width * height)
      .flat_map(|index| {
        let (x, y) = (index % width, index / width);

        if (x / 3 + y / 5) % 17 == 0 && y % 40 < 12 {
          [255, 255, 255, 255]
        } else {
          [(x / 3) as u8, (y / 2) as u8, ((x + y) / 4) as u8, 255]
        }
      })
      .collect();
    let write = |threads| {
      rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()
        .unwrap()
        .install(|| encode_webp_lossless(&rgba, (width, height), false).unwrap())
    };

    assert_eq!(write(1), write(4));
  }

  #[test]
  fn an_unused_last_group_does_not_shift_the_pixels() {
    let mut state = 1_u32;
    let rgba: Vec<u8> = (0..96 * 32)
      .flat_map(|index| {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let [red, green, blue, _] = state.to_be_bytes();

        match index % 96 / 32 {
          0 => [0, 0, 0, 255],
          1 => [red & 1, green & 1, blue & 1, 255],
          _ => [red, green, blue, 255],
        }
      })
      .collect();
    let encoded = encode_webp_lossless(&rgba, (96, 32), false).unwrap();
    #[cfg(feature = "webp-reader")]
    assert_eq!(
      WebpReader::new(&encoded).unwrap().read_rgba().unwrap(),
      rgba
    );
    assert_eq!(
      encoded,
      include_bytes!("../../../tests/webp/three-groups.webp")
    );
  }

  #[test]
  fn a_single_literal_fills_the_canvas() {
    let pixel = [12, 128, 255, 37];
    let encoded = encode_webp_lossless(&pixel.repeat(257 * 33), (257, 33), true).unwrap();
    #[cfg(feature = "webp-reader")]
    assert_eq!(
      WebpReader::new(&encoded).unwrap().read_rgba().unwrap(),
      pixel.repeat(257 * 33)
    );
    assert_eq!(encoded, include_bytes!("../../../tests/webp/solid.webp"));
  }

  #[test]
  fn repeated_tiles() {
    let rgba: Vec<u8> = (0..32 * 12)
      .flat_map(|index| {
        if (index % 32 / 4 + index / 128) % 2 == 0 {
          [12, 128, 255, 255]
        } else {
          [index as u8, 42, 255, 0]
        }
      })
      .collect();
    assert_eq!(
      encode_webp_lossless(&rgba, (32, 12), true).unwrap(),
      include_bytes!("../../../tests/webp/tiles.webp")
    );
  }

  #[test]
  fn halves_with_other_colors_have_codes_of_their_own() {
    let mut state = 1_u32;
    let rgba: Vec<u8> = (0..256 * 256)
      .flat_map(|index| {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);

        let level = (state >> 28) as u8;

        [
          0,
          if index % 256 < 128 {
            level * 9
          } else {
            200 + level / 8 * 50
          },
          0,
          255,
        ]
      })
      .collect();
    let encoded = encode_webp_lossless(&rgba, (256, 256), false).unwrap();

    // Four bits and one bit tell the colors of each half apart. One code needs five and two.
    assert!(encoded.len() < 256 * 256 * 3 / 8);
    #[cfg(feature = "webp-reader")]
    assert_eq!(
      WebpReader::new(&encoded).unwrap().read_rgba().unwrap(),
      rgba
    );
  }

  #[test]
  fn slanted_stripes_repeat() {
    // Each row is the one above, moved by one pixel.
    let rgba: Vec<u8> = (0..400_usize)
      .flat_map(|y| (0..640).map(move |x| (640 + x - y) % 28 < 14))
      .flat_map(|dark| [255, if dark { 158 } else { 191 }, 11, 255])
      .collect();

    assert!(
      encode_webp_lossless(&rgba, (640, 400), false)
        .unwrap()
        .len()
        < 2000
    );
  }

  #[test]
  #[cfg(feature = "webp-reader")]
  fn lossless_patterns_round_trip() {
    let noise = |index: usize| (index as u32).wrapping_mul(2_654_435_761) >> 11;
    // Numbers whose levels come ever half as often, which need the longest codes there are.
    let rare = |index: usize| (noise(index) | 1 << 24).trailing_zeros() * 9;
    let few = |index: usize, colors: usize| (index * index / 7 % colors) as u32 * 0x0103_0507;
    let patterns: [&dyn Fn(usize) -> u32; 11] = [
      &|_| 0x4080_C0FF,
      &|index| (index as u32 / 9).wrapping_mul(0x0102_0304),
      &|index| if index % 5000 < 4600 { 7 } else { noise(index) },
      &noise,
      &|index| rare(index) | rare(index * 3) << 8 | rare(index * 7) << 16,
      &|index| [0x00FF_FFFF, 0x7F00_0000][index / 3 % 2],
      &|index| few(index, 4),
      &|index| few(index, 13),
      &|index| few(index, 200),
      &|index| (index % 640 / 3 + index / 640) as u32 * 0x0001_0101,
      &|index| ((index % 641 / 7) as u32 * 0x0001_0002) | ((index / 5000) as u32 * 0x100),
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

          let encoded = encode_webp_lossless(&rgba, size, has_alpha).unwrap();
          let reader = WebpReader::new(&encoded).unwrap();
          assert_eq!(reader.size(), size);
          let decoded = reader.read_rgba().unwrap();
          assert!(
            decoded == rgba,
            "pattern {pattern}, {size:?}, alpha {has_alpha}"
          );
        }
      }
    }
  }

  #[test]
  #[cfg(feature = "webp-reader")]
  fn structured_pictures_round_trip() {
    struct Rng(u64);
    impl Rng {
      fn new(seed: u64) -> Self {
        Self(seed ^ 0x9E37_79B9_7F4A_7C15)
      }
      fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
      }
      fn range(&mut self, lo: usize, hi: usize) -> usize {
        if hi <= lo {
          lo
        } else {
          lo + (self.next() as usize % (hi - lo))
        }
      }
      fn byte(&mut self) -> u8 {
        (self.next() >> 24) as u8
      }
    }

    let fill = |rgba: &mut [u8],
                w: usize,
                rect: (usize, usize, usize, usize),
                kind: usize,
                has_alpha: bool,
                rng: &mut Rng| {
      let (x0, y0, x1, y1) = rect;
      let c0 = [
        rng.byte(),
        rng.byte(),
        rng.byte(),
        if has_alpha { rng.byte() } else { 255 },
      ];
      let c1 = [
        rng.byte(),
        rng.byte(),
        rng.byte(),
        if has_alpha { rng.byte() } else { 255 },
      ];
      let step_x = rng.range(1, 20);
      let step_y = rng.range(1, 20);
      let mask = [0x0F_u8, 0x3F, 0x7F, 0xFF][rng.range(0, 4)];
      let base = [rng.byte(), rng.byte(), rng.byte()];
      let rw = (x1 - x0).max(1);
      let rh = (y1 - y0).max(1);
      for y in y0..y1 {
        let ly = y - y0;
        for x in x0..x1 {
          let lx = x - x0;
          let px = match kind {
            0 => c0,
            1 => {
              let t = ((lx * 255 / rw) + (ly * 255 / rh)) / 2;
              let lerp =
                |a: u8, b: u8| ((usize::from(a) * (255 - t) + usize::from(b) * t) / 255) as u8;
              [
                lerp(c0[0], c1[0]),
                lerp(c0[1], c1[1]),
                lerp(c0[2], c1[2]),
                if has_alpha { lerp(c0[3], c1[3]) } else { 255 },
              ]
            }
            2 => {
              let v = rng.next();
              [
                base[0].wrapping_add((v as u8) & mask),
                base[1].wrapping_add(((v >> 8) as u8) & mask),
                base[2].wrapping_add(((v >> 16) as u8) & mask),
                if has_alpha {
                  ((v >> 24) as u8) | 0x80
                } else {
                  255
                },
              ]
            }
            3 => {
              let pat = if step_x.is_multiple_of(2) {
                (lx + ly) / step_x % 2 == 0
              } else {
                ly % step_y < (step_y / 2).max(1)
              };
              if pat { c0 } else { c1 }
            }
            4 => {
              let cx = lx % 10;
              let cy = ly % 16;
              let word = ((lx / 10) * 31 + (ly / 16) * 97) ^ (step_x * 13);
              let ink = (1..=7).contains(&cx)
                && (2..=12).contains(&cy)
                && ((word >> ((cx + cy) & 15)) & 1 == 1);
              if ink { c1 } else { c0 }
            }
            _ => {
              let v = rng.next();
              let n = |s: u32| (((v >> s) & 7) as i32) - 3;
              [
                ((lx * 200 / rw) as i32 + (ly * 55 / rh) as i32 + n(0)).clamp(0, 255) as u8,
                ((ly * 220 / rh) as i32 + n(8)).clamp(0, 255) as u8,
                (255 - (lx * 180 / rw) as i32 + n(16)).clamp(0, 255) as u8,
                if has_alpha {
                  (200 + n(24) * 5).clamp(0, 255) as u8
                } else {
                  255
                },
              ]
            }
          };
          let idx = (y * w + x) * 4;
          rgba[idx..idx + 4].copy_from_slice(&px);
        }
      }
    };

    let check = |label: &str, rgba: &[u8], w: u32, h: u32, has_alpha: bool| -> usize {
      let encoded = encode_webp_lossless(rgba, (w, h), has_alpha).unwrap();
      let reader = WebpReader::new(&encoded)
        .unwrap_or_else(|e| panic!("WebpReader failed on {label} ({w}x{h}): {e:?}"));
      assert_eq!(reader.size(), (w, h), "size mismatch on {label}");
      let decoded = reader.read_rgba().unwrap();
      assert!(decoded == rgba, "pixel mismatch on {label} ({w}x{h})");
      encoded.len()
    };

    // Multi-band final copy regressions (non-block-multiple footer and tall strip).
    {
      let (w, h) = (800_usize, 450_usize);
      let mut rgba = vec![0_u8; w * h * 4];
      let mut rng = Rng::new(10_001);
      fill(&mut rgba, w, (0, 0, w, 177), 2, false, &mut rng);
      fill(&mut rgba, w, (0, 177, w, 354), 2, false, &mut rng);
      fill(&mut rgba, w, (0, 354, w, h), 0, false, &mut rng);
      check("800x450_noise_footer", &rgba, w as u32, h as u32, false);
    }
    {
      let (w, h) = (16_usize, 8000_usize);
      let mut rgba = vec![0_u8; w * h * 4];
      let mut rng = Rng::new(10_002);
      fill(&mut rgba, w, (0, 0, w, 2500), 2, false, &mut rng);
      fill(&mut rgba, w, (0, 2500, w, 5000), 2, false, &mut rng);
      fill(&mut rgba, w, (0, 5000, w, h), 0, false, &mut rng);
      check("16x8000_noise_footer", &rgba, w as u32, h as u32, false);
    }
    // Distant identical panels 300 rows apart must keep full-search compression.
    {
      let (w, h) = (800_usize, 600_usize);
      let mut rgba = vec![0_u8; w * h * 4];
      let mut rng = Rng::new(10_003);
      fill(&mut rgba, w, (0, 0, w, 300), 1, false, &mut rng);
      fill(&mut rgba, w, (32, 24, w - 32, 160), 4, false, &mut rng);
      fill(&mut rgba, w, (32, 180, w - 32, 280), 5, false, &mut rng);
      let half = w * 300 * 4;
      rgba.copy_within(0..half, half);
      let len = check("800x600_two_panels", &rgba, w as u32, h as u32, false);
      // One panel alone is ~110 KB; without distant-copy detection two panels exceed 200 KB.
      assert!(len < 160_000, "distant panels grew too large: {len} bytes");
    }

    // Fixed-seed sweep across classes, alpha, extreme ratios, and non-block-multiple heights.
    let sizes = [
      (1, 1),
      (1, 2000),
      (2000, 1),
      (3, 1999),
      (1999, 3),
      (16, 1025),
      (1025, 16),
      (31, 65),
      (65, 31),
      (97, 131),
      (193, 211),
      (257, 129),
    ];
    for id in 0..160_usize {
      let mut rng = Rng::new((id as u64).wrapping_mul(0x517C_C1B7_2722_0A95) ^ 0xA5A5_5A5A);
      let (w, h) = if id < sizes.len() * 2 {
        sizes[id % sizes.len()]
      } else {
        (rng.range(1, 130), rng.range(1, 130))
      };
      let has_alpha = id.is_multiple_of(3);
      let mut rgba = vec![0_u8; w * h * 4];
      let n_rows = rng.range(1, 5).min(h);
      let n_cols = rng.range(1, 4).min(w);
      for r in 0..n_rows {
        let y0 = r * h / n_rows;
        let y1 = (r + 1) * h / n_rows;
        for c in 0..n_cols {
          let x0 = c * w / n_cols;
          let x1 = (c + 1) * w / n_cols;
          let kind = rng.range(0, 6);
          fill(&mut rgba, w, (x0, y0, x1, y1), kind, has_alpha, &mut rng);
        }
      }
      if id % 5 == 0 && h >= 8 {
        let ph = h / 2;
        let bytes = w * ph * 4;
        rgba.copy_within(0..bytes, w * (h - ph) * 4);
      }
      check("structured", &rgba, w as u32, h as u32, has_alpha);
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
