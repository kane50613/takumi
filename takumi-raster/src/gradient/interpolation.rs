//! The color spaces a gradient interpolates in: its stops converted as Skia's `SkColor4fXformer`
//! converts them, and each interpolated color converted back as
//! `SkGradientBaseShader::AppendInterpolatedToDstStages` appends its stages.

use std::{array::from_fn, f32::consts::PI};

use color::{ColorSpaceTag, HueDirection};
use takumi_core::style::ColorInterpolationMethod;

use super::color_space::{ColorSpace, XformSteps};
use crate::{
  pipeline::{F, Rgba, lanes},
  simd::FusedMulAdd,
};

/// How a gradient interpolates between its stops, Skia's `SkGradient::Interpolation`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Interpolation {
  pub(crate) color_space: ColorSpaceTag,
  pub(crate) hue_direction: HueDirection,
  /// Whether colors interpolate premultiplied, Skia's `InPremul`.
  pub(crate) premultiplied: bool,
}

/// The spaces Skia converts into and out of with bespoke code, each with its hue first if it has
/// one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Special {
  Lab,
  Lch,
  Oklab,
  Oklch,
  Hsl,
  Hwb,
}

impl Special {
  fn is_polar(self) -> bool {
    matches!(self, Self::Lch | Self::Oklch | Self::Hsl | Self::Hwb)
  }
}

impl Interpolation {
  /// SVG's: unpremultiplied sRGB.
  #[cfg(any(feature = "svg", test))]
  pub(crate) const UNPREMULTIPLIED_SRGB: Self = Self {
    color_space: ColorSpaceTag::Srgb,
    hue_direction: HueDirection::Shorter,
    premultiplied: false,
  };

  /// A CSS gradient's, which Blink interpolates premultiplied.
  pub(crate) fn css(method: ColorInterpolationMethod) -> Self {
    Self {
      color_space: method.color_space(),
      hue_direction: method.hue_direction(),
      premultiplied: true,
    }
  }

  fn special(self) -> Option<Special> {
    match self.color_space {
      ColorSpaceTag::Lab => Some(Special::Lab),
      ColorSpaceTag::Lch => Some(Special::Lch),
      ColorSpaceTag::Oklab => Some(Special::Oklab),
      ColorSpaceTag::Oklch => Some(Special::Oklch),
      ColorSpaceTag::Hsl => Some(Special::Hsl),
      ColorSpaceTag::Hwb => Some(Special::Hwb),
      _ => None,
    }
  }

  /// Whether `AppendInterpolatedToDstStages` appends no stage past `premul`, the one it has in
  /// `lowp`: the interpolation runs in sRGB itself.
  pub(super) fn converts_in_lowp(self) -> bool {
    self.special().is_none() && self.intermediate() == ColorSpaceTag::Srgb
  }

  /// `intermediate_color_space`: the RGB space colors pass through on their way into the
  /// interpolation space, which Blink's `ResolveSkInterpolation` maps every linear space onto.
  fn intermediate(self) -> ColorSpaceTag {
    match self.color_space {
      ColorSpaceTag::Srgb | ColorSpaceTag::Hsl | ColorSpaceTag::Hwb => ColorSpaceTag::Srgb,
      ColorSpaceTag::LinearSrgb
      | ColorSpaceTag::XyzD50
      | ColorSpaceTag::XyzD65
      | ColorSpaceTag::Oklab
      | ColorSpaceTag::Oklch => ColorSpaceTag::LinearSrgb,
      ColorSpaceTag::Lab | ColorSpaceTag::Lch => ColorSpaceTag::XyzD50,
      other => other,
    }
  }

