//! The components of a JPEG, brought to one size and converted to RGBA as Blink has
//! `libjpeg-turbo` do it.
//! <https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/platform/image-decoders/jpeg/jpeg_image_decoder.cc>

#[cfg(feature = "rayon")]
use rayon::prelude::*;

use super::{
  header::{Component, Frame, JpegColor},
  scan::Plane,
};
#[cfg(target_arch = "x86_64")]
use crate::cpu::dispatch;
use crate::resources::{
  image_buffer::ImageBuffer, image_decoder::DecodeTarget, image_resampler::resample_generated,
};

/// Minimum pixels before splitting RGBA conversion across `rayon` threads.
#[cfg(feature = "rayon")]
const PARALLEL_PIXELS: usize = 1 << 16;

/// Output rows per parallel RGBA band.
#[cfg(feature = "rayon")]
const RGBA_BAND_ROWS: usize = 32;

/// How the rows of a component stretch to the size of the picture.
#[derive(Clone, Copy)]
enum Stretch {
  None,
  /// Each output sample is three parts the nearest sample and one part the next nearest.
  /// <https://github.com/libjpeg-turbo/libjpeg-turbo/blob/main/src/jdsample.c>
  Double {
    horizontal: bool,
    vertical: bool,
  },
  Repeat {
    horizontal: usize,
    vertical: usize,
  },
}

/// Reads the rows of one component at the size of the picture.
struct Rows<'a> {
  plane: &'a Plane,
  width: usize,
  height: usize,
  stretch: Stretch,
  /// The row blended from the two nearest ones, times four.
  blend: Vec<u16>,
  row: Vec<u8>,
}

impl<'a> Rows<'a> {
  fn new(plane: &'a Plane, frame: &Frame, component: &Component) -> Self {
    let (width, height) = frame.sample_size(component);
    let horizontal = frame.max_horizontal / component.horizontal;
    let vertical = frame.max_vertical / component.vertical;
    let stretch = match (horizontal, vertical) {
      (1, 1) => Stretch::None,
      (2, 1 | 2) if width > 2 => Stretch::Double {
        horizontal: true,
        vertical: vertical == 2,
      },
      (1, 2) => Stretch::Double {
        horizontal: false,
        vertical: true,
      },
      _ => Stretch::Repeat {
        horizontal,
        vertical,
      },
    };
    let blend = if matches!(stretch, Stretch::Double { vertical: true, .. }) {
      vec![0; width]
    } else {
      Vec::new()
    };
    let row = if matches!(stretch, Stretch::None) {
      Vec::new()
    } else {
      vec![0; width * horizontal]
    };

    Self {
      plane,
      width,
      height,
      stretch,
      blend,
      row,
    }
  }

  #[inline(always)]
  #[allow(
    clippy::indexing_slicing,
    reason = "the complete padded plane and fixed block dimensions bound these pixel loops"
  )]
  fn samples(&self, y: usize) -> &'a [u8] {
    let start = y.min(self.height - 1) * self.plane.stride;

    &self.plane.samples[start..start + self.width]
  }

  #[optimize(speed)]
  fn row(&mut self, y: usize) -> &[u8] {
    match self.stretch {
      Stretch::None => return self.samples(y),
      Stretch::Repeat {
        horizontal,
        vertical,
      } => {
        let samples = self.samples(y / vertical);
        for (out, &sample) in self.row.chunks_exact_mut(horizontal).zip(samples) {
          out.fill(sample);
        }
      }
      Stretch::Double {
        horizontal: true,
        vertical: false,
      } => widen(self.samples(y), &mut self.row, |sum, is_right| {
        (sum + 1 + u16::from(is_right)) >> 2
      }),
      Stretch::Double { horizontal, .. } => {
        let near = self.samples(y / 2);
        let far = if y % 2 == 0 {
          self.samples((y / 2).saturating_sub(1))
        } else {
          self.samples(y / 2 + 1)
        };

        for ((sum, &near), &far) in self.blend.iter_mut().zip(near).zip(far) {
          *sum = u16::from(near) * 3 + u16::from(far);
        }
        if horizontal {
          widen(&self.blend, &mut self.row, |sum, is_right| {
            (sum + 8 - u16::from(is_right)) >> 4
          });
        } else {
          let bias = if y % 2 == 0 { 1 } else { 2 };

          for (out, sum) in self.row.iter_mut().zip(&self.blend) {
            *out = ((sum + bias) >> 2) as u8;
          }
        }
      }
    }

    &self.row
  }
}

/// Doubles the width of `samples`, three or more. `round` takes three parts of the nearest sample
/// with one of the next, and whether the output lies right of the nearest one.
#[inline(always)]
fn widen<T: Copy + Into<u16>>(samples: &[T], out: &mut [u8], round: impl Fn(u16, bool) -> u16) {
  let (out, _) = out.as_chunks_mut::<2>();
  let blend = |near: T, far: T, is_right| round(near.into() * 3 + far.into(), is_right) as u8;

  if let ([first, second, ..], [.., before_last, last], [out_first, inner @ .., out_last]) =
    (samples, samples, out)
  {
    for (out, window) in inner.iter_mut().zip(samples.array_windows()) {
      let [left, near, right]: [T; 3] = *window;

      *out = [blend(near, left, false), blend(near, right, true)];
    }
    *out_first = [blend(*first, *first, false), blend(*first, *second, true)];
    *out_last = [blend(*last, *before_last, false), blend(*last, *last, true)];
  }
}

