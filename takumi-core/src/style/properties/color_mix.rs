//! Blink's `Color`: a color in one of the CSS color spaces, converted between them through
//! `ui/gfx/color_conversions.cc`, and `Color::InterpolateColors`, which mixes `color-mix()`, a
//! gradient's color hints and the stops before the center of a radial gradient.
//! Approximate: a stop color arrives as 8-bit sRGB with every channel present, so only the
//! powerless hues a conversion finds go missing, where Blink also carries an authored `none`.
//! <https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/platform/graphics/color.cc>

use std::{array::from_fn, f32::consts::PI};

use cssparser::match_ignore_ascii_case;

use crate::skcms::{Matrix3x3, TransferFunction};

/// Blink's `kAchromaticChromaThresholdLch`.
const ACHROMATIC_CHROMA_LCH: f32 = 0.02;
/// Blink's `kAchromaticChromaThresholdOklch`.
const ACHROMATIC_CHROMA_OKLCH: f32 = 0.00005;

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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorSpace {
  /// `rgb()` and the other legacy syntaxes, with channels from 0 to 255.
  SrgbLegacy,
  /// `srgb`.
  Srgb,
  /// `srgb-linear`.
  SrgbLinear,
  /// `display-p3`.
  DisplayP3,
  /// `a98-rgb`.
  A98Rgb,
  /// `prophoto-rgb`.
  ProphotoRgb,
  /// `rec2020`.
  Rec2020,
  /// `xyz-d50`.
  XyzD50,
  /// `xyz-d65`, or `xyz`.
  XyzD65,
  /// `lab`.
  Lab,
  /// `lch`.
  Lch,
  /// `oklab`.
  Oklab,
  /// `oklch`.
  Oklch,
  /// `hsl`.
  Hsl,
  /// `hwb`.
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
  /// The space the `<color-space>` `name` names, every one but the legacy sRGB.
  pub(crate) fn from_name(name: &str) -> Option<Self> {
    Some(match_ignore_ascii_case! { name,
      "srgb" => Self::Srgb,
      "srgb-linear" => Self::SrgbLinear,
      "lab" => Self::Lab,
      "oklab" => Self::Oklab,
      "lch" => Self::Lch,
      "oklch" => Self::Oklch,
      "hsl" => Self::Hsl,
      "hwb" => Self::Hwb,
      "display-p3" => Self::DisplayP3,
      "a98-rgb" => Self::A98Rgb,
      "prophoto-rgb" => Self::ProphotoRgb,
      "rec2020" => Self::Rec2020,
      "xyz" | "xyz-d65" => Self::XyzD65,
      "xyz-d50" => Self::XyzD50,
      _ => return None,
    })
  }

  /// The `<color-space>` name of this space, the legacy sRGB's `srgb`.
  pub(crate) fn name(self) -> &'static str {
    match self {
      Self::SrgbLegacy | Self::Srgb => "srgb",
      Self::SrgbLinear => "srgb-linear",
      Self::Lab => "lab",
      Self::Oklab => "oklab",
      Self::Lch => "lch",
      Self::Oklch => "oklch",
      Self::Hsl => "hsl",
      Self::Hwb => "hwb",
      Self::DisplayP3 => "display-p3",
      Self::A98Rgb => "a98-rgb",
      Self::ProphotoRgb => "prophoto-rgb",
      Self::Rec2020 => "rec2020",
      Self::XyzD65 => "xyz-d65",
      Self::XyzD50 => "xyz-d50",
    }
  }

  /// `HueComponentIndex`: the index of the hue among the channels of a polar space.
  pub fn hue_index(self) -> Option<usize> {
    match self {
      Self::Hsl | Self::Hwb => Some(0),
      Self::Lch | Self::Oklch => Some(2),
      _ => None,
    }
  }

  /// `GetSkColorSpaceParams`: the gamut and the transfer function of an RGB or XYZ space.
  pub fn rgb(self) -> Option<(Matrix3x3, TransferFunction)> {
    Some(match self {
      Self::Srgb => (Matrix3x3::SRGB, TransferFunction::SRGB),
      Self::SrgbLinear => (Matrix3x3::SRGB, TransferFunction::LINEAR),
      Self::DisplayP3 => (Matrix3x3::DISPLAY_P3, TransferFunction::SRGB),
      Self::A98Rgb => (Matrix3x3::ADOBE_RGB, TransferFunction::TWO_DOT_TWO),
      Self::ProphotoRgb => (Matrix3x3::prophoto_rgb()?, TransferFunction::PROPHOTO_RGB),
      Self::Rec2020 => (Matrix3x3::REC2020, TransferFunction::REC2020),
      Self::XyzD50 => (Matrix3x3::XYZ, TransferFunction::LINEAR),
      Self::XyzD65 => (d65_to_d50()?, TransferFunction::LINEAR),
      _ => return None,
    })
  }

  /// `Color::InterpolateColors` of two stop colors: `from` mixed toward `to` by `weight` in this
  /// space, hues turning by `hue_direction`, as `ToGradientStopSkColor4f` hands the result to Skia.
  pub(crate) fn interpolate(
    self,
    hue_direction: HueDirection,
    from: [f32; 4],
    to: [f32; 4],
    weight: f32,
  ) -> [f32; 4] {
    let (mut from, mut to) = (MixColor::legacy(from), MixColor::legacy(to));

    from.convert(self);
    to.convert(self);

    // `SubstituteMissingParameters`.
    for index in 0..3 {
      if from.missing[index] && !to.missing[index] {
        from.params[index] = to.params[index];
        from.missing[index] = false;
      } else if to.missing[index] && !from.missing[index] {
        to.params[index] = from.params[index];
        to.missing[index] = false;
      }
    }

    let from_alpha = from.premultiply();
    let to_alpha = to.premultiply();
    let hue = self.hue_index();
    let params: [Option<f32>; 3] = from_fn(|index| {
      if from.missing[index] && to.missing[index] {
        None
      } else if hue == Some(index) {
        Some(hue_interpolation(
          from.params[index],
          to.params[index],
          weight,
          hue_direction,
        ))
      } else {
        Some(blend(from.params[index], to.params[index], weight))
      }
    });
    let mut result = MixColor::from_space(self, params, blend(from_alpha, to_alpha, weight));

    result.unpremultiply();

    let [red, green, blue] = result.to_srgb();

    [red, green, blue, result.alpha]
  }
}

