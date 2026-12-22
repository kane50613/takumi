//! PNG stills, streamed downscaling, and APNG timelines.

use std::{ops::Range, sync::Arc};

use super::{
  DecodeError, DecodeFailure, DecodeResult, DecodeTarget, DetectedImageFormat, Dispose, FrameInfo,
  MAX_ANIMATION_FRAMES, MAX_ANIMATION_TOTAL_PIXELS, MAX_IMAGE_DIMENSION, check_dimensions,
  covers_canvas, fit_to_target, rgba_buffer,
};
use crate::resources::{
  alpha::premultiply_rgba_in_place,
  image_buffer::ImageBuffer,
  image_resampler::StreamResampler,
  png_reader::{Chunks, FrameControl, Header, PngReader},
};

/// Decodes a PNG still as 8-bit RGBA, whatever its color type and depth.
pub(crate) fn decode_png(bytes: &[u8]) -> DecodeResult<ImageBuffer> {
  let mut reader = open(bytes)?;

  rgba_buffer(reader.read_rgba().map_err(png_decode_error)?, reader.size())
}

pub(super) fn png_dimensions(bytes: &[u8]) -> DecodeResult<(u32, u32)> {
  let (header, _) = Header::read(bytes).map_err(png_decode_error)?;

  Ok((header.width, header.height))
}

fn png_decode_error(cause: DecodeFailure) -> DecodeError {
  DecodeError::format(DetectedImageFormat::Png, cause)
}

/// A reader at the first image of a PNG whose canvas fits the decode budget.
fn open(bytes: &[u8]) -> DecodeResult<PngReader<'_>> {
  let reader = PngReader::new(bytes).map_err(png_decode_error)?;

  check_dimensions(reader.header.width, reader.header.height)?;
  Ok(reader)
}

/// Streams an eligible non-interlaced PNG through [`StreamResampler`].
pub(super) fn decode_png_scaled(
  bytes: &[u8],
  target: DecodeTarget,
) -> Option<DecodeResult<ImageBuffer>> {
  let mut reader = PngReader::new(bytes).ok()?;
  let header = reader.header;

  if header.interlaced
    || header.width > MAX_IMAGE_DIMENSION
    || header.height > MAX_IMAGE_DIMENSION
    || !target.shrinks(header.width, header.height)
  {
    return None;
  }

  let colors = reader.colors();
  let mut resampler = StreamResampler::new(
    (header.width, header.height),
    (target.width, target.height),
    target.algorithm,
  );
  let mut rgba = vec![0_u8; header.width as usize * 4];
  let read = reader.read_rows(&mut |row| {
    colors.write_rgba(&header, row.samples, &mut rgba);
    premultiply_rgba_in_place(&mut rgba);
    resampler.push_row(&rgba);
  });

  if let Err(error) = read {
    return Some(Err(png_decode_error(error)));
  }

  Some(resampler.finish().ok_or(DecodeError::InvalidBuffer))
}

/// Whether the PNG carries an `acTL` animation control chunk.
pub(crate) fn is_apng(bytes: &[u8]) -> bool {
  Chunks::new(bytes).is_some_and(|mut chunks| chunks.any(|chunk| chunk.id == *b"acTL"))
}

pub(crate) fn apng_dimensions(bytes: &[u8]) -> DecodeResult<(u32, u32)> {
  let header = open(bytes)?.header;

  Ok((header.width, header.height))
}

/// Per-frame delays in milliseconds, in stream order, read from the `fcTL` chunks without decoding
/// any pixels.
pub(crate) fn apng_frame_infos(bytes: &[u8]) -> DecodeResult<Box<[FrameInfo]>> {
  let (width, height) = apng_dimensions(bytes)?;
  let frame_pixels = width as u64 * height as u64;
  let mut total_pixels = 0_u64;
  let mut frames = Vec::new();

  let mut declared_frames = usize::MAX;

  for chunk in Chunks::new(bytes).into_iter().flatten() {
    if chunk.id == *b"acTL" {
      // `PngReader` stops after the frames `acTL` declares.
      declared_frames = chunk.data.get(..4).map_or(0, |count| {
        u32::from_be_bytes([count[0], count[1], count[2], count[3]]) as usize
      });
      continue;
    }
    if chunk.id != *b"fcTL" {
      continue;
    }
    if frames.len() >= MAX_ANIMATION_FRAMES.min(declared_frames) {
      break;
    }

    total_pixels += frame_pixels;
    if total_pixels > MAX_ANIMATION_TOTAL_PIXELS {
      break;
    }

    let Some(control) = FrameControl::parse(chunk.data) else {
      break;
    };

    frames.push(FrameInfo {
      rect: (
        control.x_offset,
        control.y_offset,
        control.width,
        control.height,
      ),
      duration_ms: apng_delay_ms(control.delay_num, control.delay_den),
      blends: control.blends,
      dispose: control.dispose,
    });
  }

  Ok(frames.into())
}

