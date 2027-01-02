//! An image's rows as PNG scanlines: a filter-type byte, then the row filtered as
//! [PNG](https://www.w3.org/TR/png-3/#9Filters) defines.

use std::{mem::swap, ops::Range};

use crate::{cpu::dispatch, resources::png_reader::ColorType};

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

  /// Collects up to four short strips of adjacent rows spread across the image, preserving
  /// vertical correlation for filters and match finders. Returns the packed sample buffer and how
  /// many full-image rows each sampled row represents.
  pub(super) fn sample_pairs(self) -> Option<(Vec<u8>, usize)> {
    let rows = self.rows();
    if rows <= super::ROW_STRIDE {
      return None;
    }
    let (strips, strip_rows) = if rows >= 128 { (4, 2) } else { (2, 2) };
    let sampled_rows = strips * strip_rows;
    let step = rows / strips;
    let mut data = Vec::with_capacity(sampled_rows * self.row_bytes);
    for strip in 0..strips {
      let row = (strip * step + step / 2).min(rows - strip_rows);
      for r in row..row + strip_rows {
        let start = r * self.stride;
        data.extend_from_slice(&self.data[start..start + self.row_bytes]);
      }
    }
    let scale = rows.div_ceil(sampled_rows);
    Some((data, scale))
  }

  /// Wraps a packed sample buffer produced by [`sample_pairs`](Self::sample_pairs).
  pub(super) fn with_data<'b>(self, data: &'b [u8]) -> Pixels<'b> {
    Pixels {
      data,
      row_bytes: self.row_bytes,
      stride: self.row_bytes,
      color: self.color,
    }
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

  #[cfg_attr(not(target_arch = "wasm32"), inline(always), optimize(speed))]
  fn extend_row(self, row: usize, out: &mut Vec<u8>) {
    let start = row * self.stride;
    let source = &self.data[start..start + self.row_bytes];
    if self.color != ColorType::Rgb {
      out.extend_from_slice(source);
      return;
    }
    let row_len = self.row_len();
    #[cfg(not(target_arch = "wasm32"))]
    {
      out.reserve(row_len);
      let (quads, tail) = source.as_chunks::<16>();
      pack_rgba_quads_to_rgb(quads, out);
      for pixel in tail.as_chunks::<4>().0 {
        out.extend_from_slice(&[pixel[0], pixel[1], pixel[2]]);
      }
    }
    #[cfg(target_arch = "wasm32")]
    {
      let base = out.len();
      out.resize(base + row_len, 0);
      for (dst, src) in out[base..]
        .as_chunks_mut::<3>()
        .0
        .iter_mut()
        .zip(source.as_chunks::<4>().0)
      {
        *dst = [src[0], src[1], src[2]];
      }
    }
  }
}

/// Packs 4-pixel RGBA quads into 12-byte RGB triples in 16-quad stack batches.
#[cfg(not(target_arch = "wasm32"))]
#[inline(always)]
fn pack_rgba_quads_to_rgb(quads: &[[u8; 16]], out: &mut Vec<u8>) {
  let mut buf = [0_u8; 16 * 12];
  for group in quads.chunks(16) {
    let mut n = 0;
    for src in group {
      let p0 = u32::from_le_bytes([src[0], src[1], src[2], 0]);
      let p1 = u32::from_le_bytes([src[4], src[5], src[6], 0]);
      let p2 = u32::from_le_bytes([src[8], src[9], src[10], 0]);
      let p3 = u32::from_le_bytes([src[12], src[13], src[14], 0]);
      buf[n..n + 4].copy_from_slice(&(p0 | (p1 << 24)).to_le_bytes());
      buf[n + 4..n + 8].copy_from_slice(&((p1 >> 8) | (p2 << 16)).to_le_bytes());
      buf[n + 8..n + 12].copy_from_slice(&((p2 >> 16) | (p3 << 8)).to_le_bytes());
      n += 12;
    }
    out.extend_from_slice(&buf[..n]);
  }
}

/// How PNG scanlines are filtered before DEFLATE compression.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum FilterMode {
  None = 0,
  Sub = 1,
  Adaptive = 2,
}

