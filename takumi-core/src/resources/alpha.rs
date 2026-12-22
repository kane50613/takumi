//! Straight and premultiplied RGBA pixels.

use crate::style::math::scale_channels;

const ALPHA_MASK_U128: u128 =
  u128::from_ne_bytes([0, 0, 0, 0xFF, 0, 0, 0, 0xFF, 0, 0, 0, 0xFF, 0, 0, 0, 0xFF]);

/// Whether every complete RGBA pixel has alpha 255.
pub(super) fn has_opaque_alpha(raw: &[u8]) -> bool {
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
pub fn premultiply_pixel(pixel: [u8; 4]) -> [u8; 4] {
  let pixel = u32::from_le_bytes(pixel);

  // An opaque alpha channel scales to the pixel's own alpha.
  scale_channels(pixel | 0xFF00_0000, pixel >> 24).to_le_bytes()
}

/// Premultiplies complete RGBA pixels, leaving any trailing bytes alone.
#[cfg_attr(takumi_wasm_release, optimize(speed), inline(never))]
pub(super) fn premultiply_rgba_in_place(raw: &mut [u8]) {
  let (runs, tail) = raw.as_chunks_mut::<4>().0.as_chunks_mut::<16>();

  for run in runs {
    let alphas = run.iter().fold(u32::MAX, |alphas, pixel| {
      alphas & u32::from_le_bytes(*pixel)
    });

    if alphas >> 24 == 0xFF {
      continue;
    }
    for pixel in run {
      *pixel = premultiply_pixel(*pixel);
    }
  }
  for pixel in tail {
    *pixel = premultiply_pixel(*pixel);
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

    *pixel = straight_pixel(*pixel, bias, |value| value as u8);
  }
}

/// Converts RGBA pixels to straight alpha for PNG, truncating and saturating each channel.
#[cfg(any(feature = "png", test))]
pub(super) fn demultiply_truncating_in_place(raw: &mut [u8]) {
  for pixel in raw.as_chunks_mut::<4>().0 {
    let alpha = pixel[3];

    if alpha != 0 && alpha != 255 {
      *pixel = straight_pixel(*pixel, 0, |value| value.min(255) as u8);
    }
  }
}

#[inline]
fn straight_pixel([r, g, b, alpha]: [u8; 4], bias: u32, pack: impl Fn(u32) -> u8) -> [u8; 4] {
  // Rounding the scale up adds less than 255/65536, below the smallest nonzero step (1/255).
  let scale = 1 + ((255_u32 << 16) - 1) / u32::from(alpha);
  let channel = |value| pack((u32::from(value) * scale + bias) >> 16);

  [channel(r), channel(g), channel(b), alpha]
}

#[cfg(test)]
mod tests {
  use std::array;

  use crate::style::math::mul_div_255;

  use super::{
    demultiply_pixel, demultiply_truncating_in_place, has_opaque_alpha, premultiply_rgba_in_place,
  };

  fn premultiply_by_channel(raw: &mut [u8]) {
    for [r, g, b, a] in raw.as_chunks_mut::<4>().0 {
      [*r, *g, *b] = [*r, *g, *b].map(|channel| mul_div_255(channel, *a));
    }
  }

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

      premultiply_by_channel(reference.as_flattened_mut());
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

      premultiply_by_channel(&mut expected[..n]);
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
