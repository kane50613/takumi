use std::{
  borrow::{Borrow, Cow},
  io::Write,
  iter::once,
};

#[cfg(feature = "rayon")]
use rayon::prelude::*;
use takumi_core::resources::webp_reader::WebpReader;
use takumi_core::resources::webp_writer::{MAX_SIDE, encode_webp_lossless, encode_webp_lossy};

use crate::{
  Result,
  error::WebPError,
  webp::{
    EncodedFrame, FramePlacement, U24_MAX, aligned, pixels_visibly_equal, write_riff_container,
  },
  write::{
    AnimatedWebpOptions, AnimationFrame, Bitmap, FrameRegion, FrameRun, FrameRuns, FrameTiming,
    Quality,
  },
};

fn encode(image: &Bitmap, quality: Option<Quality>) -> Result<Vec<u8>> {
  let max = if quality.is_some() {
    MAX_SIDE - 1
  } else {
    MAX_SIDE
  };
  for (name, value) in [
    ("WebP width", image.width()),
    ("WebP height", image.height()),
  ] {
    if !(1..=max).contains(&value) {
      return Err(WebPError::InvalidDimension { name, value, max }.into());
    }
  }

  if let Some(quality) = quality {
    encode_webp_lossy(image.as_raw(), image.dimensions(), quality.get())
  } else {
    encode_webp_lossless(image.as_raw(), image.dimensions(), !image.is_opaque())
  }
  .ok_or_else(|| WebPError::EncodeFailed.into())
}

pub(crate) fn write_webp_lossy(
  image: Cow<'_, Bitmap>,
  destination: &mut impl Write,
  quality: Quality,
) -> Result<()> {
  destination.write_all(&encode(&image, Some(quality))?)?;
  Ok(())
}

pub(crate) fn write_webp_lossless(
  image: Cow<'_, Bitmap>,
  destination: &mut impl Write,
) -> Result<()> {
  destination.write_all(&encode(&image, None)?)?;
  Ok(())
}

/// Encode a sequence of RGBA frames into an animated WebP and write to `destination`.
pub fn write_animated_webp<W: Write>(
  frames: Cow<'_, [AnimationFrame]>,
  destination: &mut W,
  options: AnimatedWebpOptions,
) -> Result<()> {
  encode_frames(frames.iter().map(Ok), destination, options)
}

/// Encodes frames into an animated WebP as they arrive, holding the pending and next raw frames
/// and every encoded frame until the container is written.
pub(crate) fn encode_animated_webp<W, I>(
  frames: I,
  destination: &mut W,
  options: AnimatedWebpOptions,
) -> Result<()>
where
  W: Write,
  I: Iterator<Item = Result<AnimationFrame>>,
{
  encode_frames(frames, destination, options)
}

fn encode_frames<W: Write, F: Borrow<AnimationFrame> + Sync>(
  mut frames: impl Iterator<Item = Result<F>>,
  destination: &mut W,
  options: AnimatedWebpOptions,
) -> Result<()> {
  let Some(first) = frames.next().transpose()? else {
    return Err(WebPError::EmptyAnimation.into());
  };

  let (width, height) = first.borrow().image.dimensions();
  if !(1..=U24_MAX + 1).contains(&width) || !(1..=U24_MAX + 1).contains(&height) {
    return Err(
      WebPError::InvalidFrameDimensions {
        width,
        height,
        max: U24_MAX + 1,
      }
      .into(),
    );
  }

  let mut batch = Vec::new();
  let mut output = Vec::new();
  let mut previous = None;
  let mut replay = Replay::default();
  let quality = (!options.lossless).then(|| Quality::new(options.quality));
  let capacity = frames_per_chunk(width, height);
  for run in FrameRuns::new(
    once(Ok(first)).chain(frames),
    FrameTiming::Webp {
      lossless: options.lossless,
    },
  ) {
    batch.push(run?);
    if batch.len() >= capacity {
      replay.flush(&mut batch, &mut previous, &mut output, quality, &options)?;
    }
  }
  if !batch.is_empty() {
    replay.flush(&mut batch, &mut previous, &mut output, quality, &options)?;
  }
  write_riff_container(&output, width, height, destination, &options)
}

