//! PNG stills, streamed downscaling, and APNG timelines.

#![cfg_attr(not(test), deny(clippy::indexing_slicing, clippy::string_slice))]
use std::mem::replace;

use super::{
  Canvas, DecodeError, DecodeFailure, DecodeResult, DecodeTarget, DetectedImageFormat, FrameInfo,
  FrameStream, ImageLimits, check_dimensions, covers_canvas, fit_to_target, rgba_buffer,
};
use crate::bytes::Bytes;
use crate::geometry::Size;
use crate::resources::{
  image_buffer::{ImageBuffer, premultiply_rgba_in_place},
  image_resampler::StreamResampler,
  mip_level::MipLevel,
  png_reader::{Chunks, Header, PngReader, frame_control},
};

/// Stream shrinking rows when possible. Interlaced rows require a full canvas.
pub(crate) fn decode_png(bytes: &[u8], target: Option<DecodeTarget>) -> DecodeResult<ImageBuffer> {
  let mut reader = open(bytes)?;
  let header = reader.header;
  let size = (header.width, header.height);

  if let Some(target) = target.filter(|t| !header.interlaced && t.shrinks(size.0, size.1)) {
    let mut resampler = StreamResampler::new(size, (target.width, target.height), target.algorithm)
      .ok_or(DecodeError::OverBudget(size.0, size.1))?;

    read_premultiplied_rows(&mut reader, &mut |row| resampler.push_row(row))?;
    return resampler.finish().ok_or(DecodeError::InvalidBuffer);
  }

  let pixels = reader.read_rgba().map_err(png_decode_error)?;
  let buffer = if reader.has_alpha() {
    rgba_buffer(pixels, size)?
  } else {
    ImageBuffer::from_premultiplied_rgba(pixels, size.0, size.1)
      .ok_or(DecodeError::InvalidBuffer)?
  };

  fit_to_target(buffer, target)
}

/// Level `level` of the PNG's mipmap, built from its rows where they come in order.
pub(crate) fn decode_png_level(bytes: &[u8], level: u32) -> DecodeResult<ImageBuffer> {
  let mut reader = open(bytes)?;

  if level == 0 || reader.header.interlaced {
    return decode_png(bytes, None)?
      .into_mip_level(level)
      .ok_or(DecodeError::InvalidBuffer);
  }

  let mut mip = MipLevel::new(Size::new(reader.header.width, reader.header.height), level);

  read_premultiplied_rows(&mut reader, &mut |row| mip.push_row(row.as_chunks().0))?;
  mip.finish().ok_or(DecodeError::InvalidBuffer)
}

