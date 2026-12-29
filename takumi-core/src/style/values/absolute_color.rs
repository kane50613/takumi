//! A colour as Blink holds it: parameters as floats in the space the colour was written in, each
//! of which can be missing. Follows Blink's `Color` in
//! third_party/blink/renderer/platform/graphics/color.cc, under the notice in LICENSE-CHROMIUM.

use std::{array::from_fn, fmt};

use crate::style::HueDirection;

use super::color_space::{
  ColorSpace, hsl_to_srgb, hwb_to_srgb, lab_to_lch, lab_to_xyz_d50, lch_to_lab, oklab_to_xyz_d50,
  rgb_to_xyz_d50, srgb_legacy_to_srgb, srgb_linear_to_srgb, srgb_to_hsl, srgb_to_hwb,
  srgb_to_srgb_legacy, xyz_d50_to_lab, xyz_d50_to_oklab, xyz_d50_to_rgb,
};
use crate::style::{
  Color, ToCss,
  values::number::{DEFAULT_PRECISION, FixedPrecision},
};

/// Blink's `kAchromaticChromaThresholdLch`.
const ACHROMATIC_CHROMA_THRESHOLD_LCH: f32 = 0.02;
/// Blink's `kAchromaticChromaThresholdOklch`.
const ACHROMATIC_CHROMA_THRESHOLD_OKLCH: f32 = 0.00005;

/// Blink's `Color`: a computed colour in the space it was written in, before it is painted.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AbsoluteColor {
  color_space: ColorSpace,
  params: [f32; 3],
  alpha: f32,
  /// Whether each parameter, then alpha, is `none`.
  missing: [bool; 4],
}

/// The bits of an [`AbsoluteColor`], which hash and compare as Blink's `Color::GetHash` does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct AbsoluteColorKey {
  color_space: ColorSpace,
  bits: [u32; 4],
  missing: [bool; 4],
}

impl Default for AbsoluteColor {
  fn default() -> Self {
    Self::TRANSPARENT
  }
}

impl From<Color> for AbsoluteColor {
  fn from(color: Color) -> Self {
    Self::from_rgba8(color)
  }
}

impl AbsoluteColor {
  /// Blink's `Color::kTransparent`.
  pub const TRANSPARENT: Self = Self::from_rgba8(Color::transparent());
  /// Blink's `Color::kBlack`.
  pub const BLACK: Self = Self::from_rgba8(Color::black());
  /// Blink's `Color::kWhite`.
  pub(crate) const WHITE: Self = Self::from_rgba8(Color::white());

  /// Blink's `Color::FromRGBA32`: a legacy `rgb()` colour of 8-bit channels.
  pub const fn from_rgba8(Color([r, g, b, a]): Color) -> Self {
    Self {
      color_space: ColorSpace::SrgbLegacy,
      params: [r as f32, g as f32, b as f32],
      alpha: a as f32 / 255.0,
      missing: [false; 4],
    }
  }

  /// Unpremultiplied sRGB `color` as Blink holds an 8-bit color, in the legacy sRGB space.
  pub(crate) fn from_srgb_float([red, green, blue, alpha]: [f32; 4]) -> Self {
    Self {
      color_space: ColorSpace::SrgbLegacy,
      params: srgb_to_srgb_legacy([red, green, blue]),
      alpha,
      missing: [false; 4],
    }
  }

  /// Blink's `Color::FromColorSpace`: `None` marks a missing component, alpha clamps to 0 to 1,
  /// lightness to its range, and chroma to be non-negative.
  pub(crate) fn from_color_space(
    color_space: ColorSpace,
    params: [Option<f32>; 3],
    alpha: Option<f32>,
  ) -> Self {
    let mut result = Self {
      color_space,
      params: params.map(|param| param.unwrap_or(0.0)),
      alpha: alpha.map_or(0.0, |alpha| alpha.clamp(0.0, 1.0)),
      missing: [
        params[0].is_none(),
        params[1].is_none(),
        params[2].is_none(),
        alpha.is_none(),
      ],
    };

    if color_space.is_lightness_first_component() && !result.params[0].is_nan() {
      let max = if matches!(color_space, ColorSpace::Lab | ColorSpace::Lch) {
        100.0
      } else {
        1.0
      };

      result.params[0] = result.params[0].clamp(0.0, max);
    }

    if color_space.is_chroma_second_component() {
      result.params[1] = result.params[1].max(0.0);
    }

    result
  }

