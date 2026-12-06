//! The colour functions `rgb()`, `hsl()`, `hwb()`, `lab()`, `lch()`, `oklab()`, `oklch()` and
//! `color()`, absolute and relative. Follows Blink's `ColorFunctionParser` in
//! third_party/blink/renderer/core/css/properties/css_color_function_parser.cc, `ColorFunction`
//! in third_party/blink/renderer/core/css/color_function.h, and
//! `StyleColor::UnresolvedRelativeColor` in third_party/blink/renderer/core/css/style_color.cc,
//! under the notice in LICENSE-CHROMIUM.

use std::{array::from_fn, fmt, sync::Arc};

use cssparser::{Parser, Token, match_ignore_ascii_case};

use super::{absolute_color::AbsoluteColor, color_space::ColorSpace};
use crate::{
  style::{
    ColorInput, FromCss, MathExpr, ParseResult, ToCss,
    math_expression::{
      ColorMathKind, clamp_double, is_math_function, numeric_value, parse_color_math,
    },
    number::NumericLiteral,
    unexpected_token,
  },
  viewport::ColorScheme,
};

/// Blink's `ColorSpaceFromFunctionName`.
fn space_from_function_name(name: &str) -> Option<ColorSpace> {
  Some(match_ignore_ascii_case! { name,
    "rgb" | "rgba" => ColorSpace::SrgbLegacy,
    "hsl" | "hsla" => ColorSpace::Hsl,
    "hwb" => ColorSpace::Hwb,
    "lab" => ColorSpace::Lab,
    "lch" => ColorSpace::Lch,
    "oklab" => ColorSpace::Oklab,
    "oklch" => ColorSpace::Oklch,
    _ => return None,
  })
}

/// Blink's `ColorSpaceFromColorSpaceArgument`, the spaces `color()` names.
fn space_from_argument(name: &str) -> Option<ColorSpace> {
  Some(match_ignore_ascii_case! { name,
    "srgb" => ColorSpace::Srgb,
    "rec2020" => ColorSpace::Rec2020,
    "srgb-linear" => ColorSpace::SrgbLinear,
    "display-p3" => ColorSpace::DisplayP3,
    "display-p3-linear" => ColorSpace::DisplayP3Linear,
    "a98-rgb" => ColorSpace::A98Rgb,
    "prophoto-rgb" => ColorSpace::ProPhotoRgb,
    "xyz-d50" => ColorSpace::XyzD50,
    "xyz" | "xyz-d65" => ColorSpace::XyzD65,
    _ => return None,
  })
}

/// Blink's `ConsumeColorInterpolationSpace`, the spaces `in <colorspace>` names.
pub(crate) fn interpolation_space_from_name(name: &str) -> Option<ColorSpace> {
  space_from_argument(name).or_else(|| {
    Some(match_ignore_ascii_case! { name,
      "lab" => ColorSpace::Lab,
      "oklab" => ColorSpace::Oklab,
      "lch" => ColorSpace::Lch,
      "oklch" => ColorSpace::Oklch,
      "hsl" => ColorSpace::Hsl,
      "hwb" => ColorSpace::Hwb,
      _ => return None,
    })
  })
}

/// The channel keywords of a relative colour in `space`: the channel names of Blink's
/// `ColorFunction::Metadata`, then `alpha`.
fn channel_keywords(space: ColorSpace) -> [&'static str; 4] {
  match space {
    ColorSpace::XyzD50 | ColorSpace::XyzD65 => ["x", "y", "z", "alpha"],
    ColorSpace::Lab | ColorSpace::Oklab => ["l", "a", "b", "alpha"],
    ColorSpace::Lch | ColorSpace::Oklch => ["l", "c", "h", "alpha"],
    ColorSpace::Hsl => ["h", "s", "l", "alpha"],
    ColorSpace::Hwb => ["h", "w", "b", "alpha"],
    _ => ["r", "g", "b", "alpha"],
  }
}

