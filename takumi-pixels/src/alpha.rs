//! Straight and premultiplied RGBA pixels.

#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
use core::arch::aarch64::*;
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
use core::arch::wasm32::*;
#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
use core::arch::x86_64::*;

/// Rounds the product of two bytes divided by 255 to the nearest integer.
#[inline(always)]
pub fn div_255(v: u16) -> u8 {
  debug_assert!(v <= 255 * 255, "{v} is past the product of two bytes");

  ((v + ((v + 128) >> 8) + 128) >> 8) as u8
}

/// [`div_255`] of `a * b`, in 16-bit lanes so a loop over bytes vectorizes twice as wide.
#[inline(always)]
pub fn mul_div_255(a: u8, b: u8) -> u8 {
  div_255(u16::from(a) * u16::from(b))
}

const ALPHA_MASK_U128: u128 =
  u128::from_ne_bytes([0, 0, 0, 0xFF, 0, 0, 0, 0xFF, 0, 0, 0, 0xFF, 0, 0, 0, 0xFF]);

/// Whether every complete RGBA pixel has alpha 255.
pub fn has_opaque_alpha(raw: &[u8]) -> bool {
  let (blocks, remainder) = raw.as_chunks::<64>();

  for block in blocks {
    let words = block.as_chunks::<16>().0;
    let combined = u128::from_ne_bytes(words[0])
      & u128::from_ne_bytes(words[1])
      & u128::from_ne_bytes(words[2])
      & u128::from_ne_bytes(words[3]);

    if combined & ALPHA_MASK_U128 != ALPHA_MASK_U128 {
      return false;
    }
  }
  remainder
    .as_chunks::<4>()
    .0
    .iter()
    .all(|pixel| pixel[3] == u8::MAX)
}

/// Converts a straight-alpha pixel to premultiplied RGBA.
#[inline]
pub fn premultiply_pixel([r, g, b, a]: [u8; 4]) -> [u8; 4] {
  [mul_div_255(r, a), mul_div_255(g, a), mul_div_255(b, a), a]
}

/// Premultiplies complete RGBA pixels, leaving any trailing bytes alone.
pub fn premultiply_rgba_in_place(raw: &mut [u8]) {
  let (blocks, tail) = raw.as_chunks_mut::<16>();

  for block in blocks {
    premultiply_block(block);
  }
  premultiply_portable(tail);
}

fn premultiply_portable(raw: &mut [u8]) {
  for pixel in raw.as_chunks_mut::<4>().0 {
    *pixel = premultiply_pixel(*pixel);
  }
}

#[cfg(not(any(
  all(target_arch = "wasm32", target_feature = "simd128"),
  all(target_arch = "aarch64", target_feature = "neon"),
  all(target_arch = "x86_64", target_feature = "sse2")
)))]
fn premultiply_block(block: &mut [u8; 16]) {
  premultiply_portable(block);
}

// Each vector uses 255 in the alpha lane so scaling by alpha preserves it.
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
fn premultiply_block(block: &mut [u8; 16]) {
  // SAFETY: The load and store cover exactly one 16-byte block.
  unsafe {
    let ptr = block.as_mut_ptr().cast();
    let rgba = v128_load(ptr);

    if !v128_any_true(u32x4_lt(rgba, u32x4_splat(0xff00_0000))) {
      return;
    }
    let alpha = i8x16_shuffle::<3, 3, 3, 3, 7, 7, 7, 7, 11, 11, 11, 11, 15, 15, 15, 15>(rgba, rgba);
    let rgb = v128_or(rgba, u32x4_splat(0xff00_0000));
    let round = |product| {
      let biased = i16x8_add(product, i16x8_splat(128));

      u16x8_shr(i16x8_add(biased, u16x8_shr(biased, 8)), 8)
    };
    let low = round(u16x8_extmul_low_u8x16(rgb, alpha));
    let high = round(u16x8_extmul_high_u8x16(rgb, alpha));

    v128_store(ptr, u8x16_narrow_i16x8(low, high));
  }
}

#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
fn premultiply_block(block: &mut [u8; 16]) {
  // SAFETY: The block spans exactly 16 bytes and NEON is enabled.
  unsafe {
    let rgba = vld1q_u8(block.as_ptr());
    let alpha = vqtbl1q_u8(
      rgba,
      vld1q_u8([3, 3, 3, 3, 7, 7, 7, 7, 11, 11, 11, 11, 15, 15, 15, 15].as_ptr()),
    );

    if vminvq_u8(alpha) == 255 {
      return;
    }
    let rgb = vorrq_u8(
      rgba,
      vreinterpretq_u8_u32(vdupq_n_u32(u32::from_ne_bytes([0, 0, 0, 255]))),
    );
    let round = |product| {
      let biased = vaddq_u16(product, vdupq_n_u16(128));

      vshrn_n_u16::<8>(vsraq_n_u16::<8>(biased, biased))
    };
    let low = round(vmull_u8(vget_low_u8(rgb), vget_low_u8(alpha)));
    let high = round(vmull_high_u8(rgb, alpha));

    vst1q_u8(block.as_mut_ptr(), vcombine_u8(low, high));
  }
}

