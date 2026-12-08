//! WebP stills and animations: libwebp on native targets, `image-webp` on
//! wasm, and header-only sizing when the decoder is compiled out.

use super::{DecodeError, DecodeResult, DecodeTarget};
#[cfg(all(target_arch = "wasm32", feature = "webp"))]
use std::io::Cursor;
#[cfg(feature = "webp")]
use std::sync::Arc;
#[cfg(all(not(target_arch = "wasm32"), feature = "webp"))]
use std::{
  marker::PhantomData,
  mem::MaybeUninit,
  ptr::{self, NonNull},
  slice,
};

#[cfg(all(target_arch = "wasm32", feature = "webp"))]
use image_webp::{DecodingError as WebPDecodingError, WebPDecoder};
#[cfg(all(not(target_arch = "wasm32"), feature = "webp"))]
use libwebp_sys::{
  VP8StatusCode, WEBP_CSP_MODE, WebPAnimDecoder, WebPAnimDecoderDelete, WebPAnimDecoderGetInfo,
  WebPAnimDecoderGetNext, WebPAnimDecoderHasMoreFrames, WebPAnimDecoderNew, WebPAnimDecoderOptions,
  WebPAnimDecoderOptionsInit, WebPAnimInfo, WebPBitstreamFeatures, WebPData, WebPDecode,
  WebPDecoderConfig, WebPGetFeatures, WebPRGBABuffer,
};

#[cfg(all(not(target_arch = "wasm32"), feature = "webp"))]
use super::detect_image_format;
#[cfg(not(feature = "webp"))]
use super::header_dimensions;
#[cfg(feature = "webp")]
use super::{
  DecodeFailure, DetectedImageFormat, Dispose, FrameInfo, MAX_ANIMATION_FRAMES,
  MAX_ANIMATION_TOTAL_PIXELS, check_pixel_budget, covers_canvas, fit_to_target, rgba_buffer,
};
use crate::resources::image_buffer::ImageBuffer;
#[cfg(all(not(target_arch = "wasm32"), feature = "webp"))]
use crate::resources::image_buffer::rgba_len;

#[cfg(all(target_arch = "wasm32", feature = "webp"))]
pub(crate) fn webp_dimensions(bytes: &[u8]) -> DecodeResult<(u32, u32)> {
  let decoder = WebPDecoder::new(Cursor::new(bytes)).map_err(image_webp_error(bytes))?;
  Ok(decoder.dimensions())
}

#[cfg(all(not(target_arch = "wasm32"), feature = "webp"))]
pub(crate) fn webp_dimensions(bytes: &[u8]) -> DecodeResult<(u32, u32)> {
  let mut features = MaybeUninit::<WebPBitstreamFeatures>::uninit();
  let status = unsafe {
    // SAFETY: `bytes.as_ptr()` is valid for `bytes.len()` bytes for the duration of the call,
    // and `features` is writable for one `WebPBitstreamFeatures`.
    WebPGetFeatures(bytes.as_ptr(), bytes.len(), features.as_mut_ptr())
  };

  if status != VP8StatusCode::VP8_STATUS_OK {
    return Err(webp_error(status));
  }

  // SAFETY: `WebPGetFeatures` fills every field before it reports success.
  let features = unsafe { features.assume_init() };

  if features.width <= 0 || features.height <= 0 {
    return Err(webp_error(DecodeFailure::Malformed));
  }

  Ok((features.width as u32, features.height as u32))
}

#[cfg(all(target_arch = "wasm32", feature = "webp"))]
pub(super) fn decode_webp(bytes: &[u8]) -> DecodeResult<ImageBuffer> {
  let mut decoder = WebPDecoder::new(Cursor::new(bytes)).map_err(image_webp_error(bytes))?;
  let (width, height) = decoder.dimensions();
  check_pixel_budget(width, height)?;
  let has_alpha = decoder.has_alpha();
  let channel_count = if has_alpha { 4 } else { 3 };
  let mut image_data = vec![0; width as usize * height as usize * channel_count];
  decoder
    .read_image(&mut image_data)
    .map_err(image_webp_error(bytes))?;

  if has_alpha {
    return rgba_buffer(image_data, (width, height));
  }

  rgba_buffer(rgb_to_rgba(&image_data), (width, height))
}

