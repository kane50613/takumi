//! Backend-agnostic decoded-image storage.

use std::{array, sync::OnceLock};

#[cfg(feature = "png")]
use png::Encoder;
use xxhash_rust::xxh3::Xxh3Default;

#[cfg(feature = "png")]
use crate::resources::png_encoder::{Pixels, PngEncoding};
use crate::style::math::mul_div_255;

/// A decoded image as premultiplied, row-major RGBA bytes.
#[derive(Debug, Clone)]
pub struct ImageBuffer {
  data: Vec<u8>,
  width: u32,
  height: u32,
  /// [`Self::is_opaque`], found once, as a decoder records whether a frame has alpha.
  opaque: OnceLock<bool>,
  /// [`Self::content_hash`], found once.
  content_hash: OnceLock<u64>,
}

impl ImageBuffer {
  /// Wraps premultiplied RGBA bytes. Returns `None` if `data.len() != width * height * 4`.
  pub fn from_premultiplied_rgba(data: Vec<u8>, width: u32, height: u32) -> Option<Self> {
    (data.len() == rgba_len(width, height)?).then_some(Self {
      data,
      width,
      height,
      opaque: OnceLock::new(),
      content_hash: OnceLock::new(),
    })
  }

  /// An image with no pixels, for an element that represents nothing.
  #[cfg(feature = "html")]
  pub(crate) fn empty() -> Self {
    Self {
      data: Vec::new(),
      width: 0,
      height: 0,
      opaque: OnceLock::new(),
      content_hash: OnceLock::new(),
    }
  }

  /// A single transparent pixel, for a draw with nothing to show.
  #[cfg(any(feature = "png", feature = "gif", feature = "webp"))]
  pub(crate) fn transparent_pixel() -> Self {
    Self {
      data: vec![0; 4],
      width: 1,
      height: 1,
      opaque: OnceLock::new(),
      content_hash: OnceLock::new(),
    }
  }

  /// Allocates a transparent (all-zero) buffer of the given size.
  #[cfg(all(test, feature = "png"))]
  pub(crate) fn new(width: u32, height: u32) -> Option<Self> {
    Some(Self {
      data: vec![0; rgba_len(width, height)?],
      width,
      height,
      opaque: OnceLock::new(),
      content_hash: OnceLock::new(),
    })
  }

  /// Builds a premultiplied buffer from straight-alpha RGBA bytes (row-major, 4 bytes/pixel).
  /// Returns `None` if `raw.len() != width * height * 4`.
  pub fn from_rgba_bytes(mut raw: Vec<u8>, width: u32, height: u32) -> Option<Self> {
    if !has_opaque_alpha(&raw) {
      premultiply_rgba_in_place(&mut raw);
    }
    Self::from_premultiplied_rgba(raw, width, height)
  }

  /// The image width in pixels.
  pub fn width(&self) -> u32 {
    self.width
  }

  /// The image height in pixels.
  pub fn height(&self) -> u32 {
    self.height
  }

  /// The premultiplied RGBA bytes, row-major.
  pub fn data(&self) -> &[u8] {
    &self.data
  }

  /// Whether every pixel is opaque, as Blink's decoders leave a frame without alpha.
  pub fn is_opaque(&self) -> bool {
    *self.opaque.get_or_init(|| has_opaque_alpha(&self.data))
  }

  /// A hash of the pixels and the width, which keys what
  /// [`Cache::encoded_image`](crate::resources::cache::Cache::encoded_image) keeps of the image.
  pub(crate) fn content_hash(&self) -> u64 {
    *self.content_hash.get_or_init(|| {
      let mut hasher = Xxh3Default::new();

      hasher.update(&self.width.to_le_bytes());
      hasher.update(&self.data);
      hasher.digest()
    })
  }

  /// Mutable access to the premultiplied RGBA bytes.
  pub fn data_mut(&mut self) -> &mut [u8] {
    self.opaque = OnceLock::new();
    self.content_hash = OnceLock::new();
    &mut self.data
  }

