//! PNG stills, streamed downscaling, and APNG timelines.

use std::{io::Cursor, mem::take, sync::Arc};

use png::{
  BitDepth, BlendOp, ColorType, Decoder as PngRowDecoder, DisposeOp, FrameControl,
  Reader as PngReader, Transformations,
};
use smallvec::SmallVec;

use super::{
  DecodeError, DecodeResult, DecodeTarget, DetectedImageFormat, Dispose, FrameInfo,
  MAX_ANIMATION_FRAMES, MAX_ANIMATION_TOTAL_PIXELS, MAX_IMAGE_DIMENSION, PNG_SIGNATURE,
  check_dimensions, covers_canvas, fit_to_target, rgba_buffer,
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

fn png_decode_error(error: png::DecodingError) -> DecodeError {
  DecodeError::format(DetectedImageFormat::Png, error)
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
  if !bytes.starts_with(&PNG_SIGNATURE) {
    return false;
  }

  for (id, _) in png_chunks(bytes) {
    if &id == b"acTL" {
      return true;
    }
    if &id == b"IDAT" {
      return false;
    }
  }

  false
}

/// Chunks of a PNG stream, as `(type, data)` pairs.
fn png_chunks(bytes: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
  let mut offset = PNG_SIGNATURE.len();
  std::iter::from_fn(move || {
    let header: [u8; 8] = bytes.get(offset..offset.checked_add(8)?)?.try_into().ok()?;
    let length = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
    let start = offset + 8;
    let data = bytes.get(start..start.checked_add(length)?)?;
    offset = start.checked_add(length)?.checked_add(4)?;
    Some(([header[4], header[5], header[6], header[7]], data))
  })
}

/// Byte offsets of one frame's chunks inside an APNG stream, keeping no decoded pixels.
#[derive(Debug, Clone, Copy)]
struct ApngFrameSpan {
  width: u32,
  height: u32,
  x_offset: u32,
  y_offset: u32,
  dispose_op: DisposeOp,
  blend_op: BlendOp,
  chunks_start: u32,
  chunks_len: u16,
}

impl ApngFrameSpan {
  fn control(self) -> FrameControl {
    FrameControl {
      sequence_number: 0,
      width: self.width,
      height: self.height,
      x_offset: self.x_offset,
      y_offset: self.y_offset,
      delay_num: 0,
      delay_den: 0,
      dispose_op: self.dispose_op,
      blend_op: self.blend_op,
    }
  }

  fn clamped_rect(self, canvas_width: u32, canvas_height: u32) -> (u32, u32, u32, u32) {
    let x = self.x_offset.min(canvas_width);
    let y = self.y_offset.min(canvas_height);
    let w = self.width.min(canvas_width.saturating_sub(x));
    let h = self.height.min(canvas_height.saturating_sub(y));
    (x, y, w, h)
  }
}

/// Lightweight byte-offset index of an APNG's chunks, built once alongside timing metadata.
#[derive(Debug)]
pub(crate) struct ApngIndex {
  canvas_width: u32,
  canvas_height: u32,
  ihdr_tail: [u8; 5],
  ancillary: Box<[(usize, usize)]>,
  frames: Box<[ApngFrameSpan]>,
  data_chunks: Box<[(usize, usize)]>,
}

impl ApngIndex {
  pub(crate) fn parse(bytes: &[u8]) -> Option<Self> {
    if !bytes.starts_with(&PNG_SIGNATURE) {
      return None;
    }

    let mut offset = PNG_SIGNATURE.len();
    let mut canvas_dims = None;
    let mut ihdr_tail = [0_u8; 5];
    let mut seen_actl = false;
    let mut seen_idat = false;
    let mut ancillary = Vec::new();
    let mut frames: Vec<ApngFrameSpan> = Vec::new();
    let mut data_chunks: Vec<(usize, usize)> = Vec::new();
    let mut current_frame: Option<usize> = None;
    let mut total_pixels = 0_u64;
    let mut capped = false;

    while let Some(header) = bytes.get(offset..offset.checked_add(8)?) {
      let length = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
      let id = [header[4], header[5], header[6], header[7]];
      let data_start = offset + 8;
      let data_end = data_start.checked_add(length)?;
      let chunk_end = data_end.checked_add(4)?;
      let data = bytes.get(data_start..data_end)?;
      if chunk_end > bytes.len() {
        return None;
      }

      match &id {
        b"IHDR" => {
          if data.len() != 13 || canvas_dims.is_some() {
            return None;
          }
          let width = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
          let height = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
          check_dimensions(width, height).ok()?;
          canvas_dims = Some((width, height));
          ihdr_tail.copy_from_slice(&data[8..13]);
        }
        b"acTL" => {
          seen_actl = true;
        }
        b"PLTE" | b"tRNS" if !seen_idat => {
          ancillary.push((offset, chunk_end));
        }
        b"fcTL" if !capped => {
          let (canvas_width, canvas_height) = canvas_dims?;
          if frames.len() >= MAX_ANIMATION_FRAMES {
            capped = true;
            current_frame = None;
          } else {
            total_pixels += canvas_width as u64 * canvas_height as u64;
            if total_pixels > MAX_ANIMATION_TOTAL_PIXELS {
              capped = true;
              current_frame = None;
            } else {
              if data.len() < 26 {
                return None;
              }
              let read_32 = |pos: usize| {
                u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]])
              };
              let width = read_32(4);
              let height = read_32(8);
              if width == 0 || height == 0 || check_dimensions(width, height).is_err() {
                return None;
              }
              let x_offset = read_32(12);
              let y_offset = read_32(16);
              if x_offset
                .checked_add(width)
                .is_none_or(|end| end > canvas_width)
                || y_offset
                  .checked_add(height)
                  .is_none_or(|end| end > canvas_height)
              {
                return None;
              }
              let dispose_op = match data[24] {
                0 => DisposeOp::None,
                1 => DisposeOp::Background,
                2 => DisposeOp::Previous,
                _ => return None,
              };
              let blend_op = match data[25] {
                0 => BlendOp::Source,
                1 => BlendOp::Over,
                _ => return None,
              };
              frames.push(ApngFrameSpan {
                width,
                height,
                x_offset,
                y_offset,
                dispose_op,
                blend_op,
                chunks_start: u32::try_from(data_chunks.len()).ok()?,
                chunks_len: 0,
              });
              current_frame = Some(frames.len() - 1);
            }
          }
        }
        b"IDAT" => {
          seen_idat = true;
          if current_frame == Some(0)
            && frames[0].chunks_start as usize + frames[0].chunks_len as usize == data_chunks.len()
          {
            let next_len = frames[0].chunks_len.checked_add(1)?;
            frames[0].chunks_len = next_len;
            data_chunks.push((data_start, data_end));
          }
        }
        b"fdAT" => {
          if let Some(frame_idx) = current_frame {
            if length < 4 {
              return None;
            }
            let span = &mut frames[frame_idx];
            if span.chunks_start as usize + span.chunks_len as usize != data_chunks.len() {
              return None;
            }
            span.chunks_len = span.chunks_len.checked_add(1)?;
            data_chunks.push((data_start + 4, data_end));
          }
        }
        b"IEND" => break,
        _ => {}
      }

      offset = chunk_end;
    }

    let (canvas_width, canvas_height) = canvas_dims?;
    if !seen_actl || frames.is_empty() || frames.iter().any(|frame| frame.chunks_len == 0) {
      return None;
    }

    Some(Self {
      canvas_width,
      canvas_height,
      ihdr_tail,
      ancillary: ancillary.into(),
      frames: frames.into(),
      data_chunks: data_chunks.into(),
    })
  }

  /// Approximate heap bytes retained by this APNG chunk index.
  pub(crate) fn estimated_bytes(&self) -> usize {
    size_of::<Self>()
      + self.ancillary.len() * size_of::<(usize, usize)>()
      + self.frames.len() * size_of::<ApngFrameSpan>()
      + self.data_chunks.len() * size_of::<(usize, usize)>()
  }
}

