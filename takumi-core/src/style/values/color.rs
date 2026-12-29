use std::{
  array::from_fn,
  fmt::{self, Display},
  sync::Arc,
};

use cssparser::{
  Parser, Token,
  color::{all_named_colors, parse_hash_color},
  match_ignore_ascii_case,
};

use super::{
  absolute_color::AbsoluteColor,
  color_function::{RelativeColorValue, interpolation_space_from_name, parse_color_function},
  color_space::{ColorSpace, HueDirection},
};

use crate::{
  resources::image_buffer::premultiply_pixel,
  style::{
    Animatable, FromCss, FromCssStr, MakeComputed, MathExpr, ParseMode, ParseResult, SizingContext,
    ToCss, impl_css_enum, parse_nested_block,
    tw::{
      Namespace, TailwindPropertyParser, extract_arbitrary_value, parse_opacity_modifier,
      with_opacity,
    },
    unexpected_token,
    values::{
      math::{interpolate_number, mul_div_255},
      math_expression::{ColorMathKind, is_math_function, numeric_value, parse_color_math},
      number::NumericLiteral,
    },
  },
  viewport::ColorScheme,
};

/// Color interpolation configuration used by functions like `color-mix()` and gradients.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct ColorInterpolationMethod {
  /// The color space used to interpolate between two colors.
  pub(crate) color_space: ColorSpace,
  /// Optional hue interpolation strategy for cylindrical color spaces.
  pub(crate) hue_direction: HueDirection,
  /// Whether the author wrote the method, rather than a gradient defaulting to it.
  pub(crate) specified: bool,
}

impl Default for ColorInterpolationMethod {
  /// <https://developer.mozilla.org/en-US/docs/Web/CSS/color-interpolation-method>: interpolating
  /// `<color>` values defaults to Oklab.
  fn default() -> Self {
    Self::MODERN
  }
}

impl ColorInterpolationMethod {
  /// Gradient default while every stop is written in a legacy form
  /// (css-color-4 §12.2, Blink `Gradient::CreateShaderInternal`).
  pub(crate) const LEGACY: Self = Self {
    color_space: ColorSpace::Srgb,
    hue_direction: HueDirection::Shorter,
    specified: false,
  };
  /// Gradient default once any stop uses a modern color function.
  pub(crate) const MODERN: Self = Self {
    color_space: ColorSpace::Oklab,
    hue_direction: HueDirection::Shorter,
    specified: false,
  };

  /// The method Blink mixes a gradient's stop colors in, for its color hints and its stops before
  /// the start of a radial gradient: sRGB unless the author wrote one.
  pub(crate) fn stop_mixing(self) -> Self {
    if self.specified { self } else { Self::LEGACY }
  }

  /// The color space colors interpolate in.
  pub fn color_space(self) -> ColorSpace {
    self.color_space
  }

  /// How hues interpolate in a cylindrical color space.
  pub fn hue_direction(self) -> HueDirection {
    self.hue_direction
  }

  pub(crate) const fn gradient_default(has_modern_stop: bool) -> Self {
    if has_modern_stop {
      Self::MODERN
    } else {
      Self::LEGACY
    }
  }

  /// Blink's `Color::InterpolateColors`: `from` mixed toward `to` by `weight` in this space,
  /// premultiplied, sRGB in the legacy form when the author wrote no method.
  pub(crate) fn mix(self, from: [f32; 4], to: [f32; 4], weight: f32) -> [f32; 4] {
    let space = match self.color_space {
      ColorSpace::Srgb if !self.specified => ColorSpace::SrgbLegacy,
      space => space,
    };

    AbsoluteColor::interpolate(
      space,
      self.hue_direction,
      AbsoluteColor::from_srgb_float(from),
      AbsoluteColor::from_srgb_float(to),
      weight,
    )
    .to_srgb_float()
  }
}

impl<'i> FromCss<'i> for ColorInterpolationMethod {
  fn from_css_in(input: &mut Parser<'i>, _mode: ParseMode) -> ParseResult<'i, Self> {
    input.expect_ident_matching("in")?;

    let token = input.next()?;
    let Token::Ident(color_space_ident) = token else {
      return Err(unexpected_token!(token));
    };

    let Some(color_space) = interpolation_space_from_name(color_space_ident) else {
      return Err(unexpected_token!(token));
    };

    let hue_direction = input
      .try_parse(|input| -> ParseResult<'i, HueDirection> {
        let token = input.next()?;
        let Token::Ident(ident) = token else {
          return Err(unexpected_token!(token));
        };

        let direction = match_ignore_ascii_case! { &ident,
          "shorter" => HueDirection::Shorter,
          "longer" => HueDirection::Longer,
          "increasing" => HueDirection::Increasing,
          "decreasing" => HueDirection::Decreasing,
          _ => return Err(unexpected_token!(token)),
        };

        input.expect_ident_matching("hue")?;

        Ok(direction)
      })
      .ok();

    if hue_direction.is_some() && color_space.hue_index().is_none() {
      return Err(input.new_error_for_next_token());
    }

    Ok(Self {
      color_space,
      hue_direction: hue_direction.unwrap_or(HueDirection::Shorter),
      specified: true,
    })
  }

  const VALID_TOKENS: &'static [&'static str] = &["<in <color-space>>"];
}

impl ToCss for ColorInterpolationMethod {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    let hue = match self.hue_direction {
      HueDirection::Shorter => "",
      HueDirection::Longer => " longer hue",
      HueDirection::Increasing => " increasing hue",
      HueDirection::Decreasing => " decreasing hue",
    };
    write!(dest, "in {}{hue}", self.color_space.name())
  }
}

/// Represents a color with 8-bit RGBA components.
#[derive(Debug, Default, Clone, PartialEq, Copy)]
pub struct Color(pub [u8; 4]);

impl From<[u8; 4]> for Color {
  fn from(value: [u8; 4]) -> Self {
    Self(value)
  }
}

impl From<[f32; 4]> for Color {
  fn from(value: [f32; 4]) -> Self {
    Self([
      value[0].clamp(0.0, 255.0).round() as u8,
      value[1].clamp(0.0, 255.0).round() as u8,
      value[2].clamp(0.0, 255.0).round() as u8,
      value[3].clamp(0.0, 255.0).round() as u8,
    ])
  }
}

/// A `<color>` value: as specified, the tree of Blink's colour `CSSValue`s, and once computed,
/// Blink's `StyleColor`.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub enum ColorInput {
  /// Inherit from the `color` value.
  #[default]
  CurrentColor,
  /// A colour, in the space it was written in.
  Value(AbsoluteColor),
  /// A named colour or `transparent`, computing to its colour.
  Named(NamedColor),
  /// A system colour keyword, computing to its colour in the used color scheme.
  System(SystemColor),
  /// A `light-dark()` pair, computing to one of its colours by the used color scheme.
  LightDark(Arc<LightDarkValuePair>),
  /// A `color-mix()`, which stays unresolved once computed while an operand depends on
  /// `currentColor`.
  ColorMix(Arc<ColorMixValue>),
  /// A relative colour, which stays unresolved once computed while its origin depends on
  /// `currentColor`.
  RelativeColor(Arc<RelativeColorValue>),
}

impl MakeComputed for ColorInput {
  fn make_computed(&mut self, sizing: &SizingContext) {
    if !matches!(self, ColorInput::CurrentColor | ColorInput::Value(_)) {
      *self = self.resolve_color_value(sizing.color_scheme);
    }
  }
}

impl Animatable for ColorInput {
  /// Blink's `CSSColorInterpolationType`: an unresolved colour function blends as
  /// `InterpolableStyleColor`, and any other colour as `InterpolableColor`.
  fn interpolate(
    &mut self,
    from: &Self,
    to: &Self,
    progress: f32,
    sizing: &SizingContext,
    current_color: AbsoluteColor,
  ) {
    let from = from.resolve_color_value(sizing.color_scheme);
    let to = to.resolve_color_value(sizing.color_scheme);

    if from == ColorInput::CurrentColor && to == ColorInput::CurrentColor {
      *self = ColorInput::CurrentColor;
      return;
    }

    if from.is_unresolved_color_function() || to.is_unresolved_color_function() {
      *self = ColorInput::Value(interpolate_style_colors(
        &from,
        &to,
        progress,
        current_color,
      ));
      return;
    }

    let mut from = InterpolableColor::new(&from);
    let mut to = InterpolableColor::new(&to);

    if from.color_space != to.color_space {
      from.convert_to(ColorSpace::Oklab);
      to.convert_to(ColorSpace::Oklab);
    }

    *self = ColorInput::Value(
      from
        .interpolate(&to, f64::from(progress))
        .resolve(current_color),
    );
  }
}

/// Blink's `InterpolableStyleColor::Resolve` blending two colours, either an unresolved colour
/// function: each resolves in its interpolation space, and they mix in Oklab unless both are
/// legacy.
fn interpolate_style_colors(
  from: &ColorInput,
  to: &ColorInput,
  progress: f32,
  current_color: AbsoluteColor,
) -> AbsoluteColor {
  let resolve = |color: &ColorInput| {
    if color.is_unresolved_color_function() {
      let mut resolved = color.resolve(current_color);

      resolved.convert_to(resolved.interpolation_space());
      resolved
    } else {
      InterpolableColor::new(color).resolve(current_color)
    }
  };
  let mut first = resolve(from);
  let mut second = resolve(to);

  if first.color_space() != second.color_space() {
    first.convert_to(ColorSpace::Oklab);
    second.convert_to(ColorSpace::Oklab);
  }

  AbsoluteColor::interpolate(
    first.color_space(),
    HueDirection::Shorter,
    first,
    second,
    progress,
  )
}

/// Blink's `InterpolableColor`: premultiplied parameters in sRGB for legacy colours and Oklab
/// otherwise, plus the share of `currentColor` still to resolve.
struct InterpolableColor {
  color_space: ColorSpace,
  params: [f64; 3],
  alpha: f64,
  current_color: f64,
}

impl InterpolableColor {
  /// Blink's `InterpolableColor::Create` of a computed colour that is not a colour function.
  fn new(color: &ColorInput) -> Self {
    match color {
      ColorInput::Value(color) => Self::from_color(*color),
      // Keyword colours interpolate as legacy ones.
      _ => Self {
        color_space: ColorSpace::SrgbLegacy,
        params: [0.0; 3],
        alpha: 0.0,
        current_color: 1.0,
      },
    }
  }

  fn from_color(color: AbsoluteColor) -> Self {
    let color_space = color.interpolation_space();
    let (params, alpha) = premultiplied(color, color_space);

    Self {
      color_space,
      params,
      alpha,
      current_color: 0.0,
    }
  }

  /// Blink's `InterpolableColor::GetColor`, without the `currentColor` share.
  fn color(&self) -> AbsoluteColor {
    if self.alpha == 0.0 {
      return AbsoluteColor::TRANSPARENT;
    }

    AbsoluteColor::from_color_space(
      self.color_space,
      self.params.map(|param| Some((param / self.alpha) as f32)),
      Some(self.alpha.clamp(0.0, 1.0) as f32),
    )
  }

  /// Blink's `InterpolableColor::ConvertToColorSpace`.
  fn convert_to(&mut self, color_space: ColorSpace) {
    if self.color_space == color_space {
      return;
    }

    let mut color = self.color();

    color.convert_to(color_space);

    let converted = Self::from_color(color);

    self.params = converted.params;
    self.alpha = converted.alpha;
    self.color_space = color_space;
  }

  /// Blink's `InterpolableColor::Interpolate`.
  fn interpolate(&self, to: &Self, progress: f64) -> Self {
    let blend = |from: f64, to: f64| interpolate_number(from, to, progress);

    Self {
      color_space: self.color_space,
      params: from_fn(|index| blend(self.params[index], to.params[index])),
      alpha: blend(self.alpha, to.alpha),
      current_color: blend(self.current_color, to.current_color),
    }
  }

  /// Blink's `InterpolableColor::Resolve`.
  fn resolve(&self, current_color: AbsoluteColor) -> AbsoluteColor {
    let mut params = self.params;
    let mut alpha = self.alpha;

    if self.current_color != 0.0 {
      let (current_params, current_alpha) = premultiplied(current_color, self.color_space);

      for (param, value) in params.iter_mut().zip(current_params) {
        *param += self.current_color * value;
      }

      alpha += self.current_color * current_alpha;
    }

    let alpha = alpha.clamp(0.0, 1.0);

    if alpha == 0.0 {
      return AbsoluteColor::from_color_space(
        self.color_space,
        params.map(|param| Some(param as f32)),
        Some(0.0),
      );
    }

    AbsoluteColor::from_color_space(
      self.color_space,
      params.map(|param| Some((param / alpha) as f32)),
      Some(alpha as f32),
    )
  }
}

