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
  style::{ColorInput, FromCss, ParseResult, ToCss, significant, unexpected_token},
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

/// The channel names of Blink's `ColorFunction::Metadata`.
fn channel_names(space: ColorSpace) -> [&'static str; 3] {
  match space {
    ColorSpace::XyzD50 | ColorSpace::XyzD65 => ["x", "y", "z"],
    ColorSpace::Lab | ColorSpace::Oklab => ["l", "a", "b"],
    ColorSpace::Lch | ColorSpace::Oklch => ["l", "c", "h"],
    ColorSpace::Hsl => ["h", "s", "l"],
    ColorSpace::Hwb => ["h", "w", "b"],
    _ => ["r", "g", "b"],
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

    match &token {
      Token::Ident(ident) if ident.eq_ignore_ascii_case("none") => Ok(Self::None),
      Token::Ident(ident) if relative => {
        if ident.eq_ignore_ascii_case("alpha") {
          return Ok(Self::Keyword(ALPHA_CHANNEL));
        }

        channel_names(space)
          .iter()
          .position(|name| ident.eq_ignore_ascii_case(name))
          .map(Self::Keyword)
          .ok_or_else(|| unexpected_token!(ColorInput, &token))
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

  /// Blink's `ResolveColorChannelForNumericLiteral` and `ToChannelValue`: the channel at `index`
  /// in `space`, with a relative colour's origin channels as `keyword_values`.
  fn value(self, keyword_values: [Option<f64>; 4], space: ColorSpace, index: usize) -> Option<f64> {
    match self {
      Self::None => None,
      Self::Keyword(keyword) => keyword_values[keyword],
      Self::Number(value) | Self::Angle(value) => Some(value),
      Self::Percentage(percent) if index == ALPHA_CHANNEL => Some(percent / 100.0),
      Self::Percentage(percent) => Some(percent / 100.0 * channel_percentages(space)[index]),
    }
  }

  fn to_css<W: fmt::Write>(self, dest: &mut W, space: ColorSpace) -> fmt::Result {
    match self {
      Self::None => dest.write_str("none"),
      Self::Keyword(ALPHA_CHANNEL) => dest.write_str("alpha"),
      Self::Keyword(keyword) => dest.write_str(channel_names(space)[keyword]),
      Self::Number(value) => write!(dest, "{}", significant(value as f32)),
      Self::Percentage(percent) => write!(dest, "{}%", significant(percent as f32)),
      Self::Angle(degrees) => write!(dest, "{}deg", significant(degrees as f32)),
    }
  }
}

/// The number a numeric token's `text` starts with, at the double precision Blink's tokenizer
/// reads it at.
/// <https://drafts.csswg.org/css-syntax-3/#consume-number>
fn numeric_value(text: &str) -> f64 {
  let bytes = text.as_bytes();
  let digits_from = |start: usize| {
    start
      + bytes[start..]
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count()
  };
  let mut end = digits_from(usize::from(matches!(bytes.first(), Some(b'+' | b'-'))));

  if bytes.get(end) == Some(&b'.') && bytes.get(end + 1).is_some_and(u8::is_ascii_digit) {
    end = digits_from(end + 1);
  }

  if matches!(bytes.get(end), Some(b'e' | b'E')) {
    let exponent = end + 1 + usize::from(matches!(bytes.get(end + 1), Some(b'+' | b'-')));

    if bytes.get(exponent).is_some_and(u8::is_ascii_digit) {
      end = digits_from(exponent);
    }
  }

  text[..end].parse().unwrap_or(f64::NAN)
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

  let mut resolved = from_fn(|index| channels[index].value([None; 4], space, index));
  let mut resolved_alpha = match alpha {
    None => Some(1.0),
    Some(alpha) => alpha
      .value([None; 4], space, ALPHA_CHANNEL)
      .map(|alpha| alpha.clamp(0.0, 1.0)),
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
      channels
        .iter()
        .all(|channel| matches!(channel, ColorChannel::Number(_)))
        || channels
          .iter()
          .all(|channel| matches!(channel, ColorChannel::Percentage(_)))
    } else {
      channels[1..]
        .iter()
        .all(|channel| !matches!(channel, ColorChannel::Number(_)))
    };

  if valid {
    Ok(())
  } else {
    Err(input.new_error_for_next_token())
  }
}

/// Blink's `CSSRelativeColorValue`, and once computed, its `StyleColor::UnresolvedRelativeColor`.
// `calc()` expressions in channels are not yet supported.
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
      origin_color: self.origin_color.resolve_color_value(color_scheme),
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

    let mut keyword_values = origin
      .components()
      .map(|component| component.map(f64::from));

    // Blink holds HSL and HWB percentages as fractions, and the channels read them as percentages.
    if matches!(space, ColorSpace::Hsl | ColorSpace::Hwb) {
      for value in keyword_values[1..3].iter_mut().flatten() {
        *value = f64::from(*value as f32 * 100.0);
      }
    }

    let mut channels = from_fn(|index| self.channels[index].value(keyword_values, space, index));
    let mut alpha = self
      .alpha
      .unwrap_or(ColorChannel::Keyword(ALPHA_CHANNEL))
      .value(keyword_values, space, ALPHA_CHANNEL);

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