/// Blink's `Color`: three channels in `space` and alpha, each channel missing (`none`) or not.
#[derive(Clone, Copy, Debug)]
pub(crate) struct MixColor {
  space: ColorSpace,
  pub(crate) params: [f32; 3],
  missing: [bool; 3],
  pub(crate) alpha: f32,
}

impl MixColor {
  /// The unpremultiplied sRGB `color` as Blink holds an 8-bit color, in the legacy sRGB space.
  pub(crate) fn legacy([red, green, blue, alpha]: [f32; 4]) -> Self {
    Self {
      space: ColorSpace::SrgbLegacy,
      params: srgb_to_srgb_legacy([red, green, blue]),
      missing: [false; 3],
      alpha,
    }
  }

  /// `ToXYZD50` without gamut mapping.
  fn to_xyz_d50(self) -> [f32; 3] {
    let [p0, p1, p2] = self.params;

    match self.space {
      ColorSpace::SrgbLegacy => srgb_to_xyz_d50(srgb_legacy_to_srgb(self.params)),
      ColorSpace::Lab => lab_to_xyz_d50(self.params),
      ColorSpace::Oklab => oklab_to_xyz_d50(self.params),
      ColorSpace::Lch => lab_to_xyz_d50(lch_to_lab(self.params)),
      ColorSpace::Oklch => oklab_to_xyz_d50(lch_to_lab(self.params)),
      ColorSpace::Hsl => srgb_to_xyz_d50(hsl_to_srgb(self.params)),
      ColorSpace::Hwb => srgb_to_xyz_d50(hwb_to_srgb(self.params)),
      space => {
        let Some((gamut, transfer_fn)) = space.rgb() else {
          return [p0, p1, p2];
        };

        gamut.apply(self.params.map(|value| transfer_fn.eval_exact(value)))
      }
    }
  }

  /// `ToSRGB` without gamut mapping, as `ToGradientStopSkColor4f` takes it.
  pub(crate) fn to_srgb(self) -> [f32; 3] {
    match self.space {
      ColorSpace::Srgb => self.params,
      ColorSpace::SrgbLegacy => srgb_legacy_to_srgb(self.params),
      // Blink keeps skcms' approximate curve here for its SVG baselines.
      ColorSpace::SrgbLinear => {
        let Some(inverse) = TransferFunction::SRGB.invert() else {
          return self.params;
        };

        self.params.map(|value| inverse.eval(value))
      }
      ColorSpace::Hsl => hsl_to_srgb(self.params),
      ColorSpace::Hwb => hwb_to_srgb(self.params),
      _ => xyz_d50_to_srgb(self.to_xyz_d50()),
    }
  }