/// `color` in `color_space`, its parameters premultiplied by its alpha, as `InterpolableColor`
/// holds them.
fn premultiplied(mut color: AbsoluteColor, color_space: ColorSpace) -> ([f64; 3], f64) {
  color.convert_to(color_space);

  let [p0, p1, p2, _] = color.components();
  let alpha = color.alpha();

  (
    [p0, p1, p2].map(|param| f64::from(param.unwrap_or(0.0) * alpha)),
    f64::from(alpha),
  )
}

impl ColorInput {
  /// A fully transparent color, the initial value for `background-color`.
  pub const fn transparent() -> Self {
    ColorInput::Value(AbsoluteColor::TRANSPARENT)
  }

  /// Blink's `StyleColor::Resolve`: the used colour, with `currentColor` as `current_color`.
  pub fn resolve(&self, current_color: AbsoluteColor) -> AbsoluteColor {
    let mut resolved = match self {
      ColorInput::CurrentColor => return current_color,
      ColorInput::Value(color) => return *color,
      ColorInput::Named(named) => return named.color(),
      ColorInput::ColorMix(color_mix) => color_mix.resolve(current_color),
      ColorInput::RelativeColor(relative_color) => relative_color.resolve(current_color),
      // Unlike Blink, which resolves only computed values, a value never computed resolves in the
      // light color scheme.
      ColorInput::System(_) | ColorInput::LightDark(_) => {
        return self
          .resolve_color_value(ColorScheme::Light)
          .resolve(current_color);
      }
    };

    if resolved.is_legacy() {
      resolved.convert_to(ColorSpace::Srgb);
    }

    resolved
  }

  /// Blink's `ResolveColorValue`: the computed value in `color_scheme`, a colour unless it depends
  /// on `currentColor`. A `color-mix()` or relative colour that resolves to a legacy colour
  /// computes to sRGB.
  pub(crate) fn resolve_color_value(&self, color_scheme: ColorScheme) -> Self {
    if let ColorInput::LightDark(pair) = self {
      return pair.resolve(color_scheme).resolve_color_value(color_scheme);
    }

    let mut result = self.resolve_color_value_impl(color_scheme);

    if let ColorInput::Value(color) = &mut result
      && self.is_unresolved_color_function()
      && color.is_legacy()
    {
      // Missing components carry forward only from `rgb()`, whose components are analogous.
      let resolve_missing_components = color.color_space() != ColorSpace::SrgbLegacy;

      color.convert(ColorSpace::Srgb, resolve_missing_components);
    }

    result
  }

  /// Blink's `ResolveColorValueImpl`: the computed value of a colour at any depth.
  pub(crate) fn resolve_color_value_impl(&self, color_scheme: ColorScheme) -> Self {
    match self {
      ColorInput::CurrentColor => ColorInput::CurrentColor,
      ColorInput::Value(color) => {
        let mut color = *color;

        color.resolve_non_finite_values();
        ColorInput::Value(color)
      }
      ColorInput::Named(named) => ColorInput::Value(named.color()),
      ColorInput::System(system_color) => {
        ColorInput::Value(system_color.color(color_scheme).into())
      }
      ColorInput::LightDark(pair) => pair
        .resolve(color_scheme)
        .resolve_color_value_impl(color_scheme),
      ColorInput::ColorMix(color_mix) => color_mix.resolve_color_value(color_scheme),
      ColorInput::RelativeColor(relative_color) => relative_color.resolve_color_value(color_scheme),
    }
  }

  /// Whether resolving this computed value reads the current colour.
  #[cfg(feature = "svg")]
  pub(crate) fn reads_current_color(&self) -> bool {
    *self == ColorInput::CurrentColor || self.is_unresolved_color_function()
  }

  /// Blink's `StyleColor::IsUnresolvedColorFunction` for a computed value, and
  /// `ShouldConvertLegacyColorSpaceToSRGB` for a specified one.
  pub(crate) fn is_unresolved_color_function(&self) -> bool {
    matches!(self, ColorInput::ColorMix(_) | ColorInput::RelativeColor(_))
  }
}

impl TailwindPropertyParser for ColorInput {
  const NAMESPACES: &'static [Namespace] = &[Namespace::Color];

  fn parse_tw(token: &str) -> Option<Self> {
    if token.eq_ignore_ascii_case("current") {
      return Some(ColorInput::CurrentColor);
    }

    Color::parse_tw(token).map(ColorInput::from)
  }

  /// `Color::parse_tw` reads the `/50` modifier of its own colours, so this reads it for the
  /// `current` keyword that `Color` has no representation for.
  fn parse_tw_with_arbitrary(token: &str) -> Option<Self> {
    if let Some(value) = extract_arbitrary_value(token) {
      return Self::from_css_str(&value).ok();
    }

    if let Some((base, modifier)) = token.split_once('/')
      && base.eq_ignore_ascii_case("current")
    {
      let percentage = parse_opacity_modifier(modifier)?;

      return Self::from_css_str(&with_opacity("currentcolor", percentage)).ok();
    }

    Self::parse_tw(token)
  }
}

/// Tailwind v4 palette (OKLCH→sRGB via CSS Color 4 with gamut mapping).
const SLATE: [u32; 11] = [
  0xf8fafc, 0xf1f5f9, 0xe2e8f0, 0xcad5e2, 0x90a1b9, 0x62748e, 0x45556c, 0x314158, 0x1d293d,
  0x0f172b, 0x020618,
];

const GRAY: [u32; 11] = [
  0xf9fafb, 0xf3f4f6, 0xe5e7eb, 0xd1d5dc, 0x99a1af, 0x6a7282, 0x4a5565, 0x364153, 0x1e2939,
  0x101828, 0x030712,
];

const ZINC: [u32; 11] = [
  0xfafafa, 0xf4f4f5, 0xe4e4e7, 0xd4d4d8, 0x9f9fa9, 0x71717b, 0x52525c, 0x3f3f46, 0x27272a,
  0x18181b, 0x09090b,
];

const NEUTRAL: [u32; 11] = [
  0xfafafa, 0xf5f5f5, 0xe5e5e5, 0xd4d4d4, 0xa1a1a1, 0x737373, 0x525252, 0x404040, 0x262626,
  0x171717, 0x0a0a0a,
];

const STONE: [u32; 11] = [
  0xfafaf9, 0xf5f5f4, 0xe7e5e4, 0xd6d3d1, 0xa6a09b, 0x79716b, 0x57534d, 0x44403b, 0x292524,
  0x1c1917, 0x0c0a09,
];

const TAUPE: [u32; 11] = [
  0xfbfaf9, 0xf3f1f1, 0xe8e4e3, 0xd8d2d0, 0xaba09c, 0x7c6d67, 0x5b4f4b, 0x473c39, 0x2b2422,
  0x1d1816, 0x0c0a09,
];

const MAUVE: [u32; 11] = [
  0xfafafa, 0xf3f1f3, 0xe7e4e7, 0xd7d0d7, 0xa89ea9, 0x79697b, 0x594c5b, 0x463947, 0x2a212c,
  0x1d161e, 0x0c090c,
];

const MIST: [u32; 11] = [
  0xf9fbfb, 0xf1f3f3, 0xe3e7e8, 0xd0d6d8, 0x9ca8ab, 0x67787c, 0x4b585b, 0x394447, 0x22292b,
  0x161b1d, 0x090b0c,
];

const OLIVE: [u32; 11] = [
  0xfbfbf9, 0xf4f4f0, 0xe8e8e3, 0xd8d8d0, 0xabab9c, 0x7c7c67, 0x5b5b4b, 0x474739, 0x2b2b22,
  0x1d1d16, 0x0c0c09,
];

const RED: [u32; 11] = [
  0xfef2f2, 0xffe2e2, 0xffc9c9, 0xffa2a2, 0xff6467, 0xfb2c36, 0xe7000b, 0xc10007, 0x9f0712,
  0x82181a, 0x460809,
];

const ORANGE: [u32; 11] = [
  0xfff7ed, 0xffedd4, 0xffd6a7, 0xffb86a, 0xff8904, 0xff6900, 0xf54900, 0xca3500, 0x9f2d00,
  0x7e2a0c, 0x441306,
];

const AMBER: [u32; 11] = [
  0xfffbeb, 0xfef3c6, 0xfee685, 0xffd230, 0xfcbb00, 0xf99c00, 0xe17100, 0xbb4d00, 0x973c00,
  0x7b3306, 0x461901,
];

const YELLOW: [u32; 11] = [
  0xfefce8, 0xfef9c2, 0xfff085, 0xffdf20, 0xfac800, 0xedb200, 0xd08700, 0xa65f00, 0x894b00,
  0x733e0a, 0x432004,
];

const LIME: [u32; 11] = [
  0xf7fee7, 0xecfcca, 0xd8f999, 0xbbf451, 0x9ae600, 0x7ccf00, 0x5ea500, 0x497d00, 0x3c6300,
  0x35530e, 0x192e03,
];

const GREEN: [u32; 11] = [
  0xf0fdf4, 0xdcfce7, 0xb9f8cf, 0x7bf1a8, 0x05df72, 0x00c950, 0x00a63e, 0x008236, 0x016630,
  0x0d542b, 0x032e15,
];

const EMERALD: [u32; 11] = [
  0xecfdf5, 0xd0fae5, 0xa4f4cf, 0x5ee9b5, 0x00d492, 0x00bc7d, 0x009966, 0x007a55, 0x006045,
  0x004f3b, 0x002c22,
];

const TEAL: [u32; 11] = [
  0xf0fdfa, 0xcbfbf1, 0x96f7e4, 0x46ecd5, 0x00d5be, 0x00bba7, 0x009689, 0x00786f, 0x005f5a,
  0x0b4f4a, 0x022f2e,
];

const CYAN: [u32; 11] = [
  0xecfeff, 0xcefafe, 0xa2f4fd, 0x53eafd, 0x00d3f2, 0x00b8db, 0x0092b8, 0x007595, 0x005f78,
  0x104e64, 0x053345,
];

const SKY: [u32; 11] = [
  0xf0f9ff, 0xdff2fe, 0xb8e6fe, 0x74d4ff, 0x00bcff, 0x00a6f4, 0x0084d1, 0x0069a8, 0x00598a,
  0x024a70, 0x052f4a,
];

const BLUE: [u32; 11] = [
  0xeff6ff, 0xdbeafe, 0xbedbff, 0x8ec5ff, 0x51a2ff, 0x2b7fff, 0x155dfc, 0x1447e6, 0x193cb8,
  0x1c398e, 0x162456,
];

const INDIGO: [u32; 11] = [
  0xeef2ff, 0xe0e7ff, 0xc6d2ff, 0xa3b3ff, 0x7c86ff, 0x615fff, 0x4f39f6, 0x432dd7, 0x372aac,
  0x312c85, 0x1e1a4d,
];

const VIOLET: [u32; 11] = [
  0xf5f3ff, 0xede9fe, 0xddd6ff, 0xc4b4ff, 0xa684ff, 0x8e51ff, 0x7f22fe, 0x7008e7, 0x5d0ec0,
  0x4d179a, 0x2f0d68,
];

const PURPLE: [u32; 11] = [
  0xfaf5ff, 0xf3e8ff, 0xe9d4ff, 0xdab2ff, 0xc27aff, 0xad46ff, 0x9810fa, 0x8200db, 0x6e11b0,
  0x59168b, 0x3c0366,
];

const FUCHSIA: [u32; 11] = [
  0xfdf4ff, 0xfae8ff, 0xf6cfff, 0xf4a8ff, 0xed6aff, 0xe12afb, 0xc800de, 0xa800b7, 0x8a0194,
  0x721378, 0x4b004f,
];

const PINK: [u32; 11] = [
  0xfdf2f8, 0xfce7f3, 0xfccee8, 0xfda5d5, 0xfb64b6, 0xf6339a, 0xe60076, 0xc6005c, 0xa3004c,
  0x861043, 0x510424,
];