#[cfg(all(not(target_arch = "wasm32"), feature = "webp"))]
pub(super) fn decode_webp(bytes: &[u8]) -> DecodeResult<ImageBuffer> {
  if is_animated_webp(bytes) {
    return decode_animated_webp_first_frame(bytes);
  }

  let (width, height) = webp_dimensions(bytes)?;

  check_pixel_budget(width, height)?;
  decode_webp_into(bytes, width, height, false)
}

/// Decodes a WebP at the target size through libwebp's rescaler, `None` when it cannot.
#[cfg(all(not(target_arch = "wasm32"), feature = "webp"))]
pub(super) fn decode_webp_scaled(
  bytes: &[u8],
  target: DecodeTarget,
) -> Option<DecodeResult<ImageBuffer>> {
  if !matches!(detect_image_format(bytes), Some(DetectedImageFormat::WebP))
    || is_animated_webp(bytes)
  {
    return None;
  }

  let (native_width, native_height) = webp_dimensions(bytes).ok()?;
  if !target.shrinks(native_width, native_height) {
    return None;
  }

  let DecodeTarget { width, height, .. } = target;

  i32::try_from(width).ok()?;
  i32::try_from(height).ok()?;

  if let Err(error) =
    check_pixel_budget(native_width, native_height).and_then(|()| check_pixel_budget(width, height))
  {
    return Some(Err(error));
  }

  Some(decode_webp_into(bytes, width, height, true))
}

/// Decodes into a caller-owned buffer sized `width` x `height`; with `scale`,
/// libwebp rescales to those dimensions, otherwise they must be the native ones.
#[cfg(all(not(target_arch = "wasm32"), feature = "webp"))]
fn decode_webp_into(
  bytes: &[u8],
  width: u32,
  height: u32,
  scale: bool,
) -> DecodeResult<ImageBuffer> {
  let buffer_len = rgba_len(width, height).ok_or(DecodeError::InvalidBuffer)?;
  let stride = i32::try_from(width)
    .ok()
    .and_then(|w| w.checked_mul(4))
    .ok_or(DecodeError::InvalidBuffer)?;
  let mut image_data = vec![0u8; buffer_len];

  let mut config = WebPDecoderConfig::new().map_err(|()| webp_error(DecodeFailure::Malformed))?;
  if scale {
    config.options.use_scaling = 1;
    config.options.scaled_width = width as i32;
    config.options.scaled_height = height as i32;
  }
  config.output.colorspace = WEBP_CSP_MODE::MODE_RGBA;
  config.output.is_external_memory = 1;
  config.output.u.RGBA = WebPRGBABuffer {
    rgba: image_data.as_mut_ptr(),
    stride,
    size: buffer_len,
  };

  let status = unsafe {
    // SAFETY: `bytes.as_ptr()` is valid for `bytes.len()` bytes for the duration of the call,
    // and `config.output` points at `image_data`, which outlives the call and is sized for
    // `width` x `height` RGBA. External memory means libwebp allocates no output buffer of
    // its own.
    WebPDecode(bytes.as_ptr(), bytes.len(), &mut config)
  };

  if status != VP8StatusCode::VP8_STATUS_OK {
    return Err(webp_error(status));
  }

  rgba_buffer(image_data, (width, height))
}

/// Whether the `VP8X` header sets the animation flag.
#[cfg(feature = "webp")]
pub(crate) fn is_animated_webp(bytes: &[u8]) -> bool {
  webp_chunks(bytes).any(|(id, payload)| {
    &id == b"VP8X"
      && payload
        .first()
        .is_some_and(|flags| flags & 0b0000_0010 != 0)
  })
}

/// Top-level RIFF chunks of a WebP, as `(id, payload)` pairs.
#[cfg(feature = "webp")]
fn webp_chunks(bytes: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
  let mut offset = 12;
  std::iter::from_fn(move || {
    let header: [u8; 8] = bytes.get(offset..offset + 8)?.try_into().ok()?;
    let size = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
    let start = offset.checked_add(8)?;
    let payload = bytes.get(start..start.checked_add(size)?)?;
    offset = start.checked_add(size)?.checked_add(size & 1)?;
    Some(([header[0], header[1], header[2], header[3]], payload))
  })
}