/// The number each channel's 100% stands for in Blink's `ColorFunction::Metadata`, NaN for a hue.
fn channel_percentages(space: ColorSpace) -> [f64; 3] {
  match space {
    ColorSpace::SrgbLegacy => [255.0; 3],
    ColorSpace::Lab => [100.0, 125.0, 125.0],
    ColorSpace::Oklab => [1.0, 0.4, 0.4],
    ColorSpace::Lch => [100.0, 150.0, f64::NAN],
    ColorSpace::Oklch => [1.0, 0.4, f64::NAN],
    ColorSpace::Hsl | ColorSpace::Hwb => [f64::NAN, 100.0, 100.0],
    _ => [1.0; 3],
  }
}

/// The index of the alpha channel among a colour function's channels.
const ALPHA_CHANNEL: usize = 3;

/// A channel of a colour function as written, Blink's `ColorFunctionParser::ChannelType` with its
/// value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum ColorChannel {
  /// `none`.
  None,
  /// A relative colour's origin channel at this index, [`ALPHA_CHANNEL`] for `alpha`.
  Keyword(usize),
  /// A number.
  Number(f64),
  /// A percentage, from 0 to 100.
  Percentage(f64),
  /// An angle, in degrees.
  Angle(f64),
  /// A math function, and the type it computes to.
  Math(MathExpr, ColorMathKind),
}

