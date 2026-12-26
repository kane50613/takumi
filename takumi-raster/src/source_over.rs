//! Premultiplied 8-bit source-over and coverage scaling: one formula, the per-pixel and row forms
//! of [`composite_premultiplied_over_row`], and the vectorized runs the canvas blits, each checked
//! against a per-pixel reference in the tests. [`composite_scaled_color_over_run`] restates the
//! formula in 16-bit lanes, so those tests are what keep it equal to the row form.

use std::{array, slice};

use crate::{
  canvas::MASK_RUN,
  mul_div_255,
  resources::image_buffer::{PixelWord, composite_premultiplied_over_row},
  style::math::div_255,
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
    composite_premultiplied_over_row(slice::from_mut(dst), &[src]);
  }
}

/// `color` over every pixel of `dst`, a fill when it is opaque.
pub(crate) fn composite_premultiplied_over_color(dst: &mut [[u8; 4]], color: [u8; 4]) {
  match color[3] {
    0 => {}
    u8::MAX => dst.fill(color),
    _ => {
      let run = [color; MASK_RUN];

      for chunk in dst.chunks_mut(MASK_RUN) {
        composite_premultiplied_over_row(chunk, &run[..chunk.len()]);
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

/// `color` scaled by `mask` over a whole run, [`scale_premultiplied_pixel`] then
/// [`composite_premultiplied_over_row`] one channel plane at a time in 16-bit lanes, which
/// vectorizes.
#[inline(always)]
pub(crate) fn composite_scaled_color_over_run(
  dst: &mut [[u8; 4]; MASK_RUN],
  mask: &[u8; MASK_RUN],
  color: [u8; 4],
) {
  if cfg!(target_arch = "wasm32") {
    let color = PixelWord::new(color);

    for (dst, &alpha) in dst.iter_mut().zip(mask) {
      if alpha != 0 {
        *dst = color.scaled(alpha).over(*dst);
      }
    }
    return;
  }

  let div = |v: u16| u16::from(div_255(v));
  let below: [[u16; MASK_RUN]; 4] =
    array::from_fn(|channel| array::from_fn(|pixel| u16::from(dst[pixel][channel])));
  let source: [[u16; MASK_RUN]; 4] = array::from_fn(|channel| {
    array::from_fn(|pixel| div(u16::from(color[channel]) * u16::from(mask[pixel])))
  });
  let out: [[u16; MASK_RUN]; 4] = array::from_fn(|channel| {
    array::from_fn(|pixel| {
      let alpha = source[3][pixel];
      let below_alpha = below[3][pixel];
      let over = (source[channel][pixel] + div(below[channel][pixel] * (255 - alpha))).min(255);
      let keep = u16::from(alpha == 0).wrapping_neg();
      let replace = u16::from(alpha != 0 && below_alpha == 0).wrapping_neg();

      (below[channel][pixel] & keep)
        | (source[channel][pixel] & replace)
        | (over & !(keep | replace))
    })
  });

  for (pixel, slot) in dst.iter_mut().enumerate() {
    *slot = array::from_fn(|channel| out[channel][pixel] as u8);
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
