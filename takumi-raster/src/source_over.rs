//! Premultiplied 8-bit source-over and coverage scaling: one formula, the per-pixel and row forms
//! of [`composite_premultiplied_over_row`], and the vectorized runs the canvas blits, each checked
//! against a per-pixel reference in the tests. [`composite_scaled_color_over_run`] restates the
//! formula for a single color, so those tests are what keep it equal to the row form.

use std::array;

use crate::{
  canvas::MASK_RUN, mul_div_255, resources::image_buffer::composite_premultiplied_over_row,
};

/// `pixel` scaled by `alpha`, without a branch so a loop over pixels vectorizes.
#[inline(always)]
pub(crate) fn scale_premultiplied_pixel(pixel: [u8; 4], alpha: u8) -> [u8; 4] {
  pixel.map(|channel| mul_div_255(channel, alpha))
}

/// `src` over `dst`, skipping a transparent `src`.
#[inline(always)]
pub(crate) fn composite_premultiplied_over(dst: &mut [u8; 4], src: [u8; 4]) {
  if src[3] != 0 {
    *dst = if dst[3] == 0 || src[3] == 255 {
      src
    } else {
      array::from_fn(|i| src[i].saturating_add(mul_div_255(dst[i], 255 - src[3])))
    };
  }
}

/// `color` over every pixel of `dst`, a fill when it is opaque.
#[optimize(speed)]
pub(crate) fn composite_premultiplied_over_color(dst: &mut [[u8; 4]], color: [u8; 4]) {
  match color[3] {
    0 => {}
    u8::MAX => dst.fill(color),
    _ => {
      for pixel in dst {
        composite_premultiplied_over(pixel, color);
      }
    }
  }
}

/// `sources` over `dst`, gathered a [`MASK_RUN`] at a time so the compositing vectorizes.
#[inline(always)]
pub(crate) fn composite_premultiplied_over_run(
  dst: &mut [[u8; 4]],
  mut sources: impl Iterator<Item = [u8; 4]>,
) {
  let mut run = [[0; 4]; MASK_RUN];

  for chunk in dst.chunks_mut(MASK_RUN) {
    for (slot, source) in run.iter_mut().zip(sources.by_ref().take(chunk.len())) {
      *slot = source;
    }
    composite_premultiplied_over_row(chunk, &run[..chunk.len()]);
  }
}

/// `byte` in every channel of a pixel, by shifts since SSE2 has no 32-bit multiplication.
#[inline(always)]
fn splat(byte: u8) -> [u8; 4] {
  let word = u32::from(byte);

  (word | word << 8 | word << 16 | word << 24).to_le_bytes()
}

/// `color` scaled by `mask` over a whole run, [`scale_premultiplied_pixel`] then
/// [`composite_premultiplied_over_row`]. `color` is premultiplied, so a clear source adds nothing.
#[inline(always)]
pub(crate) fn composite_scaled_color_over_run(
  dst: &mut [[u8; 4]; MASK_RUN],
  mask: &[u8; MASK_RUN],
  color: [u8; 4],
) {
  let mut source = [color; MASK_RUN];

  for (channel, &alpha) in source
    .as_flattened_mut()
    .iter_mut()
    .zip(mask.map(splat).as_flattened())
  {
    *channel = mul_div_255(*channel, alpha);
  }

  let inverse = source.map(|[.., alpha]| splat(u8::MAX - alpha));

  let mut below = *dst;

  // A clear pixel can still hold color, which any source but a clear one replaces. Writing this to
  // `dst` would stall the reads below on it.
  for (below, &source) in below.iter_mut().zip(&source) {
    let [word, source] = [*below, source].map(u32::from_le_bytes);
    let replaced = word >> 24 == 0 && source >> 24 != 0;

    *below = if replaced { 0 } else { word }.to_le_bytes();
  }

  for (((dst, &below), &source), &inverse) in dst
    .as_flattened_mut()
    .iter_mut()
    .zip(below.as_flattened())
    .zip(source.as_flattened())
    .zip(inverse.as_flattened())
  {
    *dst = source.saturating_add(mul_div_255(below, inverse));
  }
}

#[cfg(test)]
pub(crate) mod tests {
  use std::iter;