const ROSE: [u32; 11] = [
  0xfff1f2, 0xffe4e6, 0xffccd3, 0xffa1ad, 0xff637e, 0xff2056, 0xec003f, 0xc70036, 0xa50036,
  0x8b0836, 0x4d0218,
];

/// Shade values in ascending order for binary search
const SHADES: [u16; 11] = [50, 100, 200, 300, 400, 500, 600, 700, 800, 900, 950];

const PALETTE: [(&str, &[u32; 11]); 26] = [
  ("slate", &SLATE),
  ("gray", &GRAY),
  ("zinc", &ZINC),
  ("neutral", &NEUTRAL),
  ("stone", &STONE),
  ("taupe", &TAUPE),
  ("mauve", &MAUVE),
  ("mist", &MIST),
  ("olive", &OLIVE),
  ("red", &RED),
  ("orange", &ORANGE),
  ("amber", &AMBER),
  ("yellow", &YELLOW),
  ("lime", &LIME),
  ("green", &GREEN),
  ("emerald", &EMERALD),
  ("teal", &TEAL),
  ("cyan", &CYAN),
  ("sky", &SKY),
  ("blue", &BLUE),
  ("indigo", &INDIGO),
  ("violet", &VIOLET),
  ("purple", &PURPLE),
  ("fuchsia", &FUCHSIA),
  ("pink", &PINK),
  ("rose", &ROSE),
];

/// Returns the RGB value as a u32 (0xRRGGBB format)
fn lookup_tailwind_color(color_name: &str, shade: u16) -> Option<u32> {
  let index = SHADES.binary_search(&shade).ok()?;
  let colors = PALETTE
    .iter()
    .find(|(name, _)| name.eq_ignore_ascii_case(color_name))
    .map(|(_, c)| *c)?;
  colors.get(index).copied()
}

impl TailwindPropertyParser for Color {
  fn parse_tw(token: &str) -> Option<Self> {
    if let Some((color, opacity)) = token.split_once('/') {
      let color = Color::parse_tw(color)?;
      let opacity = (parse_opacity_modifier(opacity)? * 2.55).round() as u8;

      return Some(color.with_opacity(opacity));
    }

    match_ignore_ascii_case! {token,
      "transparent" => return Some(Color::transparent()),
      "black" => return Some(Color::black()),
      "white" => return Some(Color::white()),
      _ => {}
    }

    let (color_name, shade_str) = token.rsplit_once('-')?;
    let shade: u16 = shade_str.parse().ok()?;

    lookup_tailwind_color(color_name, shade).map(Color::from_rgb)
  }
}

impl From<Color> for ColorInput {
  fn from(color: Color) -> Self {
    ColorInput::Value(color.into())
  }
}

impl From<AbsoluteColor> for ColorInput {
  fn from(color: AbsoluteColor) -> Self {
    ColorInput::Value(color)
  }
}

impl Display for Color {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    let [r, g, b, a] = self.0;

    if a == 255 {
      return write!(f, "rgb({r}, {g}, {b})");
    }

    write!(
      f,
      "rgba({r}, {g}, {b}, {alpha:.6})",
      alpha = a as f32 / 255.0
    )
  }
}

impl ToCss for Color {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    write!(dest, "{self}")
  }
}

impl ToCss for ColorInput {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    match self {
      Self::CurrentColor => dest.write_str("currentcolor"),
      Self::Value(color) => color.to_css(dest),
      Self::Named(named) => dest.write_str(named.name),
      Self::System(system_color) => system_color.to_css(dest),
      Self::LightDark(pair) => pair.to_css(dest),
      Self::ColorMix(color_mix) => color_mix.to_css(dest),
      Self::RelativeColor(relative_color) => relative_color.to_css(dest),
    }
  }
}

impl Color {
  /// Creates a new transparent color.
  pub const fn transparent() -> Self {
    Color([0, 0, 0, 0])
  }

  /// Creates a new black color.
  pub const fn black() -> Self {
    Color([0, 0, 0, 255])
  }

  /// Creates a new white color.
  pub const fn white() -> Self {
    Color([255, 255, 255, 255])
  }

  /// The colour as an `SkColor4f`, each channel divided by 255.
  pub(crate) fn to_color4f(self) -> [f32; 4] {
    self.0.map(|channel| f32::from(channel) / 255.0)
  }

  /// `color` rounded to 8 bits a channel and clamped, as `SkColor4f::toSkColor` rounds it.
  pub(crate) fn from_color4f(color: [f32; 4]) -> Self {
    Color(color.map(|channel| (channel * 255.0 + 0.5) as u8))
  }

  /// The colour with its channels premultiplied by its alpha.
  pub fn premultiplied(self) -> [u8; 4] {
    premultiply_pixel(self.0)
  }

  /// Apply opacity to alpha channel
  pub(crate) fn with_opacity(mut self, opacity: u8) -> Self {
    self.0[3] = mul_div_255(self.0[3], opacity);

    self
  }

  /// Creates a new color from a 32-bit integer containing RGB values.
  pub const fn from_rgb(rgb: u32) -> Self {
    Color([
      ((rgb >> 16) & 0xFF) as u8,
      ((rgb >> 8) & 0xFF) as u8,
      (rgb & 0xFF) as u8,
      255,
    ])
  }
}

/// A named colour or `transparent`, which Blink keeps as a `CSSIdentifierValue` until it computes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NamedColor {
  /// The keyword in lowercase, as Blink's `getValueName` writes it.
  name: &'static str,
  rgba: [u8; 4],
}

impl NamedColor {
  fn from_keyword(ident: &str) -> Option<Self> {
    if ident.eq_ignore_ascii_case("transparent") {
      return Some(Self {
        name: "transparent",
        rgba: [0, 0, 0, 0],
      });
    }

    all_named_colors()
      .find(|(name, _)| ident.eq_ignore_ascii_case(name))
      .map(|(name, (r, g, b))| Self {
        name,
        rgba: [r, g, b, 255],
      })
  }

  fn color(self) -> AbsoluteColor {
    Color(self.rgba).into()
  }
}

#[cfg(test)]
impl ColorInput {
  /// The named colour `keyword`.
  pub(crate) fn named(keyword: &str) -> Self {
    NamedColor::from_keyword(keyword).map_or(ColorInput::CurrentColor, ColorInput::Named)
  }
}

/// A system colour keyword, one Blink's `StyleColor::IsSystemColorIncludingDeprecated` accepts.
// Blink's `Highlight`, `HighlightText`, `SelectedItem` and `SelectedItemText` follow the platform's
// selection colours, which this engine has none of, so they are not parsed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SystemColor {
  /// `ActiveBorder`, deprecated for `ButtonBorder`.
  ActiveBorder,
  /// `ActiveCaption`, deprecated for `Canvas`.
  ActiveCaption,
  /// `ActiveText`.
  ActiveText,
  /// `AppWorkspace`, deprecated for `Canvas`.
  AppWorkspace,
  /// `Background`, deprecated for `Canvas`.
  Background,
  /// `ButtonBorder`.
  ButtonBorder,
  /// `ButtonFace`.
  ButtonFace,
  /// `ButtonHighlight`, deprecated for `ButtonFace`.
  ButtonHighlight,
  /// `ButtonShadow`, deprecated for `ButtonFace`.
  ButtonShadow,
  /// `ButtonText`.
  ButtonText,
  /// `Canvas`.
  Canvas,
  /// `CanvasText`.
  CanvasText,
  /// `CaptionText`, deprecated for `CanvasText`.
  CaptionText,
  /// `Field`.
  Field,
  /// `FieldText`.
  FieldText,
  /// `GrayText`.
  GrayText,
  /// `InactiveBorder`, deprecated for `ButtonBorder`.
  InactiveBorder,
  /// `InactiveCaption`, deprecated for `Canvas`.
  InactiveCaption,
  /// `InactiveCaptionText`, deprecated for `GrayText`.
  InactiveCaptionText,
  /// `InfoBackground`, deprecated for `Canvas`.
  InfoBackground,
  /// `InfoText`, deprecated for `CanvasText`.
  InfoText,
  /// `LinkText`.
  LinkText,
  /// `Mark`.
  Mark,
  /// `MarkText`.
  MarkText,
  /// `Menu`, deprecated for `Canvas`.
  Menu,
  /// `MenuText`, deprecated for `CanvasText`.
  MenuText,
  /// `Scrollbar`, deprecated for `Canvas`.
  Scrollbar,
  /// `ThreeDDarkShadow`, deprecated for `ButtonBorder`.
  ThreeDDarkShadow,
  /// `ThreeDFace`, deprecated for `ButtonFace`.
  ThreeDFace,
  /// `ThreeDHighlight`, deprecated for `ButtonBorder`.
  ThreeDHighlight,
  /// `ThreeDLightShadow`, deprecated for `ButtonBorder`.
  ThreeDLightShadow,
  /// `ThreeDShadow`, deprecated for `ButtonBorder`.
  ThreeDShadow,
  /// `VisitedText`.
  VisitedText,
  /// `Window`, deprecated for `Canvas`.
  Window,
  /// `WindowFrame`, deprecated for `ButtonBorder`.
  WindowFrame,
  /// `WindowText`, deprecated for `CanvasText`.
  WindowText,
}

impl_css_enum!(
  ident keyword SystemColor,
  "activeborder" => SystemColor::ActiveBorder,
  "activecaption" => SystemColor::ActiveCaption,
  "activetext" => SystemColor::ActiveText,
  "appworkspace" => SystemColor::AppWorkspace,
  "background" => SystemColor::Background,
  "buttonborder" => SystemColor::ButtonBorder,
  "buttonface" => SystemColor::ButtonFace,
  "buttonhighlight" => SystemColor::ButtonHighlight,
  "buttonshadow" => SystemColor::ButtonShadow,
  "buttontext" => SystemColor::ButtonText,
  "canvas" => SystemColor::Canvas,
  "canvastext" => SystemColor::CanvasText,
  "captiontext" => SystemColor::CaptionText,
  "field" => SystemColor::Field,
  "fieldtext" => SystemColor::FieldText,
  "graytext" => SystemColor::GrayText,
  "inactiveborder" => SystemColor::InactiveBorder,
  "inactivecaption" => SystemColor::InactiveCaption,
  "inactivecaptiontext" => SystemColor::InactiveCaptionText,
  "infobackground" => SystemColor::InfoBackground,
  "infotext" => SystemColor::InfoText,
  "linktext" => SystemColor::LinkText,
  "mark" => SystemColor::Mark,
  "marktext" => SystemColor::MarkText,
  "menu" => SystemColor::Menu,
  "menutext" => SystemColor::MenuText,
  "scrollbar" => SystemColor::Scrollbar,
  "threeddarkshadow" => SystemColor::ThreeDDarkShadow,
  "threedface" => SystemColor::ThreeDFace,
  "threedhighlight" => SystemColor::ThreeDHighlight,
  "threedlightshadow" => SystemColor::ThreeDLightShadow,
  "threedshadow" => SystemColor::ThreeDShadow,
  "visitedtext" => SystemColor::VisitedText,
  "window" => SystemColor::Window,
  "windowframe" => SystemColor::WindowFrame,
  "windowtext" => SystemColor::WindowText,
);

impl SystemColor {
  /// Blink's `LayoutTheme::DefaultSystemColor`.
  fn color(self, color_scheme: ColorScheme) -> Color {
    let by_scheme = |light: u32, dark: u32| {
      Color::from_rgb(match color_scheme {
        ColorScheme::Light => light,
        ColorScheme::Dark => dark,
      })
    };

    match self {
      SystemColor::ActiveText => Color::from_rgb(0xff0000),
      SystemColor::ButtonBorder
      | SystemColor::ActiveBorder
      | SystemColor::InactiveBorder
      | SystemColor::ThreeDDarkShadow
      | SystemColor::ThreeDHighlight
      | SystemColor::ThreeDLightShadow
      | SystemColor::ThreeDShadow
      | SystemColor::WindowFrame => by_scheme(0x767676, 0x6b6b6b),
      SystemColor::ButtonFace
      | SystemColor::ButtonHighlight
      | SystemColor::ButtonShadow
      | SystemColor::ThreeDFace => by_scheme(0xefefef, 0x6b6b6b),
      SystemColor::Canvas
      | SystemColor::ActiveCaption
      | SystemColor::AppWorkspace
      | SystemColor::Background
      | SystemColor::InactiveCaption
      | SystemColor::InfoBackground
      | SystemColor::Menu
      | SystemColor::Scrollbar
      | SystemColor::Window => by_scheme(0xffffff, 0x121212),
      SystemColor::ButtonText
      | SystemColor::CanvasText
      | SystemColor::CaptionText
      | SystemColor::InfoText
      | SystemColor::MenuText
      | SystemColor::WindowText
      | SystemColor::FieldText => by_scheme(0x000000, 0xffffff),
      SystemColor::Field => by_scheme(0xffffff, 0x3b3b3b),
      SystemColor::GrayText | SystemColor::InactiveCaptionText => Color::from_rgb(0x808080),
      SystemColor::LinkText => by_scheme(0x0000ee, 0x9e9eff),
      SystemColor::Mark => Color::from_rgb(0xffff00),
      SystemColor::MarkText => Color::from_rgb(0x000000),
      SystemColor::VisitedText => by_scheme(0x551a8b, 0xd0adf0),
    }
  }
}

