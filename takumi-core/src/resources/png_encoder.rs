//! PNG image data with one filter policy for all frames.

mod deflate;
mod scanline;

use std::io::{self, Write};

use png::{
  EncodingError, Filter, Writer,
  chunk::{IDAT, fdAT},
};

pub use self::scanline::Pixels;
use self::{
  deflate::{Search, compress},
  scanline::Scanlines,
};

/// The scanline filter chosen on the first frame of an image.
#[derive(Clone, Copy)]
pub struct PngEncoding {
  filter: Filter,
  search: Search,
}

impl PngEncoding {
  /// Compare the actual zlib streams for full-width pairs of rows spread across the image.
  pub fn for_pixels(pixels: Pixels<'_>) -> Self {
    const MIN_SAVING_PERCENT: u64 = 1;

    fn prices<const N: usize>(
      rows: scanline::Rows<'_>,
      bytes: &mut Vec<u8>,
      filter: Filter,
      searches: [Search; N],
    ) -> [(u64, PngEncoding); N] {
      let lines = Scanlines::new(rows, filter == Filter::Adaptive);
      bytes.clear();
      lines.append(0..rows.rows(), bytes);
      searches.map(|search| {
        let size = compress(bytes, lines.len(), rows.bytes_per_pixel(), search).len() as u64;
        (size, PngEncoding { filter, search })
      })
    }

    let mut sample = Vec::new();
    let rows = pixels.0.sample(&mut sample);
    let mut bytes = Vec::new();
    let [sparse, narrow, filtered] = prices(
      rows,
      &mut bytes,
      Filter::Adaptive,
      [Search::Sparse, Search::Narrow, Search::Full],
    );
    let [greedy, plain] = prices(
      rows,
      &mut bytes,
      Filter::NoFilter,
      [Search::Greedy, Search::Full],
    );
    let full = if plain.0 <= filtered.0 {
      plain
    } else {
      filtered
    };
    // Compare each search in order of measured time per byte. A slower search
    // must save at least MIN_SAVING_PERCENT over every faster alternative.
    let candidates = [sparse, greedy, narrow];
    let smallest = sparse.0.min(greedy.0).min(narrow.0).min(full.0);
    for (size, encoding) in candidates {
      if size == smallest || smallest * 100 > size * (100 - MIN_SAVING_PERCENT) {
        return encoding;
      }
    }
    full.1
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

  /// The image data of `pixels` in this encoding, a zlib stream for [`write_image_data`].
  #[inline]
  pub fn encode(self, pixels: Pixels<'_>) -> io::Result<Vec<u8>> {
    Ok(self.compressed(pixels))
  }

  fn compressed(self, pixels: Pixels<'_>) -> Vec<u8> {
    let rows = pixels.0;
    let scanlines = Scanlines::new(rows, matches!(self.filter, Filter::Adaptive));
    if rows.rows() * scanlines.len() >= 8 * deflate::SEGMENT_BYTES {
      return deflate::segmented(&scanlines, rows.rows(), rows.bytes_per_pixel(), self.search);
    }
    let mut bytes = Vec::with_capacity(rows.rows() * scanlines.len());
    scanlines.append(0..rows.rows(), &mut bytes);
    compress(&bytes, scanlines.len(), rows.bytes_per_pixel(), self.search)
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
  use std::io::Cursor;

  use png::{ColorType, Decoder, Filter};
  #[cfg(feature = "rayon")]
  use rayon::ThreadPoolBuilder;
  use zlib_rs::{InflateConfig, ReturnCode, decompress_slice};

  use super::{Pixels, PngEncoding, Scanlines, Search};
  use crate::resources::image_buffer::ImageBuffer;

  #[cfg(feature = "rayon")]
  #[test]
  fn parallel_segments_keep_the_previous_row_and_one_checksum() {
    let rgba = band(1024, 2049, |x, y| [x as u8, (y / 4) as u8, 123, 255]);
    let pixels = Pixels::rgba(&rgba, 1024).unwrap();
    let encoding = PngEncoding {
      filter: Filter::Adaptive,
      search: Search::Greedy,
    };
    let encode = |threads| {
      ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()
        .unwrap()
        .install(|| encoding.encode(pixels).unwrap())
    };
    let stream = encode(2);
    assert_eq!(stream, encode(4));
    let mut expected = Vec::new();
    Scanlines::new(pixels.0, true).append(0..2049, &mut expected);
    let mut raw = vec![0; expected.len()];
    let (decoded, status) = decompress_slice(&mut raw, &stream, InflateConfig::default());
    assert_eq!(status, ReturnCode::Ok);
    assert!(decoded == expected);
  }

  #[test]
  fn opaque_buffers_drop_only_the_alpha_channel() {
    let mut buffer =
      ImageBuffer::from_rgba_bytes(vec![1, 2, 3, 255, 255, 0, 0, 255], 2, 1).unwrap();
    for (alpha, color, expected) in [
      (255, ColorType::Rgb, &[1, 2, 3, 255, 0, 0][..]),
      (128, ColorType::Rgba, &[1, 2, 3, 255, 255, 0, 0, 128][..]),
    ] {
      buffer.data_mut()[4..].copy_from_slice(&[alpha, 0, 0, alpha]);
      let png = buffer.encode_png().unwrap();
      let mut reader = Decoder::new(Cursor::new(png)).read_info().unwrap();
      assert_eq!(reader.info().color_type, color);
      let mut decoded = [0; 8];
      let frame = reader.next_frame(&mut decoded).unwrap();
      assert_eq!(&decoded[..frame.buffer_size()], expected);
    }
  }

  #[test]
  fn noisy_rgb_round_trips_across_blocks() {
    let mut seed = 17_u32;
    let rgba: Vec<u8> = (0..45 * 159 * 4)
      .map(|_| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 24) as u8
      })
      .collect();
    let pixels = Pixels::rgb(&rgba, 45).unwrap();
    let encoding = PngEncoding::for_pixels(pixels);
    let stream = encoding.encode(pixels).unwrap();
    let mut expected = Vec::new();
    Scanlines::new(pixels.0, matches!(encoding.filter, Filter::Adaptive))
      .append(0..159, &mut expected);
    let mut raw = vec![0; 159 * (1 + 45 * 3)];
    let (decoded, status) = decompress_slice(&mut raw, &stream, InflateConfig::default());
    assert_eq!(status, ReturnCode::Ok);
    assert_eq!(decoded, expected);
  }

  fn band(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
    let pixel = &pixel;
    (0..height)
      .flat_map(|y| (0..width).flat_map(move |x| pixel(x, y)))
      .collect()
  }

  #[test]
  fn repeated_flat_rows_cost_no_more_than_unfiltered_rows() {
    let rgba = band(256, 64, |x, _| {
      if x < 128 {
        [20, 40, 60, 255]
      } else {
        [200, 40, 60, 255]
      }
    });

    let pixels = Pixels::rgba(&rgba, 256).unwrap();
    let plain = PngEncoding {
      filter: Filter::NoFilter,
      search: Search::Greedy,
    };
    assert!(
      PngEncoding::for_pixels(pixels).compressed(pixels).len() <= plain.compressed(pixels).len()
    );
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