  use super::*;

  /// Premultiplied pixels with alpha, red, and green from `levels`, and blue at half the alpha.
  pub(crate) fn premultiplied_samples(levels: &[u8]) -> Vec<[u8; 4]> {
    let mut samples = Vec::new();

    for &alpha in levels {
      for &red in levels.iter().filter(|&&red| red <= alpha) {
        for &green in levels.iter().filter(|&&green| green <= alpha) {
          samples.push([red, green, alpha / 2, alpha]);
        }
      }
    }

    samples
  }

  /// `value` divided by 255 in doubles, rounded to the nearest byte.
  fn reference_div_255(value: u32) -> u8 {
    (f64::from(value) / 255.0).round() as u8
  }

  fn reference_scale(pixel: [u8; 4], alpha: u8) -> [u8; 4] {
    pixel.map(|channel| reference_div_255(u32::from(channel) * u32::from(alpha)))
  }

  /// Porter-Duff source-over on premultiplied bytes, `src + dst * (1 - src_alpha)`.
  fn reference_over(dst: [u8; 4], src: [u8; 4]) -> [u8; 4] {
    array::from_fn(|channel| {
      let below = reference_div_255(u32::from(dst[channel]) * u32::from(u8::MAX - src[3]));

      src[channel].saturating_add(below)
    })
  }

  const LEVELS: [u8; 10] = [0, 1, 2, 77, 127, 128, 200, 253, 254, 255];

  #[test]
  fn scaling_matches_the_reference_for_every_alpha() {
    for pixel in premultiplied_samples(&LEVELS) {
      for alpha in 0..=u8::MAX {
        assert_eq!(
          scale_premultiplied_pixel(pixel, alpha),
          reference_scale(pixel, alpha),
          "{pixel:?} scaled by {alpha}"
        );
      }
    }
  }

  #[test]
  fn every_source_over_form_matches_the_reference() {
    let samples = premultiplied_samples(&LEVELS);

    for &src in &samples {
      let row: Vec<[u8; 4]> = samples.clone();
      let expected: Vec<[u8; 4]> = row.iter().map(|&dst| reference_over(dst, src)).collect();
      let mut pixels = row.clone();
      let mut colored = row.clone();
      let mut rows = row.clone();

      for pixel in &mut pixels {
        composite_premultiplied_over(pixel, src);
      }
      composite_premultiplied_over_color(&mut colored, src);
      composite_premultiplied_over_row(&mut rows, &vec![src; row.len()]);

      assert_eq!(pixels, expected, "{src:?} over each pixel");
      assert_eq!(colored, expected, "{src:?} over the row as a color");
      assert_eq!(rows, expected, "{src:?} over the row");
    }
  }

  #[test]
  fn the_runs_match_the_reference() {
    let samples = premultiplied_samples(&LEVELS);
    let masks: Vec<[u8; MASK_RUN]> = LEVELS
      .windows(MASK_RUN)
      .map(|window| array::from_fn(|index| window[index]))
      .chain([[0; MASK_RUN], [u8::MAX; MASK_RUN]])
      .collect();

    for &color in &samples {
      for mask in &masks {
        for &below in samples.as_chunks::<MASK_RUN>().0 {
          let expected: [[u8; 4]; MASK_RUN] = array::from_fn(|index| {
            reference_over(below[index], reference_scale(color, mask[index]))
          });
          let mut scaled = below;
          let mut gathered = below;

          composite_scaled_color_over_run(&mut scaled, mask, color);
          composite_premultiplied_over_run(
            &mut gathered,
            mask
              .iter()
              .map(|&alpha| scale_premultiplied_pixel(color, alpha)),
          );

          assert_eq!(scaled, expected, "{color:?} scaled by {mask:?}");
          assert_eq!(gathered, expected, "{color:?} gathered under {mask:?}");
        }
      }
    }
  }

  #[test]
  fn a_run_longer_than_a_mask_run_composites_every_pixel() {
    let color = [10, 20, 30, 40];
    let mut dst = vec![[0; 4]; MASK_RUN * 2 + 3];

    composite_premultiplied_over_run(&mut dst, iter::repeat(color));

    assert!(dst.iter().all(|&pixel| pixel == color));
  }
}