  /// `SkColor4fXformer`'s steps 2 to 5: `colors`, unpremultiplied sRGB at `positions`, or evenly
  /// spaced at `None`, as the interpolation space's colors, with a stop added beside each powerless
  /// hue, which makes every position explicit, and every hue set for `hue_direction`. `implicit`
  /// says whether the first and the last stops were padded on.
  pub(super) fn convert_stops(
    self,
    positions: &mut Option<Vec<f32>>,
    colors: &mut Vec<[f32; 4]>,
    implicit: (bool, bool),
  ) {
    // `SkConvertPixels` from the stops' sRGB.
    let to_intermediate = XformSteps::new(ColorSpace::SRGB, ColorSpace::new(self.intermediate()));
    let special = self.special();
    let mut powerless = vec![false; colors.len()];

    for (color, powerless) in colors.iter_mut().zip(&mut powerless) {
      let [red, green, blue, alpha] = *color;
      let [x, y, z] = to_intermediate.apply([red, green, blue]);

      *color = match special {
        None => [x, y, z, alpha],
        Some(Special::Hsl) => srgb_to_hsl([x, y, z, alpha], powerless),
        Some(Special::Hwb) => srgb_to_hwb([x, y, z, alpha], powerless),
        Some(Special::Lab) => xyzd50_to_lab([x, y, z, alpha]),
        Some(Special::Lch) => lab_to_hcl(xyzd50_to_lab([x, y, z, alpha]), 1e-2, powerless),
        Some(Special::Oklab) => linear_srgb_to_oklab([x, y, z, alpha]),
        Some(Special::Oklch) => lab_to_hcl(linear_srgb_to_oklab([x, y, z, alpha]), 1e-6, powerless),
      };
    }

    if powerless.contains(&true) {
      let count = colors.len();
      // `getPos`.
      let position = |index: usize| {
        positions
          .as_ref()
          .map_or(index as f32 / (count - 1) as f32, |positions| {
            positions[index]
          })
      };
      let mut new_positions = Vec::with_capacity(count * 2);
      let mut new_colors = Vec::with_capacity(count * 2);

      for index in 0..count {
        let [_, second, third, alpha] = colors[index];

        if !powerless[index] {
          new_positions.push(position(index));
          new_colors.push(colors[index]);
          continue;
        }
        // Each neighbor lends its hue, powerless or not, to the side of the stop facing it.
        for neighbor in [
          index.checked_sub(1),
          (index + 1 < count).then_some(index + 1),
        ]
        .into_iter()
        .flatten()
        {
          new_positions.push(position(index));
          new_colors.push([colors[neighbor][0], second, third, alpha]);
        }
      }

      *positions = Some(new_positions);
      *colors = new_colors;
    }

    if special.is_some_and(Special::is_polar) {
      self.fix_up_hues(colors, implicit);
    }
    if self.premultiplied {
      let skip_hue = special.is_some_and(Special::is_polar);

      for color in colors.iter_mut() {
        let alpha = color[3];

        for channel in &mut color[usize::from(skip_hue)..3] {
          *channel *= alpha;
        }
      }
    }
  }

  /// Step 4: each hue moved by whole turns to follow `hue_direction` from the one before, a
  /// running total carrying every move on to the stops after it.
  fn fix_up_hues(self, colors: &mut [[f32; 4]], (first_implicit, last_implicit): (bool, bool)) {
    let count = colors.len();
    let mut delta = 0.0;

    for index in 0..count.saturating_sub(1) {
      let h1 = colors[index][0];
      let h2 = &mut colors[index + 1][0];

      *h2 += delta;

      let turn = match self.hue_direction {
        HueDirection::Shorter if *h2 - h1 > 180.0 => -360.0,
        HueDirection::Shorter if *h2 - h1 < -180.0 => 360.0,
        // Skips a padded stop, so that it does not add a revolution of its own.
        HueDirection::Longer
          if (index == 0 && first_implicit) || (index == count - 2 && last_implicit) =>
        {
          0.0
        }
        HueDirection::Longer if 0.0 < *h2 - h1 && *h2 - h1 < 180.0 => -360.0,
        HueDirection::Longer if -180.0 < *h2 - h1 && *h2 - h1 <= 0.0 => 360.0,
        HueDirection::Increasing if *h2 < h1 => 360.0,
        HueDirection::Decreasing if h1 < *h2 => -360.0,
        _ => 0.0,
      };

      *h2 += turn;
      delta += turn;
    }
  }

  /// The color steps from the intermediate space back to sRGB, for
  /// [`Self::to_premultiplied_srgb`].
  pub(super) fn steps_to_srgb(self) -> XformSteps {
    XformSteps::new(ColorSpace::new(self.intermediate()), ColorSpace::SRGB)
  }

