//! Bitmap decoding behind one format sniff: still images, animation timelines, and scaled decodes
//! that never hold a full-size frame.

use std::{
  fmt::{self, Display, Formatter},
  iter::from_fn,
  sync::Arc,
};

use thiserror::Error;

use crate::resources::{
  cache::{Cache, SizedKey},
  image::{ImageError, ImageLimits, within_raster_pixel_budget},
};
use crate::{
  content_key::ContentKey,
  resources::{image_buffer::ImageBuffer, image_resampler::resample_premultiplied},
  style::ImageScalingAlgorithm,
};

#[cfg(any(feature = "png", feature = "gif", feature = "webp-reader"))]
mod canvas;
#[cfg(any(feature = "png", feature = "gif", feature = "webp"))]
mod frames;
#[cfg(feature = "gif")]
mod gif;
#[cfg(feature = "jpeg")]
mod jpeg;
mod orientation;
#[cfg(feature = "png")]
mod png;
#[cfg(any(feature = "png", feature = "gif", feature = "webp"))]
mod replay;
mod webp;

#[cfg(any(feature = "png", feature = "gif", feature = "webp-reader"))]
pub(crate) use self::canvas::Canvas;
#[cfg(feature = "png")]
pub(crate) use self::frames::covers_canvas;
#[cfg(any(feature = "png", feature = "gif", feature = "webp"))]
pub(crate) use self::frames::{Dispose, FrameInfo, needs_previous_frame};
#[cfg(all(feature = "gif", feature = "svg"))]
pub(crate) use self::gif::gif_dimensions;
#[cfg(feature = "gif")]
pub(crate) use self::gif::{
  GifFrames, decode_gif_frame_alone, gif_first_frame_size, gif_frame_infos, is_gif,
};
pub use self::orientation::Orientation;
#[cfg(feature = "png")]
pub(crate) use self::png::{ApngFrames, apng_frame_infos, decode_apng_frame_alone, is_apng};
#[cfg(any(feature = "png", feature = "gif", feature = "webp"))]
pub(crate) use self::replay::{FrameStream, Replays};
#[cfg(feature = "webp")]
pub(crate) use self::webp::{
  WebpFrames, decode_webp_frame_alone, is_animated_webp, webp_frame_infos,
};
#[cfg(feature = "png")]
pub(crate) use png::{decode_png, decode_png_level};
use webp::webp_dimensions;

pub(super) const PNG_SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];

/// Why decoding image bytes failed.
#[derive(Debug, Clone, Error)]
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
  /// The image has no width or no height.
  #[error("image dimensions {0}x{1} hold no pixels")]
  Empty(u32, u32),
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
      Self::Empty(..) => Some(DecodeFailure::Malformed),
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
  #[cfg(feature = "webp")]
  pub(super) fn or_truncated(self, cut_short: bool) -> Self {
    if self == Self::Malformed && cut_short {
      Self::Truncated
    } else {
      self
    }
  }
}

pub(crate) type DecodeResult<T> = Result<T, DecodeError>;

const DEFAULT_IMAGE_DIMENSION: u32 = 8192;

/// The longest edge of a picture in a WebP file. An extended header can declare a longer canvas.
/// <https://developers.google.com/speed/webp/docs/riff_container>
#[cfg(feature = "webp")]
const MAX_WEBP_EDGE: u32 = 1 << 14;

/// Rejects decoded images with more pixels than a raster may hold or an edge over
/// [`MAX_WEBP_EDGE`].
#[cfg(feature = "webp")]
pub(super) fn check_pixel_budget(width: u32, height: u32) -> DecodeResult<()> {
  if width.max(height) > MAX_WEBP_EDGE || !within_raster_pixel_budget(width, height) {
    return Err(DecodeError::OverBudget(width, height));
  }

  Ok(())
}

/// The raster allocation bound applies even when an image's edge limit is raised.
pub(super) fn check_dimensions(width: u32, height: u32) -> DecodeResult<()> {
  check_canvas(width, height)?;
  if !within_raster_pixel_budget(width, height) {
    return Err(DecodeError::OverBudget(width, height));
  }
  Ok(())
}

fn check_canvas(width: u32, height: u32) -> DecodeResult<()> {
  if width == 0 || height == 0 {
    return Err(DecodeError::Empty(width, height));
  }
  Ok(())
}

impl ImageLimits {
  pub(crate) fn check(self, width: u32, height: u32) -> DecodeResult<()> {
    check_canvas(width, height)?;
    self.check_frame(width, height)
  }

