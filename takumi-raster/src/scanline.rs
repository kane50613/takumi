//! An image's rows as PNG scanlines: a filter-type byte, then the row filtered as
//! [PNG](https://www.w3.org/TR/png-3/#9Filters) defines.

use std::{mem::swap, ops::Range};

use crate::Bitmap;

/// Reusable scratch buffers for adaptive PNG row filtering, kept across batches in a segment.
#[derive(Default)]
pub(crate) struct ScanlineScratch {
  previous_row: Option<usize>,
  previous: Vec<u8>,
  current: Vec<u8>,
  best: Vec<u8>,
  trial: Vec<u8>,
}

/// The pixels an image's PNG data holds.
#[derive(Clone, Copy)]
pub(crate) enum Pixels<'a> {
  /// RGBA pixels, written with alpha only when `keep_alpha`.
  Rgba { image: &'a Bitmap, keep_alpha: bool },
  /// One palette index per pixel, `width` to a row.
  Indexed { indices: &'a [u8], width: usize },
}

/// An image's rows as PNG scanlines, unfiltered or filtered adaptively.
pub(crate) struct Scanlines<'a> {
  pixels: Pixels<'a>,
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
  pub(crate) fn new(pixels: Pixels<'a>, adaptive: bool) -> Self {
    Self { pixels, adaptive }
  }

  /// Bytes in one scanline, its filter-type byte included.
  pub(crate) fn len(&self) -> usize {
    self.pixels.row_len() + 1
  }

  /// Appends the scanlines of `rows`. A filtered row reads the one before it, so a range that
  /// starts mid-image writes what the whole image would there.
  #[cfg(test)]
  pub(crate) fn append(&self, rows: Range<usize>, out: &mut Vec<u8>) {
    let mut scratch = ScanlineScratch::default();
    self.append_with_scratch(rows, &mut scratch, out);
  }

  /// Appends the scanlines of `rows`, reusing `scratch` across consecutive batches.
  pub(crate) fn append_with_scratch(
    &self,
    rows: Range<usize>,
    scratch: &mut ScanlineScratch,
    out: &mut Vec<u8>,
  ) {
    if !self.adaptive {
      for row in rows {
        out.push(0);
        self.pixels.extend_row(row, out);
      }
      return;
    }

    let bpp = self.pixels.bytes_per_pixel();
    let row_len = self.pixels.row_len();
    let ScanlineScratch {
      previous_row,
      previous,
      current,
      best,
      trial,
    } = scratch;

    best.resize(row_len, 0);
    trial.resize(row_len, 0);

    match rows.start.checked_sub(1) {
      Some(above) if *previous_row == Some(above) && previous.len() == row_len => {}
      Some(above) => {
        previous.clear();
        self.pixels.extend_row(above, previous);
      }
      None => {
        previous.clear();
        previous.resize(row_len, 0);
      }
    }

    for row in rows {
      current.clear();
      self.pixels.extend_row(row, current);
      out.push(adaptive_filter(bpp, previous, current, best, trial) as u8);
      out.extend_from_slice(best);
      swap(previous, current);
      *previous_row = Some(row);
    }
  }
}

impl<'a> Pixels<'a> {
  /// Bytes each pixel takes in a scanline.
  pub(crate) fn bytes_per_pixel(self) -> usize {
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
      Self::Rgba { image, .. } => image.width() as usize,
      Self::Indexed { width, .. } => width,
    };