  /// The colour's bits, for a hash key.
  pub(crate) fn key(&self) -> AbsoluteColorKey {
    let [p0, p1, p2] = self.params;

    AbsoluteColorKey {
      color_space: self.color_space,
      bits: [p0, p1, p2, self.alpha].map(f32::to_bits),
      missing: self.missing,
    }
  }

  /// The space the colour is in.
  pub fn color_space(&self) -> ColorSpace {
    self.color_space
  }

  /// The alpha, 0 if it is missing.
  pub fn alpha(&self) -> f32 {
    self.alpha
  }

  /// Each parameter, then alpha, `None` if it is missing.
  pub fn components(&self) -> [Option<f32>; 4] {
    let [p0, p1, p2] = self.params;
    let values = [p0, p1, p2, self.alpha];

    from_fn(|index| (!self.missing[index]).then_some(values[index]))
  }

  /// Blink's `Color::HasNoneParams`.
  fn has_missing_components(&self) -> bool {
    self.missing.contains(&true)
  }

  /// Blink's `Color::IsLegacy`: written in a form that predates CSS Color 4, with nothing missing.
  pub(crate) fn is_legacy(&self) -> bool {
    self.color_space.is_legacy() && !self.has_missing_components()
  }

  /// Blink's `Color::IsFullyTransparent`.
  pub(crate) fn is_fully_transparent(&self) -> bool {
    self.alpha <= 0.0
  }

  /// Blink's `Color::IsOpaque`.
  pub(crate) fn is_opaque(&self) -> bool {
    self.alpha >= 1.0
  }

  /// Blink's `Color::GetColorInterpolationSpace`: sRGB for a legacy colour, Oklab otherwise.
  pub(crate) fn interpolation_space(&self) -> ColorSpace {
    if self.is_legacy() {
      ColorSpace::SrgbLegacy
    } else {
      ColorSpace::Oklab
    }
  }

  /// Blink's `Color::ToXYZD50`, without the gamut mapping of the disabled `kBakedGamutMapping`.
  fn to_xyz_d50(self) -> [f32; 3] {
    match self.color_space {
      ColorSpace::SrgbLegacy => rgb_to_xyz_d50(ColorSpace::Srgb, srgb_legacy_to_srgb(self.params)),
      ColorSpace::Lab => lab_to_xyz_d50(self.params),
      ColorSpace::Oklab => oklab_to_xyz_d50(self.params),
      ColorSpace::Lch => lab_to_xyz_d50(lch_to_lab(self.params)),
      ColorSpace::Oklch => oklab_to_xyz_d50(lch_to_lab(self.params)),
      ColorSpace::Hsl => rgb_to_xyz_d50(ColorSpace::Srgb, hsl_to_srgb(self.params)),
      ColorSpace::Hwb => rgb_to_xyz_d50(ColorSpace::Srgb, hwb_to_srgb(self.params)),
      space => rgb_to_xyz_d50(space, self.params),
    }
  }

  /// Blink's `Color::ToSRGB`: the parameters in extended sRGB, from 0 to 1 inside the gamut.
  fn to_srgb(self) -> [f32; 3] {
    match self.color_space {
      ColorSpace::Srgb => self.params,
      ColorSpace::SrgbLegacy => srgb_legacy_to_srgb(self.params),
      ColorSpace::SrgbLinear => srgb_linear_to_srgb(self.params),
      ColorSpace::Hsl => hsl_to_srgb(self.params),
      ColorSpace::Hwb => hwb_to_srgb(self.params),
      _ => xyz_d50_to_rgb(ColorSpace::Srgb, self.to_xyz_d50()),
    }
  }

  /// Blink's `Color::toSkColor4f`: unpremultiplied extended sRGB, the colour painting starts from.
  pub(crate) fn to_srgb_float(self) -> [f32; 4] {
    let [r, g, b] = self.to_srgb();

    [r, g, b, self.alpha]
  }

