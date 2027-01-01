//! An image's rows as PNG scanlines: a filter-type byte, then the row filtered as
//! [PNG](https://www.w3.org/TR/png-3/#9Filters) defines.

use std::{mem::swap, ops::Range};

use crate::resources::png_reader::ColorType;

/// The pixels an image's PNG data holds, one or more whole rows of them.
#[derive(Clone, Copy)]
pub struct Pixels<'a> {
  data: &'a [u8],
  row_bytes: usize,
  stride: usize,
  color: ColorType,
}

impl<'a> Pixels<'a> {
  fn new(data: &'a [u8], row_bytes: usize, color: ColorType) -> Option<Self> {
    (row_bytes > 0 && !data.is_empty() && data.len().is_multiple_of(row_bytes)).then_some(Self {
      data,
      row_bytes,
      stride: row_bytes,
      color,
    })
  }

  /// Straight-alpha RGBA pixels, including alpha in the output.
  pub fn rgba(rgba: &'a [u8], width: usize) -> Option<Self> {
    Self::new(rgba, width.checked_mul(4)?, ColorType::Rgba)
  }

  /// RGBA pixels written without their alpha.
  pub fn rgb(rgba: &'a [u8], width: usize) -> Option<Self> {
    Self::new(rgba, width.checked_mul(4)?, ColorType::Rgb)
  }

  /// One palette index per pixel.
  pub fn indexed(indices: &'a [u8], width: usize) -> Option<Self> {
    Self::new(indices, width, ColorType::Indexed)
  }

  /// The color type written in the PNG header.
  pub fn color_type(self) -> ColorType {
    self.color
  }

  /// Pixels across and rows down.
  pub(super) fn size(self) -> (usize, usize) {
    let samples = if self.color == ColorType::Indexed {
      1
    } else {
      4
    };

    (self.row_bytes / samples, self.rows())
  }

  /// Sample the original channels even when the output drops opaque alpha.
  pub(super) fn sample(self) -> Option<Self> {
    if self.rows() <= super::ROW_STRIDE {
      return None;
    }
    let color = if self.color == ColorType::Indexed {
      self.color
    } else {
      ColorType::Rgba
    };
    Some(Self {
      stride: self.row_bytes * super::ROW_STRIDE,
      color,
      ..self
    })
  }

  pub(super) fn rows(self) -> usize {
    self.data.len().div_ceil(self.stride)
  }

  pub(super) fn raw_rows(self, rows: Range<usize>) -> &'a [u8] {
    &self.data[rows.start * self.stride..(rows.end - 1) * self.stride + self.row_bytes]
  }

  fn row_len(self) -> usize {
    if self.color == ColorType::Rgb {
      self.row_bytes / 4 * 3
    } else {
      self.row_bytes
    }
  }

  #[inline]
  #[optimize(speed)]
  fn extend_row(self, row: usize, out: &mut Vec<u8>) {
    let start = row * self.stride;
    let source = &self.data[start..start + self.row_bytes];
    if self.color != ColorType::Rgb {
      out.extend_from_slice(source);
      return;
    }
    let offset = out.len();
    out.resize(offset + self.row_len(), 0);
    for (rgb, pixel) in out[offset..]
      .as_chunks_mut::<3>()
      .0
      .iter_mut()
      .zip(source.as_chunks::<4>().0)
    {
      *rgb = [pixel[0], pixel[1], pixel[2]];
    }
  }
}

/// An image's rows as PNG scanlines, unfiltered or filtered adaptively.
pub(super) struct Scanlines<'a> {
  pixels: Pixels<'a>,
  adaptive: bool,
}

/// Filter rows reused for each batch fed to one compressor.
#[derive(Default)]
pub(super) struct FilterRows {
  previous: Vec<u8>,
  current: Vec<u8>,
  best: Vec<u8>,
  trial: Vec<u8>,
}

/// A PNG filter type other than None.
#[derive(Clone, Copy)]
#[repr(u8)]
enum RowFilter {
  Sub = 1,
  Up = 2,
  Average = 3,
  Paeth = 4,
}

impl<'a> Scanlines<'a> {
  /// The scanlines of `pixels`, filtered adaptively when `adaptive`.
  pub(super) fn new(pixels: Pixels<'a>, adaptive: bool) -> Self {
    Self { pixels, adaptive }
  }

  /// Bytes in one scanline, its filter-type byte included.
  pub(super) fn len(&self) -> usize {
    self.pixels.row_len() + 1
  }