/// Frames per parallel encode pass, near a fixed pixel budget.
fn frames_per_chunk(width: u32, height: u32) -> usize {
  const CHUNK_MEMORY_BUDGET: usize = 64 * 1024 * 1024;
  let frame_bytes = (width as usize)
    .saturating_mul(height as usize)
    .saturating_mul(4)
    .max(1);
  (CHUNK_MEMORY_BUDGET / frame_bytes).max(1)
}

// A repeated vertical difference is one VP8L run, including ramps clipped at white.
fn vertical_ramp(image: &Bitmap) -> bool {
  let width = image.width() as usize;
  let pixels = image.pixels();
  let mut changes = false;
  for (above, row) in pixels
    .chunks_exact(width)
    .zip(pixels[width..].chunks_exact(width))
  {
    let mut steps = [None; 4];
    for (a, b) in above.iter().zip(row) {
      for i in 0..4 {
        if a[i] == 255 || b[i] == 255 {
          continue;
        }
        let delta = b[i].wrapping_sub(a[i]);
        if *steps[i].get_or_insert(delta) != delta {
          return false;
        }
        changes |= delta != 0;
      }
    }
  }
  changes
}

#[derive(Default)]
struct Replay {
  canvas: Vec<[u8; 4]>,
  drawn: usize,
}

impl Replay {
  fn flush<F: Borrow<AnimationFrame> + Sync>(
    &mut self,
    batch: &mut Vec<FrameRun<F>>,
    previous: &mut Option<F>,
    output: &mut Vec<EncodedFrame<Vec<u8>>>,
    quality: Option<Quality>,
    options: &AnimatedWebpOptions,
  ) -> Result<()> {
    #[cfg(feature = "rayon")]
    let frames = batch.par_iter();
    #[cfg(not(feature = "rayon"))]
    let frames = batch.iter();
    let encoded = frames
      .enumerate()
      .map(|(index, frame)| {
        let before = if index == 0 {
          previous.as_ref().map(|f| &f.borrow().image)
        } else {
          Some(&batch[index - 1].frame.borrow().image)
        };
        let image = &frame.frame.borrow().image;
        let full = before.is_none() || options.dispose;
        let mut placement = FramePlacement {
          region: if full {
            FrameRegion::full(image.width(), image.height())
          } else {
            aligned(frame.region)
          },
          blend: full && options.blend,
        };
        let region = placement.region;
        let mut source = if region.covers(image) {
          Cow::Borrowed(image)
        } else {
          Cow::Owned(region.crop(image))
        };
        let ramp = quality.is_some() && vertical_ramp(&source);
        let mut restore = Vec::new();
        if quality.is_some()
          && !options.dispose
          && let Some(before) = before
        {
          placement.preserve_unchanged(before, &mut source);
          if !placement.blend && !source.is_opaque() {
            let stride = before.width() as usize;
            restore = source
              .pixels()
              .iter()
              .enumerate()
              .filter_map(|(i, pixel)| {
                let at = placement.offset(i, stride);
                pixels_visibly_equal(&before.pixels()[at], pixel).then_some(i)
              })
              .collect();
          }
        }
        let data = if restore.is_empty() {
          encode(&source, quality.filter(|_| !ramp))?
        } else {
          source.into_owned().into_raw()
        };
        Ok((data, placement, restore))
      })
      .collect::<Result<Vec<_>>>()?;
    let stride = batch[0].frame.borrow().image.width() as usize;
    for ((mut data, placement, restore), frame) in encoded.into_iter().zip(batch.iter()) {
      if !restore.is_empty() {
        self.draw(output, stride)?;
        for index in restore {
          data.as_chunks_mut::<4>().0[index] = self.canvas[placement.offset(index, stride)];
        }
        let region = placement.region;
        let image = Bitmap::from_raw(region.width, region.height, data)
          .ok_or(WebPError::InvalidEncodedData)?;
        data = encode(&image, None)?;
      }
      output.push(
        EncodedFrame::new(data, placement, frame.delay).ok_or(WebPError::InvalidEncodedData)?,
      );
    }
    *previous = batch.pop().map(|frame| frame.frame);
    batch.clear();
    Ok(())
  }