  /// The 8-bit sRGB colour Skia's `SkColor4f::toSkColor` makes of [`Self::to_srgb_float`], where
  /// painting clamps an out-of-gamut colour.
  pub fn to_rgba8(self) -> Color {
    Color(
      self
        .to_srgb_float()
        .map(|channel| (channel * 255.0 + 0.5).clamp(0.0, 255.0) as u8),
    )
  }

  /// Blink's `Color::FromColorSpace` of this colour's space and parameters with `alpha`, as
  /// `BoxBorderPainter::PaintSide` repaints a side inside its opacity layers.
  pub(crate) fn with_alpha(self, alpha: f32) -> Self {
    Self::from_color_space(self.color_space, self.params.map(Some), Some(alpha))
  }

  /// Blink's `Color::MakeOpaque`.
  pub(crate) fn opaque(mut self) -> Self {
    self.alpha = 1.0;
    self
  }

  /// Blink's `Color::Light`, which lightens the lit edge of a 3D border.
  pub(crate) fn light(self) -> Self {
    const LIGHTENED_BLACK: AbsoluteColor = AbsoluteColor::from_rgba8(Color([84, 84, 84, 255]));

    if self == Self::BLACK {
      return LIGHTENED_BLACK;
    }

    let mut srgb = self;

    srgb.convert_to(ColorSpace::Srgb);

    let v = srgb.max_param();

    if v == 0.0 {
      return Self {
        alpha: srgb.alpha,
        ..LIGHTENED_BLACK
      };
    }

    srgb.scale_params_to_8_bit(1.0f32.min(v + 0.33) / v);
    srgb
  }

  /// Blink's `Color::Dark`, which darkens the shaded edge of a 3D border.
  pub(crate) fn dark(self) -> Self {
    const DARKENED_WHITE: AbsoluteColor = AbsoluteColor::from_rgba8(Color([171, 171, 171, 255]));

    if self == Self::WHITE {
      return DARKENED_WHITE;
    }

    let mut srgb = self;

    srgb.convert_to(ColorSpace::Srgb);

    let v = srgb.max_param();

    srgb.scale_params_to_8_bit(if v == 0.0 {
      0.0
    } else {
      0.0f32.max((v - 0.33) / v)
    });
    srgb
  }

  /// Blink's `BoxBorderPainter::CalculateInsetOutsetColor`: the colour of one edge of an `inset`,
  /// `outset`, `groove` or `ridge` border, where `darken` picks the shaded edge.
  pub(crate) fn inset_outset(self, darken: bool) -> Self {
    /// The relative luminance of rgb(32, 32, 32).
    const DARK_LUMINANCE: f32 = 0.014_443_844;
    /// The relative luminance of rgb(235, 235, 235).
    const LIGHT_LUMINANCE: f32 = 0.830_77;

    let luminance = self.relative_luminance();

    if luminance <= DARK_LUMINANCE {
      return if darken {
        self.light()
      } else {
        self.light().light()
      };
    }

    if darken {
      return self.dark();
    }

    if luminance > LIGHT_LUMINANCE {
      self
    } else {
      self.light()
    }
  }

  /// The relative luminance `color_utils::GetRelativeLuminance4f` takes of
  /// [`Self::to_srgb_float`].
  fn relative_luminance(self) -> f32 {
    let linearize = |component: f32| {
      if component <= 0.040_45 {
        component / 12.92
      } else {
        ((component + 0.055) / 1.055).powf(2.4)
      }
    };
    let [r, g, b, _] = self.to_srgb_float();

    0.2126 * linearize(r) + 0.7152 * linearize(g) + 0.0722 * linearize(b)
  }

  /// The largest parameter, as `std::max` picks it.
  fn max_param(&self) -> f32 {
    let [p0, p1, p2] = self.params;

    p0.max(p1).max(p2)
  }