  /// `ConvertToColorSpaceForInterpolation` of a color with no missing channel: this color in
  /// `space`, with a powerless hue missing.
  pub(crate) fn convert(&mut self, space: ColorSpace) {
    if self.space == space {
      return;
    }

    let mut missing = [false; 3];
    let params = match space {
      ColorSpace::Lab if self.space == ColorSpace::Lch => lch_to_lab(self.params),
      ColorSpace::Lab => xyz_d50_to_lab(self.to_xyz_d50()),
      ColorSpace::Oklab if self.space == ColorSpace::Oklch => lch_to_lab(self.params),
      ColorSpace::Oklab => xyz_d50_to_oklab(self.to_xyz_d50()),
      ColorSpace::Lch => {
        let [l, c, h] = if self.space == ColorSpace::Lab {
          lab_to_lch(self.params)
        } else {
          lab_to_lch(xyz_d50_to_lab(self.to_xyz_d50()))
        };

        missing[2] = c <= ACHROMATIC_CHROMA_LCH;

        [l, c, angle_to_unit_circle_degrees(h)]
      }
      ColorSpace::Oklch => {
        let [l, c, h] = if self.space == ColorSpace::Oklab {
          lab_to_lch(self.params)
        } else {
          let [l, c, h] = lab_to_lch(xyz_d50_to_oklab(self.to_xyz_d50()));

          [l, c, angle_to_unit_circle_degrees(h)]
        };

        missing[2] = c <= ACHROMATIC_CHROMA_OKLCH;

        [l, c, h]
      }
      ColorSpace::Srgb => self.to_srgb(),
      ColorSpace::SrgbLegacy => srgb_to_srgb_legacy(self.to_srgb()),
      ColorSpace::Hsl => {
        let hsl = srgb_to_hsl(self.to_srgb());

        missing[0] = hsl[1] == 0.0;

        hsl
      }
      ColorSpace::Hwb => {
        let hwb = srgb_to_hwb(self.to_srgb());

        missing[0] = hwb[1] + hwb[2] >= 1.0;

        hwb
      }
      rgb => {
        let Some((gamut, transfer_fn)) = rgb.rgb() else {
          return;
        };
        let linear = if gamut == Matrix3x3::XYZ {
          self.to_xyz_d50()
        } else {
          let Some(inverse) = gamut.invert() else {
            return;
          };

          inverse.apply(self.to_xyz_d50())
        };

        if transfer_fn == TransferFunction::LINEAR {
          linear
        } else {
          let Some(inverse) = transfer_fn.invert_exact() else {
            return;
          };

          linear.map(|value| inverse.eval_exact(value))
        }
      }
    };

    *self = Self {
      space,
      params,
      missing,
      alpha: self.alpha,
    };
  }

  /// `PremultiplyColor`: the alpha, with the channels other than the hue scaled by it and alpha
  /// set to 1.
  fn premultiply(&mut self) -> f32 {
    let alpha = self.alpha;
    let hue = self.space.hue_index();

    for (index, param) in self.params.iter_mut().enumerate() {
      if hue != Some(index) {
        *param *= alpha;
      }
    }
    self.alpha = 1.0;

    alpha
  }

  /// `UnpremultiplyColor`.
  fn unpremultiply(&mut self) {
    if self.alpha == 0.0 {
      return;
    }

    let hue = self.space.hue_index();

    for (index, param) in self.params.iter_mut().enumerate() {
      if hue != Some(index) {
        *param /= self.alpha;
      }
    }
  }

  /// `FromColorSpace`: channels clamped where their space bounds them, and alpha to 0 to 1.
  pub(crate) fn from_space(space: ColorSpace, params: [Option<f32>; 3], alpha: f32) -> Self {
    let mut color = Self {
      space,
      params: params.map(|param| param.unwrap_or(0.0)),
      missing: params.map(|param| param.is_none()),
      alpha: alpha.clamp(0.0, 1.0),
    };
    let lightness = &mut color.params[0];

    match space {
      ColorSpace::Lab | ColorSpace::Lch if !lightness.is_nan() => {
        *lightness = lightness.clamp(0.0, 100.0);
      }
      ColorSpace::Oklab | ColorSpace::Oklch if !lightness.is_nan() => {
        *lightness = lightness.clamp(0.0, 1.0);
      }
      _ => {}
    }
    if matches!(space, ColorSpace::Lch | ColorSpace::Oklch) {
      color.params[1] = color.params[1].max(0.0);
    }

    color
  }
}