/// Per-frame delays in milliseconds, in stream order, read from the `ANMF` headers without decoding
/// any pixels.
#[cfg(feature = "webp")]
pub(crate) fn webp_frame_infos(bytes: &[u8]) -> DecodeResult<Box<[FrameInfo]>> {
  let (width, height) = webp_dimensions(bytes)?;
  let frame_pixels = width as u64 * height as u64;
  let mut total_pixels = 0_u64;
  let mut frames = Vec::new();

  for (id, payload) in webp_chunks(bytes) {
    if &id != b"ANMF" {
      continue;
    }
    if frames.len() >= MAX_ANIMATION_FRAMES {
      break;
    }

    total_pixels += frame_pixels;
    if total_pixels > MAX_ANIMATION_TOTAL_PIXELS {
      break;
    }

    let Some(header) = anmf_header(payload) else {
      break;
    };

    frames.push(FrameInfo {
      rect: anmf_rect(header),
      duration_ms: read_u24(header, 12).max(1),
      blends: header[15] & 0b0000_0010 == 0,
      dispose: if header[15] & 0b0000_0001 == 0 {
        Dispose::Keep
      } else {
        Dispose::Background
      },
    });
  }

  Ok(frames.into())
}

/// Decodes animated WebP frames in stream order, passing each frame past the first `skip` to
/// `push`, up to `limit` pushed frames.
#[cfg(all(not(target_arch = "wasm32"), feature = "webp"))]
pub(crate) fn decode_webp_frames(
  bytes: &[u8],
  skip: usize,
  limit: Option<usize>,
  target: Option<DecodeTarget>,
  mut push: impl FnMut(Arc<ImageBuffer>),
) -> DecodeResult<bool> {
  let (width, height) = webp_dimensions(bytes)?;

  // The decoder allocates two canvases when it is created.
  check_pixel_budget(width, height)?;

  let mut decoder = AnimDecoder::new(bytes)?;

  if decoder.canvas != (width, height) {
    return Err(webp_error(DecodeFailure::Malformed));
  }

  let target = target.filter(|target| target.shrinks(width, height));
  let mut total_pixels = 0_u64;
  let mut pushed = 0_usize;

  for index in 0..MAX_ANIMATION_FRAMES {
    if limit.is_some_and(|limit| pushed >= limit) {
      return Ok(false);
    }

    let canvas = match decoder.next_frame() {
      Some(Some(canvas)) => canvas,
      None => return Ok(true),
      Some(None) if index == 0 => {
        return Err(webp_error(DecodeFailure::Malformed));
      }
      Some(None) => return Ok(true),
    };

    total_pixels += width as u64 * height as u64;
    if total_pixels > MAX_ANIMATION_TOTAL_PIXELS {
      return Ok(true);
    }

    if index < skip {
      continue;
    }

    push(Arc::new(webp_canvas_to_buffer(
      canvas, width, height, true, target,
    )?));
    pushed += 1;
  }

  Ok(false)
}

/// libwebp's animation decoder, which composites each frame onto the canvas as Blink's
/// `WEBPImageDecoder` does. It reads `bytes` in place rather than copying them.
#[cfg(all(not(target_arch = "wasm32"), feature = "webp"))]
struct AnimDecoder<'a> {
  decoder: NonNull<WebPAnimDecoder>,
  canvas: (u32, u32),
  bytes: PhantomData<&'a [u8]>,
}