/// Blink's `CSSLightDarkValuePair`, of colours.
#[derive(Debug, Clone, PartialEq)]
pub struct LightDarkValuePair {
  first: ColorInput,
  second: ColorInput,
}

impl LightDarkValuePair {
  /// Blink's `ResolveLightDarkPair`: the colour of `color_scheme`.
  fn resolve(&self, color_scheme: ColorScheme) -> &ColorInput {
    match color_scheme {
      ColorScheme::Light => &self.first,
      ColorScheme::Dark => &self.second,
    }
  }
}

impl<'i> FromCss<'i> for LightDarkValuePair {
  /// Blink's `ConsumeLightDark`, inside the function's block.
  fn from_css_in(input: &mut Parser<'i>, _mode: ParseMode) -> ParseResult<'i, Self> {
    let first = ColorInput::from_css(input)?;

    input.expect_comma()?;

    Ok(Self {
      first,
      second: ColorInput::from_css(input)?,
    })
  }

  const VALID_TOKENS: &'static [&'static str] = &["<light-dark()>"];
}

impl ToCss for LightDarkValuePair {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    dest.write_str("light-dark(")?;
    self.first.to_css(dest)?;
    dest.write_str(", ")?;
    self.second.to_css(dest)?;
    dest.write_str(")")
  }
}

/// Blink's `CSSColorMixValue`, and once computed, its `StyleColor::UnresolvedColorMix`.
// Unlike Blink's `UnresolvedColorMix`, an unresolved mix keeps the percentages as written.
#[derive(Debug, Clone, PartialEq)]
pub struct ColorMixValue {
  color1: ColorInput,
  color2: ColorInput,
  percentage1: Option<MixPercentage>,
  percentage2: Option<MixPercentage>,
  interpolation: ColorInterpolationMethod,
}

impl ColorMixValue {
  /// Blink's `CSSColorMixValue::NormalizeMixPercentages`: each colour's share, and the alpha
  /// multiplier.
  fn normalize_percentages(&self) -> ([f64; 2], f32) {
    // Blink's `ResolvePercentage`, which clamps what a math function computes to.
    let percentages = [&self.percentage1, &self.percentage2].map(|percentage| {
      percentage
        .as_ref()
        .map(|percentage| percentage.value().clamp(0.0, 100.0) / 100.0)
    });
    let specified = SpecifiedPercentages::new(&percentages);
    let omitted_percentage = specified.omitted_share(1.0);
    // Omitted percentages fill any gap up to 1, so the alpha multiplier stays exactly 1.
    let total = if specified.omitted_count == 0 {
      specified.specified_sum
    } else {
      specified.specified_sum.max(1.0)
    };
    let divisor = total.max(1.0);

    (
      percentages.map(|percentage| percentage.unwrap_or(omitted_percentage) / divisor),
      total.min(1.0) as f32,
    )
  }

  /// Blink's `ResolveColorValueImpl` for a `CSSColorMixValue`.
  fn resolve_color_value(&self, color_scheme: ColorScheme) -> ColorInput {
    let color_mix = Self {
      color1: self.color1.resolve_color_value_impl(color_scheme),
      color2: self.color2.resolve_color_value_impl(color_scheme),
      percentage1: self.percentage1.clone(),
      percentage2: self.percentage2.clone(),
      interpolation: self.interpolation,
    };

    // https://drafts.csswg.org/css-color-5/#resolving-mix
    match (&color_mix.color1, &color_mix.color2) {
      (ColorInput::Value(color1), ColorInput::Value(color2)) => {
        ColorInput::Value(color_mix.mix([*color1, *color2]))
      }
      _ => ColorInput::ColorMix(Arc::new(color_mix)),
    }
  }

  /// Blink's `StyleColor::UnresolvedColorMix::Resolve`.
  fn resolve(&self, current_color: AbsoluteColor) -> AbsoluteColor {
    self.mix([
      self.color1.resolve(current_color),
      self.color2.resolve(current_color),
    ])
  }

  /// Blink's `Color::FromColorMix` of the resolved `colors`.
  fn mix(&self, colors: [AbsoluteColor; 2]) -> AbsoluteColor {
    let (percentages, alpha_multiplier) = self.normalize_percentages();

    AbsoluteColor::from_color_mix(
      self.interpolation.color_space,
      self.interpolation.hue_direction,
      colors,
      percentages,
      alpha_multiplier,
    )
  }
}

/// The sum of a `color-mix()`'s specified percentages and how many it omits, Blink's
/// `SpecifiedPercentages`.
struct SpecifiedPercentages {
  specified_sum: f64,
  omitted_count: usize,
}

impl SpecifiedPercentages {
  fn new(percentages: &[Option<f64>]) -> Self {
    Self {
      specified_sum: percentages.iter().flatten().sum(),
      omitted_count: percentages
        .iter()
        .filter(|percentage| percentage.is_none())
        .count(),
    }
  }

  /// Each omitted percentage's share of what the specified ones leave of `target_sum`.
  /// <https://drafts.csswg.org/css-values-5/#normalize-mix-percentages>
  fn omitted_share(&self, target_sum: f64) -> f64 {
    if self.omitted_count == 0 {
      0.0
    } else {
      (target_sum - self.specified_sum).max(0.0) / self.omitted_count as f64
    }
  }
}

/// A `color-mix()` percentage as written, Blink's `CSSPrimitiveValue` of a `CSSColorMixItem`.
#[derive(Debug, Clone, PartialEq)]
enum MixPercentage {
  /// A literal from 0 to 100.
  Literal(f64),
  /// A math function that computes to a percentage.
  Math(MathExpr),
}

impl MixPercentage {
  /// Blink's `ComputePercentage`, 50 for 50%, a math function's NaN as 0 and an infinity as the
  /// largest double.
  fn value(&self) -> f64 {
    match *self {
      Self::Literal(percent) => percent,
      Self::Math(ref expr) => {
        let percent = expr.compute_color_argument();

        if percent.is_nan() {
          0.0
        } else {
          percent.clamp(f64::MIN, f64::MAX)
        }
      }
    }
  }
}

impl ToCss for MixPercentage {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    match self {
      Self::Literal(percent) => write!(dest, "{}", NumericLiteral::new(*percent, "%")),
      Self::Math(expr) => expr.to_css(dest),
    }
  }
}

/// A `color-mix()` colour and its percentage, which can come before it, as Blink's
/// `ConsumeColorMixFunction` reads them.
fn parse_color_mix_operand<'i>(
  input: &mut Parser<'i>,
) -> ParseResult<'i, (ColorInput, Option<MixPercentage>)> {
  if let Ok(color) = input.try_parse(ColorInput::from_css) {
    return Ok((color, input.try_parse(parse_color_mix_percentage).ok()));
  }

  let percentage = parse_color_mix_percentage(input)?;

  Ok((ColorInput::from_css(input)?, Some(percentage)))
}

/// A `color-mix()` percentage as Blink's `ConsumeColorMixItem` reads it: a literal outside 0% to
/// 100% is invalid, and a math function clamps when the mix resolves.
fn parse_color_mix_percentage<'i>(input: &mut Parser<'i>) -> ParseResult<'i, MixPercentage> {
  input.skip_whitespace();

  let start = input.position();
  let token = input.next()?.clone();

  match token {
    Token::Percentage { .. } => {
      let percent = numeric_value(input.slice_from(start));

      if (0.0..=100.0).contains(&percent) {
        Ok(MixPercentage::Literal(percent))
      } else {
        Err(input.new_error_for_next_token())
      }
    }
    Token::Function(name) if is_math_function(&name) => {
      let (expr, kind) = parse_color_math(&name, input, &[])?;

      if kind != ColorMathKind::Percent {
        return Err(input.new_error_for_next_token());
      }

      Ok(MixPercentage::Math(expr))
    }
    _ => Err(unexpected_token!(ColorInput, &token)),
  }
}

impl<'i> FromCss<'i> for ColorMixValue {
  /// Blink's `ConsumeColorMixFunction`, inside the function's block.
  fn from_css_in(input: &mut Parser<'i>, _mode: ParseMode) -> ParseResult<'i, Self> {
    // Only an explicit `in <space>` is followed by a comma.
    let interpolation = match input.try_parse(ColorInterpolationMethod::from_css) {
      Ok(interpolation) => {
        input.expect_comma()?;
        interpolation
      }
      Err(_) => ColorInterpolationMethod::default(),
    };
    let (color1, percentage1) = parse_color_mix_operand(input)?;
    input.expect_comma()?;
    let (color2, percentage2) = parse_color_mix_operand(input)?;
    Ok(Self {
      color1,
      color2,
      percentage1,
      percentage2,
      interpolation,
    })
  }

  const VALID_TOKENS: &'static [&'static str] = &["<color-mix()>"];
}

impl ToCss for ColorMixValue {
  /// Blink's `CSSColorMixValue::CustomCSSText`.
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    let write_operand = |dest: &mut W, color: &ColorInput, percentage: Option<MixPercentage>| {
      color.to_css(dest)?;

      match percentage {
        Some(percentage) => {
          dest.write_char(' ')?;
          percentage.to_css(dest)
        }
        None => Ok(()),
      }
    };
    let [percentage1, percentage2] = self.serialized_percentages();

    dest.write_str("color-mix(")?;

    if self.interpolation != ColorInterpolationMethod::default() {
      self.interpolation.to_css(dest)?;
      dest.write_str(", ")?;
    }

    write_operand(dest, &self.color1, percentage1)?;
    dest.write_str(", ")?;
    write_operand(dest, &self.color2, percentage2)?;
    dest.write_str(")")
  }
}

impl ColorMixValue {
  /// Blink's `CSSColorMixValue::PercentageValuesForSerialization`: as specified when a math
  /// function takes part, none when each is an equal share, and otherwise each, an omitted one as
  /// its share of what is left.
  fn serialized_percentages(&self) -> [Option<MixPercentage>; 2] {
    let percentages = [self.percentage1.clone(), self.percentage2.clone()];
    let mut literals = [None; 2];

    for (literal, percentage) in literals.iter_mut().zip(&percentages) {
      match *percentage {
        None => {}
        Some(MixPercentage::Literal(percent)) => *literal = Some(percent),
        Some(MixPercentage::Math(_)) => return percentages,
      }
    }

    let omitted_percentage = SpecifiedPercentages::new(&literals).omitted_share(100.0);
    let equal_share = 100.0 / literals.len() as f64;

    if literals
      .iter()
      .all(|literal| literal.unwrap_or(omitted_percentage) == equal_share)
    {
      return [const { None }; 2];
    }

    literals.map(|literal| {
      Some(MixPercentage::Literal(
        literal.unwrap_or(omitted_percentage),
      ))
    })
  }
}