  // Only a replacement containing both translucent changes and unchanged pixels needs the
  // previously decoded colors. Blended updates have only opaque changes and transparent holes.
  fn draw(&mut self, output: &[EncodedFrame<Vec<u8>>], stride: usize) -> Result<()> {
    for frame in &output[self.drawn..] {
      let pixels = WebpReader::new(&frame.encoded)
        .and_then(WebpReader::read_rgba)
        .map_err(|_| WebPError::InvalidEncodedData)?;
      if self.canvas.is_empty() {
        self.canvas.extend_from_slice(pixels.as_chunks::<4>().0);
      } else {
        for (i, &pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
          if !frame.placement.blend || pixel[3] != 0 {
            self.canvas[frame.placement.offset(i, stride)] = pixel;
          }
        }
      }
    }
    self.drawn = output.len();
    Ok(())
  }
}

impl FramePlacement {
  fn offset(self, index: usize, stride: usize) -> usize {
    let width = self.region.width as usize;
    (self.region.y as usize + index / width) * stride + self.region.x as usize + index % width
  }
}
#[cfg(test)]
mod tests {

  use super::*;
  use crate::write::Bitmap;

  #[test]
  fn write_animated_webp_respects_blend_dispose_and_loop_count() {
    let frame_a = AnimationFrame::new(
      Bitmap::from_fn(2, 2, |x, y| {
        if x == 0 && y == 0 {
          [255, 0, 0, 255]
        } else {
          [0, 0, 0, 0]
        }
      }),
      120,
    );
    let frame_b = AnimationFrame::new(
      Bitmap::from_fn(2, 2, |x, y| {
        if x == 1 && y == 1 {
          [0, 255, 0, 255]
        } else {
          [0, 0, 0, 0]
        }
      }),
      240,
    );

    let mut bytes = Vec::new();
    let encode_result = write_animated_webp(
      Cow::Owned(vec![frame_a, frame_b]),
      &mut bytes,
      AnimatedWebpOptions {
        blend: true,
        dispose: true,
        loop_count: Some(7),
        lossless: true,
        quality: 75,
        speed: None,
      },
    );
    assert!(encode_result.is_ok(), "failed to encode animated webp");

    assert_eq!(u16::from_le_bytes(bytes[42..44].try_into().unwrap()), 7);
    assert_eq!(anmf_headers(&bytes)[0][15], 1);
  }

  #[test]
  fn write_animated_webp_lossy_produces_valid_animation() {
    let frame = AnimationFrame::new(Bitmap::from_fn(2, 2, |_, _| [20, 80, 220, 255]), 100);

    let mut bytes = Vec::new();
    let encode_result = write_animated_webp(
      Cow::Owned(vec![frame]),
      &mut bytes,
      AnimatedWebpOptions {
        lossless: false,
        quality: 70,
        ..Default::default()
      },
    );
    assert!(
      encode_result.is_ok(),
      "failed to encode lossy animated webp"
    );

    assert!(
      bytes
        .windows(4)
        .any(|chunk| chunk == b"VP8 " || chunk == b"VP8L"),
      "animation should contain a VP8 or VP8L bitstream chunk"
    );

    assert_eq!(decode_animation(&bytes).len(), 1);
  }

  #[test]
  fn write_animated_webp_merges_consecutive_identical_frames() {
    let image_a = Bitmap::from_fn(2, 2, |_, _| [120, 30, 10, 255]);
    let image_b = Bitmap::from_fn(2, 2, |_, _| [5, 200, 20, 255]);
    let frame_a = AnimationFrame::new(image_a.clone(), 50);
    let frame_b = AnimationFrame::new(image_a, 70);
    let frame_c = AnimationFrame::new(image_b, 30);

    let mut bytes = Vec::new();
    let encode_result = write_animated_webp(
      Cow::Owned(vec![frame_a, frame_b, frame_c]),
      &mut bytes,
      AnimatedWebpOptions::default(),
    );
    assert!(
      encode_result.is_ok(),
      "failed to encode animated webp with repeated frames"
    );

    assert_eq!(anmf_durations(&bytes), [120, 30]);
  }

  #[test]
  fn write_animated_webp_rejects_zero_sized_frames() {
    let invalid = AnimationFrame::new(Bitmap::new(0, 1), 10);

    let mut bytes = Vec::new();
    let result = write_animated_webp(
      Cow::Owned(vec![invalid]),
      &mut bytes,
      AnimatedWebpOptions::default(),
    );
    let err = result.err();
    assert!(err.is_some(), "zero-sized frame should be rejected");
    let Some(err) = err else {
      return;
    };
    assert!(
      err
        .to_string()
        .contains("WebP animation frame dimensions must be in 1..=16777216"),
      "unexpected error message: {err}"
    );
  }