/// `jdcolor.c`'s conversion, with its factors split so that each product fits 16-bit lanes.
/// <https://github.com/libjpeg-turbo/libjpeg-turbo/blob/main/src/jdcolor.c>
#[inline(always)]
fn rgb_from_ycc(y: u8, cb: u8, cr: u8) -> [u8; 3] {
  let (y, cb, cr) = (i16::from(y), i16::from(cb) - 128, i16::from(cr) - 128);
  let scale =
    |value: i16, by: i16| (((i32::from(2 * value) * i32::from(by)) >> 16) as i16 + 1) >> 1;
  let green = (i32::from(cb) * -22_554 + i32::from(cr) * 18_734 + (1 << 15)) >> 16;
  let clamp = |value: i16| value.clamp(0, 255) as u8;

  [
    clamp(y + cr + scale(cr, 26_345)),
    clamp(y - cr + green as i16),
    clamp(y + 2 * cb + scale(cb, -14_942)),
  ]
}

/// The color of ink samples, which JPEG files hold inverted.
#[inline(always)]
fn rgb_from_ink(ink: [u8; 3], black: u8) -> [u8; 3] {
  ink.map(|ink| (u16::from(ink) * u16::from(black) / 255) as u8)
}

fn make_rows<'a>(planes: &'a [Plane], frame: &Frame) -> Vec<Rows<'a>> {
  planes
    .iter()
    .zip(&frame.components)
    .map(|(plane, component)| Rows::new(plane, frame, component))
    .collect()
}

/// Writes contiguous RGBA rows starting at `start_y` into `out`.
#[cfg_attr(not(target_arch = "wasm32"), optimize(speed))]
fn write_rgba_band(
  rows: &mut [Rows<'_>],
  color: JpegColor,
  start_y: usize,
  width: usize,
  out: &mut [u8],
) {
  for (offset, dst) in out.chunks_exact_mut(width * 4).enumerate() {
    let y = start_y + offset;
    match rows {
      [gray] => write_gray(dst, gray.row(y)),
      [a, b, c] => write_color(dst, [a.row(y), b.row(y), c.row(y)], color),
      [a, b, c, black] => {
        write_color(dst, [a.row(y), b.row(y), c.row(y)], color);
        write_black(dst, black.row(y), color == JpegColor::Ycck);
      }
      _ => {}
    }
  }
}

/// The picture as RGBA.
pub(super) fn into_rgba(planes: &[Plane], frame: &Frame, color: JpegColor) -> Vec<u8> {
  let row_bytes = frame.width * 4;
  let mut rgba = vec![0; row_bytes * frame.height];

  #[cfg(feature = "rayon")]
  if frame.width.saturating_mul(frame.height) >= PARALLEL_PIXELS && frame.height >= RGBA_BAND_ROWS {
    rgba
      .par_chunks_mut(RGBA_BAND_ROWS * row_bytes)
      .enumerate()
      .for_each_init(
        || make_rows(planes, frame),
        |rows, (band, out_band)| {
          write_rgba_band(rows, color, band * RGBA_BAND_ROWS, frame.width, out_band);
        },
      );
    return rgba;
  }

  let mut rows = make_rows(planes, frame);
  write_rgba_band(&mut rows, color, 0, frame.width, &mut rgba);
  rgba
}

/// Converts and resamples directly from component planes in bands, avoiding a full-size RGBA buffer.
pub(super) fn into_scaled_rgba(
  planes: &[Plane],
  frame: &Frame,
  color: JpegColor,
  target: DecodeTarget,
) -> Option<ImageBuffer> {
  resample_generated(
    (frame.width as u32, frame.height as u32),
    (target.width, target.height),
    target.algorithm,
    || make_rows(planes, frame),
    |rows, start_y, _end_y, out| {
      write_rgba_band(rows, color, start_y, frame.width, out);
    },
  )
}

#[optimize(speed)]
fn write_gray(out: &mut [u8], samples: &[u8]) {
  for (out, &gray) in out.as_chunks_mut::<4>().0.iter_mut().zip(samples) {
    *out = [gray, gray, gray, 255];
  }
}

#[optimize(speed)]
fn write_color(out: &mut [u8], planes: [&[u8]; 3], color: JpegColor) {
  #[cfg(target_arch = "x86_64")]
  dispatch(
    #[inline(always)]
    || write_color_inner(out, planes, color),
  );

  #[cfg(not(target_arch = "x86_64"))]
  write_color_inner(out, planes, color);
}

#[optimize(speed)]
#[inline(always)]
fn write_color_inner(out: &mut [u8], [a, b, c]: [&[u8]; 3], color: JpegColor) {
  let samples = a.iter().zip(b).zip(c);
  let out = out.as_chunks_mut::<4>().0.iter_mut();

  if matches!(color, JpegColor::YCbCr | JpegColor::Ycck) {
    for (out, ((&y, &cb), &cr)) in out.zip(samples) {
      let [red, green, blue] = rgb_from_ycc(y, cb, cr);

      *out = [red, green, blue, 255];
    }
  } else {
    for (out, ((&red, &green), &blue)) in out.zip(samples) {
      *out = [red, green, blue, 255];
    }
  }
}

/// Darkens the ink in `out` by `black`. YCCK holds the ink's complement.
#[optimize(speed)]
fn write_black(out: &mut [u8], black: &[u8], is_complement: bool) {
  for (out, &black) in out.as_chunks_mut::<4>().0.iter_mut().zip(black) {
    let [a, b, c, _] = *out;
    let ink = if is_complement {
      [255 - a, 255 - b, 255 - c]
    } else {
      [a, b, c]
    };
    let [red, green, blue] = rgb_from_ink(ink, black);

    *out = [red, green, blue, 255];
  }
}
