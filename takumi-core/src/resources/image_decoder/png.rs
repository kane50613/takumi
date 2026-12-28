//! PNG stills, streamed downscaling, and APNG timelines.

use std::{io::Cursor, sync::Arc};

use png::{
  BitDepth, BlendOp, ColorType, Decoder as PngRowDecoder, DecodingError, DisposeOp, FrameControl,
  Reader as PngReader, Transformations,
};
use zlib_rs::crc32::crc32;

use super::{
  DecodeError, DecodeFailure, DecodeResult, DecodeTarget, DetectedImageFormat, Dispose, FrameInfo,
  MAX_ANIMATION_FRAMES, MAX_ANIMATION_TOTAL_PIXELS, MAX_IMAGE_DIMENSION, PNG_SIGNATURE,
  check_dimensions, covers_canvas, fit_to_target, png_chunks, rgba_buffer,
};
use crate::resources::{
  image_buffer::{ImageBuffer, premultiply_rgba_in_place},
  image_resampler::StreamResampler,
};

/// Decodes a PNG still as 8-bit RGBA, whatever its color type and depth.
pub(crate) fn decode_png(bytes: &[u8]) -> DecodeResult<ImageBuffer> {
  let mut reader = row_decoder(bytes).read_info().map_err(png_decode_error)?;
  let (width, height) = (reader.info().width, reader.info().height);

  check_dimensions(width, height)?;

  let channels = output_channels(&reader).ok_or(DecodeError::InvalidBuffer)?;
  let mut pixels = vec![
    0;
    reader
      .output_buffer_size()
      .ok_or(DecodeError::InvalidBuffer)?
  ];

  reader.next_frame(&mut pixels).map_err(png_decode_error)?;

  if channels == 2 {
    let mut rgba = vec![0; pixels.len() * 2];

    expand_gray_alpha(&pixels, &mut rgba);
    pixels = rgba;
  }

  rgba_buffer(pixels, (width, height))
}

pub(super) fn png_dimensions(bytes: &[u8]) -> DecodeResult<(u32, u32)> {
  let mut decoder = row_decoder(bytes);
  let info = decoder.read_header_info().map_err(png_decode_error)?;

  Ok((info.width, info.height))
}

fn png_decode_error(error: DecodingError) -> DecodeError {
  let cause = match error {
    DecodingError::IoError(_) => DecodeFailure::Truncated,
    DecodingError::LimitsExceeded => DecodeFailure::TooLarge,
    _ => DecodeFailure::Malformed,
  };

  DecodeError::format(DetectedImageFormat::Png, cause)
}

/// Writes gray-alpha pixels into `rgba` as RGBA, gray repeated in each color channel.
fn expand_gray_alpha(gray_alpha: &[u8], rgba: &mut [u8]) {
  for (rgba, &[gray, alpha]) in rgba
    .as_chunks_mut::<4>()
    .0
    .iter_mut()
    .zip(gray_alpha.as_chunks::<2>().0)
  {
    *rgba = [gray, gray, gray, alpha];
  }
}

/// Streams an eligible non-interlaced PNG through [`StreamResampler`].
pub(super) fn decode_png_scaled(
  bytes: &[u8],
  target: DecodeTarget,
) -> Option<DecodeResult<ImageBuffer>> {
  if !bytes.starts_with(&PNG_SIGNATURE) {
    return None;
  }

  let mut reader = row_decoder(bytes).read_info().ok()?;

  let info = reader.info();
  let (native_width, native_height) = (info.width, info.height);
  if info.interlaced
    || native_width == 0
    || native_height == 0
    || native_width > MAX_IMAGE_DIMENSION
    || native_height > MAX_IMAGE_DIMENSION
    || !target.shrinks(native_width, native_height)
  {
    return None;
  }

  let channels = output_channels(&reader)?;
  let mut resampler = StreamResampler::new(
    (native_width, native_height),
    (target.width, target.height),
    target.algorithm,
  );
  let mut rgba_row = vec![0_u8; native_width as usize * 4];

  loop {
    let row = match reader.next_row() {
      Ok(Some(row)) => row,
      Ok(None) => break,
      Err(error) => return Some(Err(png_decode_error(error))),
    };

    match channels {
      4 => rgba_row.copy_from_slice(row.data()),
      _ => expand_gray_alpha(row.data(), &mut rgba_row),
    }

    premultiply_rgba_in_place(&mut rgba_row);
    resampler.push_row(&rgba_row);
  }

  Some(resampler.finish().ok_or(DecodeError::InvalidBuffer))
}