impl ColorChannel {
  /// Blink's `ColorFunctionParser::ConsumeChannel` and `ConsumeAlpha`, at `index` of a function in
  /// `space`; `relative` allows the origin's channel keywords.
  fn parse<'i>(
    input: &mut Parser<'i>,
    space: ColorSpace,
    index: usize,
    relative: bool,
  ) -> ParseResult<'i, Self> {
    input.skip_whitespace();

    let start = input.position();
    let token = input.next()?.clone();
    let value = numeric_value(input.slice_from(start));
    let is_hue = space.hue_component_index() == Some(index);

    let keywords = channel_keywords(space);

    match &token {
      Token::Ident(ident) if ident.eq_ignore_ascii_case("none") => Ok(Self::None),
      Token::Ident(ident) if relative => keywords
        .iter()
        .position(|name| ident.eq_ignore_ascii_case(name))
        .map(Self::Keyword)
        .ok_or_else(|| unexpected_token!(ColorInput, &token)),
      // Blink's `ConsumeNumber`, `ConsumePercent` and `ConsumeAngle` take a math function, and
      // `ConsumeRelativeColorChannel` one with channel keywords.
      Token::Function(name) if is_math_function(name) => {
        let (expr, kind) = parse_color_math(name, input, if relative { &keywords } else { &[] })?;
        let expected = if is_hue {
          matches!(kind, ColorMathKind::Number | ColorMathKind::Angle)
        } else {
          matches!(kind, ColorMathKind::Number | ColorMathKind::Percent)
        };

        if expected {
          Ok(Self::Math(expr, kind))
        } else {
          Err(unexpected_token!(ColorInput, &token))
        }
      }
      Token::Number { .. } => Ok(Self::Number(value)),
      Token::Percentage { .. } if !is_hue => Ok(Self::Percentage(value)),
      Token::Dimension { unit, .. } if is_hue => {
        Ok(Self::Angle(match_ignore_ascii_case! { unit.as_ref(),
          "deg" => value,
          "grad" => value * (360.0 / 400.0),
          "turn" => value * 360.0,
          "rad" => value.to_degrees(),
          _ => return Err(unexpected_token!(ColorInput, &token)),
        }))
      }
      _ => Err(unexpected_token!(ColorInput, &token)),
    }
  }

  /// Blink's `ChannelIsResolvable`: whether an absolute colour resolves the channel while it
  /// parses, which a math function does only alone and in a legacy space.
  fn is_resolvable(self, space: ColorSpace) -> bool {
    match self {
      Self::Math(expr, _) => expr.is_literal() && space.is_legacy(),
      _ => true,
    }
  }

  /// Blink's `ResolveColorChannelForNumericLiteral`: the channel at `index` in `space` of an
  /// absolute colour that resolves while it parses.
  fn literal_value(self, space: ColorSpace, index: usize) -> Option<f64> {
    let percentage = |percent: f64| clamp_double(percent) / 100.0 * percentage_base(space, index);

    match self {
      Self::None | Self::Keyword(_) => None,
      Self::Number(value) | Self::Angle(value) => Some(value),
      Self::Percentage(percent) => Some(percentage(percent)),
      Self::Math(expr, ColorMathKind::Percent) => Some(percentage(expr.compute_color_argument())),
      Self::Math(expr, _) => Some(expr.compute_color_argument()),
    }
  }

  /// Blink's `ResolveAlphaForNumericLiteral`: the alpha of an absolute colour that resolves while
  /// it parses, NaN as 0 and clamped to 0 to 1.
  fn literal_alpha(self) -> Option<f64> {
    let fraction = match self {
      Self::None | Self::Keyword(_) => return None,
      Self::Number(value) | Self::Angle(value) => clamp_double(value),
      Self::Percentage(percent) => clamp_double(percent) / 100.0,
      Self::Math(expr, ColorMathKind::Percent) => {
        clamp_double(expr.compute_color_argument()) / 100.0
      }
      Self::Math(expr, _) => clamp_double(expr.compute_color_argument()),
    };

    Some(fraction.clamp(0.0, 1.0))
  }

  /// `ResolveColorChannel` of Blink's `CSSUnresolvedColorValue`: the channel at `index` in `space`
  /// of an absolute colour that resolves once computed, where a math function's NaN becomes 0
  /// and a number's or percentage's infinity the largest double.
  fn computed_value(self, space: ColorSpace, index: usize) -> Option<f64> {
    let base = percentage_base(space, index);

    match self {
      Self::None | Self::Keyword(_) => None,
      Self::Number(value) | Self::Angle(value) => Some(value),
      Self::Percentage(percent) => Some(percent / 100.0 * base),
      Self::Math(expr, ColorMathKind::Number) => Some(clamp_double(expr.compute_color_argument())),
      Self::Math(expr, ColorMathKind::Angle) => {
        let degrees = expr.compute_color_argument();

        Some(if degrees.is_nan() { 0.0 } else { degrees })
      }
      Self::Math(expr, ColorMathKind::Percent) => {
        Some(clamp_double(clamp_double(expr.compute_color_argument()) / 100.0) * base)
      }
    }
  }

  /// Blink's `ToChannelValue` of a relative colour's channel at `index` in `space`, whose
  /// `CalculationValue` evaluates in single precision with the origin's channels as `keywords`.
  fn relative_value(
    self,
    keywords: [Option<f32>; 4],
    space: ColorSpace,
    index: usize,
  ) -> Option<f64> {
    // The metadata's NaN, which no percentage of a hue takes, clamps as the largest float.
    let base = percentage_base(space, index) as f32;
    let max = if base.is_nan() { f32::MAX } else { base };
    let value = match self {
      Self::None => return None,
      Self::Keyword(keyword) => return keywords[keyword].map(f64::from),
      Self::Math(expr, _) => match expr.channel_keyword() {
        Some(keyword) => return keywords[keyword].map(f64::from),
        None => expr.evaluate_channel(keywords, max),
      },
      Self::Number(value) | Self::Angle(value) => value as f32,
      Self::Percentage(percent) => percent as f32 / 100.0 * max,
    };

    Some(f64::from(value))
  }

  /// Whether the channel is a number, as Blink's `ChannelType::kNumber` of a non-relative colour.
  fn is_number(self) -> bool {
    matches!(
      self,
      Self::Number(_) | Self::Math(_, ColorMathKind::Number | ColorMathKind::Angle)
    )
  }

  /// Whether the channel is a percentage, as Blink's `ChannelType::kPercentage`.
  fn is_percentage(self) -> bool {
    matches!(
      self,
      Self::Percentage(_) | Self::Math(_, ColorMathKind::Percent)
    )
  }

  fn to_css<W: fmt::Write>(self, dest: &mut W, space: ColorSpace) -> fmt::Result {
    match self {
      Self::None => dest.write_str("none"),
      Self::Keyword(keyword) => dest.write_str(channel_keywords(space)[keyword]),
      // Blink's `CSSMathFunctionValue::CustomCSSText` keeps the `calc()` of a lone value.
      Self::Math(expr, _) if expr.is_literal() || expr.channel_keyword().is_some() => {
        dest.write_str("calc(")?;
        expr.to_css(dest)?;
        dest.write_char(')')
      }
      Self::Math(expr, _) => expr.to_css(dest),
      Self::Number(value) => write!(dest, "{}", NumericLiteral::new(value, "")),
      Self::Percentage(value) => write!(dest, "{}", NumericLiteral::new(value, "%")),
      Self::Angle(value) => write!(dest, "{}", NumericLiteral::new(value, "deg")),
    }
  }
}

