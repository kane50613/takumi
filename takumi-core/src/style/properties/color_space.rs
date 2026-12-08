//! Blink's `Color::ColorSpace` and the conversions between the spaces, from
//! `ui/gfx/color_conversions.cc` over the [skcms](crate::skcms) port.
//! <https://source.chromium.org/chromium/chromium/src/+/main:ui/gfx/color_conversions.cc>

use std::f32::consts::PI;

use crate::skcms::{Matrix3x3, TransferFunction};

/// The D50 white point `gfx`'s Lab conversions take.
const D50: [f32; 3] = [0.9642, 1.0, 0.8251];

/// `gfx`'s `kXYZD65_to_LMS`.
#[allow(clippy::excessive_precision)]
const XYZ_D65_TO_LMS: Matrix3x3 = Matrix3x3([
  [0.8190224432164319, 0.3619062562801221, -0.12887378261216414],
  [0.0329836671980271, 0.9292868468965546, 0.03614466816999844],
  [
    0.048177199566046255,
    0.26423952494422764,
    0.6335478258136937,
  ],
]);

/// `gfx`'s `kOklab_to_LMS`.
#[allow(clippy::excessive_precision)]
const OKLAB_TO_LMS: Matrix3x3 = Matrix3x3([
  [
    0.99999999845051981432,
    0.39633779217376785678,
    0.21580375806075880339,
  ],
  [
    1.0000000088817607767,
    -0.1055613423236563494,
    -0.063854174771705903402,
  ],
  [
    1.0000000546724109177,
    -0.089484182094965759684,
    -1.2914855378640917399,
  ],
]);

/// Blink's `Color::ColorSpace`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ColorSpace {
  /// `color(srgb …)`, parameters from 0 to 1.
  Srgb,
  /// `color(srgb-linear …)`.
  SrgbLinear,
  /// `color(display-p3 …)`.
  DisplayP3,
  /// `color(display-p3-linear …)`.
  DisplayP3Linear,
  /// `color(a98-rgb …)`.
  A98Rgb,
  /// `color(prophoto-rgb …)`.
  ProphotoRgb,
  /// `color(rec2020 …)`.
  Rec2020,
  /// `color(xyz-d50 …)`.
  XyzD50,
  /// `color(xyz-d65 …)` and `color(xyz …)`.
  XyzD65,
  /// `lab()`: lightness from 0 to 100, then the unbounded a and b axes.
  Lab,
  /// `oklab()`: lightness from 0 to 1, then the unbounded a and b axes.
  Oklab,
  /// `lch()`: lightness from 0 to 100, non-negative chroma, then hue in degrees.
  Lch,
  /// `oklch()`: lightness from 0 to 1, non-negative chroma, then hue in degrees.
  Oklch,
  /// `rgb()`, a hex colour or a named colour: red, green and blue from 0 to 255.
  SrgbLegacy,
  /// `hsl()`: hue in degrees, then saturation and lightness from 0 to 1.
  Hsl,
  /// `hwb()`: hue in degrees, then whiteness and blackness from 0 to 1.
  Hwb,
}

/// Blink's `Color::HueInterpolationMethod`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HueDirection {
  /// `shorter hue`.
  Shorter,
  /// `longer hue`.
  Longer,
  /// `increasing hue`.
  Increasing,
  /// `decreasing hue`.
  Decreasing,
}

impl ColorSpace {
  /// Blink's `Color::IsPredefinedColorSpace`, the spaces `color()` names.
  pub(crate) const fn is_predefined(self) -> bool {
    matches!(
      self,
      Self::Srgb
        | Self::SrgbLinear
        | Self::DisplayP3
        | Self::DisplayP3Linear
        | Self::A98Rgb
        | Self::ProphotoRgb
        | Self::Rec2020
        | Self::XyzD50
        | Self::XyzD65
    )
  }

  /// Blink's `Color::IsLightnessFirstComponent`.
  pub(crate) const fn is_lightness_first_component(self) -> bool {
    matches!(self, Self::Lab | Self::Oklab | Self::Lch | Self::Oklch)
  }

  /// Blink's `Color::IsChromaSecondComponent`.
  pub(crate) const fn is_chroma_second_component(self) -> bool {
    matches!(self, Self::Lch | Self::Oklch)
  }

  /// Blink's `Color::IsLegacyColorSpace`, the spaces that predate CSS Color 4.
  pub(crate) const fn is_legacy(self) -> bool {
    matches!(self, Self::SrgbLegacy | Self::Hsl | Self::Hwb)
  }

  /// Blink's `Color::HueComponentIndex`.
  pub const fn hue_index(self) -> Option<usize> {
    match self {
      Self::Hsl | Self::Hwb => Some(0),
      Self::Lch | Self::Oklch => Some(2),
      _ => None,
    }
  }

