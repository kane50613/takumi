#[cfg(not(feature = "webp"))]
use super::DetectedImageFormat;
use super::{DecodeError, DecodeResult, DecodeTarget};
#[cfg(feature = "webp")]
use super::{
  DecodeFailure, DetectedImageFormat, FrameInfo, ImageLimits, check_pixel_budget, fit_to_target,
  rgba_buffer, webp_chunks,
};
use crate::resources::image_buffer::ImageBuffer;
#[cfg(feature = "webp")]
use crate::resources::webp_reader::WebpReader;
#[cfg(feature = "webp")]
use std::sync::Arc;

#[cfg(feature = "webp")]
fn open(bytes: &[u8]) -> DecodeResult<WebpReader<'_>> {
  WebpReader::new(bytes).map_err(|failure| webp_error(classify(bytes, failure)))
}

#[cfg(feature = "webp")]
pub(crate) fn webp_dimensions(bytes: &[u8]) -> DecodeResult<(u32, u32)> {
  Ok(open(bytes)?.size())
}

#[cfg(feature = "webp")]
pub(super) fn decode_webp(bytes: &[u8]) -> DecodeResult<ImageBuffer> {
  let reader = open(bytes)?;
  let size = reader.size();

  check_pixel_budget(size.0, size.1)?;

  let pixels = reader
    .read_rgba()
    .map_err(|failure| webp_error(classify(bytes, failure)))?;

  rgba_buffer(pixels, size)
}

#[cfg(feature = "webp")]
pub(super) fn decode_webp_scaled(
  bytes: &[u8],
  target: DecodeTarget,
) -> Option<DecodeResult<ImageBuffer>> {
  if !bytes.starts_with(b"RIFF") || is_animated_webp(bytes) {
    return None;
  }
  let reader = open(bytes).ok()?;
  let (w, h) = reader.size();
  if !target.shrinks(w, h) {
    return None;
  }
  let size = (target.width, target.height);
  Some(
    check_pixel_budget(w, h)
      .and_then(|()| check_pixel_budget(size.0, size.1))
      .and_then(|()| {
        let pixels = reader
          .scaled((size.0 as usize, size.1 as usize))
          .map_err(|failure| webp_error(classify(bytes, failure)))?;
        rgba_buffer(pixels, size)
      }),
  )
}