#[cfg(all(not(target_arch = "wasm32"), feature = "webp"))]
impl<'a> AnimDecoder<'a> {
  fn new(bytes: &'a [u8]) -> DecodeResult<Self> {
    let mut options = MaybeUninit::<WebPAnimDecoderOptions>::zeroed();
    // SAFETY: `options` is valid for writes, and initializing it reads nothing.
    if unsafe { WebPAnimDecoderOptionsInit(options.as_mut_ptr()) } == 0 {
      return Err(webp_error(DecodeFailure::Malformed));
    }
    // SAFETY: `WebPAnimDecoderOptionsInit` filled every field.
    let mut options = unsafe { options.assume_init() };

    options.color_mode = WEBP_CSP_MODE::MODE_RGBA;
    options.use_threads = 0;

    let data = WebPData {
      bytes: bytes.as_ptr(),
      size: bytes.len(),
    };
    // SAFETY: `data` points at `bytes`, which the returned decoder borrows for `'a`.
    let decoder = NonNull::new(unsafe { WebPAnimDecoderNew(&data, &options) })
      .ok_or_else(|| webp_error(classify(bytes, DecodeFailure::Malformed)))?;
    let mut info = MaybeUninit::<WebPAnimInfo>::zeroed();
    // SAFETY: `decoder` is live and `info` is valid for writes.
    let info_ok = unsafe { WebPAnimDecoderGetInfo(decoder.as_ptr(), info.as_mut_ptr()) } != 0;
    // SAFETY: zeroed is a valid `WebPAnimInfo`, and a successful call filled it.
    let info = unsafe { info.assume_init() };
    let decoder = Self {
      decoder,
      canvas: (info.canvas_width, info.canvas_height),
      bytes: PhantomData,
    };

    if !info_ok {
      return Err(webp_error(DecodeFailure::Malformed));
    }
    Ok(decoder)
  }

  /// The canvas after the next frame, `None` past the last one, or `Some(None)` when that frame
  /// fails to decode.
  fn next_frame(&mut self) -> Option<Option<&[u8]>> {
    // SAFETY: the decoder is live.
    if unsafe { WebPAnimDecoderHasMoreFrames(self.decoder.as_ptr()) } == 0 {
      return None;
    }

    let mut canvas = ptr::null_mut();
    let mut timestamp = 0;
    // SAFETY: the decoder is live and both outputs are valid for writes.
    let decoded =
      unsafe { WebPAnimDecoderGetNext(self.decoder.as_ptr(), &mut canvas, &mut timestamp) } != 0;

    if !decoded || canvas.is_null() {
      return Some(None);
    }

    let (width, height) = self.canvas;
    // SAFETY: libwebp hands back a `width * height` RGBA canvas it owns until the next call or
    // the decoder's deletion, both of which need `&mut self`.
    Some(Some(unsafe {
      slice::from_raw_parts(canvas, width as usize * height as usize * 4)
    }))
  }
}

#[cfg(all(not(target_arch = "wasm32"), feature = "webp"))]
impl Drop for AnimDecoder<'_> {
  fn drop(&mut self) {
    // SAFETY: the decoder was created in `new` and is deleted once.
    unsafe { WebPAnimDecoderDelete(self.decoder.as_ptr()) };
  }
}

/// Decodes animated WebP frames in stream order, passing each frame past the first `skip` to
/// `push`, up to `limit` pushed frames.
#[cfg(all(target_arch = "wasm32", feature = "webp"))]
pub(crate) fn decode_webp_frames(
  bytes: &[u8],
  skip: usize,
  limit: Option<usize>,
  target: Option<DecodeTarget>,
  mut push: impl FnMut(Arc<ImageBuffer>),
) -> DecodeResult<bool> {
  let mut decoder = WebPDecoder::new(Cursor::new(bytes)).map_err(image_webp_error(bytes))?;
  let (width, height) = decoder.dimensions();
  check_pixel_budget(width, height)?;
  let target = target.filter(|target| target.shrinks(width, height));

  let has_alpha = decoder.has_alpha();
  let mut canvas = vec![
    0_u8;
    decoder
      .output_buffer_size()
      .ok_or(DecodeError::InvalidBuffer)?
  ];
  let mut total_pixels = 0_u64;
  let mut pushed = 0_usize;

  for index in 0..MAX_ANIMATION_FRAMES {
    if limit.is_some_and(|limit| pushed >= limit) {
      return Ok(false);
    }

    match decoder.read_frame(&mut canvas) {
      Ok(_) => {}
      Err(WebPDecodingError::NoMoreFrames) => return Ok(true),
      Err(error) if index == 0 => return Err(image_webp_error(bytes)(error)),
      Err(_) => return Ok(true),
    }

    total_pixels += width as u64 * height as u64;
    if total_pixels > MAX_ANIMATION_TOTAL_PIXELS {
      return Ok(true);
    }

    if index < skip {
      continue;
    }

    push(Arc::new(webp_canvas_to_buffer(
      &canvas, width, height, has_alpha, target,
    )?));
    pushed += 1;
  }

  Ok(false)
}