  /// Blink's `GetSkColorSpaceParams`: the gamut to XYZ D50 and the transfer function of an RGB or
  /// XYZ space.
  pub fn rgb(self) -> Option<(Matrix3x3, TransferFunction)> {
    Some(match self {
      Self::Srgb => (Matrix3x3::SRGB, TransferFunction::SRGB),
      Self::SrgbLinear => (Matrix3x3::SRGB, TransferFunction::LINEAR),
      Self::DisplayP3 => (Matrix3x3::DISPLAY_P3, TransferFunction::SRGB),
      Self::DisplayP3Linear => (Matrix3x3::DISPLAY_P3, TransferFunction::LINEAR),
      Self::A98Rgb => (Matrix3x3::ADOBE_RGB, TransferFunction::TWO_DOT_TWO),
      Self::ProphotoRgb => (Matrix3x3::prophoto_rgb()?, TransferFunction::PROPHOTO_RGB),
      Self::Rec2020 => (Matrix3x3::REC2020, TransferFunction::REC2020),
      Self::XyzD50 => (Matrix3x3::XYZ, TransferFunction::LINEAR),
      Self::XyzD65 => (d65_to_d50()?, TransferFunction::LINEAR),
      _ => return None,
    })
  }

  /// The name `color()` and Blink's `Color::ColorSpaceToString` give the space.
  pub(crate) const fn name(self) -> &'static str {
    match self {
      Self::Srgb => "srgb",
      Self::SrgbLinear => "srgb-linear",
      Self::DisplayP3 => "display-p3",
      Self::DisplayP3Linear => "display-p3-linear",
      Self::A98Rgb => "a98-rgb",
      Self::ProphotoRgb => "prophoto-rgb",
      Self::Rec2020 => "rec2020",
      Self::XyzD50 => "xyz-d50",
      Self::XyzD65 => "xyz-d65",
      Self::Lab => "lab",
      Self::Oklab => "oklab",
      Self::Lch => "lch",
      Self::Oklch => "oklch",
      Self::SrgbLegacy => "rgb",
      Self::Hsl => "hsl",
      Self::Hwb => "hwb",
    }
  }
}

/// The parameters of the RGB or XYZ space `space` in XYZ D50.
pub(crate) fn rgb_to_xyz_d50(space: ColorSpace, params: [f32; 3]) -> [f32; 3] {
  let Some((gamut, transfer_fn)) = space.rgb() else {
    return params;
  };

  gamut.apply(params.map(|value| transfer_fn.eval_exact(value)))
}

/// XYZ D50 in the RGB or XYZ space `space`.
pub(crate) fn xyz_d50_to_rgb(space: ColorSpace, xyz: [f32; 3]) -> [f32; 3] {
  let Some((gamut, transfer_fn)) = space.rgb() else {
    return xyz;
  };
  let linear = if gamut == Matrix3x3::XYZ {
    xyz
  } else {
    let Some(inverse) = gamut.invert() else {
      return xyz;
    };

    inverse.apply(xyz)
  };

  if transfer_fn == TransferFunction::LINEAR {
    return linear;
  }

  let Some(inverse) = transfer_fn.invert_exact() else {
    return linear;
  };

  linear.map(|value| inverse.eval_exact(value))
}

/// Blink's `Color::ToSRGB` for `srgb-linear`, which keeps skcms's approximate curve for its SVG
/// baselines.
pub(crate) fn srgb_linear_to_srgb(params: [f32; 3]) -> [f32; 3] {
  let Some(inverse) = TransferFunction::SRGB.invert() else {
    return params;
  };

  params.map(|value| inverse.eval(value))
}

/// `getXYDZ65toXYZD50matrix`.
fn d65_to_d50() -> Option<Matrix3x3> {
  Matrix3x3::adapt_to_xyz_d50([0.3127, 0.3290])
}

/// `gfx::SRGBToSRGBLegacy`.
pub(crate) fn srgb_to_srgb_legacy(rgb: [f32; 3]) -> [f32; 3] {
  rgb.map(|channel| (f64::from(channel) * 255.0) as f32)
}

/// `gfx::SRGBLegacyToSRGB`.
pub(crate) fn srgb_legacy_to_srgb(rgb: [f32; 3]) -> [f32; 3] {
  rgb.map(|channel| (f64::from(channel) / 255.0) as f32)
}

/// `gfx::LabToXYZD50`.
pub(crate) fn lab_to_xyz_d50([l, a, b]: [f32; 3]) -> [f32; 3] {
  let inverse = |t: f32| {
    if t <= 24.0 / 116.0 {
      (108.0 / 841.0) * (t - 16.0 / 116.0)
    } else {
      t * t * t
    }
  };
  let y = (l + 16.0) / 116.0;
  let x = y + a / 500.0;
  let z = y - b / 200.0;

  [
    inverse(x) * D50[0],
    inverse(y) * D50[1],
    inverse(z) * D50[2],
  ]
}