  /// The stages from the interpolated `color` to the destination: back into premultiplied sRGB with
  /// alpha clamped to 0 to 1, each channel left unclamped. `opaque` says whether every stop is, and
  /// `steps_to_srgb` is [`Self::steps_to_srgb`].
  #[inline(always)]
  pub(super) fn to_premultiplied_srgb(
    self,
    color: &mut Rgba,
    opaque: bool,
    steps_to_srgb: &XformSteps,
    mad: impl FusedMulAdd,
  ) {
    let mut premultiplied = self.premultiplied && !opaque;
    let special = self.special();

    if let Some(special) = special
      && premultiplied
    {
      let scale: F = lanes(|lane| unpremultiply_scale(color.a[lane]));
      let unpremultiply = |channel: &mut F| {
        for (value, scale) in channel.iter_mut().zip(scale) {
          *value *= scale;
        }
      };

      if !special.is_polar() {
        unpremultiply(&mut color.r);
      }
      unpremultiply(&mut color.g);
      unpremultiply(&mut color.b);
      premultiplied = false;
    }

    match special {
      None => {}
      Some(Special::Lab) => color.convert_rgb(css_lab_to_xyz),
      Some(Special::Lch) => color.convert_rgb(|lch| css_lab_to_xyz(css_hcl_to_lab(lch, mad))),
      Some(Special::Oklab) => color.convert_rgb(css_oklab_to_linear_srgb),
      Some(Special::Oklch) => {
        color.convert_rgb(|lch| css_oklab_to_linear_srgb(css_hcl_to_lab(lch, mad)));
      }
      Some(Special::Hsl) => color.convert_rgb(|hsl| css_hsl_to_srgb(hsl, mad)),
      Some(Special::Hwb) => color.convert_rgb(|hwb| css_hwb_to_srgb(hwb, mad)),
    }

    if self.intermediate() != ColorSpaceTag::Srgb {
      if premultiplied {
        color.map_rgb(|channel, alpha| channel * unpremultiply_scale(alpha));
        premultiplied = false;
      }

      steps_to_srgb.apply_to(color, mad);
    }

    color.a = lanes(|lane| color.a[lane].clamp(0.0, 1.0));

    if !premultiplied {
      color.map_rgb(|channel, alpha| channel * alpha);
    }
  }
}

/// The `unpremul` stage's scale, 0 where `1 / alpha` is not finite.
fn unpremultiply_scale(alpha: f32) -> f32 {
  let scale = 1.0 / alpha;

  if scale < f32::INFINITY { scale } else { 0.0 }
}

/// Skia's `srgb_to_hsl`: hue in degrees, saturation and lightness in percent.
fn srgb_to_hsl([red, green, blue, alpha]: [f32; 4], powerless: &mut bool) -> [f32; 4] {
  let max = red.max(green).max(blue);
  let min = red.min(green).min(blue);
  let lightness = (min + max) / 2.0;
  let delta = max - min;
  let mut hue = 0.0;
  let mut saturation = 0.0;

  if delta != 0.0 {
    saturation = if lightness == 0.0 || lightness == 1.0 {
      0.0
    } else {
      (max - lightness) / lightness.min(1.0 - lightness)
    };
    hue = if max == red {
      (green - blue) / delta + if green < blue { 6.0 } else { 0.0 }
    } else if max == green {
      (blue - red) / delta + 2.0
    } else {
      (red - green) / delta + 4.0
    } * 60.0;
  }
  if saturation == 0.0 {
    *powerless = true;
  }

  [hue, saturation * 100.0, lightness * 100.0, alpha]
}

/// Skia's `srgb_to_hwb`.
fn srgb_to_hwb(color: [f32; 4], powerless: &mut bool) -> [f32; 4] {
  let [red, green, blue, alpha] = color;
  let [hue, ..] = srgb_to_hsl(color, powerless);
  let white = red.min(green).min(blue);
  let black = 1.0 - red.max(green).max(blue);

  [hue, white * 100.0, black * 100.0, alpha]
}

/// The D50 white point, as Skia's Lab conversions take it.
const D50: [f32; 3] = [0.3457 / 0.3585, 1.0, (1.0 - 0.3457 - 0.3585) / 0.3585];

/// Skia's `xyzd50_to_lab`.
fn xyzd50_to_lab([x, y, z, alpha]: [f32; 4]) -> [f32; 4] {
  const E: f32 = 216.0 / 24389.0;
  const K: f32 = 24389.0 / 27.0;

  let xyz = [x, y, z];
  let [fx, fy, fz] = from_fn(|channel| {
    let scaled = xyz[channel] / D50[channel];

    if scaled > E {
      scaled.cbrt()
    } else {
      (K * scaled + 16.0) / 116.0
    }
  });

  [
    116.0 * fy - 16.0,
    500.0 * (fx - fy),
    200.0 * (fy - fz),
    alpha,
  ]
}