  #[test]
  fn write_animated_webp_preserves_parallel_frame_order() {
    let frames = vec![
      AnimationFrame::new(Bitmap::from_pixel(2, 2, [255, 0, 0, 255]), 10),
      AnimationFrame::new(Bitmap::from_pixel(2, 2, [0, 255, 0, 255]), 20),
      AnimationFrame::new(Bitmap::from_pixel(2, 2, [0, 0, 255, 255]), 30),
      AnimationFrame::new(Bitmap::from_pixel(2, 2, [255, 255, 0, 255]), 40),
    ];

    let mut bytes = Vec::new();
    let encode_result = write_animated_webp(
      Cow::Borrowed(&frames),
      &mut bytes,
      AnimatedWebpOptions::default(),
    );
    assert!(
      encode_result.is_ok(),
      "failed to encode animated webp in parallel"
    );

    assert_eq!(anmf_durations(&bytes), [10, 20, 30, 40]);
    assert_eq!(
      decoded_pixels(&bytes),
      frames
        .iter()
        .map(|frame| frame.image.as_raw())
        .collect::<Vec<_>>()
    );
  }

  fn decode_rgba(encoded: &[u8]) -> Bitmap {
    let reader = WebpReader::new(encoded).unwrap();
    let (w, h) = reader.size();
    Bitmap::from_raw(w, h, reader.read_rgba().unwrap()).unwrap()
  }

  /// YUV420 subsampling destroys saturated chroma edges.
  fn chroma_edges() -> Bitmap {
    Bitmap::from_fn(64, 64, |x, y| match (x / 3 + y / 5) % 4 {
      0 => [255, 0, 0, 255],
      1 => [0, 0, 255, 255],
      2 => [0, 255, 0, 255],
      _ => [255, 0, 255, 255],
    })
  }

  #[test]
  fn lossless_round_trip_is_bit_exact() {
    let image = chroma_edges();
    let mut encoded = Vec::new();
    write_webp_lossless(Cow::Borrowed(&image), &mut encoded).unwrap();

    let decoded = decode_rgba(&encoded);
    let differing = decoded
      .pixels()
      .iter()
      .zip(image.pixels())
      .filter(|(decoded, source)| decoded != source)
      .count();

    assert_eq!(differing, 0, "lossless encode altered {differing} pixels");
  }

  #[test]
  fn translucent_ramp_with_two_changed_corners() {
    let first = Bitmap::from_fn(192, 64, |x, y| [(x * 5 / 4) as u8, (y * 3) as u8, 75, 128]);
    let mut second = first.clone();
    second.put_pixel(0, 0, [0, 200, 150, 64]);
    second.put_pixel(191, 63, [255, 120, 130, 32]);
    let frames = [
      AnimationFrame::new(first, 500),
      AnimationFrame::new(second, 500),
    ];
    let mut bytes = Vec::new();
    write_animated_webp(
      Cow::Borrowed(&frames),
      &mut bytes,
      AnimatedWebpOptions::builder().lossless(false).build(),
    )
    .unwrap();
    assert_eq!(bytes, include_bytes!("../../tests/fixtures/webp-ramp.webp"));
    for (decoded, frame) in decode_animation(&bytes).iter().zip(frames) {
      assert_eq!(decoded.as_raw(), frame.image.as_raw());
    }
  }

  #[test]
  fn clipped_vertical_ramps_stay_exact_in_lossy_animations() {
    let image = Bitmap::from_fn(32, 16, |x, y| {
      [(x * 7) as u8, (x * 6 + y * 12).min(255) as u8, y as u8, 128]
    });
    let mut bytes = Vec::new();
    write_animated_webp(
      Cow::Owned(vec![AnimationFrame::new(image.clone(), 50)]),
      &mut bytes,
      AnimatedWebpOptions::builder().lossless(false).build(),
    )
    .unwrap();
    assert_eq!(decode_rgba(&bytes).as_raw(), image.as_raw());
  }