  /// Appends the scanlines of `rows`. A filtered row reads the one before it, so a range that
  /// starts mid-image writes what the whole image would there.
  #[inline]
  #[optimize(speed)]
  pub(super) fn append(&self, rows: Range<usize>, out: &mut Vec<u8>, scratch: &mut FilterRows) {
    if !self.adaptive {
      for row in rows {
        out.push(0);
        self.pixels.extend_row(row, out);
      }
      return;
    }

    let bpp = self.pixels.color.channels();
    let row_len = self.pixels.row_len();
    let FilterRows {
      previous,
      current,
      best,
      trial,
    } = scratch;
    best.resize(row_len, 0);
    trial.resize(row_len, 0);
    previous.clear();
    if let Some(above) = rows.start.checked_sub(1) {
      self.pixels.extend_row(above, previous);
    } else {
      previous.resize(row_len, 0);
    }
    for row in rows {
      current.clear();
      self.pixels.extend_row(row, current);
      out.push(adaptive_filter(bpp, previous, current, best, trial) as u8);
      out.extend_from_slice(best);
      swap(previous, current);
    }
  }
}

/// Filters `current` into `best` as the png crate's `Filter::Adaptive` does: Up, Sub, Average and
/// Paeth in turn, keeping the last with the least summed magnitude, and stopping at a zero row.
#[inline]
#[optimize(speed)]
fn adaptive_filter(
  bpp: usize,
  previous: &[u8],
  current: &[u8],
  best: &mut Vec<u8>,
  trial: &mut Vec<u8>,
) -> RowFilter {
  let mut least = u64::MAX;
  let mut choice = RowFilter::Up;

  for filter in [
    RowFilter::Up,
    RowFilter::Sub,
    RowFilter::Average,
    RowFilter::Paeth,
  ] {
    if let Some(cost) = filter.apply(bpp, previous, current, trial, least) {
      least = cost;
      choice = filter;
      swap(best, trial);
      if cost == 0 {
        break;
      }
    }
  }
  choice
}

impl RowFilter {
  /// Writes `current` filtered against `previous` into `out` and returns its summed magnitude, or
  /// `None` once that passes `limit`.
  #[inline]
  #[optimize(speed)]
  fn apply(
    self,
    bpp: usize,
    previous: &[u8],
    current: &[u8],
    out: &mut [u8],
    limit: u64,
  ) -> Option<u64> {
    match self {
      Self::Sub => filter_row(bpp, previous, current, out, limit, |left, _, _| left),
      Self::Up => filter_row(bpp, previous, current, out, limit, |_, up, _| up),
      Self::Average => filter_row(bpp, previous, current, out, limit, |left, up, _| {
        ((u16::from(left) + u16::from(up)) >> 1) as u8
      }),
      Self::Paeth => filter_row(bpp, previous, current, out, limit, paeth),
    }
  }
}

/// Bytes filtered between checks of the running magnitude against the limit.
const SCORE_BLOCK: usize = 256;

/// Writes each byte of `current` less what `predict` makes of its left, upper and upper-left
/// neighbors, and returns the summed magnitude of the result, or `None` once that passes `limit`.
#[inline]
#[optimize(speed)]
fn filter_row(
  bpp: usize,
  previous: &[u8],
  current: &[u8],
  out: &mut [u8],
  limit: u64,
  predict: impl Fn(u8, u8, u8) -> u8,
) -> Option<u64> {
  let head = bpp.min(current.len());
  let mut cost = 0;

  // The first pixel has no left neighbors, which PNG reads as zero.
  for ((out, &value), &up) in out[..head]
    .iter_mut()
    .zip(&current[..head])
    .zip(&previous[..head])
  {
    *out = value.wrapping_sub(predict(0, up, 0));
    cost += u64::from(magnitude(*out));
  }

  let blocks = out[head..]
    .chunks_mut(SCORE_BLOCK)
    .zip(current[head..].chunks(SCORE_BLOCK))
    .zip(current.chunks(SCORE_BLOCK))
    .zip(previous[head..].chunks(SCORE_BLOCK))
    .zip(previous.chunks(SCORE_BLOCK));

  for ((((out, value), left), up), upper_left) in blocks {
    // At most 128 a byte, so a block's sum fits 16 bits.
    let mut block_cost = 0_u16;

    for ((((out, &value), &left), &up), &upper_left) in
      out.iter_mut().zip(value).zip(left).zip(up).zip(upper_left)
    {
      *out = value.wrapping_sub(predict(left, up, upper_left));
      block_cost += magnitude(*out);
    }
    cost += u64::from(block_cost);
    if cost > limit {
      return None;
    }
  }
  (cost <= limit).then_some(cost)
}

/// A filtered byte's distance from zero, read as signed.
fn magnitude(byte: u8) -> u16 {
  u16::from((byte as i8).unsigned_abs())
}

