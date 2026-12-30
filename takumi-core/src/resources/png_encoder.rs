//! PNG image data as takumi writes it, with scanlines filtered as the content calls for and
//! deflated a segment at a time.

mod scanline;
mod zlib;

use std::{io, mem};

pub use self::scanline::Pixels;
use self::{scanline::Scanlines, zlib::compress_segmented};
use crate::resources::{
  deflate::{Search, crc32},
  image_decoder::PNG_SIGNATURE,
  png_reader::ColorType,
};

/// The search for matches, scanline filter, and segments an image's data deflates with, chosen once and
/// reused for every frame of an animation.
#[derive(Clone, Copy)]
pub struct PngEncoding {
  search: Search,
  /// Whether each row takes the filter that suits it, in place of none.
  adaptive: bool,
  /// Segments the image data deflates in at once.
  segments: usize,
}

/// Flat art deflates best unfiltered, where long runs repeat across rows.
const FLAT_PNG: PngEncoding = PngEncoding {
  search: Search {
    good: 4,
    lazy: 258,
    nice: 258,
    chain: 128,
  },
  adaptive: false,
  segments: 1,
};

/// [`FLAT_PNG`] without its last percents, which take long to find in the sample of a photograph.
const FLAT_SAMPLE: PngEncoding = PngEncoding {
  search: Search {
    lazy: 8,
    chain: 32,
    ..FLAT_PNG.search
  },
  ..FLAT_PNG
};

/// Photographs deflate best filtered, and a short search already captures most of it.
const PHOTO_PNG: PngEncoding = PngEncoding {
  search: Search {
    good: 4,
    lazy: 4,
    nice: 16,
    chain: 6,
  },
  adaptive: true,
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
    let size = |encoding: Self| encoding.encode(sample).len();
    if sample.color_type() == ColorType::Indexed {
      return FLAT_PNG.with_segments(size(FLAT_PNG));
    }
    #[cfg(feature = "rayon")]
    let (flat, photo) = rayon::join(|| size(FLAT_SAMPLE), || size(PHOTO_PNG));
    #[cfg(not(feature = "rayon"))]
    let (flat, photo) = (size(FLAT_SAMPLE), size(PHOTO_PNG));
    if photo < flat {
      PHOTO_PNG.with_segments(photo)
    } else {
      FLAT_PNG.with_segments(flat)
    }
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
  pub fn encode(self, pixels: Pixels<'_>) -> Vec<u8> {
    let scanlines = Scanlines::new(pixels, self.adaptive);

    compress_segmented(
      pixels.rows(),
      scanlines.len(),
      self.search,
      self.segments,
      |rows, out| scanlines.append(rows, out),
    )
  }
}

/// Longest chunk payload PNG allows.
const MAX_CHUNK_LEN: usize = i32::MAX as usize;

/// Puts a PNG file together chunk by chunk.
pub struct PngWriter(Vec<u8>);

impl PngWriter {
  /// Starts a file of the size and color type of `pixels`.
  pub fn new(pixels: Pixels<'_>) -> io::Result<Self> {
    let side = |length: usize| u32::try_from(length).map_err(io::Error::other);
    let (width, height) = pixels.size();

    let mut header = [0; 13];
    header[..4].copy_from_slice(&side(width)?.to_be_bytes());
    header[4..8].copy_from_slice(&side(height)?.to_be_bytes());
    header[8] = 8;
    header[9] = pixels.color_type() as u8;

    let mut writer = Self(PNG_SIGNATURE.to_vec());
    writer.chunk(*b"IHDR", &header);
    Ok(writer)
  }

  /// Adds the RGB `colors` of a palette, and the alpha of its first ones.
  pub fn palette(&mut self, colors: &[u8], alphas: Option<&[u8]>) {
    self.chunk(*b"PLTE", colors);
    if let Some(alphas) = alphas {
      self.chunk(*b"tRNS", alphas);
    }
  }

  /// Adds one chunk.
  pub fn chunk(&mut self, name: [u8; 4], data: &[u8]) {
    self.prefixed_chunk(name, &[], data);
  }

  /// Adds a zlib `stream` as image data: `IDAT` chunks, or with `sequence`, an animation frame's
  /// `fdAT` chunks, each leading with the next sequence number.
  pub fn image_data(&mut self, stream: &[u8], sequence: Option<&mut u32>) {
    let Some(sequence) = sequence else {
      for data in stream.chunks(MAX_CHUNK_LEN) {
        self.chunk(*b"IDAT", data);
      }
      return;
    };

    for data in stream.chunks(MAX_CHUNK_LEN - 4) {
      self.prefixed_chunk(*b"fdAT", &sequence.to_be_bytes(), data);
      *sequence += 1;
    }
  }

  /// The bytes added since the last call, for a file that is written while it grows.
  pub fn take(&mut self) -> Vec<u8> {
    mem::take(&mut self.0)
  }

  /// Ends the file and gives the bytes not taken yet.
  pub fn finish(mut self) -> Vec<u8> {
    self.chunk(*b"IEND", &[]);
    self.0
  }

  fn prefixed_chunk(&mut self, name: [u8; 4], prefix: &[u8], data: &[u8]) {
    let length = (prefix.len() + data.len()) as u32;
    let crc = crc32(crc32(crc32(0, &name), prefix), data);

    for part in [
      &length.to_be_bytes()[..],
      &name,
      prefix,
      data,
      &crc.to_be_bytes(),
    ] {
      self.0.extend_from_slice(part);
    }
  }
}

#[cfg(test)]
mod tests {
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

    assert!(!PngEncoding::for_pixels(Pixels::rgba(&rgba, 256).unwrap()).adaptive);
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

    assert!(!encoding.adaptive);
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

    assert!(PngEncoding::for_pixels(Pixels::rgba(&rgba, 256).unwrap()).adaptive);
  }
}