  #[test]
  fn translucent_replacements_keep_the_displayed_colors() {
    let first = Bitmap::from_fn(32, 16, |x, y| {
      [(x * 7) as u8, (y * 11) as u8, (x * y) as u8, 128]
    });
    let mut second = first.clone();
    second.put_pixel(0, 0, [0, 200, 150, 64]);
    second.put_pixel(31, 15, [255, 120, 130, 32]);
    let mut bytes = Vec::new();
    write_animated_webp(
      Cow::Owned(vec![
        AnimationFrame::new(first, 50),
        AnimationFrame::new(second, 50),
      ]),
      &mut bytes,
      AnimatedWebpOptions::builder().lossless(false).build(),
    )
    .unwrap();
    assert!(bytes.windows(4).any(|chunk| chunk == b"VP8 "));
    let frames = decode_animation(&bytes);
    assert_eq!(&frames[0].pixels()[1..511], &frames[1].pixels()[1..511]);
    assert_eq!(frames[1].pixels()[0][3], 64);
    assert_eq!(frames[1].pixels()[511][3], 32);
  }

  #[test]
  fn lossy_still_encodes() {
    let image = chroma_edges();
    let mut encoded = Vec::new();
    write_webp_lossy(Cow::Borrowed(&image), &mut encoded, Quality::default()).unwrap();

    let decoded = decode_rgba(&encoded);
    assert_eq!(decoded.dimensions(), image.dimensions());
  }

  fn decoded_pixels(encoded: &[u8]) -> Vec<Vec<u8>> {
    decode_animation(encoded)
      .iter()
      .map(|frame| frame.as_raw().to_vec())
      .collect()
  }

  fn decode_animation(encoded: &[u8]) -> Vec<Bitmap> {
    let mut reader = WebpReader::new(encoded).unwrap();
    let (w, h) = reader.size();
    let mut frames = Vec::new();
    while let Some(frame) = reader.next_frame() {
      frames.push(Bitmap::from_raw(w, h, frame.unwrap().to_vec()).unwrap());
    }
    frames
  }