/// Skia's `xyzd50_to_hcl` and `lin_srgb_to_okhcl` after their Lab step: hue, chroma and lightness,
/// the hue powerless at a chroma of `max_powerless_chroma` or less.
fn lab_to_hcl(
  [lightness, a, b, alpha]: [f32; 4],
  max_powerless_chroma: f32,
  powerless: &mut bool,
) -> [f32; 4] {
  // `sk_float_radians_to_degrees`, whose float factor lies an ulp below `f32::to_degrees`'.
  let hue = b.atan2(a) * (180.0 / PI);
  let chroma = (a * a + b * b).sqrt();

  if chroma <= max_powerless_chroma {
    *powerless = true;
  }

  [
    if hue >= 0.0 { hue } else { hue + 360.0 },
    chroma,
    lightness,
    alpha,
  ]
}

/// Skia's `lin_srgb_to_oklab`.
fn linear_srgb_to_oklab([red, green, blue, alpha]: [f32; 4]) -> [f32; 4] {
  let l = (0.412_221_46 * red + 0.536_332_55 * green + 0.051_445_995 * blue).cbrt();
  let m = (0.211_903_5 * red + 0.680_699_5 * green + 0.107_396_96 * blue).cbrt();
  let s = (0.088_302_46 * red + 0.281_718_85 * green + 0.629_978_7 * blue).cbrt();

  [
    0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
    1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
    0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    alpha,
  ]
}

/// The `css_lab_to_xyz` stage.
fn css_lab_to_xyz([lightness, a, b]: [f32; 3]) -> [f32; 3] {
  const K: f32 = 24389.0 / 27.0;
  const E: f32 = 216.0 / 24389.0;

  let fy = (lightness + 16.0) * (1.0 / 116.0);
  let fx = a * (1.0 / 500.0) + fy;
  let fz = fy - b * (1.0 / 200.0);
  let cube = |f: f32| f * f * f;
  let x = if cube(fx) > E {
    cube(fx)
  } else {
    (116.0 * fx - 16.0) * (1.0 / K)
  };
  let y = if lightness > K * E {
    cube(fy)
  } else {
    lightness * (1.0 / K)
  };
  let z = if cube(fz) > E {
    cube(fz)
  } else {
    (116.0 * fz - 16.0) * (1.0 / K)
  };

  [x * D50[0], y * D50[1], z * D50[2]]
}

/// The `css_oklab_to_linear_srgb` stage.
fn css_oklab_to_linear_srgb([lightness, a, b]: [f32; 3]) -> [f32; 3] {
  let l = lightness + 0.396_337_78 * a + 0.215_803_76 * b;
  let m = lightness - 0.105_561_346 * a - 0.063_854_17 * b;
  let s = lightness - 0.089_484_18 * a - 1.291_485_5 * b;
  let [l, m, s] = [l * l * l, m * m * m, s * s * s];

  [
    4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_93 * s,
    -1.268_438 * l + 2.609_757_4 * m - 0.341_319_4 * s,
    -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s,
  ]
}

/// The `css_hcl_to_lab` stage.
#[inline(always)]
fn css_hcl_to_lab([hue, chroma, lightness]: [f32; 3], mad: impl FusedMulAdd) -> [f32; 3] {
  let radians = hue * (PI / 180.0);

  [
    lightness,
    chroma * approx_cos(radians, mad),
    chroma * approx_sin(radians, mad),
  ]
}

/// The raster pipeline's `sin_`.
#[inline(always)]
fn approx_sin(x: f32, mad: impl FusedMulAdd) -> f32 {
  let x = mad.fused_mul_add(x, -(1.0 / (2.0 * PI)), 0.25);

  sin5q(0.25 - (x - (x + 0.5).floor()).abs(), mad)
}

/// The raster pipeline's `cos_`.
#[inline(always)]
fn approx_cos(x: f32, mad: impl FusedMulAdd) -> f32 {
  let x = x * (1.0 / (2.0 * PI));

  sin5q(0.25 - (x - (x + 0.5).floor()).abs(), mad)
}

/// The raster pipeline's `sin5q_`: `sin(2 pi x)` for `x` within a quarter turn of 0, exact at
/// multiples of a twelfth.
#[allow(clippy::excessive_precision)]
#[inline(always)]
fn sin5q(x: f32, mad: impl FusedMulAdd) -> f32 {
  const A: f32 = 6.282_308_58;
  const B: f32 = -41.169_368_7;
  const C: f32 = 74.438_888_5;

  let x2 = x * x;

  x * mad.fused_mul_add(mad.fused_mul_add(x2, C, B), x2, A)
}

