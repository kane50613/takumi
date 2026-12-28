//! An image's rows as PNG scanlines: a filter-type byte, then the row filtered as
//! [PNG](https://www.w3.org/TR/png-3/#9Filters) defines.

use std::{mem::swap, ops::Range};

use png::ColorType;

/// The pixels an image's PNG data holds, one or more whole rows of them.
#[derive(Clone, Copy)]
pub struct Pixels<'a>(pub(super) Rows<'a>);

impl<'a> Pixels<'a> {
  /// Straight-alpha RGBA bytes `width` pixels to a row, written with their alpha, or none unless
  /// they make at least one whole row.
  pub fn rgba(rgba: &'a [u8], width: usize) -> Option<Self> {
    Self::four_channel(rgba, width, true)
  }

  /// RGBA bytes `width` pixels to a row, written without their alpha, or none unless they make at
  /// least one whole row.
  pub fn rgb(rgba: &'a [u8], width: usize) -> Option<Self> {
    Self::four_channel(rgba, width, false)
  }

  /// The PNG color type these pixels are written as, for the image header.
  pub(super) fn color_type(self) -> ColorType {
    match self.0 {
      Rows::Rgba {
        keep_alpha: true, ..
      } => ColorType::Rgba,
      Rows::Rgba { .. } => ColorType::Rgb,
      Rows::Indexed { .. } => ColorType::Indexed,
    }
  }

  fn four_channel(rgba: &'a [u8], width: usize, keep_alpha: bool) -> Option<Self> {
    whole_rows(rgba, width.checked_mul(4)?).then_some(Self(Rows::Rgba {
      rgba,
      width,
      keep_alpha,
    }))
  }

  /// Palette indices `width` pixels to a row, or none unless they make at least one whole row.
  pub fn indexed(indices: &'a [u8], width: usize) -> Option<Self> {
    whole_rows(indices, width).then_some(Self(Rows::Indexed { indices, width }))
  }
}

/// Whether `data` is one or more rows of `row_len` bytes.
fn whole_rows(data: &[u8], row_len: usize) -> bool {
  row_len > 0 && !data.is_empty() && data.len().is_multiple_of(row_len)
}

/// The rows behind [`Pixels`]: RGBA pixels written with alpha only when `keep_alpha`, or palette
/// indices, `width` to a row.
#[derive(Clone, Copy)]
pub(super) enum Rows<'a> {
  Rgba {
    rgba: &'a [u8],
    width: usize,
    keep_alpha: bool,
  },
  Indexed {
    indices: &'a [u8],
    width: usize,
  },
}

/// An image's rows as PNG scanlines, unfiltered or filtered adaptively.
pub(super) struct Scanlines<'a> {
  pixels: Rows<'a>,
  adaptive: bool,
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
  pub(super) fn new(pixels: Rows<'a>, adaptive: bool) -> Self {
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
  pub(super) fn append(&self, rows: Range<usize>, out: &mut Vec<u8>) {
    if !self.adaptive {
      for row in rows {
        out.push(0);
        self.pixels.extend_row(row, out);
      }
      return;
    }

    let bpp = self.pixels.bytes_per_pixel();
    let row_len = self.pixels.row_len();
    let mut previous = vec![0; row_len];
    let mut current = Vec::with_capacity(row_len);
    let mut best = vec![0; row_len];
    let mut trial = vec![0; row_len];

    if let Some(above) = rows.start.checked_sub(1) {
      previous.clear();
      self.pixels.extend_row(above, &mut previous);
    }
    for row in rows {
      current.clear();
      self.pixels.extend_row(row, &mut current);
      if current.len() >= 16
        && current[..16] == previous[..16]
        && current[row_len - 16..] == previous[row_len - 16..]
        && current == previous
      {
        out.push(RowFilter::Up as u8);
        out.resize(out.len() + row_len, 0);
        continue;
      }
      out.push(adaptive_filter(bpp, &previous, &current, &mut best, &mut trial) as u8);
      out.extend_from_slice(&best);
      swap(&mut previous, &mut current);
    }
  }
}

