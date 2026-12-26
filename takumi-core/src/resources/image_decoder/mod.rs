//! Bitmap decoding behind one format sniff: still images, animation timelines, and scaled decodes
//! that never hold a full-size frame.

#[cfg(not(all(feature = "png", feature = "jpeg", feature = "webp", feature = "gif")))]
use std::io::ErrorKind;
use std::{
  fmt::{self, Display, Formatter},
  iter::from_fn,
};

use thiserror::Error;

use crate::{
  resources::{image_buffer::ImageBuffer, image_resampler::resample_premultiplied},
  style::ImageScalingAlgorithm,
};

#[cfg(feature = "avif")]
mod avif;
#[cfg(any(feature = "png", feature = "gif", feature = "webp"))]
mod frames;
#[cfg(feature = "gif")]
mod gif;
mod jpeg;
mod orientation;
#[cfg(feature = "png")]
mod png;
#[cfg(not(feature = "png"))]
mod png {
  //! Header-only PNG sizing when the decoder is compiled out.

  use super::{DecodeError, DecodeResult, DecodeTarget, header_dimensions};
  use crate::resources::image_buffer::ImageBuffer;

  pub(crate) fn decode_png(_bytes: &[u8]) -> DecodeResult<ImageBuffer> {
    Err(DecodeError::Unsupported)
  }

  pub(super) fn png_dimensions(bytes: &[u8]) -> DecodeResult<(u32, u32)> {
    header_dimensions(bytes)
  }

  pub(super) fn decode_png_scaled(
    _bytes: &[u8],
    _target: DecodeTarget,
  ) -> Option<DecodeResult<ImageBuffer>> {
    None
  }
}
mod webp;

#[cfg(feature = "avif")]
use self::avif::{avif_dimensions, decode_avif};
#[cfg(any(feature = "png", feature = "webp"))]
pub(crate) use self::frames::covers_canvas;
#[cfg(any(feature = "png", feature = "gif", feature = "webp"))]
pub(crate) use self::frames::{
  Dispose, FrameInfo, MAX_ANIMATION_FRAMES, MAX_ANIMATION_TOTAL_PIXELS, needs_previous_frame,
};
#[cfg(feature = "gif")]
pub(crate) use self::gif::{
  decode_gif_frame_alone, decode_gif_frames, gif_dimensions, gif_frame_infos, is_gif,
};
pub use self::orientation::Orientation;
#[cfg(feature = "png")]
pub(crate) use self::png::{
  apng_dimensions, apng_frame_infos, decode_apng_frame_alone, decode_apng_frames, is_apng,
};
#[cfg(feature = "webp")]
pub(crate) use self::webp::{
  decode_webp_frame_alone, decode_webp_frames, is_animated_webp, webp_frame_infos,
};
use self::{
  jpeg::{JPEG_SIGNATURE, decode_jpeg, jpeg_dimensions},
  png::{decode_png_scaled, png_dimensions},
  webp::{decode_webp, decode_webp_scaled},
};
pub(crate) use self::{png::decode_png, webp::webp_dimensions};

pub(super) const PNG_SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];

/// Why decoding image bytes failed.
#[derive(Debug, Error)]
pub(crate) enum DecodeError {
  /// The format's decoder rejected the bytes.
  #[error("{format} decoding failed: {cause}")]
  Format {
    format: &'static str,
    cause: DecodeFailure,
  },
  /// The image is larger than the decode budget.
  #[error("image dimensions {0}x{1} exceed the decode budget")]
  OverBudget(u32, u32),
  /// This build has no decoder for the format.
  #[error("the image format is not supported")]
  Unsupported,
  /// A decoded buffer's size does not match its dimensions.
  #[error("decoded image buffer size did not match dimensions")]
  InvalidBuffer,
}

impl DecodeError {
  /// `format`'s decoder rejected the bytes for `cause`.
  pub(super) fn format(format: DetectedImageFormat, cause: impl Into<DecodeFailure>) -> Self {
    Self::Format {
      format: format.name(),
      cause: cause.into(),
    }
  }

