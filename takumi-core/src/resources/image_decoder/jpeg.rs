//! JPEG stills, or header-only sizing when the decoder is compiled out.

use super::DecodeResult;
#[cfg(feature = "jpeg")]
use super::{DecodeError, DecodeFailure, DetectedImageFormat, check_dimensions, rgba_buffer};
#[cfg(not(feature = "jpeg"))]
use super::{DecodeError, header_dimensions};
use crate::resources::image_buffer::ImageBuffer;
#[cfg(feature = "jpeg")]
use crate::resources::jpeg_reader::JpegReader;

pub(super) const JPEG_SIGNATURE: [u8; 3] = [0xFF, 0xD8, 0xFF];

#[cfg(feature = "jpeg")]
fn jpeg_decode_error(cause: DecodeFailure) -> DecodeError {
  DecodeError::format(DetectedImageFormat::Jpeg, cause)
}

/// A reader of a JPEG that fits the decode budget.
#[cfg(feature = "jpeg")]
fn open(bytes: &[u8]) -> DecodeResult<JpegReader<'_>> {
  let reader = JpegReader::new(bytes).map_err(jpeg_decode_error)?;

  check_dimensions(reader.width, reader.height)?;
  Ok(reader)
}

#[cfg(feature = "jpeg")]
pub(super) fn decode_jpeg(bytes: &[u8]) -> DecodeResult<ImageBuffer> {
  let reader = open(bytes)?;
  let size = (reader.width, reader.height);

  rgba_buffer(reader.read_rgba().map_err(jpeg_decode_error)?, size)
}

#[cfg(not(feature = "jpeg"))]
pub(super) fn decode_jpeg(_bytes: &[u8]) -> DecodeResult<ImageBuffer> {
  Err(DecodeError::Unsupported)
}

#[cfg(feature = "jpeg")]
pub(super) fn jpeg_dimensions(bytes: &[u8]) -> DecodeResult<(u32, u32)> {
  let reader = open(bytes)?;

  Ok((reader.width, reader.height))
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

  /// A JPEG cut inside the length or the data of an `APP1` or `APP13` segment.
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
  fn a_complete_but_broken_segment_stays_malformed() {
    let mut broken = CHECKER.to_vec();

    broken[22..24].copy_from_slice(&[0, 1]);
    assert_eq!(failure(&broken), Some(DecodeFailure::Malformed));
  }
}