/// The Paeth predictor: whichever of `left`, `up` and `upper_left` lies nearest their gradient.
fn paeth(left: u8, up: u8, upper_left: u8) -> u8 {
  let (left16, up16, upper_left16) = (i16::from(left), i16::from(up), i16::from(upper_left));
  let to_left = (up16 - upper_left16).abs();
  let to_up = (left16 - upper_left16).abs();
  let to_upper_left = (left16 + up16 - 2 * upper_left16).abs();

  if to_left <= to_up && to_left <= to_upper_left {
    left
  } else if to_up <= to_upper_left {
    up
  } else {
    upper_left
  }
}

#[cfg(test)]
mod tests {
  use png::{ColorType, Filter};

  use super::{Pixels, RowFilter, Scanlines};

  #[test]
  fn pixels_need_a_whole_row() {
    assert!(Pixels::rgba(&[], usize::MAX).is_none());
    assert!(Pixels::rgba(&[0; 8], 0).is_none());
    assert!(Pixels::rgba(&[0; 7], 1).is_none());
    assert!(Pixels::indexed(&[], 1).is_none());
    assert!(Pixels::rgb(&[0; 8], 2).is_some());
    assert!(Pixels::indexed(&[0; 6], 3).is_some());
  }

  fn photo(width: u32, height: u32, alpha: bool) -> Vec<u8> {
    (0..height)
      .flat_map(|y| {
        (0..width).flat_map(move |x| {
          let noise = (x.wrapping_mul(2654435761) ^ y.wrapping_mul(40503)) as u8;

          [
            (x as u8).wrapping_add(noise / 8),
            (y as u8).wrapping_add(noise / 4),
            noise,
            if alpha { 255 - noise / 2 } else { 255 },
          ]
        })
      })
      .collect()
  }

  /// What the png crate's adaptive filter writes for `rgba`, read back out of its IDAT.
  fn png_crate_scanlines(rgba: &[u8], width: u32, height: u32, keep_alpha: bool) -> Vec<u8> {
    let data: Vec<u8> = if keep_alpha {
      rgba.to_vec()
    } else {
      rgba
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|pixel| [pixel[0], pixel[1], pixel[2]])
        .collect()
    };
    let mut encoded = Vec::new();
    let mut encoder = png::Encoder::new(&mut encoded, width, height);

    encoder.set_color(if keep_alpha {
      ColorType::Rgba
    } else {
      ColorType::Rgb
    });
    encoder.set_filter(Filter::Adaptive);
    encoder
      .write_header()
      .unwrap()
      .write_image_data(&data)
      .unwrap();

    let mut stream = Vec::new();
    let mut at = 8;

    while at < encoded.len() {
      let len = u32::from_be_bytes(encoded[at..at + 4].try_into().unwrap()) as usize;

      if &encoded[at + 4..at + 8] == b"IDAT" {
        stream.extend_from_slice(&encoded[at + 8..at + 8 + len]);
      }
      at += 12 + len;
    }

    fdeflate::decompress_to_vec(&stream).unwrap()
  }

  #[test]
  fn adaptive_rows_match_the_png_crate() {
    // Rows within one pixel, and rows around the 256 bytes scored at a time.
    for width in [1, 2, 63, 64, 65, 85, 86, 97] {
      for keep_alpha in [false, true] {
        let rgba = photo(width, 23, keep_alpha);
        let mut ours = Vec::new();

        let pixels = if keep_alpha {
          Pixels::rgba(&rgba, width as usize)
        } else {
          Pixels::rgb(&rgba, width as usize)
        };
        Scanlines::new(pixels.unwrap(), true).append(
          0..23,
          &mut ours,
          &mut super::FilterRows::default(),
        );
        assert!(ours == png_crate_scanlines(&rgba, width, 23, keep_alpha));
      }
    }
  }

  #[test]
  fn blocks_of_the_largest_scores_add_up() {
    let (above, row) = ([0; 1024], [128; 1024]);
    let score = RowFilter::Up.apply(4, &above, &row, &mut [0; 1024], u64::MAX);

    assert_eq!(score, Some(128 * 1024));
  }

  #[test]
  fn a_range_from_mid_image_filters_as_the_whole_image_does() {
    let rgba = photo(40, 12, false);
    let scanlines = Scanlines::new(Pixels::rgb(&rgba, 40).unwrap(), true);
    let mut whole = Vec::new();
    let mut tail = Vec::new();

    scanlines.append(0..12, &mut whole, &mut super::FilterRows::default());
    scanlines.append(5..12, &mut tail, &mut super::FilterRows::default());
    assert!(tail == whole[5 * scanlines.len()..]);
  }
}
