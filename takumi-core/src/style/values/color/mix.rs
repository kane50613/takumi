use std::{fmt, sync::Arc};

use cssparser::{Parser, Token};

use super::{AbsoluteColor, ColorInput, ColorInterpolationMethod};
use crate::{
  style::{
    ComputedValue, FromCss, Holds, MathExpr, ParseResult, ToCss, ValueParser, unexpected_token,
    values::{
      math_expression::{ColorMathKind, MathFunction, numeric_value, parse_color_math},
      number::NumericLiteral,
    },
  },
  viewport::ColorScheme,
};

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
  /// The bytes its colours have of their own.
  pub(super) fn list_bytes(&self, held: &mut Holds) -> usize {
    self.color1.list_bytes(held) + self.color2.list_bytes(held)
  }

  /// Blink's `CSSColorMixValue::NormalizeMixPercentages`: each colour's share, and the alpha
  /// multiplier.
  fn normalize_percentages(&self) -> ([f64; 2], f32) {
    // Blink's `ResolvePercentage`, which clamps what a math function computes to.
    let percentages = [&self.percentage1, &self.percentage2].map(|percentage| {
      percentage
        .as_ref()
        .map(|percentage| percentage.value().clamp(0.0, 100.0) / 100.0)
    });
    let (shares, total) = shares(percentages, 1.0);
    let divisor = total.max(1.0);

    (shares.map(|share| share / divisor), total.min(1.0) as f32)
  }

  /// Blink's `ResolveColorValueImpl` for a `CSSColorMixValue`.
  pub(super) fn resolve_color_value(&self, color_scheme: ColorScheme) -> ColorInput {
    let color1 = self.color1.resolve_color_value_impl(color_scheme);
    let color2 = self.color2.resolve_color_value_impl(color_scheme);

    match (color1, color2) {
      (ColorInput::Value(first), ColorInput::Value(second)) => {
        ColorInput::Value(self.mix([first, second]))
      }
      (color1, color2) => ColorInput::ColorMix(Arc::new(Self {
        color1,
        color2,
        percentage1: self.percentage1.clone(),
        percentage2: self.percentage2.clone(),
        interpolation: self.interpolation,
      })),
    }
  }

  /// Blink's `StyleColor::UnresolvedColorMix::Resolve`.
  pub(super) fn resolve(&self, current_color: AbsoluteColor) -> AbsoluteColor {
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

/// A missing percentage fills the gap. Its total is exactly `whole`, since summing the
/// two shares can round down and make a fully opaque colour translucent.
fn shares(percentages: [Option<f64>; 2], whole: f64) -> ([f64; 2], f64) {
  match percentages {
    [Some(a), Some(b)] => ([a, b], a + b),
    [Some(a), None] => ([a, whole - a], whole),
    [None, Some(b)] => ([whole - b, b], whole),
    [None, None] => ([whole / 2.0; 2], whole),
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

  match input.next()? {
    Token::Percentage { .. } => {}
    Token::Function(name) if let Some(function) = MathFunction::from_name(name) => {
      let (expr, kind) = parse_color_math(function, input, &[])?;

      if kind != ColorMathKind::Percent {
        return Err(input.new_error_for_next_token());
      }

      return Ok(MixPercentage::Math(expr));
    }
    token => return Err(unexpected_token!(ColorInput, token)),
  }

  let percent = numeric_value(input.slice_from(start));

  if (0.0..=100.0).contains(&percent) {
    Ok(MixPercentage::Literal(percent))
  } else {
    Err(input.new_error_for_next_token())
  }
}

impl<'i> FromCss<'i> for ColorMixValue {
  /// Blink's `ConsumeColorMixFunction`, inside the function's block.
  fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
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
    dest.write_str("color-mix(")?;

    if self.interpolation != ColorInterpolationMethod::default() {
      self.interpolation.to_css(dest)?;
      dest.write_str(", ")?;
    }

    let specified = [self.percentage1.as_ref(), self.percentage2.as_ref()];
    // Blink's `PercentageValuesForSerialization` keeps a math function as specified.
    let literals;
    let percentages = if specified
      .iter()
      .any(|p| matches!(p, Some(MixPercentage::Math(_))))
    {
      specified
    } else {
      let (values, _) = shares(specified.map(|p| p.map(MixPercentage::value)), 100.0);
      literals = values.map(MixPercentage::Literal);
      if values == [50.0; 2] {
        [None; 2]
      } else {
        literals.each_ref().map(Some)
      }
    };

    self.color1.to_css(dest)?;
    write_percentage(dest, percentages[0])?;
    dest.write_str(", ")?;
    self.color2.to_css(dest)?;
    write_percentage(dest, percentages[1])?;
    dest.write_str(")")
  }
}

fn write_percentage(dest: &mut impl fmt::Write, percentage: Option<&MixPercentage>) -> fmt::Result {
  if let Some(percentage) = percentage {
    dest.write_char(' ')?;
    percentage.to_css(dest)?;
  }
  Ok(())
}