  /// Encodes the image as straight-alpha PNG bytes, for embedding in an SVG
  /// `<image>` data URL. Returns `None` if encoding fails.
  #[cfg(feature = "png")]
  pub fn encode_png(&self) -> Option<Vec<u8>> {
    let mut straight = self.data.clone();

    demultiply_truncating_in_place(&mut straight);

    let pixels = Pixels::rgba(&straight, self.width as usize)?;
    let mut out = Vec::new();
    let mut encoder = Encoder::new(&mut out, self.width, self.height);

    encoder.set_color(pixels.color_type());

    let mut writer = encoder.write_header().ok()?;

    PngEncoding::for_pixels(pixels)
      .write(&mut writer, pixels, None)
      .ok()?;
    writer.finish().ok()?;
    Some(out)
  }

  /// Reads the premultiplied RGBA value at `(x, y)`, or `[0; 4]` if out of bounds.
  pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
    if x >= self.width || y >= self.height {
      return [0; 4];
    }
    let index = ((y as usize * self.width as usize) + x as usize) * 4;
    [
      self.data[index],
      self.data[index + 1],
      self.data[index + 2],
      self.data[index + 3],
    ]
  }
}

/// Byte length of a `width` x `height` RGBA buffer, or `None` when it or one of its rows overflows
/// `usize`.
pub fn rgba_len(width: u32, height: u32) -> Option<usize> {
  (width as usize)
    .checked_mul(4)?
    .checked_mul(height as usize)
}

/// Converts one premultiplied pixel to straight alpha in integers, the same on every target.
#[inline]
pub fn demultiply_pixel(pixel: &mut [u8; 4]) {
  let alpha = pixel[3] as u32;

  if alpha == u8::MAX as u32 || alpha == 0 {
    return;
  }

  let reciprocal = u64::from(DEMULTIPLY_RECIPROCALS[alpha as usize]);

  for channel in &mut pixel[..3] {
    *channel = ((u64::from(*channel as u32 * 510 + alpha) * reciprocal) >> 32) as u8;
  }
}

/// `2^32 / (2 * alpha)` rounded up, which divides `channel * 510 + alpha` exactly for every
/// byte, so [`demultiply_pixel`] multiplies instead of dividing.
const DEMULTIPLY_RECIPROCALS: [u32; 256] = {
  let mut reciprocals = [0; 256];
  let mut alpha = 1;

  while alpha < 256 {
    reciprocals[alpha] = (1_u64 << 32).div_ceil(2 * alpha as u64) as u32;
    alpha += 1;
  }
  reciprocals
};

/// A pixel's channels in the 16-bit lanes of a word, which blends all four at once where a loop
/// over bytes does not vectorize.
#[derive(Clone, Copy)]
pub struct PixelWord(u64);

impl PixelWord {
  const BYTES: u64 = 0x00ff_00ff_00ff_00ff;
  const HALVES: u64 = 0x0080_0080_0080_0080;

  /// The lanes hold red, blue, green, and alpha from the lowest up.
  #[inline(always)]
  pub fn new(pixel: [u8; 4]) -> Self {
    let word = u64::from(u32::from_le_bytes(pixel));

    Self((word | (word << 24)) & Self::BYTES)
  }

  #[inline(always)]
  fn pixel(self) -> [u8; 4] {
    ((self.0 | (self.0 >> 24)) as u32).to_le_bytes()
  }

  #[inline(always)]
  fn alpha(self) -> u8 {
    (self.0 >> 48) as u8
  }

  /// [`mul_div_255`] of each channel.
  #[inline(always)]
  pub fn scaled(self, alpha: u8) -> Self {
    let product = self.0 * u64::from(alpha);
    let carry = ((product + Self::HALVES) >> 8) & Self::BYTES;

    Self(((product + carry + Self::HALVES) >> 8) & Self::BYTES)
  }

  /// This pixel over `dst`, as [`composite_premultiplied_over_row`] has it.
  #[inline(always)]
  pub fn over(self, dst: [u8; 4]) -> [u8; 4] {
    if self.alpha() == 0 {
      return dst;
    }
    if self.alpha() == u8::MAX || dst[3] == 0 {
      return self.pixel();
    }

    let sum = self.0 + Self::new(dst).scaled(u8::MAX - self.alpha()).0;
    let past = (sum >> 8) & Self::BYTES;

    Self((sum | ((past << 8) - past)) & Self::BYTES).pixel()
  }
}

