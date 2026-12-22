//! PNG files as takumi writes them, with scanlines filtered as the content calls for and deflated
//! by zlib-rs a segment at a time, or by the host in a build without `zlib`.

mod crc;
mod filter;
mod scanline;
#[cfg(feature = "zlib")]
mod zlib;

#[cfg(feature = "zlib")]
pub(crate) use self::zlib::compress;

use std::io;

use png::{
  ColorType,
  chunk::{ChunkType, IDAT, IEND, IHDR, PLTE, fdAT, tRNS},
};

pub use self::crc::chunk_crc;
pub use self::scanline::Pixels;
use self::scanline::{Filtering, Rows, Scanlines};
#[cfg(feature = "zlib")]
use self::zlib::compress_segmented;
#[cfg(not(feature = "zlib"))]
use crate::resources::deflate::Deflate;
use crate::resources::{deflate::Deflating, image_decoder::PNG_SIGNATURE};

/// The zlib level, scanline filtering, and segments an image's data deflates with, chosen once and
/// reused for every frame of an animation.
#[derive(Clone, Copy)]
pub struct PngEncoding {
  level: u8,
  filtering: Filtering,
  /// Segments the image data deflates in at once.
  #[cfg(feature = "zlib")]
  segments: usize,
}

/// Flat art deflates best unfiltered, where long runs repeat across rows.
const FLAT_PNG: PngEncoding = PngEncoding {
  level: 7,
  filtering: Filtering::None,
  #[cfg(feature = "zlib")]
  segments: 1,
};

/// Photographs deflate best filtered, and level 3 already captures most of it.
#[cfg(feature = "zlib")]
const PHOTO_PNG: PngEncoding = PngEncoding {
  level: 3,
  filtering: Filtering::Adaptive,
  segments: 1,
};

/// libpng's defaults for photographs.
#[cfg(not(feature = "zlib"))]
const HOST_PNG: PngEncoding = PngEncoding {
  level: 6,
  filtering: Filtering::Libpng,
};

/// libpng's defaults for palette indices, which it leaves unfiltered.
#[cfg(not(feature = "zlib"))]
const HOST_INDEXED_PNG: PngEncoding = PngEncoding {
  level: 6,
  filtering: Filtering::None,
};

/// Compressed bytes each segment should come to, so the block header and flush a segment adds stay
/// a small share of it.
#[cfg(feature = "zlib")]
const SEGMENT_OUTPUT: usize = 2048;

/// Most segments an image splits into. It does not follow the machine's cores, so every machine
/// writes the same bytes.
#[cfg(feature = "zlib")]
const MAX_SEGMENTS: usize = 8;

/// Rows between the ones a [`PngEncoding`] samples.
const ROW_STRIDE: usize = 32;

impl PngEncoding {
  /// The encoding that suits `pixels`: flat art's for palette indices, and for RGBA whichever of
  /// flat art's and a photograph's makes a 1-in-32 row sample smaller.
  #[cfg(feature = "zlib")]
  pub fn for_pixels(pixels: Pixels<'_>) -> Self {
    match pixels.rows {
      Rows::Rgba { rgba, width, .. } => Self::pick(rgba, width),
      Rows::Indexed { indices, width } => Self::indexed(indices, width),
    }
  }

  /// Estimates runs of flat color without asking the host to deflate a sample.
  #[cfg(not(feature = "zlib"))]
  pub fn for_pixels(pixels: Pixels<'_>) -> Self {
    let Rows::Rgba { rgba, width, .. } = pixels.rows else {
      return HOST_INDEXED_PNG;
    };

    if width < 2 || pixels.rows.rows() <= ROW_STRIDE {
      return HOST_PNG;
    }

    let pixels = rgba.as_chunks::<4>().0;
    let mut changes = 0;
    let mut pairs = 0;

    for (previous, current) in pixels
      .chunks_exact(width)
      .zip(pixels[width..].chunks_exact(width))
      .step_by(ROW_STRIDE)
    {
      let mut detail = 0;

      for ((pixel, left), up) in current[1..].iter().zip(current).zip(&previous[1..]) {
        if pixel != left || pixel != up {
          // A photo inside a flat card can dominate the bytes even when it covers little area.
          changes += 1;
          detail += 1;
          if detail == 32 {
            return HOST_PNG;
          }
        } else {
          detail = 0;
        }
      }
      pairs += width - 1;
    }

    if changes <= pairs / 5 {
      FLAT_PNG
    } else {
      HOST_PNG
    }
  }

  /// The zlib stream of `pixels`' scanlines in this encoding.
  #[cfg(feature = "zlib")]
  pub fn deflate(self, pixels: Pixels<'_>) -> io::Result<Deflating<Vec<u8>>> {
    self.compress(pixels.rows).map(Deflating::ready)
  }

