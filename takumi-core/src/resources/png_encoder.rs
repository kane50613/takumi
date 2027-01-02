//! PNG image data as takumi writes it, with scanlines filtered as the content calls for and
//! deflated a segment at a time.

mod scanline;

use std::{io, mem};

pub use self::scanline::Pixels;
use self::scanline::{FilterMode, Scanlines};
use crate::{
  content_key::ContentKey,
  resources::{
    cache::Cache,
    deflate::{Search, SegmentCache, compress_segments, crc32},
    image_decoder::PNG_SIGNATURE,
    png_reader::ColorType,
  },
};

/// The search for matches, scanline filter, and segments an image's data deflates with, chosen once and
/// reused for every frame of an animation.
#[derive(Clone, Copy)]
pub struct PngEncoding {
  search: Search,
  /// How each row is filtered before compression.
  filter: FilterMode,
  /// Segments the image data deflates in at once.
  segments: usize,
}

/// Flat art deflates best unfiltered with fast greedy matching.
const FLAT_PNG: PngEncoding = PngEncoding {
  search: Search {
    good: 3,
    lazy: 0,
    nice: 16,
    chain: 2,
  },
  filter: FilterMode::None,
  segments: 1,
};

/// Palette-indexed images insert deeper into the same fast hash tables.
const INDEXED_PNG: PngEncoding = PngEncoding {
  search: Search {
    good: 4,
    lazy: 12,
    nice: 32,
    chain: 2,
  },
  filter: FilterMode::None,
  segments: 1,
};

/// Smooth gradients and shaded UI deflate smaller and faster with horizontal Sub filtering.
const SUB_PNG: PngEncoding = PngEncoding {
  search: Search {
    good: 8,
    lazy: 0,
    nice: 8,
    chain: 2,
  },
  filter: FilterMode::Sub,
  segments: 1,
};

/// Photographs deflate best adaptively filtered with uniform-byte run encoding and no hash tables.
const PHOTO_PNG: PngEncoding = PngEncoding {
  search: Search {
    good: 0,
    lazy: 0,
    nice: 0,
    chain: 0,
  },
  filter: FilterMode::Adaptive,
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
    Self::for_pixels_in(pixels, None)
  }

  #[doc(hidden)]
  pub fn for_pixels_in(pixels: Pixels<'_>, cache: Option<&Cache>) -> Self {
    let Some((sample_buf, stride)) = pixels.sample_pairs() else {
      return if pixels.color_type() == ColorType::Indexed {
        INDEXED_PNG
      } else {
        FLAT_PNG
      };
    };
    let sample = pixels.with_data(&sample_buf);
    let size = |encoding: Self| encoding.encode_segments(sample, cache).len();
    if sample.color_type() == ColorType::Indexed {
      let sample_rle = PngEncoding {
        filter: FilterMode::None,
        ..PHOTO_PNG
      };
      return INDEXED_PNG.with_segments(size(sample_rle), stride);
    }
    let flat = size(FLAT_PNG);
    if flat * 20 <= sample_buf.len() {
      return FLAT_PNG.with_segments(flat, stride);
    }
    let sub = size(SUB_PNG);
    if sub < flat && sub * 8 <= sample_buf.len() {
      return SUB_PNG.with_segments(sub, stride);
    }
    let photo = size(PHOTO_PNG);
    if photo < flat && photo < sub {
      PHOTO_PNG.with_segments(photo, stride)
    } else if sub < flat {
      SUB_PNG.with_segments(sub, stride)
    } else {
      FLAT_PNG.with_segments(flat, stride)
    }
  }

  /// This encoding in the segments a 1-in-`stride` row sample deflating to `sample` bytes calls for.
  fn with_segments(self, sample: usize, stride: usize) -> Self {
    PngEncoding {
      segments: (sample * stride / SEGMENT_OUTPUT).clamp(1, MAX_SEGMENTS),
      ..self
    }
  }

  /// The zlib stream `pixels` deflate to under this encoding, in its segments at once.
  #[inline]
  pub fn encode(self, pixels: Pixels<'_>) -> Vec<u8> {
    self.encode_in(pixels, None)
  }

  /// Encodes this PNG using the cache that painted its pixels, when available.
  #[doc(hidden)]
  #[inline]
  pub fn encode_in(self, pixels: Pixels<'_>, cache: Option<&Cache>) -> Vec<u8> {
    self.encode_segments(pixels, cache)
  }

  #[inline(never)]
  fn encode_segments(self, pixels: Pixels<'_>, cache: Option<&Cache>) -> Vec<u8> {
    let scanlines = Scanlines::new(pixels, self.filter);
    let key = |sample, primed: std::ops::Range<usize>, rows: std::ops::Range<usize>, last| {
      let above = self.filter == FilterMode::Adaptive && primed.start > 0;
      let raw = pixels.raw_rows(primed.start - usize::from(above)..rows.end);
      let content = if sample {
        let history = (!primed.is_empty()).then(|| pixels.raw_rows(primed.clone()));
        sample_rows(raw, history)
      } else {
        ContentKey::of(raw)
      };
      ContentKey::of_value(&(
        sample,
        content,
        scanlines.len(),
        pixels.color_type() as u8,
        rows.start,
        primed.len(),
        rows.len(),
        above,
        self.filter as u8,
        self.search,
        last,
      ))
    };

    compress_segments(
      pixels.rows(),
      scanlines.len(),
      self.search,
      self.segments,
      cache
        .filter(|cache| self.segments == MAX_SEGMENTS && cache.keeps_png_segments())
        .map(|cache| SegmentCache { cache, key: &key }),
      cache,
      |rows, out, scratch| scanlines.append(rows, out, scratch),
    )
  }
}

