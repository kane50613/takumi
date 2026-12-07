//! The RGB color spaces a gradient's colors pass through, Skia's `SkColorSpace`, and the stages
//! `SkColorSpaceXformSteps` appends to move a color from one to another.

use crate::{
  pipeline::Rgba,
  simd::{Baseline, FusedMulAdd},
  transfer_fn::transfer_stage,
};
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
      [red, green, blue] =
        [red, green, blue].map(|channel| transfer_stage(transfer_fn, channel, Baseline));
    }
    if let Some(matrix) = &self.gamut {
      [red, green, blue] = matrix_3x3(matrix, [red, green, blue], Baseline);
    }
    if let Some(transfer_fn) = &self.encode {
      [red, green, blue] =
        [red, green, blue].map(|channel| transfer_stage(transfer_fn, channel, Baseline));
    }

    [red, green, blue]
  }

  /// [`Self::apply`] as stages over `color`'s lanes.
  #[inline(always)]
  pub(super) fn apply_to(&self, color: &mut Rgba, mad: impl FusedMulAdd) {
    if let Some(transfer_fn) = &self.linearize {
      color.map_rgb(|channel, _| transfer_stage(transfer_fn, channel, mad));
    }
    if let Some(matrix) = &self.gamut {
      color.convert_rgb(|rgb| matrix_3x3(matrix, rgb, mad));
    }
    if let Some(transfer_fn) = &self.encode {
      color.map_rgb(|channel, _| transfer_stage(transfer_fn, channel, mad));
    }
  }
}

/// `matrix_3x3`: `rgb` under `m`, column-major.
#[inline(always)]
fn matrix_3x3(m: &[f32; 9], [red, green, blue]: [f32; 3], mad: impl FusedMulAdd) -> [f32; 3] {
  [
    mad.fused_mul_add(red, m[0], mad.fused_mul_add(green, m[3], blue * m[6])),
    mad.fused_mul_add(red, m[1], mad.fused_mul_add(green, m[4], blue * m[7])),
    mad.fused_mul_add(red, m[2], mad.fused_mul_add(green, m[5], blue * m[8])),
  ]
}