  fn check_frame(self, width: u32, height: u32) -> DecodeResult<()> {
    if !within_raster_pixel_budget(width, height)
      || width.max(height) > self.max_dimension.unwrap_or(DEFAULT_IMAGE_DIMENSION)
      || u64::from(width) * u64::from(height) > self.max_pixels
    {
      return Err(DecodeError::OverBudget(width, height));
    }
    Ok(())
  }

  /// Checks a PNG, JPEG or WebP canvas, an animated one also against the animation limits.
  fn check_bitmap(self, bytes: &[u8], width: u32, height: u32) -> DecodeResult<()> {
    #[cfg(feature = "png")]
    if is_apng(bytes) {
      return self.frame_count(width, height).map(|_| ());
    }
    #[cfg(feature = "webp")]
    if is_animated_webp(bytes) {
      return self.webp().frame_count(width, height).map(|_| ());
    }
    #[cfg(not(any(feature = "png", feature = "webp")))]
    let _ = bytes;
    self.check(width, height)
  }

  #[cfg(feature = "webp")]
  pub(crate) fn webp(mut self) -> Self {
    self.max_dimension.get_or_insert(MAX_WEBP_EDGE);
    self
  }

  #[cfg(any(feature = "png", feature = "webp"))]
  fn frame_count(self, width: u32, height: u32) -> DecodeResult<usize> {
    self.check(width, height)?;
    let pixels = u64::from(width) * u64::from(height);
    let frames = (self.max_animation_pixels / pixels).min(self.max_animation_frames as u64);
    if frames == 0 {
      return Err(DecodeError::OverBudget(width, height));
    }
    Ok(frames as usize)
  }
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

  /// Keep upright pixels under their draw size. Codecs work in stored coordinates.
  pub(super) fn cached(
    self,
    cache: Option<&Cache>,
    key: Option<ContentKey>,
    index: usize,
    orientation: Orientation,
    decode: impl FnOnce(DecodeTarget) -> Result<ImageBuffer, ImageError>,
  ) -> Result<Arc<ImageBuffer>, ImageError> {
    let load = || {
      let pixels = decode(orientation.stored_target(self))?;
      orientation
        .apply(pixels)
        .map(Arc::new)
        .map_err(ImageError::decode)
    };
    match cache {
      Some(cache) => cache.decoded(
        key,
        SizedKey::new(index, self.width, self.height, self.algorithm),
        load,
      ),
      None => load(),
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

/// Both eager and sized reads use the same decoder and EXIF transform.
#[cfg(any(feature = "svg", all(test, any(feature = "png", feature = "webp"))))]
pub(crate) fn decode_image(bytes: &[u8]) -> DecodeResult<ImageBuffer> {
  Orientation::read(bytes).apply(
    detect_image_format(bytes)
      .ok_or(DecodeError::Unsupported)?
      .decode(bytes, None)?,
  )
}

pub(crate) fn detect_image_format(bytes: &[u8]) -> Option<DetectedImageFormat> {
  if bytes.starts_with(&PNG_SIGNATURE) {
    return Some(DetectedImageFormat::Png);
  }

  if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
    return Some(DetectedImageFormat::Jpeg);
  }

  if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
    return Some(DetectedImageFormat::Gif);
  }

  if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
    return Some(DetectedImageFormat::WebP);
  }

  None
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum DetectedImageFormat {
  Png,
  Jpeg,
  Gif,
  WebP,
}

impl DetectedImageFormat {
  /// The format's MIME type.
  pub(crate) fn mime(self) -> &'static str {
    match self {
      Self::Png => "image/png",
      Self::Jpeg => "image/jpeg",
      Self::Gif => "image/gif",
      Self::WebP => "image/webp",
    }
  }

  /// Whether this build has the format's decoder.
  pub(super) fn is_compiled_in(self) -> bool {
    match self {
      Self::Png => cfg!(feature = "png"),
      Self::Jpeg => cfg!(feature = "jpeg"),
      Self::Gif => cfg!(feature = "gif"),
      Self::WebP => cfg!(feature = "webp"),
    }
  }

