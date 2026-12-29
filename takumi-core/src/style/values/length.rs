use std::{fmt, ops::Neg};

pub(crate) use crate::units::{
  ONE_CM_IN_PX, ONE_IN_PX, ONE_MM_IN_PX, ONE_PC_IN_PX, ONE_PT_IN_PX, ONE_Q_IN_PX,
};
use crate::{
  layout::layout_style::LayoutLength,
  layout_unit::LayoutUnit,
  style::{
    AbsoluteColor, AspectRatio, CalculationValue, ComputedValue, FromCss, FromCssStr, MathExpr,
    ParseMode, ParseResult, SizingContext, ToCss, ValueError, discrete, is_math_function, lerp,
    parse_length,
    tw::{Namespace, TW_VAR_SPACING, TailwindPropertyParser},
    unexpected_token,
    values::{
      calculation::{CalculationNode, PixelsAndPercent},
      math_expression::{Operator, Unit, ValueRange},
      number::NumericLiteral,
    },
  },
};
use cssparser::{Parser, Token, match_ignore_ascii_case};

const SAFE_INT_MIN_PX: f32 = i32::MIN as f32;
const SAFE_INT_MAX_PX: f32 = i32::MAX as f32;

/// CSS Values 4 [snap a length as a border width]: a whole number of device
/// pixels stays put, anything thinner rounds away from zero to one, and the
/// rest rounds toward zero.
///
/// [snap a length as a border width]: https://drafts.csswg.org/css-values-4/#snap-a-length-as-a-border-width
fn snap_as_border_width(device_px: f32) -> f32 {
  let truncated = device_px.trunc();

  if truncated == 0.0 && device_px != 0.0 {
    return device_px.signum();
  }

  truncated
}

fn clamp_px_for_integer_cast(value: f32) -> f32 {
  if value.is_nan() {
    return 0.0;
  }

  if value.is_infinite() {
    return if value.is_sign_positive() {
      SAFE_INT_MAX_PX
    } else {
      SAFE_INT_MIN_PX
    };
  }

  value.clamp(SAFE_INT_MIN_PX, SAFE_INT_MAX_PX)
}

/// Represents a value that can be a specific length, percentage, or automatic.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub enum Length {
  /// Automatic sizing based on content
  #[default]
  Auto,
  /// Percentage value relative to parent container (0-100)
  Percentage(f32),
  /// Rem value relative to the root font size
  Rem(f32),
  /// Em value relative to the font size
  Em(f32),
  /// Lh value relative to the element's computed line-height
  Lh(f32),
  /// Rlh value relative to the root element's computed line-height
  Rlh(f32),
  /// Ch value relative to the advance of the element's `0` glyph
  Ch(f32),
  /// Ex value relative to the x-height of the element's font
  Ex(f32),
  /// Cap value relative to the cap height of the element's font
  Cap(f32),
  /// Rcap value relative to the cap height of the root element's font
  Rcap(f32),
  /// Vh value relative to the viewport height (0-100)
  Vh(f32),
  /// Vw value relative to the viewport width (0-100)
  Vw(f32),
  /// Cqh value relative to the query container height (0-100)
  CqH(f32),
  /// Cqw value relative to the query container width (0-100)
  CqW(f32),
  /// Cqmin value relative to the query container smaller dimension (0-100)
  CqMin(f32),
  /// Cqmax value relative to the query container larger dimension (0-100)
  CqMax(f32),
  /// Vmin value relative to the smaller viewport dimension (0-100)
  VMin(f32),
  /// Vmax value relative to the larger viewport dimension (0-100)
  VMax(f32),
  /// Vi value relative to the viewport's inline size (0-100)
  Vi(f32),
  /// Vb value relative to the viewport's block size (0-100)
  Vb(f32),
  /// Svw value relative to the small viewport's width (0-100)
  Svw(f32),
  /// Svh value relative to the small viewport's height (0-100)
  Svh(f32),
  /// Svi value relative to the small viewport's inline size (0-100)
  Svi(f32),
  /// Svb value relative to the small viewport's block size (0-100)
  Svb(f32),
  /// Svmin value relative to the small viewport's smaller dimension (0-100)
  SvMin(f32),
  /// Svmax value relative to the small viewport's larger dimension (0-100)
  SvMax(f32),
  /// Lvw value relative to the large viewport's width (0-100)
  Lvw(f32),
  /// Lvh value relative to the large viewport's height (0-100)
  Lvh(f32),
  /// Lvi value relative to the large viewport's inline size (0-100)
  Lvi(f32),
  /// Lvb value relative to the large viewport's block size (0-100)
  Lvb(f32),
  /// Lvmin value relative to the large viewport's smaller dimension (0-100)
  LvMin(f32),
  /// Lvmax value relative to the large viewport's larger dimension (0-100)
  LvMax(f32),
  /// Dvw value relative to the dynamic viewport's width (0-100)
  Dvw(f32),
  /// Dvh value relative to the dynamic viewport's height (0-100)
  Dvh(f32),
  /// Dvi value relative to the dynamic viewport's inline size (0-100)
  Dvi(f32),
  /// Dvb value relative to the dynamic viewport's block size (0-100)
  Dvb(f32),
  /// Dvmin value relative to the dynamic viewport's smaller dimension (0-100)
  DvMin(f32),
  /// Dvmax value relative to the dynamic viewport's larger dimension (0-100)
  DvMax(f32),
  /// Cqi value relative to the query container's inline size (0-100)
  CqI(f32),
  /// Cqb value relative to the query container's block size (0-100)
  CqB(f32),
  /// Centimeter value
  Cm(f32),
  /// Millimeter value
  Mm(f32),
  /// Inch value
  In(f32),
  /// Quarter value
  Q(f32),
  /// Point value
  Pt(f32),
  /// Picas value
  Pc(f32),
  /// Specific pixel value
  Px(f32),
  /// A specified math function, such as `calc(10px + 2em)`
  Math(MathExpr),
  /// A computed math function that needs the percentage basis to resolve, such as
  /// `calc(10% + 20px)`, in CSS px
  Calculated(CalculationValue),
}

impl Length {
  /// A length in Blink's `kNonNegative` range, as `ConsumeLengthOrPercent` consumes it.
  pub(crate) fn from_css_non_negative<'i>(
    input: &mut Parser<'i>,
    mode: ParseMode,
  ) -> ParseResult<'i, Self> {
    Self::from_css_in(input, mode)?
      .non_negative()
      .ok_or_else(|| ValueError::invalid("a negative length is invalid here"))
  }

  /// Blink's `Length::IsZero`: a zero that no math function computes.
  pub(crate) fn is_zero(&self) -> bool {
    self.literal().is_some_and(|(value, _)| value == 0.0)
  }

  /// Construct a length from a Tailwind spacing-scale multiplier.
  #[inline]
  pub(crate) fn from_spacing(units: f32) -> Self {
    Length::Rem(units * TW_VAR_SPACING)
  }
}

impl Length {
  /// Tailwind's default `--container-*` width `token` names, which `max-w-*` and the `@` container
  /// variants read.
  pub(crate) fn container_width(token: &str) -> Option<Self> {
    match token {
      "3xs" => Some(Length::Rem(16.0)),
      "2xs" => Some(Length::Rem(18.0)),
      "xs" => Some(Length::Rem(20.0)),
      "sm" => Some(Length::Rem(24.0)),
      "md" => Some(Length::Rem(28.0)),
      "lg" => Some(Length::Rem(32.0)),
      "xl" => Some(Length::Rem(36.0)),
      "2xl" => Some(Length::Rem(42.0)),
      "3xl" => Some(Length::Rem(48.0)),
      "4xl" => Some(Length::Rem(56.0)),
      "5xl" => Some(Length::Rem(64.0)),
      "6xl" => Some(Length::Rem(72.0)),
      "7xl" => Some(Length::Rem(80.0)),
      _ => None,
    }
  }
}