/// Whether the PNG carries an `acTL` animation control chunk.
pub(crate) fn is_apng(bytes: &[u8]) -> bool {
  bytes.starts_with(&PNG_SIGNATURE) && png_chunks(bytes).any(|(id, ..)| &id == b"acTL")
}

/// The CRC a PNG chunk of type `id` holding `data` carries.
fn chunk_crc(id: &[u8; 4], data: &[u8]) -> u32 {
  crc32(crc32(0, id), data)
}

pub(crate) fn apng_dimensions(bytes: &[u8]) -> DecodeResult<(u32, u32)> {
  let reader = apng_reader(bytes)?;
  let info = reader.info();
  Ok((info.width, info.height))
}

/// Per-frame delays in milliseconds, in stream order, read from the `fcTL` chunks without decoding
/// any pixels.
pub(crate) fn apng_frame_infos(bytes: &[u8]) -> DecodeResult<Box<[FrameInfo]>> {
  let (width, height) = apng_dimensions(bytes)?;
  let frame_pixels = width as u64 * height as u64;
  let mut total_pixels = 0_u64;
  let mut frames = Vec::new();

  let mut declared_frames = usize::MAX;

  for (id, data, _) in png_chunks(bytes) {
    if &id == b"acTL" {
      // The png crate's reader stops after the frames `acTL` declares.
      declared_frames = data.get(..4).map_or(0, |count| {
        u32::from_be_bytes([count[0], count[1], count[2], count[3]]) as usize
      });
      continue;
    }
    if &id != b"fcTL" {
      continue;
    }
    if frames.len() >= MAX_ANIMATION_FRAMES.min(declared_frames) {
      break;
    }

    total_pixels += frame_pixels;
    if total_pixels > MAX_ANIMATION_TOTAL_PIXELS {
      break;
    }

    let Some(control) = frame_control(data) else {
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
      blends: control.blend_op == BlendOp::Over,
      dispose: match control.dispose_op {
        DisposeOp::None => Dispose::Keep,
        DisposeOp::Background => Dispose::Background,
        DisposeOp::Previous => Dispose::Previous,
      },
    });
  }

  Ok(frames.into())
}

/// An `fcTL` chunk: sequence, width, height, x, y, delay numerator, delay denominator, dispose op,
/// and blend op, or none when it is not exactly 26 bytes or names an op APNG does not define,
/// which the png crate's reader rejects too.
fn frame_control(data: &[u8]) -> Option<FrameControl> {
  let control: &[u8; 26] = data.try_into().ok()?;
  let read_32 = |offset: usize| {
    u32::from_be_bytes([
      control[offset],
      control[offset + 1],
      control[offset + 2],
      control[offset + 3],
    ])
  };

  Some(FrameControl {
    sequence_number: read_32(0),
    width: read_32(4),
    height: read_32(8),
    x_offset: read_32(12),
    y_offset: read_32(16),
    delay_num: u16::from_be_bytes([control[20], control[21]]),
    delay_den: u16::from_be_bytes([control[22], control[23]]),
    dispose_op: DisposeOp::from_u8(control[24])?,
    blend_op: BlendOp::from_u8(control[25])?,
  })
}

/// An `fcTL` delay fraction in milliseconds.
fn apng_delay_ms(numerator: u16, denominator: u16) -> u32 {
  let denominator = if denominator == 0 { 100 } else { denominator };
  ((numerator as u64 * 1000) / denominator as u64).max(1) as u32
}

/// A row decoder expanding every pixel format to 8-bit samples with alpha.
fn row_decoder(bytes: &[u8]) -> PngRowDecoder<Cursor<&[u8]>> {
  let mut decoder = PngRowDecoder::new(Cursor::new(bytes));

  decoder.set_transformations(
    Transformations::EXPAND | Transformations::STRIP_16 | Transformations::ALPHA,
  );
  decoder
}