  /// The zlib stream of `pixels`' scanlines in this encoding, which the host deflates.
  #[cfg(not(feature = "zlib"))]
  pub fn deflate(self, pixels: Pixels<'_>) -> io::Result<Deflating<Vec<u8>>> {
    let scanlines = Scanlines::new(pixels.rows, self.filtering);
    let rows = pixels.rows.rows();
    let mut data = Vec::with_capacity(rows * scanlines.len());

    scanlines.append(0..rows, &mut data);
    Ok(Deflating::stream(Deflate {
      data,
      level: self.level,
    }))
  }

  /// Picks the encoding that makes a 1-in-32 row sample of `rgba` smaller, and the segments the
  /// sample's size says the whole image deflates in.
  #[cfg(feature = "zlib")]
  fn pick(rgba: &[u8], width: usize) -> Self {
    let Some(band) = RowSample::rgba(rgba, width) else {
      return FLAT_PNG;
    };
    #[cfg(feature = "rayon")]
    let lens = rayon::join(
      || band.encoded_len(FLAT_PNG),
      || band.encoded_len(PHOTO_PNG),
    );
    #[cfg(not(feature = "rayon"))]
    let lens = (band.encoded_len(FLAT_PNG), band.encoded_len(PHOTO_PNG));
    let (encoding, sample) = match lens {
      (Some(flat), Some(photo)) if photo < flat => (PHOTO_PNG, photo),
      (Some(flat), _) => (FLAT_PNG, flat),
      _ => return FLAT_PNG,
    };

    encoding.with_segments(sample)
  }

  /// Flat art's encoding for palette `indices`, which deflate best unfiltered too, with the
  /// segments a 1-in-32 row sample of them says the image deflates in.
  #[cfg(feature = "zlib")]
  fn indexed(indices: &[u8], width: usize) -> Self {
    RowSample::indexed(indices, width)
      .and_then(|band| band.encoded_len(FLAT_PNG))
      .map_or(FLAT_PNG, |sample| FLAT_PNG.with_segments(sample))
  }

  /// This encoding in the segments a 1-in-32 row sample deflating to `sample` bytes calls for.
  #[cfg(feature = "zlib")]
  fn with_segments(self, sample: usize) -> Self {
    PngEncoding {
      segments: (sample * ROW_STRIDE / SEGMENT_OUTPUT).clamp(1, MAX_SEGMENTS),
      ..self
    }
  }

  /// The zlib stream `pixels` deflate to under this encoding, in its segments at once.
  #[cfg(feature = "zlib")]
  fn compress(self, pixels: Rows<'_>) -> io::Result<Vec<u8>> {
    let scanlines = Scanlines::new(pixels, self.filtering);

    compress_segmented(
      pixels.rows(),
      scanlines.len(),
      u32::from(self.level),
      self.segments,
      |rows, out| scanlines.append(rows, out),
    )
  }
}

impl Pixels<'_> {
  /// These pixels as a PNG file of their own encoding, its palette included.
  pub fn encode(self) -> io::Result<Deflating<Vec<u8>>> {
    let width = u32::try_from(self.rows.width()).map_err(io::Error::other)?;
    let height = u32::try_from(self.rows.rows()).map_err(io::Error::other)?;
    let color_type = self.color_type();
    let palette = self
      .palette
      .map(|(palette, alphas)| (palette.to_vec(), alphas.map(<[u8]>::to_vec)));

    Ok(
      PngEncoding::for_pixels(self)
        .deflate(self)?
        .map(move |stream| {
          let mut png = PngFile::new(width, height, color_type);

          if let Some((palette, alphas)) = palette {
            png.chunk(PLTE, &palette);
            if let Some(alphas) = alphas {
              png.chunk(tRNS, &alphas);
            }
          }
          png.image_data(&stream, None);
          png.finish()
        }),
    )
  }
}

/// Longest chunk payload PNG allows.
const MAX_CHUNK_LEN: usize = i32::MAX as usize;

/// A PNG file written a chunk at a time.
pub struct PngFile(Vec<u8>);

impl PngFile {
  /// A file whose header describes an image of 8-bit `color_type` samples, `width` by `height`
  /// pixels.
  pub fn new(width: u32, height: u32, color_type: ColorType) -> Self {
    let mut header = [0; 13];

    header[..4].copy_from_slice(&width.to_be_bytes());
    header[4..8].copy_from_slice(&height.to_be_bytes());
    header[8] = 8;
    header[9] = color_type as u8;
    Self::with_header(&header)
  }

  /// A file whose `IHDR` chunk holds `header`.
  pub(crate) fn with_header(header: &[u8; 13]) -> Self {
    let mut png = Self(PNG_SIGNATURE.to_vec());

    png.chunk(IHDR, header);
    png
  }

  /// Writes a chunk of type `id` holding `data`, at most [`MAX_CHUNK_LEN`] bytes.
  pub fn chunk(&mut self, id: ChunkType, data: &[u8]) {
    self.0.extend_from_slice(&(data.len() as u32).to_be_bytes());
    self.0.extend_from_slice(&id.0);
    self.0.extend_from_slice(data);
    self
      .0
      .extend_from_slice(&chunk_crc(&id.0, data).to_be_bytes());
  }