  /// Every parameter multiplied by `factor` and truncated to a multiple of 1/255, as Blink's
  /// `QuantizeTo8Bit` does.
  fn scale_params_to_8_bit(&mut self, factor: f32) {
    let scale = 256.0f32.next_down();

    self.params = self
      .params
      .map(|param| ((param * factor * scale) as i32) as f32 / 255.0);
  }

  /// Blink's `Color::ResolveMissingComponents`: missing parameters become zero.
  fn resolve_missing_components(&mut self) {
    for index in 0..3 {
      if self.missing[index] {
        self.params[index] = 0.0;
        self.missing[index] = false;
      }
    }
  }

  /// Blink's `Color::ConvertToColorSpace`, which resolves missing parameters to zero.
  pub(crate) fn convert_to(&mut self, destination: ColorSpace) {
    self.convert(destination, true);
  }

  /// Blink's `Color::ConvertToColorSpace`.
  pub(crate) fn convert(&mut self, destination: ColorSpace, resolve_missing_components: bool) {
    if self.color_space == destination {
      return;
    }

    if resolve_missing_components {
      self.resolve_missing_components();
    }

    match destination {
      ColorSpace::XyzD65
      | ColorSpace::XyzD50
      | ColorSpace::SrgbLinear
      | ColorSpace::DisplayP3
      | ColorSpace::DisplayP3Linear
      | ColorSpace::A98Rgb
      | ColorSpace::ProphotoRgb
      | ColorSpace::Rec2020 => {
        self.params = xyz_d50_to_rgb(destination, self.to_xyz_d50());
      }
      ColorSpace::Lab => {
        self.params = if self.color_space == ColorSpace::Lch {
          lch_to_lab(self.params)
        } else {
          xyz_d50_to_lab(self.to_xyz_d50())
        };
      }
      ColorSpace::Oklab => {
        self.params = if self.color_space == ColorSpace::Oklch {
          lch_to_lab(self.params)
        } else {
          xyz_d50_to_oklab(self.to_xyz_d50())
        };
      }
      ColorSpace::Lch => {
        self.params = if self.color_space == ColorSpace::Lab {
          lab_to_lch(self.params)
        } else {
          lab_to_lch(xyz_d50_to_lab(self.to_xyz_d50()))
        };
        self.params[2] = angle_to_unit_circle_degrees(self.params[2]);

        // The hue is powerless for an achromatic colour.
        if self.params[1] <= ACHROMATIC_CHROMA_THRESHOLD_LCH {
          self.missing[2] = true;
        }
      }
      ColorSpace::Oklch => {
        if self.color_space == ColorSpace::Oklab {
          self.params = lab_to_lch(self.params);
        } else {
          self.params = lab_to_lch(xyz_d50_to_oklab(self.to_xyz_d50()));
          self.params[2] = angle_to_unit_circle_degrees(self.params[2]);
        }

        if self.params[1] <= ACHROMATIC_CHROMA_THRESHOLD_OKLCH {
          self.missing[2] = true;
        }
      }
      ColorSpace::Srgb => self.params = self.to_srgb(),
      ColorSpace::SrgbLegacy => self.params = srgb_to_srgb_legacy(self.to_srgb()),
      ColorSpace::Hsl => {
        self.params = srgb_to_hsl(self.to_srgb());

        if self.params[1] == 0.0 {
          self.missing[0] = true;
        }
      }
      ColorSpace::Hwb => {
        self.params = srgb_to_hwb(self.to_srgb());

        if self.params[1] + self.params[2] >= 1.0 {
          self.missing[0] = true;
        }
      }
    }

    self.color_space = destination;
  }

  /// Blink's `Color::ConvertToColorSpaceForInterpolation`: missing parameters with an analogous
  /// parameter in `destination` stay missing.
  pub(crate) fn convert_for_interpolation(&mut self, destination: ColorSpace) {
    if self.color_space == destination {
      return;
    }

    let analogous = self.analogous_missing_components(destination);

    self.convert_to(destination);

    for (index, missing) in analogous.into_iter().enumerate() {
      if missing {
        self.params[index] = 0.0;
        self.missing[index] = true;
      }
    }
  }

