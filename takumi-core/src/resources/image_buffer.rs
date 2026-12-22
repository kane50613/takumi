//! Backend-agnostic decoded-image storage.

use std::sync::OnceLock;

use xxhash_rust::xxh3::Xxh3Default;

#[cfg(feature = "png")]
use super::alpha::demultiply_truncating_in_place;
pub use super::alpha::{demultiply_pixel, premultiply_pixel};
use super::alpha::{has_opaque_alpha, premultiply_rgba_in_place};
#[cfg(feature = "png")]
use crate::resources::{deflate::Deflating, png_encoder::Pixels};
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
  #[cfg(all(test, feature = "zlib"))]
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
  #[cfg(feature = "zlib")]
  pub fn encode_png(&self) -> Option<Vec<u8>> {
    self.encode_png_deflating().map(Deflating::into_ready)
  }

  /// [`Self::encode_png`], finished once the image data deflates.
  #[cfg(feature = "png")]
  pub fn encode_png_deflating(&self) -> Option<Deflating<Vec<u8>>> {
    let mut straight = self.data.clone();

    demultiply_truncating_in_place(&mut straight);

    Pixels::rgba(&straight, self.width as usize)?.encode().ok()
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

/// Premultiplied source-over of each pixel of `src` onto `dst`, which keeps `dst` under a clear
/// source and takes `src` over a clear destination.
#[inline(always)]
pub fn composite_premultiplied_over_row(dst: &mut [[u8; 4]], src: &[[u8; 4]]) {
  // Runs of a fixed length vectorize without a check for a shorter one.
  #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
  let (dst, src) = {
    let (dst, dst_tail) = dst.as_chunks_mut::<16>();
    let (src, src_tail) = src.as_chunks::<16>();

    for (dst, src) in dst.iter_mut().zip(src) {
      composite_over_run(dst, src);
    }
    (dst_tail, src_tail)
  };
  let (dst, dst_tail) = dst.as_chunks_mut::<4>();
  let (src, src_tail) = src.as_chunks::<4>();

  for (dst, src) in dst.iter_mut().zip(src) {
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    simd128::composite_over(dst, src);
    #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
    composite_over_run(dst, src);
  }
  for (dst, src) in dst_tail
    .as_chunks_mut::<1>()
    .0
    .iter_mut()
    .zip(src_tail.as_chunks::<1>().0)
  {
    composite_over_run(dst, src);
  }
}

/// [`composite_premultiplied_over_row`] of `src` with each pixel scaled by its alpha in `mask`.
#[inline(always)]
pub fn composite_masked_over_run(dst: &mut [[u8; 4]; 8], src: &[[u8; 4]; 8], mask: &[u8; 8]) {
  #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
  simd128::composite_masked_over(dst, src, mask);
  #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
  {
    let mut scaled = [[0; 4]; 8];

    for ((scaled, [r, g, b, a]), &alpha) in scaled.iter_mut().zip(src).zip(mask) {
      *scaled = [
        mul_div_255(*r, alpha),
        mul_div_255(*g, alpha),
        mul_div_255(*b, alpha),
        mul_div_255(*a, alpha),
      ];
    }
    composite_over_run(dst, &scaled);
  }
}

/// A run of pixels blends byte by byte and picks after, with word selects instead of branches, so
/// each pass vectorizes without splitting the channels.
#[inline(always)]
fn composite_over_run<const N: usize>(dst: &mut [[u8; 4]; N], src: &[[u8; 4]; N]) {
  let mut kept = [[0; 4]; N];
  let mut over = [[0; 4]; N];

  for (kept, src) in kept.iter_mut().zip(src) {
    *kept = [u8::MAX - src[3]; 4];
  }
  for (((over, dst), src), kept) in over
    .as_flattened_mut()
    .iter_mut()
    .zip(dst.as_flattened())
    .zip(src.as_flattened())
    .zip(kept.as_flattened())
  {
    *over = src.saturating_add(mul_div_255(*dst, *kept));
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

/// The kernels above in vectors, where LLVM spends most of its instructions on shuffles.
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
mod simd128 {
  use std::arch::wasm32::*;

  /// `composite_over_run`.
  #[inline(always)]
  pub(super) fn composite_over(dst: &mut [[u8; 4]; 4], src: &[[u8; 4]; 4]) {
    store(dst, over(load(dst), load(src)));
  }

  /// `composite_masked_over_run`.
  #[inline(always)]
  pub(super) fn composite_masked_over(dst: &mut [[u8; 4]; 8], src: &[[u8; 4]; 8], mask: &[u8; 8]) {
    let mask = u64x2_splat(u64::from_le_bytes(*mask));
    let masks = [
      i8x16_shuffle::<0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3>(mask, mask),
      i8x16_shuffle::<4, 4, 4, 4, 5, 5, 5, 5, 6, 6, 6, 6, 7, 7, 7, 7>(mask, mask),
    ];

    for ((dst, src), mask) in dst
      .as_chunks_mut()
      .0
      .iter_mut()
      .zip(src.as_chunks().0)
      .zip(masks)
    {
      store(dst, over(load(dst), scale(load(src), mask)));
    }
  }

  #[inline(always)]
  fn load(pixels: &[[u8; 4]; 4]) -> v128 {
    // SAFETY: the four pixels are 16 bytes, which load from any alignment.
    unsafe { v128_load(pixels.as_ptr().cast()) }
  }

  #[inline(always)]
  fn store(pixels: &mut [[u8; 4]; 4], bytes: v128) {
    // SAFETY: the four pixels are 16 bytes, which store to any alignment.
    unsafe { v128_store(pixels.as_mut_ptr().cast(), bytes) }
  }

  /// `mul_div_255` of each byte.
  #[inline(always)]
  fn scale(bytes: v128, factors: v128) -> v128 {
    let round = |product| {
      let biased = i16x8_add(product, i16x8_splat(128));

      u16x8_shr(i16x8_add(biased, u16x8_shr(biased, 8)), 8)
    };

    u8x16_narrow_i16x8(
      round(u16x8_extmul_low_u8x16(bytes, factors)),
      round(u16x8_extmul_high_u8x16(bytes, factors)),
    )
  }

  #[inline(always)]
  fn over(dst: v128, src: v128) -> v128 {
    let alpha = i8x16_shuffle::<3, 3, 3, 3, 7, 7, 7, 7, 11, 11, 11, 11, 15, 15, 15, 15>(src, src);
    let over = u8x16_add_sat(src, scale(dst, v128_not(alpha)));
    let is_clear = |pixels| u32x4_lt(pixels, u32x4_splat(1 << 24));

    v128_bitselect(dst, v128_bitselect(src, over, is_clear(dst)), is_clear(src))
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

#[cfg(test)]
mod tests {
  #[cfg(target_pointer_width = "32")]
  use super::ImageBuffer;
  use super::{demultiplied, demultiply_pixel, has_opaque_alpha};

  #[cfg(target_pointer_width = "32")]
  #[test]
  fn an_empty_image_with_rows_too_long_for_memory_is_rejected() {
    assert!(ImageBuffer::from_premultiplied_rgba(Vec::new(), 1 << 30, 0).is_none());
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
