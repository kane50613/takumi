//! Premultiplied 8-bit source-over and coverage scaling: the per-pixel and row forms of
//! [`composite_premultiplied_over_row`], each checked against a per-pixel reference in the tests.

use crate::canvas::MASK_RUN;

/// The channels of `pixel`, an RGBA pixel as a little-endian word, times `factor` over 255, each
/// rounded as `mul_div_255` rounds it. Two channels share a multiplication, so a loop over pixels
/// vectorizes without widening or shuffling them.
#[inline(always)]
fn scale_word(pixel: u32, factor: u32) -> u32 {
  const CHANNELS: u32 = 0x00FF_00FF;

  let scale = |channels: u32| {
    let biased = channels * factor + 0x0080_0080;

    biased + ((biased >> 8) & CHANNELS)
  };

  ((scale(pixel & CHANNELS) >> 8) & CHANNELS) | (scale((pixel >> 8) & CHANNELS) & !CHANNELS)
}

/// `pixel` scaled by `alpha`, without a branch so a loop over pixels vectorizes.
#[inline(always)]
pub(crate) fn scale_premultiplied_pixel(pixel: [u8; 4], alpha: u8) -> [u8; 4] {
  scale_word(u32::from_le_bytes(pixel), u32::from(alpha)).to_le_bytes()
}

/// Premultiplied source-over of each pixel of `src` onto a `dst` as long, which keeps `dst` under a
/// clear source and takes `src` over a clear destination.
#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(crate) fn composite_premultiplied_over_row(dst: &mut [[u8; 4]], src: &[[u8; 4]]) {
  let (dst, src) = composite_over_runs::<16>(dst, src);
  let (dst, src) = composite_over_runs::<4>(dst, src);

  composite_over_runs::<1>(dst, src);
}

/// [`composite_premultiplied_over_row`] of one pixel.
#[inline(always)]
pub(crate) fn composite_premultiplied_over(dst: &mut [u8; 4], src: [u8; 4]) {
  let mut run = [*dst];

  composite_over_run(&mut run, &[src]);
  [*dst] = run;
}

/// Composites whole runs of `N` pixels, whose fixed length vectorizes, and returns the rest.
#[inline(always)]
fn composite_over_runs<'a, 'b, const N: usize>(
  dst: &'a mut [[u8; 4]],
  src: &'b [[u8; 4]],
) -> (&'a mut [[u8; 4]], &'b [[u8; 4]]) {
  let (dst, dst_tail) = dst.as_chunks_mut::<N>();
  let (src, src_tail) = src.as_chunks::<N>();

  for (dst, src) in dst.iter_mut().zip(src) {
    composite_over_run(dst, src);
  }
  (dst_tail, src_tail)
}

/// [`composite_premultiplied_over_row`] of `src` with each pixel scaled by its alpha in `mask`.
#[inline(always)]
pub(crate) fn composite_masked_over_run(
  dst: &mut [[u8; 4]; MASK_RUN],
  src: &[[u8; 4]; MASK_RUN],
  mask: &[u8; MASK_RUN],
) {
  let mut scaled = [[0; 4]; MASK_RUN];

  // Widened first, so the loop after it works on words alone.
  for ((scaled, src), alpha) in scaled.iter_mut().zip(src).zip(mask.map(u32::from)) {
    *scaled = scale_word(u32::from_le_bytes(*src), alpha).to_le_bytes();
  }
  composite_over_run(dst, &scaled);
}

/// Each step is a loop of its own over lanes of one width, which is how each one vectorizes.
#[inline(always)]
fn composite_over_run<const N: usize>(dst: &mut [[u8; 4]; N], src: &[[u8; 4]; N]) {
  let mut kept = [[0; 4]; N];
  let mut over = [[0; 4]; N];

  for ((kept, dst), src) in kept.iter_mut().zip(&*dst).zip(src) {
    let [destination, source] = [*dst, *src].map(u32::from_le_bytes);

    *kept = scale_word(destination, 255 - (source >> 24)).to_le_bytes();
  }
  for ((over, src), kept) in over
    .as_flattened_mut()
    .iter_mut()
    .zip(src.as_flattened())
    .zip(kept.as_flattened())
  {
    *over = src.saturating_add(*kept);
  }
  for ((dst, src), over) in dst.iter_mut().zip(src).zip(&over) {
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

#[cfg(test)]
pub(crate) mod tests {
  use std::{array, iter};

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

          composite_masked_over_run(&mut scaled, &[color; MASK_RUN], mask);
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