/// The number a percentage of the channel at `index` in `space` takes 100% as: the metadata's
/// for a colour channel, and 1 for alpha.
fn percentage_base(space: ColorSpace, index: usize) -> f64 {
  if index == ALPHA_CHANNEL {
    1.0
  } else {
    channel_percentages(space)[index]
  }
}

/// `CSSValueClampingUtils::ClampAngle`: NaN as 0, and an angle past the largest multiple of 360
/// degrees a double holds exactly as that multiple.
fn clamp_angle(degrees: f64) -> f64 {
  const APPROX_DOUBLE_INFINITY_ANGLE: f64 = 2_867_080_569_122_160.0;

  if degrees.is_nan() {
    0.0
  } else {
    degrees.clamp(-APPROX_DOUBLE_INFINITY_ANGLE, APPROX_DOUBLE_INFINITY_ANGLE)
  }
}

/// Blink's `ColorFunctionParser::MakePerColorSpaceAdjustments`: wraps the hue, clamps legacy
/// channels, and scales HSL and HWB percentages to fractions.
fn make_per_color_space_adjustments(
  is_relative_color: bool,
  is_legacy_syntax: bool,
  space: ColorSpace,
  channels: &mut [Option<f64>; 3],
  alpha: &mut Option<f64>,
) {
  if let Some(hue) = space
    .hue_component_index()
    .and_then(|index| channels[index].as_mut())
  {
    if !hue.is_finite() {
      *hue = 0.0;
    }

    *hue = ((*hue % 360.0) + 360.0) % 360.0;
  }

  if space == ColorSpace::SrgbLegacy {
    for channel in channels.iter_mut().flatten() {
      if !channel.is_finite() {
        *channel = if *channel > 0.0 { 255.0 } else { 0.0 };
      } else if !is_relative_color {
        *channel = channel.clamp(0.0, 255.0);
      }
    }

    // https://crbug.com/1399566
    if is_legacy_syntax && let Some(alpha) = alpha {
      *alpha = (*alpha * 255.0).round() / 255.0;
    }
  }

  if matches!(space, ColorSpace::Hsl | ColorSpace::Hwb) {
    for channel in channels[1..].iter_mut().flatten() {
      let value = *channel / 100.0;

      *channel = if is_legacy_syntax {
        value.clamp(0.0, 1.0)
      } else if !is_relative_color {
        value.max(0.0)
      } else {
        value
      };
    }
  }
}

/// The colour of `space` from resolved channels, as Blink's `Color::FromColorSpace` takes them.
fn from_channels(
  space: ColorSpace,
  channels: [Option<f64>; 3],
  alpha: Option<f64>,
) -> AbsoluteColor {
  AbsoluteColor::from_color_space(
    space,
    channels.map(|channel| channel.map(|value| value as f32)),
    alpha.map(|value| value as f32),
  )
}