  fn read_le24(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], 0])
  }

  fn anmf_headers(encoded: &[u8]) -> Vec<&[u8]> {
    let mut headers = Vec::new();
    let mut offset = 12;

    while offset + 8 <= encoded.len() {
      let tag = &encoded[offset..offset + 4];
      let len = u32::from_le_bytes(encoded[offset + 4..offset + 8].try_into().unwrap()) as usize;

      if tag == b"ANMF" {
        headers.push(&encoded[offset + 8..offset + 24]);
      }

      offset += 8 + len + (len & 1);
    }

    headers
  }

  /// (x, y, width, height, flags) of every ANMF chunk in the container.
  fn anmf_rects(encoded: &[u8]) -> Vec<(u32, u32, u32, u32, u8)> {
    anmf_headers(encoded)
      .into_iter()
      .map(|header| {
        (
          read_le24(&header[0..3]) * 2,
          read_le24(&header[3..6]) * 2,
          read_le24(&header[6..9]) + 1,
          read_le24(&header[9..12]) + 1,
          header[15],
        )
      })
      .collect()
  }

  fn anmf_durations(encoded: &[u8]) -> Vec<u32> {
    anmf_headers(encoded)
      .into_iter()
      .map(|header| read_le24(&header[12..15]))
      .collect()
  }

  /// A moving 30x20 box over a static gradient, with a transparent border.
  fn moving_box_frames() -> Vec<AnimationFrame> {
    (0..6)
      .map(|frame_index| {
        let box_x = 11 + frame_index * 13;
        let image = Bitmap::from_fn(120, 80, |x, y| {
          if x < 4 || y < 4 || x >= 116 || y >= 76 {
            return [0, 0, 0, 0];
          }
          if x >= box_x && x < box_x + 30 && (25..45).contains(&y) {
            return [255, 40, 40, 200];
          }
          [(x * 2) as u8, (y * 3) as u8, 90, 255]
        });

        AnimationFrame::new(image, 40)
      })
      .collect()
  }

  fn frames_visibly_equal(a: &Bitmap, b: &Bitmap) -> bool {
    a.dimensions() == b.dimensions()
      && a
        .pixels()
        .iter()
        .zip(b.pixels())
        .all(|(a, b)| a == b || (a[3] == 0 && b[3] == 0))
  }

  #[test]
  fn cropped_animation_composites_to_source_frames() {
    let frames = moving_box_frames();
    let mut encoded = Vec::new();
    write_animated_webp(
      Cow::Borrowed(&frames),
      &mut encoded,
      AnimatedWebpOptions::default(),
    )
    .unwrap();

    let composited = decode_animation(&encoded);
    assert_eq!(composited.len(), frames.len());

    for (index, (decoded, source)) in composited.iter().zip(&frames).enumerate() {
      assert!(
        frames_visibly_equal(decoded, &source.image),
        "composited frame {index} deviates from the source frame"
      );
    }
  }

  #[test]
  fn frames_after_the_first_are_cropped_and_do_not_blend() {
    let frames = moving_box_frames();
    let mut encoded = Vec::new();
    write_animated_webp(
      Cow::Borrowed(&frames),
      &mut encoded,
      AnimatedWebpOptions::default(),
    )
    .unwrap();

    let rects = anmf_rects(&encoded);
    assert_eq!(rects.len(), frames.len());
    assert_eq!(rects[0], (0, 0, 120, 80, 0));

    for &(x, y, width, height, flags) in &rects[1..] {
      assert_eq!(x % 2, 0);
      assert_eq!(y % 2, 0);
      assert!(
        width < 120 && height < 80,
        "expected a cropped frame, got {width}x{height}"
      );
      assert_eq!(flags, 0b10, "cropped frames must carry the no-blend flag");
    }
  }

  /// A full-canvas diff region must still replace rather than honour
  /// `blend: true`: blending composes the two alphas, the canvas stops matching
  /// the frame, and every later diff under-covers the real difference.
  #[test]
  fn full_canvas_partial_alpha_frames_replace_under_blend() {
    let frames: Vec<AnimationFrame> = (0..4)
      .map(|frame_index| {
        let image = Bitmap::from_fn(64, 48, |x, y| {
          [(x * 3 + frame_index * 40) as u8, (y * 5) as u8, 120, 128]
        });

        AnimationFrame::new(image, 40)
      })
      .collect();

    let mut encoded = Vec::new();
    write_animated_webp(
      Cow::Borrowed(&frames),
      &mut encoded,
      AnimatedWebpOptions::default(),
    )
    .unwrap();

    let composited = decode_animation(&encoded);
    assert_eq!(composited.len(), frames.len());

    for (index, (decoded, source)) in composited.iter().zip(&frames).enumerate() {
      let mismatch = decoded
        .enumerate_pixels()
        .zip(source.image.enumerate_pixels())
        .find(|((_, _, a), (_, _, b))| a != b && !(a[3] == 0 && b[3] == 0));

      assert!(
        mismatch.is_none(),
        "composited frame {index} deviates from the source frame: {mismatch:?}"
      );
    }
  }

  #[test]
  fn dispose_keeps_full_canvas_frames() {
    let frames = moving_box_frames();
    let mut encoded = Vec::new();
    write_animated_webp(
      Cow::Borrowed(&frames),
      &mut encoded,
      AnimatedWebpOptions::builder().dispose(true).build(),
    )
    .unwrap();

    for &(x, y, width, height, flags) in &anmf_rects(&encoded) {
      assert_eq!((x, y, width, height), (0, 0, 120, 80));
      assert_eq!(flags, 0b01);
    }
  }

  #[test]
  fn lossless_keeps_rgb_changes_under_alpha_zero() {
    let visible = Bitmap::from_pixel(16, 16, [10, 20, 30, 255]);
    let mut transparent_a = visible.clone();
    let mut transparent_b = visible.clone();
    transparent_a.put_pixel(3, 3, [1, 2, 3, 0]);
    transparent_b.put_pixel(3, 3, [9, 9, 9, 0]);

    let frames = vec![
      AnimationFrame::new(transparent_a, 40),
      AnimationFrame::new(transparent_b, 40),
    ];
    let mut encoded = Vec::new();
    write_animated_webp(
      Cow::Borrowed(&frames),
      &mut encoded,
      AnimatedWebpOptions::default(),
    )
    .unwrap();

    assert_eq!(
      encoded.as_slice(),
      include_bytes!("../../tests/fixtures/hidden.webp")
    );
    let rects = anmf_rects(&encoded);
    assert_eq!(rects.len(), 2);
    assert_eq!(anmf_durations(&encoded), [40, 40]);
    for (decoded, frame) in decode_animation(&encoded).iter().zip(frames) {
      assert_eq!(decoded.as_raw(), frame.image.as_raw());
    }
  }

  #[test]
  fn long_hold_preserves_a_translucent_canvas() {
    let image = Bitmap::from_pixel(2, 2, [18, 122, 190, 140]);
    let mut encoded = Vec::new();

    write_animated_webp(
      Cow::Owned(vec![AnimationFrame::new(image.clone(), U24_MAX + 1)]),
      &mut encoded,
      AnimatedWebpOptions::default(),
    )
    .unwrap();

    assert_eq!(
      encoded,
      include_bytes!("../../tests/fixtures/webp-long-hold.webp").as_slice()
    );
    assert_eq!(anmf_durations(&encoded), [1 << 23, 1 << 23]);
    assert_eq!(anmf_rects(&encoded), [(0, 0, 2, 2, 0), (0, 0, 1, 1, 0)]);
    assert_eq!(decoded_pixels(&encoded), [image.as_raw(), image.as_raw()]);
  }

  #[test]
  fn long_hold_keeps_the_lossy_pixels_without_encoding_them_again() {
    let image = Bitmap::from_pixel(1, 1, [143, 182, 16, 255]);
    let mut encoded = Vec::new();

    write_animated_webp(
      Cow::Owned(vec![AnimationFrame::new(image, 2 * U24_MAX + 1)]),
      &mut encoded,
      AnimatedWebpOptions::builder().lossless(false).build(),
    )
    .unwrap();

    let frames = decode_animation(&encoded);

    assert_eq!(frames.len(), 3);
    assert_eq!(frames[0].get_pixel(0, 0)[3], 255);
    assert_eq!(frames[0].as_raw(), frames[1].as_raw());
    assert_eq!(frames[0].as_raw(), frames[2].as_raw());
    assert_eq!(
      anmf_durations(&encoded).iter().sum::<u32>(),
      2 * U24_MAX + 1
    );
  }

  #[test]
  fn long_hold_preserves_merged_delays_and_the_next_frame() {
    let image = Bitmap::from_pixel(4, 4, [21, 64, 148, 112]);
    let mut changed = image.clone();
    changed.put_pixel(3, 3, [55, 80, 113, 220]);

    for dispose in [false, true] {
      for blend in [false, true] {
        let frames = vec![
          AnimationFrame::new(image.clone(), 40),
          AnimationFrame::new(changed.clone(), U24_MAX),
          AnimationFrame::new(changed.clone(), 80),
          AnimationFrame::new(image.clone(), 30),
        ];
        let mut encoded = Vec::new();
        let options = AnimatedWebpOptions::builder()
          .lossless(true)
          .dispose(dispose)
          .blend(blend)
          .build();

        write_animated_webp(Cow::Owned(frames), &mut encoded, options).unwrap();

        let durations = anmf_durations(&encoded);

        assert_eq!(durations.len(), 4);
        assert_eq!(
          [durations[0], durations[1] + durations[2], durations[3]],
          [40, U24_MAX + 80, 30]
        );
        assert_eq!(
          decoded_pixels(&encoded),
          [&image, &changed, &changed, &image].map(Bitmap::as_raw)
        );
      }
    }
  }

  #[test]
  fn long_hold_sums_delays_past_u32() {
    for duration in [0, U24_MAX, u32::MAX] {
      let frame = AnimationFrame::new(Bitmap::from_pixel(1, 1, [1, 2, 3, 255]), duration);
      let mut encoded = Vec::new();
      let repeats = if duration == u32::MAX { 2 } else { 1 };
      let expected = u64::from(duration) * repeats as u64;

      write_animated_webp(
        Cow::Owned(vec![frame; repeats]),
        &mut encoded,
        AnimatedWebpOptions::default(),
      )
      .unwrap();

      let durations = anmf_durations(&encoded);

      assert_eq!(
        durations.iter().copied().map(u64::from).sum::<u64>(),
        expected
      );
      assert_eq!(
        durations.len() as u64,
        expected.div_ceil(u64::from(U24_MAX)).max(1)
      );
      assert_eq!(
        u32::from_le_bytes(encoded[4..8].try_into().unwrap()) as usize,
        encoded.len() - 8
      );
    }
  }

  fn opaque_box_frames() -> Vec<AnimationFrame> {
    (0..6)
      .map(|frame_index| {
        let box_x = 11 + frame_index * 13;
        let image = Bitmap::from_fn(120, 80, |x, y| {
          if x >= box_x && x < box_x + 30 && (25..45).contains(&y) {
            return [255, 40, 40, 255];
          }
          [(x * 2) as u8, (y * 3) as u8, 90, 255]
        });

        AnimationFrame::new(image, 40)
      })
      .collect()
  }

  fn worst_channel_error(composited: &[Bitmap], frames: &[AnimationFrame]) -> u8 {
    let mut worst = 0u8;

    for (decoded, source) in composited.iter().zip(frames) {
      for (decoded_pixel, source_pixel) in decoded.pixels().iter().zip(source.image.pixels()) {
        for channel in 0..3 {
          worst = worst.max(decoded_pixel[channel].abs_diff(source_pixel[channel]));
        }
      }
    }

    worst
  }

  /// Cropped lossy frames lack the neighbouring pixels a full-canvas encode
  /// would predict from, so pixels inside the rectangle's edge may deviate from
  /// the canvas outside it. Bound that deviation against full-frame encoding.
  #[test]
  fn lossy_cropped_animation_stays_close_to_full_frame_encoding() {
    let frames = opaque_box_frames();
    let lossy = AnimatedWebpOptions::builder().lossless(false).build();

    let mut cropped = Vec::new();
    write_animated_webp(Cow::Borrowed(&frames), &mut cropped, lossy).unwrap();

    // dispose forces full-canvas frames, reproducing the pre-crop behaviour.
    let full_frame = AnimatedWebpOptions::builder()
      .lossless(false)
      .dispose(true)
      .build();
    let mut full = Vec::new();
    write_animated_webp(Cow::Borrowed(&frames), &mut full, full_frame).unwrap();

    let cropped_worst = worst_channel_error(&decode_animation(&cropped), &frames);
    let full_worst = worst_channel_error(&decode_animation(&full), &frames);
    println!("lossy worst channel error: cropped={cropped_worst} full={full_worst}");

    assert!(
      cropped_worst <= full_worst.saturating_add(24),
      "lossy crop deviates by {cropped_worst}, full-frame by {full_worst}"
    );
  }
}

