//! PNG image data as takumi writes it, with scanlines filtered as the content calls for and
//! deflated by zlib-rs a segment at a time.

mod scanline;
mod zlib;

use std::io::{self, Write};

use png::{
  EncodingError, Filter, Writer,
  chunk::{IDAT, fdAT},
};

pub use self::scanline::Pixels;
use self::{scanline::Scanlines, zlib::compress_segmented};

/// The zlib level, scanline filter, and segments an image's data deflates with, chosen once and
/// reused for every frame of an animation.
#[derive(Clone, Copy)]
pub struct PngEncoding {
  level: u8,
  filter: Filter,
  /// Segments the image data deflates in at once.
  segments: usize,
}

/// Flat art deflates best unfiltered, where long runs repeat across rows.
const FLAT_PNG: PngEncoding = PngEncoding {
  level: 7,
  filter: Filter::NoFilter,
  segments: 1,
};

/// Photographs deflate best filtered, and level 3 already captures most of it.
const PHOTO_PNG: PngEncoding = PngEncoding {
  level: 3,
  filter: Filter::Adaptive,
  segments: 1,
};

/// Compressed bytes each segment should come to, so the block header and flush a segment adds stay
/// a small share of it.
const SEGMENT_OUTPUT: usize = 2048;

/// Most segments an image splits into. It does not follow the machine's cores, so every machine
/// writes the same bytes.
const MAX_SEGMENTS: usize = 8;

/// Rows between the ones a [`PngEncoding`] samples.
const ROW_STRIDE: usize = 32;

impl PngEncoding {
  /// The encoding that suits `pixels`: flat art's for palette indices, and for RGBA whichever of
  /// flat art's and a photograph's makes a 1-in-32 row sample smaller.
  pub fn for_pixels(pixels: Pixels<'_>) -> Self {
    let Some(sample) = pixels.sample() else {
      return FLAT_PNG;
    };
    let size = |encoding: Self| encoding.encode(sample).ok().map(|stream| stream.len());
    if sample.color_type() == png::ColorType::Indexed {
      return size(FLAT_PNG).map_or(FLAT_PNG, |len| FLAT_PNG.with_segments(len));
    }
    #[cfg(feature = "rayon")]
    let lengths = rayon::join(|| size(FLAT_PNG), || size(PHOTO_PNG));
    #[cfg(not(feature = "rayon"))]
    let lengths = (size(FLAT_PNG), size(PHOTO_PNG));
    match lengths {
      (Some(flat), Some(photo)) if photo < flat => PHOTO_PNG.with_segments(photo),
      (Some(flat), _) => FLAT_PNG.with_segments(flat),
      _ => FLAT_PNG,
    }
  }

  /// Writes `pixels` as image data in this encoding, as [`write_image_data`] does.
  pub fn write<W: Write>(
    self,
    writer: &mut Writer<W>,
    pixels: Pixels<'_>,
    sequence: Option<&mut u32>,
  ) -> Result<(), EncodingError> {
    write_image_data(writer, &self.encode(pixels)?, sequence)
  }

  /// This encoding in the segments a 1-in-32 row sample deflating to `sample` bytes calls for.
  fn with_segments(self, sample: usize) -> Self {
    PngEncoding {
      segments: (sample * ROW_STRIDE / SEGMENT_OUTPUT).clamp(1, MAX_SEGMENTS),
      ..self
    }
  }

  /// The zlib stream `pixels` deflate to under this encoding, in its segments at once.
  #[inline]
  #[optimize(speed)]
  pub fn encode(self, pixels: Pixels<'_>) -> io::Result<Vec<u8>> {
    let scanlines = Scanlines::new(pixels, matches!(self.filter, Filter::Adaptive));

    compress_segmented(
      pixels.rows(),
      scanlines.len(),
      u32::from(self.level),
      self.segments,
      |rows, out| scanlines.append(rows, out),
    )
  }
}

/// Longest chunk payload PNG allows.
const MAX_CHUNK_LEN: usize = i32::MAX as usize;

/// Writes a zlib `stream` as image data: `IDAT` chunks, or with `sequence`, an animation frame's
/// `fdAT` chunks, each leading with the next sequence number.
pub fn write_image_data<W: Write>(
  writer: &mut Writer<W>,
  stream: &[u8],
  sequence: Option<&mut u32>,
) -> Result<(), EncodingError> {
  let Some(sequence) = sequence else {
    for chunk in stream.chunks(MAX_CHUNK_LEN) {
      writer.write_chunk(IDAT, chunk)?;
    }
    return Ok(());
  };

  for chunk in stream.chunks(MAX_CHUNK_LEN - 4) {
    let mut frame_data = Vec::with_capacity(4 + chunk.len());

    frame_data.extend_from_slice(&sequence.to_be_bytes());
    frame_data.extend_from_slice(chunk);
    writer.write_chunk(fdAT, &frame_data)?;
    *sequence += 1;
  }
  Ok(())
}

#[cfg(test)]
mod tests {
  use png::Filter;

  use super::{MAX_SEGMENTS, Pixels, PngEncoding};

  fn band(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
    let pixel = &pixel;
    (0..height)
      .flat_map(|y| (0..width).flat_map(move |x| pixel(x, y)))
      .collect()
  }

  #[test]
  fn flat_art_encodes_unfiltered() {
    let rgba = band(256, 64, |x, _| {
      if x < 128 {
        [20, 40, 60, 255]
      } else {
        [200, 40, 60, 255]
      }
    });

    assert!(matches!(
      PngEncoding::for_pixels(Pixels::rgba(&rgba, 256).unwrap()).filter,
      Filter::NoFilter
    ));
  }

  #[test]
  fn small_flat_art_deflates_in_one_segment() {
    let rgba = band(256, 64, |x, _| {
      if x < 128 {
        [20, 40, 60, 255]
      } else {
        [200, 40, 60, 255]
      }
    });

    assert_eq!(
      PngEncoding::for_pixels(Pixels::rgba(&rgba, 256).unwrap()).segments,
      1
    );
  }

  #[test]
  fn detailed_flat_art_deflates_in_segments() {
    // Dark marks scattered over white, like a page of text.
    let rgba = band(1200, 630, |x, y| {
      if ((x / 2).wrapping_mul(2654435761) ^ (y / 3).wrapping_mul(97)) % 7 == 0 {
        [20, 40, 60, 255]
      } else {
        [255, 255, 255, 255]
      }
    });
    let encoding = PngEncoding::for_pixels(Pixels::rgba(&rgba, 1200).unwrap());

    assert!(matches!(encoding.filter, Filter::NoFilter));
    assert_eq!(encoding.segments, MAX_SEGMENTS);
  }

  #[test]
  fn photographic_content_encodes_filtered() {
    let rgba = band(256, 64, |x, y| {
      let noise = (x.wrapping_mul(2654435761) ^ y.wrapping_mul(40503)) as u8;
      [
        (x as u8).wrapping_add(noise / 8),
        (y as u8).wrapping_add(noise / 4),
        noise,
        255,
      ]
    });

    assert!(matches!(
      PngEncoding::for_pixels(Pixels::rgba(&rgba, 256).unwrap()).filter,
      Filter::Adaptive
    ));
  }
}
