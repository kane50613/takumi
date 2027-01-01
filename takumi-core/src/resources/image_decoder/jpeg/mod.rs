//! JPEG header sizing and reduced-resolution decoding.

#![cfg_attr(not(test), deny(clippy::indexing_slicing, clippy::string_slice))]

mod header;
mod huffman;
mod idct;
mod output;
mod scan;

use self::{
  header::{Frame, Header, Scan, Stop},
  huffman::BitReader,
  output::{into_rgba, into_scaled_rgba},
  scan::Picture,
};
use super::DecodeResult;
use super::{DecodeError, DecodeFailure, DecodeTarget, DetectedImageFormat, check_dimensions};
use crate::bytes::Bytes;
use crate::resources::image_buffer::ImageBuffer;

/// The most scans a picture is read from. Encoders write about ten, and a scan can cover the whole
/// picture in a few bytes.
const MAX_SCANS: usize = 100;

fn jpeg_error(cause: DecodeFailure) -> DecodeError {
  DecodeError::format(DetectedImageFormat::Jpeg, cause)
}

fn frame_size(frame: &Frame) -> DecodeResult<(u32, u32)> {
  let (width, height) = (frame.width as u32, frame.height as u32);

  check_dimensions(width, height)?;
  Ok((width, height))
}

/// Decodes `bytes` as far as they go: once a scan is read, what breaks after it keeps the picture.
pub(super) fn decode_to(bytes: &[u8], target: Option<DecodeTarget>) -> DecodeResult<ImageBuffer> {
  let mut header = Header::default();
  let mut input = Bytes::new(bytes);
  let mut stop = header.read(&mut input).map_err(jpeg_error)?;
  let frame = header
    .frame
    .as_ref()
    .ok_or(jpeg_error(DecodeFailure::Malformed))?;
  frame_size(frame)?;
  let mut reduction = 1;
  if let Some(target) = target {
    while reduction < 8
      && frame.width / (4 * reduction) >= target.width as usize
      && frame.height / (4 * reduction) >= target.height as usize
    {
      reduction *= 2;
    }
  }
  let mut picture = Picture::new(frame, 8 / reduction);
  let required = picture.required_scans(frame, bytes);
  let mut scans = 0;

  while let Stop::Scan(segment) = stop {
    let mut read_scan = || {
      let frame = header.frame.as_ref().ok_or(DecodeFailure::Malformed)?;
      let scan = Scan::parse(frame, segment)?;
      let mut bits = BitReader::new(input);

      header.latch_quant_tables(&scan)?;
      picture.read(&header, &scan, &mut bits, required & (1u128 << scans) != 0)?;
      input = bits.input;
      Ok(())
    };

    match read_scan() {
      Err(cause) if scans == 0 => return Err(jpeg_error(cause)),
      Err(_) => break,
      Ok(()) => scans += 1,
    }
    if scans == MAX_SCANS {
      break;
    }

    match header.read(&mut input) {
      Ok(next) => stop = next,
      Err(_) => break,
    }
  }

  let color = header.color();
  let Some(mut frame) = header.frame.filter(|_| scans > 0) else {
    return Err(jpeg_error(DecodeFailure::Malformed));
  };
  let planes = picture.into_planes(&frame.components);

  frame.width = frame.width.div_ceil(reduction);
  frame.height = frame.height.div_ceil(reduction);
  let (width, height) = (frame.width as u32, frame.height as u32);
  if let Some(target) = target.filter(|target| target.shrinks(width, height)) {
    return into_scaled_rgba(&planes, &frame, color, target).ok_or(DecodeError::InvalidBuffer);
  }
  ImageBuffer::from_premultiplied_rgba(into_rgba(&planes, &frame, color), width, height)
    .ok_or(DecodeError::InvalidBuffer)
}