/// An image's rows as PNG scanlines, unfiltered, Sub-filtered, or filtered adaptively.
pub(super) struct Scanlines<'a> {
  pixels: Pixels<'a>,
  filter: FilterMode,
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
  /// The scanlines of `pixels`, filtered according to `filter`.
  pub(super) fn new(pixels: Pixels<'a>, filter: FilterMode) -> Self {
    Self { pixels, filter }
  }

  /// Bytes in one scanline, its filter-type byte included.
  pub(super) fn len(&self) -> usize {
    self.pixels.row_len() + 1
  }

  /// Appends the scanlines of `rows`. A filtered row reads the one before it, so a range that
  /// starts mid-image writes what the whole image would there.
  #[inline(never)]
  #[cfg_attr(not(target_arch = "wasm32"), optimize(speed))]
  pub(super) fn append(&self, rows: Range<usize>, out: &mut Vec<u8>, scratch: &mut FilterRows) {
    dispatch(
      #[inline(always)]
      || self.append_rows(rows, out, scratch),
    );
  }

  #[cfg_attr(not(target_arch = "wasm32"), inline(always))]
  fn append_rows(&self, rows: Range<usize>, out: &mut Vec<u8>, scratch: &mut FilterRows) {
    match self.filter {
      FilterMode::None => {
        for row in rows {
          out.push(0);
          self.pixels.extend_row(row, out);
        }
        return;
      }
      FilterMode::Sub => {
        let row_len = self.pixels.row_len();
        out.reserve(rows.len() * (row_len + 1));
        if self.pixels.color == ColorType::Rgb {
          append_sub_rgb(self.pixels, rows, out);
        } else {
          let bpp = self.pixels.color.channels();
          let head = bpp.min(row_len);
          for row in rows {
            let start = row * self.pixels.stride;
            let source = &self.pixels.data[start..start + self.pixels.row_bytes];
            out.push(RowFilter::Sub as u8);
            out.extend_from_slice(&source[..head]);
            for (&cur, &left) in source[head..].iter().zip(&source[..row_len - head]) {
              out.push(cur.wrapping_sub(left));
            }
          }
        }
        return;
      }
      FilterMode::Adaptive => {}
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

/// Writes Sub-filtered RGB scanlines from RGBA `pixels`.
#[cfg(not(target_arch = "wasm32"))]
#[inline(always)]
#[optimize(speed)]
fn append_sub_rgb(pixels: Pixels<'_>, rows: Range<usize>, out: &mut Vec<u8>) {
  let mut diff_rgba = [0_u8; 16 * 4];
  for row in rows {
    out.push(RowFilter::Sub as u8);
    let start = row * pixels.stride;
    let source = &pixels.data[start..start + pixels.row_bytes];
    let (chunks, tail) = source.as_chunks::<4>().0.as_chunks::<16>();
    let mut prev = [0_u8; 4];
    for chunk in chunks {
      for c in 0..4 {
        diff_rgba[c] = chunk[0][c].wrapping_sub(prev[c]);
      }
      let flat = chunk.as_flattened();
      for ((dst, &cur), &left) in diff_rgba[4..].iter_mut().zip(&flat[4..]).zip(&flat[..60]) {
        *dst = cur.wrapping_sub(left);
      }
      prev = chunk[15];
      pack_rgba_quads_to_rgb(diff_rgba.as_chunks::<16>().0, out);
    }
    for &pixel in tail {
      out.extend_from_slice(&[
        pixel[0].wrapping_sub(prev[0]),
        pixel[1].wrapping_sub(prev[1]),
        pixel[2].wrapping_sub(prev[2]),
      ]);
      prev = pixel;
    }
  }
}

/// Compact fast Sub-filtered RGB scanline writer for WebAssembly.
#[cfg(target_arch = "wasm32")]
#[inline(never)]
fn append_sub_rgb(pixels: Pixels<'_>, rows: Range<usize>, out: &mut Vec<u8>) {
  let row_len = pixels.row_len();
  for row in rows {
    out.push(RowFilter::Sub as u8);
    let base = out.len();
    out.resize(base + row_len, 0);
    let start = row * pixels.stride;
    let source = &pixels.data[start..start + pixels.row_bytes];
    let mut prev = [0_u8; 4];
    for (dst, &pixel) in out[base..]
      .as_chunks_mut::<3>()
      .0
      .iter_mut()
      .zip(source.as_chunks::<4>().0)
    {
      *dst = [
        pixel[0].wrapping_sub(prev[0]),
        pixel[1].wrapping_sub(prev[1]),
        pixel[2].wrapping_sub(prev[2]),
      ];
      prev = pixel;
    }
  }
}

/// Filters `current` into `best` as the png crate's `Filter::Adaptive` does: Up, Sub, Average and
/// Paeth in turn, keeping the last with the least summed magnitude, and stopping at a zero row.
#[cfg_attr(target_arch = "wasm32", inline(never))]
#[cfg_attr(not(target_arch = "wasm32"), inline(always), optimize(speed))]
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

/// Bytes filtered between checks of the running magnitude against the limit.
const SCORE_BLOCK: usize = 256;

impl RowFilter {
  /// Writes `current` filtered against `previous` into `out` and returns its summed magnitude, or
  /// `None` once that passes `limit`.
  #[cfg_attr(target_arch = "wasm32", inline(never))]
  #[cfg_attr(not(target_arch = "wasm32"), inline(always), optimize(speed))]
  fn apply(
    self,
    bpp: usize,
    previous: &[u8],
    current: &[u8],
    out: &mut [u8],
    limit: u64,
  ) -> Option<u64> {
    let len = current.len().min(out.len()).min(previous.len());
    let head = bpp.min(len);
    let mut cost = 0_u64;
    for i in 0..head {
      let pred = match self {
        Self::Up | Self::Paeth => previous[i],
        Self::Sub => 0,
        Self::Average => previous[i] >> 1,
      };
      let d = current[i].wrapping_sub(pred);
      out[i] = d;
      cost += u64::from(magnitude(d));
    }
    if cost > limit {
      return None;
    }
    let mut start = head;
    while start < len {
      let end = (start + SCORE_BLOCK).min(len);
      let mut block_cost = 0_u16;
      match self {
        Self::Up => {
          for ((o, &v), &u) in out[start..end]
            .iter_mut()
            .zip(&current[start..end])
            .zip(&previous[start..end])
          {
            *o = v.wrapping_sub(u);
            block_cost += magnitude(*o);
          }
        }
        Self::Sub => {
          for ((o, &v), &l) in out[start..end]
            .iter_mut()
            .zip(&current[start..end])
            .zip(&current[start - head..end - head])
          {
            *o = v.wrapping_sub(l);
            block_cost += magnitude(*o);
          }
        }
        Self::Average => {
          for (((o, &v), &l), &u) in out[start..end]
            .iter_mut()
            .zip(&current[start..end])
            .zip(&current[start - head..end - head])
            .zip(&previous[start..end])
          {
            *o = v.wrapping_sub(((u16::from(l) + u16::from(u)) >> 1) as u8);
            block_cost += magnitude(*o);
          }
        }
        Self::Paeth => {
          for ((((o, &v), &l), &u), &ul) in out[start..end]
            .iter_mut()
            .zip(&current[start..end])
            .zip(&current[start - head..end - head])
            .zip(&previous[start..end])
            .zip(&previous[start - head..end - head])
          {
            *o = v.wrapping_sub(paeth(l, u, ul));
            block_cost += magnitude(*o);
          }
        }
      }
      cost += u64::from(block_cost);
      if cost > limit {
        return None;
      }
      start = end;
    }
    Some(cost)
  }
}

/// The Paeth predictor: whichever of `left`, `up` and `upper_left` lies nearest their gradient.
#[inline(always)]
fn paeth(left: u8, up: u8, upper_left: u8) -> u8 {
  let a = i16::from(left);
  let b = i16::from(up);
  let c = i16::from(upper_left);
  let pa = (b - c).abs();
  let pb = (a - c).abs();
  let pc = (a + b - c - c).abs();

  if pa <= pb && pa <= pc {
    left
  } else if pb <= pc {
    up
  } else {
    upper_left
  }
}

/// Distance of a filtered byte from zero modulo 256, as a `u16` so blocks sum without widening.
#[inline(always)]
fn magnitude(byte: u8) -> u16 {
  u16::from((byte as i8).unsigned_abs())
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn paeth_breaks_ties_left_then_up_then_upper_left() {
    assert_eq!(paeth(10, 20, 30), 10);
    assert_eq!(paeth(10, 10, 10), 10);
    assert_eq!(paeth(10, 30, 20), 20);
    assert_eq!(paeth(255, 0, 128), 128);
  }

  #[test]
  fn sub_rgb_matches_adaptive_sub() {
    let rgba: Vec<u8> = (0..128_u8)
      .flat_map(|i| {
        [
          i.wrapping_mul(3),
          i.wrapping_mul(7),
          i.wrapping_mul(11),
          255,
        ]
      })
      .collect();
    let pixels = Pixels::rgb(&rgba, 32).unwrap();
    let mut sub_out = Vec::new();
    let mut scratch = FilterRows::default();
    Scanlines::new(pixels, FilterMode::Sub).append(0..4, &mut sub_out, &mut scratch);

    let mut expected = Vec::new();
    for row in 0..4 {
      let mut rgb = Vec::new();
      pixels.extend_row(row, &mut rgb);
      let mut filtered = vec![0_u8; rgb.len()];
      let zeros = vec![0_u8; rgb.len()];
      RowFilter::Sub
        .apply(3, &zeros, &rgb, &mut filtered, u64::MAX)
        .unwrap();
      expected.push(RowFilter::Sub as u8);
      expected.extend_from_slice(&filtered);
    }
    assert_eq!(sub_out, expected);
  }
}