/// Hash adjacent bytes at fixed positions across the rows and the end of the history.
fn sample_rows(raw: &[u8], history: Option<&[u8]>) -> ContentKey {
  let mut pieces = [[0; 64]; 24];
  let span = raw.len().saturating_sub(64);
  for (index, piece) in pieces[..23].iter_mut().enumerate() {
    let offset = span * index / 22;
    let bytes = &raw[offset..][..64.min(raw.len() - offset)];
    piece[..bytes.len()].copy_from_slice(bytes);
  }
  if let Some(history) = history {
    let tail = &history[history.len().saturating_sub(64)..];
    pieces[23][..tail.len()].copy_from_slice(tail);
  }
  ContentKey::of(pieces.as_flattened())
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

    assert_eq!(
      PngEncoding::for_pixels(Pixels::rgba(&rgba, 256).unwrap()).filter,
      super::FilterMode::None
    );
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

    let pixels = Pixels::rgba(&rgba, 256).unwrap();
    let encoding = PngEncoding::for_pixels(pixels);
    let cache = crate::Cache::default();

    assert_eq!(encoding.segments, 1);
    for _ in 0..3 {
      assert_eq!(
        encoding.encode_in(pixels, Some(&cache)),
        encoding.encode(pixels)
      );
    }
    assert_eq!(
      cache.stats().memory.current,
      cache.png_segment_pool().reserve_bytes()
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

    assert_ne!(encoding.filter, super::FilterMode::Adaptive);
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

    assert_ne!(
      PngEncoding::for_pixels(Pixels::rgba(&rgba, 256).unwrap()).filter,
      super::FilterMode::None
    );
  }

  #[test]
  fn cached_segments_match_cold_for_each_color_type() {
    let cache = crate::Cache::default();
    let encoding = super::PHOTO_PNG;
    let encoding = PngEncoding {
      segments: 8,
      ..encoding
    };
    let width = 512;
    let height = 224;
    let mut rgba = band(width, height, |x, y| {
      [x as u8, y as u8, (x ^ y) as u8, (x + y) as u8]
    });
    let mut indices: Vec<_> = rgba
      .as_chunks::<4>()
      .0
      .iter()
      .map(|pixel| pixel[2])
      .collect();
    let width = width as usize;
    let segment_rows = height as usize / encoding.segments;

    fn pixels(data: &[u8], width: usize, channels: usize) -> Pixels<'_> {
      match channels {
        1 => Pixels::indexed(data, width),
        3 => Pixels::rgb(data, width),
        _ => Pixels::rgba(data, width),
      }
      .unwrap()
    }

    for channels in [1, 3, 4] {
      let encoding = if channels == 1 {
        PngEncoding {
          segments: encoding.segments,
          ..super::FLAT_PNG
        }
      } else {
        encoding
      };
      let indexed = channels == 1;
      let original = pixels(if indexed { &indices } else { &rgba }, width, channels);
      let want = encoding.encode(original);
      let before = cache.stats().images.current;
      assert_eq!(encoding.encode_in(original, Some(&cache)), want);
      assert_eq!(cache.stats().images.current, before);
      assert_eq!(encoding.encode_in(original, Some(&cache)), want);
      assert_eq!(cache.stats().images.current, before);
      assert_eq!(encoding.encode_in(original, Some(&cache)), want);
      assert!(cache.stats().images.current > before);
      let hits = cache.stats().images.hits;
      assert_eq!(encoding.encode_in(original, Some(&cache)), want);
      assert!(cache.stats().images.hits > hits);

      let row_len = width * channels;
      let history = crate::resources::deflate::WINDOW.div_ceil(row_len + 1);
      for row in [
        segment_rows,
        4 * segment_rows - history + 1,
        7 * segment_rows - history - 1,
      ] {
        let slot = row * width;
        rgba[slot * 4] ^= 0x35;
        indices[slot] ^= 0x35;
        let changed = pixels(if indexed { &indices } else { &rgba }, width, channels);
        let want = encoding.encode(changed);
        for _ in 0..3 {
          assert_eq!(encoding.encode_in(changed, Some(&cache)), want);
        }
        rgba[slot * 4] ^= 0x35;
        indices[slot] ^= 0x35;
      }
    }
  }

  #[test]
  fn an_equal_sample_does_not_reuse_changed_pixels() {
    let cache = crate::Cache::default();
    let width = 512;
    let mut raw = vec![9; width * 4 * 224];
    let encoding = PngEncoding {
      segments: 8,
      ..super::PHOTO_PNG
    };
    let first = Pixels::rgba(&raw, width).unwrap();
    let want = encoding.encode(first);
    for _ in 0..4 {
      assert_eq!(encoding.encode_in(first, Some(&cache)), want);
    }
    let segment_bytes = (224 / 8) * width * 4;
    let sample = super::sample_rows(&raw[..segment_bytes], None);
    raw[128] ^= 0x55;
    assert_eq!(super::sample_rows(&raw[..segment_bytes], None), sample);
    let changed = Pixels::rgba(&raw, width).unwrap();
    let changed_bytes = encoding.encode(changed);
    assert_ne!(changed_bytes, want);
    for _ in 0..4 {
      assert_eq!(encoding.encode_in(changed, Some(&cache)), changed_bytes);
    }
  }

  #[test]
  fn segment_geometry_and_end_are_part_of_the_key() {
    let cache = crate::Cache::default();
    let raw: Vec<u8> = (0_u8..=255).cycle().take(256 * 512 * 4).collect();
    for (width, segments) in [(512, 8), (512, 16), (1024, 8), (512, 8)] {
      let pixels = Pixels::rgba(&raw, width).unwrap();
      let encoding = PngEncoding {
        segments,
        ..super::PHOTO_PNG
      };
      for _ in 0..3 {
        assert_eq!(
          encoding.encode_segments(pixels, Some(&cache)),
          encoding.encode(pixels)
        );
      }
    }
    let encoding = PngEncoding {
      segments: 4,
      ..super::PHOTO_PNG
    };
    for height in [256, 192] {
      let len = height * 512 * 4;
      let pixels = Pixels::rgba(&raw[..len], 512).unwrap();
      let encoding = PngEncoding {
        segments: height / 64,
        ..encoding
      };
      for _ in 0..3 {
        assert_eq!(
          encoding.encode_segments(pixels, Some(&cache)),
          encoding.encode(pixels)
        );
      }
    }
  }
}