/// Passes each row of a PNG without interlacing to `push` as premultiplied RGBA.
fn read_premultiplied_rows(
  reader: &mut PngReader<'_>,
  push: &mut dyn FnMut(&[u8]),
) -> DecodeResult<()> {
  let header = reader.header;
  let has_alpha = reader.has_alpha();
  let colors = reader.colors();
  let mut rgba = vec![0; header.width as usize * 4];

  reader
    .read_rows(&mut |row| {
      colors.write_rgba(&header, row.samples, &mut rgba);
      if has_alpha {
        premultiply_rgba_in_place(&mut rgba);
      }
      push(&rgba);
    })
    .map_err(png_decode_error)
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

/// Whether the PNG carries an `acTL` animation control chunk.
pub(crate) fn is_apng(bytes: &[u8]) -> bool {
  Chunks::new(bytes).is_some_and(|mut chunks| chunks.any(|chunk| chunk.id == *b"acTL"))
}

/// Per-frame delays in milliseconds, in stream order, read from the `fcTL` chunks without decoding
/// any pixels.
pub(crate) fn apng_frame_infos(
  bytes: &[u8],
  limits: ImageLimits,
) -> DecodeResult<Box<[FrameInfo]>> {
  let header = open(bytes)?.header;
  let mut limit = limits.frame_count(header.width, header.height)?;
  let mut frames = Vec::new();

  for chunk in Chunks::new(bytes).into_iter().flatten() {
    match &chunk.id {
      // `PngReader` stops after the frames `acTL` declares.
      b"acTL" => {
        let declared = Bytes::new(chunk.data).u32_be().unwrap_or_default();

        limit = limit.min(declared as usize);
      }
      b"fcTL" if frames.len() < limit => match frame_control(chunk.data) {
        Some(frame) => frames.push(frame),
        None => break,
      },
      b"fcTL" => break,
      _ => {}
    }
  }

  Ok(frames.into())
}

/// Whether frame `index` and every chunk before it, up to the next `fcTL`, are undamaged and in
/// sequence, and each `fcTL` on the way has image data of its own.
fn is_sound_up_to(bytes: &[u8], index: usize) -> bool {
  let mut controls = 0_usize;
  let mut awaits_data = false;
  let mut sequence = 0_u32;

  for chunk in Chunks::new(bytes).into_iter().flatten() {
    let control = chunk.id == *b"fcTL";

    if !chunk.is_intact() || (control && awaits_data) {
      return false;
    }
    if control || chunk.id == *b"fdAT" {
      if !chunk.data.starts_with(&sequence.to_be_bytes()) {
        return false;
      }
      sequence += 1;
    }
    controls += usize::from(control);
    if controls > index + 1 || chunk.id == *b"IEND" {
      break;
    }
    awaits_data = control || (awaits_data && !matches!(&chunk.id, b"IDAT" | b"fdAT"));
  }
  true
}

/// Decodes frame `index` alone, on a cleared canvas, inflating no other frame.
pub(crate) fn decode_apng_frame_alone(
  bytes: &[u8],
  index: usize,
  target: Option<DecodeTarget>,
) -> Option<ImageBuffer> {
  // A replay may stop at a damaged chunk, so a frame behind one is not decoded alone.
  if !is_sound_up_to(bytes, index) {
    return None;
  }

  let mut reader = open(bytes).ok()?;
  let size = (reader.header.width, reader.header.height);
  let mut left = index;

  // A default image without a control is no frame.
  while reader.frame.is_none() || left > 0 {
    left -= usize::from(reader.frame.is_some());
    reader.next_frame().ok()?;
  }

  let frame = reader.frame?;
  let pixels = reader.read_rgba().ok()?;

  if !frame.blends && covers_canvas(frame.rect, size) {
    return fit_to_target(rgba_buffer(pixels, size).ok()?, target).ok();
  }

  let mut canvas = Canvas::default();

  draw(&mut canvas, size, frame, &pixels, true);
  fit_to_target(
    rgba_buffer(canvas.pixels.into_flattened(), size).ok()?,
    target,
  )
  .ok()
}

/// The frames of an APNG. The default image may precede the first.
pub(crate) struct ApngFrames<'a> {
  reader: PngReader<'a>,
  /// Frames the limits leave to read.
  left: usize,
  /// Whether the reader is at an image not passed yet, the first of the file.
  is_first: bool,
}

impl<'a> ApngFrames<'a> {
  pub(crate) fn new(bytes: &'a [u8], limits: ImageLimits) -> DecodeResult<Self> {
    let reader = open(bytes)?;
    let left = limits.frame_count(reader.header.width, reader.header.height)?;

    Ok(Self {
      reader,
      left,
      is_first: true,
    })
  }

  /// Moves to the next image of the file, and returns whether it is the first.
  fn advance(&mut self) -> Result<bool, DecodeFailure> {
    let is_first = replace(&mut self.is_first, false);

    if !is_first {
      self.reader.next_frame()?;
    }
    Ok(is_first)
  }
}

impl FrameStream for ApngFrames<'_> {
  fn size(&self) -> (u32, u32) {
    (self.reader.header.width, self.reader.header.height)
  }

  fn skip(&mut self) {
    self.left = self.left.saturating_sub(1);
    if self.advance().is_ok() && self.reader.frame.is_none() {
      // A frame that ends the stream ends it again when it is drawn.
      let _ = self.advance();
    }
  }

  fn draw(&mut self, canvas: &mut Canvas, shown: bool) -> DecodeResult<bool> {
    let size = self.size();

    if self.left == 0 {
      return Ok(false);
    }
    self.left -= 1;
    loop {
      let Ok(is_first) = self.advance() else {
        return Ok(false);
      };
      let pixels = match self.reader.read_rgba() {
        Ok(pixels) => pixels,
        Err(error) if is_first => return Err(png_decode_error(error)),
        Err(_) => return Ok(false),
      };

      if let Some(frame) = self.reader.frame {
        draw(canvas, size, frame, &pixels, shown);
        return Ok(true);
      }
    }
  }
}