  fn name(self) -> &'static str {
    match self {
      Self::Png => "PNG",
      Self::Jpeg => "JPEG",
      Self::Gif => "GIF",
      Self::WebP => "WebP",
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

impl DetectedImageFormat {
  /// The size its header states, for a format whose decoder is compiled out.
  #[cfg(any(test, not(all(feature = "png", feature = "jpeg", feature = "webp"))))]
  pub(super) fn header_dimensions(self, bytes: &[u8]) -> DecodeResult<(u32, u32)> {
    let be16 = |bytes: &[u8]| Some(u32::from(u16::from_be_bytes(*bytes.first_chunk()?)));
    let le16 = |bytes: &[u8]| Some(u32::from(u16::from_le_bytes(*bytes.first_chunk()?)));
    let be32 = |bytes: &[u8]| Some(u32::from_be_bytes(*bytes.first_chunk()?));
    let le32 = |bytes: &[u8]| Some(u32::from_le_bytes(*bytes.first_chunk()?));
    let size = || match self {
      Self::Png => Some((be32(bytes.get(16..)?)?, be32(bytes.get(20..)?)?)),
      Self::Jpeg => {
        let (_, frame) = jpeg_segments(bytes).find(
          |(marker, _)| matches!(marker, 0xC0..=0xCF if !matches!(marker, 0xC4 | 0xC8 | 0xCC)),
        )?;

        Some((be16(frame.get(3..)?)?, be16(frame.get(1..)?)?))
      }
      // The first chunk holds the canvas of an extended file, or the frame of a simple one.
      Self::WebP => {
        let chunk = bytes.get(20..)?;

        match bytes.get(12..16)? {
          b"VP8X" => Some((
            (le32(chunk.get(4..)?)? & 0xFF_FFFF) + 1,
            (le32(chunk.get(6..)?)? >> 8) + 1,
          )),
          b"VP8L" => {
            let bits = le32(chunk.get(1..)?)?;

            Some(((bits & 0x3FFF) + 1, (bits >> 14 & 0x3FFF) + 1))
          }
          b"VP8 " => Some((
            le16(chunk.get(6..)?)? & 0x3FFF,
            le16(chunk.get(8..)?)? & 0x3FFF,
          )),
          _ => None,
        }
      }
      Self::Gif => None,
    };
    let (width, height) =
      size().ok_or_else(|| DecodeError::format(self, DecodeFailure::Malformed))?;

    check_dimensions(width, height)?;
    Ok((width, height))
  }

  pub(super) fn dimensions(self, bytes: &[u8], limits: ImageLimits) -> DecodeResult<(u32, u32)> {
    let (width, height) = match self {
      #[cfg(feature = "png")]
      Self::Png => png::png_dimensions(bytes),
      #[cfg(feature = "jpeg")]
      Self::Jpeg => jpeg::jpeg_dimensions(bytes),
      Self::WebP => webp_dimensions(bytes),
      Self::Gif => Err(DecodeError::Unsupported),
      #[cfg(not(all(feature = "jpeg", feature = "png")))]
      format => format.header_dimensions(bytes),
    }?;
    limits.check_bitmap(bytes, width, height)?;
    Ok((width, height))
  }

  pub(super) fn decode(
    self,
    bytes: &[u8],
    target: Option<DecodeTarget>,
  ) -> DecodeResult<ImageBuffer> {
    match self {
      #[cfg(feature = "png")]
      Self::Png => decode_png(bytes, target),
      #[cfg(feature = "jpeg")]
      Self::Jpeg => jpeg::decode_to(bytes, target),
      Self::WebP => target
        .and_then(|size| webp::decode_webp_scaled(bytes, size))
        .unwrap_or_else(|| fit_to_target(webp::decode_webp(bytes)?, target)),
      _ => Err(DecodeError::Unsupported),
    }
  }
}

/// The dimensions a backend may use before decoding or embedding the original bytes.
#[cfg(any(feature = "svg", all(test, feature = "png")))]
pub(crate) fn bitmap_dimensions(
  bytes: &[u8],
  limits: ImageLimits,
) -> Option<DecodeResult<(u32, u32)>> {
  let format = detect_image_format(bytes)?;
  if matches!(format, DetectedImageFormat::Gif) {
    return None;
  }
  Some(
    format
      .dimensions(bytes, limits)
      .map(|size| Orientation::read(bytes).orient(size)),
  )
}

#[cfg(all(test, any(feature = "jpeg", feature = "png", feature = "webp")))]
fn decode_bitmap_scaled(bytes: &[u8], target: DecodeTarget) -> DecodeResult<ImageBuffer> {
  let orientation = Orientation::read(bytes);
  orientation.apply(
    detect_image_format(bytes)
      .ok_or(DecodeError::Unsupported)?
      .decode(bytes, Some(orientation.stored_target(target)))?,
  )
}

/// Reads one complete PNG chunk and advances past its checksum.
pub(super) fn next_png_chunk<'a>(bytes: &mut &'a [u8]) -> Option<([u8; 4], &'a [u8], u32)> {
  let (length, rest) = bytes.split_first_chunk()?;
  let (id, rest) = rest.split_first_chunk()?;
  let (data, rest) = rest.split_at_checked(u32::from_be_bytes(*length) as usize)?;
  let (crc, rest) = rest.split_first_chunk()?;
  *bytes = rest;
  Some((*id, data, u32::from_be_bytes(*crc)))
}

/// Segments of a JPEG up to its first scan, as `(marker, payload)` pairs.
pub(super) fn jpeg_segments(bytes: &[u8]) -> impl Iterator<Item = (u8, &[u8])> {
  let mut rest = bytes.get(2..).unwrap_or_default();

  from_fn(move || {
    loop {
      while rest.starts_with(&[0xFF, 0xFF]) {
        rest = &rest[1..];
      }

      let &[0xFF, marker, ref after @ ..] = rest else {
        return None;
      };

      match marker {
        // Start of scan or end of image: the headers are over.
        0xDA | 0xD9 => return None,
        0x01 | 0xD0..=0xD7 => rest = after,
        _ => {
          let length = usize::from(u16::from_be_bytes(*after.first_chunk()?));
          let payload = after.get(2..length)?;

          rest = &after[length..];
          return Some((marker, payload));
        }
      }
    }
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
#[cfg(any(feature = "png", feature = "webp"))]
pub(super) fn rgba_buffer(data: Vec<u8>, (width, height): (u32, u32)) -> DecodeResult<ImageBuffer> {
  ImageBuffer::from_rgba_bytes(data, width, height).ok_or(DecodeError::InvalidBuffer)
}

#[cfg(all(test, any(feature = "png", feature = "webp")))]
mod tests {
  use std::{fs, path::Path};

  use super::*;
  use crate::resources::image::ImageError;

  /// A build without a decoder sizes a file as one with it does.
  #[cfg(all(feature = "png", feature = "jpeg", feature = "webp"))]
  #[test]
  fn a_header_states_the_size_its_decoder_reads() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let (mut png, mut jpeg, mut webp) = (0, 0, 0);

    for folder in ["tests/jpeg", "tests/webp/reference", "../assets/images"] {
      for file in fs::read_dir(root.join(folder)).unwrap() {
        let path = file.unwrap().path();
        let Ok(bytes) = fs::read(&path) else {
          continue;
        };
        let Some(format) = detect_image_format(&bytes) else {
          continue;
        };
        let Ok(size) = format.dimensions(&bytes, ImageLimits::default()) else {
          continue;
        };

        assert_eq!(format.header_dimensions(&bytes).unwrap(), size, "{path:?}");
        assert!(format.header_dimensions(&bytes[..14]).is_err(), "{path:?}");
        *match format {
          DetectedImageFormat::Png => &mut png,
          DetectedImageFormat::Jpeg => &mut jpeg,
          _ => &mut webp,
        } += 1;
      }
    }
    assert!(png > 0 && jpeg > 0 && webp > 0);
  }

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
      bitmap_dimensions(&png, ImageLimits::default()),
      Some(Err(DecodeError::OverBudget(..)))
    ));
  }

  #[cfg(feature = "webp")]
  #[test]
  fn check_pixel_budget_accepts_budget_edge() {
    assert!(check_pixel_budget(DEFAULT_IMAGE_DIMENSION, DEFAULT_IMAGE_DIMENSION).is_ok());
    assert!(check_pixel_budget(1, 1).is_ok());
    assert!(check_pixel_budget(MAX_WEBP_EDGE, 1).is_ok());
  }

  #[cfg(feature = "webp")]
  #[test]
  fn check_pixel_budget_rejects_oversized() {
    assert!(check_pixel_budget(DEFAULT_IMAGE_DIMENSION + 1, DEFAULT_IMAGE_DIMENSION + 1).is_err());
    assert!(check_pixel_budget(100_000, 100_000).is_err());
    assert!(check_pixel_budget(MAX_WEBP_EDGE + 1, 1).is_err());
  }

  #[cfg(feature = "png")]
  #[test]
  fn decode_png_accepts_small_valid_image() {
    let bytes = include_bytes!("../../../../assets/images/yeecord.png");
    decode_image(bytes).expect("small PNG decodes within budget");
  }
}