/// The first frame, for the still-image decode paths.
#[cfg(all(not(target_arch = "wasm32"), feature = "webp"))]
fn decode_animated_webp_first_frame(bytes: &[u8]) -> DecodeResult<ImageBuffer> {
  let mut first = None;
  decode_webp_frames(bytes, 0, Some(1), None, |frame| first = Some(frame))?;

  first
    .map(Arc::unwrap_or_clone)
    .ok_or(DecodeError::InvalidBuffer)
}

/// Decodes frame `index` alone when it covers the canvas without blending, `None` otherwise.
#[cfg(feature = "webp")]
pub(crate) fn decode_webp_frame_alone(
  bytes: &[u8],
  index: usize,
  target: Option<DecodeTarget>,
) -> Option<ImageBuffer> {
  let read_24 = |bytes: &[u8], offset: usize| {
    Some(u32::from_le_bytes([
      *bytes.get(offset)?,
      *bytes.get(offset + 1)?,
      *bytes.get(offset + 2)?,
      0,
    ]))
  };

  // One walk for both: `VP8X` carries the canvas size, the Nth `ANMF` the frame.
  let mut canvas = None;
  let mut payload = None;
  let mut seen = 0;
  for (id, chunk) in webp_chunks(bytes) {
    match &id {
      b"VP8X" => canvas = Some((read_24(chunk, 4)? + 1, read_24(chunk, 7)? + 1)),
      b"ANMF" if seen == index => {
        payload = Some(chunk);
        break;
      }
      b"ANMF" => seen += 1,
      _ => {}
    }
  }

  let (canvas_width, canvas_height) = canvas?;
  check_pixel_budget(canvas_width, canvas_height).ok()?;
  let payload = payload?;
  let rect = anmf_rect(anmf_header(payload)?);

  let still = webp_frame_as_still(payload.get(16..)?, rect.2, rect.3)?;
  let frame = decode_webp(&still).ok()?;

  // The `ANMF` rectangle only claims a size; the bitstream is what has one.
  if frame.width() != rect.2 || frame.height() != rect.3 {
    return None;
  }

  // A frame filling the canvas is the canvas; a smaller one lands on a cleared
  // canvas, which is what its predecessors would have left behind.
  let buffer = if covers_canvas(rect, (canvas_width, canvas_height)) {
    frame
  } else {
    place_on_canvas(&frame, rect, (canvas_width, canvas_height))?
  };

  fit_to_target(buffer, target).ok()
}

/// The fixed `ANMF` header: x, y, width, height and duration as 24-bit values, then flags.
#[cfg(feature = "webp")]
fn anmf_header(payload: &[u8]) -> Option<&[u8; 16]> {
  payload.first_chunk()
}

/// The frame rectangle an `ANMF` header claims, as `(x, y, width, height)`.
#[cfg(feature = "webp")]
fn anmf_rect(header: &[u8; 16]) -> (u32, u32, u32, u32) {
  (
    read_u24(header, 0) * 2,
    read_u24(header, 3) * 2,
    read_u24(header, 6) + 1,
    read_u24(header, 9) + 1,
  )
}

#[cfg(feature = "webp")]
fn read_u24(header: &[u8; 16], offset: usize) -> u32 {
  u32::from_le_bytes([header[offset], header[offset + 1], header[offset + 2], 0])
}

/// Opaque RGBA from packed RGB.
#[cfg(feature = "webp")]
fn rgb_to_rgba(rgb: &[u8]) -> Vec<u8> {
  let pixels = rgb.as_chunks::<3>().0;
  let mut rgba = Vec::with_capacity(pixels.len() * 4);

  for pixel in pixels {
    rgba.extend_from_slice(&[pixel[0], pixel[1], pixel[2], u8::MAX]);
  }
  rgba
}