/// Draws a frame of straight-alpha `source` pixels.
#[allow(
  clippy::expect_used,
  reason = "the reader validates the rectangle before drawing"
)]
fn draw(canvas: &mut Canvas, size: (u32, u32), frame: FrameInfo, source: &[u8], shown: bool) {
  let (x, y, width, _) = frame.rect;
  let stride = size.0 as usize;
  let Some(columns) = std::num::NonZeroUsize::new(width as usize) else {
    return;
  };
  let start = y as usize * stride + x as usize;

  canvas.draw_frame(size, &frame, shown, |pixels| {
    for (row, source) in source.as_chunks().0.chunks_exact(columns.get()).enumerate() {
      let at = start + row * stride;
      let target = pixels
        .get_mut(at..at + columns.get())
        .expect("validated APNG frame fits the canvas");

      if frame.blends {
        blend_row_over(target, source);
      } else {
        target.copy_from_slice(source);
      }
    }
  });
}

/// [`blend_over`] along a row, a run at a time where the source is all opaque or all transparent.
fn blend_row_over(target: &mut [[u8; 4]], source: &[[u8; 4]]) {
  const RUN: usize = 8;

  for (target, source) in target.chunks_mut(RUN).zip(source.chunks(RUN)) {
    let all = source.iter().fold(u8::MAX, |all, pixel| all & pixel[3]);
    let any = source.iter().fold(0, |any, pixel| any | pixel[3]);

    if all == u8::MAX {
      target.copy_from_slice(source);
    } else if any != 0 {
      for (target, &source) in target.iter_mut().zip(source) {
        blend_over(target, source);
      }
    }
  }
}

/// Straight-alpha source-over, as the APNG spec defines `BlendOp::Over`.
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
  for (target, source) in target.iter_mut().zip(source).take(3) {
    let source_part = source as u32 * source_alpha;
    let target_part = *target as u32 * target_alpha * (255 - source_alpha) / 255;
    *target = ((source_part + target_part) / out_alpha) as u8;
  }
  target[3] = out_alpha as u8;
}

#[cfg(test)]
mod tests {
  use png::{BitDepth, ColorType};

  use super::*;
  use crate::{
    resources::{
      image_decoder::{PNG_SIGNATURE, Replays, decode_bitmap_scaled, decode_image},
      image_resampler::resample_premultiplied,
      png_reader::chunk_crc,
    },
    style::ImageScalingAlgorithm,
  };

  #[test]
  fn a_frame_control_with_an_undefined_op_is_malformed() {
    let control = |dispose: u8, blend: u8| {
      let mut data = [0; 26];

      data[24] = dispose;
      data[25] = blend;
      frame_control(&data)
    };

    assert!(control(2, 1).is_some());
    assert!(control(3, 0).is_none());
    assert!(control(0, 2).is_none());
    assert!(frame_control(&[0; 25]).is_none());
    assert!(frame_control(&[0; 27]).is_none());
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
  fn a_row_blends_as_its_pixels_do_one_by_one() {
    for length in 0..40 {
      for mix in 0..4 {
        let pixels = |seed: usize| -> Vec<[u8; 4]> {
          (0..length)
            .map(|index| {
              let value = (index * 37 + seed * 101) as u8;
              let alpha = match (mix, index / 9 % 3) {
                (0, _) | (1..3, 0) => u8::MAX,
                (1, _) | (2, 1) => 0,
                _ => value,
              };

              [value, value ^ 0x5A, value.wrapping_mul(3), alpha]
            })
            .collect()
        };
        let (mut row, source) = (pixels(1), pixels(2));
        let mut single = row.clone();

        blend_row_over(&mut row, &source);
        for (target, &source) in single.iter_mut().zip(&source) {
          blend_over(target, source);
        }

        assert_eq!(row, single, "{length} pixels, mix {mix}");
      }
    }
  }

  #[test]
  fn opaque_rgb_rows_end_with_a_complete_pixel() {
    for width in 1..=9 {
      let bytes = encode((width, 2), ColorType::Rgb, |x, y| {
        vec![x as u8, y as u8, 123]
      });
      let image = decode_image(&bytes).unwrap();
      let expected: Vec<u8> = (0..2)
        .flat_map(|y| (0..width).flat_map(move |x| [x as u8, y, 123, 255]))
        .collect();

      assert_eq!(image.data(), expected, "width {width}");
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
      let length = Bytes::new(&bytes[offset..]).u32_be().unwrap() as usize;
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
      let stream = ApngFrames::new(&bytes, ImageLimits::default()).unwrap();
      let replayed = Replays::default().frame(stream, index, None).unwrap();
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

    assert_eq!(
      apng_frame_infos(&bytes, ImageLimits::default())
        .unwrap()
        .len(),
      2
    );
  }
}
