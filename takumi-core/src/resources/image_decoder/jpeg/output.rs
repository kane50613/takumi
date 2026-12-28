//! The components of a JPEG, brought to one size and converted to RGBA as Blink has
//! `libjpeg-turbo` do it.
//! <https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/platform/image-decoders/jpeg/jpeg_image_decoder.cc>

use super::{
  header::{Component, Frame, JpegColor},
  scan::Plane,
};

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

    Self {
      plane,
      width,
      height,
      stretch,
      blend: vec![0; width],
      row: vec![0; width * horizontal],
    }
  }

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
        for (out, &sample) in self
          .row
          .chunks_exact_mut(horizontal)
          .zip(self.plane.samples[(y / vertical) * self.plane.stride..].iter())
        {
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

  if let ([first, .., last], [out_first, inner @ .., out_last]) = (samples, out) {
    for (out, window) in inner.iter_mut().zip(samples.array_windows()) {
      let [left, near, right]: [T; 3] = *window;

      *out = [blend(near, left, false), blend(near, right, true)];
    }
    *out_first = [
      blend(*first, *first, false),
      blend(*first, samples[1], true),
    ];
    *out_last = [
      blend(*last, samples[samples.len() - 2], false),
      blend(*last, *last, true),
    ];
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

/// The picture as RGBA.
pub(super) fn into_rgba(planes: &[Plane], frame: &Frame, color: JpegColor) -> Vec<u8> {
  let mut rgba = vec![0; frame.width * frame.height * 4];
  let mut rows: Vec<Rows> = planes
    .iter()
    .zip(&frame.components)
    .map(|(plane, component)| Rows::new(plane, frame, component))
    .collect();

  for (y, out) in rgba.chunks_exact_mut(frame.width * 4).enumerate() {
    match rows.as_mut_slice() {
      [gray] => write_gray(out, gray.row(y)),
      [a, b, c] => write_color(out, [a.row(y), b.row(y), c.row(y)], color),
      [a, b, c, black] => {
        write_color(out, [a.row(y), b.row(y), c.row(y)], color);
        write_black(out, black.row(y), color == JpegColor::Ycck);
      }
      _ => {}
    }
  }

  rgba
}

#[optimize(speed)]
fn write_gray(out: &mut [u8], samples: &[u8]) {
  for (out, &gray) in out.as_chunks_mut::<4>().0.iter_mut().zip(samples) {
    *out = [gray, gray, gray, 255];
  }
}

#[optimize(speed)]
fn write_color(out: &mut [u8], [a, b, c]: [&[u8]; 3], color: JpegColor) {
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