  /// The failure kind, when the error is one.
  pub(crate) fn failure(&self) -> Option<DecodeFailure> {
    match self {
      Self::Format { cause, .. } => Some(*cause),
      Self::OverBudget(..) => Some(DecodeFailure::TooLarge),
      Self::Unsupported => Some(DecodeFailure::Unsupported),
      Self::InvalidBuffer => None,
    }
  }
}

/// Why a format's decoder rejected the bytes, kept to a kind so the decoders' own messages stay out
/// of the binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[non_exhaustive]
#[cfg_attr(not(feature = "jpeg"), allow(dead_code))]
pub enum DecodeFailure {
  /// The data is not a valid image of its format.
  #[error("the data is malformed")]
  Malformed,
  /// The data ends before the image is complete.
  #[error("the data ends early")]
  Truncated,
  /// The image is larger than the decoder accepts.
  #[error("the image is too large")]
  TooLarge,
  /// The image uses a feature the decoder does not support.
  #[error("it uses an unsupported feature")]
  Unsupported,
}

impl DecodeFailure {
  /// This failure, read as truncation when it is only malformed and the data `cut_short` of what
  /// its own length fields declare: a decoder that runs out of a cut-short file reports it as broken.
  #[cfg_attr(not(any(feature = "jpeg", feature = "webp")), allow(dead_code))]
  pub(super) fn or_truncated(self, cut_short: bool) -> Self {
    if self == Self::Malformed && cut_short {
      Self::Truncated
    } else {
      self
    }
  }
}

pub(crate) type DecodeResult<T> = Result<T, DecodeError>;

/// Maximum decoded image edge length.
pub(super) const MAX_IMAGE_DIMENSION: u32 = 8192;

/// Decoded images above this pixel count are rejected (RGBA cost = 4x). 8192 x 8192 — far above any
/// sane OG-image asset, far below OOM territory.
#[cfg(any(feature = "webp", feature = "avif"))]
const MAX_IMAGE_PIXELS: u64 = MAX_IMAGE_DIMENSION as u64 * MAX_IMAGE_DIMENSION as u64;

/// Rejects decoded images whose pixel count exceeds [`MAX_IMAGE_PIXELS`].
#[cfg(feature = "webp")]
pub(super) fn check_pixel_budget(width: u32, height: u32) -> DecodeResult<()> {
  if width as u64 * height as u64 > MAX_IMAGE_PIXELS {
    return Err(DecodeError::OverBudget(width, height));
  }

  Ok(())
}

/// Rejects an image with an edge over [`MAX_IMAGE_DIMENSION`].
pub(super) fn check_dimensions(width: u32, height: u32) -> DecodeResult<()> {
  if width > MAX_IMAGE_DIMENSION || height > MAX_IMAGE_DIMENSION {
    return Err(DecodeError::OverBudget(width, height));
  }

  Ok(())
}

/// The size a decode resamples down to, and how.
#[derive(Clone, Copy)]
pub(crate) struct DecodeTarget {
  pub(crate) width: u32,
  pub(crate) height: u32,
  pub(crate) algorithm: ImageScalingAlgorithm,
}

impl DecodeTarget {
  /// The target covering a `draw_box` for a `native`-sized image: uniform scale, never upscaled.
  pub(crate) fn covering(
    (native_width, native_height): (u32, u32),
    (box_width, box_height): (u32, u32),
    algorithm: ImageScalingAlgorithm,
  ) -> Self {
    let scale = (box_width as f32 / native_width as f32)
      .max(box_height as f32 / native_height as f32)
      .min(1.0);

    Self {
      width: ((native_width as f32 * scale).round() as u32).clamp(1, native_width),
      height: ((native_height as f32 * scale).round() as u32).clamp(1, native_height),
      algorithm,
    }
  }

  /// Whether a `width` by `height` canvas is larger than the target on either axis.
  pub(super) fn shrinks(self, width: u32, height: u32) -> bool {
    self.width < width || self.height < height
  }