/// `gfx::XYZD50ToLab`.
pub(crate) fn xyz_d50_to_lab([x, y, z]: [f32; 3]) -> [f32; 3] {
  let forward = |t: f32| {
    if t <= (24.0 / 116.0) * (24.0 / 116.0) * (24.0 / 116.0) {
      (841.0 / 108.0) * t + 16.0 / 116.0
    } else {
      t.powf(1.0 / 3.0)
    }
  };
  let x = forward(x / D50[0]);
  let y = forward(y / D50[1]);
  let z = forward(z / D50[2]);

  [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
}

/// `gfx::OklabToXYZD50` without gamut mapping.
pub(crate) fn oklab_to_xyz_d50(lab: [f32; 3]) -> [f32; 3] {
  let lms = OKLAB_TO_LMS.apply(lab).map(|value| value * value * value);
  let xyz_d65 = XYZ_D65_TO_LMS
    .invert()
    .map_or(lms, |inverse| inverse.apply(lms));

  d65_to_d50().map_or(xyz_d65, |adapt| adapt.apply(xyz_d65))
}

/// `gfx::XYZD50ToOklab`.
pub(crate) fn xyz_d50_to_oklab(xyz: [f32; 3]) -> [f32; 3] {
  let xyz_d65 = d65_to_d50()
    .and_then(|adapt| adapt.invert())
    .map_or(xyz, |inverse| inverse.apply(xyz));
  // `powExt`.
  let lms = XYZ_D65_TO_LMS.apply(xyz_d65).map(|value| {
    if value < 0.0 {
      -(-value).powf(1.0 / 3.0)
    } else {
      value.powf(1.0 / 3.0)
    }
  });

  OKLAB_TO_LMS
    .invert()
    .map_or(lms, |inverse| inverse.apply(lms))
}

/// `gfx::LchToLab`.
pub(crate) fn lch_to_lab([l, c, h]: [f32; 3]) -> [f32; 3] {
  let radians = h * PI / 180.0;

  [l, c * radians.cos(), c * radians.sin()]
}

/// `gfx::LabToLch`.
pub(crate) fn lab_to_lch([l, a, b]: [f32; 3]) -> [f32; 3] {
  [l, (a * a + b * b).sqrt(), b.atan2(a) * 180.0 / PI]
}

/// `gfx::HSLToSRGB`, with saturation and lightness from 0 to 1.
pub(crate) fn hsl_to_srgb([h, s, l]: [f32; 3]) -> [f32; 3] {
  if s == 0.0 {
    return [l, l, l];
  }

  [0.0, 8.0, 4.0].map(|n: f32| {
    let k = (f64::from(n + h / 30.0) % 12.0) as f32;
    let a = s * l.min(1.0 - l);

    l - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
  })
}

/// `gfx::SRGBToHSL`.
pub(crate) fn srgb_to_hsl([r, g, b]: [f32; 3]) -> [f32; 3] {
  let min = r.min(g).min(b);
  let max = r.max(g).max(b);
  let lightness = (min + max) / 2.0;
  let d = max - min;
  let mut hue = 0.0;
  let mut saturation = 0.0;

  if d != 0.0 {
    saturation = if lightness == 0.0 || lightness == 1.0 {
      0.0
    } else {
      (max - lightness) / lightness.min(1.0 - lightness)
    };
    hue = srgb_hue_sextant([r, g, b], max, d) * 60.0;
  }
  if saturation < 0.0 {
    hue += 180.0;
    saturation = saturation.abs();
  }
  if hue >= 360.0 {
    hue -= 360.0;
  }

  [hue, saturation, lightness]
}

/// `gfx::HWBToSRGB`.
pub(crate) fn hwb_to_srgb([h, w, b]: [f32; 3]) -> [f32; 3] {
  if w + b >= 1.0 {
    return [w / (w + b); 3];
  }

  hsl_to_srgb([h, 1.0, 0.5]).map(|channel| channel + (w - (w + b) * channel))
}

/// `gfx::SRGBToHWB`.
pub(crate) fn srgb_to_hwb([r, g, b]: [f32; 3]) -> [f32; 3] {
  let min = r.min(g).min(b);
  let max = r.max(g).max(b);
  let d = max - min;
  let mut hue = if d != 0.0 {
    srgb_hue_sextant([r, g, b], max, d) * 60.0
  } else {
    0.0
  };

  if hue >= 360.0 {
    hue -= 360.0;
  }

  [hue, min, 1.0 - max]
}

/// The hue of `SRGBToHSL` and `SRGBToHue` in sixths of a turn.
fn srgb_hue_sextant([r, g, b]: [f32; 3], max: f32, d: f32) -> f32 {
  if max == r {
    (g - b) / d + if g < b { 6.0 } else { 0.0 }
  } else if max == g {
    (b - r) / d + 2.0
  } else {
    (r - g) / d + 4.0
  }
}