/// Samples per output pixel: 4 for RGBA, 2 for gray-alpha, `None` for anything else.
fn output_channels(reader: &PngReader<Cursor<&[u8]>>) -> Option<usize> {
  match reader.output_color_type() {
    (ColorType::Rgba, BitDepth::Eight) => Some(4),
    (ColorType::GrayscaleAlpha, BitDepth::Eight) => Some(2),
    _ => None,
  }
}

fn apng_reader(bytes: &[u8]) -> DecodeResult<PngReader<Cursor<&[u8]>>> {
  let reader = row_decoder(bytes).read_info().map_err(png_decode_error)?;
  let info = reader.info();
  check_dimensions(info.width, info.height)?;

  Ok(reader)
}

/// Frame `index` of an APNG and its control, inflating no other frame: Blink's `PNGImageReader`
/// likewise feeds a fresh decoder the frame's chunks as `IDAT`, behind an `IHDR` of its size.
fn apng_subframe(
  bytes: &[u8],
  (canvas_width, canvas_height): (u32, u32),
  index: usize,
) -> Option<(FrameControl, Vec<u8>, usize)> {
  let mut header = None;
  let mut palette_chunks = Vec::new();
  let mut seen_image_data = false;
  let mut frames_seen = 0_usize;
  let mut frame = None;
  let mut image_data = Vec::new();

  let mut next_sequence = 0_u32;

  for (id, data, crc) in png_chunks(bytes) {
    // A full replay rejects a damaged chunk or an APNG chunk out of sequence, so this path must
    // too.
    if crc != chunk_crc(&id, data) {
      return None;
    }
    if matches!(&id, b"fcTL" | b"fdAT") {
      if data.get(..4)? != next_sequence.to_be_bytes() {
        return None;
      }
      next_sequence += 1;
    }

    match &id {
      b"IHDR" => header = Some(data),
      b"PLTE" | b"tRNS" if !seen_image_data => palette_chunks.push((id, data)),
      b"fcTL" if frame.is_some() => break,
      b"fcTL" => {
        if frames_seen == index {
          frame = Some(frame_control(data)?);
        }
        frames_seen += 1;
      }
      b"IDAT" => {
        seen_image_data = true;
        if frame.is_some() {
          image_data.extend_from_slice(data);
        }
      }
      b"fdAT" if frame.is_some() => image_data.extend_from_slice(data.get(4..)?),
      b"IEND" => break,
      _ => {}
    }
  }

  let frame = frame?;
  let header = header.filter(|header| header.len() == 13)?;

  if frame.width == 0
    || frame.height == 0
    || frame.x_offset.checked_add(frame.width)? > canvas_width
    || frame.y_offset.checked_add(frame.height)? > canvas_height
  {
    return None;
  }

  let mut frame_header = [0; 13];
  frame_header[..4].copy_from_slice(&frame.width.to_be_bytes());
  frame_header[4..8].copy_from_slice(&frame.height.to_be_bytes());
  frame_header[8..].copy_from_slice(&header[8..]);

  let mut stream = PNG_SIGNATURE.to_vec();
  for (id, data) in [(*b"IHDR", &frame_header[..])]
    .into_iter()
    .chain(palette_chunks)
    .chain([(*b"IDAT", &image_data[..]), (*b"IEND", &[][..])])
  {
    stream.extend_from_slice(&u32::try_from(data.len()).ok()?.to_be_bytes());
    stream.extend_from_slice(&id);
    stream.extend_from_slice(data);
    stream.extend_from_slice(&chunk_crc(&id, data).to_be_bytes());
  }

  let mut reader = row_decoder(&stream).read_info().ok()?;
  let channels = output_channels(&reader)?;
  let mut subframe = vec![0; reader.output_buffer_size()?];

  reader.next_frame(&mut subframe).ok()?;
  Some((frame, subframe, channels))
}

