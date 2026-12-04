//! Conversions between sRGB and linear RGB, the color filters of `color-interpolation-filters`.

use std::{array, sync::OnceLock};

use takumi_core::{style::Color, svg_filter::ColorSpace};

use crate::blend::unorm_to_byte;

use super::{BYTE_TO_FLOAT, CHUNK, ColorFilter, ColorFilters, Lanes};

/// Each color byte by alpha, converted into `space` as `ColorFilter::Space` converts it, so a lone
/// conversion looks up what it would compute.
pub(super) fn space_table(space: ColorSpace) -> &'static [[u8; 256]; 256] {
  static TO_LINEAR: OnceLock<Box<[[u8; 256]; 256]>> = OnceLock::new();
  static TO_SRGB: OnceLock<Box<[[u8; 256]; 256]>> = OnceLock::new();

  let cell = match space {
    ColorSpace::LinearRgb => &TO_LINEAR,
    ColorSpace::Srgb => &TO_SRGB,
  };

  cell.get_or_init(|| {
    let filters = ColorFilters(vec![ColorFilter::Space(space)]);
    let mut lanes = Lanes::default();
    let mut table = Box::new([[0; 256]; 256]);

    for (alpha, row) in table.iter_mut().enumerate() {
      let mut pixels: [[u8; 4]; 256] = array::from_fn(|byte| [byte as u8, 0, 0, alpha as u8]);

      for chunk in pixels.chunks_mut(CHUNK) {
        filters.run_chunk(&mut lanes, chunk);
      }

      *row = pixels.map(|pixel| pixel[0]);
    }

    table
  })
}

/// The sRGB `color` converted into this space, as Blink's `AdaptColorToOperatingInterpolationSpace`
/// runs the conversion filter on it.
pub(crate) fn convert_color(space: ColorSpace, Color([red, green, blue, alpha]): Color) -> Color {
  match space {
    ColorSpace::Srgb => Color([red, green, blue, alpha]),
    ColorSpace::LinearRgb => {
      let [red, green, blue, _] = SRGB_TO_LINEAR
        .on_colors([red, green, blue, alpha].map(|channel| f32::from(channel) * BYTE_TO_FLOAT));

      Color([
        unorm_to_byte(red),
        unorm_to_byte(green),
        unorm_to_byte(blue),
        alpha,
      ])
    }
  }
}

/// An `skcms_TransferFunction`, as Skia's `parametric` raster stage evaluates it.
pub(super) struct TransferFunction {
  g: f32,
  a: f32,
  b: f32,
  c: f32,
  d: f32,
  e: f32,
  f: f32,
}

/// The sRGB curve in `skcms_sRGB_profile`.
pub(super) const SRGB_TO_LINEAR: TransferFunction = TransferFunction {
  g: 2.4,
  a: (1.0 / 1.055_f64) as f32,
  b: (0.055 / 1.055_f64) as f32,
  c: (1.0 / 12.92_f64) as f32,
  d: 0.04045,
  e: 0.0,
  f: 0.0,
};

/// `skcms_sRGB_Inverse_TransferFunction`.
pub(super) const LINEAR_TO_SRGB: TransferFunction = TransferFunction {
  g: 0.416_666_66,
  a: 1.137_283_3,
  b: -0.0,
  c: 12.92,
  d: 0.003_130_805,
  e: -0.054_969_788,
  f: -0.0,
};

impl TransferFunction {
  /// The curve on the color channels of a straight color, leaving alpha.
  fn on_colors(&self, [red, green, blue, alpha]: [f32; 4]) -> [f32; 4] {
    [
      self.evaluate(red),
      self.evaluate(green),
      self.evaluate(blue),
      alpha,
    ]
  }

  pub(super) fn evaluate(&self, value: f32) -> f32 {
    let magnitude = value.abs();
    let result = if magnitude <= self.d {
      self.c * magnitude + self.f
    } else {
      approx_powf(self.a * magnitude + self.b, self.g) + self.e
    };

    result.copysign(value)
  }
}

/// Skia's `approx_powf`, which Chrome's color conversions run on.
fn approx_powf(x: f32, y: f32) -> f32 {
  if x == 0.0 || x == 1.0 {
    x
  } else {
    approx_pow2(approx_log2(x) * y)
  }
}

/// Skia's `approx_log2`.
fn approx_log2(x: f32) -> f32 {
  let bits = x.to_bits();
  let exponent = bits as f32 * (1.0 / (1 << 23) as f32);
  let mantissa = f32::from_bits((bits & 0x007f_ffff) | 0x3f00_0000);

  (exponent - 124.225_52 - mantissa * 1.498_030_3) - 1.725_88 / (0.352_088_72 + mantissa)
}

/// Skia's `approx_pow2`.
fn approx_pow2(x: f32) -> f32 {
  let fraction = x - x.floor();
  let mut approx = x + 121.274_055 - fraction * 1.490_129_1;

  approx += 27.728_024 / (4.842_525_7 - fraction);
  approx *= (1 << 23) as f32;
  approx = approx.max(0.0).min(0x7f80_0000_u32 as f32);

  f32::from_bits(approx.round_ties_even() as u32)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn approx_powf_stays_near_powf() {
    for x in (1..=100).map(|step| step as f32 / 100.0) {
      for y in [0.416_666_66, 2.4] {
        let error = (approx_powf(x, y) - x.powf(y)).abs();

        assert!(error < 1.0 / 1024.0, "{x}^{y} is off by {error}");
      }
    }
  }

  #[test]
  fn a_round_trip_through_linear_keeps_every_byte() {
    let filters = ColorFilters(vec![
      ColorFilter::Space(ColorSpace::LinearRgb),
      ColorFilter::Space(ColorSpace::Srgb),
    ]);

    for byte in 0..=u8::MAX {
      let mut pixels = [[byte, byte, byte, 255]];

      filters.apply(&mut pixels);

      assert!(
        pixels[0][0].abs_diff(byte) <= 1,
        "{byte} became {}",
        pixels[0][0]
      );
    }
  }
}