  /// Resamples a premultiplied `source`-sized canvas to the target.
  pub(super) fn resample(self, data: &[u8], source: (u32, u32)) -> Option<ImageBuffer> {
    resample_premultiplied(data, source, (self.width, self.height), self.algorithm)
  }
}

/// Resamples a full-canvas buffer down to `target`, or hands it back untouched.
pub(crate) fn fit_to_target(
  buffer: ImageBuffer,
  target: Option<DecodeTarget>,
) -> DecodeResult<ImageBuffer> {
  let Some(target) = target.filter(|target| target.shrinks(buffer.width(), buffer.height())) else {
    return Ok(buffer);
  };

  target
    .resample(buffer.data(), (buffer.width(), buffer.height()))
    .ok_or(DecodeError::InvalidBuffer)
}

/// The bitmap `bytes` hold, turned as their EXIF orientation says.
pub(crate) fn decode_image(bytes: &[u8]) -> DecodeResult<ImageBuffer> {
  Orientation::read(bytes).apply(decode_stored(bytes)?)
}

/// The pixels in the order the file stores them.
fn decode_stored(bytes: &[u8]) -> DecodeResult<ImageBuffer> {
  match detect_image_format(bytes) {
    Some(DetectedImageFormat::Png) => decode_png(bytes),
    Some(DetectedImageFormat::Jpeg) => decode_jpeg(bytes),
    Some(DetectedImageFormat::WebP) => decode_webp(bytes),
    #[cfg(feature = "avif")]
    Some(DetectedImageFormat::Avif) => decode_avif(bytes),
    _ => Err(DecodeError::Unsupported),
  }
}

pub(crate) fn detect_image_format(bytes: &[u8]) -> Option<DetectedImageFormat> {
  if bytes.starts_with(&PNG_SIGNATURE) {
    return Some(DetectedImageFormat::Png);
  }

  if bytes.starts_with(&JPEG_SIGNATURE) {
    return Some(DetectedImageFormat::Jpeg);
  }

  if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
    return Some(DetectedImageFormat::Gif);
  }

  if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
    return Some(DetectedImageFormat::WebP);
  }

  if is_avif(bytes) {
    return Some(DetectedImageFormat::Avif);
  }

  None
}

/// Whether the `ftyp` box names the `avif` brand, first or among the compatible ones.
fn is_avif(bytes: &[u8]) -> bool {
  let Some((&[a, b, c, d, b'f', b't', b'y', b'p'], brands)) = bytes.split_first_chunk() else {
    return false;
  };
  let (length, brands) = match u32::from_be_bytes([a, b, c, d]) {
    // The box reaches to the end of the file.
    0 => (brands.len(), brands),
    // The size follows in eight bytes.
    1 => match brands.split_first_chunk() {
      Some((&size, brands)) => (
        usize::try_from(u64::from_be_bytes(size).saturating_sub(16)).unwrap_or(usize::MAX),
        brands,
      ),
      None => return false,
    },
    size => ((size as usize).saturating_sub(8), brands),
  };
  let (brands, _) = brands[..length.min(brands.len())].as_chunks::<4>();

  // The second word is a version.
  brands
    .iter()
    .enumerate()
    .any(|(index, brand)| index != 1 && brand == b"avif")
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum DetectedImageFormat {
  Png,
  Jpeg,
  Gif,
  WebP,
  Avif,
}

impl DetectedImageFormat {
  /// The format's MIME type.
  pub(crate) fn mime(self) -> &'static str {
    match self {
      Self::Png => "image/png",
      Self::Jpeg => "image/jpeg",
      Self::Gif => "image/gif",
      Self::WebP => "image/webp",
      Self::Avif => "image/avif",
    }
  }

  /// Whether this build has the format's decoder.
  fn is_compiled_in(self) -> bool {
    match self {
      Self::Png => cfg!(feature = "png"),
      Self::Jpeg => cfg!(feature = "jpeg"),
      Self::Gif => cfg!(feature = "gif"),
      Self::WebP => cfg!(feature = "webp"),
      Self::Avif => cfg!(feature = "avif"),
    }
  }

  fn name(self) -> &'static str {
    match self {
      Self::Png => "PNG",
      Self::Jpeg => "JPEG",
      Self::Gif => "GIF",
      Self::WebP => "WebP",
      Self::Avif => "AVIF",
    }
  }
}