#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
fn premultiply_block(block: &mut [u8; 16]) {
  // SAFETY: The block spans exactly 16 bytes and SSE2 is enabled.
  unsafe {
    let ptr = block.as_mut_ptr().cast();
    let rgba = _mm_loadu_si128(ptr);
    let mask = _mm_set1_epi32(i32::from_le_bytes([0, 0, 0, 255]));

    if _mm_movemask_epi8(_mm_cmpeq_epi8(rgba, mask)) & 0x8888 == 0x8888 {
      return;
    }
    let rgb = _mm_or_si128(rgba, mask);
    let alpha = _mm_srli_epi32::<24>(rgba);
    let scale = |value, factor| {
      let biased = _mm_add_epi16(_mm_mullo_epi16(value, factor), _mm_set1_epi16(128));

      _mm_srli_epi16::<8>(_mm_add_epi16(biased, _mm_srli_epi16::<8>(biased)))
    };
    let factors = _mm_or_si128(alpha, _mm_slli_epi32::<16>(alpha));
    let low = scale(
      _mm_unpacklo_epi8(rgb, _mm_setzero_si128()),
      _mm_unpacklo_epi32(factors, factors),
    );
    let high = scale(
      _mm_unpackhi_epi8(rgb, _mm_setzero_si128()),
      _mm_unpackhi_epi32(factors, factors),
    );

    _mm_storeu_si128(ptr, _mm_packus_epi16(low, high));
  }
}

/// Converts one RGBA pixel to straight alpha, rounding halves up.
#[inline]
pub fn demultiply_pixel(pixel: &mut [u8; 4]) {
  let alpha = pixel[3];

  if alpha != 0 && alpha != 255 {
    // Odd divisors have no ties. Center the scale error within half a step (1/510).
    let bias = if alpha.is_multiple_of(2) {
      32768
    } else {
      32768 - 128
    };

    let [r, g, b] = straight_channels(*pixel, bias).map(|value| value as u8);

    *pixel = [r, g, b, alpha];
  }
}

/// Converts RGBA pixels to straight alpha for PNG, truncating and saturating each channel.
pub fn demultiply_truncating_in_place(raw: &mut [u8]) {
  for pixel in raw.as_chunks_mut::<4>().0 {
    let alpha = pixel[3];

    if alpha != 0 && alpha != 255 {
      let [r, g, b] = straight_channels(*pixel, 0).map(|value| value.min(255) as u8);

      *pixel = [r, g, b, alpha];
    }
  }
}

#[inline]
fn straight_channels([r, g, b, alpha]: [u8; 4], bias: u32) -> [u32; 3] {
  // Rounding the scale up adds less than 255/65536, below the smallest nonzero step (1/255).
  let scale = 1 + ((255_u32 << 16) - 1) / u32::from(alpha);

  [r, g, b].map(|value| (u32::from(value) * scale + bias) >> 16)
}

#[cfg(test)]
mod tests {
  use core::array;

  use super::{
    demultiply_pixel, demultiply_truncating_in_place, has_opaque_alpha, premultiply_portable,
    premultiply_rgba_in_place,
  };

  #[test]
  fn every_channel_and_alpha_matches_scalar_arithmetic() {
    for alpha in 0..=255 {
      let pixels: [[u8; 4]; 256] = array::from_fn(|i| {
        let v = i as u8;

        [v, 255 - v, v.wrapping_mul(7), alpha]
      });
      let mut reference = pixels;
      let mut multiplied = pixels;
      let mut truncated = pixels;

      premultiply_portable(reference.as_flattened_mut());
      premultiply_rgba_in_place(multiplied.as_flattened_mut());
      assert_eq!(multiplied, reference);
      demultiply_truncating_in_place(truncated.as_flattened_mut());

      for (i, mut pixel) in pixels.into_iter().enumerate() {
        let mut rounded = pixel;
        let mut floor = pixel;

        if alpha != 0 {
          let a = u32::from(alpha);

          for lane in 0..3 {
            let product = u32::from(pixel[lane]) * 255;

            floor[lane] = (product / a).min(255) as u8;
            rounded[lane] = ((product * 2 + a) / (2 * a)) as u8;
          }
        }
        demultiply_pixel(&mut pixel);
        assert_eq!(pixel, rounded);
        assert_eq!(truncated[i], floor);
      }
    }
  }

  #[test]
  fn mixed_alpha_and_partial_blocks_match_the_portable_loop() {
    let bytes: [u8; 528] = array::from_fn(|i| (i * 173 + i / 3) as u8);

    for n in 0..=bytes.len() {
      let mut actual = bytes;
      let mut expected = bytes;

      premultiply_portable(&mut expected[..n]);
      premultiply_rgba_in_place(&mut actual[..n]);
      assert_eq!(actual, expected);
      demultiply_truncating_in_place(&mut actual[..n]);
      assert_eq!(actual[n / 4 * 4..], bytes[n / 4 * 4..]);
    }
  }

  #[test]
  fn opacity_checks_every_alpha_and_ignores_partial_pixels() {
    let mut bytes = [[0, 1, 2, 255]; 82];

    for i in 0..81 {
      for alpha in 0..=255 {
        bytes[i][3] = alpha;
        assert_eq!(
          has_opaque_alpha(&bytes.as_flattened()[..81 * 4 + 3]),
          alpha == 255
        );
      }
    }
  }
}