impl TailwindPropertyParser for Length {
  const NAMESPACES: &'static [Namespace] = &[Namespace::Spacing];

  fn parse_tw(token: &str) -> Option<Self> {
    if let Ok(value) = token.parse::<f32>() {
      return Some(Length::from_spacing(value));
    }

    match AspectRatio::from_css_str(token) {
      Ok(AspectRatio::Ratio(ratio)) => return Some(Length::Percentage(ratio * 100.0)),
      Ok(AspectRatio::Auto) => return Some(Length::Auto),
      _ => {}
    }

    if let Some(width) = Self::container_width(token) {
      return Some(width);
    }

    match_ignore_ascii_case! {token,
      "auto" => Some(Length::Auto),
      "dvw" => Some(Length::Dvw(100.0)),
      "svw" => Some(Length::Svw(100.0)),
      "lvw" => Some(Length::Lvw(100.0)),
      "cqw" => Some(Length::CqW(100.0)),
      "cqi" => Some(Length::CqI(100.0)),
      "vi" => Some(Length::Vi(100.0)),
      "dvh" => Some(Length::Dvh(100.0)),
      "svh" => Some(Length::Svh(100.0)),
      "lvh" => Some(Length::Lvh(100.0)),
      "cqh" => Some(Length::CqH(100.0)),
      "cqb" => Some(Length::CqB(100.0)),
      "vb" => Some(Length::Vb(100.0)),
      "vmin" => Some(Length::VMin(100.0)),
      "cqmin" => Some(Length::CqMin(100.0)),
      "vmax" => Some(Length::VMax(100.0)),
      "cqmax" => Some(Length::CqMax(100.0)),
      "px" => Some(Length::Px(1.0)),
      "full" => Some(Length::Percentage(100.0)),
      _ => None,
    }
  }
}

impl ToCss for Length {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    match self {
      Self::Auto => dest.write_str("auto"),
      Self::Math(expr) => expr.to_css(dest),
      // Blink's `CSSPrimitiveValue::CreateFromLength` writes a calculation without px as its
      // percentage.
      Self::Calculated(value) => match value.pixels_and_percent() {
        Some(value) if value.pixels == 0.0 => {
          write!(
            dest,
            "{}",
            NumericLiteral::new(f64::from(value.percent), "%")
          )
        }
        _ => value.to_css(dest),
      },
      length => match length.literal() {
        Some((value, unit)) => write!(
          dest,
          "{}",
          NumericLiteral::new(f64::from(value), unit.name())
        ),
        None => Ok(()),
      },
    }
  }
}

impl Neg for Length {
  type Output = Self;

  fn neg(self) -> Self::Output {
    self.negative()
  }
}

impl Length {
  /// The value and unit of a length of one unit, Blink's `CSSNumericLiteralValue`.
  pub(crate) fn literal(&self) -> Option<(f32, Unit)> {
    Some(match *self {
      Self::Percentage(value) => (value, Unit::Percent),
      Self::Px(value) => (value, Unit::Px),
      Self::Rem(value) => (value, Unit::Rem),
      Self::Em(value) => (value, Unit::Em),
      Self::Lh(value) => (value, Unit::Lh),
      Self::Rlh(value) => (value, Unit::Rlh),
      Self::Ch(value) => (value, Unit::Ch),
      Self::Ex(value) => (value, Unit::Ex),
      Self::Cap(value) => (value, Unit::Cap),
      Self::Rcap(value) => (value, Unit::Rcap),
      Self::Vh(value) => (value, Unit::Vh),
      Self::Vw(value) => (value, Unit::Vw),
      Self::CqH(value) => (value, Unit::Cqh),
      Self::CqW(value) => (value, Unit::Cqw),
      Self::CqMin(value) => (value, Unit::Cqmin),
      Self::CqMax(value) => (value, Unit::Cqmax),
      Self::VMin(value) => (value, Unit::Vmin),
      Self::VMax(value) => (value, Unit::Vmax),
      Self::Vi(value) => (value, Unit::Vi),
      Self::Vb(value) => (value, Unit::Vb),
      Self::Svw(value) => (value, Unit::Svw),
      Self::Svh(value) => (value, Unit::Svh),
      Self::Svi(value) => (value, Unit::Svi),
      Self::Svb(value) => (value, Unit::Svb),
      Self::SvMin(value) => (value, Unit::Svmin),
      Self::SvMax(value) => (value, Unit::Svmax),
      Self::Lvw(value) => (value, Unit::Lvw),
      Self::Lvh(value) => (value, Unit::Lvh),
      Self::Lvi(value) => (value, Unit::Lvi),
      Self::Lvb(value) => (value, Unit::Lvb),
      Self::LvMin(value) => (value, Unit::Lvmin),
      Self::LvMax(value) => (value, Unit::Lvmax),
      Self::Dvw(value) => (value, Unit::Dvw),
      Self::Dvh(value) => (value, Unit::Dvh),
      Self::Dvi(value) => (value, Unit::Dvi),
      Self::Dvb(value) => (value, Unit::Dvb),
      Self::DvMin(value) => (value, Unit::Dvmin),
      Self::DvMax(value) => (value, Unit::Dvmax),
      Self::CqI(value) => (value, Unit::Cqi),
      Self::CqB(value) => (value, Unit::Cqb),
      Self::Cm(value) => (value, Unit::Cm),
      Self::Mm(value) => (value, Unit::Mm),
      Self::In(value) => (value, Unit::In),
      Self::Q(value) => (value, Unit::Q),
      Self::Pt(value) => (value, Unit::Pt),
      Self::Pc(value) => (value, Unit::Pc),
      Self::Auto | Self::Math(_) | Self::Calculated(_) => return None,
    })
  }

  /// The length of `value` of `unit`, the inverse of [`Self::literal`], or `None` for a unit that
  /// is not a length or percentage.
  fn from_literal(value: f32, unit: Unit) -> Option<Self> {
    Some(match unit {
      Unit::Percent => Self::Percentage(value),
      Unit::Px => Self::Px(value),
      Unit::Cm => Self::Cm(value),
      Unit::Mm => Self::Mm(value),
      Unit::Q => Self::Q(value),
      Unit::In => Self::In(value),
      Unit::Pt => Self::Pt(value),
      Unit::Pc => Self::Pc(value),
      Unit::Em => Self::Em(value),
      Unit::Rem => Self::Rem(value),
      Unit::Ex => Self::Ex(value),
      Unit::Cap => Self::Cap(value),
      Unit::Rcap => Self::Rcap(value),
      Unit::Ch => Self::Ch(value),
      Unit::Lh => Self::Lh(value),
      Unit::Rlh => Self::Rlh(value),
      Unit::Vw => Self::Vw(value),
      Unit::Vh => Self::Vh(value),
      Unit::Vmin => Self::VMin(value),
      Unit::Vmax => Self::VMax(value),
      Unit::Cqw => Self::CqW(value),
      Unit::Cqh => Self::CqH(value),
      Unit::Vi => Self::Vi(value),
      Unit::Vb => Self::Vb(value),
      Unit::Svw => Self::Svw(value),
      Unit::Svh => Self::Svh(value),
      Unit::Svi => Self::Svi(value),
      Unit::Svb => Self::Svb(value),
      Unit::Svmin => Self::SvMin(value),
      Unit::Svmax => Self::SvMax(value),
      Unit::Lvw => Self::Lvw(value),
      Unit::Lvh => Self::Lvh(value),
      Unit::Lvi => Self::Lvi(value),
      Unit::Lvb => Self::Lvb(value),
      Unit::Lvmin => Self::LvMin(value),
      Unit::Lvmax => Self::LvMax(value),
      Unit::Dvw => Self::Dvw(value),
      Unit::Dvh => Self::Dvh(value),
      Unit::Dvi => Self::Dvi(value),
      Unit::Dvb => Self::Dvb(value),
      Unit::Dvmin => Self::DvMin(value),
      Unit::Dvmax => Self::DvMax(value),
      Unit::Cqi => Self::CqI(value),
      Unit::Cqb => Self::CqB(value),
      Unit::Cqmin => Self::CqMin(value),
      Unit::Cqmax => Self::CqMax(value),
      Unit::Number
      | Unit::Integer
      | Unit::Deg
      | Unit::Rad
      | Unit::Grad
      | Unit::Turn
      | Unit::S
      | Unit::Ms
      | Unit::Hz
      | Unit::Khz
      | Unit::Dppx
      | Unit::X
      | Unit::Dpi
      | Unit::Dpcm => return None,
    })
  }
}