impl<'i> FromCss<'i> for ColorInput {
  /// Blink's `ConsumeColor`.
  fn from_css_in(input: &mut Parser<'i>, _mode: ParseMode) -> ParseResult<'i, Self> {
    let token = input.next()?;

    match *token {
      Token::Ident(ref ident) => {
        if ident.eq_ignore_ascii_case("currentcolor") {
          return Ok(ColorInput::CurrentColor);
        }

        if let Some(named) = NamedColor::from_keyword(ident) {
          return Ok(ColorInput::Named(named));
        }

        SystemColor::from_keyword(ident)
          .map(ColorInput::System)
          .ok_or_else(|| unexpected_token!(token))
      }
      Token::Hash(ref value) | Token::IDHash(ref value) => parse_hash_color(value.as_bytes())
        .map(|(r, g, b, a)| Color([r, g, b, (a * 255.0).round() as u8]).into())
        .map_err(|_| unexpected_token!(token)),
      Token::Function(ref name) => {
        let name = name.clone();

        match_ignore_ascii_case! { &*name,
          "light-dark" => parse_nested_block(input, LightDarkValuePair::from_css)
            .map(|pair| ColorInput::LightDark(Arc::new(pair))),
          "color-mix" => parse_nested_block(input, ColorMixValue::from_css)
            .map(|color_mix| ColorInput::ColorMix(Arc::new(color_mix))),
          _ => parse_nested_block(input, |input| parse_color_function(input, &name)),
        }
      }
      _ => Err(unexpected_token!(token)),
    }
  }

  const VALID_TOKENS: &'static [&'static str] = &["currentColor", "<color>"];
}

impl<'i> FromCss<'i> for Color {
  /// A `<color>` that resolves without a current colour, in the light color scheme.
  // Unlike Blink's `ConsumeAbsoluteColor`, which rejects them, `light-dark()` and system colours
  // take their light colour.
  fn from_css_in(input: &mut Parser<'i>, _mode: ParseMode) -> ParseResult<'i, Self> {
    let start = input.state();

    match ColorInput::from_css(input)?.resolve_color_value(ColorScheme::Light) {
      ColorInput::Value(color) => Ok(color.to_rgba8()),
      _ => {
        input.reset(&start);

        Err(unexpected_token!(input.next()?))
      }
    }
  }

  const VALID_TOKENS: &'static [&'static str] = &["<color>"];
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::{style::values::sizing::SizingContext, viewport::Viewport};

  fn sizing() -> SizingContext {
    SizingContext::builder()
      .viewport(Viewport::new((200, 100)))
      .font_size(16.0)
      .line_height(0.0)
      .ch(16.0 / 2.0)
      .ex(16.0 / 2.0)
      .build()
  }

  const RED: Color = Color([255, 0, 0, 255]);
  const BLUE: Color = Color([0, 0, 255, 255]);

  fn in_scheme(color_scheme: ColorScheme) -> SizingContext {
    sizing().with_color_scheme(color_scheme)
  }

  /// `css` parsed and computed in the light color scheme.
  fn computed(css: &str) -> Option<ColorInput> {
    ColorInput::from_css_str(css)
      .ok()
      .map(|color| color.resolve_color_value(ColorScheme::Light))
  }

  /// The colour `css` computes to in the light color scheme, painted.
  fn painted(css: &str) -> Option<Color> {
    match computed(css)? {
      ColorInput::Value(color) => Some(color.to_rgba8()),
      _ => None,
    }
  }

  #[test]
  fn animating_a_colour_interpolates_in_srgb() {
    let mut result = ColorInput::default();

    result.interpolate(
      &ColorInput::Value(Color([0, 0, 255, 255]).into()),
      &ColorInput::Value(Color([255, 255, 0, 255]).into()),
      0.5,
      &sizing(),
      AbsoluteColor::BLACK,
    );

    // sRGB, as Chromium interpolates a legacy colour.
    let ColorInput::Value(color) = result else {
      panic!("{result:?} is not a value");
    };

    assert_eq!(color.to_rgba8(), Color([128, 128, 128, 255]));
  }

  #[test]
  fn legacy_syntax_follows_blink() {
    assert!(computed("rgb(100%, 0, 0)").is_none());
    assert!(computed("hsl(120, 50, 50)").is_none());
    assert!(computed("rgba(255, 0, 0, none)").is_none());
    assert_eq!(painted("rgb(100%, 0%, 0%)"), Some(Color([255, 0, 0, 255])));
    assert_eq!(painted("hsl(120 50 50)"), painted("hsl(120, 50%, 50%)"));
  }

  #[test]
  fn prophoto_rgb_takes_chromiums_curve_near_black() {
    assert_eq!(
      painted("color(prophoto-rgb 0.02 0.02 0.02)"),
      Some(Color([3, 3, 3, 255]))
    );
  }

  #[test]
  fn specified_colours_serialize_as_written() {
    for css in [
      "currentcolor",
      "light-dark(rgb(255, 0, 0), currentcolor)",
      "color-mix(in srgb, currentcolor 25%, rgb(255, 255, 255) 75%)",
      "color-mix(in lch longer hue, rgb(255, 0, 0) 60%, rgb(0, 0, 255) 40%)",
      "rgb(from currentcolor b g r / alpha)",
      "oklch(from rgb(255, 0, 0) l c none / 0.5)",
      "color-mix(in srgb, rgb(255, 255, 255) 70%, rgb(0, 0, 0) 30%)",
    ] {
      let Ok(color) = ColorInput::from_css_str(css) else {
        panic!("{css} did not parse");
      };
      let serialized = color.to_css_string();

      assert_eq!(serialized, css);
      assert_eq!(ColorInput::from_css_str(&serialized), Ok(color), "{css}");
    }
  }

  /// `css` parsed and computed in `color_scheme`, then resolved against `current_color` and
  /// painted.
  fn used(css: &str, color_scheme: ColorScheme, current_color: Color) -> Option<Color> {
    ColorInput::from_css_str(css).ok().map(|mut color| {
      color.make_computed(&in_scheme(color_scheme));
      color.resolve(current_color.into()).to_rgba8()
    })
  }

  #[test]
  fn light_dark_keeps_both_colours_until_computed() {
    assert_eq!(Color::from_css_str("light-dark(red, blue)"), Ok(RED));
    assert!(matches!(
      ColorInput::from_css_str("light-dark(#ff0000, rgb(0 0 255))"),
      Ok(ColorInput::LightDark(_))
    ));
    assert!(Color::from_css_str("light-dark(red)").is_err());
    assert!(Color::from_css_str("light-dark(red, 1px)").is_err());
    assert!(ColorInput::from_css_str("light-dark(red, 1px)").is_err());
  }

  #[test]
  fn light_dark_computes_to_the_colour_of_the_used_scheme() {
    for (css, light, dark) in [
      ("light-dark(red, blue)", RED.into(), BLUE.into()),
      (
        "light-dark(red, currentColor)",
        RED.into(),
        ColorInput::CurrentColor,
      ),
      (
        "light-dark(light-dark(red, lime), light-dark(lime, blue))",
        RED.into(),
        BLUE.into(),
      ),
    ] {
      let Ok(color) = ColorInput::from_css_str(css) else {
        panic!("{css} did not parse");
      };

      assert_eq!(
        color.resolve_color_value(ColorScheme::Light),
        light,
        "{css}"
      );
      assert_eq!(color.resolve_color_value(ColorScheme::Dark), dark, "{css}");
    }
  }

  #[test]
  fn animating_light_dark_takes_the_colours_of_the_used_scheme() {
    let mut result = ColorInput::default();
    let Ok(endpoint) = ColorInput::from_css_str("light-dark(red, blue)") else {
      panic!("light-dark() did not parse");
    };

    result.interpolate(
      &endpoint,
      &endpoint,
      0.5,
      &in_scheme(ColorScheme::Dark),
      RED.into(),
    );

    assert_eq!(result, BLUE.into());
  }

  #[test]
  fn color_mix_mixes_the_colour_of_light_dark_in_the_used_scheme() {
    for (css, light, dark) in [
      (
        "color-mix(in srgb, light-dark(white, black) 25%, red)",
        "color-mix(in srgb, white 25%, red)",
        "color-mix(in srgb, black 25%, red)",
      ),
      (
        "color-mix(in oklab, color-mix(in srgb, light-dark(white, black), blue), red)",
        "color-mix(in oklab, color-mix(in srgb, white, blue), red)",
        "color-mix(in oklab, color-mix(in srgb, black, blue), red)",
      ),
    ] {
      assert_eq!(
        used(css, ColorScheme::Light, RED),
        used(light, ColorScheme::Light, RED),
        "{css}"
      );
      assert_eq!(
        used(css, ColorScheme::Dark, RED),
        used(dark, ColorScheme::Light, RED),
        "{css}"
      );
    }

    assert_eq!(
      Color::from_css_str("color-mix(in srgb, light-dark(white, black) 25%, red)").ok(),
      used(
        "color-mix(in srgb, white 25%, red)",
        ColorScheme::Light,
        RED
      )
    );
  }

  #[test]
  fn color_mix_of_current_color_resolves_at_use() {
    let css = "color-mix(in srgb, currentColor 25%, white)";
    let Some(computed) = computed(css) else {
      panic!("{css} did not parse");
    };

    assert!(computed.is_unresolved_color_function());
    assert_eq!(
      computed.resolve(RED.into()).to_rgba8(),
      Color([255, 191, 191, 255]),
      "against red"
    );
    assert_eq!(
      computed.resolve(BLUE.into()).to_rgba8(),
      Color([191, 191, 255, 255]),
      "against blue"
    );
    assert_eq!(
      used(
        "color-mix(in srgb, light-dark(white, currentColor), black)",
        ColorScheme::Dark,
        BLUE
      ),
      Some(Color([0, 0, 128, 255]))
    );
    assert!(Color::from_css_str(css).is_err());
  }

  // Headless Chrome computes `color(display-p3-linear 0.411271 0.0165849 0.463734)`.
  #[test]
  fn color_mix_interpolates_in_display_p3_linear() {
    let css = "color-mix(in display-p3-linear, rgb(255, 0, 0), rgb(0, 0, 255))";
    let Some(computed) = computed(css) else {
      panic!("{css} did not parse");
    };

    assert_eq!(
      computed.resolve(RED.into()).to_css_string(),
      "color(display-p3-linear 0.411271 0.0165849 0.463734)"
    );
    assert_eq!(
      ColorInput::from_css_str(css).map(|color| color.to_css_string()),
      Ok(css.to_owned())
    );
  }

  #[test]
  fn a_colour_function_of_current_color_resolves_out_of_legacy_srgb() {
    let Some(computed) = computed("rgb(from currentColor r g b)") else {
      panic!("the relative colour did not parse");
    };

    assert_eq!(
      computed.resolve(RED.into()).to_css_string(),
      "color(srgb 1 0 0)"
    );
  }

  #[test]
  fn relative_colour_takes_the_origin_of_the_used_scheme() {
    let css = "rgb(from light-dark(red, blue) r g b / 0.5)";

    assert_eq!(
      used(css, ColorScheme::Light, Color::black()),
      Some(Color([255, 0, 0, 128]))
    );
    assert_eq!(
      used(css, ColorScheme::Dark, Color::black()),
      Some(Color([0, 0, 255, 128]))
    );
  }

  #[test]
  fn relative_colour_of_current_color_resolves_at_use() {
    let Some(computed) = computed("rgb(from currentColor b g r)") else {
      panic!("the relative colour did not parse");
    };

    assert!(computed.is_unresolved_color_function());
    assert_eq!(computed.resolve(RED.into()).to_rgba8(), BLUE);
    assert_eq!(computed.resolve(BLUE.into()).to_rgba8(), RED);
  }

  #[test]
  fn system_colours_compute_by_the_used_scheme() {
    for (css, light, dark) in [
      ("Canvas", Color::white(), Color::from_rgb(0x121212)),
      ("CanvasText", Color::black(), Color::white()),
      (
        "ButtonFace",
        Color::from_rgb(0xefefef),
        Color::from_rgb(0x6b6b6b),
      ),
      (
        "threedface",
        Color::from_rgb(0xefefef),
        Color::from_rgb(0x6b6b6b),
      ),
      (
        "LinkText",
        Color::from_rgb(0x0000ee),
        Color::from_rgb(0x9e9eff),
      ),
      (
        "GrayText",
        Color::from_rgb(0x808080),
        Color::from_rgb(0x808080),
      ),
    ] {
      assert_eq!(used(css, ColorScheme::Light, RED), Some(light), "{css}");
      assert_eq!(used(css, ColorScheme::Dark, RED), Some(dark), "{css}");
    }

    assert_eq!(
      used(
        "color-mix(in srgb, Canvas, CanvasText)",
        ColorScheme::Dark,
        RED
      ),
      Some(Color([137, 137, 137, 255]))
    );
    assert_eq!(Color::from_css_str("Canvas"), Ok(Color::white()));
    assert!(ColorInput::from_css_str("Highlight").is_err());
  }

