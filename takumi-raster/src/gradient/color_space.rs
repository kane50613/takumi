//! `SkColorSpaceXformSteps` between the RGB color spaces a gradient's colors pass through, and the
//! stages it appends.

use takumi_core::{
  skcms::{Matrix3x3, TransferFunction},
  style::ColorSpace,
};

use crate::{
  pipeline::Rgba,
  transfer_fn::{transfer_stage, transfer_stage_chunks},
};

/// `SkColorSpace::MakeRGB` of `space`: its gamut and its transfer function, sRGB's for a space
/// that is not RGB.
fn sk_color_space(space: ColorSpace) -> (Matrix3x3, TransferFunction) {
  space
    .rgb()
    .unwrap_or((Matrix3x3::SRGB, TransferFunction::SRGB))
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
    let (source_gamut, source_transfer_fn) = sk_color_space(source);
    let (destination_gamut, destination_transfer_fn) = sk_color_space(destination);
    let mut steps = Self {
      linearize: None,
      gamut: None,
      encode: None,
    };

    if (source_gamut, source_transfer_fn) == (destination_gamut, destination_transfer_fn) {
      return steps;
    }

    steps.linearize =
      (source_transfer_fn != TransferFunction::LINEAR).then_some(source_transfer_fn);
    // `computeLazyDstFields`, which falls back on sRGB's inverses.
    steps.encode = (destination_transfer_fn != TransferFunction::LINEAR).then(|| {
      destination_transfer_fn
        .invert()
        .or_else(|| TransferFunction::SRGB.invert())
        .unwrap_or(TransferFunction::LINEAR)
    });

    if source_gamut != destination_gamut {
      let inverse_gamut = destination_gamut
        .invert()
        .or_else(|| Matrix3x3::SRGB.invert())
        .unwrap_or(Matrix3x3::XYZ);
      let Matrix3x3(m) = inverse_gamut.concat(&source_gamut);

      steps.gamut = Some([
        m[0][0], m[1][0], m[2][0], m[0][1], m[1][1], m[2][1], m[0][2], m[1][2], m[2][2],
      ]);
    }
    // Linearizing only to encode with the same curve does nothing.
    if steps.linearize.is_some()
      && steps.encode.is_some()
      && steps.gamut.is_none()
      && source_transfer_fn == destination_transfer_fn
    {
      steps.linearize = None;
      steps.encode = None;
    }

    steps
  }

  /// The stages `apply(SkRasterPipeline*)` appends, run on `rgb`.
  pub(super) fn apply(&self, mut rgb: [f32; 3]) -> [f32; 3] {
    if let Some(transfer_fn) = &self.linearize {
      transfer_stage(transfer_fn, &mut rgb);
    }
    if let Some(matrix) = &self.gamut {
      rgb = matrix_3x3(matrix, rgb);
    }
    if let Some(transfer_fn) = &self.encode {
      transfer_stage(transfer_fn, &mut rgb);
    }

    rgb
  }

  /// [`Self::apply`] as stages over `color`'s lanes.
  #[inline(always)]
  pub(super) fn apply_to(&self, color: &mut Rgba) {
    if let Some(transfer_fn) = &self.linearize {
      for channel in [&mut color.r, &mut color.g, &mut color.b] {
        transfer_stage_chunks(transfer_fn, std::slice::from_mut(channel));
      }
    }
    if let Some(matrix) = &self.gamut {
      color.convert_rgb(|rgb| matrix_3x3(matrix, rgb));
    }
    if let Some(transfer_fn) = &self.encode {
      for channel in [&mut color.r, &mut color.g, &mut color.b] {
        transfer_stage_chunks(transfer_fn, std::slice::from_mut(channel));
      }
    }
  }
}

/// `matrix_3x3`: `rgb` under `m`, column-major.
#[inline(always)]
fn matrix_3x3(m: &[f32; 9], [red, green, blue]: [f32; 3]) -> [f32; 3] {
  [
    red * m[0] + (green * m[3] + blue * m[6]),
    red * m[1] + (green * m[4] + blue * m[7]),
    red * m[2] + (green * m[5] + blue * m[8]),
  ]
}