impl Length {
  /// Whether the length refers to a percentage, which Blink's `Length::IsFixed` rules out.
  pub(crate) fn has_percentage(&self) -> bool {
    match self {
      Self::Percentage(_) => true,
      Self::Calculated(value) => value.has_percent(),
      Self::Math(expr) => expr.has_percent(),
      _ => false,
    }
  }

  /// Whether the length can come to other than zero, as any percentage but `0%` can.
  pub(crate) fn may_be_nonzero(&self, sizing: &SizingContext) -> bool {
    match self {
      Self::Percentage(value) => *value != 0.0,
      length => length.has_percentage() || length.to_px(sizing, 0.0) != 0.0,
    }
  }

  /// Returns a zero pixel length unit.
  pub const fn zero() -> Self {
    Self::Px(0.0)
  }

  /// Returns a negative length unit.
  pub fn negative(self) -> Self {
    match self {
      Length::Auto => Length::Auto,
      Length::Calculated(value) => Length::Calculated(value.negate()),
      Length::Math(expr) => expr.negate(),
      length => length
        .literal()
        .and_then(|(value, unit)| Self::from_literal(-value, unit))
        .unwrap_or(length),
    }
  }
}

impl From<f32> for Length {
  fn from(value: f32) -> Self {
    Self::Px(value)
  }
}

impl<'i> FromCss<'i> for Length {
  fn from_css_in(input: &mut Parser<'i>, mode: ParseMode) -> ParseResult<'i, Self> {
    let token = input.next()?;

    match token {
      Token::Ident(unit) => match_ignore_ascii_case! {unit.as_ref(),
        "auto" => Ok(Self::Auto),
        _ => Err(unexpected_token!(token)),
      },
      Token::Function(function) if is_math_function(function) => {
        let function = function.clone();

        parse_length(&function, input, mode)
      }
      Token::Dimension { value, unit, .. } => Unit::from_dimension(unit)
        .and_then(|unit| Self::from_literal(*value, unit))
        .ok_or_else(|| unexpected_token!(token)),
      // cssparser keeps a hundredth of the number, which `* 100` cannot always undo exactly.
      Token::Percentage {
        unit_value,
        int_value,
        ..
      } => Ok(Self::Percentage(
        int_value
          .filter(|value| *value != i32::MAX && *value != i32::MIN)
          .map_or(*unit_value * 100.0, |value| value as f32),
      )),
      Token::Number { value, .. } if *value == 0.0 || mode == ParseMode::SvgAttribute => {
        Ok(Self::Px(*value))
      }
      _ => Err(unexpected_token!(token)),
    }
  }

  const VALID_TOKENS: &'static [&'static str] = &["<length>"];
}