  /// The expected values are Chrome's specified values.
  #[test]
  fn specified_colours_serialize_as_chrome_writes_them() {
    for (css, chrome) in [
      ("currentColor", "currentcolor"),
      (
        "light-dark(rgb(255, 0, 0), currentColor)",
        "light-dark(rgb(255, 0, 0), currentcolor)",
      ),
      (
        "color-mix(in srgb, currentColor 25%, rgb(255, 255, 255))",
        "color-mix(in srgb, currentcolor 25%, rgb(255, 255, 255) 75%)",
      ),
      (
        "color-mix(in lch longer hue, rgb(255, 0, 0) 60%, rgb(0, 0, 255) 40%)",
        "color-mix(in lch longer hue, rgb(255, 0, 0) 60%, rgb(0, 0, 255) 40%)",
      ),
      (
        "color-mix(light-dark(rgb(255, 255, 255), rgb(0, 0, 0)), rgb(255, 0, 0))",
        "color-mix(light-dark(rgb(255, 255, 255), rgb(0, 0, 0)), rgb(255, 0, 0))",
      ),
      (
        "rgb(from currentColor b g r / alpha)",
        "rgb(from currentcolor b g r / alpha)",
      ),
      (
        "hsl(from light-dark(rgb(255, 0, 0), rgb(0, 0, 255)) 120deg s 50%)",
        "hsl(from light-dark(rgb(255, 0, 0), rgb(0, 0, 255)) 120deg s 50%)",
      ),
      (
        "oklch(from rgb(255, 0, 0) l c none / 0.5)",
        "oklch(from rgb(255, 0, 0) l c none / 0.5)",
      ),
      (
        "color(from rgb(255, 0, 0) display-p3 r g b)",
        "color(from rgb(255, 0, 0) display-p3 r g b)",
      ),
      (
        "color(from currentColor xyz-d65 x 0.5 z)",
        "color(from currentcolor xyz-d65 x 0.5 z)",
      ),
      (
        "color-mix(in srgb, rgb(255, 255, 255) 70%, rgb(0, 0, 0) 30%)",
        "color-mix(in srgb, rgb(255, 255, 255) 70%, rgb(0, 0, 0) 30%)",
      ),
      (
        "color-mix(in srgb, canvas, buttontext 30%)",
        "color-mix(in srgb, canvas 70%, buttontext 30%)",
      ),
      ("oklch(0.7 0.15 none)", "oklch(0.7 0.15 none)"),
      ("color(display-p3 0 1 0)", "color(display-p3 0 1 0)"),
      ("rgba(255, 0, 153, 0.5)", "rgba(255, 0, 153, 0.5)"),
      ("hsl(120 50% none / 0.25)", "hsl(120 50% none / 0.25)"),
      (
        "color-mix(in srgb, red 50%, blue 50%)",
        "color-mix(in srgb, red, blue)",
      ),
      (
        "color-mix(in srgb, red 30%, blue)",
        "color-mix(in srgb, red 30%, blue 70%)",
      ),
      (
        "color-mix(in srgb, red 30%, blue 30%)",
        "color-mix(in srgb, red 30%, blue 30%)",
      ),
      (
        "color-mix(in srgb, red calc(50%), blue)",
        "color-mix(in srgb, red calc(50%), blue)",
      ),
      (
        "color-mix(in srgb, red, blue min(10%, 20%))",
        "color-mix(in srgb, red, blue min(10%, 20%))",
      ),
      (
        "color-mix(in srgb, red 0%, blue)",
        "color-mix(in srgb, red 0%, blue 100%)",
      ),
      (
        "color-mix(in srgb, red 60%, blue 60%)",
        "color-mix(in srgb, red 60%, blue 60%)",
      ),
      (
        "color-mix(in srgb, red 70%, blue)",
        "color-mix(in srgb, red 70%, blue 30%)",
      ),
      (
        "color-mix(in srgb, red calc(150%), blue)",
        "color-mix(in srgb, red calc(150%), blue)",
      ),
      (
        "color-mix(in srgb, transparent, Lime 25%)",
        "color-mix(in srgb, transparent 75%, lime 25%)",
      ),
      (
        "color-mix(in srgb, red 50%, blue)",
        "color-mix(in srgb, red, blue)",
      ),
      (
        "color-mix(in srgb, red 30%, blue 80%)",
        "color-mix(in srgb, red 30%, blue 80%)",
      ),
    ] {
      let Ok(color) = ColorInput::from_css_str(css) else {
        panic!("{css} did not parse");
      };
      let serialized = color.to_css_string();
      let reparsed = ColorInput::from_css_str(&serialized).map(|color| color.to_css_string());

      assert_eq!(serialized, chrome, "{css}");
      assert_eq!(reparsed.as_deref(), Ok(chrome), "{css}");
    }

    assert!(ColorInput::from_css_str("color-mix(in srgb, red 120%, blue)").is_err());
  }

  #[test]
  fn animating_a_legacy_colour_interpolates_in_srgb() {
    let mut result = ColorInput::default();

    result.interpolate(
      &Color([0, 0, 255, 255]).into(),
      &Color([255, 255, 0, 255]).into(),
      0.5,
      &sizing(),
      Color::black().into(),
    );

    assert_eq!(
      result,
      AbsoluteColor::from_color_space(
        ColorSpace::SrgbLegacy,
        [Some(127.5), Some(127.5), Some(127.5)],
        Some(1.0)
      )
      .into()
    );
  }

  #[test]
  fn animating_a_modern_colour_interpolates_in_oklab() {
    let mut result = ColorInput::default();
    let (Some(from), Some(to)) = (computed("blue"), computed("color(srgb 1 1 0)")) else {
      panic!("the endpoints did not parse");
    };

    result.interpolate(&from, &to, 0.5, &sizing(), Color::black().into());

    let ColorInput::Value(color) = result else {
      panic!("{result:?} is not a colour");
    };

    assert_eq!(color.color_space(), ColorSpace::Oklab);
    assert_eq!(
      color.to_rgba8(),
      painted("color-mix(in oklab, blue, color(srgb 1 1 0))").unwrap_or_default()
    );
  }

  #[test]
  fn animating_a_colour_function_of_legacy_colours_interpolates_in_oklab() {
    // The expected values are Chrome's `getComputedStyle` halfway through the animation.
    for from in [
      "rgb(from red r g b)",
      "color-mix(in hsl, red, red)",
      "light-dark(rgb(from red r g b), red)",
    ] {
      let (Ok(from), Ok(to)) = (
        ColorInput::from_css_str(from),
        ColorInput::from_css_str("blue"),
      ) else {
        panic!("{from} did not parse");
      };
      let mut result = ColorInput::default();

      result.interpolate(&from, &to, 0.5, &sizing(), Color::black().into());

      assert_eq!(
        result.to_css_string(),
        "oklab(0.539974 0.0962087 -0.0928316)",
        "{from:?}"
      );
    }
  }

  #[test]
  fn a_colour_function_computing_to_a_legacy_colour_computes_to_srgb() {
    // The expected values are Chrome's `getComputedStyle`.
    for (css, expected) in [
      ("rgb(from #336699 r g b)", "color(srgb 0.2 0.4 0.6)"),
      ("color-mix(in hsl, red, blue)", "color(srgb 1 0 1)"),
      ("color-mix(in hwb, red 30%, blue)", "color(srgb 0.6 0 1)"),
      (
        "color-mix(in srgb, rgb(from red r g b), blue)",
        "color(srgb 0.5 0 0.5)",
      ),
      ("hsl(from rgb(from red r g b) h s l)", "color(srgb 1 0 0)"),
      ("light-dark(rgb(from red r g b), blue)", "color(srgb 1 0 0)"),
      ("hwb(from red h w b)", "color(srgb 1 0 0)"),
      ("rgb(from red r g b / 0.5)", "color(srgb 1 0 0 / 0.5)"),
      ("hsl(from red none s l)", "hsl(none 100% 50%)"),
      ("rgb(from red none g b)", "color(srgb none 0 0)"),
      ("hsl(120 50% 50%)", "rgb(64, 191, 64)"),
    ] {
      assert_eq!(computed_style(css).as_deref(), Some(expected), "{css}");
    }
  }

  #[test]
  fn animating_a_transparent_colour_premultiplies() {
    let mut result = ColorInput::default();

    result.interpolate(
      &Color([255, 0, 0, 0]).into(),
      &Color([0, 0, 255, 255]).into(),
      0.5,
      &sizing(),
      Color::black().into(),
    );

    // Premultiplied, the transparent red contributes nothing to the midpoint's hue: half-opaque
    // blue, not purple.
    let ColorInput::Value(color) = result else {
      panic!("{result:?} is not a colour");
    };

    assert_eq!(color.to_rgba8(), Color([0, 0, 255, 128]));
  }

  #[test]
  fn test_color_from_f32_array_clamps_before_rounding() {
    assert_eq!(
      Color::from([-1.0, 127.5, 255.4, 999.0]),
      Color([0, 128, 255, 255])
    );
  }

  #[test]
  fn test_parse_color_opaque() {
    for (css, expected) in [
      ("#f09", Color([255, 0, 153, 255])),
      ("#ff0099", Color([255, 0, 153, 255])),
      ("transparent", Color([0, 0, 0, 0])),
      ("rgb(255, 0, 153)", Color([255, 0, 153, 255])),
      ("rgb(255 0 153)", Color([255, 0, 153, 255])),
      ("grey", Color([128, 128, 128, 255])),
      ("deepskyblue", Color([0, 191, 255, 255])),
    ] {
      assert_eq!(
        ColorInput::from_css_str(css).map(|color| color.resolve(AbsoluteColor::BLACK)),
        Ok(expected.into()),
        "failed for {css}",
      );
    }
  }

  #[test]
  fn test_parse_color_with_alpha() {
    for (css, expected) in [
      ("rgba(255, 0, 153, 0.5)", Color([255, 0, 153, 128])),
      ("rgb(255 0 153 / 0.5)", Color([255, 0, 153, 128])),
      ("#ff009980", Color([255, 0, 153, 128])),
    ] {
      assert_eq!(painted(css), Some(expected), "failed for {css}");
    }
  }

  #[test]
  fn the_legacy_comma_syntax_rounds_alpha_to_8_bits() {
    let alpha = |css: &str| match computed(css) {
      Some(ColorInput::Value(color)) => color.alpha(),
      _ => panic!("{css} did not parse"),
    };

    assert_eq!(alpha("rgba(255, 0, 153, 0.5)"), 128.0 / 255.0);
    assert_eq!(alpha("rgb(255 0 153 / 0.5)"), 0.5);
    // At float precision, 0.9 and 0.7 of 255 fall below the half they round up from.
    assert_eq!(alpha("rgba(210, 255, 244, 0.9)"), 230.0 / 255.0);
    assert_eq!(alpha("rgba(0, 255, 255, 0.7)"), 179.0 / 255.0);
  }

  #[test]
  fn test_parse_color_invalid_function() {
    for css in [
      "invalid(255, 0, 153)",
      "rgb(255, 0 153)",
      "rgb(255, 0%, 153)",
      "hsl(120, 50, 50)",
      "rgb(none, 0, 0)",
      "lab(50, 0, 0)",
      "rgb(from red r, g, b)",
      "color(unknown 0 0 0)",
      "hsl(10% 50% 50%)",
    ] {
      assert!(ColorInput::from_css_str(css).is_err(), "{css}");
    }
  }

  #[test]
  fn a_colour_keeps_its_space_and_missing_components() {
    let Some(ColorInput::Value(color)) = computed("oklch(0.7 0.15 none / 50%)") else {
      panic!("oklch() did not parse");
    };

    assert_eq!(color.color_space(), ColorSpace::Oklch);
    assert_eq!(color.components(), [Some(0.7), Some(0.15), None, Some(0.5)]);
  }

  #[test]
  fn color_mix_takes_a_missing_component_from_the_other_colour() {
    assert_eq!(
      computed("color-mix(in oklch, oklch(0.6 0.2 none), oklch(0.8 0.1 120))"),
      computed("color-mix(in oklch, oklch(0.6 0.2 120), oklch(0.8 0.1 120))")
    );
    assert_eq!(
      painted("color-mix(in srgb, rgb(none 0 0), rgb(255 0 0))"),
      Some(RED)
    );
  }

  #[test]
  fn color_mix_reads_an_out_of_gamut_colour_unclipped() {
    // Display P3's green lies outside sRGB, so half of it in sRGB is not half of sRGB's green.
    assert_eq!(
      painted("color-mix(in srgb, color(display-p3 0 1 0), black)"),
      Some(Color([0, 130, 0, 255]))
    );
  }