/// Premultiplied source-over of each pixel of `src` onto `dst`, which keeps `dst` under a clear
/// source and takes `src` over a clear destination. A run of pixels blends first and picks after,
/// with word selects instead of branches, so both passes vectorize.
#[inline(always)]
pub fn composite_premultiplied_over_row(dst: &mut [[u8; 4]], src: &[[u8; 4]]) {
  if cfg!(target_arch = "wasm32") {
    for (dst, src) in dst.iter_mut().zip(src) {
      *dst = PixelWord::new(*src).over(*dst);
    }
    return;
  }

  const RUN: usize = 64;

  for (dst, src) in dst.chunks_mut(RUN).zip(src.chunks(RUN)) {
    let mut over = [[0; 4]; RUN];

    for ((over, dst), src) in over.iter_mut().zip(&*dst).zip(src) {
      let inverse = u8::MAX - src[3];

      *over = array::from_fn(|lane| src[lane].saturating_add(mul_div_255(dst[lane], inverse)));
    }

    for ((dst, src), over) in dst.iter_mut().zip(src).zip(&over) {
      // Each pixel as a little-endian word, its alpha in the top byte.
      let [destination, source, over] = [*dst, *src, *over].map(u32::from_le_bytes);
      let picked = if source >> 24 == 0 {
        destination
      } else if destination >> 24 == 0 {
        source
      } else {
        over
      };

      *dst = picked.to_le_bytes();
    }
  }
}

/// `pixel` converted to straight alpha by [`demultiply_pixel`].
pub fn demultiplied(mut pixel: [u8; 4]) -> [u8; 4] {
  demultiply_pixel(&mut pixel);
  pixel
}

/// `pixel` when it is a valid premultiplied color, no channel above its alpha, and transparent
/// otherwise.
pub fn premultiplied_or_transparent(pixel: [u8; 4]) -> [u8; 4] {
  if pixel[..3].iter().all(|&channel| channel <= pixel[3]) {
    pixel
  } else {
    [0; 4]
  }
}

/// Converts one straight-alpha RGBA pixel to premultiplied alpha.
#[inline(always)]
pub fn premultiply_pixel([red, green, blue, alpha]: [u8; 4]) -> [u8; 4] {
  if alpha == u8::MAX {
    return [red, green, blue, alpha];
  }

  let scale = |channel: u8| mul_div_255(channel, alpha);

  [scale(red), scale(green), scale(blue), alpha]
}

/// Converts premultiplied RGBA bytes to straight alpha in place, truncating
/// where [`demultiply_pixel`] rounds.
#[cfg(feature = "png")]
fn demultiply_truncating_in_place(data: &mut [u8]) {
  for pixel in data.as_chunks_mut::<4>().0 {
    let alpha = pixel[3];
    if alpha != 0 && alpha != 255 {
      let alpha = alpha as u16;
      pixel[0] = (pixel[0] as u16 * 255 / alpha).min(255) as u8;
      pixel[1] = (pixel[1] as u16 * 255 / alpha).min(255) as u8;
      pixel[2] = (pixel[2] as u16 * 255 / alpha).min(255) as u8;
    }
  }
}

const ALPHA_MASK_U128: u128 =
  u128::from_ne_bytes([0, 0, 0, 0xFF, 0, 0, 0, 0xFF, 0, 0, 0, 0xFF, 0, 0, 0, 0xFF]);

fn has_opaque_alpha(raw: &[u8]) -> bool {
  let (chunks, remainder) = raw.as_chunks::<16>();
  for chunk in chunks {
    if u128::from_ne_bytes(*chunk) & ALPHA_MASK_U128 != ALPHA_MASK_U128 {
      return false;
    }
  }
  remainder
    .as_chunks::<4>()
    .0
    .iter()
    .all(|pixel| pixel[3] == u8::MAX)
}

#[inline(always)]
pub(crate) fn premultiply_rgba_in_place(raw: &mut [u8]) {
  for pixel in raw.as_chunks_mut::<4>().0 {
    if pixel[3] != u8::MAX {
      *pixel = premultiply_pixel(*pixel);
    }
  }
}

#[cfg(test)]
mod tests {
  #[cfg(target_pointer_width = "32")]
  use super::ImageBuffer;
  use super::{PixelWord, demultiplied, demultiply_pixel, has_opaque_alpha};
  use crate::style::math::mul_div_255;