/// `blink::Blend` of floats, which weighs in doubles.
fn blend(from: f32, to: f32, progress: f32) -> f32 {
  (f64::from(from) + f64::from(to - from) * f64::from(progress)) as f32
}

/// `Color::HueInterpolation`.
fn hue_interpolation(
  mut from: f32,
  mut to: f32,
  progress: f32,
  hue_direction: HueDirection,
) -> f32 {
  match hue_direction {
    HueDirection::Shorter => {
      let difference = to - from;

      if difference > 180.0 {
        from += 360.0;
      } else if difference < -180.0 {
        to += 360.0;
      }
    }
    HueDirection::Longer => {
      let difference = to - from;

      if difference > 0.0 && difference < 180.0 {
        from += 360.0;
      } else if difference > -180.0 && difference <= 0.0 {
        to += 360.0;
      }
    }
    HueDirection::Increasing if to < from => to += 360.0,
    HueDirection::Decreasing if from < to => from += 360.0,
    _ => {}
  }

  angle_to_unit_circle_degrees(blend(from, to, progress))
}

/// `AngleToUnitCircleDegrees`.
fn angle_to_unit_circle_degrees(angle: f32) -> f32 {
  ((angle % 360.0) + 360.0) % 360.0
}

/// `getXYDZ65toXYZD50matrix`.
fn d65_to_d50() -> Option<Matrix3x3> {
  Matrix3x3::adapt_to_xyz_d50([0.3127, 0.3290])
}

/// `gfx::SRGBToSRGBLegacy`.
fn srgb_to_srgb_legacy(rgb: [f32; 3]) -> [f32; 3] {
  rgb.map(|channel| (f64::from(channel) * 255.0) as f32)
}

/// `gfx::SRGBLegacyToSRGB`.
fn srgb_legacy_to_srgb(rgb: [f32; 3]) -> [f32; 3] {
  rgb.map(|channel| (f64::from(channel) / 255.0) as f32)
}

/// `gfx::SRGBToXYZD50`.
fn srgb_to_xyz_d50(rgb: [f32; 3]) -> [f32; 3] {
  Matrix3x3::SRGB.apply(rgb.map(|channel| TransferFunction::SRGB.eval_exact(channel)))
}

/// `gfx::XYZD50ToSRGB`.
fn xyz_d50_to_srgb(xyz: [f32; 3]) -> [f32; 3] {
  let Some(inverse) = Matrix3x3::SRGB.invert() else {
    return xyz;
  };
  let Some(encode) = TransferFunction::SRGB.invert_exact() else {
    return xyz;
  };

  inverse.apply(xyz).map(|channel| encode.eval_exact(channel))
}

/// `gfx::LabToXYZD50`.
fn lab_to_xyz_d50([l, a, b]: [f32; 3]) -> [f32; 3] {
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
fn xyz_d50_to_lab([x, y, z]: [f32; 3]) -> [f32; 3] {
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
fn oklab_to_xyz_d50(lab: [f32; 3]) -> [f32; 3] {
  let lms = OKLAB_TO_LMS.apply(lab).map(|value| value * value * value);
  let xyz_d65 = XYZ_D65_TO_LMS
    .invert()
    .map_or(lms, |inverse| inverse.apply(lms));

  d65_to_d50().map_or(xyz_d65, |adapt| adapt.apply(xyz_d65))
}

/// `gfx::XYZD50ToOklab`.
fn xyz_d50_to_oklab(xyz: [f32; 3]) -> [f32; 3] {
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
fn lch_to_lab([l, c, h]: [f32; 3]) -> [f32; 3] {
  let radians = h * PI / 180.0;

  [l, c * radians.cos(), c * radians.sin()]
}

/// `gfx::LabToLch`.
fn lab_to_lch([l, a, b]: [f32; 3]) -> [f32; 3] {
  [l, (a * a + b * b).sqrt(), b.atan2(a) * 180.0 / PI]
}

/// `gfx::HSLToSRGB`, with saturation and lightness from 0 to 1.
fn hsl_to_srgb([h, s, l]: [f32; 3]) -> [f32; 3] {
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
fn srgb_to_hsl([r, g, b]: [f32; 3]) -> [f32; 3] {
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
fn hwb_to_srgb([h, w, b]: [f32; 3]) -> [f32; 3] {
  if w + b >= 1.0 {
    return [w / (w + b); 3];
  }

  hsl_to_srgb([h, 1.0, 0.5]).map(|channel| channel + (w - (w + b) * channel))
}

/// `gfx::SRGBToHWB`.
fn srgb_to_hwb([r, g, b]: [f32; 3]) -> [f32; 3] {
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