  /// Blink's `Color::GetAnalogousMissingComponents`.
  fn analogous_missing_components(&self, destination: ColorSpace) -> [bool; 3] {
    let [p0, p1, p2] = [self.missing[0], self.missing[1], self.missing[2]];
    let is_lab = |space| matches!(space, ColorSpace::Lab | ColorSpace::Oklab);
    let is_lch = |space| matches!(space, ColorSpace::Lch | ColorSpace::Oklch);
    let is_rgb_or_xyz =
      |space: ColorSpace| space.is_predefined() || space == ColorSpace::SrgbLegacy;

    if p0 && p1 && p2 {
      return [p0, p1, p2];
    }

    match self.color_space {
      source if is_rgb_or_xyz(source) && is_rgb_or_xyz(destination) => [p0, p1, p2],
      ColorSpace::Lab | ColorSpace::Oklab => {
        let ab = p1 && p2;

        if is_lab(destination) {
          [p0, p1, p2]
        } else if is_lch(destination) {
          [p0, ab, ab]
        } else if destination == ColorSpace::Hsl {
          [ab, ab, p0]
        } else {
          [false; 3]
        }
      }
      ColorSpace::Lch | ColorSpace::Oklch => {
        if is_lch(destination) {
          [p0, p1, p2]
        } else if destination == ColorSpace::Hsl {
          [p2, p1, p0]
        } else if destination == ColorSpace::Hwb {
          let lc = p0 && p1;

          [p2, lc, lc]
        } else if is_lab(destination) {
          let ch = p1 && p2;

          [p0, ch, ch]
        } else {
          [false; 3]
        }
      }
      ColorSpace::Hsl => {
        if is_lch(destination) {
          [p2, p1, p0]
        } else if is_lab(destination) {
          let hs = p0 && p1;

          [p2, hs, hs]
        } else if destination == ColorSpace::Hwb {
          let sl = p1 && p2;

          [p0, sl, sl]
        } else {
          [false; 3]
        }
      }
      ColorSpace::Hwb => {
        let wb = p1 && p2;

        if destination == ColorSpace::Hsl {
          [p0, wb, wb]
        } else if is_lch(destination) {
          [wb, wb, p0]
        } else {
          [false; 3]
        }
      }
      _ => [false; 3],
    }
  }

  /// Blink's `Color::SubstituteMissingParameters`: a component missing from one colour takes the
  /// other's.
  fn substitute_missing_components(first: &mut Self, second: &mut Self) {
    for index in 0..4 {
      let (first_value, second_value) = if index == 3 {
        (&mut first.alpha, &mut second.alpha)
      } else {
        (&mut first.params[index], &mut second.params[index])
      };

      if first.missing[index] && !second.missing[index] {
        *first_value = *second_value;
        first.missing[index] = false;
      } else if second.missing[index] && !first.missing[index] {
        *second_value = *first_value;
        second.missing[index] = false;
      }
    }
  }

  /// Blink's `Color::PremultiplyColor`, which leaves the hue alone and returns the alpha.
  fn premultiply(&mut self) -> f32 {
    if self.missing[3] {
      return self.alpha;
    }

    let alpha = self.alpha;
    let hue_index = self.color_space.hue_index();

    for (index, param) in self.params.iter_mut().enumerate() {
      if hue_index != Some(index) {
        *param *= alpha;
      }
    }

    self.alpha = 1.0;
    alpha
  }

  /// Blink's `Color::UnpremultiplyColor`.
  fn unpremultiply(&mut self) {
    if self.missing[3] || self.alpha == 0.0 {
      return;
    }

    let hue_index = self.color_space.hue_index();

    for (index, param) in self.params.iter_mut().enumerate() {
      if hue_index != Some(index) {
        *param /= self.alpha;
      }
    }
  }

