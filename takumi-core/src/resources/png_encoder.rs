//! PNG image data with one filter policy for all frames.

mod deflate;
mod scanline;

use std::io::{self, Write};

use png::{
  BitDepth, EncodingError, Filter, Writer,
  chunk::{ChunkType, IDAT, IEND, IHDR, PLTE, fdAT, tRNS},
};
use zlib_rs::crc32::crc32;

pub use self::scanline::Pixels;
use self::{
  deflate::{Search, compress},
  scanline::Scanlines,
};
use crate::resources::image_decoder::PNG_SIGNATURE;

/// The scanline filter chosen on the first frame of an image.
#[derive(Clone, Copy)]
pub struct PngEncoding {
  filter: Filter,
  search: Search,
}

impl PngEncoding {
  /// Uses unfiltered indices for palette images and samples row pairs for RGB and RGBA.
  pub fn for_pixels(pixels: Pixels<'_>) -> Self {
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

    if pixels.0.bytes_per_pixel() == 1 {
      return Self {
        filter: Filter::NoFilter,
        search: Search::Full,
      };
    }

    let mut sample = Vec::new();
    let rows = pixels.0.sample(&mut sample);
    let mut bytes = Vec::new();
    let [sparse, short] = prices(
      rows,
      &mut bytes,
      Filter::Adaptive,
      [Search::Sparse, Search::ShortChain],
    );

    // Above one byte per pixel even with a chain, filtered rows have little repetition.
    if short.0 * rows.bytes_per_pixel() as u64 > bytes.len() as u64 {
      return if sparse.0 < short.0 {
        sparse.1
      } else {
        short.1
      };
    }

    let [filtered] = prices(rows, &mut bytes, Filter::Adaptive, [Search::Full]);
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
    let smallest = sparse.0.min(greedy.0).min(short.0).min(full.0);
    // Fastest first.
    for (size, encoding) in [sparse, greedy, short] {
      if smallest * 100 > size * 99 {
        return encoding;
      }
    }

    full.1
  }

  /// Writes `pixels` as image data in this encoding, as [`write_image_data`] does.
  #[deprecated(note = "write `encode`'s stream with `PngWriter`")]
  #[allow(deprecated)]
  pub fn write<W: Write>(
    self,
    writer: &mut Writer<W>,
    pixels: Pixels<'_>,
    sequence: Option<&mut u32>,
  ) -> Result<(), EncodingError> {
    write_image_data(writer, &self.encode(pixels)?, sequence)
  }

  /// The image data of `pixels` in this encoding, a zlib stream for
  /// [`PngWriter::image_data`].
  #[inline]
  pub fn encode(self, pixels: Pixels<'_>) -> io::Result<Vec<u8>> {
    Ok(self.compressed(pixels))
  }

  fn compressed(self, pixels: Pixels<'_>) -> Vec<u8> {
    let rows = pixels.0;
    let scanlines = Scanlines::new(rows, matches!(self.filter, Filter::Adaptive));
    if rows.rows() * scanlines.len() > deflate::SEGMENT_BYTES {
      return deflate::segmented(&scanlines, rows.rows(), rows.bytes_per_pixel(), self.search);
    }
    let mut bytes = Vec::with_capacity(rows.rows() * scanlines.len());
    scanlines.append(0..rows.rows(), &mut bytes);
    compress(&bytes, scanlines.len(), rows.bytes_per_pixel(), self.search)
  }
}

/// Longest chunk payload PNG allows.
const MAX_CHUNK_LEN: usize = i32::MAX as usize;

/// Writes a PNG file chunk by chunk.
///
/// `png`'s own writer can compress a color profile, which links a second DEFLATE encoder.
pub struct PngWriter<W>(W);

impl<W: Write> PngWriter<W> {
  /// Starts a file of `width` by `height` pixels of the color type of `pixels`.
  pub fn new(mut destination: W, width: u32, height: u32, pixels: Pixels<'_>) -> io::Result<Self> {
    destination.write_all(&PNG_SIGNATURE)?;

    let mut header = [0; 13];
    header[..4].copy_from_slice(&width.to_be_bytes());
    header[4..8].copy_from_slice(&height.to_be_bytes());
    header[8] = BitDepth::Eight as u8;
    header[9] = pixels.color_type() as u8;

    let mut writer = Self(destination);
    writer.chunk(IHDR, &header)?;
    Ok(writer)
  }

  /// Writes the RGB `colors` of a palette, and the alpha of its first ones.
  pub fn palette(&mut self, colors: &[u8], alphas: Option<&[u8]>) -> io::Result<()> {
    self.chunk(PLTE, colors)?;
    alphas.map_or(Ok(()), |alphas| self.chunk(tRNS, alphas))
  }

  /// Writes one chunk.
  pub fn chunk(&mut self, name: ChunkType, data: &[u8]) -> io::Result<()> {
    self.prefixed_chunk(name, &[], data)
  }