/// `css_hsl_to_srgb_`: hue in degrees, saturation and lightness in percent.
#[inline(always)]
fn css_hsl_to_srgb([hue, saturation, lightness]: [f32; 3], mad: impl FusedMulAdd) -> [f32; 3] {
  let modulo = |x: f32, y: f32| mad.fused_mul_add(-y, (x * (1.0 / y)).floor(), x);
  let hue = modulo(hue, 360.0);
  let saturation = saturation * 0.01;
  let lightness = lightness * 0.01;
  let a = saturation * lightness.min(1.0 - lightness);

  [0.0, 8.0, 4.0].map(|offset| {
    let k = modulo(offset + hue * (1.0 / 30.0), 12.0);

    lightness - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
  })
}

/// The `css_hwb_to_srgb` stage.
#[inline(always)]
fn css_hwb_to_srgb([hue, white, black]: [f32; 3], mad: impl FusedMulAdd) -> [f32; 3] {
  let white = white * 0.01;
  let black = black * 0.01;

  if white + black >= 1.0 {
    return [white / (white + black); 3];
  }

  css_hsl_to_srgb([hue, 100.0, 50.0], mad).map(|channel| channel * (1.0 - white - black) + white)
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::simd::Baseline;

  fn interpolation(color_space: ColorSpaceTag, hue_direction: HueDirection) -> Interpolation {
    Interpolation {
      color_space,
      hue_direction,
      premultiplied: true,
    }
  }

  #[test]
  fn every_space_brings_a_stop_back_to_its_color() {
    let colors = [
      [1.0, 0.0, 0.0, 1.0],
      [0.2, 0.6, 0.9, 0.5],
      [1.0, 1.0, 1.0, 1.0],
    ];

    for color_space in [
      ColorSpaceTag::Srgb,
      ColorSpaceTag::LinearSrgb,
      ColorSpaceTag::Lab,
      ColorSpaceTag::Lch,
      ColorSpaceTag::Oklab,
      ColorSpaceTag::Oklch,
      ColorSpaceTag::Hsl,
      ColorSpaceTag::Hwb,
      ColorSpaceTag::DisplayP3,
      ColorSpaceTag::Rec2020,
      ColorSpaceTag::XyzD65,
    ] {
      let interpolation = interpolation(color_space, HueDirection::Shorter);
      let mut positions = Some(vec![0.0, 0.5, 1.0]);
      let mut converted = colors.to_vec();

      interpolation.convert_stops(&mut positions, &mut converted, (false, false));

      // White's hue is powerless in the polar spaces, and as the last stop it only takes the hue
      // before it, which keeps three stops.
      for (index, color) in colors.iter().enumerate() {
        let mut back = Rgba::splat(converted[index]);

        interpolation.to_premultiplied_srgb(
          &mut back,
          false,
          &interpolation.steps_to_srgb(),
          Baseline,
        );

        let back = back.lane(0);
        let expected = color.map(|channel| channel * color[3]);

        for channel in 0..3 {
          assert!(
            (back[channel] - [expected[0], expected[1], expected[2]][channel]).abs() < 1e-3,
            "{color_space:?} {color:?}: {back:?}"
          );
        }
      }
    }
  }

  #[test]
  fn hues_follow_the_hue_direction() {
    let hues = |hue_direction| {
      // Red at 0deg and blue at 240deg in HSL.
      let mut positions = Some(vec![0.0, 1.0]);
      let mut colors = vec![[1.0, 0.0, 0.0, 1.0], [0.0, 0.0, 1.0, 1.0]];

      interpolation(ColorSpaceTag::Hsl, hue_direction).convert_stops(
        &mut positions,
        &mut colors,
        (false, false),
      );
      (colors[0][0], colors[1][0])
    };

    assert_eq!(hues(HueDirection::Shorter), (0.0, -120.0));
    assert_eq!(hues(HueDirection::Longer), (0.0, 240.0));
    assert_eq!(hues(HueDirection::Increasing), (0.0, 240.0));
    assert_eq!(hues(HueDirection::Decreasing), (0.0, -120.0));
  }

  #[test]
  fn a_powerless_hue_takes_its_neighbors() {
    let mut positions = None;
    let mut colors = vec![
      [1.0, 0.0, 0.0, 1.0],
      [0.5, 0.5, 0.5, 1.0],
      [0.0, 0.0, 1.0, 1.0],
    ];

    interpolation(ColorSpaceTag::Hsl, HueDirection::Increasing).convert_stops(
      &mut positions,
      &mut colors,
      (false, false),
    );

    assert_eq!(positions, Some(vec![0.0, 0.5, 0.5, 1.0]));
    assert_eq!(
      colors.iter().map(|color| color[0]).collect::<Vec<_>>(),
      [0.0, 0.0, 240.0, 240.0]
    );
  }
}