  /// Blink's `Color::InterpolateColors`: the colour `progress` of the way from `from` to `to` in
  /// `space`, with premultiplied alpha. A component missing from both stays missing.
  pub(crate) fn interpolate(
    space: ColorSpace,
    hue_direction: HueDirection,
    mut from: Self,
    mut to: Self,
    progress: f32,
  ) -> Self {
    from.convert_for_interpolation(space);
    to.convert_for_interpolation(space);

    Self::substitute_missing_components(&mut from, &mut to);

    let from_alpha = from.premultiply();
    let to_alpha = to.premultiply();
    let hue_index = space.hue_index();
    let params = from_fn(|index| {
      if from.missing[index] && to.missing[index] {
        return None;
      }

      let (start, end) = (from.params[index], to.params[index]);

      Some(if hue_index == Some(index) {
        interpolate_hue(start, end, progress, hue_direction)
      } else {
        blend(start, end, progress)
      })
    });
    let alpha =
      (!(from.missing[3] && to.missing[3])).then(|| blend(from_alpha, to_alpha, progress));
    let mut result = Self::from_color_space(space, params, alpha);

    result.unpremultiply();
    result
  }

  /// Blink's `Color::FromColorMix` of two colours: `percentages` are each colour's share, and
  /// `alpha_multiplier` scales the mixed alpha.
  pub(crate) fn from_color_mix(
    space: ColorSpace,
    hue_direction: HueDirection,
    [first, second]: [Self; 2],
    [first_percentage, second_percentage]: [f64; 2],
    alpha_multiplier: f32,
  ) -> Self {
    let combined_percentage = first_percentage + second_percentage;
    // https://github.com/w3c/csswg-drafts/issues/14013
    let progress = if combined_percentage == 0.0 {
      0.5
    } else {
      second_percentage / combined_percentage
    };
    let mut result = Self::interpolate(space, hue_direction, first, second, progress as f32);

    result.alpha *= alpha_multiplier;
    result
  }

  /// Blink's `Color::ResolveNonFiniteValues`: `calc(NaN)` becomes zero and an infinity the bound of
  /// its channel, while finite values stay out of gamut.
  pub(crate) fn resolve_non_finite_values(&mut self) {
    let resolve = |value: f32, negative: f32, positive: f32| {
      if value.is_nan() {
        0.0
      } else if value == f32::NEG_INFINITY {
        negative
      } else if value == f32::INFINITY {
        positive
      } else {
        value
      }
    };

    if self.color_space.is_lightness_first_component() {
      self.params[0] = resolve(self.params[0], 0.0, 100.0);
    }

    if self.color_space.is_chroma_second_component() && self.params[1] == f32::NEG_INFINITY {
      self.params[1] = 0.0;
    }

    if self.color_space == ColorSpace::SrgbLegacy {
      self.params = self.params.map(|param| resolve(param, 0.0, 1.0));
    }

    self.params = self
      .params
      .map(|param| if param.is_nan() { 0.0 } else { param });
    self.alpha = resolve(self.alpha, 0.0, 1.0);
  }

  /// Blink's `Color::SerializeLegacyColorAsCSSColor`.
  fn write_legacy<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    // https://crbug.com/1425856
    const EPSILON: f32 = 1e-07;

    let opaque = self.is_opaque() && self.alpha.is_finite();
    let rgb = match self.color_space {
      ColorSpace::Hsl => srgb_to_srgb_legacy(hsl_to_srgb(self.params).map(|c| c + EPSILON)),
      ColorSpace::Hwb => srgb_to_srgb_legacy(hwb_to_srgb(self.params).map(|c| c + EPSILON)),
      _ => self.params,
    };
    let [r, g, b] = rgb.map(|channel| f64::from(channel).clamp(0.0, 255.0).round());

    write!(
      dest,
      "{}({r}, {g}, {b}",
      if opaque { "rgb" } else { "rgba" }
    )?;

    if !self.is_opaque() {
      let int_alpha = ((f64::from(self.alpha + EPSILON) * 255.0).round()).clamp(0.0, 255.0);
      let two_decimal_alpha = ((int_alpha * 100.0 / 255.0).round() / 100.0) as f32;

      if (two_decimal_alpha * 255.0).round() == int_alpha as f32 {
        write!(
          dest,
          ", {}",
          FixedPrecision::new(f64::from(two_decimal_alpha), 2)
        )?;
      } else {
        let three_decimal_alpha = ((int_alpha * 1000.0 / 255.0).round() / 1000.0) as f32;

        write!(
          dest,
          ", {}",
          FixedPrecision::new(f64::from(three_decimal_alpha), 3)
        )?;
      }
    }