impl Length {
  /// Blink's `ConsumeLengthOrPercent`: a `<length-percentage>`, which `auto` is not.
  pub(crate) fn parse_length_percentage<'i>(
    input: &mut Parser<'i>,
    mode: ParseMode,
  ) -> ParseResult<'i, Self> {
    let state = input.state();
    let token = input.next()?.clone();

    if matches!(&token, Token::Ident(ident) if ident.eq_ignore_ascii_case("auto")) {
      return Err(unexpected_token!(&token));
    }

    input.reset(&state);
    Self::from_css_in(input, mode)
  }

  /// Blink's `ParseSpacing` for `letter-spacing` and `word-spacing`, with `normal` as the zero
  /// it computes to.
  pub(crate) fn parse_spacing<'i>(
    input: &mut Parser<'i>,
    mode: ParseMode,
  ) -> ParseResult<'i, Self> {
    if input
      .try_parse(|input| input.expect_ident_matching("normal"))
      .is_ok()
    {
      return Ok(Self::zero());
    }

    Self::parse_length_percentage(input, mode)
  }

  /// The length an SVG attribute writes, none when it is malformed.
  #[cfg(feature = "svg-sizing")]
  pub(crate) fn from_svg_attribute(text: &str) -> Option<Self> {
    Self::from_css_in(&mut Parser::new(text), ParseMode::SvgAttribute).ok()
  }

  fn to_px_pre_dpr(&self, sizing: &SizingContext, percentage_full_px: f32) -> f32 {
    match *self {
      Length::Auto => 0.0,
      Length::Px(value) => value,
      Length::Percentage(value) => (value / 100.0) * percentage_full_px,
      Length::Rem(value) => value * sizing.rem_basis(),
      Length::Em(value) => value * sizing.font_size,
      Length::Lh(value) => value * sizing.lh_basis(),
      Length::Rlh(value) => value * sizing.root_line_height_basis(),
      Length::Ch(value) => value * sizing.ch_basis(),
      Length::Ex(value) => value * sizing.ex_basis(),
      Length::Cap(value) => value * sizing.cap_basis(),
      Length::Rcap(value) => value * sizing.root_cap_basis(),
      // A render has no retractable UA chrome, so Blink's small, large and dynamic viewports are
      // one size, and horizontal-tb, the only writing mode takumi lays out, puts the inline axis
      // across.
      Length::Vh(value)
      | Length::Vb(value)
      | Length::Svh(value)
      | Length::Svb(value)
      | Length::Lvh(value)
      | Length::Lvb(value)
      | Length::Dvh(value)
      | Length::Dvb(value) => value * sizing.viewport.unit_height() / 100.0,
      Length::Vw(value)
      | Length::Vi(value)
      | Length::Svw(value)
      | Length::Svi(value)
      | Length::Lvw(value)
      | Length::Lvi(value)
      | Length::Dvw(value)
      | Length::Dvi(value) => value * sizing.viewport.unit_width() / 100.0,
      Length::CqH(value) | Length::CqB(value) => value * sizing.query_container_height() / 100.0,
      Length::CqW(value) | Length::CqI(value) => value * sizing.query_container_width() / 100.0,
      Length::CqMin(value) => {
        value
          * sizing
            .query_container_width()
            .min(sizing.query_container_height())
          / 100.0
      }
      Length::CqMax(value) => {
        value
          * sizing
            .query_container_width()
            .max(sizing.query_container_height())
          / 100.0
      }
      Length::VMin(value) | Length::SvMin(value) | Length::LvMin(value) | Length::DvMin(value) => {
        value
          * sizing
            .viewport
            .unit_width()
            .min(sizing.viewport.unit_height())
          / 100.0
      }
      Length::VMax(value) | Length::SvMax(value) | Length::LvMax(value) | Length::DvMax(value) => {
        value
          * sizing
            .viewport
            .unit_width()
            .max(sizing.viewport.unit_height())
          / 100.0
      }
      Length::Cm(value) => value * ONE_CM_IN_PX,
      Length::Mm(value) => value * ONE_MM_IN_PX,
      Length::In(value) => value * ONE_IN_PX,
      Length::Q(value) => value * ONE_Q_IN_PX,
      Length::Pt(value) => value * ONE_PT_IN_PX,
      Length::Pc(value) => value * ONE_PC_IN_PX,
      Length::Calculated(ref value) => value.evaluate_zoomed(
        percentage_full_px,
        f64::from(sizing.viewport.effective_dpr()),
      ),
      Length::Math(ref expr) => expr.to_px(sizing, percentage_full_px),
    }
  }

  /// CSS px and what depends on a percentage, `None` for `auto`.
  pub(crate) fn to_calculation_node(&self, sizing: &SizingContext) -> Option<CalculationNode> {
    let mut length = self.without_range();

    length.make_computed(sizing);

    match length {
      Self::Auto | Self::Math(_) => None,
      Self::Percentage(percent) => Some(CalculationNode::PixelsAndPercent(
        PixelsAndPercent::percent(percent),
      )),
      Self::Calculated(value) => Some(value.node().clone()),
      length => Some(CalculationNode::PixelsAndPercent(PixelsAndPercent::pixels(
        sizing.to_css(length.to_px(sizing, 0.0)),
      ))),
    }
  }

  /// Resolves to a layout length, keeping percent and calc unresolved.
  pub(crate) fn to_layout_length(&self, sizing: &SizingContext) -> LayoutLength {
    match *self {
      Length::Math(ref expr) => expr.to_layout_length(sizing),
      Length::Auto => LayoutLength::Auto,
      Length::Percentage(value) => LayoutLength::Percent(clamp_px_for_integer_cast(value / 100.0)),
      Length::Rem(_)
      | Length::Em(_)
      | Length::Lh(_)
      | Length::Rlh(_)
      | Length::Ch(_)
      | Length::Ex(_)
      | Length::Cap(_)
      | Length::Rcap(_)
      | Length::Vh(_)
      | Length::Vw(_)
      | Length::CqH(_)
      | Length::CqW(_)
      | Length::CqMin(_)
      | Length::CqMax(_)
      | Length::VMin(_)
      | Length::VMax(_)
      | Length::Vi(_)
      | Length::Vb(_)
      | Length::Svw(_)
      | Length::Svh(_)
      | Length::Svi(_)
      | Length::Svb(_)
      | Length::SvMin(_)
      | Length::SvMax(_)
      | Length::Lvw(_)
      | Length::Lvh(_)
      | Length::Lvi(_)
      | Length::Lvb(_)
      | Length::LvMin(_)
      | Length::LvMax(_)
      | Length::Dvw(_)
      | Length::Dvh(_)
      | Length::Dvi(_)
      | Length::Dvb(_)
      | Length::DvMin(_)
      | Length::DvMax(_)
      | Length::CqI(_)
      | Length::CqB(_) => LayoutLength::Fixed(self.to_px_pre_dpr(sizing, 0.0)),
      Length::Calculated(ref value) => {
        LayoutLength::Calculated(value.zoom(f64::from(sizing.viewport.effective_dpr())))
      }
      _ => LayoutLength::Fixed(self.to_px(
        sizing,
        sizing.viewport.size.width.unwrap_or_default() as f32,
      )),
    }
  }

  /// Resolves to device pixels, applying the device-pixel ratio to absolute units.
  pub fn to_px(&self, sizing: &SizingContext, percentage_full_px: f32) -> f32 {
    clamp_px_for_integer_cast(self.to_px_unclamped(sizing, percentage_full_px))
  }

  /// [`Self::to_px`] without the clamp to what layout's integer pixels hold, Blink's
  /// `FloatValueForLength`.
  pub(crate) fn to_px_unclamped(&self, sizing: &SizingContext, percentage_full_px: f32) -> f32 {
    let value = self.to_px_pre_dpr(sizing, percentage_full_px);

    // Only absolute units carry a device-pixel-ratio factor; relative units
    // already resolve against device-pixel bases.
    match *self {
      Length::Px(_)
      | Length::Cm(_)
      | Length::Mm(_)
      | Length::In(_)
      | Length::Q(_)
      | Length::Pt(_)
      | Length::Pc(_) => sizing.to_device(value),
      _ => value,
    }
  }

  /// Blink's `MinimumValueForLength`: this length in layout units against `maximum`, `auto` as
  /// zero.
  pub(crate) fn minimum_value_for(
    &self,
    sizing: &SizingContext,
    maximum: LayoutUnit,
  ) -> LayoutUnit {
    match *self {
      Length::Auto => LayoutUnit::ZERO,
      Length::Percentage(percent) => LayoutUnit::from_float(maximum.to_float() * percent / 100.0),
      _ => LayoutUnit::from_float(self.to_px(sizing, maximum.to_float())),
    }
  }

  /// Blink's `ValueForLength`: this length in layout units against `maximum`, `auto` as all of it.
  pub(crate) fn value_for(&self, sizing: &SizingContext, maximum: LayoutUnit) -> LayoutUnit {
    match self {
      Length::Auto => maximum,
      length => length.minimum_value_for(sizing, maximum),
    }
  }

  /// Resolves to device pixels, then snaps the result as a border width.
  pub(crate) fn to_border_px(&self, sizing: &SizingContext, percentage_full_px: f32) -> f32 {
    snap_as_border_width(self.to_px(sizing, percentage_full_px))
  }
}

impl ComputedValue for Length {
  fn make_computed(&mut self, sizing: &SizingContext) {
    if let Self::Em(em) = *self {
      *self = Self::Px(em * sizing.to_css(sizing.font_size));
      return;
    }

    if let Self::Lh(lh) = *self {
      *self = Self::Px(lh * sizing.to_css(sizing.lh_basis()));
      return;
    }

    if let Self::Rlh(rlh) = *self {
      *self = Self::Px(rlh * sizing.to_css(sizing.root_line_height_basis()));
      return;
    }

    if let Self::Ch(ch) = *self {
      *self = Self::Px(ch * sizing.to_css(sizing.ch_basis()));
      return;
    }

    if let Self::Ex(ex) = *self {
      *self = Self::Px(ex * sizing.to_css(sizing.ex_basis()));
      return;
    }

    if let Self::Cap(cap) = *self {
      *self = Self::Px(cap * sizing.to_css(sizing.cap_basis()));
      return;
    }

    if let Self::Rcap(rcap) = *self {
      *self = Self::Px(rcap * sizing.to_css(sizing.root_cap_basis()));
      return;
    }

    // Blink's `CSSToLengthConversionData` resolves container units against the element's own
    // container sizes, so the boxes that inherit the value inherit pixels.
    if let Self::CqH(_)
    | Self::CqW(_)
    | Self::CqI(_)
    | Self::CqB(_)
    | Self::CqMin(_)
    | Self::CqMax(_) = *self
    {
      *self = Self::Px(sizing.to_css(self.to_px_pre_dpr(sizing, 0.0)));
      return;
    }

    // Blink's `CSSMathFunctionValue::ToCalcValue` resolves every unit but the percentage, so the
    // boxes that inherit `calc(10% + 2em)` inherit `calc(10% + 40px)`.
    if let Self::Math(expr) = self {
      *self = expr.make_computed(sizing);
    }
  }

  /// `translate: none`, which interpolates as no movement.
  fn missing_value() -> Option<Self> {
    Some(Self::zero())
  }

  fn interpolate(
    &mut self,
    from: &Self,
    to: &Self,
    progress: f32,
    sizing: &SizingContext,
    _current_color: AbsoluteColor,
  ) {
    *self = interpolate_length(from, to, progress)
      .or_else(|| interpolate_mixed_length(from, to, progress, sizing))
      .unwrap_or_else(|| discrete(from, to, progress));
  }
}