  #[test]
  fn colours_paint_as_chrome_does() {
    // Pixels headless Chrome paints for each colour with `--force-color-profile=srgb`.
    for (css, rgb) in [
      ("lch(from color(display-p3 0 1 0) l 0 h)", [217, 217, 217]),
      ("lch(from lime l 0 h)", [220, 220, 220]),
      (
        "color-mix(in oklch, oklch(0.6 0.2 none), oklch(0.8 0.1 120))",
        [147, 171, 44],
      ),
      (
        "color-mix(in oklch, oklch(0.6 0.2 0), oklch(0.8 0.1 120))",
        [225, 133, 40],
      ),
      ("oklch(0.7 0.3 150)", [0, 203, 0]),
      ("color(display-p3 1 0 0)", [255, 0, 0]),
      ("lab(50 100 -100)", [201, 0, 255]),
      ("color(rec2020 0.2 0.8 0.3)", [0, 220, 65]),
      ("color(prophoto-rgb 0.4 0.5 0.6)", [69, 151, 173]),
      ("color(a98-rgb 0.4 0.5 0.6)", [89, 128, 155]),
      ("color(xyz-d50 0.3 0.4 0.2)", [122, 184, 127]),
      ("color(xyz 0.3 0.4 0.2)", [139, 182, 107]),
      ("color(srgb-linear 0.2 0.4 0.6)", [124, 170, 203]),
      ("hwb(200 20% 30%)", [51, 136, 179]),
      ("color-mix(in lch, purple, plum)", [175, 92, 174]),
      (
        "color-mix(in oklab, blue, color(srgb 1 1 0))",
        [108, 171, 199],
      ),
      ("color-mix(in xyz, red, blue)", [188, 0, 188]),
      ("color-mix(in srgb-linear, red, blue)", [188, 0, 188]),
      ("color-mix(in lab, red, blue)", [193, 0, 136]),
      (
        "color-mix(in display-p3, color(display-p3 0 1 0), red)",
        [107, 154, 0],
      ),
      ("oklch(from color(display-p3 0 1 0) l c h)", [0, 255, 0]),
      (
        "color-mix(in oklch, color(display-p3 0 1 0) 30%, oklch(0.5 0.1 none))",
        [19, 156, 51],
      ),
    ] {
      let [r, g, b] = rgb;

      assert_eq!(painted(css), Some(Color([r, g, b, 255])), "{css}");
    }
  }

  #[test]
  fn relative_colour_reads_an_out_of_gamut_origin_unclipped() {
    assert_eq!(
      painted("lch(from color(display-p3 0 1 0) l 0 h)"),
      painted("lch(from color(display-p3 0 1 0) l 0 0)")
    );
    assert_ne!(
      painted("lch(from color(display-p3 0 1 0) l 0 h)"),
      painted("lch(from lime l 0 h)")
    );
  }

  #[test]
  fn color_from_reads_the_origin_in_a_predefined_space() {
    assert_eq!(
      painted("color(from color(srgb 0.2 0.4 0.6) srgb b g r)"),
      Some(Color([153, 102, 51, 255]))
    );
    assert_eq!(
      painted("color(from rgb(51 102 153) srgb-linear r g b)"),
      Some(Color([51, 102, 153, 255]))
    );
    assert!(ColorInput::from_css_str("color(from red srgb l a b)").is_err());
  }

  #[test]
  fn relative_colour_keeps_a_missing_origin_component_missing() {
    let Some(ColorInput::Value(color)) = computed("oklch(from oklch(0.5 0.1 none) l c h)") else {
      panic!("the relative colour did not parse");
    };

    assert_eq!(color.components()[2], None);
  }

  #[test]
  fn test_parse_color_mix_srgb_default_percentages() {
    assert_eq!(
      painted("color-mix(in srgb, red, blue)"),
      Some(Color([128, 0, 128, 255]))
    );
  }

  #[test]
  fn relative_colour_keeps_literal_channels_over_a_powerless_origin_hue() {
    assert_eq!(
      painted("hsl(from white 120 50 50)"),
      painted("hsl(120 50 50)")
    );
    assert_eq!(
      painted("hsl(from white 120 50 50)"),
      Some(Color([64, 191, 64, 255]))
    );
    assert_eq!(painted("hsl(from white h 50 50)"), painted("hsl(0 50 50)"));
  }

  #[test]
  fn test_parse_color_mix_defaults_to_oklab() {
    assert_eq!(
      computed("color-mix(red, blue)"),
      computed("color-mix(in oklab, red, blue)")
    );
    assert!(computed("color-mix(red, blue)").is_some());
  }

  #[test]
  fn test_parse_color_mix_equivalent_percentage_syntaxes() {
    let canonical = computed("color-mix(in srgb, red 25%, blue 75%)");

    assert_eq!(canonical, computed("color-mix(in srgb, 25% red, 75% blue)"));
    assert_eq!(canonical, computed("color-mix(in srgb, red 25%, 75% blue)"));
    assert_eq!(canonical, computed("color-mix(in srgb, red 25%, blue)"));
    assert_eq!(
      painted("color-mix(in srgb, red 25%, blue 75%)"),
      Some(Color([64, 0, 191, 255]))
    );
  }

  #[test]
  fn test_parse_color_mix_lch_missing_percentage_equivalence() {
    let canonical = computed("color-mix(in lch, purple 50%, plum 50%)");

    assert_eq!(canonical, computed("color-mix(in lch, purple 50%, plum)"));
    assert_eq!(canonical, computed("color-mix(in lch, purple, plum 50%)"));
    assert_eq!(canonical, computed("color-mix(in lch, purple, plum)"));
    assert_eq!(
      painted("color-mix(in lch, purple, plum)"),
      painted("color-mix(in lch, plum, purple)")
    );
  }

  #[test]
  fn test_parse_color_mix_lch_normalizes_equal_opaque_percentages() {
    let canonical = computed("color-mix(in lch, purple 50%, plum 50%)");

    assert_eq!(
      canonical,
      computed("color-mix(in lch, purple 55%, plum 55%)")
    );
    assert_eq!(
      canonical,
      computed("color-mix(in lch, purple 70%, plum 70%)")
    );
    assert_eq!(
      canonical,
      computed("color-mix(in lch, purple 95%, plum 95%)")
    );
  }

  #[test]
  fn test_parse_color_mix_endpoint_percentages_return_endpoint_colors() {
    assert_eq!(
      painted("color-mix(in srgb, red 100%, blue 0%)"),
      painted("red")
    );
    assert_eq!(
      painted("color-mix(in srgb, red 0%, blue 100%)"),
      painted("blue")
    );
  }

  #[test]
  fn test_parse_color_mix_alpha_multiplier_under_100_percent() {
    assert_eq!(
      painted("color-mix(in srgb, red 30%, blue 30%)"),
      Some(Color([128, 0, 128, 153]))
    );
  }

  #[test]
  fn test_parse_color_mix_hue_directions_change_result() {
    assert_eq!(
      painted("color-mix(in hsl shorter hue, hsl(50deg 50% 50%), hsl(330deg 50% 50%))",),
      Some(Color([191, 85, 64, 255]))
    );
    assert_eq!(
      painted("color-mix(in hsl decreasing hue, hsl(50deg 50% 50%), hsl(330deg 50% 50%))",),
      Some(Color([191, 85, 64, 255]))
    );
    assert_eq!(
      painted("color-mix(in hsl longer hue, hsl(50deg 50% 50%), hsl(330deg 50% 50%))",),
      Some(Color([64, 170, 191, 255]))
    );
    assert_eq!(
      painted("color-mix(in hsl increasing hue, hsl(50deg 50% 50%), hsl(330deg 50% 50%))",),
      Some(Color([64, 170, 191, 255]))
    );
  }

  #[test]
  fn test_parse_color_mix_rejects_percentages_outside_0_to_100() {
    assert!(computed("color-mix(in srgb, red 120%, blue 80%)").is_none());
    assert!(computed("color-mix(in srgb, currentColor -10%, blue 60%)").is_none());
    assert!(computed("color-mix(in srgb, red, -10% blue)").is_none());
  }

  #[test]
  fn test_parse_color_mix_unknown_color_space() {
    assert!(computed("color-mix(in unknown, red, blue)").is_none());
  }

  #[test]
  fn test_parse_color_mix_hue_method_with_non_cylindrical_space_errors() {
    assert!(computed("color-mix(in srgb longer hue, red, blue)").is_none());
  }

  #[test]
  fn test_parse_color_mix_malformed_missing_comma_errors() {
    assert!(computed("color-mix(in srgb, red blue)").is_none());
  }

  #[test]
  fn test_parse_color_mix_zero_sum_percentages_mix_to_transparent() {
    assert_eq!(
      painted("color-mix(in srgb, red 0%, blue 0%)"),
      Some(Color([128, 0, 128, 0]))
    );
  }

  #[test]
  fn test_parse_color_mix_rejects_a_number_as_percentage() {
    assert!(computed("color-mix(in srgb, red 0.5, blue 0.5)").is_none());
  }

  #[test]
  fn test_color_mix_percentages_survive_serialization() {
    for css in [
      "color-mix(in srgb, red 0.0000119209%, blue 0.0000119209%)",
      "color-mix(in srgb, red 0.00001192094%, blue 0%)",
      "color-mix(in srgb, currentColor 25%, blue)",
      "color-mix(in srgb, red calc(120%), blue)",
      "color-mix(in srgb, red calc(-10%), blue 60%)",
    ] {
      let serialized = ColorInput::from_css_str(css).map(|color| color.to_css_string());

      assert!(serialized.is_ok(), "{css}");

      let reparsed = serialized
        .clone()
        .and_then(|serialized| ColorInput::from_css_str(&serialized))
        .map(|color| color.to_css_string());

      assert_eq!(reparsed, serialized, "{css}");
    }
  }

  #[test]
  fn test_parse_color_mix_nested_color_mix() {
    assert!(computed("color-mix(in srgb, color-mix(in srgb, red, blue), white)").is_some());
  }

  #[test]
  fn test_parse_relative_oklch_keywords_only() {
    let relative = computed("oklch(from oklch(0.7 0.15 30) l c h / 0.5)");
    let direct = computed("oklch(0.7 0.15 30 / 0.5)");

    assert_eq!(relative, direct);
  }

  #[test]
  fn test_parse_relative_oklch_keywords_only_from_named_color() {
    assert!(computed("oklch(from red l c h)").is_some());
  }

  #[test]
  fn test_parse_relative_rgb_keywords_only_scales_to_255() {
    assert_eq!(
      painted("rgb(from #336699 r g b)"),
      painted("rgb(51 102 153)"),
    );
  }

  #[test]
  fn test_parse_relative_rgb_drops_origin_alpha_when_alpha_omitted() {
    assert_eq!(
      painted("rgb(from rgb(10 20 30 / 0.5) r g b / 0.25)"),
      painted("rgba(10, 20, 30, 0.25)"),
    );
  }

  #[test]
  fn test_parse_relative_hsl_with_dimension_hue() {
    assert!(computed("hsl(from red 120deg s l)").is_some());
  }

  #[test]
  fn test_parse_relative_oklch_substitutes_origin_alpha() {
    assert_eq!(
      computed("oklch(from oklch(0.5 0.1 200 / 0.4) l c h / alpha)",),
      computed("oklch(0.5 0.1 200 / 0.4)"),
    );
  }

  #[test]
  fn test_parse_relative_color_with_color_mix_origin() {
    assert!(computed("lch(from color-mix(in srgb, red, blue) l c h)").is_some());
  }

  #[test]
  fn test_parse_relative_color_in_linear_gradient() {
    use crate::style::values::linear_gradient::LinearGradient;

    assert!(
      LinearGradient::from_css_str(
        "linear-gradient(to right, oklch(from oklch(0.7 0.15 30) l c h / 0.5), white)",
      )
      .is_ok()
    );
  }

  #[test]
  fn test_parse_color_mix_inside_linear_gradient() {
    use crate::style::values::linear_gradient::LinearGradient;

    assert!(
      LinearGradient::from_css_str(
        "linear-gradient(to right, color-mix(in srgb, red, blue), white)"
      )
      .is_ok()
    );
  }