/// Copies `frame` onto a cleared canvas at `rect`, clipping the part that falls outside.
#[cfg(feature = "webp")]
fn place_on_canvas(
  frame: &ImageBuffer,
  rect: (u32, u32, u32, u32),
  (canvas_width, canvas_height): (u32, u32),
) -> Option<ImageBuffer> {
  let mut canvas = vec![0; canvas_width as usize * canvas_height as usize * 4];
  let stride = canvas_width as usize * 4;
  let span = rect.2.min(canvas_width.saturating_sub(rect.0)) as usize * 4;
  let rows = if span == 0 {
    0
  } else {
    rect.3.min(canvas_height.saturating_sub(rect.1))
  };

  for row in 0..rows {
    let source = row as usize * rect.2 as usize * 4;
    let target = (rect.1 + row) as usize * stride + rect.0 as usize * 4;

    canvas[target..target + span].copy_from_slice(&frame.data()[source..source + span]);
  }
  ImageBuffer::from_premultiplied_rgba(canvas, canvas_width, canvas_height)
}

/// Wraps one frame's bitstream in a RIFF container so the still decoder can read it.
#[cfg(feature = "webp")]
fn webp_frame_as_still(bitstream: &[u8], width: u32, height: u32) -> Option<Vec<u8>> {
  let mut body = Vec::with_capacity(bitstream.len() + 18);

  if bitstream.get(..4)? == b"ALPH" {
    let (last_width, last_height) = (width.checked_sub(1)?, height.checked_sub(1)?);
    body.extend_from_slice(b"VP8X");
    body.extend_from_slice(&10_u32.to_le_bytes());
    // Alpha flag, then the canvas size as two 24-bit values.
    body.extend_from_slice(&[0b0001_0000, 0, 0, 0]);
    body.extend_from_slice(&last_width.to_le_bytes()[..3]);
    body.extend_from_slice(&last_height.to_le_bytes()[..3]);
  }
  body.extend_from_slice(bitstream);

  let mut still = b"RIFF".to_vec();
  still.extend_from_slice(&((body.len() + 4) as u32).to_le_bytes());
  still.extend_from_slice(b"WEBP");
  still.extend_from_slice(&body);

  Some(still)
}

#[cfg(all(not(target_arch = "wasm32"), feature = "webp"))]
impl From<VP8StatusCode> for DecodeFailure {
  fn from(status: VP8StatusCode) -> Self {
    match status {
      VP8StatusCode::VP8_STATUS_NOT_ENOUGH_DATA | VP8StatusCode::VP8_STATUS_SUSPENDED => {
        Self::Truncated
      }
      VP8StatusCode::VP8_STATUS_OUT_OF_MEMORY => Self::TooLarge,
      VP8StatusCode::VP8_STATUS_UNSUPPORTED_FEATURE => Self::Unsupported,
      _ => Self::Malformed,
    }
  }
}

/// `failure` for `bytes`, read as truncated when it is only malformed and the file is shorter
/// than its RIFF header declares: a decoder that runs out of a cut-short file reports it as broken.
#[cfg(feature = "webp")]
fn classify(bytes: &[u8], failure: DecodeFailure) -> DecodeFailure {
  let declared = bytes
    .get(4..8)
    .and_then(|size| size.try_into().ok())
    .map(|size| u64::from(u32::from_le_bytes(size)) + 8);

  if failure == DecodeFailure::Malformed
    && declared.is_some_and(|declared| declared > bytes.len() as u64)
  {
    DecodeFailure::Truncated
  } else {
    failure
  }
}

/// `image-webp`'s error for `bytes` as a decode error.
#[cfg(all(target_arch = "wasm32", feature = "webp"))]
fn image_webp_error(bytes: &[u8]) -> impl Fn(WebPDecodingError) -> DecodeError + '_ {
  move |error| webp_error(classify(bytes, error.into()))
}