    dest.write_char(')')
  }

  /// Blink's `Color::SerializeInternal` and `Color::SerializeModernHslAndHwb`.
  fn write_modern<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    let percentage_params = matches!(self.color_space, ColorSpace::Hsl | ColorSpace::Hwb);

    if percentage_params || self.color_space.is_lightness_first_component() {
      write!(dest, "{}(", self.color_space.name())?;
    } else {
      write!(dest, "color({} ", self.color_space.name())?;
    }

    for (index, param) in self.params.into_iter().enumerate() {
      if index > 0 {
        dest.write_char(' ')?;
      }

      if self.missing[index] {
        dest.write_str("none")?;
      } else if percentage_params && index > 0 {
        write_param(dest, param * 100.0, "%")?;
      } else {
        write_param(dest, param, "")?;
      }
    }

    if self.alpha != 1.0 || self.missing[3] {
      dest.write_str(" / ")?;

      if self.missing[3] {
        dest.write_str("none")?;
      } else {
        write!(
          dest,
          "{}",
          FixedPrecision::new(f64::from(self.alpha), DEFAULT_PRECISION)
        )?;
      }
    }

    dest.write_char(')')
  }
}

impl ToCss for AbsoluteColor {
  /// Blink's `Color::SerializeAsCSSColor`.
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    if self.is_legacy() {
      return self.write_legacy(dest);
    }

    if self.color_space == ColorSpace::SrgbLegacy {
      let mut srgb = *self;

      srgb.convert(ColorSpace::Srgb, false);

      return srgb.write_modern(dest);
    }

    self.write_modern(dest)
  }
}

/// Blink's `ColorParamToString`: a parameter with up to six significant digits, `unit` after it.
fn write_param<W: fmt::Write>(dest: &mut W, param: f32, unit: &str) -> fmt::Result {
  if param.is_finite() {
    return write!(
      dest,
      "{}{unit}",
      FixedPrecision::new(f64::from(param), DEFAULT_PRECISION)
    );
  }

  // https://www.w3.org/TR/css-values-4/#calc-serialize
  let value = if param.is_nan() {
    "NaN"
  } else if param < 0.0 {
    "-infinity"
  } else {
    "infinity"
  };

  if unit.is_empty() {
    write!(dest, "calc({value})")
  } else {
    write!(dest, "calc({value} * 1{unit})")
  }
}

/// Blink's `AngleToUnitCircleDegrees`.
fn angle_to_unit_circle_degrees(angle: f32) -> f32 {
  ((angle % 360.0) + 360.0) % 360.0
}

/// Blink's `Blend` of two floats, which subtracts them in single precision and blends the
/// difference in double precision.
fn blend(from: f32, to: f32, progress: f32) -> f32 {
  (f64::from(from) + f64::from(to - from) * f64::from(progress)) as f32
}

/// Blink's `Color::HueInterpolation`.
fn interpolate_hue(mut from: f32, mut to: f32, progress: f32, direction: HueDirection) -> f32 {
  match direction {
    HueDirection::Longer => {
      let difference = to - from;

      if difference > 0.0 && difference < 180.0 {
        from += 360.0;
      } else if difference > -180.0 && difference <= 0.0 {
        to += 360.0;
      }
    }
    HueDirection::Increasing => {
      if to < from {
        to += 360.0;
      }
    }
    HueDirection::Decreasing => {
      if from < to {
        from += 360.0;
      }
    }
    _ => {
      let difference = to - from;

      if difference > 180.0 {
        from += 360.0;
      } else if difference < -180.0 {
        to += 360.0;
      }
    }
  }

  angle_to_unit_circle_degrees(blend(from, to, progress))
}

#[cfg(test)]
mod tests {
  use super::*;

  fn oklch(l: Option<f32>, c: Option<f32>, h: Option<f32>) -> AbsoluteColor {
    AbsoluteColor::from_color_space(ColorSpace::Oklch, [l, c, h], Some(1.0))
  }