  /// `css` computed in the light color scheme and serialized, as `getComputedStyle` gives it.
  fn computed_style(css: &str) -> Option<String> {
    computed(css).map(|color| color.to_css_string())
  }

  // Chrome serializes both as `rgba(255, 0, 0, 0)`, specified and computed.
  #[test]
  fn a_nan_alpha_parses_as_transparent() {
    for css in [
      "rgba(255, 0, 0, calc(NaN))",
      "rgb(255 0 0 / calc(NaN * 1%))",
    ] {
      let Ok(ColorInput::Value(color)) = ColorInput::from_css_str(css) else {
        panic!("{css} did not parse to a colour");
      };

      assert!(color.is_fully_transparent(), "{css}");
      assert_eq!(color.to_css_string(), "rgba(255, 0, 0, 0)", "{css}");
    }
  }

  #[test]
  fn math_functions_in_colour_channels_compute_as_chrome_does() {
    // The expected values are Chrome's `getComputedStyle`.
    for (css, expected) in [
      ("rgb(calc(255 / 3) 0 0)", "rgb(85, 0, 0)"),
      ("rgb(calc(100% / 3) 0 0)", "rgb(85, 0, 0)"),
      ("rgb(from red calc(r / 3) g b)", "color(srgb 0.333333 0 0)"),
      (
        "rgb(from rgb(10 20 30) calc(r + g + b) calc(g * 1.5) calc(b / 7))",
        "color(srgb 0.235294 0.117647 0.0168067)",
      ),
      (
        "hsl(from red calc(h + 33.3) calc(s - 10) l)",
        "color(srgb 0.95 0.5495 0.05)",
      ),
      (
        "oklch(from red calc(l * 0.9) c calc(h + 120))",
        "oklch(0.56517 0.257704 149.235)",
      ),
      (
        "lab(calc(50 + 0.123) calc(20 * 1.1) -30)",
        "lab(50.123 22 -30)",
      ),
      (
        "color(from red srgb calc(r / 2) 0 0)",
        "color(srgb 0.5 0 0)",
      ),
      (
        "color(display-p3 calc(1 / 3) calc(2 / 3) 0.1)",
        "color(display-p3 0.333333 0.666667 0.1)",
      ),
      (
        "rgb(from red r g b / calc(alpha / 3))",
        "color(srgb 1 0 0 / 0.333333)",
      ),
      ("hsl(calc(1turn / 3) 50% 50%)", "rgb(64, 191, 64)"),
      (
        "rgb(calc(infinity) calc(-infinity) calc(NaN))",
        "rgb(255, 0, 0)",
      ),
      ("oklch(0.7 0.1 calc(infinity))", "oklch(0.7 0.1 0)"),
      ("rgba(255, 0, 0, calc(NaN))", "rgba(255, 0, 0, 0)"),
      (
        "rgb(from red calc(infinity * 1%) g b)",
        "color(srgb 1.33444e+36 0 0)",
      ),
      ("rgb(255 0 0 / calc(NaN * 1%))", "rgba(255, 0, 0, 0)"),
      (
        "color-mix(in srgb, red 33.3%, blue)",
        "color(srgb 0.333 0 0.667)",
      ),
      (
        "color-mix(in oklab, red calc(100% / 3), blue)",
        "oklab(0.510643 0.0533183 -0.165729)",
      ),
      (
        "lch(from blue l c calc(h + sin(30deg) * 10))",
        "lch(29.5653 131.213 306.368)",
      ),
      (
        "lab(from color(display-p3 0 1 0) calc(l / 3) calc(a * 0.7) b)",
        "lab(28.8716 -74.5836 102.87)",
      ),
      (
        "color(from color(display-p3 0.2 0.4 0.6) srgb calc(r * 1.01) g calc(b - 0.001))",
        "color(srgb 0.104933 0.405955 0.616041)",
      ),
      (
        "hwb(calc(120deg + 0.5turn) calc(10% * 2) 30%)",
        "rgb(179, 51, 179)",
      ),
      (
        "oklab(calc(0.5 + 1 / 3) calc(-0.1 * 3) 0.05 / calc(1 / 3))",
        "oklab(0.833333 -0.3 0.05 / 0.333333)",
      ),
      (
        "rgb(from hsl(200 60% 40%) calc(r / 1.7) calc(g / 1.3) calc(b / 1.1))",
        "color(srgb 0.0941176 0.369231 0.581818)",
      ),
      (
        "oklch(from oklch(0.6 0.2 30) l c calc(h * 2 + 1 / 3))",
        "oklch(0.6 0.2 60.3333)",
      ),
      ("rgb(min(50%, 60%) 0% 0% / 0.7)", "rgba(128, 0, 0, 0.7)"),
      (
        "color-mix(in srgb, red calc(10% * 3.33), blue 20.7%)",
        "color(srgb 0.616667 0 0.383333 / 0.54)",
      ),
      ("oklch(calc(50% * 0.333) 0.1 30)", "oklch(0.1665 0.1 30)"),
      (
        "color(srgb calc(1 / 3 * 0.999999) 0.2 0.3)",
        "color(srgb 0.333333 0.2 0.3)",
      ),
      ("lch(50 50 calc(1e20deg))", "lch(50 50 0)"),
      ("oklab(calc(infinity) 0 0)", "oklab(1 0 0)"),
      ("rgb(calc(50% + 0.5%) 0 0)", "rgb(129, 0, 0)"),
      ("hwb(calc(infinity * 1deg) 0% 0%)", "rgb(255, 0, 0)"),
      ("rgb(from red r g b / calc(infinity))", "color(srgb 1 0 0)"),
      ("color(srgb calc(nan) 0 0)", "color(srgb 0 0 0)"),
      (
        "lab(from red calc(l + 12.3456789) a b)",
        "lab(66.6357 80.8198 69.8997)",
      ),
      (
        "oklch(from red l c calc(h + 1e10))",
        "oklch(0.627966 0.257704 280)",
      ),
      (
        "color-mix(in srgb, red calc(150%), blue)",
        "color(srgb 1 0 0)",
      ),
      (
        "color-mix(in srgb, red calc(-10%), blue 30%)",
        "color(srgb 0 0 1 / 0.3)",
      ),
      (
        "color-mix(in srgb, red calc(33.33333333%), blue)",
        "color(srgb 0.333333 0 0.666667)",
      ),
      (
        "color(display-p3 calc(0.1 + 0.2) calc(0.7 * 3 / 7) calc(1e-7 + 0.5))",
        "color(display-p3 0.3 0.3 0.5)",
      ),
      (
        "oklch(calc(0.62 + 0.0000001) calc(0.15 / 3) calc(360deg / 7))",
        "oklch(0.62 0.05 51.4286)",
      ),
      (
        "color(from lab(50 30 -40) xyz-d65 calc(x * 1.1) calc(y + 0.01) z)",
        "color(xyz-d65 0.273584 0.197115 0.498225)",
      ),
      (
        "rgb(calc(127.5) calc(63.75) calc(191.25))",
        "rgb(128, 64, 191)",
      ),
      (
        "rgb(from red calc(r - 0.5) calc(r / 2) 0 / calc(alpha * 0.4))",
        "color(srgb 0.998039 0.5 0 / 0.4)",
      ),
      ("lab(calc(150) 0 0)", "lab(100 0 0)"),
      (
        "color(srgb calc(infinity) 0 0)",
        "color(srgb calc(infinity) 0 0)",
      ),
      (
        "color(srgb calc(-infinity) calc(NaN) 0)",
        "color(srgb calc(-infinity) 0 0)",
      ),
      (
        "oklch(0.5 calc(infinity) 30)",
        "oklch(0.5 calc(infinity) 30)",
      ),
      ("lab(calc(infinity) 0 0)", "lab(100 0 0)"),
      ("lab(calc(-infinity) 0 0)", "lab(0 0 0)"),
      ("lab(50 calc(infinity) 0)", "lab(50 calc(infinity) 0)"),
      (
        "color(display-p3 calc(-infinity) 0 0)",
        "color(display-p3 calc(-infinity) 0 0)",
      ),
      (
        "oklch(from red calc(l + 1) c h)",
        "oklch(1 0.257704 29.2346)",
      ),
      (
        "rgb(from red round(r / 3, 7) mod(r, 100) clamp(10, r, 20))",
        "color(srgb 0.329412 0.215686 0.0784314)",
      ),
      (
        "lch(from red l c calc(h * pi))",
        "lch(54.29 106.854 128.353)",
      ),
    ] {
      assert_eq!(computed_style(css).as_deref(), Some(expected), "{css}");
    }
  }

  #[test]
  fn numbers_serialize_as_chrome_writes_them() {
    // The expected values are Chrome's `getComputedStyle`.
    for (css, expected) in [
      (
        "color(srgb 1234567 0.0000001 0.00001234)",
        "color(srgb 1.23457e+6 1.00000e-7 0.00001234)",
      ),
      ("lab(50 1e30 0)", "lab(50 1.00000e+30 0)"),
      (
        "color(srgb 0.5 0 0 / 0.0000001)",
        "color(srgb 0.5 0 0 / 1.00000e-7)",
      ),
      (
        "hsl(from red h calc(s * 1e10) l)",
        "color(srgb 5.00000e+9 -5.00000e+9 -5.00000e+9)",
      ),
      (
        "color(srgb 100000 999999.5 0.0000125)",
        "color(srgb 100000 1.00000e+6 0.0000125)",
      ),
    ] {
      assert_eq!(computed_style(css).as_deref(), Some(expected), "{css}");
    }

    // The expected values are Chrome's specified values.
    for (css, expected) in [
      (
        "color-mix(in srgb, rgb(255, 0, 0) calc(1234567%), rgb(0, 0, 255))",
        "color-mix(in srgb, rgb(255, 0, 0) calc(1.23457e+06%), rgb(0, 0, 255))",
      ),
      (
        "rgb(from rgb(255, 0, 0) 0.0000001 g b)",
        "rgb(from rgb(255, 0, 0) 1e-07 g b)",
      ),
      (
        "rgb(from rgb(255, 0, 0) 123456.5 g b)",
        "rgb(from rgb(255, 0, 0) 123456 g b)",
      ),
    ] {
      assert_eq!(
        ColorInput::from_css_str(css)
          .map(|color| color.to_css_string())
          .ok()
          .as_deref(),
        Some(expected),
        "{css}"
      );
    }
  }

  #[test]
  fn a_percentage_added_to_a_channel_keyword_is_invalid() {
    assert!(ColorInput::from_css_str("rgb(from red calc(r * 0.3) calc(g + 33.3%) b)").is_err());
  }

  /// Blink's `operator==` holds no NaN equal to itself, so the reparsed value is compared by
  /// what it serializes to.
  #[test]
  fn a_channel_math_function_serializes_to_reparse_as_itself() {
    for css in [
      "rgb(from currentcolor calc(r * infinity) g b / calc(alpha * NaN))",
      "lch(from currentcolor l c calc(infinity * 1deg))",
      "rgb(from currentcolor calc(r * -infinity) g b)",
    ] {
      let Ok(color) = ColorInput::from_css_str(css) else {
        panic!("{css} did not parse");
      };
      let serialized = color.to_css_string();

      assert_eq!(
        ColorInput::from_css_str(&serialized)
          .ok()
          .map(|color| color.to_css_string()),
        Some(serialized.clone()),
        "{serialized}"
      );
    }
  }

  #[test]
  fn a_channel_number_past_the_float_range_serializes_as_the_largest_float() {
    assert_eq!(
      ColorInput::from_css_str("rgb(from currentcolor calc(r * 1e39) g b)")
        .map(|color| color.to_css_string())
        .ok()
        .as_deref(),
      Some("rgb(from currentcolor calc(3.40282e+38 * r) g b)")
    );
  }

  // Chrome writes both as `3e+09`, since its tokenizer gives an integer the number unit.
  #[test]
  fn an_integer_past_the_int_range_serializes_as_a_number() {
    for (css, expected) in [
      (
        "rgb(from currentcolor calc(3000000000) g b)",
        "rgb(from currentcolor calc(3e+09) g b)",
      ),
      (
        "rgb(from currentcolor max(r, 3000000000) g b)",
        "rgb(from currentcolor max(r, 3e+09) g b)",
      ),
    ] {
      assert_eq!(
        ColorInput::from_css_str(css)
          .map(|color| color.to_css_string())
          .ok()
          .as_deref(),
        Some(expected)
      );
    }
  }
}