impl Display for DetectedImageFormat {
  fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
    f.write_str(self.name())
  }
}

/// Whether this build decodes images of the MIME type `mime`, by the types Blink's
/// `MIMETypeRegistry::IsSupportedImageMIMEType` takes.
pub(crate) fn decodes_mime(mime: &str) -> bool {
  let is = |other: &str| mime.eq_ignore_ascii_case(other);

  if is("image/svg+xml") {
    return cfg!(feature = "svg-sizing");
  }

  [
    DetectedImageFormat::Png,
    DetectedImageFormat::Jpeg,
    DetectedImageFormat::Gif,
    DetectedImageFormat::WebP,
    DetectedImageFormat::Avif,
  ]
  .into_iter()
  .filter(|format| format.is_compiled_in())
  .any(|format| {
    is(format.mime())
      || match format {
        DetectedImageFormat::Png => is("image/apng") || is("image/x-png"),
        DetectedImageFormat::Jpeg => is("image/jpg") || is("image/pjpeg"),
        _ => false,
      }
  })
}

/// Whether these bytes are a format this build has no decoder for.
#[cfg(not(all(feature = "png", feature = "jpeg", feature = "webp", feature = "gif")))]
pub(crate) fn decoder_compiled_out(bytes: &[u8]) -> bool {
  detect_image_format(bytes).is_some_and(|format| !format.is_compiled_in())
}

/// Dimensions from the format header, for a format whose decoder is compiled out.
#[cfg(not(all(feature = "png", feature = "jpeg", feature = "webp", feature = "gif")))]
pub(super) fn header_dimensions(bytes: &[u8]) -> DecodeResult<(u32, u32)> {
  let format = detect_image_format(bytes).ok_or(DecodeError::Unsupported)?;
  let size = imagesize::blob_size(bytes).map_err(|error| {
    let cause = match error {
      imagesize::ImageError::IoError(io) if io.kind() == ErrorKind::UnexpectedEof => {
        DecodeFailure::Truncated
      }
      _ => DecodeFailure::Malformed,
    };

    DecodeError::format(format, cause)
  })?;
  let (width, height) = (size.width as u32, size.height as u32);

  check_dimensions(width, height)?;
  Ok((width, height))
}

/// Dimensions of the oriented bitmap, from the format header; decodes no pixels.
pub(crate) fn bitmap_dimensions(bytes: &[u8]) -> Option<DecodeResult<(u32, u32)>> {
  let dimensions = match detect_image_format(bytes)? {
    DetectedImageFormat::Png => png_dimensions(bytes),
    DetectedImageFormat::Jpeg => jpeg_dimensions(bytes),
    DetectedImageFormat::WebP => webp_dimensions(bytes),
    #[cfg(feature = "avif")]
    DetectedImageFormat::Avif => avif_dimensions(bytes),
    _ => return None,
  };

  // A source that would not decode is rejected before a backend, such as the PDF writer that embeds
  // the encoded bytes, sizes a buffer from its header.
  Some(dimensions.and_then(|(width, height)| {
    check_dimensions(width, height)?;
    Ok(Orientation::read(bytes).orient((width, height)))
  }))
}

/// Decodes bitmap bytes down to `target`, never upscaling.
pub(crate) fn decode_bitmap_scaled(
  bytes: &[u8],
  target: DecodeTarget,
) -> DecodeResult<ImageBuffer> {
  let orientation = Orientation::read(bytes);
  let target = orientation.stored_target(target);
  let stored = decode_png_scaled(bytes, target)
    .or_else(|| decode_webp_scaled(bytes, target))
    .unwrap_or_else(|| fit_to_target(decode_stored(bytes)?, Some(target)));

  orientation.apply(stored?)
}