fn interpolate_length(from: &Length, to: &Length, progress: f32) -> Option<Length> {
  macro_rules! lerp_variants {
    ($($variant:ident),+ $(,)?) => {
      match (from, to) {
        $(
          (Length::$variant(lhs), Length::$variant(rhs)) => {
            Some(Length::$variant(lerp(*lhs, *rhs, progress)))
          }
        )+
        (Length::Auto, Length::Auto) => Some(Length::Auto),
        _ => None,
      }
    };
  }
  lerp_variants!(
    Percentage, Rem, Em, Vh, Vw, CqH, CqW, CqMin, CqMax, VMin, VMax, Cm, Mm, In, Q, Pt, Pc, Px, Vi,
    Vb, Svw, Svh, Svi, Svb, SvMin, SvMax, Lvw, Lvh, Lvi, Lvb, LvMin, LvMax, Dvw, Dvh, Dvi, Dvb,
    DvMin, DvMax, CqI, CqB,
  )
}

/// Blink's `InterpolableLength::Interpolate`: px and percentages blend apart, since what a
/// percentage is of is known only in layout.
fn interpolate_mixed_length(
  from: &Length,
  to: &Length,
  progress: f32,
  sizing: &SizingContext,
) -> Option<Length> {
  let weighted = |length: &Length, weight: f32| {
    Some(CalculationNode::simplified(
      vec![
        length.to_calculation_node(sizing)?,
        CalculationNode::Number(weight),
      ],
      Operator::Multiply,
    ))
  };
  let blended = CalculationNode::simplified(
    vec![weighted(from, 1.0 - progress)?, weighted(to, progress)?],
    Operator::Add,
  );

  Some(match blended {
    CalculationNode::PixelsAndPercent(value) if !value.has_explicit_percent => {
      Length::Px(value.pixels)
    }
    blended => Length::Calculated(CalculationValue::new(blended, ValueRange::All)),
  })
}

/// Builds a [`Length`] from a number, as in `32.0.px()`.
pub trait LengthUnit {
  /// Returns a `Px` length.
  fn px(self) -> Length;

  /// Returns a `Percentage` length.
  fn percent(self) -> Length;

  /// Returns an `Em` length.
  fn em(self) -> Length;

  /// Returns a `Rem` length.
  fn rem(self) -> Length;

  /// Returns a `Vw` length.
  fn vw(self) -> Length;

  /// Returns a `Vh` length.
  fn vh(self) -> Length;
}

impl LengthUnit for f32 {
  fn px(self) -> Length {
    Length::Px(self)
  }

  fn percent(self) -> Length {
    Length::Percentage(self)
  }

  fn em(self) -> Length {
    Length::Em(self)
  }

  fn rem(self) -> Length {
    Length::Rem(self)
  }

  fn vw(self) -> Length {
    Length::Vw(self)
  }

  fn vh(self) -> Length {
    Length::Vh(self)
  }
}

/// A value of a property Blink keeps in `kNonNegative`, as its parser consumes it.
pub(crate) trait NonNegative: Sized {
  /// The value in the range, `None` for a negative literal, and a math function clamped where it
  /// computes.
  fn non_negative(self) -> Option<Self>;

  /// An interpolated value brought into the range, as Blink's interpolation types create the
  /// result with the property's `kNonNegative`.
  fn clamp_interpolated(&mut self);
}

impl<T: NonNegative> NonNegative for Box<[T]> {
  fn non_negative(self) -> Option<Self> {
    self.into_iter().map(NonNegative::non_negative).collect()
  }

  fn clamp_interpolated(&mut self) {
    for value in self.iter_mut() {
      value.clamp_interpolated();
    }
  }
}

impl<T: NonNegative> NonNegative for Option<T> {
  fn non_negative(self) -> Option<Self> {
    match self {
      Some(value) => value.non_negative().map(Some),
      None => Some(None),
    }
  }

  fn clamp_interpolated(&mut self) {
    if let Some(value) = self {
      value.clamp_interpolated();
    }
  }
}

impl Length {
  /// The length with its math function's range lifted, as Blink's `InterpolableLength` reads an
  /// endpoint before the property's range applies to the result.
  pub(crate) fn without_range(&self) -> Self {
    match self {
      Self::Math(expr) => Self::Math(expr.clone().in_range(ValueRange::All)),
      Self::Calculated(value) => Self::Calculated(value.clone().in_range(ValueRange::All)),
      length => length.clone(),
    }
  }
}

impl NonNegative for Length {
  fn non_negative(self) -> Option<Self> {
    match self {
      Self::Math(expr) => Some(Self::Math(expr.in_range(ValueRange::NonNegative))),
      length if length.literal().is_some_and(|(value, _)| value < 0.0) => None,
      length => Some(length),
    }
  }