/// Blink's `ColorFunctionParser::ConsumeFunctionalSyntaxColor`, inside the block of the function
/// `name`.
pub(crate) fn parse_color_function<'i>(
  input: &mut Parser<'i>,
  name: &str,
) -> ParseResult<'i, ColorInput> {
  let is_color_function = name.eq_ignore_ascii_case("color");

  if !is_color_function && space_from_function_name(name).is_none() {
    return Err(input.new_error_for_next_token());
  }

  let origin = if input
    .try_parse(|input| input.expect_ident_matching("from"))
    .is_ok()
  {
    Some(ColorInput::from_css(input)?)
  } else {
    None
  };
  let space = if is_color_function {
    let token = input.next()?;
    let Token::Ident(argument) = token else {
      return Err(unexpected_token!(ColorInput, token));
    };

    space_from_argument(argument).ok_or_else(|| unexpected_token!(ColorInput, token))?
  } else {
    space_from_function_name(name).ok_or_else(|| input.new_error_for_next_token())?
  };
  let relative = origin.is_some();
  let mut channels = [ColorChannel::None; 3];
  let mut separator_is_comma = [false; 2];

  for (index, channel) in channels.iter_mut().enumerate() {
    *channel = ColorChannel::parse(input, space, index, relative)?;

    if index < 2 {
      separator_is_comma[index] = input.try_parse(Parser::expect_comma).is_ok();
    }
  }

  if separator_is_comma[0] != separator_is_comma[1] {
    return Err(input.new_error_for_next_token());
  }

  let is_legacy_syntax = separator_is_comma[0];

  if is_legacy_syntax && (relative || !matches!(space, ColorSpace::SrgbLegacy | ColorSpace::Hsl)) {
    return Err(input.new_error_for_next_token());
  }

  let has_alpha = if is_legacy_syntax {
    input.try_parse(Parser::expect_comma).is_ok()
  } else {
    input.try_parse(|input| input.expect_delim('/')).is_ok()
  };
  let alpha = if has_alpha {
    Some(ColorChannel::parse(input, space, ALPHA_CHANNEL, relative)?)
  } else {
    None
  };

  input.expect_exhausted()?;

  if is_legacy_syntax {
    validate_legacy_channels(input, space, channels, alpha)?;
  }

  if let Some(origin_color) = origin {
    return Ok(ColorInput::RelativeColor(Arc::new(RelativeColorValue {
      origin_color,
      color_space: space,
      channels,
      alpha,
    })));
  }

  let resolvable = channels
    .iter()
    .chain(&alpha)
    .all(|channel| channel.is_resolvable(space));

  if !resolvable {
    return Ok(ColorInput::Value(resolve_unresolved(
      space, channels, alpha,
    )));
  }

  let mut resolved = from_fn(|index| channels[index].literal_value(space, index));
  let mut resolved_alpha = match alpha {
    None => Some(1.0),
    Some(alpha) => alpha.literal_alpha(),
  };

  make_per_color_space_adjustments(
    false,
    is_legacy_syntax,
    space,
    &mut resolved,
    &mut resolved_alpha,
  );

  Ok(ColorInput::Value(from_channels(
    space,
    resolved,
    resolved_alpha,
  )))
}

/// Blink's `CSSUnresolvedColorValue::Resolve`, for an absolute colour whose math functions
/// resolve once computed: the hue clamps as an angle, and the legacy syntax's adjustments do not
/// apply.
fn resolve_unresolved(
  space: ColorSpace,
  channels: [ColorChannel; 3],
  alpha: Option<ColorChannel>,
) -> AbsoluteColor {
  let mut resolved = from_fn(|index| channels[index].computed_value(space, index));
  let mut resolved_alpha = match alpha {
    None => Some(1.0),
    Some(alpha) => alpha
      .computed_value(space, ALPHA_CHANNEL)
      .map(|alpha| alpha.clamp(0.0, 1.0)),
  };

  if let Some(hue) = space
    .hue_component_index()
    .and_then(|index| resolved[index].as_mut())
  {
    *hue = clamp_angle(*hue);
  }

  make_per_color_space_adjustments(false, false, space, &mut resolved, &mut resolved_alpha);

  from_channels(space, resolved, resolved_alpha)
}