/// An `fcTL` delay fraction in milliseconds.
fn apng_delay_ms(numerator: u16, denominator: u16) -> u32 {
  let denominator = if denominator == 0 { 100 } else { denominator };
  ((numerator as u64 * 1000) / denominator as u64).max(1) as u32
}

/// Frame `index` of an APNG and its pixels, inflating no other frame.
fn apng_subframe(bytes: &[u8], index: usize) -> Option<(FrameControl, Vec<u8>)> {
  let mut reader = PngReader::new(bytes).ok()?;
  let mut left = index;

  // A default image without a control is no frame.
  while reader.frame.is_none() || left > 0 {
    left -= usize::from(reader.frame.is_some());
    reader.next_frame().ok()?;
  }

  Some((reader.frame?, reader.read_rgba().ok()?))
}

/// Decodes frame `index` alone, on a cleared canvas.
pub(crate) fn decode_apng_frame_alone(
  bytes: &[u8],
  index: usize,
  target: Option<DecodeTarget>,
) -> Option<ImageBuffer> {
  let (canvas_width, canvas_height) = apng_dimensions(bytes).ok()?;
  let (frame, mut subframe) = apng_subframe(bytes, index)?;

  // A full-canvas replacing frame already is the canvas; anything else lands on
  // a cleared one, which is what its predecessors would have left behind.
  let buffer = if !frame.blends
    && covers_canvas(
      (frame.x_offset, frame.y_offset, frame.width, frame.height),
      (canvas_width, canvas_height),
    ) {
    premultiply_rgba_in_place(&mut subframe);
    ImageBuffer::from_premultiplied_rgba(subframe, canvas_width, canvas_height)?
  } else {
    let mut canvas = ApngCanvas::new(canvas_width, canvas_height);
    canvas.composite(frame, &subframe);
    canvas.to_buffer(None).ok()?
  };

  fit_to_target(buffer, target).ok()
}

/// Decodes APNG frames in stream order, passing each frame past the first `skip` to `push`, up to
/// `limit` pushed frames.
pub(crate) fn decode_apng_frames(
  bytes: &[u8],
  skip: usize,
  limit: Option<usize>,
  target: Option<DecodeTarget>,
  push: &mut dyn FnMut(Arc<ImageBuffer>),
) -> DecodeResult<bool> {
  let mut reader = open(bytes)?;
  let (width, height) = (reader.header.width, reader.header.height);
  let target = target.filter(|target| target.shrinks(width, height));

  let mut canvas = ApngCanvas::new(width, height);
  let mut total_pixels = 0_u64;
  let mut pushed = 0_usize;
  let mut index = 0_usize;

  // One read past the cap: an unclaimed default image costs a read without
  // taking a slot on the timeline.
  for read in 0..=MAX_ANIMATION_FRAMES {
    if index >= MAX_ANIMATION_FRAMES {
      return Ok(false);
    }
    if limit.is_some_and(|limit| pushed >= limit) {
      return Ok(false);
    }

    if read > 0 && reader.next_frame().is_err() {
      break;
    }

    let subframe = match reader.read_rgba() {
      Ok(subframe) => subframe,
      Err(error) if read == 0 => return Err(png_decode_error(error)),
      Err(_) => return Ok(true),
    };

    // The default image sits outside the animation unless an `fcTL` claims it.
    let Some(frame) = reader.frame else {
      continue;
    };

    total_pixels += width as u64 * height as u64;
    if total_pixels > MAX_ANIMATION_TOTAL_PIXELS {
      return Ok(true);
    }

    canvas.composite(frame, &subframe);

    let current = index;
    index += 1;
    if current >= skip {
      push(Arc::new(canvas.to_buffer(target)?));
      pushed += 1;
    }

    canvas.dispose(frame);
  }

  Ok(true)
}

/// The straight-alpha RGBA canvas an APNG's frames composite onto, plus the copy
/// [`Dispose::Previous`] restores.
struct ApngCanvas {
  pixels: Vec<u8>,
  restore: Vec<u8>,
  width: u32,
  height: u32,
}

impl ApngCanvas {
  fn new(width: u32, height: u32) -> Self {
    Self {
      pixels: vec![0; width as usize * height as usize * 4],
      restore: Vec::new(),
      width,
      height,
    }
  }