  #[cfg(target_pointer_width = "32")]
  #[test]
  fn an_empty_image_with_rows_too_long_for_memory_is_rejected() {
    assert!(ImageBuffer::from_premultiplied_rgba(Vec::new(), 1 << 30, 0).is_none());
  }

  #[test]
  fn a_pixel_word_scales_and_blends_as_its_bytes_do() {
    for alpha in 0..=u8::MAX {
      for channel in 0..=u8::MAX {
        let source = [channel, alpha, channel / 2, alpha];
        let scaled = PixelWord::new([channel; 4]).scaled(alpha).pixel();

        assert_eq!(scaled, [mul_div_255(channel, alpha); 4]);

        for below in [0, 1, 127, 254, 255] {
          let dst = [below, channel, 255, below];
          let over = match (alpha, below) {
            (0, _) => dst,
            (_, 0) => source,
            _ => std::array::from_fn(|lane| {
              source[lane].saturating_add(mul_div_255(dst[lane], u8::MAX - alpha))
            }),
          };

          assert_eq!(PixelWord::new(source).over(dst), over, "{source:?} {dst:?}");
        }
      }
    }
  }

  #[test]
  fn demultiplying_an_exact_half_rounds_up() {
    // 86 × 255 / 172 is exactly 127.5, which a floating-point divide by 172 / 255 lands under.
    assert_eq!(demultiplied([0, 86, 172, 172]), [0, 128, 255, 172]);
  }

  #[test]
  fn demultiply_matches_rounded_division_for_every_byte() {
    for alpha in 1..u8::MAX {
      for channel in 0..=u8::MAX {
        let mut pixel = [channel, channel, channel, alpha];
        let divided =
          ((u32::from(channel) * 510 + u32::from(alpha)) / (u32::from(alpha) * 2)) as u8;

        demultiply_pixel(&mut pixel);
        assert_eq!(
          pixel,
          [divided, divided, divided, alpha],
          "{channel} at alpha {alpha}"
        );
      }
    }
  }

  fn pixel(r: u8, g: u8, b: u8, a: u8) -> [u8; 4] {
    [r, g, b, a]
  }

  fn flatten(pixels: &[[u8; 4]]) -> Vec<u8> {
    pixels.iter().flatten().copied().collect()
  }

  #[test]
  fn empty_slice_is_opaque() {
    assert!(has_opaque_alpha(&[]));
  }

  #[test]
  fn fully_opaque_short_under_16_bytes() {
    let raw = flatten(&[
      pixel(1, 2, 3, 255),
      pixel(4, 5, 6, 255),
      pixel(7, 8, 9, 255),
    ]);
    assert!(has_opaque_alpha(&raw));
  }

  #[test]
  fn fully_opaque_exactly_one_chunk() {
    let raw = flatten(&[pixel(1, 2, 3, 255); 4]);
    assert!(has_opaque_alpha(&raw));
  }

  #[test]
  fn fully_opaque_chunk_plus_tail() {
    let mut raw = flatten(&[pixel(1, 2, 3, 255); 4]);
    raw.extend_from_slice(&[pixel(9, 9, 9, 255), pixel(8, 8, 8, 255)].concat());
    assert!(has_opaque_alpha(&raw));
  }

  #[test]
  fn detects_non_opaque_inside_chunk() {
    let mut pixels = [pixel(1, 2, 3, 255); 4];
    pixels[2][3] = 254;
    assert!(!has_opaque_alpha(&flatten(&pixels)));
  }

  #[test]
  fn detects_non_opaque_in_tail() {
    let mut raw = flatten(&[pixel(1, 2, 3, 255); 4]);
    raw.extend_from_slice(&pixel(0, 0, 0, 0));
    assert!(!has_opaque_alpha(&raw));
  }

  #[test]
  fn detects_first_non_opaque() {
    let mut pixels = [pixel(1, 2, 3, 255); 8];
    pixels[0][3] = 0;
    assert!(!has_opaque_alpha(&flatten(&pixels)));
  }

  #[test]
  fn rgb_values_do_not_affect_result() {
    let raw = flatten(&[pixel(255, 255, 255, 255); 8]);
    assert!(has_opaque_alpha(&raw));
    let raw = flatten(&[pixel(255, 255, 255, 0); 8]);
    assert!(!has_opaque_alpha(&raw));
  }
}