/// The checks Blink's `ConsumeFunctionalSyntaxColor` makes of the comma-separated syntax: no
/// `none`, `rgb()` channels all numbers or all percentages, and `hsl()` percentages for S and L.
fn validate_legacy_channels<'i>(
  input: &mut Parser<'i>,
  space: ColorSpace,
  channels: [ColorChannel; 3],
  alpha: Option<ColorChannel>,
) -> ParseResult<'i, ()> {
  let has_none = channels.contains(&ColorChannel::None) || alpha == Some(ColorChannel::None);
  let valid = !has_none
    && if space == ColorSpace::SrgbLegacy {
      channels.iter().all(|channel| channel.is_number())
        || channels.iter().all(|channel| channel.is_percentage())
    } else {
      channels[1..].iter().all(|channel| !channel.is_number())
    };

  if valid {
    Ok(())
  } else {
    Err(input.new_error_for_next_token())
  }
}

/// Blink's `CSSRelativeColorValue`, and once computed, its `StyleColor::UnresolvedRelativeColor`.
#[derive(Debug, Clone, PartialEq)]
pub struct RelativeColorValue {
  origin_color: ColorInput,
  color_space: ColorSpace,
  channels: [ColorChannel; 3],
  alpha: Option<ColorChannel>,
}

impl RelativeColorValue {
  /// Blink's `ResolveColorValueImpl` for a `CSSRelativeColorValue`.
  pub(crate) fn resolve_color_value(&self, color_scheme: ColorScheme) -> ColorInput {
    let relative_color = Self {
      origin_color: self.origin_color.resolve_color_value_impl(color_scheme),
      ..self.clone()
    };

    // https://drafts.csswg.org/css-color-5/#resolving-rcs
    match relative_color.origin_color {
      ColorInput::Value(origin) => ColorInput::Value(relative_color.resolve_from(origin)),
      _ => ColorInput::RelativeColor(Arc::new(relative_color)),
    }
  }

  /// Blink's `StyleColor::UnresolvedRelativeColor::Resolve`.
  pub(crate) fn resolve(&self, current_color: AbsoluteColor) -> AbsoluteColor {
    self.resolve_from(self.origin_color.resolve(current_color))
  }

  /// The relative colour of the resolved `origin`.
  fn resolve_from(&self, mut origin: AbsoluteColor) -> AbsoluteColor {
    let space = self.color_space;

    origin.convert_for_interpolation(space);

    let mut keywords = origin.components();

    // Blink holds HSL and HWB percentages as fractions, and the channels read them as percentages.
    if matches!(space, ColorSpace::Hsl | ColorSpace::Hwb) {
      for value in keywords[1..3].iter_mut().flatten() {
        *value *= 100.0;
      }
    }

    let mut channels = from_fn(|index| self.channels[index].relative_value(keywords, space, index));
    let mut alpha = self
      .alpha
      .unwrap_or(ColorChannel::Keyword(ALPHA_CHANNEL))
      .relative_value(keywords, space, ALPHA_CHANNEL);

    make_per_color_space_adjustments(true, false, space, &mut channels, &mut alpha);

    from_channels(space, channels, alpha)
  }
}

impl ToCss for RelativeColorValue {
  /// Blink's `CSSRelativeColorValue::CustomCSSText`.
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    let space = self.color_space;
    let is_color_function = space.is_predefined();

    if is_color_function {
      dest.write_str("color(from ")?;
    } else {
      write!(dest, "{}(from ", space.name())?;
    }

    self.origin_color.to_css(dest)?;

    if is_color_function {
      write!(dest, " {}", space.name())?;
    }

    for channel in self.channels {
      dest.write_char(' ')?;
      channel.to_css(dest, space)?;
    }

    if let Some(alpha) = self.alpha {
      dest.write_str(" / ")?;
      alpha.to_css(dest, space)?;
    }

    dest.write_char(')')
  }
}