#[cfg(test)]
mod bench {
  use std::time::{Duration, Instant};

  use super::*;
  use crate::write::Bitmap;

  const WIDTH: u32 = 544;
  const HEIGHT: u32 = 216;
  const FRAMES: usize = 42;

  fn background(x: u32, y: u32) -> [u8; 4] {
    [
      ((x * 255) / WIDTH) as u8,
      ((y * 255) / HEIGHT) as u8,
      ((x + y) % 256) as u8,
      255,
    ]
  }

  fn sweep_frames() -> Vec<AnimationFrame> {
    (0..FRAMES)
      .map(|frame_index| {
        let band_start = (frame_index as u32) * 12;
        let image = Bitmap::from_fn(WIDTH, HEIGHT, |x, y| {
          let mut pixel = background(x, y);

          if x >= band_start && x < band_start + 60 {
            pixel[0] = pixel[0].saturating_add(80);
            pixel[1] = pixel[1].saturating_add(80);
            pixel[2] = pixel[2].saturating_add(80);
          }

          pixel
        });

        AnimationFrame::new(image, 33)
      })
      .collect()
  }

  fn full_change_frames() -> Vec<AnimationFrame> {
    (0..FRAMES)
      .map(|frame_index| {
        let phase = frame_index as u32 * 7;
        let image = Bitmap::from_fn(WIDTH, HEIGHT, |x, y| {
          [
            (((x + phase) * 255) / WIDTH) as u8,
            (((y + phase) * 255) / HEIGHT) as u8,
            ((x + y + phase) % 256) as u8,
            255,
          ]
        });

        AnimationFrame::new(image, 33)
      })
      .collect()
  }

  fn run(name: &str, frames: &[AnimationFrame], speed: u8, full_frames: bool) {
    let options = AnimatedWebpOptions::builder()
      .lossless(true)
      .speed(Some(speed))
      .dispose(full_frames)
      .build();

    let mut out = Vec::new();
    let mut best = Duration::MAX;

    for _ in 0..3 {
      out.clear();
      let start = Instant::now();
      write_animated_webp(Cow::Borrowed(frames), &mut out, options).unwrap();
      best = best.min(start.elapsed());
    }

    let mode = if full_frames { "full" } else { "cropped" };
    println!("{name} speed={speed} {mode}: {} bytes, {best:?}", out.len());
  }

  #[test]
  #[ignore]
  fn bench_shapes() {
    let sweep = sweep_frames();
    let full = full_change_frames();

    for full_frames in [true, false] {
      run("sweep", &sweep, 1, full_frames);
      run("full-change", &full, 1, full_frames);
    }
  }
}