impl Rows<'_> {
  /// Each pair keeps one real vertical neighbour. The gaps between pairs expose
  /// variation across the image even when many consecutive rows are identical.
  pub(super) fn sample(self, out: &mut Vec<u8>) -> Rows<'_> {
    const PAIRS: usize = 6;
    let height = self.rows();
    let mut collect = |data: &[u8]| {
      let stride = data.len() / height;
      let pairs = height - 1;
      let mut selected = [usize::MAX; PAIRS];
      for i in 0..PAIRS.min(pairs) {
        let start = (2 * i + 1) * (pairs - 1) / (2 * PAIRS);
        let Some(y) = (start..pairs).chain(0..start).find(|&y| {
          !selected[..i].contains(&y)
            && data[y * stride..(y + 1) * stride] != data[(y + 1) * stride..(y + 2) * stride]
        }) else {
          break;
        };
        selected[i] = y;
        out.extend_from_slice(&data[y * stride..(y + 2) * stride]);
      }
      if out.is_empty() {
        out.extend_from_slice(&data[..height.min(PAIRS * 2) * stride]);
      }
    };
    match self {
      Self::Rgba {
        rgba,
        width,
        keep_alpha,
      } => {
        collect(rgba);
        Rows::Rgba {
          rgba: out,
          width,
          keep_alpha,
        }
      }
      Self::Indexed { indices, width } => {
        collect(indices);
        Rows::Indexed {
          indices: out,
          width,
        }
      }
    }
  }

  /// Bytes each pixel takes in a scanline.
  pub(super) fn bytes_per_pixel(self) -> usize {
    match self {
      Self::Rgba { keep_alpha, .. } => {
        if keep_alpha {
          4
        } else {
          3
        }
      }
      Self::Indexed { .. } => 1,
    }
  }

  /// Bytes in one row of pixels.
  fn row_len(self) -> usize {
    let width = match self {
      Self::Rgba { width, .. } | Self::Indexed { width, .. } => width,
    };

    width * self.bytes_per_pixel()
  }

  /// Rows of pixels.
  pub(super) fn width(self) -> usize {
    match self {
      Self::Rgba { width, .. } | Self::Indexed { width, .. } => width,
    }
  }

  pub(super) fn rows(self) -> usize {
    match self {
      Self::Rgba { rgba, width, .. } => rgba.len().checked_div(width * 4),
      Self::Indexed { indices, width } => indices.len().checked_div(width),
    }
    .unwrap_or(0)
  }

  /// Appends row `row`'s pixels.
  #[inline]
  #[optimize(speed)]
  fn extend_row(self, row: usize, out: &mut Vec<u8>) {
    match self {
      Self::Rgba {
        rgba,
        width,
        keep_alpha,
      } => {
        let pixels = &rgba[row * width * 4..(row + 1) * width * 4];

        if keep_alpha {
          out.extend_from_slice(pixels);
        } else {
          let start = out.len();

          out.resize(start + pixels.len() / 4 * 3, 0);
          for (rgb, pixel) in out[start..]
            .as_chunks_mut::<3>()
            .0
            .iter_mut()
            .zip(pixels.as_chunks::<4>().0)
          {
            *rgb = [pixel[0], pixel[1], pixel[2]];
          }
        }
      }
      Self::Indexed { indices, width } => {
        out.extend_from_slice(&indices[row * width..(row + 1) * width]);
      }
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

/// At most 128 per byte, so a block sums to at most 32,768 in a 16-bit lane.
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
  use zlib_rs::{InflateConfig, ReturnCode, decompress_slice};

  use super::{Pixels, RowFilter, Rows, SCORE_BLOCK, Scanlines};

  #[test]
  fn sample_uses_each_transition_once_even_across_long_flat_bands() {
    let mut pixels = [0; 100];
    pixels[45..95].fill(1);
    let mut out = Vec::new();
    let rows = Pixels::indexed(&pixels, 1).unwrap().0.sample(&mut out);
    assert_eq!(rows.rows(), 4);
    assert_eq!(out, [0, 1, 1, 0]);
  }

  #[test]
  fn identical_rows_still_sample_horizontal_detail() {
    for height in [1, 2, 100] {
      let pixels = [1, 2, 3].repeat(height);
      let mut out = Vec::new();
      Pixels::indexed(&pixels, 3).unwrap().0.sample(&mut out);
      assert!(!out.is_empty());
      assert!(pixels.starts_with(&out));
    }
  }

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

    let channels = if keep_alpha { 4 } else { 3 };
    let mut scanlines = vec![0; (width as usize * channels + 1) * height as usize];
    let (inflated, code) = decompress_slice(&mut scanlines, &stream, InflateConfig::default());

    assert!(matches!(code, ReturnCode::Ok));
    inflated.to_vec()
  }

  #[test]
  fn maximum_magnitudes_accumulate_across_score_blocks() {
    let len = 1 + 2 * SCORE_BLOCK;
    let mut out = vec![0; len];
    let previous = vec![0; len];
    let current = vec![128; len];
    let cost = len as u64 * 128;

    assert_eq!(
      RowFilter::Up.apply(1, &previous, &current, &mut out, cost),
      Some(cost)
    );
    assert_eq!(
      RowFilter::Up.apply(1, &previous, &current, &mut out, cost - 1),
      None
    );
  }

  #[test]
  fn adaptive_rows_match_the_png_crate() {
    // Rows within one pixel, and rows around the 256 bytes scored at a time.
    for width in [1, 2, 63, 64, 65, 85, 86, 97] {
      for keep_alpha in [false, true] {
        let rgba = photo(width, 23, keep_alpha);
        let mut ours = Vec::new();

        Scanlines::new(
          Rows::Rgba {
            rgba: &rgba,
            width: width as usize,
            keep_alpha,
          },
          true,
        )
        .append(0..23, &mut ours);
        assert!(ours == png_crate_scanlines(&rgba, width, 23, keep_alpha));
      }
    }
  }

  #[test]
  fn a_range_from_mid_image_filters_as_the_whole_image_does() {
    let rgba = photo(40, 12, false);
    let scanlines = Scanlines::new(
      Rows::Rgba {
        rgba: &rgba,
        width: 40,
        keep_alpha: false,
      },
      true,
    );
    let mut whole = Vec::new();
    let mut tail = Vec::new();

    scanlines.append(0..12, &mut whole);
    scanlines.append(5..12, &mut tail);
    assert!(tail == whole[5 * scanlines.len()..]);
  }
}