  /// Writes a zlib `stream` as `IDAT` chunks, or with `sequence`, as an animation frame's `fdAT`
  /// chunks, each leading with the next sequence number.
  pub fn image_data(&mut self, stream: &[u8], sequence: Option<&mut u32>) {
    let Some(sequence) = sequence else {
      for chunk in stream.chunks(MAX_CHUNK_LEN) {
        self.chunk(IDAT, chunk);
      }
      return;
    };

    for chunk in stream.chunks(MAX_CHUNK_LEN - 4) {
      let mut frame_data = Vec::with_capacity(4 + chunk.len());

      frame_data.extend_from_slice(&sequence.to_be_bytes());
      frame_data.extend_from_slice(chunk);
      self.chunk(fdAT, &frame_data);
      *sequence += 1;
    }
  }

  /// The file, ended with `IEND`.
  pub fn finish(mut self) -> Vec<u8> {
    self.chunk(IEND, &[]);
    self.0
  }
}

/// Every 32nd row of an image, stacked into a band for an encoding to be tried on.
#[cfg(feature = "zlib")]
enum RowSample {
  Rgba { rgba: Vec<u8>, width: usize },
  Indexed { indices: Vec<u8>, width: usize },
}

#[cfg(feature = "zlib")]
impl RowSample {
  /// The sample of RGBA `rgba` rows `width` pixels wide, or `None` when it has under two rows.
  fn rgba(rgba: &[u8], width: usize) -> Option<Self> {
    sample_rows(rgba, width * 4).map(|rgba| Self::Rgba { rgba, width })
  }

  /// The sample of palette `indices` rows `width` pixels wide, or `None` when it has under two
  /// rows.
  fn indexed(indices: &[u8], width: usize) -> Option<Self> {
    sample_rows(indices, width).map(|indices| Self::Indexed { indices, width })
  }

  /// The bytes the sample's image data deflates to under `encoding`, as `write_image` writes it.
  fn encoded_len(&self, encoding: PngEncoding) -> Option<usize> {
    let pixels = match self {
      Self::Rgba { rgba, width } => Rows::Rgba {
        rgba,
        width: *width,
        keep_alpha: true,
      },
      Self::Indexed { indices, width } => Rows::Indexed {
        indices,
        width: *width,
      },
    };

    encoding.compress(pixels).ok().map(|stream| stream.len())
  }
}

/// Every [`ROW_STRIDE`]th row of `data`, rows `row_bytes` long, or `None` under two rows.
#[cfg(feature = "zlib")]
fn sample_rows(data: &[u8], row_bytes: usize) -> Option<Vec<u8>> {
  if row_bytes == 0 {
    return None;
  }

  let band: Vec<u8> = data
    .chunks_exact(row_bytes)
    .step_by(ROW_STRIDE)
    .flatten()
    .copied()
    .collect();

  (band.len() >= 2 * row_bytes).then_some(band)
}

#[cfg(test)]
mod tests {
  #[cfg(feature = "zlib")]
  use super::MAX_SEGMENTS;
  use super::{Filtering, Pixels, PngEncoding};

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

    let encoding = PngEncoding::for_pixels(Pixels::rgba(&rgba, 256).unwrap());

    assert_eq!(encoding.filtering, Filtering::None);
    assert_eq!(encoding.level, 7);
  }

  #[cfg(not(feature = "zlib"))]
  #[test]
  fn host_keeps_filters_for_stripes_and_inset_detail() {
    for rgba in [
      band(256, 64, |x, _| [x as u8, 0, 0, 255]),
      band(256, 64, |_, y| [0, y as u8, 0, 255]),
      band(256, 64, |x, _| [x.min(48) as u8, 0, 0, 255]),
      band(256, 64, |x, y| {
        if x < 48 && y < 48 {
          [x as u8, y as u8, 128, 255]
        } else {
          [128, 128, 128, 255]
        }
      }),
    ] {
      let encoding = PngEncoding::for_pixels(Pixels::rgb(&rgba, 256).unwrap());

      assert_eq!(encoding.filtering, Filtering::Libpng);
    }
  }

  #[cfg(feature = "zlib")]
  #[test]
  fn small_flat_art_deflates_in_one_segment() {
    let rgba = band(256, 64, |x, _| {
      if x < 128 {
        [20, 40, 60, 255]
      } else {
        [200, 40, 60, 255]
      }
    });

    assert_eq!(PngEncoding::pick(&rgba, 256).segments, 1);
  }

  #[cfg(feature = "zlib")]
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
    let encoding = PngEncoding::pick(&rgba, 1200);

    assert_eq!(encoding.filtering, Filtering::None);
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

    let encoding = PngEncoding::for_pixels(Pixels::rgba(&rgba, 256).unwrap());

    assert_ne!(encoding.filtering, Filtering::None);
  }
}