/// Chunks of a PNG stream, as `(type, data)` pairs.
pub(super) fn png_chunks(bytes: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8], u32)> {
  let mut offset = PNG_SIGNATURE.len();
  from_fn(move || {
    let header: [u8; 8] = bytes.get(offset..offset.checked_add(8)?)?.try_into().ok()?;
    let length = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
    let start = offset + 8;
    let end = start.checked_add(length)?;
    let data = bytes.get(start..end)?;
    let crc: [u8; 4] = bytes.get(end..end.checked_add(4)?)?.try_into().ok()?;
    offset = end + 4;
    Some((
      [header[4], header[5], header[6], header[7]],
      data,
      u32::from_be_bytes(crc),
    ))
  })
}

/// Top-level RIFF chunks of a WebP, as `(id, payload)` pairs.
pub(super) fn webp_chunks(bytes: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
  let mut offset = 12;
  from_fn(move || {
    let header: [u8; 8] = bytes.get(offset..offset + 8)?.try_into().ok()?;
    let size = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
    let start = offset.checked_add(8)?;
    let payload = bytes.get(start..start.checked_add(size)?)?;
    offset = start.checked_add(size)?.checked_add(size & 1)?;
    Some(([header[0], header[1], header[2], header[3]], payload))
  })
}

/// Straight-alpha RGBA `data` of a `width` by `height` image, premultiplied.
#[cfg(any(feature = "png", feature = "webp", feature = "jpeg", feature = "avif"))]
pub(super) fn rgba_buffer(data: Vec<u8>, (width, height): (u32, u32)) -> DecodeResult<ImageBuffer> {
  ImageBuffer::from_rgba_bytes(data, width, height).ok_or(DecodeError::InvalidBuffer)
}

#[cfg(all(test, any(feature = "png", feature = "webp")))]
mod tests {
  use super::*;
  use crate::resources::image::ImageError;

  #[cfg(all(feature = "png", feature = "jpeg"))]
  #[test]
  fn mime_aliases_blink_decodes_are_taken() {
    for mime in ["image/x-png", "image/PJPEG", "image/apng", "image/jpg"] {
      assert!(decodes_mime(mime), "{mime}");
    }
  }

  #[test]
  fn decode_failure_is_reachable_from_the_public_error() {
    let error = ImageError::decode(DecodeError::format(
      DetectedImageFormat::Png,
      DecodeFailure::Truncated,
    ));

    assert_eq!(error.decode_failure(), Some(DecodeFailure::Truncated));
    assert_eq!(ImageError::Unknown.decode_failure(), None);
  }

  /// A PNG whose header claims an edge past the limit, as a fuzzer found, is rejected from its header
  /// alone.
  #[cfg(feature = "png")]
  #[test]
  fn bitmap_dimensions_rejects_a_header_past_the_limit() {
    let png = [
      137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 44, 162, 234, 110, 61, 56,
      2, 8, 6, 0, 0, 0, 243, 76, 34, 254, 0, 0, 0, 8, 73, 68, 65, 84, 120, 156, 3, 0, 0, 0, 0, 1,
      72, 6, 137, 210, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];

    assert!(matches!(
      bitmap_dimensions(&png),
      Some(Err(DecodeError::OverBudget(..)))
    ));
  }

  #[cfg(feature = "webp")]
  #[test]
  fn check_pixel_budget_accepts_budget_edge() {
    assert!(check_pixel_budget(MAX_IMAGE_DIMENSION, MAX_IMAGE_DIMENSION).is_ok());
    assert!(check_pixel_budget(1, 1).is_ok());
  }

  #[cfg(feature = "webp")]
  #[test]
  fn check_pixel_budget_rejects_oversized() {
    assert!(check_pixel_budget(MAX_IMAGE_DIMENSION + 1, MAX_IMAGE_DIMENSION + 1).is_err());
    assert!(check_pixel_budget(100_000, 100_000).is_err());
  }

  #[cfg(feature = "png")]
  #[test]
  fn decode_png_accepts_small_valid_image() {
    let bytes = include_bytes!("../../../../assets/images/yeecord.png");
    decode_image(bytes).expect("small PNG decodes within budget");
  }
}
