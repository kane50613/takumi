//! The RGB color spaces a gradient's colors pass through, Skia's `SkColorSpace`, and the stages
//! `SkColorSpaceXformSteps` appends to move a color from one to another.

use color::ColorSpaceTag;
use takumi_core::skcms::{Matrix3x3, TransferFunction};

/// `SkColorSpace`: a transfer function, and the map from the linear values it gives to XYZ D50.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ColorSpace {
  transfer_fn: TransferFunction,
  to_xyz_d50: Matrix3x3,
}

impl ColorSpace {
  /// `SkColorSpace::MakeSRGB`.
  pub(super) const SRGB: Self = Self {
    transfer_fn: TransferFunction::SRGB,
    to_xyz_d50: Matrix3x3::SRGB,
  };
  /// `SkColorSpace::MakeSRGBLinear`.
  const SRGB_LINEAR: Self = Self {
    transfer_fn: TransferFunction::LINEAR,
    to_xyz_d50: Matrix3x3::SRGB,
  };

  /// `SkColorSpace::MakeRGB` of the RGB spaces `intermediate_color_space` names, by the tag of the
  /// space it stands for.
  pub(super) fn new(tag: ColorSpaceTag) -> Self {
    let rgb = |transfer_fn, to_xyz_d50| Self {
      transfer_fn,
      to_xyz_d50,
    };

    match tag {
      ColorSpaceTag::LinearSrgb => Self::SRGB_LINEAR,
      ColorSpaceTag::XyzD50 => rgb(TransferFunction::LINEAR, Matrix3x3::XYZ),
      ColorSpaceTag::DisplayP3 => rgb(TransferFunction::SRGB, Matrix3x3::DISPLAY_P3),
      ColorSpaceTag::Rec2020 => rgb(TransferFunction::REC2020, Matrix3x3::REC2020),
      ColorSpaceTag::ProphotoRgb => rgb(
        TransferFunction::PROPHOTO_RGB,
        Matrix3x3::prophoto_rgb().unwrap_or(Matrix3x3::SRGB),
      ),
      ColorSpaceTag::A98Rgb => rgb(TransferFunction::TWO_DOT_TWO, Matrix3x3::ADOBE_RGB),
      _ => Self::SRGB,
    }
  }

  /// `computeLazyDstFields`' inverse gamut, sRGB's where this one does not invert.
  fn inverse_gamut(&self) -> Matrix3x3 {
    self
      .to_xyz_d50
      .invert()
      .or_else(|| Matrix3x3::SRGB.invert())
      .unwrap_or(Matrix3x3::XYZ)
  }

  /// `computeLazyDstFields`' inverse transfer function, sRGB's where this one does not invert.
  fn inverse_transfer_fn(&self) -> TransferFunction {
    self
      .transfer_fn
      .invert()
      .or_else(|| TransferFunction::SRGB.invert())
      .unwrap_or(TransferFunction::LINEAR)
  }
}

/// `SkColorSpaceXformSteps` between unpremultiplied colors of two spaces, as the raster pipeline
/// stages it appends.
#[derive(Clone, Copy, Debug)]
pub(super) struct XformSteps {
  linearize: Option<TransferFunction>,
  /// `fSrcToDstMatrix`, column-major.
  gamut: Option<[f32; 9]>,
  encode: Option<TransferFunction>,
}

impl XformSteps {
  /// The steps from `source` to `destination`.
  pub(super) fn new(source: ColorSpace, destination: ColorSpace) -> Self {
    let mut steps = Self {
      linearize: None,
      gamut: None,
      encode: None,
    };

    if source == destination {
      return steps;
    }

    steps.linearize =
      (source.transfer_fn != TransferFunction::LINEAR).then_some(source.transfer_fn);
    steps.encode = (destination.transfer_fn != TransferFunction::LINEAR)
      .then(|| destination.inverse_transfer_fn());

    if source.to_xyz_d50 != destination.to_xyz_d50 {
      let Matrix3x3(m) = destination.inverse_gamut().concat(&source.to_xyz_d50);

      steps.gamut = Some([
        m[0][0], m[1][0], m[2][0], m[0][1], m[1][1], m[2][1], m[0][2], m[1][2], m[2][2],
      ]);
    }
    // Linearizing only to encode with the same curve does nothing.
    if steps.linearize.is_some()
      && steps.encode.is_some()
      && steps.gamut.is_none()
      && source.transfer_fn == destination.transfer_fn
    {
      steps.linearize = None;
      steps.encode = None;
    }

    steps
  }

  /// The stages `apply(SkRasterPipeline*)` appends, run on `rgb`.
  pub(super) fn apply(&self, [mut red, mut green, mut blue]: [f32; 3]) -> [f32; 3] {
    if let Some(transfer_fn) = &self.linearize {
      [red, green, blue] = [red, green, blue].map(|channel| transfer_stage(transfer_fn, channel));
    }
    if let Some(m) = &self.gamut {
      // `matrix_3x3`.
      [red, green, blue] = [
        red * m[0] + (green * m[3] + blue * m[6]),
        red * m[1] + (green * m[4] + blue * m[7]),
        red * m[2] + (green * m[5] + blue * m[8]),
      ];
    }
    if let Some(transfer_fn) = &self.encode {
      [red, green, blue] = [red, green, blue].map(|channel| transfer_stage(transfer_fn, channel));
    }

    [red, green, blue]
  }
}

/// The stage `appendTransferFunction` picks for `transfer_fn`: `gamma_` for a pure power and
/// `parametric` otherwise, each on the magnitude with the sign put back.
fn transfer_stage(transfer_fn: &TransferFunction, value: f32) -> f32 {
  let TransferFunction {
    g,
    a,
    b,
    c,
    d,
    e,
    f,
  } = *transfer_fn;
  let magnitude = value.abs();
  let pure_power = a == 1.0 && b == 0.0 && c == 0.0 && d == 0.0 && e == 0.0 && f == 0.0;
  let result = if pure_power {
    approx_powf(magnitude, g)
  } else if magnitude <= d {
    c * magnitude + f
  } else {
    approx_powf(a * magnitude + b, g) + e
  };

  f32::from_bits(result.to_bits() | (value.to_bits() & 0x8000_0000))
}

/// The raster pipeline's `approx_powf`.
fn approx_powf(x: f32, y: f32) -> f32 {
  if x == 0.0 || x == 1.0 {
    return x;
  }

  approx_pow2(approx_log2(x) * y)
}

/// The raster pipeline's `approx_log2`.
#[allow(clippy::excessive_precision)]
fn approx_log2(x: f32) -> f32 {
  let bits = x.to_bits();
  let e = bits as f32 * (1.0 / (1 << 23) as f32);
  let m = f32::from_bits((bits & 0x007f_ffff) | 0x3f00_0000);

  // `nmad(m, 1.498030302f, e - 124.225514990f)`.
  (e - 124.225_514_990 - m * 1.498_030_302) - 1.725_879_990 / (0.352_088_706_8 + m)
}

/// The raster pipeline's `approx_pow2`, rounding to the nearest bit pattern with ties to even as
/// its SIMD `round` does.
#[allow(clippy::excessive_precision)]
fn approx_pow2(x: f32) -> f32 {
  const INFINITY_BITS: f32 = 0x7f80_0000 as f32;

  let f = x - x.floor();
  let mut approx = (x + 121.274_057_500) - f * 1.490_129_070;

  approx += 27.728_023_300 / (4.842_525_68 - f);
  approx *= (1 << 23) as f32;
  approx = approx.clamp(0.0, INFINITY_BITS);

  f32::from_bits(approx.round_ties_even() as u32)
}