fn decode_indexed_subframe(
  bytes: &[u8],
  index: &ApngIndex,
  frame_idx: usize,
  scratch_png: &mut Vec<u8>,
  subframe: &mut Vec<u8>,
) -> Option<usize> {
  let span = index.frames.get(frame_idx)?;
  let chunks_start = span.chunks_start as usize;
  let chunks = &index.data_chunks[chunks_start..chunks_start + span.chunks_len as usize];
  let ancillary_len: usize = index.ancillary.iter().map(|&(s, e)| e - s).sum();
  let idat_len: usize = chunks.iter().map(|&(s, e)| 12 + (e - s)).sum();

  scratch_png.clear();
  scratch_png.reserve(8 + 25 + ancillary_len + idat_len + 12);
  scratch_png.extend_from_slice(&PNG_SIGNATURE);
  scratch_png.extend_from_slice(&13_u32.to_be_bytes());
  scratch_png.extend_from_slice(b"IHDR");
  scratch_png.extend_from_slice(&span.width.to_be_bytes());
  scratch_png.extend_from_slice(&span.height.to_be_bytes());
  scratch_png.extend_from_slice(&index.ihdr_tail);
  scratch_png.extend_from_slice(&[0; 4]);

  for &(start, end) in &index.ancillary {
    scratch_png.extend_from_slice(&bytes[start..end]);
  }
  for &(start, end) in chunks {
    scratch_png.extend_from_slice(&((end - start) as u32).to_be_bytes());
    scratch_png.extend_from_slice(b"IDAT");
    scratch_png.extend_from_slice(&bytes[start..end]);
    scratch_png.extend_from_slice(&[0; 4]);
  }
  scratch_png.extend_from_slice(&0_u32.to_be_bytes());
  scratch_png.extend_from_slice(b"IEND");
  scratch_png.extend_from_slice(&[0; 4]);

  let mut decoder = row_decoder(scratch_png);
  decoder.ignore_checksums(true);
  let mut reader = decoder.read_info().ok()?;
  let channels = output_channels(&reader)?;
  let size = reader.output_buffer_size()?;
  subframe.resize(size, 0);
  reader.next_frame(subframe).ok()?;
  Some(channels)
}