  fn clamp_interpolated(&mut self) {
    match self {
      Self::Math(expr) => *expr = expr.clone().in_range(ValueRange::NonNegative),
      Self::Calculated(value) => *value = value.clone().in_range(ValueRange::NonNegative),
      length => {
        if let Some((value, unit)) = length.literal()
          && let Some(clamped) = Self::from_literal(value.max(0.0), unit)
        {
          *length = clamped;
        }
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::{geometry::Size, viewport::Viewport};

  fn svg_attribute_length(css: &str) -> ParseResult<'_, Length> {
    Length::from_css_in(&mut Parser::new(css), ParseMode::SvgAttribute)
  }

  fn sizing() -> SizingContext {
    SizingContext::builder()
      .viewport(Viewport {
        size: (200, 100).into(),
        font_size: 16.0,
        device_pixel_ratio: 2.0,
        media_target: Default::default(),
        unit_reference: None,
        color_scheme: Default::default(),
      })
      .font_size(10.0)
      .line_height(30.0)
      .root_line_height(Some(40.0))
      .ch(7.0)
      .ex(7.0)
      .build()
  }

  fn assert_near(lhs: f32, rhs: f32) {
    let diff = (lhs - rhs).abs();
    assert!(diff < 0.0001, "lhs={lhs}, rhs={rhs}, diff={diff}");
  }

  /// A length writes its number as Chromium 158 writes a `CSSNumericLiteralValue`.
  #[test]
  fn a_length_serializes_its_number_as_chrome_does() {
    for (source, expected) in [
      ("1.23456789px", "1.23457px"),
      ("10000000px", "1e+07px"),
      ("1e7px", "1e+07px"),
      ("123456.7px", "123457px"),
      ("0.0000001px", "1e-07px"),
      ("12.5%", "12.5%"),
      ("33.333333%", "33.3333%"),
      ("1.5em", "1.5em"),
      ("1234567em", "1.23457e+06em"),
      ("-0.5px", "-0.5px"),
      ("1e-7%", "1e-07%"),
    ] {
      assert_eq!(
        Length::from_css_str(source).map(|length| length.to_css_string()),
        Ok(expected.to_string()),
        "{source}"
      );
    }
  }

  #[test]
  fn ex_is_the_x_height_of_the_font() {
    assert_eq!(Length::from_css_str("4ex"), Ok(Length::Ex(4.0)));

    let mut sizing = sizing();

    sizing.ex = 6.0;

    assert_near(Length::Ex(2.0).to_px(&sizing, 0.0), 12.0);
  }

  #[test]
  fn cap_is_the_cap_height_of_the_font_and_rcap_the_roots() {
    assert_eq!(Length::from_css_str("4cap"), Ok(Length::Cap(4.0)));
    assert_eq!(Length::from_css_str("1rcap"), Ok(Length::Rcap(1.0)));

    let mut sizing = sizing();

    sizing.cap = 7.0;
    sizing.root_cap = Some(10.0);

    assert_near(Length::Cap(2.0).to_px(&sizing, 0.0), 14.0);
    assert_near(Length::Rcap(2.0).to_px(&sizing, 0.0), 20.0);
    assert_near(
      Length::from_css_str("calc((2cap - 1rcap) / 2)")
        .unwrap()
        .to_px(&sizing, 0.0),
      2.0,
    );
  }

  /// Each unit stays a term of its own, sorted by name as Chromium serializes them.
  #[test]
  fn parse_calc_keeps_every_unit() {
    assert_eq!(
      Length::from_css_str("calc(1px + 1em + 1rem + 1vh + 1vw)")
        .map(|length| length.to_css_string()),
      Ok("calc(1em + 1px + 1rem + 1vh + 1vw)".to_string())
    );
  }

  #[test]
  fn parse_calc_sums_absolute_lengths_into_px() {
    let parsed = Length::from_css_str("calc(1in + 1cm + 1mm + 1pt + 1pc + 1q + 1px + 1em)");

    assert_eq!(
      parsed.map(|length| length.to_css_string()),
      Ok("calc(1em + 156.853px)".to_string())
    );
    assert_eq!(
      Length::from_css_str("calc(1in + 1px)").map(|length| length.to_css_string()),
      Ok("calc(97px)".to_string())
    );
  }

  #[test]
  fn parse_calc_mixed_computes_to_px_and_a_percentage() {
    let mut length = Length::from_css_str("calc(100% - 12px)").expect("parses");

    assert_eq!(length.to_css_string(), "calc(100% - 12px)");

    length.make_computed(&sizing());
    assert_eq!(length.to_css_string(), "calc(100% - 12px)");
    assert_near(length.to_px(&sizing(), 200.0), 176.0);
  }

  #[test]
  fn a_unitless_number_is_a_length_only_when_zero_or_in_svg_attribute_mode() {
    assert_eq!(Length::from_css_str("0"), Ok(Length::Px(0.0)));
    assert!(Length::from_css_str("5").is_err());
    assert!(Length::from_css_str("calc(1 + 2)").is_err());
    assert_eq!(svg_attribute_length("5"), Ok(Length::Px(5.0)));
    assert_eq!(
      svg_attribute_length("calc(1 + 2)").map(|length| length.to_px(&sizing(), 0.0)),
      Ok(Length::Px(3.0).to_px(&sizing(), 0.0))
    );
  }

  /// Blink's `ConsumeLengthOrPercent` keeps a number's math function in an SVG attribute, so a
  /// negative one is valid where the range is non-negative and computes to 0. Chrome computes
  /// `clip-path="circle(calc(-5))"` to `circle(calc(-5px))`.
  #[test]
  fn a_negative_number_math_function_in_an_svg_attribute_clamps_to_zero() {
    let non_negative =
      |css| Length::from_css_non_negative(&mut Parser::new(css), ParseMode::SvgAttribute);

    assert!(non_negative("-5").is_err());
    assert_eq!(
      non_negative("calc(-5)").map(|length| length.to_px(&sizing(), 0.0)),
      Ok(0.0)
    );
    assert_eq!(
      non_negative("calc(5)").map(|length| length.to_px(&sizing(), 0.0)),
      Ok(Length::Px(5.0).to_px(&sizing(), 0.0))
    );
  }

  /// Blink's `SVGLengthContext::ResolveValue` resolves a number's math function in user units,
  /// which the device pixel ratio then scales as it scales `5`. Chrome draws
  /// `<rect width="calc(10px / 2px)">` 5 px wide.
  #[test]
  fn a_number_math_function_in_an_svg_attribute_scales_as_user_units() {
    for css in ["calc(10px / 2px)", "calc(1em / 1px)", "calc(5)"] {
      assert_eq!(
        svg_attribute_length(css).map(|length| length.to_px(&sizing(), 0.0)),
        Ok(Length::Px(5.0).to_px(&sizing(), 0.0)),
        "{css}"
      );
    }
  }

  #[test]
  fn parse_calc_rejects_number_plus_length() {
    let parsed = Length::from_css_str("calc(1 + 2px)");
    assert!(parsed.is_err());
  }

  /// Division by zero is infinity, which a property clamps to the largest finite value, as
  /// css-values-4 has it.
  #[test]
  fn calc_division_by_zero_clamps_to_the_largest_length() {
    let mut length = Length::from_css_str("calc(10px / 0)").expect("parses");

    assert_eq!(length.to_css_string(), "calc(infinity * 1px)");

    length.make_computed(&sizing());
    assert_eq!(length, Length::Px(f32::MAX));
  }

  /// A percentage past the float range divides to its fraction before it narrows, so it stays
  /// finite against a zero basis.
  #[test]
  fn a_percentage_past_the_float_range_stays_finite() {
    let length = Length::from_css_str("max(1e39%, 100px)").expect("the length parses");

    assert_near(length.to_px(&sizing(), 0.0), 200.0);
  }

  #[test]
  fn negative_calc_keeps_value_sign_consistent() {
    let value = Length::from_css_str("calc(50% + 10px)").expect("parses");
    let negated = -value.clone();
    let sizing = sizing();

    assert_eq!(negated.to_css_string(), "calc(-50% - 10px)");
    assert_near(value.to_px(&sizing, 200.0), 120.0);
    assert_near(negated.to_px(&sizing, 200.0), -120.0);
  }

  #[test]
  fn make_computed_collapsed_px_applies_dpr_only_once_in_to_px() {
    let mut value = Length::from_css_str("calc(1rem + 5px)").expect("parses");
    let sizing = sizing();

    assert_eq!(value.to_css_string(), "calc(5px + 1rem)");

    value.make_computed(&sizing);

    assert_eq!(value, Length::Px(21.0));
    assert_eq!(value.to_px(&sizing, 0.0), 42.0);
  }

  #[test]
  fn whole_percentages_past_i32_keep_their_magnitude() {
    assert_eq!(Length::from_css_str("33%"), Ok(Length::Percentage(33.0)));

    for css in ["3000000000%", "-3000000000%"] {
      let Ok(Length::Percentage(value)) = Length::from_css_str(css) else {
        panic!("{css} parses as a percentage");
      };

      assert!(value.abs() > 2.9e9, "{css} parsed as {value}");
    }
  }

  #[test]
  fn make_computed_collapses_formula_with_only_percent_to_percentage() {
    let mut value = Length::from_css_str("calc(25% * 2)").expect("parses");

    assert_eq!(value.to_css_string(), "calc(50%)");

    value.make_computed(&sizing());
    assert_eq!(value, Length::Percentage(50.0));
  }

  #[test]
  fn make_computed_keeps_mixed_formula_as_calc() {
    for (css, computed) in [
      ("calc(50% + 10px)", "calc(50% + 10px)"),
      ("calc(10px - 20px + 5%)", "calc(5% - 10px)"),
      ("calc(-5px + 0%)", "calc(0% - 5px)"),
      // A calculation without px writes its percentage alone.
      ("calc(0px - 0%)", "0%"),
    ] {
      let mut value = Length::from_css_str(css).expect("parses");

      value.make_computed(&sizing());
      assert_eq!(value.to_css_string(), computed, "{css}");
    }
  }

  #[test]
  fn make_computed_resolves_the_font_relative_terms_of_a_mixed_formula() {
    for (css, specified, computed) in [
      ("calc(10% + 2em)", "calc(10% + 2em)", "calc(10% + 10px)"),
      (
        "calc(100% - (1em + 10%))",
        "calc(90% - 1em)",
        "calc(90% - 5px)",
      ),
      ("max(10%, 1em)", "max(10%, 1em)", "max(10%, 5px)"),
      (
        "calc(2 * min(10%, 1em))",
        "calc(2 * min(10%, 1em))",
        "calc(2 * min(10%, 5px))",
      ),
      ("clamp(none, 10%, 1em)", "min(10%, 1em)", "min(10%, 5px)"),
      (
        "round(up, 10%, 3px)",
        "round(up, 10%, 3px)",
        "round(up, 10%, 3px)",
      ),
      ("hypot(3%, 4px)", "hypot(3%, 4px)", "hypot(3%, 4px)"),
    ] {
      let mut value = Length::from_css_str(css).expect("parses");

      assert_eq!(value.to_css_string(), specified, "{css}");

      value.make_computed(&sizing());
      assert_eq!(value.to_css_string(), computed, "{css}");
    }
  }

  #[test]
  fn percentage_lays_out_as_a_fraction() {
    assert_eq!(
      Length::Percentage(50.0).to_layout_length(&sizing()),
      LayoutLength::Percent(0.5)
    );
  }

  #[test]
  fn to_px_applies_device_pixel_ratio_for_absolute_units() {
    let px = Length::Rem(2.0).to_px(&sizing(), 100.0);
    assert_near(px, 64.0);
  }

  fn descendant_sizing() -> SizingContext {
    let mut sizing = sizing();
    sizing.root_font_size = Some(32.0);
    sizing
  }

  #[test]
  fn rem_to_px_does_not_double_apply_dpr_when_root_font_size_set() {
    let sizing = descendant_sizing();
    assert_near(Length::Rem(1.0).to_px(&sizing, 0.0), 32.0);
    assert_near(Length::Rem(2.0).to_px(&sizing, 0.0), 64.0);
    assert_near(Length::Rem(0.5).to_px(&sizing, 0.0), 16.0);
  }

  #[test]
  fn rem_to_layout_length_does_not_double_apply_dpr_when_root_font_size_set() {
    let sizing = descendant_sizing();

    assert_eq!(
      Length::Rem(1.0).to_layout_length(&sizing),
      LayoutLength::Fixed(32.0)
    );
  }

  #[test]
  fn calc_with_rem_does_not_double_apply_dpr_when_root_font_size_set() {
    let sizing = descendant_sizing();
    let value = Length::from_css_str("calc(1rem)").expect("parses");

    assert_near(value.to_px(&sizing, 0.0), 32.0);
  }

  #[test]
  fn units_agree_in_device_space_at_dpr_2() {
    // sizing(): dpr = 2, viewport.size = (200, 100) device px (= 100x50 css px).
    // Absolute units cross the dpr boundary; viewport/percentage units already
    // resolve in device space, so all land in the same 200px-wide frame.
    let sizing = sizing();

    assert_near(Length::Px(100.0).to_px(&sizing, 0.0), 200.0);
    assert_near(Length::Vw(100.0).to_px(&sizing, 0.0), 200.0);
    assert_near(Length::Percentage(50.0).to_px(&sizing, 200.0), 100.0);
    // 1in = 96 css px -> 192 device px.
    assert_near(Length::In(1.0).to_px(&sizing, 0.0), 192.0);
  }

  #[test]
  fn calc_with_rem_and_px_does_not_double_apply_dpr_when_root_font_size_set() {
    let sizing = descendant_sizing();
    let value = Length::from_css_str("calc(1rem + 5px)").expect("parses");

    assert_near(value.to_px(&sizing, 0.0), 42.0);
  }

  #[test]
  fn make_computed_calc_with_rem_collapses_correctly_when_root_font_size_set() {
    let mut value = Length::from_css_str("calc(1rem + 5px)").expect("parses");
    let sizing = descendant_sizing();

    value.make_computed(&sizing);
    assert_eq!(value, Length::Px(21.0));
    assert_near(value.to_px(&sizing, 0.0), 42.0);
  }

  #[test]
  fn make_computed_em_applies_dpr_only_once_in_to_px() {
    let mut value: Length = Length::Em(1.5);
    let sizing = sizing();
    value.make_computed(&sizing);
    assert_eq!(value, Length::Px(7.5));
    assert_eq!(value.to_px(&sizing, 0.0), 15.0);
  }

  /// Each viewport and container unit keeps its own name, and sorts by it in a sum, as Chrome
  /// serializes them. Chrome, at 756x469 with a 300x200 size container, computes `12.5` of each
  /// to the px listed.
  #[test]
  fn viewport_and_container_units_keep_their_names() {
    let mut sizing = SizingContext::builder()
      .viewport(Viewport {
        size: (756, 469).into(),
        font_size: 16.0,
        device_pixel_ratio: 1.0,
        media_target: Default::default(),
        unit_reference: None,
        color_scheme: Default::default(),
      })
      .build();

    sizing.container_size = Size {
      width: Some(300.0),
      height: Some(200.0),
    };

    for (unit, px, sum) in [
      ("vw", 94.5, "calc(2px + 1vw)"),
      ("vh", 58.625, "calc(2px + 1vh)"),
      ("vi", 94.5, "calc(2px + 1vi)"),
      ("vb", 58.625, "calc(2px + 1vb)"),
      ("vmin", 58.625, "calc(2px + 1vmin)"),
      ("vmax", 94.5, "calc(2px + 1vmax)"),
      ("svw", 94.5, "calc(2px + 1svw)"),
      ("svh", 58.625, "calc(2px + 1svh)"),
      ("svi", 94.5, "calc(2px + 1svi)"),
      ("svb", 58.625, "calc(2px + 1svb)"),
      ("svmin", 58.625, "calc(2px + 1svmin)"),
      ("svmax", 94.5, "calc(2px + 1svmax)"),
      ("lvw", 94.5, "calc(1lvw + 2px)"),
      ("lvh", 58.625, "calc(1lvh + 2px)"),
      ("lvi", 94.5, "calc(1lvi + 2px)"),
      ("lvb", 58.625, "calc(1lvb + 2px)"),
      ("lvmin", 58.625, "calc(1lvmin + 2px)"),
      ("lvmax", 94.5, "calc(1lvmax + 2px)"),
      ("dvw", 94.5, "calc(1dvw + 2px)"),
      ("dvh", 58.625, "calc(1dvh + 2px)"),
      ("dvi", 94.5, "calc(1dvi + 2px)"),
      ("dvb", 58.625, "calc(1dvb + 2px)"),
      ("dvmin", 58.625, "calc(1dvmin + 2px)"),
      ("dvmax", 94.5, "calc(1dvmax + 2px)"),
      ("cqw", 37.5, "calc(1cqw + 2px)"),
      ("cqh", 25.0, "calc(1cqh + 2px)"),
      ("cqi", 37.5, "calc(1cqi + 2px)"),
      ("cqb", 25.0, "calc(1cqb + 2px)"),
      ("cqmin", 25.0, "calc(1cqmin + 2px)"),
      ("cqmax", 37.5, "calc(1cqmax + 2px)"),
    ] {
      let length = Length::from_css_str(&format!("12.5{unit}")).expect("parses");

      assert_eq!(length.to_css_string(), format!("12.5{unit}"));
      assert_near(length.to_px(&sizing, 0.0), px);
      assert_eq!(
        Length::from_css_str(&format!("calc(1{unit} + 2px)")).map(|length| length.to_css_string()),
        Ok(sum.to_string())
      );
      assert_eq!(
        Length::from_css_str(&format!("CALC(2{})", unit.to_uppercase()))
          .map(|length| length.to_css_string()),
        Ok(format!("calc(2{unit})"))
      );
      assert_eq!(
        Length::from_css_str(&format!("-1{unit}")).map(Length::non_negative),
        Ok(None),
        "{unit}"
      );
    }
  }

  #[test]
  fn parse_supports_lh_and_rlh_units() {
    assert_eq!(Length::from_css_str("1.5lh"), Ok(Length::Lh(1.5)));
    assert_eq!(Length::from_css_str("2rlh"), Ok(Length::Rlh(2.0)));
    assert_eq!(Length::from_css_str("4ch"), Ok(Length::Ch(4.0)));
  }

  #[test]
  fn ch_resolves_to_the_zero_advance() {
    let sizing = sizing();

    assert_near(Length::Ch(2.0).to_px(&sizing, 0.0), 14.0);
    assert_near(
      Length::from_css_str("calc(2ch + 1px)")
        .unwrap()
        .to_px(&sizing, 0.0),
      16.0,
    );
  }

  #[test]
  fn lh_and_rlh_resolve_to_line_height_basis() {
    let sizing = sizing();
    assert_near(Length::Lh(1.0).to_px(&sizing, 0.0), 30.0);
    assert_near(Length::Lh(2.0).to_px(&sizing, 0.0), 60.0);
    assert_near(Length::Rlh(1.0).to_px(&sizing, 0.0), 40.0);
    assert_near(Length::Rlh(0.5).to_px(&sizing, 0.0), 20.0);
  }

  #[test]
  fn rlh_falls_back_to_viewport_font_size_without_document_root() {
    let mut sizing = sizing();
    sizing.root_line_height = None;
    assert_near(Length::Rlh(1.0).to_px(&sizing, 0.0), 32.0);
  }

  #[test]
  fn parse_calc_supports_lh_and_rlh() {
    assert_eq!(
      Length::from_css_str("calc(1lh + 2rlh - 3px)").map(|length| length.to_css_string()),
      Ok("calc(1lh - 3px + 2rlh)".to_string())
    );
  }

  #[test]
  fn calc_lh_resolves_through_line_height_basis() {
    let value = Length::from_css_str("calc(1lh + 2px)").expect("parses");

    assert_eq!(value.to_css_string(), "calc(1lh + 2px)");
    assert_near(value.to_px(&sizing(), 0.0), 34.0);
  }

  #[test]
  fn make_computed_lh_collapses_to_px_in_pre_dpr_space() {
    let mut value: Length = Length::Lh(1.5);
    let sizing = sizing();
    value.make_computed(&sizing);
    assert_eq!(value, Length::Px(22.5));
    assert_eq!(value.to_px(&sizing, 0.0), 45.0);
  }

  #[test]
  fn parse_calc_supports_modern_viewport_and_container_units() {
    assert_eq!(
      Length::from_css_str("calc(20cqmax + 5px - 2cqb)").map(|length| length.to_css_string()),
      Ok("calc(-2cqb + 20cqmax + 5px)".to_string())
    );
  }

  #[test]
  fn cq_lengths_use_container_size() {
    let mut sizing = sizing();
    sizing.container_size = Size {
      width: Some(80.0),
      height: Some(40.0),
    };
    assert_near(Length::CqW(50.0).to_px(&sizing, 0.0), 40.0);
    assert_near(Length::CqH(50.0).to_px(&sizing, 0.0), 20.0);
    assert_near(Length::CqMin(50.0).to_px(&sizing, 0.0), 20.0);
    assert_near(Length::CqMax(50.0).to_px(&sizing, 0.0), 40.0);
  }

  /// Whether resolution read the query container.
  #[test]
  fn resolving_a_container_length_reports_the_read() {
    let mut sizing = sizing();
    sizing.container_size = Size {
      width: Some(80.0),
      height: Some(40.0),
    };

    sizing.container_read.set(false);
    Length::Px(10.0).to_px(&sizing, 0.0);
    assert!(!sizing.container_read.get(), "a px length reads nothing");

    assert_near(Length::CqW(50.0).to_px(&sizing, 0.0), 40.0);
    assert!(
      sizing.container_read.get(),
      "a cqw length reads the container"
    );

    // Zero resolves the same against every container, yet still reports the
    // read: the flag tracks what was consulted, not whether it mattered.
    sizing.container_read.set(false);
    assert_near(Length::CqW(0.0).to_px(&sizing, 0.0), 0.0);
    assert!(sizing.container_read.get());
  }

  #[test]
  fn vmin_and_vmax_resolve_to_expected_pixels() {
    let sizing = sizing();
    assert_near(Length::VMin(50.0).to_px(&sizing, 0.0), 50.0);
    assert_near(Length::VMax(50.0).to_px(&sizing, 0.0), 100.0);
  }

  #[test]
  fn parse_calc_supports_constants() {
    // A constant is a number, which is a length only in SVG attribute mode.
    let user_units =
      |css| svg_attribute_length(css).map(|length| length.to_px_unclamped(&sizing(), 0.0));
    let px = |value| Length::Px(value).to_px_unclamped(&sizing(), 0.0);

    assert_eq!(user_units("calc(pi)"), Ok(px(std::f32::consts::PI)));
    assert_eq!(user_units("calc(e)"), Ok(px(std::f32::consts::E)));
    // Blink's `CalculationValue::Evaluate` takes an infinity as the largest float, and NaN as 0.
    assert_eq!(user_units("calc(infinity)"), Ok(f32::MAX));
    assert_eq!(user_units("calc(-infinity)"), Ok(f32::MIN));
    assert_eq!(user_units("calc(nan)"), Ok(0.0));
  }

  /// Blink's `IsResolvableLength` keeps a length whose `sign()` reads a percentage for its basis,
  /// so the sign follows the basis.
  #[test]
  fn a_percentage_inside_sign_waits_for_its_basis() {
    let sizing = sizing();
    let Ok(length) = Length::from_css_str("calc(10px * sign(10%))") else {
      panic!("calc(10px * sign(10%)) did not parse");
    };

    let ten = Length::Px(10.0).to_px_unclamped(&sizing, 0.0);

    assert_eq!(length.to_px_unclamped(&sizing, 100.0), ten);
    assert_eq!(length.to_px_unclamped(&sizing, 0.0), 0.0);
    assert_eq!(length.to_px_unclamped(&sizing, -100.0), -ten);
  }

  #[test]
  fn parse_calc_infinity_times_length_clamps_in_to_px() {
    let parsed = Length::from_css_str("calc(infinity * 1px)");
    let sizing = sizing();
    assert!(parsed.is_ok(), "expected successful parse, got {parsed:?}");
    let Ok(length) = parsed else {
      return;
    };
    let resolved = length.to_px(&sizing, 200.0);

    assert_eq!(resolved, SAFE_INT_MAX_PX);
    assert!(resolved.is_finite());
  }

  #[test]
  fn calc_non_finite_never_reaches_layout_length() {
    let sizing = sizing();

    for css in [
      "calc(1px * nan)",
      "calc(1px * infinity)",
      "calc(1px * -infinity)",
      "calc(100% * nan)",
      "calc(100% * nan + 1px)",
    ] {
      let parsed = Length::from_css_str(css);
      assert!(parsed.is_ok(), "expected {css} to parse, got {parsed:?}");
      let Ok(length) = parsed else {
        continue;
      };
      let finite = match length.to_layout_length(&sizing) {
        LayoutLength::Fixed(px) => px.is_finite(),
        LayoutLength::Percent(percent) => percent.is_finite(),
        LayoutLength::Calculated(value) => value.evaluate(200.0).is_finite(),
        _ => true,
      };

      assert!(finite, "{css} produced a non-finite LayoutLength");
    }
  }

  #[test]
  fn infinite_percentage_never_reaches_layout_length() {
    for (value, expected) in [
      (f32::INFINITY, SAFE_INT_MAX_PX),
      (f32::NEG_INFINITY, SAFE_INT_MIN_PX),
      (f32::NAN, 0.0),
    ] {
      assert_eq!(
        Length::Percentage(value).to_layout_length(&sizing()),
        LayoutLength::Percent(expected),
        "for {value}"
      );
    }
  }

  #[test]
  fn calc_rejects_deeply_nested_unary_signs() {
    let css = format!("calc({signs}1px)", signs = "- ".repeat(200));

    assert!(Length::from_css_str(&css).is_err());
  }

  #[test]
  fn calc_rejects_deeply_nested_calc_functions() {
    let css = format!(
      "{open}1px{close}",
      open = "calc(".repeat(200),
      close = ")".repeat(200)
    );

    assert!(Length::from_css_str(&css).is_err());
  }

  #[test]
  fn calc_still_accepts_shallow_nesting() {
    let sizing = sizing();
    let parsed = Length::from_css_str("calc(calc(calc(1px + 2px)))");
    assert!(parsed.is_ok(), "expected successful parse, got {parsed:?}");
    let Ok(length) = parsed else {
      return;
    };

    assert_near(length.to_px(&sizing, 200.0), sizing.to_device(3.0));
  }
}