#[cfg(not(feature = "webp"))]
pub(super) fn decode_webp_scaled(_: &[u8], _: DecodeTarget) -> Option<DecodeResult<ImageBuffer>> {
  None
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

/// Per-frame delays in milliseconds, in stream order, read from the `ANMF` headers without decoding
/// any pixels.
#[cfg(feature = "webp")]
pub(crate) fn webp_frame_infos(
  bytes: &[u8],
  limits: ImageLimits,
) -> DecodeResult<Box<[FrameInfo]>> {
  let reader = open(bytes)?;
  let (width, height) = reader.size();
  let frame_limit = limits.webp().frame_count(width, height)?;

  Ok(reader.frame_infos().take(frame_limit).collect())
}

/// Decodes animated WebP frames in stream order, passing each frame past the first `skip` to
/// `push`, up to `limit` pushed frames.
#[cfg(feature = "webp")]
pub(crate) fn decode_webp_frames(
  bytes: &[u8],
  limits: ImageLimits,
  skip: usize,
  limit: Option<usize>,
  target: Option<DecodeTarget>,
  push: &mut dyn FnMut(Arc<ImageBuffer>),
) -> DecodeResult<bool> {
  let mut reader = open(bytes)?;
  let (width, height) = reader.size();
  let frame_limit = limits.webp().frame_count(width, height)?;
  check_pixel_budget(width, height)?;
  let target = target.filter(|target| target.shrinks(width, height));

  let mut pushed = 0_usize;

  for index in 0..frame_limit {
    if limit.is_some_and(|limit| pushed >= limit) {
      return Ok(false);
    }

    let canvas = match reader.next_frame() {
      Some(Ok(canvas)) => canvas,
      Some(Err(failure)) if index == 0 => return Err(webp_error(classify(bytes, failure))),
      _ => return Ok(true),
    };

    if index < skip {
      continue;
    }

    push(Arc::new(webp_canvas_to_buffer(
      canvas, width, height, target,
    )?));
    pushed += 1;
  }

  Ok(false)
}

/// Decodes a frame known to be independent of earlier frames.
#[cfg(feature = "webp")]
pub(crate) fn decode_webp_frame_alone(
  bytes: &[u8],
  limits: ImageLimits,
  index: usize,
  target: Option<DecodeTarget>,
) -> Option<ImageBuffer> {
  let reader = open(bytes).ok()?;
  let size = reader.size();
  limits.webp().check(size.0, size.1).ok()?;
  // The reader keeps every frame within the canvas and checks the size of its picture before
  // reading it.
  let pixels = reader.read_frame_alone(index).ok()?;
  fit_to_target(rgba_buffer(pixels, size).ok()?, target).ok()
}

/// `failure` for `bytes`, read as truncated when the file is shorter than its RIFF header declares.
#[cfg(feature = "webp")]
fn classify(bytes: &[u8], failure: DecodeFailure) -> DecodeFailure {
  let declared = bytes
    .get(4..8)
    .and_then(|size| size.try_into().ok())
    .map(|size| u64::from(u32::from_le_bytes(size)) + 8);

  failure.or_truncated(declared.is_some_and(|declared| declared > bytes.len() as u64))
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
  target: Option<DecodeTarget>,
) -> DecodeResult<ImageBuffer> {
  let buffer = ImageBuffer::from_rgba_bytes(canvas.to_vec(), width, height)
    .ok_or(DecodeError::InvalidBuffer)?;

  fit_to_target(buffer, target)
}

#[cfg(not(feature = "webp"))]
pub(crate) fn webp_dimensions(bytes: &[u8]) -> DecodeResult<(u32, u32)> {
  DetectedImageFormat::WebP.header_dimensions(bytes)
}

#[cfg(not(feature = "webp"))]
pub(super) fn decode_webp(_bytes: &[u8]) -> DecodeResult<ImageBuffer> {
  Err(DecodeError::Unsupported)
}

#[cfg(all(test, feature = "webp"))]
mod tests {
  use super::*;
  use crate::style::ImageScalingAlgorithm;

  use crate::resources::{
    image_decoder::{decode_bitmap_scaled, decode_image},
    image_resampler::resample_premultiplied,
    webp_writer::encode_webp_lossless,
  };

  fn target(width: u32, height: u32) -> DecodeTarget {
    DecodeTarget {
      width,
      height,
      algorithm: ImageScalingAlgorithm::Auto,
    }
  }

  fn encode_test_webp(width: u32, height: u32) -> Vec<u8> {
    let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
    for y in 0..height {
      for x in 0..width {
        rgba.extend_from_slice(&[(x * 6) as u8, (y * 8) as u8, ((x + y) * 3) as u8, 255]);
      }
    }

    encode_webp_lossless(&rgba, (width, height), false).unwrap()
  }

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

  /// An animation on a 4×4 canvas whose one frame claims to fill it with `picture`.
  fn animated_with(picture: &[u8]) -> Vec<u8> {
    let mut bytes = animated_head(0);

    bytes.extend_from_slice(b"ANIM");
    bytes.extend_from_slice(&6_u32.to_le_bytes());
    bytes.extend_from_slice(&[0; 6]);
    bytes.extend_from_slice(b"ANMF");
    bytes.extend_from_slice(&(picture.len() as u32 + 16).to_le_bytes());
    bytes.extend_from_slice(&[0, 0, 0, 0, 0, 0, 3, 0, 0, 3, 0, 0, 100, 0, 0, 0b10]);
    bytes.extend_from_slice(picture);

    let riff_size = bytes.len() as u32 - 8;
    bytes[4..8].copy_from_slice(&riff_size.to_le_bytes());
    bytes
  }

  #[test]
  fn a_frame_alone_keeps_to_the_limits_and_its_claimed_size() {
    // The picture follows the 12-byte RIFF header.
    let fitting = animated_with(&encode_test_webp(4, 4)[12..]);
    let larger = animated_with(&encode_test_webp(1024, 1024)[12..]);
    let limits = ImageLimits::default();
    let tight = ImageLimits {
      max_pixels: 15,
      ..limits
    };

    assert!(decode_webp_frame_alone(&fitting, limits, 0, None).is_some());
    assert!(decode_webp_frame_alone(&fitting, tight, 0, None).is_none());
    assert!(webp_frame_infos(&fitting, tight).is_err());
    assert!(decode_webp_frame_alone(&larger, limits, 0, None).is_none());
    assert!(decode_webp_frames(&larger, limits, 0, None, None, &mut |_| {}).is_err());
  }

  #[test]
  fn an_animation_cut_short_is_truncated() {
    let failure = |bytes: &[u8]| {
      decode_webp_frames(bytes, ImageLimits::default(), 0, None, None, &mut |_| {})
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

  #[test]
  fn webp_scaled_decode_approximates_full_decode() {
    let bytes = encode_test_webp(40, 30);
    let scaled = decode_bitmap_scaled(&bytes, target(13, 9)).unwrap();
    assert_eq!((scaled.width(), scaled.height()), (13, 9));

    let full = decode_image(&bytes).unwrap();
    let resized =
      resample_premultiplied(full.data(), (40, 30), (13, 9), ImageScalingAlgorithm::Auto).unwrap();
    assert!(
      scaled
        .data()
        .iter()
        .zip(resized.data())
        .all(|(a, b)| a.abs_diff(*b) <= 16)
    );
  }

  #[test]
  fn webp_scaled_decode_skips_upscale() {
    let bytes = encode_test_webp(40, 30);
    let unscaled = decode_bitmap_scaled(&bytes, target(80, 60)).unwrap();
    assert_eq!((unscaled.width(), unscaled.height()), (40, 30));
    assert_eq!(unscaled.data(), decode_image(&bytes).unwrap().data());
  }
}