    width * self.bytes_per_pixel()
  }

  /// Appends row `row`'s pixels.
  fn extend_row(self, row: usize, out: &mut Vec<u8>) {
    match self {
      Self::Rgba { image, keep_alpha } => {
        let pixels = image.row(row);

        if keep_alpha {
          out.extend_from_slice(pixels);
        } else {
          let start = out.len();
          let rgb_len = pixels.len() / 4 * 3;
          out.resize(start + rgb_len, 0);
          strip_alpha_row(pixels, &mut out[start..start + rgb_len]);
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
    let Some(cost) = filter.apply_and_score(bpp, previous, current, trial, least) else {
      continue;
    };

    if cost <= least {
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
  /// Writes `current` filtered against `previous` into `out`, returning its summed signed
  /// magnitude, or `None` early as soon as the partial sum strictly exceeds `limit`.
  fn apply_and_score(
    self,
    bpp: usize,
    previous: &[u8],
    current: &[u8],
    out: &mut [u8],
    limit: u64,
  ) -> Option<u64> {
    let len = current.len();
    if len == 0 {
      return Some(0);
    }

    match self {
      Self::Up => filter_up_and_score(previous, current, out, limit),
      Self::Sub => filter_sub_and_score(bpp, current, out, limit),
      Self::Average => filter_average_and_score(bpp, previous, current, out, limit),
      Self::Paeth => filter_paeth_and_score(bpp, previous, current, out, limit),
    }
  }
}

#[inline(always)]
fn byte_mag(b: u8) -> u64 {
  u64::from((b as i8).unsigned_abs())
}

fn filter_up_and_score(previous: &[u8], current: &[u8], out: &mut [u8], limit: u64) -> Option<u64> {
  #[cfg(target_arch = "aarch64")]
  let len = current.len();
  let mut cost = 0u64;
  #[cfg_attr(not(target_arch = "aarch64"), allow(unused_mut))]
  let mut i = 0;

  #[cfg(target_arch = "aarch64")]
  {
    use std::arch::aarch64::*;

    // SAFETY: `i + 16 <= len` guarantees 16-byte loads from `current`/`previous` and stores to `out`.
    unsafe {
      let cp = current.as_ptr();
      let pp = previous.as_ptr();
      let op = out.as_mut_ptr();

      while i + 16 <= len {
        let end = (i + 256).min(len & !15);
        let mut acc = vdupq_n_u32(0);
        while i < end {
          let diff = vsubq_u8(vld1q_u8(cp.add(i)), vld1q_u8(pp.add(i)));
          vst1q_u8(op.add(i), diff);
          let abs = vreinterpretq_u8_s8(vabsq_s8(vreinterpretq_s8_u8(diff)));
          acc = vpadalq_u16(acc, vpaddlq_u8(abs));
          i += 16;
        }
        cost += u64::from(vaddvq_u32(acc));
        if cost > limit {
          return None;
        }
      }
    }
  }

  for ((o, &c), &p) in out[i..].iter_mut().zip(&current[i..]).zip(&previous[i..]) {
    let diff = c.wrapping_sub(p);
    *o = diff;
    cost += byte_mag(diff);
  }
  (cost <= limit).then_some(cost)
}

fn filter_sub_and_score(bpp: usize, current: &[u8], out: &mut [u8], limit: u64) -> Option<u64> {
  let len = current.len();
  let mut cost = 0u64;
  for k in 0..bpp {
    let v = current[k];
    out[k] = v;
    cost += byte_mag(v);
  }
  if cost > limit {
    return None;
  }

  #[cfg_attr(not(target_arch = "aarch64"), allow(unused_mut))]
  let mut i = bpp;

  #[cfg(target_arch = "aarch64")]
  {
    use std::arch::aarch64::*;

    // SAFETY: `i >= bpp` and `i + 16 <= len` guarantee valid 16-byte loads at `i` and `i - bpp`,
    // and 16-byte stores at `i`.
    unsafe {
      let cp = current.as_ptr();
      let op = out.as_mut_ptr();

      while i + 16 <= len {
        let end = i + (((len - i) & !15).min(256));
        let mut acc = vdupq_n_u32(0);
        while i < end {
          let diff = vsubq_u8(vld1q_u8(cp.add(i)), vld1q_u8(cp.add(i - bpp)));
          vst1q_u8(op.add(i), diff);
          let abs = vreinterpretq_u8_s8(vabsq_s8(vreinterpretq_s8_u8(diff)));
          acc = vpadalq_u16(acc, vpaddlq_u8(abs));
          i += 16;
        }
        cost += u64::from(vaddvq_u32(acc));
        if cost > limit {
          return None;
        }
      }
    }
  }

  for k in i..len {
    let diff = current[k].wrapping_sub(current[k - bpp]);
    out[k] = diff;
    cost += byte_mag(diff);
  }
  (cost <= limit).then_some(cost)
}

fn filter_average_and_score(
  bpp: usize,
  previous: &[u8],
  current: &[u8],
  out: &mut [u8],
  limit: u64,
) -> Option<u64> {
  let len = current.len();
  let mut cost = 0u64;
  for k in 0..bpp {
    let diff = current[k].wrapping_sub(previous[k] >> 1);
    out[k] = diff;
    cost += byte_mag(diff);
  }
  if cost > limit {
    return None;
  }

  #[cfg_attr(not(target_arch = "aarch64"), allow(unused_mut))]
  let mut i = bpp;

  #[cfg(target_arch = "aarch64")]
  {
    use std::arch::aarch64::*;

    // SAFETY: `i >= bpp` and `i + 16 <= len` guarantee valid 16-byte loads at `current[i]`,
    // `current[i - bpp]`, and `previous[i]`, and 16-byte stores to `out[i]`.
    unsafe {
      let cp = current.as_ptr();
      let pp = previous.as_ptr();
      let op = out.as_mut_ptr();

      while i + 16 <= len {
        let end = i + (((len - i) & !15).min(256));
        let mut acc = vdupq_n_u32(0);
        while i < end {
          let cur = vld1q_u8(cp.add(i));
          let left = vld1q_u8(cp.add(i - bpp));
          let up = vld1q_u8(pp.add(i));
          let avg = vhaddq_u8(left, up);
          let diff = vsubq_u8(cur, avg);
          vst1q_u8(op.add(i), diff);
          let abs = vreinterpretq_u8_s8(vabsq_s8(vreinterpretq_s8_u8(diff)));
          acc = vpadalq_u16(acc, vpaddlq_u8(abs));
          i += 16;
        }
        cost += u64::from(vaddvq_u32(acc));
        if cost > limit {
          return None;
        }
      }
    }
  }

  for k in i..len {
    let diff =
      current[k].wrapping_sub(((u16::from(current[k - bpp]) + u16::from(previous[k])) >> 1) as u8);
    out[k] = diff;
    cost += byte_mag(diff);
  }
  (cost <= limit).then_some(cost)
}

fn filter_paeth_and_score(
  bpp: usize,
  previous: &[u8],
  current: &[u8],
  out: &mut [u8],
  limit: u64,
) -> Option<u64> {
  let len = current.len();
  let mut cost = 0u64;
  for k in 0..bpp {
    let diff = current[k].wrapping_sub(previous[k]);
    out[k] = diff;
    cost += byte_mag(diff);
  }
  if cost > limit {
    return None;
  }

  #[cfg_attr(not(target_arch = "aarch64"), allow(unused_mut))]
  let mut i = bpp;

  #[cfg(target_arch = "aarch64")]
  {
    use std::arch::aarch64::*;

    #[inline(always)]
    unsafe fn paeth8(left: uint8x8_t, up: uint8x8_t, upper_left: uint8x8_t) -> uint8x8_t {
      // SAFETY: NEON is always available on `aarch64`.
      unsafe {
        let a = vreinterpretq_s16_u16(vmovl_u8(left));
        let b = vreinterpretq_s16_u16(vmovl_u8(up));
        let c = vreinterpretq_s16_u16(vmovl_u8(upper_left));
        let pa = vabdq_s16(b, c);
        let pb = vabdq_s16(a, c);
        let pc = vabdq_s16(vaddq_s16(a, b), vaddq_s16(c, c));
        let take_a = vandq_u16(vcleq_s16(pa, pb), vcleq_s16(pa, pc));
        let take_b = vcleq_s16(pb, pc);
        let pred = vbslq_s16(take_a, a, vbslq_s16(take_b, b, c));
        vmovn_u16(vreinterpretq_u16_s16(pred))
      }
    }

    // SAFETY: `i >= bpp` and `i + 16 <= len` guarantee valid 16-byte loads at `i` and `i - bpp`
    // in `current` and `previous`, and 16-byte stores to `out[i]`.
    unsafe {
      let cp = current.as_ptr();
      let pp = previous.as_ptr();
      let op = out.as_mut_ptr();

      while i + 16 <= len {
        let end = i + (((len - i) & !15).min(256));
        let mut acc = vdupq_n_u32(0);
        while i < end {
          let cur = vld1q_u8(cp.add(i));
          let left = vld1q_u8(cp.add(i - bpp));
          let up = vld1q_u8(pp.add(i));
          let ul = vld1q_u8(pp.add(i - bpp));

          let p_lo = paeth8(vget_low_u8(left), vget_low_u8(up), vget_low_u8(ul));
          let p_hi = paeth8(vget_high_u8(left), vget_high_u8(up), vget_high_u8(ul));
          let diff = vsubq_u8(cur, vcombine_u8(p_lo, p_hi));
          vst1q_u8(op.add(i), diff);
          let abs = vreinterpretq_u8_s8(vabsq_s8(vreinterpretq_s8_u8(diff)));
          acc = vpadalq_u16(acc, vpaddlq_u8(abs));
          i += 16;
        }
        cost += u64::from(vaddvq_u32(acc));
        if cost > limit {
          return None;
        }
      }
    }
  }

  for k in i..len {
    let diff = current[k].wrapping_sub(paeth(current[k - bpp], previous[k], previous[k - bpp]));
    out[k] = diff;
    cost += byte_mag(diff);
  }
  (cost <= limit).then_some(cost)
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

fn strip_alpha_row_scalar(rgba: &[u8], rgb: &mut [u8]) {
  for (dst, pixel) in rgb
    .as_chunks_mut::<3>()
    .0
    .iter_mut()
    .zip(rgba.as_chunks::<4>().0)
  {
    *dst = [pixel[0], pixel[1], pixel[2]];
  }
}

/// Strips the alpha channel from packed RGBA bytes into packed RGB bytes.
fn strip_alpha_row(rgba: &[u8], rgb: &mut [u8]) {
  #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
  {
    use std::arch::aarch64::{uint8x16x3_t, vld4q_u8, vst3q_u8};
    let (rgba_64, rgba_tail) = rgba.as_chunks::<64>();
    let (rgb_48, rgb_tail) = rgb.as_chunks_mut::<48>();

    // SAFETY: NEON is baseline on aarch64 and each chunk is 64 / 48 bytes.
    unsafe {
      for (dst, src) in rgb_48.iter_mut().zip(rgba_64) {
        let channels = vld4q_u8(src.as_ptr());
        vst3q_u8(
          dst.as_mut_ptr(),
          uint8x16x3_t(channels.0, channels.1, channels.2),
        );
      }
    }
    strip_alpha_row_scalar(rgba_tail, rgb_tail);
  }
  #[cfg(not(all(target_arch = "aarch64", target_endian = "little")))]
  strip_alpha_row_scalar(rgba, rgb);
}

#[cfg(test)]
mod tests {
  use crate::Bitmap;
  use png::{ColorType, Filter};
  use zlib_rs::{InflateConfig, ReturnCode, decompress_slice};

  use super::{Pixels, Scanlines};

  fn photo(width: u32, height: u32, alpha: bool) -> Bitmap {
    Bitmap::from_fn(width, height, |x, y| {
      let noise = (x.wrapping_mul(2654435761) ^ y.wrapping_mul(40503)) as u8;

      [
        (x as u8).wrapping_add(noise / 8),
        (y as u8).wrapping_add(noise / 4),
        noise,
        if alpha { 255 - noise / 2 } else { 255 },
      ]
    })
  }

  /// What the png crate's adaptive filter writes for `rgba`, read back out of its IDAT.
  fn png_crate_scanlines(rgba: &Bitmap, keep_alpha: bool) -> Vec<u8> {
    let data: Vec<u8> = if keep_alpha {
      rgba.as_raw().to_vec()
    } else {
      rgba
        .as_raw()
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|pixel| [pixel[0], pixel[1], pixel[2]])
        .collect()
    };
    let mut encoded = Vec::new();
    let mut encoder = png::Encoder::new(&mut encoded, rgba.width(), rgba.height());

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
    let mut scanlines = vec![0; (rgba.width() as usize * channels + 1) * rgba.height() as usize];
    let (inflated, code) = decompress_slice(&mut scanlines, &stream, InflateConfig::default());

    assert!(matches!(code, ReturnCode::Ok));
    inflated.to_vec()
  }

  #[test]
  fn adaptive_rows_match_the_png_crate() {
    for keep_alpha in [false, true] {
      let rgba = photo(97, 23, keep_alpha);
      let mut ours = Vec::new();

      Scanlines::new(
        Pixels::Rgba {
          image: &rgba,
          keep_alpha,
        },
        true,
      )
      .append(0..23, &mut ours);
      assert!(ours == png_crate_scanlines(&rgba, keep_alpha));
    }
  }

  #[test]
  fn a_range_from_mid_image_filters_as_the_whole_image_does() {
    let rgba = photo(40, 12, false);
    let scanlines = Scanlines::new(
      Pixels::Rgba {
        image: &rgba,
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
