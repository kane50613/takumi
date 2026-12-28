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

/// Decoder options that write `output` pixels, within the dimension limit.
#[cfg(feature = "jpeg")]
fn options(output: ColorSpace) -> DecoderOptions {
  DecoderOptions::default()
    .set_strict_mode(false)
    .set_max_width(MAX_IMAGE_DIMENSION as usize)
    .set_max_height(MAX_IMAGE_DIMENSION as usize)
    .jpeg_set_out_colorspace(output)
}

/// A decoder that writes `output` pixels from `bytes`.
#[cfg(feature = "jpeg")]
fn decoder(bytes: &[u8], output: ColorSpace) -> JpegDecoder<ZCursor<&[u8]>> {
  JpegDecoder::new_with_options(ZCursor::new(bytes), options(output))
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

/// [`decoder`] with the headers read, for a JPEG a browser draws: 8-bit, not lossless, with a size.
#[cfg(feature = "jpeg")]
fn decoder_for(bytes: &[u8], output: ColorSpace) -> DecodeResult<JpegDecoder<ZCursor<&[u8]>>> {
  let mut decoder = decoder(bytes, output);

  decoder.decode_headers().map_err(jpeg_error(bytes))?;
  let info = decoder.info().ok_or(DecodeError::InvalidBuffer)?;

  if info.sof.is_lossless() || info.pixel_density != 8 {
    return Err(DecodeError::format(
      DetectedImageFormat::Jpeg,
      DecodeFailure::Unsupported,
    ));
  }
  check_dimensions(info.width.into(), info.height.into())?;
  Ok(decoder)
}

#[cfg(feature = "jpeg")]
pub(super) fn decode_jpeg(bytes: &[u8]) -> DecodeResult<ImageBuffer> {
  let mut decoder = decoder_for(bytes, ColorSpace::RGBA)?;
  // CMYK and YCCK convert as Blink converts them, the samples read as Adobe's inverted ink.
  // `zune-jpeg` does that into RGB; asked for RGBA, some versions misplace the channels. It takes
  // the output format before it reads the headers, so these read them again.
  let four_components = matches!(
    decoder.input_colorspace(),
    Some(ColorSpace::CMYK | ColorSpace::YCCK)
  );
  if four_components {
    decoder = decoder_for(bytes, ColorSpace::RGB)?;
  }

  let mut pixels = decoder.decode().map_err(jpeg_error(bytes))?;
  if four_components {
    pixels = pixels
      .as_chunks::<3>()
      .0
      .iter()
      .flat_map(|&[red, green, blue]| [red, green, blue, u8::MAX])
      .collect();
  }
  let (width, height) = decoder.dimensions().ok_or(DecodeError::InvalidBuffer)?;

  rgba_buffer(pixels, (width as u32, height as u32))
}

#[cfg(not(feature = "jpeg"))]
pub(super) fn decode_jpeg(_bytes: &[u8]) -> DecodeResult<ImageBuffer> {
  Err(DecodeError::Unsupported)
}

#[cfg(feature = "jpeg")]
pub(super) fn jpeg_dimensions(bytes: &[u8]) -> DecodeResult<(u32, u32)> {
  let decoder = decoder_for(bytes, ColorSpace::RGBA)?;
  let (width, height) = decoder.dimensions().ok_or(DecodeError::InvalidBuffer)?;

  Ok((width as u32, height as u32))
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

  /// `jpeg` with the bytes `offset` past its first `marker` replaced by `bytes`.
  fn patched(jpeg: &[u8], marker: u8, offset: usize, bytes: &[u8]) -> Vec<u8> {
    let mut jpeg = jpeg.to_vec();
    let start = jpeg
      .windows(2)
      .position(|pair| pair == [0xFF, marker])
      .unwrap()
      + offset;

    jpeg[start..start + bytes.len()].copy_from_slice(bytes);
    jpeg
  }

  #[test]
  fn frames_a_browser_does_not_draw_fail_to_load() {
    let without_height = patched(CHECKER, 0xC0, 5, &[0, 0]);
    let twelve_bit = patched(CHECKER, 0xC0, 1, &[0xC1, 0, 17, 12]);
    // A lossless scan names a predictor where a DCT scan starts its band.
    let lossless = patched(&patched(CHECKER, 0xDA, 11, &[1, 0, 0]), 0xC0, 1, &[0xC3]);

    for (jpeg, cause) in [
      (without_height, DecodeFailure::Malformed),
      (twelve_bit, DecodeFailure::Unsupported),
      (lossless, DecodeFailure::Unsupported),
    ] {
      let headers = decoder(&jpeg, ColorSpace::RGBA).decode_headers();

      assert!(headers.is_ok(), "{headers:?}");
      assert_eq!(failure(&jpeg), Some(cause));
      assert!(jpeg_dimensions(&jpeg).is_err());
    }
  }

  #[test]
  fn a_complete_but_broken_segment_stays_malformed() {
    let mut broken = CHECKER.to_vec();

    broken[22..24].copy_from_slice(&[0, 1]);
    assert_eq!(failure(&broken), Some(DecodeFailure::Malformed));
    assert!(!segments_cut_short(&broken));
  }
}