#[cfg(all(target_arch = "wasm32", feature = "webp"))]
impl From<WebPDecodingError> for DecodeFailure {
  fn from(error: WebPDecodingError) -> Self {
    match error {
      WebPDecodingError::IoError(_) => Self::Truncated,
      WebPDecodingError::ImageTooLarge | WebPDecodingError::MemoryLimitExceeded => Self::TooLarge,
      WebPDecodingError::UnsupportedFeature(_) => Self::Unsupported,
      _ => Self::Malformed,
    }
  }
}

#[cfg(feature = "webp")]
fn webp_error(cause: impl Into<DecodeFailure>) -> DecodeError {
  DecodeError::format(DetectedImageFormat::WebP, cause)
}

/// One composited canvas as a premultiplied buffer, resampled to `target`.
#[cfg(feature = "webp")]
fn webp_canvas_to_buffer(
  canvas: &[u8],
  width: u32,
  height: u32,
  has_alpha: bool,
  target: Option<DecodeTarget>,
) -> DecodeResult<ImageBuffer> {
  let rgba = if has_alpha {
    canvas.to_vec()
  } else {
    rgb_to_rgba(canvas)
  };

  let buffer =
    ImageBuffer::from_rgba_bytes(rgba, width, height).ok_or(DecodeError::InvalidBuffer)?;

  fit_to_target(buffer, target)
}

#[cfg(not(feature = "webp"))]
pub(crate) fn webp_dimensions(bytes: &[u8]) -> DecodeResult<(u32, u32)> {
  header_dimensions(bytes)
}

#[cfg(not(feature = "webp"))]
pub(super) fn decode_webp(_bytes: &[u8]) -> DecodeResult<ImageBuffer> {
  Err(DecodeError::Unsupported)
}

#[cfg(not(all(not(target_arch = "wasm32"), feature = "webp")))]
pub(super) fn decode_webp_scaled(
  _bytes: &[u8],
  _target: DecodeTarget,
) -> Option<DecodeResult<ImageBuffer>> {
  None
}

#[cfg(all(test, feature = "webp"))]
mod tests {
  use super::*;
  use crate::style::ImageScalingAlgorithm;

  #[cfg(feature = "webp")]
  #[test]
  fn frames_starting_outside_the_canvas_place_nothing() {
    let frame = ImageBuffer::from_premultiplied_rgba(vec![255; 2 * 2 * 4], 2, 2).unwrap();
    let placed = place_on_canvas(&frame, (6, 3, 2, 2), (4, 4)).unwrap();

    assert!(placed.data().iter().all(|byte| *byte == 0));
  }
  use crate::resources::{
    image_decoder::{decode_bitmap_scaled, decode_image},
    image_resampler::resample_premultiplied,
  };

  #[cfg(all(not(target_arch = "wasm32"), feature = "webp"))]
  fn target(width: u32, height: u32) -> DecodeTarget {
    DecodeTarget {
      width,
      height,
      algorithm: ImageScalingAlgorithm::Auto,
    }
  }

  #[cfg(all(not(target_arch = "wasm32"), feature = "webp"))]
  fn encode_test_webp(width: u32, height: u32) -> Vec<u8> {
    let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
    for y in 0..height {
      for x in 0..width {
        rgba.extend_from_slice(&[(x * 6) as u8, (y * 8) as u8, ((x + y) * 3) as u8, 255]);
      }
    }

    let mut output = std::ptr::null_mut();
    let size = unsafe {
      // SAFETY: `rgba` holds `width * height` RGBA pixels with a `width * 4` stride; libwebp
      // returns an owned buffer freed below with `WebPFree`.
      libwebp_sys::WebPEncodeLosslessRGBA(
        rgba.as_ptr(),
        width as i32,
        height as i32,
        width as i32 * 4,
        &mut output,
      )
    };
    assert!(size > 0);

    unsafe {
      // SAFETY: `output` points to a `size`-byte buffer returned by libwebp.
      let owned = std::slice::from_raw_parts(output, size).to_vec();
      libwebp_sys::WebPFree(output.cast());
      owned
    }
  }