/// Decodes frame `index` alone, on a cleared canvas.
pub(crate) fn decode_apng_frame_alone(
  bytes: &[u8],
  index: usize,
  target: Option<DecodeTarget>,
) -> Option<ImageBuffer> {
  let (canvas_width, canvas_height) = apng_dimensions(bytes).ok()?;
  let (frame, mut subframe, channels) = apng_subframe(bytes, (canvas_width, canvas_height), index)?;

  // A full-canvas replacing frame already is the canvas; anything else lands on
  // a cleared one, which is what its predecessors would have left behind.
  let buffer = if channels == 4
    && frame.blend_op == BlendOp::Source
    && covers_canvas(
      (frame.x_offset, frame.y_offset, frame.width, frame.height),
      (canvas_width, canvas_height),
    ) {
    premultiply_rgba_in_place(&mut subframe);
    ImageBuffer::from_premultiplied_rgba(subframe, canvas_width, canvas_height)?
  } else {
    let mut canvas = ApngCanvas::new(canvas_width, canvas_height);
    canvas.composite(frame, &subframe, channels);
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
  let mut reader = apng_reader(bytes)?;
  let (width, height) = (reader.info().width, reader.info().height);
  let target = target.filter(|target| target.shrinks(width, height));
  let channels = output_channels(&reader).ok_or(DecodeError::InvalidBuffer)?;

  let mut canvas = ApngCanvas::new(width, height);
  let mut subframe = Vec::new();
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

    if read > 0 && reader.next_frame_info().is_err() {
      break;
    }

    let Some(size) = reader.output_buffer_size() else {
      return Ok(read > 0);
    };
    subframe.resize(size, 0);
    if let Err(error) = reader.next_frame(&mut subframe) {
      if read == 0 {
        return Err(png_decode_error(error));
      }
      return Ok(true);
    }

    // The default image sits outside the animation unless an `fcTL` claims it.
    let Some(frame) = reader.info().frame_control else {
      continue;
    };

    total_pixels += width as u64 * height as u64;
    if total_pixels > MAX_ANIMATION_TOTAL_PIXELS {
      return Ok(true);
    }

    canvas.composite(frame, &subframe, channels);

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
/// `DisposeOp::Previous` restores.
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

  fn clamped_span(&self, frame: FrameControl) -> (u32, u32) {
    (
      frame.height.min(self.height.saturating_sub(frame.y_offset)),
      frame.width.min(self.width.saturating_sub(frame.x_offset)),
    )
  }

  /// Draws one subframe at its `fcTL` offset.
  fn composite(&mut self, frame: FrameControl, subframe: &[u8], channels: usize) {
    if frame.dispose_op == DisposeOp::Previous {
      self.restore.clear();
      self.restore.extend_from_slice(&self.pixels);
    }

    let (rows, columns) = self.clamped_span(frame);
    let columns = columns as usize;
    for row in 0..rows {
      let source_row = row as usize * frame.width as usize * channels;
      let target_row = ((frame.y_offset + row) * self.width + frame.x_offset) as usize * 4;
      let source = &subframe[source_row..][..columns * channels];
      let target = &mut self.pixels[target_row..][..columns * 4];

      match (channels, frame.blend_op) {
        (4, BlendOp::Source) => target.copy_from_slice(source),
        (4, BlendOp::Over) => blend_row_over(target.as_chunks_mut().0, source.as_chunks().0),
        (_, BlendOp::Source) => expand_gray_alpha(source, target),
        (_, BlendOp::Over) => {
          let targets = target.as_chunks_mut().0;
          for (target, &[gray, alpha]) in targets.iter_mut().zip(source.as_chunks().0) {
            blend_over(target, [gray, gray, gray, alpha]);
          }
        }
      }
    }
  }

  /// Applies the frame's disposal, readying the canvas for the one after it.
  fn dispose(&mut self, frame: FrameControl) {
    match frame.dispose_op {
      DisposeOp::None => {}
      DisposeOp::Background => {
        let (rows, columns) = self.clamped_span(frame);
        for row in 0..rows {
          let start = ((frame.y_offset + row) * self.width + frame.x_offset) as usize * 4;
          self.pixels[start..start + columns as usize * 4].fill(0);
        }
      }
      DisposeOp::Previous => self.pixels.copy_from_slice(&self.restore),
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
  for channel in 0..3 {
    let source_part = source[channel] as u32 * source_alpha;
    let target_part = target[channel] as u32 * target_alpha * (255 - source_alpha) / 255;
    target[channel] = ((source_part + target_part) / out_alpha) as u8;
  }
  target[3] = out_alpha as u8;
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::resources::image_resampler::resample_premultiplied;

  use crate::{
    resources::image_decoder::{decode_bitmap_scaled, decode_image},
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

  /// A paletted APNG whose default image sits outside the animation, so a frame needs the shared
  /// `PLTE` and `tRNS` but none of the default image's data.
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