  /// The bytes of `pixels` that each row of `frame` covers.
  fn rows(&self, frame: FrameControl) -> impl Iterator<Item = Range<usize>> + use<> {
    let stride = self.width as usize * 4;
    let start = frame.y_offset as usize * stride + frame.x_offset as usize * 4;

    (0..frame.height as usize)
      .map(move |row| start + row * stride)
      .map(move |start| start..start + frame.width as usize * 4)
  }

  /// Draws one subframe at its `fcTL` offset.
  fn composite(&mut self, frame: FrameControl, subframe: &[u8]) {
    if frame.dispose == Dispose::Previous {
      self.restore.clear();
      self.restore.extend_from_slice(&self.pixels);
    }

    for (row, source) in self
      .rows(frame)
      .zip(subframe.chunks_exact(frame.width as usize * 4))
    {
      let target = &mut self.pixels[row];

      if frame.blends {
        for (target, source) in target
          .as_chunks_mut::<4>()
          .0
          .iter_mut()
          .zip(source.as_chunks::<4>().0)
        {
          blend_over(target, *source);
        }
      } else {
        target.copy_from_slice(source);
      }
    }
  }

  /// Applies the frame's disposal, readying the canvas for the one after it.
  fn dispose(&mut self, frame: FrameControl) {
    match frame.dispose {
      Dispose::Keep => {}
      Dispose::Background => {
        for row in self.rows(frame) {
          self.pixels[row].fill(0);
        }
      }
      Dispose::Previous => self.pixels.copy_from_slice(&self.restore),
    }
  }

  fn to_buffer(&self, target: Option<DecodeTarget>) -> DecodeResult<ImageBuffer> {
    let mut premultiplied = self.pixels.clone();
    premultiply_rgba_in_place(&mut premultiplied);

    match target {
      Some(target) => target.resample(&premultiplied, (self.width, self.height)),
      None => ImageBuffer::from_premultiplied_rgba(premultiplied, self.width, self.height),
    }
    .ok_or(DecodeError::InvalidBuffer)
  }
}

/// Straight-alpha source-over, as the APNG spec defines `APNG_BLEND_OP_OVER`.
fn blend_over(target: &mut [u8; 4], source: [u8; 4]) {
  if source[3] == u8::MAX {
    *target = source;
    return;
  }
  if source[3] == 0 {
    return;
  }

  let source_alpha = source[3] as u32;
  let target_alpha = target[3] as u32;
  let out_alpha = source_alpha + target_alpha * (255 - source_alpha) / 255;
  for channel in 0..3 {
    let source_part = source[channel] as u32 * source_alpha;
    let target_part = target[channel] as u32 * target_alpha * (255 - source_alpha) / 255;
    target[channel] = ((source_part + target_part) / out_alpha) as u8;
  }
  target[3] = out_alpha as u8;
}

#[cfg(test)]
mod tests {
  use png::{BitDepth, ColorType};

  use super::*;
  use crate::{
    resources::{
      image_decoder::{PNG_SIGNATURE, decode_bitmap_scaled, decode_image},
      image_resampler::resample_premultiplied,
      png_encoder::chunk_crc,
    },
    style::ImageScalingAlgorithm,
  };

  #[test]
  fn a_frame_control_with_an_undefined_op_is_malformed() {
    let control = |dispose: u8, blend: u8| {
      let mut data = [0; 26];

      data[24] = dispose;
      data[25] = blend;
      FrameControl::parse(&data)
    };

    assert!(control(2, 1).is_some());
    assert!(control(3, 0).is_none());
    assert!(control(0, 2).is_none());
    assert!(FrameControl::parse(&[0; 25]).is_none());
    assert!(FrameControl::parse(&[0; 27]).is_none());
  }