  #[cfg(all(not(target_arch = "wasm32"), feature = "webp"))]
  #[test]
  fn a_header_cut_short_is_truncated_not_malformed() {
    let bytes = encode_test_webp(40, 30);
    let failure = |bytes: &[u8]| {
      webp_dimensions(bytes)
        .err()
        .and_then(|error| error.failure())
    };

    assert_eq!(failure(&bytes[..12]), Some(DecodeFailure::Truncated));
    assert_eq!(failure(&bytes[..20]), Some(DecodeFailure::Truncated));

    let mut corrupt = bytes.clone();

    corrupt[12..16].copy_from_slice(b"XXXX");
    assert_eq!(failure(&corrupt), Some(DecodeFailure::Malformed));
  }

  /// The 30-byte head of an animated WebP, a `VP8X` chunk for a 4×4 canvas whose RIFF header
  /// declares `riff_size`.
  fn animated_head(riff_size: u32) -> Vec<u8> {
    let mut bytes = b"RIFF".to_vec();

    bytes.extend_from_slice(&riff_size.to_le_bytes());
    bytes.extend_from_slice(b"WEBPVP8X");
    bytes.extend_from_slice(&10_u32.to_le_bytes());
    bytes.extend_from_slice(&[0b0000_0010, 0, 0, 0, 3, 0, 0, 3, 0, 0]);
    bytes
  }

  #[cfg(not(target_arch = "wasm32"))]
  #[test]
  fn an_animation_cut_short_is_truncated() {
    let failure = |bytes: &[u8]| {
      decode_webp_frames(bytes, 0, None, None, |_| {})
        .err()
        .and_then(|error| error.failure())
    };

    assert_eq!(
      failure(&animated_head(1000)),
      Some(DecodeFailure::Truncated)
    );
    assert_eq!(failure(&animated_head(22)), Some(DecodeFailure::Malformed));
  }

  #[test]
  fn only_a_malformed_short_file_reads_as_truncated() {
    let short = animated_head(1000);
    let overflowing = animated_head(u32::MAX);
    let complete = animated_head(22);

    assert_eq!(
      classify(&short, DecodeFailure::Malformed),
      DecodeFailure::Truncated
    );
    assert_eq!(
      classify(&overflowing, DecodeFailure::Malformed),
      DecodeFailure::Truncated
    );
    assert_eq!(
      classify(&complete, DecodeFailure::Malformed),
      DecodeFailure::Malformed
    );
    assert_eq!(
      classify(&short, DecodeFailure::Unsupported),
      DecodeFailure::Unsupported
    );
    assert_eq!(
      classify(&short, DecodeFailure::TooLarge),
      DecodeFailure::TooLarge
    );
    assert_eq!(
      classify(b"RIF", DecodeFailure::Malformed),
      DecodeFailure::Malformed
    );
  }

  #[cfg(all(not(target_arch = "wasm32"), feature = "webp"))]
  #[test]
  fn webp_scaled_decode_approximates_full_decode() {
    let bytes = encode_test_webp(40, 30);
    let scaled = decode_bitmap_scaled(&bytes, target(13, 9)).unwrap();
    assert_eq!((scaled.width(), scaled.height()), (13, 9));

    let full = decode_image(&bytes).unwrap();
    let resized =
      resample_premultiplied(full.data(), (40, 30), (13, 9), ImageScalingAlgorithm::Auto).unwrap();
    let max_diff = scaled
      .data()
      .iter()
      .zip(resized.data())
      .map(|(a, b)| a.abs_diff(*b))
      .max()
      .unwrap();
    assert!(
      max_diff <= 16,
      "libwebp rescaler drifted {max_diff} from CatmullRom"
    );
  }

  #[cfg(all(not(target_arch = "wasm32"), feature = "webp"))]
  #[test]
  fn webp_scaled_decode_skips_upscale() {
    let bytes = encode_test_webp(40, 30);
    let unscaled = decode_bitmap_scaled(&bytes, target(80, 60)).unwrap();
    assert_eq!((unscaled.width(), unscaled.height()), (40, 30));
    assert_eq!(unscaled.data(), decode_image(&bytes).unwrap().data());
  }
}