fn subframe_is_fully_opaque(subframe: &[u8], channels: usize) -> bool {
  if channels == 4 {
    subframe
      .as_chunks::<4>()
      .0
      .iter()
      .all(|px| px[3] == u8::MAX)
  } else {
    subframe
      .as_chunks::<2>()
      .0
      .iter()
      .all(|px| px[1] == u8::MAX)
  }
}

fn rect_contained_in(
  (ax, ay, aw, ah): (u32, u32, u32, u32),
  (bx, by, bw, bh): (u32, u32, u32, u32),
) -> bool {
  ax >= bx && ay >= by && ax + aw <= bx + bw && ay + ah <= by + bh
}

/// Decodes frame `target_index` directly via `index`, skipping earlier frames proven not to affect
/// any pixel visible after `target_index` is composited.
pub(crate) fn decode_apng_frame_indexed(
  bytes: &[u8],
  index: &ApngIndex,
  target_index: usize,
  stands_alone: bool,
  target: Option<DecodeTarget>,
) -> Option<ImageBuffer> {
  let target_span = *index.frames.get(target_index)?;
  let (canvas_width, canvas_height) = (index.canvas_width, index.canvas_height);
  let target_opt = target.filter(|t| t.shrinks(canvas_width, canvas_height));

  let mut scratch_png = Vec::new();
  let mut target_subframe = Vec::new();
  let target_channels = decode_indexed_subframe(
    bytes,
    index,
    target_index,
    &mut scratch_png,
    &mut target_subframe,
  )?;

  if stands_alone || target_index == 0 {
    let buffer = if target_channels == 4
      && target_span.blend_op == BlendOp::Source
      && covers_canvas(
        (
          target_span.x_offset,
          target_span.y_offset,
          target_span.width,
          target_span.height,
        ),
        (canvas_width, canvas_height),
      ) {
      premultiply_rgba_in_place(&mut target_subframe);
      ImageBuffer::from_premultiplied_rgba(target_subframe, canvas_width, canvas_height)?
    } else {
      let mut canvas = ApngCanvas::new(canvas_width, canvas_height);
      canvas.composite(target_span.control(), &target_subframe, target_channels);
      return canvas.into_buffer(target_opt).ok();
    };
    return fit_to_target(buffer, target_opt).ok();
  }

  let target_rect = target_span.clamped_rect(canvas_width, canvas_height);
  let target_occludes = target_span.blend_op == BlendOp::Source
    || subframe_is_fully_opaque(&target_subframe, target_channels);

  if target_occludes && target_rect == (0, 0, canvas_width, canvas_height) {
    let buffer = if target_channels == 4
      && covers_canvas(
        (
          target_span.x_offset,
          target_span.y_offset,
          target_span.width,
          target_span.height,
        ),
        (canvas_width, canvas_height),
      ) {
      premultiply_rgba_in_place(&mut target_subframe);
      ImageBuffer::from_premultiplied_rgba(target_subframe, canvas_width, canvas_height)?
    } else {
      let mut canvas = ApngCanvas::new(canvas_width, canvas_height);
      canvas.composite(target_span.control(), &target_subframe, target_channels);
      return canvas.into_buffer(target_opt).ok();
    };
    return fit_to_target(buffer, target_opt).ok();
  }

  let canvas_rect = (0, 0, canvas_width, canvas_height);
  let mut needed: SmallVec<[usize; 16]> = SmallVec::new();
  for k in 0..target_index {
    let span = index.frames[k];
    if span.dispose_op == DisposeOp::Previous {
      continue;
    }
    let rect = span.clamped_rect(canvas_width, canvas_height);
    if span.dispose_op == DisposeOp::Background && rect == canvas_rect {
      needed.clear();
      continue;
    }
    if span.dispose_op == DisposeOp::None && span.blend_op == BlendOp::Source && rect == canvas_rect
    {
      needed.clear();
    }
    if target_occludes && rect_contained_in(rect, target_rect) {
      continue;
    }
    needed.push(k);
  }

  let mut canvas = ApngCanvas::new(canvas_width, canvas_height);
  let mut subframe = Vec::new();
  for k in needed {
    let span = index.frames[k];
    let channels = decode_indexed_subframe(bytes, index, k, &mut scratch_png, &mut subframe)?;
    let control = span.control();
    canvas.composite(control, &subframe, channels);
    canvas.dispose(control);
  }

  canvas.composite(target_span.control(), &target_subframe, target_channels);
  canvas.into_buffer(target_opt).ok()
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

  for (id, data) in png_chunks(bytes) {
    if &id != b"fcTL" {
      continue;
    }
    if frames.len() >= MAX_ANIMATION_FRAMES {
      break;
    }

    total_pixels += frame_pixels;
    if total_pixels > MAX_ANIMATION_TOTAL_PIXELS {
      break;
    }

    // `fcTL`: sequence, width, height, x, y, delay numerator, delay
    // denominator, dispose op, blend op.
    let Some(control) = data.get(..26) else {
      break;
    };
    let read_32 = |offset: usize| {
      u32::from_be_bytes([
        control[offset],
        control[offset + 1],
        control[offset + 2],
        control[offset + 3],
      ])
    };

    frames.push(FrameInfo {
      rect: (read_32(12), read_32(16), read_32(4), read_32(8)),
      duration_ms: apng_delay_ms(
        u16::from_be_bytes([control[20], control[21]]),
        u16::from_be_bytes([control[22], control[23]]),
      ),
      blends: control[25] == 1,
      dispose: match control[24] {
        1 => Dispose::Background,
        2 => Dispose::Previous,
        _ => Dispose::Keep,
      },
    });
  }

  Ok(frames.into())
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

/// Decodes frame `index` alone when it covers the canvas without blending, `None` otherwise.
pub(crate) fn decode_apng_frame_alone(
  bytes: &[u8],
  index: usize,
  target: Option<DecodeTarget>,
) -> Option<ImageBuffer> {
  let mut reader = apng_reader(bytes).ok()?;
  let (canvas_width, canvas_height) = (reader.info().width, reader.info().height);
  let channels = output_channels(&reader)?;

  // A default image no `fcTL` claims sits outside the animation.
  if reader.info().frame_control.is_none() {
    reader.next_frame_info().ok()?;
  }
  for _ in 0..index {
    reader.next_frame_info().ok()?;
  }
  let frame = reader.info().frame_control?;

  let mut subframe = vec![0; reader.output_buffer_size()?];
  reader.next_frame(&mut subframe).ok()?;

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

    // The default image sits outside the animation unless an `fcTL` claims it.
    let frame = reader.info().frame_control;
    if let Some(frame) = frame {
      total_pixels += width as u64 * height as u64;
      if total_pixels > MAX_ANIMATION_TOTAL_PIXELS {
        return Ok(true);
      }

      // A skipped `DisposeOp::Previous` frame restores the canvas immediately, so decoding it is a no-op.
      if index < skip && frame.dispose_op == DisposeOp::Previous {
        index += 1;
        continue;
      }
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

    let Some(frame) = frame else {
      continue;
    };

    canvas.composite(frame, &subframe, channels);

    let current = index;
    index += 1;
    if current >= skip {
      let last_needed = limit.is_some_and(|limit| pushed + 1 >= limit);
      let buffer = if last_needed {
        canvas.take_buffer(target)?
      } else {
        canvas.to_buffer(target)?
      };
      push(Arc::new(buffer));
      pushed += 1;
      if last_needed {
        return Ok(false);
      }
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
    for row in 0..rows {
      let source_row = row as usize * frame.width as usize * channels;
      let target_row = ((frame.y_offset + row) * self.width + frame.x_offset) as usize * 4;

      // Replacing RGBA is the same bytes on both sides, so the row copies whole.
      if channels == 4 && frame.blend_op == BlendOp::Source {
        let span = columns as usize * 4;
        self.pixels[target_row..target_row + span]
          .copy_from_slice(&subframe[source_row..source_row + span]);
        continue;
      }

      if channels == 4 {
        let span = columns as usize * 4;
        let src_slice = &subframe[source_row..source_row + span];
        let dst_slice = &mut self.pixels[target_row..target_row + span];
        if src_slice
          .as_chunks::<4>()
          .0
          .iter()
          .all(|px| px[3] == u8::MAX)
        {
          dst_slice.copy_from_slice(src_slice);
        } else {
          for (dst, &src) in dst_slice
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(src_slice.as_chunks::<4>().0)
          {
            blend_over(dst, src);
          }
        }
        continue;
      }

      for column in 0..columns {
        let source = source_row + column as usize * channels;
        let pixel = [
          subframe[source],
          subframe[source],
          subframe[source],
          subframe[source + 1],
        ];

        let target = target_row + column as usize * 4;
        match frame.blend_op {
          BlendOp::Source => self.pixels[target..target + 4].copy_from_slice(&pixel),
          BlendOp::Over => blend_over(&mut self.pixels[target..target + 4], pixel),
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

  fn take_buffer(&mut self, target: Option<DecodeTarget>) -> DecodeResult<ImageBuffer> {
    let mut premultiplied = take(&mut self.pixels);
    premultiply_rgba_in_place(&mut premultiplied);

    match target {
      Some(target) => target.resample(&premultiplied, (self.width, self.height)),
      None => ImageBuffer::from_premultiplied_rgba(premultiplied, self.width, self.height),
    }
    .ok_or(DecodeError::InvalidBuffer)
  }

  fn into_buffer(mut self, target: Option<DecodeTarget>) -> DecodeResult<ImageBuffer> {
    self.take_buffer(target)
  }
}

/// Straight-alpha source-over, as the APNG spec defines `BlendOp::Over`.
fn blend_over(target: &mut [u8], source: [u8; 4]) {
  if source[3] == u8::MAX {
    target.copy_from_slice(&source);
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

  #[test]
  fn indexed_apng_matches_full_replay() {
    let (width, height) = (16_u32, 16_u32);
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, width, height);
    encoder.set_color(ColorType::Rgba);
    encoder.set_depth(BitDepth::Eight);
    encoder.set_animated(6, 0).unwrap();

    let mut writer = encoder.write_header().unwrap();
    // Frame 0: full canvas red.
    writer.set_frame_delay(100, 1000).unwrap();
    writer
      .write_image_data(&[220, 40, 30, 255].repeat((width * height) as usize))
      .unwrap();
    // Frame 1: opaque 8x8 green subframe at (0,0) with BlendOp::Over.
    writer.set_frame_delay(100, 1000).unwrap();
    writer.set_frame_dimension(8, 8).unwrap();
    writer.set_frame_position(0, 0).unwrap();
    writer.set_blend_op(BlendOp::Over).unwrap();
    writer
      .write_image_data(&[20, 200, 40, 255].repeat(64))
      .unwrap();
    // Frame 2: DisposeOp::Previous translucent blue subframe at (4,4).
    writer.set_frame_delay(100, 1000).unwrap();
    writer.set_frame_dimension(8, 8).unwrap();
    writer.set_frame_position(4, 4).unwrap();
    writer.set_dispose_op(DisposeOp::Previous).unwrap();
    writer.set_blend_op(BlendOp::Over).unwrap();
    writer
      .write_image_data(&[30, 60, 240, 128].repeat(64))
      .unwrap();
    // Frame 3: translucent yellow subframe at (8,8), DisposeOp::Background.
    writer.set_frame_delay(100, 1000).unwrap();
    writer.set_frame_dimension(8, 8).unwrap();
    writer.set_frame_position(8, 8).unwrap();
    writer.set_dispose_op(DisposeOp::Background).unwrap();
    writer.set_blend_op(BlendOp::Over).unwrap();
    writer
      .write_image_data(&[240, 220, 10, 160].repeat(64))
      .unwrap();
    // Frame 4: translucent cyan subframe at (0,0), DisposeOp::None.
    writer.set_frame_delay(100, 1000).unwrap();
    writer.set_frame_dimension(8, 8).unwrap();
    writer.set_frame_position(0, 0).unwrap();
    writer.set_dispose_op(DisposeOp::None).unwrap();
    writer.set_blend_op(BlendOp::Over).unwrap();
    writer
      .write_image_data(&[10, 200, 230, 140].repeat(64))
      .unwrap();
    // Frame 5: opaque magenta subframe at (0,0), BlendOp::Over (occludes frames 1 and 4!).
    writer.set_frame_delay(100, 1000).unwrap();
    writer.set_frame_dimension(8, 8).unwrap();
    writer.set_frame_position(0, 0).unwrap();
    writer.set_dispose_op(DisposeOp::None).unwrap();
    writer.set_blend_op(BlendOp::Over).unwrap();
    writer
      .write_image_data(&[200, 10, 200, 255].repeat(64))
      .unwrap();
    writer.finish().unwrap();

    let index = ApngIndex::parse(&bytes).expect("apng index");
    let mut replayed = Vec::new();
    decode_apng_frames(&bytes, 0, None, None, |buf| replayed.push(buf)).unwrap();
    assert_eq!(replayed.len(), 6);
    for (frame, expected) in replayed.iter().enumerate() {
      let indexed =
        decode_apng_frame_indexed(&bytes, &index, frame, false, None).expect("indexed frame");
      assert_eq!(indexed.data(), expected.data(), "mismatch on frame {frame}");
    }
  }

  #[test]
  fn apng_index_rejects_out_of_canvas_frame_rectangle() {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, 16, 16);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_animated(1, 0).unwrap();
    let mut writer = encoder.write_header().unwrap();
    writer.set_frame_delay(100, 1000).unwrap();
    writer.write_image_data(&vec![255; 16 * 16 * 4]).unwrap();
    writer.finish().unwrap();

    // Patch the first fcTL chunk's x_offset so x_offset + width overflows u32 and exceeds canvas.
    let fctl_pos = bytes
      .windows(4)
      .position(|w| w == b"fcTL")
      .expect("fcTL chunk");
    bytes[fctl_pos + 16..fctl_pos + 20].copy_from_slice(&u32::MAX.to_be_bytes());
    assert!(ApngIndex::parse(&bytes).is_none());

    // Also reject a non-overflowing x_offset whose right edge exceeds canvas_width.
    bytes[fctl_pos + 16..fctl_pos + 20].copy_from_slice(&1_u32.to_be_bytes());
    assert!(ApngIndex::parse(&bytes).is_none());
  }
}