  /// A `width` by `height` PNG of `color` whose samples are `sample(x, y)`.
  fn encode(
    (width, height): (u32, u32),
    color: ColorType,
    sample: impl Fn(u32, u32) -> Vec<u8>,
  ) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, width, height);

    encoder.set_color(color);
    encoder.set_depth(BitDepth::Eight);

    let sample = &sample;
    let data: Vec<u8> = (0..height)
      .flat_map(|y| (0..width).flat_map(move |x| sample(x, y)))
      .collect();
    let mut writer = encoder.write_header().unwrap();

    writer.write_image_data(&data).unwrap();
    drop(writer);
    bytes
  }

  fn assert_streamed_matches_full(bytes: &[u8], width: u32, height: u32) {
    for algorithm in [
      ImageScalingAlgorithm::Auto,
      ImageScalingAlgorithm::Smooth,
      ImageScalingAlgorithm::Pixelated,
    ] {
      let target = DecodeTarget {
        width,
        height,
        algorithm,
      };
      let streamed = decode_bitmap_scaled(bytes, target).unwrap();
      let full = decode_image(bytes).unwrap();
      let resized = resample_premultiplied(
        full.data(),
        (full.width(), full.height()),
        (width, height),
        algorithm,
      )
      .unwrap();
      assert_eq!(streamed.data(), resized.data(), "{algorithm:?}");
    }
  }

  #[test]
  fn png_streaming_matches_full_decode_for_rgba() {
    let bytes = encode((40, 30), ColorType::Rgba, |x, y| {
      vec![(x * 6) as u8, (y * 8) as u8, ((x + y) * 3) as u8, 200]
    });

    assert_streamed_matches_full(&bytes, 13, 9);
  }

  #[test]
  fn png_streaming_matches_full_decode_for_grayscale_alpha() {
    let bytes = encode((32, 24), ColorType::GrayscaleAlpha, |x, y| {
      vec![(x * 8) as u8, (255 - y * 4) as u8]
    });

    assert_streamed_matches_full(&bytes, 11, 7);
  }

  #[test]
  fn real_png_streaming_matches_full_decode() {
    let bytes = include_bytes!("../../../../assets/images/yeecord.png");
    let full = decode_image(bytes).unwrap();
    assert_streamed_matches_full(bytes, full.width() / 3, full.height() / 3);
  }

  /// A 4×4 paletted APNG with a separate default image and three frames.
  fn paletted_apng() -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, 4, 4);

    encoder.set_color(ColorType::Indexed);
    encoder.set_depth(BitDepth::Eight);
    encoder.set_palette(vec![255, 0, 0, 0, 255, 0, 0, 0, 255]);
    encoder.set_trns(vec![255, 128, 0]);
    encoder.set_animated(3, 0).unwrap();
    encoder.set_sep_def_img(true).unwrap();

    let mut writer = encoder.write_header().unwrap();

    writer.write_image_data(&[0; 16]).unwrap();
    for index in 0..3_u8 {
      writer
        .write_image_data(&(0..16).map(|pixel| (pixel + index) % 3).collect::<Vec<_>>())
        .unwrap();
    }
    writer.finish().unwrap();
    bytes
  }

  /// `bytes` with the `nth` chunk of type `id` changed by `edit` and its CRC recomputed.
  fn edit_chunk(
    mut bytes: Vec<u8>,
    id: &[u8; 4],
    nth: usize,
    edit: impl FnOnce(&mut [u8]),
  ) -> Vec<u8> {
    let mut offset = PNG_SIGNATURE.len();
    let mut seen = 0;

    loop {
      let length = u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap()) as usize;
      let (start, end) = (offset + 8, offset + 8 + length);

      if &bytes[offset + 4..start] == id {
        if seen == nth {
          edit(&mut bytes[start..end]);

          let crc = chunk_crc(id, &bytes[start..end]);

          bytes[end..end + 4].copy_from_slice(&crc.to_be_bytes());
          return bytes;
        }
        seen += 1;
      }
      offset = end + 4;
    }
  }

  #[test]
  fn a_paletted_frame_decodes_alone_as_replay_draws_it() {
    let bytes = paletted_apng();

    for index in 0..3 {
      let alone = decode_apng_frame_alone(&bytes, index, None).expect("frame decodes alone");
      let mut replayed = None;

      decode_apng_frames(&bytes, index, Some(1), None, &mut |frame| {
        replayed = Some(frame);
      })
      .unwrap();
      assert_eq!(alone.data(), replayed.expect("replayed frame").data());
    }
  }

  #[test]
  fn a_frame_out_of_sequence_does_not_decode_alone() {
    let bytes = edit_chunk(paletted_apng(), b"fdAT", 1, |data| data[3] += 1);

    assert!(decode_apng_frame_alone(&bytes, 2, None).is_none());
  }

  #[test]
  fn a_damaged_chunk_does_not_decode_alone() {
    let mut bytes = paletted_apng();
    let last_crc = bytes.len() - 13;

    bytes[last_crc] ^= 1;
    assert!(decode_apng_frame_alone(&bytes, 2, None).is_none());
  }

  #[test]
  fn the_timeline_stops_at_the_frames_actl_declares() {
    let bytes = edit_chunk(paletted_apng(), b"acTL", 0, |data| data[3] = 2);

    assert_eq!(apng_frame_infos(&bytes).unwrap().len(), 2);
  }
}
