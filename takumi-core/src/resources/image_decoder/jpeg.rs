//! JPEG stills through `zune-jpeg`, or header-only sizing when the decoder is compiled out.

#[cfg(feature = "jpeg")]
use zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
#[cfg(feature = "jpeg")]
use zune_jpeg::{JpegDecoder, errors::DecodeErrors};

use super::DecodeResult;
#[cfg(feature = "jpeg")]
use super::{
  DecodeError, DecodeFailure, DetectedImageFormat, MAX_IMAGE_DIMENSION, check_dimensions,
  rgba_buffer,
};
#[cfg(not(feature = "jpeg"))]
use super::{DecodeError, header_dimensions};
use crate::resources::image_buffer::ImageBuffer;

pub(super) const JPEG_SIGNATURE: [u8; 3] = [0xFF, 0xD8, 0xFF];

/// A decoder that writes RGBA straight from any JPEG color space, within the dimension limit.
#[cfg(feature = "jpeg")]
fn decoder(bytes: &[u8]) -> JpegDecoder<ZCursor<&[u8]>> {
  let options = DecoderOptions::default()
    .set_strict_mode(false)
    .set_max_width(MAX_IMAGE_DIMENSION as usize)
    .set_max_height(MAX_IMAGE_DIMENSION as usize)
    .jpeg_set_out_colorspace(ColorSpace::RGBA);

  JpegDecoder::new_with_options(ZCursor::new(bytes), options)
}

/// `zune-jpeg`'s error for `bytes` as a decode error.
#[cfg(feature = "jpeg")]
fn jpeg_error(bytes: &[u8]) -> impl Fn(DecodeErrors) -> DecodeError + '_ {
  move |error| {
    let cause = match error {
      DecodeErrors::Unsupported(_) => DecodeFailure::Unsupported,
      DecodeErrors::LargeDimensions(_) => DecodeFailure::TooLarge,
      DecodeErrors::ExhaustedData | DecodeErrors::IoErrors(_) => DecodeFailure::Truncated,
      _ => DecodeFailure::Malformed,
    };

    DecodeError::format(
      DetectedImageFormat::Jpeg,
      cause.or_truncated(segments_cut_short(bytes)),
    )
  }
}

/// Whether a marker segment before the scan data runs past the end of `bytes`, which a decoder
/// that reads the missing length as zero reports as malformed.
#[cfg(feature = "jpeg")]
fn segments_cut_short(bytes: &[u8]) -> bool {
  let mut position = 2;

  loop {
    while bytes.get(position) == Some(&0xFF) && bytes.get(position + 1) == Some(&0xFF) {
      position += 1;
    }

    let (Some(&0xFF), Some(&marker)) = (bytes.get(position), bytes.get(position + 1)) else {
      return position + 1 >= bytes.len();
    };

    match marker {
      // Start of scan, whose entropy-coded data the decoder's own errors cover, or end of image.
      0xDA | 0xD9 => return false,
      0x01 | 0xD0..=0xD7 => position += 2,
      _ => {
        let Some(&[high, low]) = bytes.get(position + 2..position + 4) else {
          return true;
        };
        let length = usize::from(u16::from_be_bytes([high, low]));

        // A length counts its own two bytes, so a shorter one is broken, not cut short.
        if length < 2 {
          return false;
        }
        if position + 2 + length > bytes.len() {
          return true;
        }
        position += 2 + length;
      }
    }
  }
}

#[cfg(feature = "jpeg")]
pub(super) fn decode_jpeg(bytes: &[u8]) -> DecodeResult<ImageBuffer> {
  let mut decoder = decoder(bytes);
  let pixels = decoder.decode().map_err(jpeg_error(bytes))?;
  let (width, height) = decoder.dimensions().ok_or(DecodeError::InvalidBuffer)?;

  rgba_buffer(pixels, (width as u32, height as u32))
}

#[cfg(not(feature = "jpeg"))]
pub(super) fn decode_jpeg(_bytes: &[u8]) -> DecodeResult<ImageBuffer> {
  Err(DecodeError::Unsupported)
}

#[cfg(feature = "jpeg")]
pub(super) fn jpeg_dimensions(bytes: &[u8]) -> DecodeResult<(u32, u32)> {
  let mut decoder = decoder(bytes);

  decoder.decode_headers().map_err(jpeg_error(bytes))?;

  let (width, height) = decoder.dimensions().ok_or(DecodeError::InvalidBuffer)?;
  let (width, height) = (width as u32, height as u32);

  check_dimensions(width, height)?;
  Ok((width, height))
}

#[cfg(not(feature = "jpeg"))]
pub(super) fn jpeg_dimensions(bytes: &[u8]) -> DecodeResult<(u32, u32)> {
  header_dimensions(bytes)
}

#[cfg(all(test, feature = "jpeg"))]
mod tests {
  use super::*;

  const CHECKER: &[u8] = include_bytes!("../../../../takumi-pdf/tests/images/checker.jpg");

  fn failure(bytes: &[u8]) -> Option<DecodeFailure> {
    decode_jpeg(bytes).err().and_then(|error| error.failure())
  }

  /// A JPEG cut inside an `APP1` or `APP13` length field, which zune reads as a zero length.
  #[test]
  fn a_segment_cut_short_is_truncated() {
    for end in [22, 23, 100, 101] {
      assert_eq!(
        failure(&CHECKER[..end]),
        Some(DecodeFailure::Truncated),
        "cut at {end}"
      );
    }
  }

  #[test]
  fn end_of_image_and_short_lengths_are_not_cut_short() {
    assert!(!segments_cut_short(&[0xFF, 0xD8, 0xFF, 0xD9]));
    assert!(!segments_cut_short(&[0xFF, 0xD8, 0xFF, 0xE1, 0x00, 0x01]));
    assert!(!segments_cut_short(&[0xFF, 0xD8, 0xFF, 0xE1, 0x00, 0x00]));
    assert!(segments_cut_short(&[0xFF, 0xD8, 0xFF, 0xE1, 0x00, 0x10]));
  }

  #[test]
  fn a_complete_but_broken_segment_stays_malformed() {
    let mut broken = CHECKER.to_vec();

    broken[22..24].copy_from_slice(&[0, 1]);
    assert_eq!(failure(&broken), Some(DecodeFailure::Malformed));
    assert!(!segments_cut_short(&broken));
  }
}