  /// Writes a zlib `stream` as image data: `IDAT` chunks, or with `sequence`, an animation frame's
  /// `fdAT` chunks, each leading with the next sequence number.
  pub fn image_data(&mut self, stream: &[u8], sequence: Option<&mut u32>) -> io::Result<()> {
    let Some(sequence) = sequence else {
      return stream
        .chunks(MAX_CHUNK_LEN)
        .try_for_each(|data| self.chunk(IDAT, data));
    };

    for data in stream.chunks(MAX_CHUNK_LEN - 4) {
      self.prefixed_chunk(fdAT, &sequence.to_be_bytes(), data)?;
      *sequence += 1;
    }
    Ok(())
  }

  /// Ends the file.
  pub fn finish(mut self) -> io::Result<()> {
    self.chunk(IEND, &[])?;
    self.0.flush()
  }

  fn prefixed_chunk(&mut self, name: ChunkType, prefix: &[u8], data: &[u8]) -> io::Result<()> {
    let length = (prefix.len() + data.len()) as u32;
    let crc = crc32(crc32(crc32(0, &name.0), prefix), data);

    self.0.write_all(&length.to_be_bytes())?;
    self.0.write_all(&name.0)?;
    self.0.write_all(prefix)?;
    self.0.write_all(data)?;
    self.0.write_all(&crc.to_be_bytes())
  }
}

/// Writes a zlib `stream` as image data, as [`PngWriter::image_data`] does.
#[deprecated(note = "use `PngWriter::image_data`")]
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

  use png::{
    ColorType, Decoder, Encoder, Filter,
    chunk::{IDAT, fdAT},
  };
  #[cfg(feature = "rayon")]
  use rayon::ThreadPoolBuilder;
  use zlib_rs::{InflateConfig, ReturnCode, decompress_slice};

  use super::{Pixels, PngEncoding, PngWriter, Scanlines, Search};
  use crate::resources::image_buffer::ImageBuffer;

  #[cfg(feature = "rayon")]
  #[test]
  fn writer_matches_the_png_crate() {
    let indices = [0, 1, 1, 0, 2, 1];
    let (colors, alphas) = ([255, 0, 0, 0, 255, 0, 0, 0, 255], [255, 128]);
    let pixels = Pixels::indexed(&indices, 3).unwrap();
    let stream = PngEncoding::for_pixels(pixels).encode(pixels).unwrap();

    let mut expected = Vec::new();
    let mut encoder = Encoder::new(&mut expected, 3, 2);
    encoder.set_color(pixels.color_type());
    encoder.set_palette(&colors[..]);
    encoder.set_trns(&alphas[..]);
    let mut writer = encoder.write_header().unwrap();
    writer.write_chunk(IDAT, &stream).unwrap();
    writer
      .write_chunk(fdAT, &[&[0, 0, 0, 7], &stream[..]].concat())
      .unwrap();
    writer.finish().unwrap();

    let mut written = Vec::new();
    let mut sequence = 7;
    let mut writer = PngWriter::new(&mut written, 3, 2, pixels).unwrap();
    writer.palette(&colors, Some(&alphas)).unwrap();
    writer.image_data(&stream, None).unwrap();
    writer.image_data(&stream, Some(&mut sequence)).unwrap();
    writer.finish().unwrap();

    assert_eq!(written, expected);
    assert_eq!(sequence, 8);
  }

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
    let stream = encode(1);
    assert_eq!(stream, encode(4));
    let mut expected = Vec::new();
    Scanlines::new(pixels.0, true).append(0..2049, &mut expected);
    let mut raw = vec![0; expected.len()];
    let (decoded, status) = decompress_slice(&mut raw, &stream, InflateConfig::default());
    assert_eq!(status, ReturnCode::Ok);
    assert!(decoded == expected);
  }

  #[test]
  fn dictionary_is_not_part_of_the_scanlines() {
    for width in [31, 32767, 32768, 65536] {
      let height = (super::deflate::SEGMENT_BYTES / (width + 1)) + 1;
      let indices: Vec<u8> = (0..width * height).map(|i| (i % width) as u8).collect();
      let pixels = Pixels::indexed(&indices, width).unwrap();
      let mut expected = Vec::new();
      Scanlines::new(pixels.0, false).append(0..height, &mut expected);
      for search in [
        Search::Full,
        Search::Sparse,
        Search::Greedy,
        Search::ShortChain,
      ] {
        let stream = PngEncoding {
          filter: Filter::NoFilter,
          search,
        }
        .compressed(pixels);
        let mut raw = vec![0; expected.len()];
        let (decoded, status) = decompress_slice(&mut raw, &stream, InflateConfig::default());
        assert_eq!(status, ReturnCode::Ok);
        assert_eq!(decoded, expected);
      }
    }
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