  #[test]
  fn an_rgba8_colour_paints_as_itself() {
    for rgba in [[0, 0, 0, 0], [255, 0, 153, 255], [12, 34, 56, 128]] {
      assert_eq!(AbsoluteColor::from(Color(rgba)).to_rgba8(), Color(rgba));
    }
  }

  #[test]
  fn a_missing_component_takes_the_other_colours() {
    let mixed = AbsoluteColor::interpolate(
      ColorSpace::Oklch,
      HueDirection::Shorter,
      oklch(Some(0.5), Some(0.1), None),
      oklch(Some(0.7), Some(0.2), Some(120.0)),
      0.5,
    );

    assert_eq!(mixed.components()[2], Some(120.0));
    assert!((mixed.components()[0].unwrap_or_default() - 0.6).abs() < 1e-6);
  }

  #[test]
  fn a_component_missing_from_both_stays_missing() {
    let mixed = AbsoluteColor::interpolate(
      ColorSpace::Oklch,
      HueDirection::Shorter,
      oklch(Some(0.5), Some(0.1), None),
      oklch(Some(0.7), Some(0.2), None),
      0.5,
    );

    assert_eq!(mixed.components()[2], None);
  }

  #[test]
  fn an_out_of_gamut_colour_keeps_its_float_srgb() {
    let p3_green = AbsoluteColor::from_color_space(
      ColorSpace::DisplayP3,
      [Some(0.0), Some(1.0), Some(0.0)],
      Some(1.0),
    );
    let [r, g, _, _] = p3_green.to_srgb_float();

    assert!(r < 0.0 && g > 1.0, "{:?}", p3_green.to_srgb_float());
    assert_eq!(p3_green.to_rgba8(), Color([0, 255, 0, 255]));
  }

  #[test]
  fn dark_and_light_follow_blink() {
    let rgb = |r, g, b| AbsoluteColor::from(Color([r, g, b, 255]));

    assert_eq!(
      AbsoluteColor::WHITE.dark().to_rgba8(),
      Color([171, 171, 171, 255])
    );
    assert_eq!(
      AbsoluteColor::BLACK.light().to_rgba8(),
      Color([84, 84, 84, 255])
    );
    assert_eq!(
      rgb(100, 116, 139).dark().to_rgba8(),
      Color([39, 45, 55, 255])
    );
  }

  #[test]
  fn a_very_dark_3d_border_lightens_both_edges() {
    assert_eq!(
      AbsoluteColor::BLACK.inset_outset(true).to_rgba8(),
      Color([84, 84, 84, 255])
    );
    assert_eq!(
      AbsoluteColor::BLACK.inset_outset(false).to_rgba8(),
      Color([168, 168, 168, 255])
    );
  }

  #[test]
  fn a_very_light_3d_border_keeps_its_lit_edge() {
    assert_eq!(
      AbsoluteColor::WHITE.inset_outset(false),
      AbsoluteColor::WHITE
    );
    assert_eq!(
      AbsoluteColor::WHITE.inset_outset(true).to_rgba8(),
      Color([171, 171, 171, 255])
    );
  }

  #[test]
  fn serializes_as_blink_does() {
    let cases = [
      (
        AbsoluteColor::from(Color([255, 0, 153, 255])),
        "rgb(255, 0, 153)",
      ),
      (
        AbsoluteColor::from(Color([255, 0, 153, 128])),
        "rgba(255, 0, 153, 0.5)",
      ),
      (oklch(Some(0.5), Some(0.1), None), "oklch(0.5 0.1 none)"),
      (
        AbsoluteColor::from_color_space(
          ColorSpace::Hsl,
          [Some(120.0), Some(0.5), None],
          Some(0.25),
        ),
        "hsl(120 50% none / 0.25)",
      ),
      (
        AbsoluteColor::from_color_space(
          ColorSpace::DisplayP3,
          [Some(0.0), Some(1.0), Some(0.0)],
          Some(1.0),
        ),
        "color(display-p3 0 1 0)",
      ),
    ];

    for (color, css) in cases {
      assert_eq!(color.to_css_string(), css);
    }
  }
}