pub(super) fn jpeg_dimensions(bytes: &[u8]) -> DecodeResult<(u32, u32)> {
  let mut header = Header::default();

  header.read(&mut Bytes::new(bytes)).map_err(jpeg_error)?;
  frame_size(&header.frame.ok_or(jpeg_error(DecodeFailure::Malformed))?)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn skipped_ac_scans_stop_at_the_next_marker_or_eof() {
    let jpeg = include_bytes!("../../../../tests/jpeg/progressive.jpg");
    let target = DecodeTarget {
      width: 2,
      height: 1,
      algorithm: crate::style::ImageScalingAlgorithm::Auto,
    };
    let mut header = Header::default();
    let mut input = Bytes::new(jpeg);
    let mut checked = 0;
    while let Ok(Stop::Scan(segment)) = header.read(&mut input) {
      let pos = jpeg.len() - input.len();
      let scan = Scan::parse(header.frame.as_ref().unwrap(), segment).unwrap();
      if scan.start == 0 {
        continue;
      }
      let before = decode_to(&jpeg[..pos], Some(target)).unwrap();
      let end = jpeg[pos..]
        .windows(2)
        .position(|b| b[0] == 0xff && b[1] != 0)
        .unwrap()
        + pos;
      for cut in pos..=end + 1 {
        let decoded = decode_to(&jpeg[..cut], Some(target)).unwrap();
        assert_eq!(decoded.data(), before.data());
      }
      let mut stuffed = jpeg[..pos].to_vec();
      stuffed.extend([0xff, 0, 0xff, 0xd0, 0xff, 0xff]);
      stuffed.extend_from_slice(&jpeg[end..]);
      assert_eq!(
        decode_to(&stuffed, Some(target)).unwrap().data(),
        decode_to(jpeg, Some(target)).unwrap().data()
      );
      checked += 1;
    }
    assert!(checked > 0);
  }

  #[test]
  fn scaled_scans_agree_after_rotation() {
    for (width, height) in [(5, 8), (2, 4), (1, 2)] {
      let target = DecodeTarget {
        width,
        height,
        algorithm: crate::style::ImageScalingAlgorithm::Auto,
      };
      let decode = |bytes: &[u8]| {
        let exif = b"\xff\xe1\x00\x22Exif\0\0II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
        let oriented = [&bytes[..2], exif, &bytes[2..]].concat();
        let result = super::super::decode_bitmap_scaled(&oriented, target).unwrap();
        assert_eq!((result.width(), result.height()), (width, height));
        result
      };
      let baseline = decode(include_bytes!("../../../../tests/jpeg/420.jpg"));
      let progressive = decode(include_bytes!("../../../../tests/jpeg/progressive.jpg"));
      assert_eq!(baseline.data(), progressive.data());
    }
  }

  const CHECKER: &[u8] = include_bytes!("../../../../../takumi-pdf/tests/images/checker.jpg");

  fn failure(bytes: &[u8]) -> Option<DecodeFailure> {
    decode_to(bytes, None)
      .err()
      .and_then(|error| error.failure())
  }

  /// A JPEG cut inside an `APP1` or `APP13` length field, where the segment's end is unknown.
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
  /// The pixels of each file as libjpeg-turbo's `djpeg` writes them, a header before each.
  #[test]
  fn pixels_match_libjpeg() {
    macro_rules! files {
      ($($name:literal),*) => {
        [$((
          $name,
          include_bytes!(concat!("../../../../tests/jpeg/", $name, ".jpg")).as_slice(),
          include_bytes!(concat!("../../../../tests/jpeg/", $name, ".ppm")).as_slice(),
        )),*]
      };
    }

    for (name, jpeg, expected) in files![
      "444",
      "422",
      "440",
      "420",
      "411",
      "progressive",
      "restart",
      "rgb",
      "gray"
    ] {
      let decoded = decode_to(jpeg, None).unwrap_or_else(|error| panic!("{name}: {error}"));
      let channels = if expected.starts_with(b"P5") { 1 } else { 3 };
      let rgba: Vec<u8> = expected[b"P6\n35 21\n255\n".len()..]
        .chunks_exact(channels)
        .flat_map(|pixel| [pixel[0], pixel[channels / 2], pixel[channels - 1], 255])
        .collect();

      assert_eq!((decoded.width(), decoded.height()), (35, 21), "{name}");
      assert!(decoded.data() == rgba, "{name}");
    }
  }

  #[test]
  fn a_picture_cut_short_keeps_what_it_has() {
    let whole = include_bytes!("../../../../tests/jpeg/444.jpg");
    let expected = decode_to(whole, None).expect("a whole picture");
    let cut = decode_to(&whole[..whole.len() - 60], None).expect("a cut picture");
    let first_rows = 35 * 4 * 8;

    assert_eq!(cut.data()[..first_rows], expected.data()[..first_rows]);
    assert_ne!(cut.data(), expected.data());
  }

  #[test]
  fn scans_past_the_limit_are_left_out() {
    let jpeg = include_bytes!("../../../../tests/jpeg/444.jpg");
    let scan = jpeg
      .windows(2)
      .position(|marker| marker == [0xFF, 0xDA])
      .expect("a scan");
    let (head, scan) = jpeg[..jpeg.len() - 2].split_at(scan);
    // The scan after the last one read would clear the picture.
    let mut blank = scan[..14].to_vec();
    blank.extend([0xFF, 0xD9]);
    let bytes = [head, &scan.repeat(MAX_SCANS), &blank].concat();
    let decoded = decode_to(&bytes, None).expect("many scans");

    assert!(decoded.data() == decode_to(jpeg, None).expect("one scan").data());
  }

  #[test]
  fn a_changed_byte_never_panics() {
    for jpeg in [
      include_bytes!("../../../../tests/jpeg/420.jpg").as_slice(),
      include_bytes!("../../../../tests/jpeg/progressive.jpg"),
      include_bytes!("../../../../tests/jpeg/restart.jpg"),
    ] {
      let mut bytes = jpeg.to_vec();

      for index in 2..bytes.len() {
        for value in [0x00, 0x11, 0x7F, 0xFF] {
          bytes[index] = value;
          // A size of thousands of pixels is valid, and slow here for nothing.
          if jpeg_dimensions(&bytes).is_ok_and(|(width, height)| width.max(height) < 1024) {
            let _ = decode_to(&bytes, None);
          }
        }
        bytes[index] = jpeg[index];
      }
    }
  }
}
