//! CSS math functions, as Blink's `CSSMathExpressionNode` parses, simplifies and serializes them,
//! and as its `ToCalcValue` computes them into a [`CalculationValue`].
//! <https://drafts.csswg.org/css-values-4/#math>
//! <https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/css/css_math_expression_node.cc>

use std::{
  collections::HashMap,
  f64::consts::{E, PI},
  fmt::{self, Write},
  sync::Arc,
};

use cssparser::{ParseError as CssParseError, Parser, Token, match_ignore_ascii_case};

use crate::{
  layout::layout_style::LayoutLength,
  math::clamp_to_finite,
  style::{
    Length, ParseMode, ParseResult, SizingContext, ToCss, parse_nested_block,
    values::{
      calculation::{CalculationNode, CalculationValue, PixelsAndPercent},
      math_functions::{
        Precision, Rounding, Step, Trigonometric, clamp_to_f32, equals_preserving_zero_sign,
        hypot_step, log, pow, rad_to_deg, sign,
      },
      number::NumericLiteral,
    },
  },
};

/// Blink's `kMaxExpressionDepth`, from css_math_expression_node.h.
const MAX_DEPTH: u32 = 100;

/// CSS px in an inch, and Blink's other absolute units in CSS px.
const PX_PER_IN: f64 = 96.0;
const PX_PER_CM: f64 = PX_PER_IN / 2.54;
const PX_PER_MM: f64 = PX_PER_CM / 10.0;
const PX_PER_Q: f64 = PX_PER_MM / 4.0;
const PX_PER_PT: f64 = PX_PER_IN / 72.0;
const PX_PER_PC: f64 = PX_PER_IN / 6.0;

/// A math expression, Blink's `CSSMathFunctionValue`, sharing its tree as Blink's garbage-collected
/// value does.
#[derive(Debug, Clone)]
pub struct MathExpr {
  node: Arc<Node>,
  /// Blink's `AllowsNegativePercentageReference`: a percentage may resolve against a negative
  /// basis, as `background-position` has it, so `min(10%, 20%)` stays a function.
  allows_negative_percentage_reference: bool,
  /// Blink's `value_range_in_target_context_`: the range of the property it sets, which what it
  /// computes to is clamped to.
  range: ValueRange,
}

/// The values a property takes a length in, Blink's `CSSPrimitiveValue::ValueRange` and the
/// `Length::ValueRange` its lengths convert to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ValueRange {
  All,
  NonNegative,
}

impl ValueRange {
  /// Blink's `ClampToPermittedRange` of a value with NaN already censored: a negative value as 0
  /// in a non-negative range.
  pub(crate) fn clamp<T: Precision>(self, value: T) -> T {
    match self {
      Self::NonNegative if value < T::ZERO => T::ZERO,
      _ => value,
    }
  }
}

impl PartialEq for MathExpr {
  /// Blink's `CSSMathFunctionValue::Equals`: the same tree, or one equal node by node.
  fn eq(&self, other: &Self) -> bool {
    (Arc::ptr_eq(&self.node, &other.node) || self.node == other.node)
      && self.allows_negative_percentage_reference == other.allows_negative_percentage_reference
      && self.range == other.range
  }
}

/// The unit of a numeric literal, Blink's `CSSPrimitiveValue::UnitType` among the units a math
/// expression takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Unit {
  Number,
  /// A number written without a fraction or exponent.
  Integer,
  Percent,
  Px,
  Cm,
  Mm,
  Q,
  In,
  Pt,
  Pc,
  Em,
  Rem,
  Ex,
  Cap,
  Rcap,
  Ch,
  Lh,
  Rlh,
  Vw,
  Vh,
  Vi,
  Vb,
  Vmin,
  Vmax,
  Svw,
  Svh,
  Svi,
  Svb,
  Svmin,
  Svmax,
  Lvw,
  Lvh,
  Lvi,
  Lvb,
  Lvmin,
  Lvmax,
  Dvw,
  Dvh,
  Dvi,
  Dvb,
  Dvmin,
  Dvmax,
  Cqw,
  Cqh,
  Cqi,
  Cqb,
  Cqmin,
  Cqmax,
  Deg,
  Rad,
  Grad,
  Turn,
  S,
  Ms,
  Hz,
  Khz,
  Dppx,
  X,
  Dpi,
  Dpcm,
}

/// Blink's `CSSPrimitiveValue::UnitCategory`, which converts only absolute lengths and the
/// dimensions other than length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UnitCategory {
  Number,
  Percent,
  Length,
  Angle,
  Time,
  Frequency,
  Resolution,
  Other,
}

impl Unit {
  /// The unit a dimension token names.
  pub(crate) fn from_dimension(name: &str) -> Option<Self> {
    Some(match_ignore_ascii_case! { name,
      "px" => Self::Px,
      "cm" => Self::Cm,
      "mm" => Self::Mm,
      "q" => Self::Q,
      "in" => Self::In,
      "pt" => Self::Pt,
      "pc" => Self::Pc,
      "em" => Self::Em,
      "rem" => Self::Rem,
      "ex" => Self::Ex,
      "cap" => Self::Cap,
      "rcap" => Self::Rcap,
      "ch" => Self::Ch,
      "lh" => Self::Lh,
      "rlh" => Self::Rlh,
      "vw" => Self::Vw,
      "vh" => Self::Vh,
      "vi" => Self::Vi,
      "vb" => Self::Vb,
      "vmin" => Self::Vmin,
      "vmax" => Self::Vmax,
      "svw" => Self::Svw,
      "svh" => Self::Svh,
      "svi" => Self::Svi,
      "svb" => Self::Svb,
      "svmin" => Self::Svmin,
      "svmax" => Self::Svmax,
      "lvw" => Self::Lvw,
      "lvh" => Self::Lvh,
      "lvi" => Self::Lvi,
      "lvb" => Self::Lvb,
      "lvmin" => Self::Lvmin,
      "lvmax" => Self::Lvmax,
      "dvw" => Self::Dvw,
      "dvh" => Self::Dvh,
      "dvi" => Self::Dvi,
      "dvb" => Self::Dvb,
      "dvmin" => Self::Dvmin,
      "dvmax" => Self::Dvmax,
      "cqw" => Self::Cqw,
      "cqh" => Self::Cqh,
      "cqi" => Self::Cqi,
      "cqb" => Self::Cqb,
      "cqmin" => Self::Cqmin,
      "cqmax" => Self::Cqmax,
      "deg" => Self::Deg,
      "rad" => Self::Rad,
      "grad" => Self::Grad,
      "turn" => Self::Turn,
      "s" => Self::S,
      "ms" => Self::Ms,
      "hz" => Self::Hz,
      "khz" => Self::Khz,
      "dppx" => Self::Dppx,
      "x" => Self::X,
      "dpi" => Self::Dpi,
      "dpcm" => Self::Dpcm,
      _ => return None,
    })
  }

  /// Blink's `UnitTypeToString`.
  pub(crate) fn name(self) -> &'static str {
    match self {
      Self::Number | Self::Integer => "",
      Self::Percent => "%",
      Self::Px => "px",
      Self::Cm => "cm",
      Self::Mm => "mm",
      Self::Q => "q",
      Self::In => "in",
      Self::Pt => "pt",
      Self::Pc => "pc",
      Self::Em => "em",
      Self::Rem => "rem",
      Self::Ex => "ex",
      Self::Cap => "cap",
      Self::Rcap => "rcap",
      Self::Ch => "ch",
      Self::Lh => "lh",
      Self::Rlh => "rlh",
      Self::Vw => "vw",
      Self::Vh => "vh",
      Self::Vi => "vi",
      Self::Vb => "vb",
      Self::Vmin => "vmin",
      Self::Vmax => "vmax",
      Self::Svw => "svw",
      Self::Svh => "svh",
      Self::Svi => "svi",
      Self::Svb => "svb",
      Self::Svmin => "svmin",
      Self::Svmax => "svmax",
      Self::Lvw => "lvw",
      Self::Lvh => "lvh",
      Self::Lvi => "lvi",
      Self::Lvb => "lvb",
      Self::Lvmin => "lvmin",
      Self::Lvmax => "lvmax",
      Self::Dvw => "dvw",
      Self::Dvh => "dvh",
      Self::Dvi => "dvi",
      Self::Dvb => "dvb",
      Self::Dvmin => "dvmin",
      Self::Dvmax => "dvmax",
      Self::Cqw => "cqw",
      Self::Cqh => "cqh",
      Self::Cqi => "cqi",
      Self::Cqb => "cqb",
      Self::Cqmin => "cqmin",
      Self::Cqmax => "cqmax",
      Self::Deg => "deg",
      Self::Rad => "rad",
      Self::Grad => "grad",
      Self::Turn => "turn",
      Self::S => "s",
      Self::Ms => "ms",
      Self::Hz => "hz",
      Self::Khz => "khz",
      Self::Dppx => "dppx",
      Self::X => "x",
      Self::Dpi => "dpi",
      Self::Dpcm => "dpcm",
    }
  }

  /// The category a literal of the unit computes to, Blink's `UnitCategory`.
  fn category(self) -> Category {
    match self.unit_category() {
      UnitCategory::Number => Category::Number,
      UnitCategory::Percent => Category::Percent,
      UnitCategory::Angle => Category::Angle,
      UnitCategory::Time => Category::Time,
      UnitCategory::Frequency => Category::Frequency,
      UnitCategory::Resolution => Category::Resolution,
      UnitCategory::Length | UnitCategory::Other => Category::Length,
    }
  }

  /// Blink's `CSSPrimitiveValue::UnitTypeToUnitCategory`.
  fn unit_category(self) -> UnitCategory {
    match self {
      Self::Number | Self::Integer => UnitCategory::Number,
      Self::Percent => UnitCategory::Percent,
      Self::Px | Self::Cm | Self::Mm | Self::Q | Self::In | Self::Pt | Self::Pc => {
        UnitCategory::Length
      }
      Self::Deg | Self::Rad | Self::Grad | Self::Turn => UnitCategory::Angle,
      Self::S | Self::Ms => UnitCategory::Time,
      Self::Hz | Self::Khz => UnitCategory::Frequency,
      Self::Dppx | Self::X | Self::Dpi | Self::Dpcm => UnitCategory::Resolution,
      _ => UnitCategory::Other,
    }
  }

  /// Blink's `CSSPrimitiveValue::IsResolution`.
  pub(crate) fn is_resolution(self) -> bool {
    self.unit_category() == UnitCategory::Resolution
  }

  /// Blink's `CSSNumericLiteralValue::IsComputationallyIndependent`, which only a unit of the font
  /// or a query container fails.
  pub(crate) fn is_computationally_independent(self) -> bool {
    !matches!(
      self,
      Self::Em
        | Self::Rem
        | Self::Ex
        | Self::Cap
        | Self::Rcap
        | Self::Ch
        | Self::Lh
        | Self::Rlh
        | Self::Cqw
        | Self::Cqh
        | Self::Cqi
        | Self::Cqb
        | Self::Cqmin
        | Self::Cqmax
    )
  }

  /// Blink's `CSSPrimitiveValue::IsRelativeUnit`.
  fn is_relative(self) -> bool {
    self == Self::Percent || (self.category() == Category::Length && !self.is_absolute())
  }

  fn is_absolute(self) -> bool {
    self.unit_category() == UnitCategory::Length
  }

  fn is_number(self) -> bool {
    matches!(self, Self::Number | Self::Integer)
  }

  /// Blink's `CSSPrimitiveValue::CanonicalUnit`, `None` for its `kUnknown`.
  fn canonical(self) -> Option<Self> {
    Self::canonical_for(self.unit_category())
  }

  /// Blink's `CanonicalUnitTypeForCategory`.
  fn canonical_for(category: UnitCategory) -> Option<Self> {
    match category {
      UnitCategory::Number => Some(Self::Number),
      UnitCategory::Length => Some(Self::Px),
      UnitCategory::Angle => Some(Self::Deg),
      UnitCategory::Time => Some(Self::S),
      UnitCategory::Frequency => Some(Self::Hz),
      UnitCategory::Resolution => Some(Self::Dppx),
      UnitCategory::Percent | UnitCategory::Other => None,
    }
  }

  /// Blink's `ConversionToCanonicalUnitsScaleFactor`.
  pub(crate) fn canonical_scale(self) -> f64 {
    match self {
      Self::Cm => PX_PER_CM,
      Self::Mm => PX_PER_MM,
      Self::Q => PX_PER_Q,
      Self::In => PX_PER_IN,
      Self::Pt => PX_PER_PT,
      Self::Pc => PX_PER_PC,
      Self::Rad => 180.0 / PI,
      Self::Grad => 0.9,
      Self::Turn => 360.0,
      Self::Ms => 0.001,
      Self::Khz => 1000.0,
      Self::Dpi => 1.0 / PX_PER_IN,
      Self::Dpcm => 1.0 / PX_PER_CM,
      _ => 1.0,
    }
  }

  /// Blink's `ResolvedUnitTypeForSimplification`, which counts an integer as a number.
  fn for_simplification(self) -> Self {
    if self == Self::Integer {
      Self::Number
    } else {
      self
    }
  }
}

/// How a tree's lengths resolve, Blink's `CSSLengthResolver`.
#[derive(Clone, Copy)]
enum Lengths<'a> {
  /// Absolute lengths alone, in CSS px, as a value without an element resolves them.
  Absolute,
  /// Every length against an element's sizing, in device px.
  Device(&'a SizingContext),
  /// Every length against an element's sizing, in CSS px.
  Css(&'a SizingContext),
}

impl Lengths<'_> {
  /// The lengths in CSS px, Blink's `CSSToLengthConversionData::Unzoomed`.
  fn unzoomed(self) -> Self {
    match self {
      Self::Device(sizing) => Self::Css(sizing),
      lengths => lengths,
    }
  }

  /// The factor CSS px scale by, Blink's `CSSLengthResolver::Zoom`.
  fn zoom(self) -> f64 {
    match self {
      Self::Device(sizing) => f64::from(sizing.viewport.effective_dpr()),
      Self::Absolute | Self::Css(_) => 1.0,
    }
  }

  /// `value` of the length `unit` in px, Blink's `ZoomedComputedPixels`, or `None` for a relative
  /// unit without an element.
  fn px(self, value: f64, unit: Unit) -> Option<f64> {
    if unit.is_absolute() {
      return Some(value * unit.canonical_scale() * self.zoom());
    }

    let sizing = match self {
      Self::Absolute => return None,
      Self::Device(sizing) | Self::Css(sizing) => sizing,
    };
    let basis = |device_px: f32| {
      f64::from(match self {
        Self::Css(_) => sizing.to_css(device_px),
        _ => device_px,
      })
    };
    let viewport_width = || basis(sizing.viewport.unit_width()) / 100.0;
    let viewport_height = || basis(sizing.viewport.unit_height()) / 100.0;
    let container_width = || basis(sizing.query_container_width()) / 100.0;
    let container_height = || basis(sizing.query_container_height()) / 100.0;

    Some(
      value
        * match unit {
          Unit::Em => basis(sizing.font_size),
          Unit::Rem => basis(sizing.rem_basis()),
          Unit::Ex => basis(sizing.ex_basis()),
          Unit::Cap => basis(sizing.cap_basis()),
          Unit::Rcap => basis(sizing.root_cap_basis()),
          Unit::Ch => basis(sizing.ch_basis()),
          Unit::Lh => basis(sizing.lh_basis()),
          Unit::Rlh => basis(sizing.root_line_height_basis()),
          // A render has no retractable UA chrome, so Blink's small, large and dynamic viewports
          // are one size, and horizontal-tb, the only writing mode takumi lays out, puts the
          // inline axis across.
          Unit::Vw
          | Unit::Vi
          | Unit::Svw
          | Unit::Svi
          | Unit::Lvw
          | Unit::Lvi
          | Unit::Dvw
          | Unit::Dvi => viewport_width(),
          Unit::Vh
          | Unit::Vb
          | Unit::Svh
          | Unit::Svb
          | Unit::Lvh
          | Unit::Lvb
          | Unit::Dvh
          | Unit::Dvb => viewport_height(),
          Unit::Vmin | Unit::Svmin | Unit::Lvmin | Unit::Dvmin => {
            viewport_width().min(viewport_height())
          }
          Unit::Vmax | Unit::Svmax | Unit::Lvmax | Unit::Dvmax => {
            viewport_width().max(viewport_height())
          }
          Unit::Cqw | Unit::Cqi => container_width(),
          Unit::Cqh | Unit::Cqb => container_height(),
          Unit::Cqmin => container_width().min(container_height()),
          Unit::Cqmax => container_width().max(container_height()),
          _ => return None,
        },
    )
  }
}

/// The type a node computes to, Blink's `CalculationResultCategory`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Category {
  Number,
  Length,
  Percent,
  /// A length and a percentage of one.
  LengthFunction,
  Angle,
  /// An angle and a percentage of one.
  PercentAngle,
  Time,
  Frequency,
  Resolution,
  /// The `none` of a `clamp()` bound.
  Ident,
  /// A product of types no property takes, such as `1px * 1px`.
  Intermediate,
  Other,
}

/// A base type of [`MathType`], percentages last as Blink's `CSSMathType::BaseType` orders them.
/// Blink's `kFlex` is left out, since no math function takes a flex.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum BaseType {
  Length,
  Angle,
  Time,
  Frequency,
  Resolution,
  Percent,
}

const BASE_TYPES: [BaseType; 6] = [
  BaseType::Length,
  BaseType::Angle,
  BaseType::Time,
  BaseType::Frequency,
  BaseType::Resolution,
  BaseType::Percent,
];

/// The base types a percentage may resolve against, in the order Blink tries them as hints.
const NON_PERCENT_BASE_TYPES: [BaseType; 5] = [
  BaseType::Length,
  BaseType::Angle,
  BaseType::Time,
  BaseType::Frequency,
  BaseType::Resolution,
];

/// The power of each base type a calculation has, and the type its percentages resolve against,
/// Blink's `CSSMathType`.
/// <https://drafts.csswg.org/css-values-4/#determine-the-type-of-a-calculation>
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
struct MathType {
  powers: [i8; 6],
  percent_hint: Option<BaseType>,
}

impl MathType {
  /// The type of a node of `category`, `None` for one without a type.
  fn from_category(category: Category) -> Option<Self> {
    let mut ty = Self::default();
    let base = match category {
      Category::Number => return Some(ty),
      Category::Length | Category::LengthFunction => BaseType::Length,
      Category::Percent => BaseType::Percent,
      Category::Angle | Category::PercentAngle => BaseType::Angle,
      Category::Time => BaseType::Time,
      Category::Frequency => BaseType::Frequency,
      Category::Resolution => BaseType::Resolution,
      Category::Ident | Category::Intermediate | Category::Other => return None,
    };

    ty.powers[base as usize] = 1;
    ty.percent_hint = match category {
      Category::LengthFunction => Some(BaseType::Length),
      Category::PercentAngle => Some(BaseType::Angle),
      _ => None,
    };
    Some(ty)
  }

  /// The type of `node`, Blink's `CSSMathType(const CSSMathExpressionNode&)`.
  fn of(node: &Node) -> Option<Self> {
    let operation = node.as_operation();

    if let Some(operation) = operation
      && operation.operator.is_arithmetic()
    {
      return Some(operation.ty);
    }

    let mut ty = Self::from_category(node.category())?;
    let Some(operation) = operation else {
      return Some(ty);
    };

    if node.category() != Category::Number {
      return Some(ty);
    }

    // A math function that returns a number keeps the percent hint of its arguments.
    let mut operands = operation.operands.iter().map(Self::of);
    let Some(Some(mut operands_type)) = operands.next() else {
      return Some(ty);
    };

    for operand in operands {
      match operand.and_then(|operand| operands_type.add(operand)) {
        Some(sum) => operands_type = sum,
        None => return Some(ty),
      }
    }
    ty.percent_hint = operands_type.guessed_percent_hint();
    Some(ty)
  }

  /// Blink's `CSSMathType::Category`.
  fn category(self) -> Category {
    let mut base = None;
    let mut sum: i16 = 0;

    for (index, &power) in self.powers.iter().enumerate() {
      if power == 0 {
        continue;
      }
      if sum != 0 {
        if BASE_TYPES[index] != BaseType::Percent {
          return Category::Intermediate;
        }

        // Percentages combined with exactly one other base type resolve against it.
        sum += i16::from(power);
        break;
      }
      base = Some(BASE_TYPES[index]);
      sum += i16::from(power);
    }

    if sum == 0 {
      return Category::Number;
    }
    if sum != 1 {
      return Category::Intermediate;
    }
    if self.percent_hint.is_some() {
      return if self.power(BaseType::Length) != 0 {
        Category::LengthFunction
      } else if self.power(BaseType::Angle) != 0 {
        Category::PercentAngle
      } else {
        Category::Other
      };
    }

    match base {
      Some(BaseType::Length) => Category::Length,
      Some(BaseType::Angle) => Category::Angle,
      Some(BaseType::Time) => Category::Time,
      Some(BaseType::Frequency) => Category::Frequency,
      Some(BaseType::Resolution) => Category::Resolution,
      Some(BaseType::Percent) => Category::Percent,
      None => Category::Number,
    }
  }

  fn is_intermediate(self) -> bool {
    self.category() == Category::Intermediate
  }

  fn power(self, base: BaseType) -> i8 {
    self.powers[base as usize]
  }

  /// Blink's `GuessedPercentHint`.
  fn guessed_percent_hint(self) -> Option<BaseType> {
    if self.percent_hint.is_some() {
      return self.percent_hint;
    }
    if self.power(BaseType::Percent) == 0 {
      return None;
    }

    let mut hint = None;

    for base in NON_PERCENT_BASE_TYPES {
      if self.power(base) == 0 {
        continue;
      }
      if hint.is_some() {
        return None;
      }
      hint = Some(base);
    }
    hint
  }

  /// Blink's `ApplyHint`.
  fn apply_hint(&mut self, hint: BaseType) {
    if self.percent_hint.is_some() {
      return;
    }

    self.percent_hint = Some(hint);
    if hint != BaseType::Percent {
      self.powers[hint as usize] =
        self.powers[hint as usize].wrapping_add(self.power(BaseType::Percent));
      self.powers[BaseType::Percent as usize] = 0;
    }
  }

  /// Both types with each other's percent hint, or `None` when their hints differ.
  fn with_shared_hint(mut self, mut other: Self) -> Option<(Self, Self)> {
    match (self.percent_hint, other.percent_hint) {
      (Some(hint), Some(other_hint)) if hint != other_hint => return None,
      (Some(hint), None) => other.apply_hint(hint),
      (None, Some(hint)) => self.apply_hint(hint),
      _ => {}
    }
    Some((self, other))
  }

  /// The type of a sum, Blink's `operator+`.
  /// <https://drafts.csswg.org/css-typed-om-1/#cssnumericvalue-add-two-types>
  fn add(self, other: Self) -> Option<Self> {
    let (first, second) = self.with_shared_hint(other)?;

    if first == second {
      return Some(first);
    }

    let has_percent = |ty: Self| ty.power(BaseType::Percent) != 0;
    let has_other = |ty: Self| {
      NON_PERCENT_BASE_TYPES
        .iter()
        .any(|&base| ty.power(base) != 0)
    };

    if !((has_percent(first) || has_percent(second)) && (has_other(first) || has_other(second))) {
      return None;
    }

    NON_PERCENT_BASE_TYPES.into_iter().find_map(|hint| {
      let (mut first, mut second) = (first, second);

      first.apply_hint(hint);
      second.apply_hint(hint);
      (first == second).then_some(first)
    })
  }

  /// The type of a product, Blink's `operator*`.
  fn multiply(self, other: Self) -> Option<Self> {
    let (mut first, second) = self.with_shared_hint(other)?;

    for (power, other) in first.powers.iter_mut().zip(second.powers) {
      *power = power.wrapping_add(other);
    }
    Some(first)
  }

  fn invert(mut self) -> Self {
    for power in &mut self.powers {
      *power = power.wrapping_neg();
    }
    self
  }
}

/// An operator of a math expression, Blink's `CSSMathOperator` and the `CalculationOperator` a
/// computed value keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Operator {
  Add,
  Subtract,
  Multiply,
  /// Only an argument to [`Node::arithmetic`], which multiplies by the inverse instead.
  Divide,
  /// `1 / x`.
  Invert,
  Min,
  Max,
  Clamp,
  Step(Step),
  Log,
  Exp,
  Sqrt,
  Pow,
  Hypot,
  Abs,
  Sign,
  Trigonometric(Trigonometric),
}

impl Operator {
  fn is_add_or_subtract(self) -> bool {
    matches!(self, Self::Add | Self::Subtract)
  }

  fn is_multiply_or_divide(self) -> bool {
    matches!(self, Self::Multiply | Self::Divide)
  }

  fn is_arithmetic(self) -> bool {
    self.is_add_or_subtract() || self.is_multiply_or_divide() || self == Self::Invert
  }

  /// Blink's `CSSMathExpressionOperation::IsMathFunction`: a function that serializes without a
  /// `calc()` around it.
  fn is_math_function(self) -> bool {
    matches!(
      self,
      Self::Min | Self::Max | Self::Clamp | Self::Step(_) | Self::Hypot | Self::Abs | Self::Sign
    )
  }

  /// Blink's `ToString` of the operator.
  fn name(self) -> &'static str {
    match self {
      Self::Add => "+",
      Self::Subtract => "-",
      Self::Multiply => "*",
      Self::Divide => "/",
      Self::Invert => "",
      Self::Min => "min",
      Self::Max => "max",
      Self::Clamp => "clamp",
      Self::Step(Step::Round(_)) => "round",
      Self::Step(Step::Mod) => "mod",
      Self::Step(Step::Rem) => "rem",
      Self::Log => "log",
      Self::Exp => "exp",
      Self::Sqrt => "sqrt",
      Self::Pow => "pow",
      Self::Hypot => "hypot",
      Self::Abs => "abs",
      Self::Sign => "sign",
      Self::Trigonometric(Trigonometric::Sin) => "sin",
      Self::Trigonometric(Trigonometric::Cos) => "cos",
      Self::Trigonometric(Trigonometric::Tan) => "tan",
      Self::Trigonometric(Trigonometric::Asin) => "asin",
      Self::Trigonometric(Trigonometric::Acos) => "acos",
      Self::Trigonometric(Trigonometric::Atan) => "atan",
      Self::Trigonometric(Trigonometric::Atan2) => "atan2",
    }
  }

  /// Whether a number argument counts as radians, Blink's `ShouldConvertRad2DegForOperator`.
  fn takes_radians(self) -> bool {
    matches!(self, Self::Trigonometric(function) if function.takes_angle())
  }

  /// The operator on `values`, Blink's `EvaluateOperator`, at precision `T`.
  pub(crate) fn evaluate<T: Precision>(self, values: &[T]) -> T {
    if let Some(&nan) = values.iter().find(|value| value.is_nan()) {
      return nan;
    }

    let first = values.first().copied().unwrap_or(T::NAN);
    let second = || values.get(1).copied().unwrap_or(T::NAN);

    match self {
      Self::Add => first + second(),
      Self::Subtract => first - second(),
      Self::Multiply => first * second(),
      Self::Divide => first / second(),
      Self::Invert => T::ONE / first,
      Self::Min => values.iter().fold(first, |minimum, &value| {
        if minimum == T::ZERO
          && value == T::ZERO
          && minimum.is_sign_negative() != value.is_sign_negative()
        {
          -T::ZERO
        } else if value < minimum {
          value
        } else {
          minimum
        }
      }),
      Self::Max => values.iter().fold(first, |maximum, &value| {
        if maximum == T::ZERO
          && value == T::ZERO
          && maximum.is_sign_negative() != value.is_sign_negative()
        {
          T::ZERO
        } else if maximum < value {
          value
        } else {
          maximum
        }
      }),
      Self::Clamp => {
        let (min, value, max) = (first, second(), values.get(2).copied().unwrap_or(T::NAN));
        let mut minimum = if max < value { max } else { value };

        if value == T::ZERO && max == T::ZERO && !value.is_sign_negative() && max.is_sign_negative()
        {
          minimum = -T::ZERO;
        }

        let mut maximum = if min < minimum { minimum } else { min };

        if min == T::ZERO
          && minimum == T::ZERO
          && min.is_sign_negative()
          && !minimum.is_sign_negative()
        {
          maximum = T::ZERO;
        }
        maximum
      }
      Self::Step(step) => step.evaluate(first, second()),
      Self::Exp => first.exp(),
      Self::Log => log(first, values.get(1).copied()),
      Self::Sqrt => first.sqrt(),
      Self::Hypot => values
        .iter()
        .fold(T::ZERO, |value, &operand| hypot_step(value, operand)),
      Self::Abs => first.abs(),
      Self::Sign => sign(first),
      Self::Pow => pow(first, second()),
      Self::Trigonometric(function) => function.evaluate(first, values.get(1).copied()),
    }
  }
}

/// A node of a math expression tree, Blink's `CSSMathExpressionNode`.
#[derive(Debug, Clone, PartialEq)]
enum Node {
  /// Blink's `CSSMathExpressionNumericLiteral`.
  Literal(Literal),
  /// Blink's `CSSMathExpressionKeywordLiteral`.
  Keyword(Keyword),
  /// Blink's `CSSMathExpressionOperation`.
  Operation(Box<Operation>),
}

/// A number in a unit.
#[derive(Debug, Clone, Copy)]
struct Literal {
  value: f64,
  unit: Unit,
}

impl PartialEq for Literal {
  /// Blink's `CSSNumericLiteralValue::Equals`.
  fn eq(&self, other: &Self) -> bool {
    self.unit == other.unit && equals_preserving_zero_sign(self.value, other.value)
  }
}

/// A keyword a math expression takes.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Keyword {
  /// A relative colour's channel: its index among the channels, alpha last, and its name.
  Channel(usize, &'static str),
  /// The `none` of a `clamp()` bound.
  None,
}

/// An operator and its operands.
#[derive(Debug, Clone)]
struct Operation {
  operator: Operator,
  operands: Vec<Node>,
  category: Category,
  /// The type of an arithmetic operation.
  ty: MathType,
  /// Blink's `kIsNestedCalc`: the operation sits in parentheses, so a sum outside it does not
  /// flatten into it with the same signs.
  nested: bool,
  /// Blink's `has_nested_intermediate_result_`: the operation, or an arithmetic operand, has a
  /// type no property takes, so its terms do not combine.
  has_nested_intermediate: bool,
}

impl PartialEq for Operation {
  /// Blink's `CSSMathExpressionOperation::operator==`.
  fn eq(&self, other: &Self) -> bool {
    self.operator == other.operator && self.operands == other.operands
  }
}

impl Literal {
  /// Blink's `CSSMathExpressionNumericLiteral` constructor, which converts a dimension to its
  /// canonical unit when it can.
  /// <https://drafts.csswg.org/css-values-4/#calc-simplification>
  fn new(value: f64, unit: Unit) -> Self {
    let literal = Self { value, unit };

    match unit.canonical() {
      Some(canonical) if !unit.is_number() && literal.can_eagerly_simplify() => Self {
        value: value * unit.canonical_scale(),
        unit: canonical,
      },
      _ => literal,
    }
  }

  fn category(self) -> Category {
    self.unit.category()
  }

  /// Blink's `CanEagerlySimplify` of a literal.
  fn can_eagerly_simplify(self) -> bool {
    match self.category() {
      Category::Number
      | Category::Angle
      | Category::Time
      | Category::Frequency
      | Category::Resolution => true,
      Category::Length => !self.unit.is_relative(),
      _ => false,
    }
  }

  /// Blink's `ComputeValueInCanonicalUnit` without an element.
  fn canonical_value(self) -> Option<f64> {
    match self.category() {
      Category::Number | Category::Percent => Some(self.value),
      Category::Length if self.unit.is_relative() => None,
      _ => Some(self.value * self.unit.canonical_scale()),
    }
  }

  /// The literal as a computed value treats it, Blink's `ToPixelsAndPercent` of one.
  fn to_pixels_and_percent(self, lengths: Lengths<'_>) -> Option<PixelsAndPercent> {
    Some(match self.category() {
      Category::Length => PixelsAndPercent::pixels(lengths.px(self.value, self.unit)? as f32),
      Category::Percent => PixelsAndPercent {
        pixels: 0.0,
        percent: self.value as f32,
        has_explicit_pixels: false,
        has_explicit_percent: true,
      },
      // A number takes the place of px, scaled as px are.
      Category::Number => PixelsAndPercent::pixels(
        (f64::from(clamp_to_f32(clamp_double(self.value))) * lengths.zoom()) as f32,
      ),
      // An angle takes the place of px, so a relative colour's hue converts.
      Category::Angle => PixelsAndPercent::pixels(clamp_to_f32(clamp_double(self.value))),
      _ => return None,
    })
  }
}

impl ToCss for Literal {
  /// Blink's `CSSNumericLiteralValue::CustomCSSText`.
  fn to_css<W: Write>(&self, dest: &mut W) -> fmt::Result {
    if self.unit == Unit::Integer {
      return write!(dest, "{}", self.value as i32);
    }

    write!(
      dest,
      "{}",
      NumericLiteral::new(self.value, self.unit.name())
    )
  }
}

/// Blink's `CSSValueClampingUtils::ClampDouble`: NaN as 0, and an infinity as the largest double.
pub(crate) fn clamp_double(value: f64) -> f64 {
  if value.is_nan() {
    0.0
  } else {
    value.clamp(f64::MIN, f64::MAX)
  }
}

impl Operation {
  /// A node of the operation, Blink's `CSSMathExpressionOperation` constructor.
  fn node(category: Category, operands: Vec<Node>, operator: Operator, ty: MathType) -> Node {
    let has_nested_intermediate = ty.is_intermediate()
      || (operator.is_arithmetic()
        && (operands.first().is_some_and(Node::has_nested_intermediate)
          || operands.last().is_some_and(Node::has_nested_intermediate)));

    Node::Operation(Box::new(Self {
      operator,
      operands,
      category,
      ty,
      nested: false,
      has_nested_intermediate,
    }))
  }

  /// The operator on the value `value` gives each operand, a number taken as radians where the
  /// operator takes an angle.
  fn evaluate_with(&self, mut value: impl FnMut(&Node) -> Option<f64>) -> Option<f64> {
    let values = self
      .operands
      .iter()
      .map(|operand| {
        let value = value(operand)?;

        Some(
          if self.operator.takes_radians() && operand.category() == Category::Number {
            rad_to_deg(value)
          } else {
            value
          },
        )
      })
      .collect::<Option<Vec<_>>>()?;

    Some(self.operator.evaluate(&values))
  }

  /// Whether every operand is a literal, Blink's `AllOperandsAreNumeric`.
  fn all_operands_are_numeric(&self) -> bool {
    self
      .operands
      .iter()
      .all(|operand| matches!(operand, Node::Literal(_)))
  }
}

impl Node {
  fn literal(value: f64, unit: Unit) -> Self {
    Self::Literal(Literal::new(value, unit))
  }

  fn category(&self) -> Category {
    match self {
      Self::Literal(literal) => literal.category(),
      Self::Keyword(Keyword::Channel(..)) => Category::Number,
      Self::Keyword(Keyword::None) => Category::Ident,
      Self::Operation(operation) => operation.category,
    }
  }

  fn as_literal(&self) -> Option<Literal> {
    match self {
      Self::Literal(literal) => Some(*literal),
      _ => None,
    }
  }

  fn as_operation(&self) -> Option<&Operation> {
    match self {
      Self::Operation(operation) => Some(operation),
      _ => None,
    }
  }

  /// A literal that is a number, the side of a product Blink's `GetNumericLiteralSide` looks for.
  fn as_number_literal(&self) -> Option<f64> {
    self
      .as_literal()
      .filter(|literal| literal.category() == Category::Number)
      .map(|literal| literal.value)
  }

  fn has_nested_intermediate(&self) -> bool {
    self
      .as_operation()
      .is_some_and(|operation| operation.has_nested_intermediate)
  }

  fn set_nested(&mut self) {
    if let Self::Operation(operation) = self {
      operation.nested = true;
    }
  }

  /// Blink's `Copy`, which leaves the nesting behind.
  fn copy(&self) -> Self {
    let mut copy = self.clone();

    if let Self::Operation(operation) = &mut copy {
      operation.nested = false;
    }
    copy
  }

  /// Blink's `InvolvesLayout`.
  fn involves_layout(&self) -> bool {
    matches!(
      self.category(),
      Category::Percent | Category::LengthFunction
    ) || self
      .as_operation()
      .is_some_and(|operation| operation.operands.iter().any(Self::involves_layout))
  }

  /// Blink's `HasPercentage`.
  fn has_percentage(&self) -> bool {
    match self.category() {
      Category::Percent => true,
      Category::LengthFunction => self
        .as_operation()
        .is_some_and(|operation| operation.operands.iter().any(Self::has_percentage)),
      _ => false,
    }
  }

  /// Blink's `CanEagerlySimplify`: a literal whose value is known while it parses.
  fn can_eagerly_simplify(&self) -> bool {
    !self.involves_layout() && self.as_literal().is_some_and(Literal::can_eagerly_simplify)
  }

  fn all_can_eagerly_simplify(nodes: &[Self]) -> bool {
    nodes.iter().all(Self::can_eagerly_simplify)
  }

  /// The literal's value in its canonical unit, Blink's `ComputeValueInCanonicalUnit` of one.
  fn canonical_value(&self) -> Option<f64> {
    self.as_literal()?.canonical_value()
  }

  /// Blink's `IsClampKeywordLiteral`.
  fn is_clamp_none(&self) -> bool {
    matches!(self, Self::Keyword(Keyword::None))
  }

  /// Blink's `IsMathFunction`.
  fn is_math_function(&self) -> bool {
    self
      .as_operation()
      .is_some_and(|operation| operation.operator.is_math_function())
  }

  /// `left operator right` as an expression parses it: simplified, then its terms combined.
  fn parsed(left: Self, right: Self, operator: Operator) -> Option<Self> {
    let result = Self::arithmetic_simplified(left, right, operator)?;
    let combines = result.as_operation().is_some_and(|operation| {
      !operation.has_nested_intermediate
        && if operator.is_add_or_subtract() {
          operation.operator.is_add_or_subtract()
        } else {
          operation.operator.is_multiply_or_divide()
        }
    });

    if combines {
      return simplify_sum_or_product(&result);
    }
    Some(result)
  }

  /// Blink's `CreateArithmeticOperation`: the operation unsimplified, or `None` when the types
  /// cannot combine.
  fn arithmetic(left: Self, right: Self, operator: Operator) -> Option<Self> {
    let ty = determine_type(&left, &right, operator)?;
    let category = ty.category();

    if category == Category::Other {
      return None;
    }

    // `a / b` multiplies by the inverse of `b`, and `1 / b` is the inverse alone.
    let (right, operator) = if operator == Operator::Divide {
      let inverted = Self::invert(right)?;

      if left.as_number_literal() == Some(1.0) {
        return Some(inverted);
      }
      (inverted, Operator::Multiply)
    } else {
      (right, operator)
    };

    Some(Operation::node(category, vec![left, right], operator, ty))
  }

  /// Blink's `CreateInvertFunction`.
  /// <https://drafts.csswg.org/css-values-4/#serialize-a-calculation-tree>
  fn invert(operand: Self) -> Option<Self> {
    if operand.category() == Category::Number
      && let Some(value) = operand.canonical_value()
      && value != 0.0
    {
      return Some(Self::literal(1.0 / value, Unit::Number));
    }

    if let Self::Operation(operation) = &operand
      && operation.operator == Operator::Invert
    {
      return Some(operation.operands[0].copy());
    }

    let ty = MathType::of(&operand)?.invert();
    let category = if operand.category() == Category::Number {
      Category::Number
    } else {
      Category::Intermediate
    };

    Some(Operation::node(
      category,
      vec![operand],
      Operator::Invert,
      ty,
    ))
  }

  /// Blink's `CreateArithmeticOperationSimplified`: the operation, its literals computed when
  /// their types allow.
  fn arithmetic_simplified(left: Self, right: Self, operator: Operator) -> Option<Self> {
    // `none` is a whole `clamp()` bound, never a term.
    if left.is_clamp_none() || right.is_clamp_none() {
      return None;
    }

    if let Some(distributed) = maybe_distribute(&left, &right, operator) {
      return distributed;
    }

    let (Some(left_literal), Some(right_literal)) = (left.as_literal(), right.as_literal()) else {
      return Self::arithmetic(left, right, operator);
    };

    if !can_simplify_arithmetic(&left, &right, operator) {
      return Self::arithmetic(left, right, operator);
    }

    let (left_category, right_category) = (left.category(), right.category());

    if left_category == Category::Number && right_category == Category::Number {
      return Some(Self::literal(
        operator.evaluate(&[left_literal.value, right_literal.value]),
        Unit::Number,
      ));
    }

    if operator.is_add_or_subtract() {
      if left_category == right_category {
        let left_unit = left_literal.unit.for_simplification();
        let right_unit = right_literal.unit.for_simplification();

        if left_unit == right_unit {
          return Some(Self::literal(
            operator.evaluate(&[left_literal.value, right_literal.value]),
            left_unit,
          ));
        }

        let category = left_unit.unit_category();

        if category != UnitCategory::Other
          && category == right_unit.unit_category()
          && let Some(canonical) = Unit::canonical_for(category)
        {
          return Some(Self::literal(
            operator.evaluate(&[
              left_literal.value * left_unit.canonical_scale(),
              right_literal.value * right_unit.canonical_scale(),
            ]),
            canonical,
          ));
        }
      }
    } else {
      if right_category != Category::Number && operator == Operator::Divide {
        return None;
      }

      let (number, other) = if left_category == Category::Number {
        (left_literal.value, right_literal)
      } else if right_category == Category::Number {
        (right_literal.value, left_literal)
      } else {
        return Self::arithmetic(left, right, operator);
      };

      return Some(Self::literal(
        operator.evaluate(&[other.value, number]),
        other.unit.for_simplification(),
      ));
    }

    Self::arithmetic(left, right, operator)
  }

  /// Blink's `CreateComparisonFunction` of `min()`, `max()` and `clamp()`.
  fn comparison(operands: Vec<Self>, operator: Operator) -> Option<Self> {
    if operator == Operator::Clamp
      && let Some(simplified) = simplify_clamp(&operands)
    {
      return simplified;
    }

    let category = comparison_category(&operands);

    if category == Category::Other {
      return None;
    }

    if Self::all_can_eagerly_simplify(&operands) {
      return Self::computed(&operands, |values| operator.evaluate(values));
    }

    if operands.len() == 1 {
      return operands.first().map(Self::copy);
    }

    Some(Operation::node(
      category,
      operands,
      operator,
      MathType::default(),
    ))
  }

  /// A literal of `compute` on the canonical values of `operands`, in the first one's canonical
  /// unit.
  fn computed(operands: &[Self], compute: impl FnOnce(&[f64]) -> f64) -> Option<Self> {
    let values = operands
      .iter()
      .map(Self::canonical_value)
      .collect::<Option<Vec<_>>>()?;
    let unit = operands.first()?.as_literal()?.unit.canonical()?;

    Some(Self::literal(compute(&values), unit))
  }

  /// Blink's `CreateTrigonometricFunction`.
  fn trigonometric(operands: Vec<Self>, function: Trigonometric) -> Option<Self> {
    let number_output = function.takes_angle();
    let first_category = operands.first()?.category();

    if let [_] = operands[..] {
      let valid = if number_output {
        matches!(first_category, Category::Number | Category::Angle)
      } else {
        first_category == Category::Number
      };

      if !valid {
        return None;
      }
    } else if operands.last()?.category() != first_category {
      return None;
    }

    if !Self::all_can_eagerly_simplify(&operands) {
      let category = if number_output {
        Category::Number
      } else {
        Category::Angle
      };

      return Some(Operation::node(
        category,
        operands,
        Operator::Trigonometric(function),
        MathType::default(),
      ));
    }

    let mut a = operands[0].canonical_value()?;

    if number_output && first_category == Category::Number {
      a = rad_to_deg(a);
    }

    let b = (function == Trigonometric::Atan2)
      .then(|| operands.last().and_then(Self::canonical_value))
      .flatten();
    let unit = if number_output {
      Unit::Number
    } else {
      Unit::Deg
    };

    Some(Self::literal(function.evaluate(a, b), unit))
  }

  /// Blink's `CreateSteppedValueFunction` of `round()`, `mod()` and `rem()`.
  fn stepped(operands: Vec<Self>, step: Step) -> Option<Self> {
    let category = comparison_category(&operands);

    if category == Category::Other {
      return None;
    }
    if Self::all_can_eagerly_simplify(&operands) {
      return Self::computed(&operands, |values| step.evaluate(values[0], values[1]));
    }

    Some(Operation::node(
      category,
      operands,
      Operator::Step(step),
      MathType::default(),
    ))
  }

  /// Blink's `CreateExponentialFunction` of `pow()`, `sqrt()`, `hypot()`, `log()` and `exp()`.
  fn exponential(operands: Vec<Self>, operator: Operator) -> Option<Self> {
    let first = operands.first()?;

    if first.category() == Category::Intermediate {
      return None;
    }

    let as_number = |node: &Self| {
      (node.category() == Category::Number)
        .then(|| node.as_literal().map(|literal| literal.value))
        .flatten()
    };
    let operation = |category, operands| {
      Some(Operation::node(
        category,
        operands,
        operator,
        MathType::default(),
      ))
    };

    let value = match operator {
      Operator::Pow => {
        let category = comparison_category(&operands);

        if category != Category::Number {
          return None;
        }
        if !Self::all_can_eagerly_simplify(&operands) {
          return operation(category, operands);
        }

        pow(
          operands[0].canonical_value()?,
          operands[1].canonical_value()?,
        )
      }
      Operator::Sqrt => {
        if !first.can_eagerly_simplify() {
          return operation(first.category(), operands);
        }

        as_number(first)?.sqrt()
      }
      Operator::Hypot => {
        let category = comparison_category(&operands);

        if category == Category::Other {
          return None;
        }
        if !Self::all_can_eagerly_simplify(&operands) {
          return operation(category, operands);
        }

        return Self::computed(&operands, |values| operator.evaluate(values));
      }
      Operator::Log => {
        if first.category() != Category::Number || operands.last()?.category() != Category::Number {
          return None;
        }
        if !Self::all_can_eagerly_simplify(&operands) {
          return operation(Category::Number, operands);
        }

        let base = match &operands[1..] {
          [] => None,
          [base] => Some(as_number(base)?),
          _ => return None,
        };

        log(as_number(first)?, base)
      }
      Operator::Exp => {
        if !first.can_eagerly_simplify() {
          return operation(Category::Number, operands);
        }

        as_number(first)?.exp()
      }
      _ => return None,
    };

    Some(Self::literal(value, Unit::Number))
  }

  /// Blink's `CreateSignRelatedFunction` of `abs()` and `sign()`.
  fn sign_related(operands: Vec<Self>, operator: Operator) -> Option<Self> {
    let operand = operands.first()?;

    if MathType::of(operand).is_some_and(MathType::is_intermediate) {
      return None;
    }

    let eager = operand.can_eagerly_simplify();

    match operator {
      Operator::Abs if eager => Some(Self::literal(
        operand.canonical_value()?.abs(),
        operand.as_literal()?.unit,
      )),
      Operator::Abs => Some(Operation::node(
        operand.category(),
        operands,
        operator,
        MathType::default(),
      )),
      Operator::Sign if eager => Some(Self::literal(
        sign(operand.canonical_value()?),
        Unit::Number,
      )),
      Operator::Sign => Some(Operation::node(
        Category::Number,
        operands,
        operator,
        MathType::default(),
      )),
      _ => None,
    }
  }

  /// Blink's `ComputeDouble`: the value in the canonical unit of its category, each length as
  /// `lengths` resolves it and each channel keyword as `channel` gives it.
  fn compute(&self, lengths: Lengths<'_>, channel: &dyn Fn(usize) -> Option<f64>) -> Option<f64> {
    match self {
      Self::Literal(literal) if literal.category() == Category::Length => {
        lengths.px(literal.value, literal.unit)
      }
      Self::Literal(literal) => literal.canonical_value(),
      Self::Keyword(Keyword::Channel(index, _)) => channel(*index),
      Self::Keyword(Keyword::None) => None,
      Self::Operation(operation) => {
        operation.evaluate_with(|operand| operand.compute(lengths, channel))
      }
    }
  }

  /// Blink's `ComputeValueInCanonicalUnit` against `lengths`: as [`Self::compute`], but `None`
  /// when an operation's category has no canonical unit, such as a length and a percentage.
  fn compute_in_canonical_unit(&self, lengths: Lengths<'_>) -> Option<f64> {
    let Self::Operation(operation) = self else {
      return self.compute(lengths, &|_| None);
    };

    if !matches!(
      operation.category,
      Category::Number
        | Category::Length
        | Category::Percent
        | Category::Angle
        | Category::Time
        | Category::Frequency
        | Category::Resolution
        | Category::Intermediate
    ) {
      return None;
    }

    operation.evaluate_with(|operand| operand.compute_in_canonical_unit(lengths))
  }

  /// Blink's `ToPixelsAndPercent`: the node as px and a percentage, when only sums and products
  /// by a number make it up.
  fn to_pixels_and_percent(&self, lengths: Lengths<'_>) -> Option<PixelsAndPercent> {
    let operation = match self {
      Self::Literal(literal) => return literal.to_pixels_and_percent(lengths),
      Self::Keyword(_) => return None,
      Self::Operation(operation) => operation,
    };
    let [left, right] = &operation.operands[..] else {
      return None;
    };

    match operation.operator {
      Operator::Add => {
        Some(left.to_pixels_and_percent(lengths)? + right.to_pixels_and_percent(lengths)?)
      }
      Operator::Subtract => {
        Some(left.to_pixels_and_percent(lengths)? - right.to_pixels_and_percent(lengths)?)
      }
      Operator::Multiply => {
        let (number, other) = match (left.as_number_literal(), right.as_number_literal()) {
          (Some(number), _) => (number, right),
          (None, Some(number)) => (number, left),
          (None, None) => return None,
        };

        Some(other.to_pixels_and_percent(lengths)?.scale(number as f32))
      }
      _ => None,
    }
  }

  /// Blink's `ToCalculationExpression`.
  fn to_calculation(&self, lengths: Lengths<'_>) -> Option<CalculationNode> {
    let operation = match self {
      Self::Literal(literal) if literal.category() == Category::Number => {
        return Some(CalculationNode::Number(literal.value as f32));
      }
      Self::Literal(literal)
        if matches!(
          literal.category(),
          Category::Time | Category::Frequency | Category::Resolution
        ) =>
      {
        return Some(CalculationNode::Number(literal.canonical_value()? as f32));
      }
      Self::Literal(literal) => {
        return literal
          .to_pixels_and_percent(lengths)
          .map(CalculationNode::PixelsAndPercent);
      }
      Self::Keyword(Keyword::Channel(index, name)) => {
        return Some(CalculationNode::ColorChannel(*index, name));
      }
      Self::Keyword(Keyword::None) => return None,
      Self::Operation(operation) => operation,
    };

    // Pure arithmetic on a dimension other than length collapses to its value before its
    // children lower.
    if let Some(true) = self.arithmetic_with_typed_literal() {
      let value = || self.compute_in_canonical_unit(lengths);

      match self.category() {
        Category::Number => {
          if let Some(value) = value() {
            return Some(CalculationNode::Number(clamp_to_f32(value)));
          }
        }
        Category::Length | Category::Angle if !self.has_percentage() => {
          if let Some(value) = value() {
            return Some(CalculationNode::PixelsAndPercent(PixelsAndPercent::pixels(
              clamp_to_f32(value),
            )));
          }
        }
        Category::Percent => {
          if let Some(value) = value() {
            return Some(CalculationNode::PixelsAndPercent(PixelsAndPercent {
              pixels: 0.0,
              percent: clamp_to_f32(value),
              has_explicit_pixels: false,
              has_explicit_percent: true,
            }));
          }
        }
        _ => {}
      }
    }

    let children = operation
      .operands
      .iter()
      .map(|operand| operand.to_calculation(lengths))
      .collect::<Option<Vec<_>>>()?;

    if operation.operator.is_arithmetic() && operation.has_nested_intermediate {
      return Some(CalculationNode::Operation(operation.operator, children));
    }

    Some(CalculationNode::simplified(children, operation.operator))
  }

  /// Blink's `CheckArithmeticTreeConstraints`: `Some(true)` for pure arithmetic with a literal of
  /// a dimension other than length, `Some(false)` for pure arithmetic without one, and `None`
  /// otherwise.
  fn arithmetic_with_typed_literal(&self) -> Option<bool> {
    match self {
      Self::Literal(literal) => Some(matches!(
        literal.category(),
        Category::Angle | Category::Time | Category::Frequency | Category::Resolution
      )),
      Self::Keyword(_) => None,
      Self::Operation(operation) => {
        if !operation.operator.is_arithmetic() {
          return None;
        }

        operation.operands.iter().try_fold(false, |typed, operand| {
          Some(typed | operand.arithmetic_with_typed_literal()?)
        })
      }
    }
  }

  /// Blink's `ToCalcValue`: the computed value, px and a percentage when they make it up.
  fn to_calc_value(
    &self,
    lengths: Lengths<'_>,
    allows_negative_percentage_reference: bool,
  ) -> Option<CalculationNode> {
    if let Some(mut pixels_and_percent) = self.to_pixels_and_percent(lengths) {
      // Blink's `IsNaN`: an infinite percentage of a negative basis can sum to NaN.
      if (pixels_and_percent.pixels + pixels_and_percent.percent).is_nan()
        || (allows_negative_percentage_reference && pixels_and_percent.percent.is_infinite())
      {
        pixels_and_percent = PixelsAndPercent {
          pixels: 0.0,
          percent: 0.0,
          has_explicit_pixels: true,
          has_explicit_percent: true,
        };
      } else {
        pixels_and_percent.pixels = clamp_to_finite(pixels_and_percent.pixels);
        pixels_and_percent.percent = clamp_to_finite(pixels_and_percent.percent);
      }

      return Some(CalculationNode::PixelsAndPercent(pixels_and_percent));
    }

    self.to_calculation(lengths)
  }

  /// Blink's `CSSMathExpressionNode::Create` of a computed value, which serializes it.
  fn from_calculation(node: &CalculationNode) -> Option<Self> {
    let children = |children: &[CalculationNode]| {
      children
        .iter()
        .map(Self::from_calculation)
        .collect::<Option<Vec<_>>>()
    };

    match node {
      CalculationNode::Number(value) => Some(Self::literal(f64::from(*value), Unit::Number)),
      CalculationNode::ColorChannel(index, name) => {
        Some(Self::Keyword(Keyword::Channel(*index, name)))
      }
      CalculationNode::PixelsAndPercent(value) => Self::from_pixels_and_percent(*value),
      CalculationNode::Operation(operator, operands) => {
        let mut operands = children(operands)?;

        match operator {
          Operator::Add | Operator::Subtract | Operator::Multiply => {
            let right = operands.pop()?;
            let left = operands.pop()?;

            Self::arithmetic(left, right, *operator)
          }
          Operator::Invert => Self::invert(operands.pop()?),
          Operator::Min | Operator::Max | Operator::Clamp => Self::comparison(operands, *operator),
          Operator::Step(step) => Self::stepped(operands, *step),
          Operator::Hypot | Operator::Log | Operator::Exp | Operator::Sqrt | Operator::Pow => {
            Self::exponential(operands, *operator)
          }
          Operator::Abs | Operator::Sign => Self::sign_related(operands, *operator),
          Operator::Trigonometric(function) => Self::trigonometric(operands, *function),
          Operator::Divide => None,
        }
      }
    }
  }

  /// Blink's `CSSMathExpressionNode::Create(PixelsAndPercent)`.
  fn from_pixels_and_percent(value: PixelsAndPercent) -> Option<Self> {
    let percent = f64::from(value.percent);
    let pixels = f64::from(value.pixels);

    if !value.has_explicit_pixels {
      return Some(Self::literal(percent, Unit::Percent));
    }
    if !value.has_explicit_percent {
      return Some(Self::literal(pixels, Unit::Px));
    }

    let (pixels, operator) = if pixels < 0.0 {
      (-pixels, Operator::Subtract)
    } else {
      (pixels, Operator::Add)
    };

    Self::arithmetic(
      Self::literal(percent, Unit::Percent),
      Self::literal(pixels, Unit::Px),
      operator,
    )
  }

  /// Blink's `CustomCSSText`.
  fn css_text(&self) -> String {
    let mut css = String::new();
    let _ = self.write_css(&mut css);

    css
  }

  fn write_css(&self, dest: &mut String) -> fmt::Result {
    let operation = match self {
      Self::Literal(literal) => return literal.to_css(dest),
      Self::Keyword(Keyword::Channel(_, name)) => return dest.write_str(name),
      Self::Keyword(Keyword::None) => return dest.write_str("none"),
      Self::Operation(operation) => operation,
    };
    let operands = &operation.operands;

    match operation.operator {
      Operator::Add | Operator::Subtract | Operator::Multiply => {
        let mut terms = collect_in_order(self, first_operator(operation));

        // A product of two typed values, such as `1px * 1px`, sorts into one term.
        if let [_] = terms[..] {
          terms = vec![
            (Operator::Multiply, operands[0].clone()),
            (operation.operator, operands[1].clone()),
          ];
        }

        dest.write_char('(')?;

        let (first_operator, first) = &terms[0];

        negate_first(*first_operator, first).write_css(dest)?;

        for (operator, node) in &terms[1..] {
          if *operator == Operator::Multiply
            && let Some(invert) = node.as_operation()
            && invert.operator == Operator::Invert
          {
            dest.write_str(" / ")?;
            invert.operands[0].write_css(dest)?;
            continue;
          }

          let (operator, node) = match node.as_literal() {
            Some(literal) if operator.is_add_or_subtract() && literal.value < 0.0 => (
              if *operator == Operator::Add {
                Operator::Subtract
              } else {
                Operator::Add
              },
              Self::literal(-literal.value, literal.unit),
            ),
            _ => (*operator, node.clone()),
          };

          write!(dest, " {} ", operator.name())?;
          node.write_css(dest)?;
        }
        dest.write_char(')')
      }
      Operator::Step(Step::Round(rounding)) => {
        dest.write_str("round(")?;
        if rounding != Rounding::Nearest {
          write!(dest, "{}, ", rounding.keyword())?;
        }
        write_top_level(&operands[0], dest)?;
        if should_serialize_rounding_step(operands) {
          dest.write_str(", ")?;
          write_top_level(&operands[1], dest)?;
        }
        dest.write_char(')')
      }
      Operator::Invert => {
        dest.write_str("(1 / ")?;
        operands[0].write_css(dest)?;
        dest.write_char(')')
      }
      operator => {
        write!(dest, "{}(", operator.name())?;
        for (index, operand) in operands.iter().enumerate() {
          if index > 0 {
            dest.write_str(", ")?;
          }
          write_top_level(operand, dest)?;
        }
        dest.write_char(')')
      }
    }
  }

  /// Blink's `CSSMathFunctionValue::CustomCSSText`: the tree, in a `calc()` unless it is a math
  /// function of its own, its outer parentheses removed.
  fn write_function<W: Write>(&self, dest: &mut W) -> fmt::Result {
    let text = self.css_text();

    if self.is_math_function() {
      return dest.write_str(&text);
    }
    if text.starts_with('(') {
      return write!(dest, "calc{text}");
    }

    write!(dest, "calc({text})")
  }
}

/// Blink's `DetermineType` of an arithmetic operation.
fn determine_type(left: &Node, right: &Node, operator: Operator) -> Option<MathType> {
  let (left, right) = (MathType::of(left)?, MathType::of(right)?);

  match operator {
    Operator::Add | Operator::Subtract => left.add(right),
    Operator::Multiply => left.multiply(right),
    Operator::Divide => left.multiply(right.invert()),
    _ => None,
  }
}

/// Blink's `DetermineComparisonCategory`: the category of a function whose arguments must have
/// one type.
fn comparison_category(operands: &[Node]) -> Category {
  if let [operand] = operands {
    return operand.category();
  }
  if operands.iter().any(|operand| {
    matches!(
      operand.category(),
      Category::Other | Category::Ident | Category::Intermediate
    )
  }) {
    return Category::Other;
  }

  let mut types = operands.iter().map(MathType::of);
  let Some(Some(mut ty)) = types.next() else {
    return Category::Other;
  };

  for operand in types {
    match operand.and_then(|operand| ty.add(operand)) {
      Some(sum) => ty = sum,
      None => return Category::Other,
    }
  }
  ty.category()
}

/// Blink's `MaybeSimplifyComparisonFunction`: `clamp()` with a `none` bound as `min()`, `max()`
/// or its value. `Some(None)` is invalid.
fn simplify_clamp(operands: &[Node]) -> Option<Option<Node>> {
  let [min, value, max] = operands else {
    return None;
  };

  if value.is_clamp_none() {
    return Some(None);
  }

  match (min.is_clamp_none(), max.is_clamp_none()) {
    (true, true) => Some(Some(value.copy())),
    (true, false) => Some(Node::comparison(
      vec![value.copy(), max.copy()],
      Operator::Min,
    )),
    (false, true) => Some(Node::comparison(
      vec![min.copy(), value.copy()],
      Operator::Max,
    )),
    (false, false) => None,
  }
}

/// Blink's `CanArithmeticOperationBeSimplified`, of two literals.
fn can_simplify_arithmetic(left: &Node, right: &Node, operator: Operator) -> bool {
  // `1px * 1px` stays a product.
  if operator.is_multiply_or_divide()
    && left.category() != Category::Number
    && right.category() != Category::Number
  {
    return false;
  }

  !determine_type(left, right, operator).is_some_and(MathType::is_intermediate)
}

/// Blink's `MaybeDistributeArithmeticOperation`: a product of a sum of literals and a number, as
/// the sum of the products. `Some(None)` is invalid.
fn maybe_distribute(left: &Node, right: &Node, operator: Operator) -> Option<Option<Node>> {
  if !operator.is_multiply_or_divide()
    || left.category() == Category::Intermediate
    || right.category() == Category::Intermediate
  {
    return None;
  }

  let number = |node: &Node| node.as_number_literal().is_some();

  // `(a + b) * n`.
  if let Some((sum_operator, first, second)) = distributable_sum(left)
    && number(right)
  {
    return Some((|| {
      let first = Node::arithmetic_simplified(first.clone(), right.clone(), operator)?;
      let second = Node::arithmetic_simplified(second.clone(), right.clone(), operator)?;
      let mut sum = Node::arithmetic_simplified(first, second, sum_operator)?;

      sum.set_nested();
      Some(sum)
    })());
  }

  // `n * (a + b)`, but not `n / (a + b)`, whose type inverts.
  if let Some((sum_operator, first, second)) = distributable_sum(right)
    && number(left)
    && operator != Operator::Divide
  {
    return Some((|| {
      let first = Node::arithmetic_simplified(left.clone(), first.clone(), operator)?;
      let second = Node::arithmetic_simplified(left.clone(), second.clone(), operator)?;
      let mut sum = Node::arithmetic_simplified(first, second, sum_operator)?;

      sum.set_nested();
      Some(sum)
    })());
  }

  None
}

/// The operator and operands of a sum of literals, which a product by a number distributes over.
fn distributable_sum(node: &Node) -> Option<(Operator, &Node, &Node)> {
  node
    .as_operation()
    .filter(|operation| {
      operation.operator.is_add_or_subtract() && operation.all_operands_are_numeric()
    })
    .map(|operation| {
      (
        operation.operator,
        &operation.operands[0],
        &operation.operands[1],
      )
    })
}

/// Blink's `MaybeNegateFirstNode`: the first term of a sum with its subtraction folded into it.
fn negate_first(operator: Operator, node: &Node) -> Node {
  match node.as_literal() {
    Some(literal) if operator == Operator::Subtract => Node::literal(-literal.value, literal.unit),
    _ => node.clone(),
  }
}

/// Blink's `TraverseNumericChildrenFromNode`: calls `process` with each term of the sum or
/// product `root` and the operator it takes, flattening the operations it nests without
/// parentheses, and flipping the signs inside parentheses a subtraction takes.
fn traverse_terms<'a>(
  root: &'a Node,
  operator: Operator,
  process: &mut dyn FnMut(&'a Node, Operator),
) {
  let should_traverse = |node: &Node, operator: Operator| {
    node.as_operation().is_some_and(|operation| {
      !operation.has_nested_intermediate
        && if operator == Operator::Multiply {
          operation.operator.is_multiply_or_divide()
        } else {
          operation.operator.is_add_or_subtract()
        }
    })
  };
  let mut stack: Vec<(&'a Node, Operator, bool)> = Vec::new();
  let push = |stack: &mut Vec<(&'a Node, Operator, bool)>,
              node: &'a Node,
              operator: Operator,
              nesting: bool| {
    let Some(operation) = node.as_operation() else {
      return;
    };
    let nesting = nesting || operation.nested;
    // Blink's `MaybeChangeOperatorSignIfNesting`.
    let back_operator = match (nesting, operator, operation.operator) {
      (true, Operator::Subtract, Operator::Add) => Operator::Subtract,
      (true, Operator::Subtract, Operator::Subtract) => Operator::Add,
      (_, _, own) => own,
    };

    stack.push((&operation.operands[1], back_operator, nesting));
    stack.push((&operation.operands[0], operator, nesting));
  };

  if !should_traverse(root, operator) {
    process(root, operator);
    return;
  }

  push(&mut stack, root, operator, false);

  while let Some((node, operator, nesting)) = stack.pop() {
    if should_traverse(node, operator) {
      push(&mut stack, node, operator, nesting);
    } else {
      process(node, operator);
    }
  }
}

/// The operator each term of the sum or product `root` starts with.
fn first_operator(root: &Operation) -> Operator {
  if root.operator.is_add_or_subtract() {
    Operator::Add
  } else {
    Operator::Multiply
  }
}

/// Blink's `MaybeSimplifySumOrProductNode`: the sum or product `root` with its literals of one
/// unit combined, and a product's numbers onto its first other factor.
/// <https://drafts.csswg.org/css-values-4/#calc-simplification>
fn simplify_sum_or_product(root: &Node) -> Option<Node> {
  let operation = root.as_operation()?;
  let is_multiply = operation.operator.is_multiply_or_divide();
  // Blink's `CombineNumericChildrenFromNode`.
  let mut combined: HashMap<Unit, f64> = HashMap::new();
  let mut terms = Vec::new();

  traverse_terms(root, first_operator(operation), &mut |node, operator| {
    if let Some(literal) = node.as_literal() {
      let value = if operator == Operator::Subtract {
        -literal.value
      } else {
        literal.value
      };

      combined
        .entry(literal.unit.for_simplification())
        .and_modify(|sum| {
          if operator == Operator::Multiply {
            *sum *= value;
          } else {
            *sum += value;
          }
        })
        .or_insert(value);
    }
    terms.push((operator, node));
  });

  // The numbers of a product distribute onto its first other factor.
  let mut factor = if is_multiply {
    combined.get(&Unit::Number).copied().unwrap_or(1.0)
  } else {
    1.0
  };
  let mut used = Vec::new();
  let mut simplified: Option<Node> = None;

  for (operator, node) in terms {
    let literal = node.as_literal();

    if is_multiply && literal.is_some_and(|literal| literal.unit.is_number()) {
      continue;
    }

    // Blink's `MaybeReplaceNodeWithCombined`.
    let (operator, node) = match literal {
      Some(literal) => {
        let unit = literal.unit.for_simplification();

        if used.contains(&unit) {
          continue;
        }
        used.push(unit);

        let mut value = combined.get(&unit).copied().unwrap_or(literal.value);
        let operator = if is_multiply {
          value *= factor;
          factor = 1.0;
          operator
        } else {
          let operator = if value.is_sign_negative() {
            Operator::Subtract
          } else {
            Operator::Add
          };

          value = value.abs();
          operator
        };

        (operator, Node::literal(value, unit))
      }
      None => (operator, node.clone()),
    };

    simplified = Some(match simplified {
      None => negate_first(operator, &node).copy(),
      Some(simplified) => Node::arithmetic_simplified(simplified, node, operator)?,
    });
  }

  let mut simplified = match simplified {
    None => Node::literal(factor, Unit::Number),
    Some(simplified) if is_multiply && factor != 1.0 => Node::arithmetic_simplified(
      simplified,
      Node::literal(factor, Unit::Number),
      Operator::Multiply,
    )?,
    Some(simplified) => simplified,
  };

  // A single term left from a sum has parentheses around it in effect.
  simplified.set_nested();
  Some(simplified)
}

/// Blink's `CollectSumOrProductInOrder`: the terms of a sum or product sorted as serialization
/// takes them, numbers then percentages then dimensions by unit, then the other terms.
/// <https://drafts.csswg.org/css-values-4/#sort-a-calculations-children>
fn collect_in_order(root: &Node, operator: Operator) -> Vec<(Operator, Node)> {
  let mut literals: Vec<(Unit, Vec<(Operator, Node)>)> = Vec::new();
  let mut others = Vec::new();

  traverse_terms(root, operator, &mut |node, operator| {
    let Some(literal) = node.as_literal() else {
      others.push((operator, node.clone()));
      return;
    };
    let unit = literal.unit.for_simplification();

    match literals.iter_mut().find(|(group, _)| *group == unit) {
      Some((_, group)) => group.push((operator, node.clone())),
      None => literals.push((unit, vec![(operator, node.clone())])),
    }
  });

  literals.sort_by_key(|(unit, _)| match unit {
    Unit::Number => (0, ""),
    Unit::Percent => (1, ""),
    unit => (2, unit.name()),
  });
  literals
    .into_iter()
    .flat_map(|(_, group)| group)
    .chain(others)
    .collect()
}

/// Blink's `ShouldSerializeRoundingStep`: `round()` of a number leaves out a step of 1.
fn should_serialize_rounding_step(operands: &[Node]) -> bool {
  operands[0].category() != Category::Number
    || !operands[1]
      .as_literal()
      .is_some_and(|literal| literal.unit.is_number() && literal.value == 1.0)
}

/// Blink's `SerializeTopLevelNode`: an argument of a function, its outer parentheses removed.
fn write_top_level(node: &Node, dest: &mut String) -> fmt::Result {
  let text = node.css_text();

  match text
    .strip_prefix('(')
    .and_then(|text| text.strip_suffix(')'))
  {
    Some(inner) => dest.write_str(inner),
    None => dest.write_str(&text),
  }
}

/// What a math function may hold where it is parsed.
#[derive(Clone, Copy)]
struct ExpressionParser<'a> {
  /// Blink's `Flag::AllowPercent`.
  allow_percent: bool,
  /// A relative colour's channel keywords, alpha last.
  channels: &'a [&'static str],
}

/// Blink's parser `State`.
#[derive(Clone, Copy, Default)]
struct State {
  depth: u32,
  allow_clamp_none: bool,
}

impl ExpressionParser<'_> {
  /// Blink's `ParseMathFunction` of the function `name`, inside its block.
  fn parse_function<'i>(
    self,
    name: &str,
    input: &mut Parser<'i>,
    mut state: State,
  ) -> ParseResult<'i, Node> {
    let invalid = CssParseError::unexpected_token;

    state.allow_clamp_none = false;

    let (min_arguments, max_arguments) = match_ignore_ascii_case! { name,
      "calc" | "sin" | "cos" | "tan" | "asin" | "acos" | "atan" | "exp" | "sqrt" => (1, 1),
      "min" | "max" => (1, usize::MAX),
      "clamp" => {
        state.allow_clamp_none = true;
        (3, 3)
      },
      "pow" | "mod" | "rem" | "atan2" => (2, 2),
      "hypot" => (1, MAX_DEPTH as usize),
      "log" => (1, 2),
      "round" => (1, 2),
      "abs" | "sign" => (1, 1),
      _ => return Err(invalid()),
    };
    let rounding = if name.eq_ignore_ascii_case("round") {
      parse_rounding(input)?
    } else {
      Rounding::Nearest
    };
    let mut nodes = Vec::new();

    while !input.is_exhausted() && nodes.len() < max_arguments {
      if !nodes.is_empty() {
        input.expect_comma()?;
      }

      nodes.push(self.parse_value_expression(input, state)?);
    }

    if !input.is_exhausted() || nodes.len() < min_arguments {
      return Err(invalid());
    }

    let node = match_ignore_ascii_case! { name,
      "calc" => nodes.pop(),
      "min" => Node::comparison(nodes, Operator::Min),
      "max" => Node::comparison(nodes, Operator::Max),
      "clamp" => Node::comparison(nodes, Operator::Clamp),
      "sin" => Node::trigonometric(nodes, Trigonometric::Sin),
      "cos" => Node::trigonometric(nodes, Trigonometric::Cos),
      "tan" => Node::trigonometric(nodes, Trigonometric::Tan),
      "asin" => Node::trigonometric(nodes, Trigonometric::Asin),
      "acos" => Node::trigonometric(nodes, Trigonometric::Acos),
      "atan" => Node::trigonometric(nodes, Trigonometric::Atan),
      "atan2" => Node::trigonometric(nodes, Trigonometric::Atan2),
      "pow" => Node::exponential(nodes, Operator::Pow),
      "sqrt" => Node::exponential(nodes, Operator::Sqrt),
      "hypot" => Node::exponential(nodes, Operator::Hypot),
      "log" => Node::exponential(nodes, Operator::Log),
      "exp" => Node::exponential(nodes, Operator::Exp),
      "round" => {
        // Only a number may leave out its step, which is then 1.
        if let [value] = &nodes[..] {
          if value.category() != Category::Number {
            return Err(invalid());
          }
          nodes.push(Node::literal(1.0, Unit::Number));
        }

        Node::stepped(nodes, Step::Round(rounding))
      },
      "mod" => Node::stepped(nodes, Step::Mod),
      "rem" => Node::stepped(nodes, Step::Rem),
      "abs" => Node::sign_related(nodes, Operator::Abs),
      "sign" => Node::sign_related(nodes, Operator::Sign),
      _ => None,
    };

    node.ok_or_else(invalid)
  }

  /// Blink's `ParseValueExpression`.
  fn parse_value_expression<'i>(
    self,
    input: &mut Parser<'i>,
    mut state: State,
  ) -> ParseResult<'i, Node> {
    state.depth += 1;
    if state.depth > MAX_DEPTH {
      return Err(CssParseError::unexpected_token());
    }

    input.skip_whitespace();
    self.parse_additive(input, state)
  }

  /// Blink's `ParseAdditiveValueExpression`.
  fn parse_additive<'i>(self, input: &mut Parser<'i>, state: State) -> ParseResult<'i, Node> {
    let mut whitespace_after = false;
    let mut result = self.parse_multiplicative(input, state, &mut whitespace_after)?;
    let mut result_depth = state.depth + 1;

    loop {
      let before = input.state();
      let operator = match input.next_including_whitespace() {
        Ok(Token::Delim('+')) => Operator::Add,
        Ok(Token::Delim('-')) => Operator::Subtract,
        _ => {
          input.reset(&before);
          break;
        }
      };

      // `+` and `-` need whitespace on both sides.
      if !whitespace_after || !consume_whitespace(input) {
        return Err(CssParseError::unexpected_token());
      }

      let rhs = self.parse_multiplicative(input, state, &mut whitespace_after)?;

      result = Node::arithmetic_simplified(result, rhs, operator)
        .ok_or_else(CssParseError::unexpected_token)?;
      result_depth = deepen(&result, result_depth, state)?;
    }

    if let Some(operation) = result.as_operation()
      && operation.operator.is_add_or_subtract()
      && !operation.has_nested_intermediate
    {
      result = simplify_sum_or_product(&result).ok_or_else(CssParseError::unexpected_token)?;
    }

    Ok(result)
  }

  /// Blink's `ParseValueMultiplicativeExpression`.
  fn parse_multiplicative<'i>(
    self,
    input: &mut Parser<'i>,
    state: State,
    whitespace_after: &mut bool,
  ) -> ParseResult<'i, Node> {
    let mut result = self.parse_value_term(input, state, whitespace_after)?;
    let mut result_depth = state.depth + 1;

    loop {
      let before = input.state();
      let operator = match input.next() {
        Ok(Token::Delim('*')) => Operator::Multiply,
        Ok(Token::Delim('/')) => Operator::Divide,
        _ => {
          input.reset(&before);
          break;
        }
      };

      input.skip_whitespace();

      let rhs = self.parse_value_term(input, state, whitespace_after)?;

      result = Node::arithmetic_simplified(result, rhs, operator)
        .ok_or_else(CssParseError::unexpected_token)?;
      result_depth = deepen(&result, result_depth, state)?;
    }

    if let Some(operation) = result.as_operation()
      && operation.operator.is_multiply_or_divide()
      && !operation.has_nested_intermediate
    {
      result = simplify_sum_or_product(&result).ok_or_else(CssParseError::unexpected_token)?;
    }

    Ok(result)
  }

  /// Blink's `ParseValueTerm`.
  fn parse_value_term<'i>(
    self,
    input: &mut Parser<'i>,
    state: State,
    whitespace_after: &mut bool,
  ) -> ParseResult<'i, Node> {
    skip_comments(input);

    let start = input.position();
    let token = input.next_including_whitespace()?.clone();
    let result = match token {
      Token::ParenthesisBlock => self.parse_nested(input, state)?,
      Token::Function(name) if name.eq_ignore_ascii_case("calc") => {
        self.parse_nested(input, state)?
      }
      Token::Function(name) if is_math_function(&name) => parse_nested_block(input, |input| {
        input.skip_whitespace();
        self.parse_function(&name, input, state)
      })?,
      token => self.parse_value(&token, input.slice_from(start), state)?,
    };

    *whitespace_after = consume_whitespace(input);
    Ok(result)
  }

  /// A parenthesized term or nested `calc()`, which keeps its parentheses.
  fn parse_nested<'i>(self, input: &mut Parser<'i>, state: State) -> ParseResult<'i, Node> {
    let mut result = parse_nested_block(input, |input| {
      let result = self.parse_value_expression(input, state)?;

      input.expect_exhausted()?;
      Ok(result)
    })?;

    // `none` is a whole `clamp()` bound, never in parentheses.
    if result.is_clamp_none() {
      return Err(CssParseError::unexpected_token());
    }

    result.set_nested();
    Ok(result)
  }

  /// Blink's `ParseValue`: a literal, a constant or a keyword, its number read from `text`.
  fn parse_value<'i>(self, token: &Token<'i>, text: &str, state: State) -> ParseResult<'i, Node> {
    let invalid = CssParseError::unexpected_token;

    match token {
      // Blink's tokenizer gives every number token `kNumber`, integers included.
      Token::Number { .. } => Ok(Node::literal(numeric_value(text), Unit::Number)),
      Token::Percentage { .. } if self.allow_percent => {
        Ok(Node::literal(numeric_value(text), Unit::Percent))
      }
      Token::Dimension { unit, .. } => Unit::from_dimension(unit)
        .map(|unit| Node::literal(numeric_value(text), unit))
        .ok_or_else(invalid),
      Token::Ident(ident) => {
        let constant = match_ignore_ascii_case! { ident,
          "infinity" => Some(f64::INFINITY),
          "-infinity" => Some(f64::NEG_INFINITY),
          "nan" => Some(f64::NAN),
          "pi" => Some(PI),
          "e" => Some(E),
          _ => None,
        };

        if let Some(constant) = constant {
          return Ok(Node::literal(constant, Unit::Number));
        }
        if state.allow_clamp_none && ident.eq_ignore_ascii_case("none") {
          return Ok(Node::Keyword(Keyword::None));
        }

        self
          .channels
          .iter()
          .position(|channel| ident.eq_ignore_ascii_case(channel))
          .map(|index| Node::Keyword(Keyword::Channel(index, self.channels[index])))
          .ok_or_else(invalid)
      }
      _ => Err(invalid()),
    }
  }

  /// The math function `name` at the top level of a value, inside its block.
  fn parse<'i>(self, name: &str, input: &mut Parser<'i>) -> ParseResult<'i, Node> {
    parse_nested_block(input, |input| {
      input.skip_whitespace();
      self.parse_function(name, input, State::default())
    })
  }
}

/// The depth a chain reaches with `result` its latest operation, past [`MAX_DEPTH`] invalid.
fn deepen<'i>(result: &Node, depth: u32, state: State) -> ParseResult<'i, u32> {
  if result.as_operation().is_none() {
    return Ok(state.depth + 1);
  }
  if depth + 1 > MAX_DEPTH {
    return Err(CssParseError::unexpected_token());
  }

  Ok(depth + 1)
}

/// Consumes any whitespace and comments, and whether there was whitespace.
fn consume_whitespace(input: &mut Parser<'_>) -> bool {
  let mut consumed = false;

  loop {
    let before = input.state();

    match input.next_including_whitespace_and_comments() {
      Ok(Token::WhiteSpace(_)) => consumed = true,
      Ok(Token::Comment(_)) => {}
      _ => {
        input.reset(&before);
        return consumed;
      }
    }
  }
}

/// Skips the comments before a token, which Blink's tokenizer drops.
fn skip_comments(input: &mut Parser<'_>) {
  loop {
    let before = input.state();

    if !matches!(
      input.next_including_whitespace_and_comments(),
      Ok(Token::Comment(_))
    ) {
      input.reset(&before);
      return;
    }
  }
}

/// Blink's `ParseRoundingStrategy`, then the comma after it.
fn parse_rounding<'i>(input: &mut Parser<'i>) -> ParseResult<'i, Rounding> {
  let rounding = input.try_parse(|input| {
    let ident = input.expect_ident()?;

    match_ignore_ascii_case! { ident,
      "nearest" => Ok(Rounding::Nearest),
      "up" => Ok(Rounding::Up),
      "down" => Ok(Rounding::Down),
      "to-zero" => Ok(Rounding::ToZero),
      _ => Err(CssParseError::<()>::unexpected_token()),
    }
  });

  let Ok(rounding) = rounding else {
    return Ok(Rounding::Nearest);
  };

  input.expect_comma()?;
  Ok(rounding)
}

/// The number a numeric token's `text` starts with, at the double precision Blink's tokenizer
/// reads it at, clamped to the float range as `CSSParserToken` clamps it.
/// <https://drafts.csswg.org/css-syntax-3/#consume-number>
pub(crate) fn numeric_value(text: &str) -> f64 {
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

  text[..end].parse::<f64>().map_or(f64::NAN, |value| {
    value.clamp(-f64::from(f32::MAX), f64::from(f32::MAX))
  })
}

/// Whether `name` is a math function a value may open with.
pub(crate) fn is_math_function(name: &str) -> bool {
  MATH_FUNCTIONS
    .iter()
    .any(|function| name.eq_ignore_ascii_case(function))
}

const MATH_FUNCTIONS: [&str; 21] = [
  "calc", "min", "max", "clamp", "round", "mod", "rem", "abs", "sign", "sin", "cos", "tan", "asin",
  "acos", "atan", "atan2", "pow", "sqrt", "hypot", "log", "exp",
];

/// The type a colour argument's math function computes to, among the
/// `CalculationResultCategory` values Blink's colour parsers take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ColorMathKind {
  Number,
  Percent,
  Angle,
}

impl MathExpr {
  fn new(node: Node) -> Self {
    Self {
      node: Arc::new(node),
      allows_negative_percentage_reference: false,
      range: ValueRange::All,
    }
  }

  /// Whether the tree is a length without a percentage, Blink's `kCalcLength`.
  pub(crate) fn is_length(&self) -> bool {
    self.node.category() == Category::Length
  }

  /// Whether a percentage takes part anywhere in the tree, which a context Blink parses without
  /// `AllowPercent`, such as `ConsumeLength`, rejects.
  pub(crate) fn has_percent(&self) -> bool {
    self.node.involves_layout()
  }

  /// Blink's `IsNumericLiteral`: the tree is one number, angle or percentage.
  pub(crate) fn is_literal(&self) -> bool {
    matches!(*self.node, Node::Literal(_))
  }

  /// The index of the channel keyword the tree is alone, which Blink's `ToChannelValue` looks up
  /// as it looks up the bare keyword.
  pub(crate) fn channel_keyword(&self) -> Option<usize> {
    match *self.node {
      Node::Keyword(Keyword::Channel(index, _)) => Some(index),
      _ => None,
    }
  }

  /// What a colour argument without channel keywords computes to, in double precision as
  /// Blink's `CSSMathExpressionNode::ComputeNumber`: degrees for an angle, and percent for a
  /// percentage.
  pub(crate) fn compute_color_argument(&self) -> f64 {
    self
      .node
      .compute(Lengths::Absolute, &|_| None)
      .unwrap_or(f64::NAN)
  }

  /// Blink's `CalculationValue::Evaluate` of a relative colour's channel, in single precision:
  /// each channel keyword the origin's value in `keywords`, 0 when it is missing, and a
  /// percentage of `max`.
  pub(crate) fn evaluate_channel(&self, keywords: [Option<f32>; 4], max: f32) -> f32 {
    self
      .node
      .to_calc_value(Lengths::Absolute, false)
      .map_or(0.0, |calculation| {
        calculation.evaluate_value(max, &keywords)
      })
  }

  /// The length layout resolves against `sizing`, Blink's `ConvertToLength`: device px without a
  /// percentage, a fraction of the basis for a percentage alone, and a computed calculation
  /// otherwise.
  pub(crate) fn to_layout_length(&self, sizing: &SizingContext) -> LayoutLength {
    match self.convert(Lengths::Device(sizing)) {
      Converted::Fixed(px) => LayoutLength::Fixed(px),
      Converted::Percent(percent) => LayoutLength::Percent(percent / 100.0),
      Converted::Calculated(value) => LayoutLength::Calculated(value),
    }
  }

  /// The computed length against `sizing`, as [`Self::to_layout_length`] in CSS px.
  pub(crate) fn make_computed(&self, sizing: &SizingContext) -> Length {
    match self.convert(Lengths::Css(sizing)) {
      Converted::Fixed(px) => Length::Px(px),
      Converted::Percent(percent) => Length::Percentage(percent),
      Converted::Calculated(value) => Length::Calculated(value),
    }
  }

  /// The length in device px against `sizing`, a percentage taking `basis`, Blink's
  /// `FloatValueForLength` of its `ConvertToLength`.
  pub(crate) fn to_px(&self, sizing: &SizingContext, basis: f32) -> f32 {
    match self.convert(Lengths::Device(sizing)) {
      Converted::Fixed(px) => px,
      Converted::Percent(percent) => basis * percent / 100.0,
      Converted::Calculated(value) => value.evaluate(basis),
    }
  }

  /// Blink's `CSSPrimitiveValue::ConvertToLength` of the math function, clamped to its range by
  /// `ComputeLengthPx`, `ComputePercentage` and `ToCalcValue`.
  fn convert(&self, lengths: Lengths<'_>) -> Converted {
    let node = &*self.node;
    let computed = |lengths: Lengths<'_>| {
      self
        .range
        .clamp(node.compute(lengths, &|_| None).map_or(0.0, clamp_double) as f32)
    };

    match node.category() {
      // Blink's `IsResolvableLength`: a percentage anywhere in the tree, even inside `sign()`,
      // waits for its basis.
      Category::Length if !node.involves_layout() => {
        Converted::Fixed(clamp_to_finite(computed(lengths)))
      }
      Category::Percent if !self.allows_negative_percentage_reference => {
        Converted::Percent(clamp_to_finite(computed(lengths)))
      }
      // An SVG attribute's number, which Blink's `SVGLengthContext::ResolveValue` resolves in user
      // units before the zoom scales them.
      Category::Number if !node.involves_layout() => Converted::Fixed(clamp_to_finite(
        computed(lengths.unzoomed()) * lengths.zoom() as f32,
      )),
      _ => Converted::Calculated(CalculationValue::new(
        node
          .to_calc_value(lengths, self.allows_negative_percentage_reference)
          .unwrap_or(CalculationNode::PixelsAndPercent(PixelsAndPercent::pixels(
            0.0,
          ))),
        self.range,
      )),
    }
  }

  /// The value in the canonical unit of its category, against `sizing` or without an element,
  /// clamped to its range as Blink's `ComputeSeconds` and `ComputeDotsPerPixel` clamp it. `None`
  /// for a relative length without an element.
  pub(crate) fn compute_canonical(&self, sizing: Option<&SizingContext>) -> Option<f64> {
    let lengths = sizing.map_or(Lengths::Absolute, Lengths::Css);
    let value = self.node.compute(lengths, &|_| None)?;
    let value = if value.is_nan() { 0.0 } else { value };

    Some(clamp_double(self.range.clamp(value)))
  }

  /// The expression in the range of the property it sets, which Blink's property parser passes to
  /// `CSSMathFunctionValue::Create`.
  pub(crate) fn in_range(self, range: ValueRange) -> Self {
    Self { range, ..self }
  }

  /// The expression with Blink's `SetAllowsNegativePercentageReference`.
  pub(crate) fn allowing_negative_percentage_reference(self) -> Self {
    Self {
      allows_negative_percentage_reference: true,
      ..self
    }
  }

  /// The length with its sign flipped, as `calc(-1 * (length))` parses.
  pub(crate) fn negate(&self) -> Length {
    let mut nested = Node::clone(&self.node);

    nested.set_nested();
    Node::parsed(
      Node::literal(-1.0, Unit::Integer),
      nested,
      Operator::Multiply,
    )
    .map_or(Length::Px(0.0), |node| Length::Math(Self::new(node)))
  }

  /// A position `offset` from the far edge measured from the near one, as `calc(100% - offset)`
  /// parses.
  pub(crate) fn from_far_edge(offset: Length) -> Option<Length> {
    let mut offset = match offset {
      Length::Math(expr) => Node::clone(&expr.node),
      length => {
        let (value, unit) = length.literal()?;

        Node::literal(f64::from(value), unit)
      }
    };

    offset.set_nested();
    Node::parsed(
      Node::literal(100.0, Unit::Percent),
      offset,
      Operator::Subtract,
    )
    .map(|node| Length::Math(Self::new(node)))
  }
}

/// What a math function converts to as a length.
enum Converted {
  /// px.
  Fixed(f32),
  /// Percent, 50 for 50%.
  Percent(f32),
  Calculated(CalculationValue),
}

impl ToCss for MathExpr {
  fn to_css<W: Write>(&self, dest: &mut W) -> fmt::Result {
    self.node.write_function(dest)
  }
}

/// Writes the computed calculation `node` as Blink serializes the `CSSMathFunctionValue` it
/// creates from one.
pub(crate) fn write_calculation<W: Write>(node: &CalculationNode, dest: &mut W) -> fmt::Result {
  match Node::from_calculation(node) {
    Some(node) => node.write_function(dest),
    // Blink's `CSSMathExpressionNode::Create` has no node for a computed tree its functions
    // reject either.
    None => Err(fmt::Error),
  }
}

/// The length the math function `name` reads from `input` in `mode`.
pub(crate) fn parse_length<'i>(
  name: &str,
  input: &mut Parser<'i>,
  mode: ParseMode,
) -> ParseResult<'i, Length> {
  let node = ExpressionParser {
    allow_percent: true,
    channels: &[],
  }
  .parse(name, input)?;

  // Blink's `CanConsumeCalcValue`, which takes a number as user units in an SVG attribute.
  match node.category() {
    Category::Length | Category::Percent | Category::LengthFunction => {
      Ok(Length::Math(MathExpr::new(node)))
    }
    Category::Number if mode == ParseMode::SvgAttribute => Ok(Length::Math(MathExpr::new(node))),
    _ => Err(CssParseError::unexpected_token()),
  }
}

/// The value of `category` the math function `name` reads from `input`, computed while it
/// parses in its canonical unit, a percentage as a fraction.
fn parse_constant<'i>(
  name: &str,
  input: &mut Parser<'i>,
  category: Category,
) -> ParseResult<'i, f32> {
  let node = ExpressionParser {
    allow_percent: category == Category::Percent,
    channels: &[],
  }
  .parse(name, input)?;

  if node.category() != category {
    return Err(CssParseError::unexpected_token());
  }

  let value = node
    .compute(Lengths::Absolute, &|_| None)
    .ok_or_else(CssParseError::unexpected_token)?;
  let value = if category == Category::Percent {
    value / 100.0
  } else {
    value
  };

  Ok(clamp_to_finite(value as f32))
}

/// The math function `name` of `category` read from `input`, its value computed where the
/// element's lengths are known, as the `CSSMathFunctionValue` Blink's consumers keep.
pub(crate) fn parse_typed<'i>(
  name: &str,
  input: &mut Parser<'i>,
  category: Category,
) -> ParseResult<'i, MathExpr> {
  let node = ExpressionParser {
    allow_percent: category == Category::Percent,
    channels: &[],
  }
  .parse(name, input)?;

  if node.category() != category {
    return Err(CssParseError::unexpected_token());
  }

  Ok(MathExpr::new(node))
}

/// The `<time>` the math function `name` reads from `input`.
pub(crate) fn parse_time<'i>(name: &str, input: &mut Parser<'i>) -> ParseResult<'i, MathExpr> {
  parse_typed(name, input, Category::Time)
}

/// The `<resolution>` the math function `name` reads from `input`, which is never negative.
/// <https://drafts.csswg.org/css-values-4/#resolution-value>
pub(crate) fn parse_resolution<'i>(
  name: &str,
  input: &mut Parser<'i>,
) -> ParseResult<'i, MathExpr> {
  parse_typed(name, input, Category::Resolution).map(|expr| expr.in_range(ValueRange::NonNegative))
}

/// The number the math function `name` reads from `input`.
pub(crate) fn parse_number<'i>(name: &str, input: &mut Parser<'i>) -> ParseResult<'i, f32> {
  parse_constant(name, input, Category::Number)
}

/// The percentage, as a fraction, the math function `name` reads from `input`.
pub(crate) fn parse_percentage<'i>(name: &str, input: &mut Parser<'i>) -> ParseResult<'i, f32> {
  parse_constant(name, input, Category::Percent)
}

/// The angle in degrees the math function `name` reads from `input`.
pub(crate) fn parse_angle<'i>(name: &str, input: &mut Parser<'i>) -> ParseResult<'i, f32> {
  parse_constant(name, input, Category::Angle)
}

/// The math function `name` of a colour argument, as Blink's `ParseMathFunction` reads it with a
/// `CSSColorChannelMap` of the keywords `channels`, alpha last, and its type.
pub(crate) fn parse_color_math<'i>(
  name: &str,
  input: &mut Parser<'i>,
  channels: &[&'static str],
) -> ParseResult<'i, (MathExpr, ColorMathKind)> {
  let node = ExpressionParser {
    allow_percent: true,
    channels,
  }
  .parse(name, input)?;
  let kind = match node.category() {
    Category::Number => ColorMathKind::Number,
    Category::Angle => ColorMathKind::Angle,
    Category::Percent => ColorMathKind::Percent,
    _ => return Err(CssParseError::unexpected_token()),
  };

  // A length in a number, as in `calc(1em / 1px)`, needs a computed font size this does not have.
  if node.compute(Lengths::Absolute, &|_| Some(0.0)).is_none() {
    return Err(CssParseError::unexpected_token());
  }

  Ok((MathExpr::new(node), kind))
}

#[cfg(test)]
mod tests {
  use crate::{
    style::{
      Angle, AnimationTime, FlexGrow, FontWeight, FromCssStr, Length, NonNegative, Order,
      PercentageNumber, SizingContext, ToCss, ZIndex, parse_calc_number_expression,
    },
    viewport::Viewport,
  };
  use cssparser::Parser;

  fn number(source: &str) -> Option<f32> {
    parse_calc_number_expression(&mut Parser::new(source)).ok()
  }

  fn specified(source: &str) -> Option<String> {
    Length::from_css_str(source)
      .ok()
      .map(|length| length.to_css_string())
  }

  /// A number context takes every function that reduces to a number.
  #[test]
  fn numbers() {
    assert_eq!(number("min(2, 3, 1)"), Some(1.0));
    assert_eq!(number("clamp(0, 1.5, 1)"), Some(1.0));
    assert_eq!(number("round(2.5)"), Some(3.0));
    assert_eq!(number("round(down, 2.5)"), Some(2.0));
    assert_eq!(number("pow(2, 10)"), Some(1024.0));
    assert_eq!(number("calc(1em / 1px)"), None);
    assert_eq!(number("min(1px, 2)"), None);
  }

  /// The number properties take a math function, an integer one rounding as CSS rounds.
  #[test]
  fn number_properties() {
    assert_eq!(
      PercentageNumber::from_css_str("min(0.5, 1)"),
      Ok(PercentageNumber(0.5))
    );
    assert_eq!(FlexGrow::from_css_str("max(1, 2)"), Ok(FlexGrow(2.0)));
    assert_eq!(ZIndex::from_css_str("calc(2.5)"), Ok(ZIndex::Integer(3)));
    assert_eq!(ZIndex::from_css_str("calc(-2.5)"), Ok(ZIndex::Integer(-2)));
    assert_eq!(Order::from_css_str("round(down, 7, 2)"), Ok(Order(6)));
    assert_eq!(
      FontWeight::from_css_str("calc(1200)"),
      Ok(FontWeight::from(1000.0))
    );
    assert_eq!(
      FontWeight::from_css_str("calc(NaN)"),
      Ok(FontWeight::from(1.0))
    );
    assert_eq!(FlexGrow::from_css_str("calc(-1)"), Ok(FlexGrow(0.0)));
    assert_eq!(
      PercentageNumber::from_css_str("min(50%, 75%)"),
      Ok(PercentageNumber(0.5))
    );
    assert!(PercentageNumber::from_css_str("calc(50% * 50%)").is_err());
    assert_eq!(
      ZIndex::from_css_str("calc(8388609)"),
      Ok(ZIndex::Integer(8_388_609))
    );
  }

  /// A constant calculation keeps its identity, so a negative one is not rejected as a literal is.
  #[test]
  fn a_negative_calculation_is_not_a_negative_literal() {
    let length = Length::from_css_str("min(-10px, -20px)").expect("the length parses");

    assert!(length.clone().non_negative().is_some());
    assert_eq!(length.to_css_string(), "calc(-20px)");
    assert!(Length::from_css_str("max(200px, 20%)").is_ok_and(|length| length.has_percentage()));
  }

  /// A function takes any number of arguments, as Chromium 158 does.
  #[test]
  fn a_wide_tree_parses() {
    let wide = format!("min({}, 20%)", vec!["1px"; 5_000].join(", "));

    assert!(matches!(Length::from_css_str(&wide), Ok(Length::Math(_))));
  }

  /// Each operation a chain of terms that do not combine adds a level, and Chromium stops one
  /// past 99 terms.
  #[test]
  fn a_long_chain_stops_at_the_depth_limit() {
    let chain = |terms: usize| {
      let terms = (0..terms).map(|index| if index % 2 == 0 { "1em" } else { "1px" });

      format!("calc({})", terms.collect::<Vec<_>>().join(" + "))
    };

    assert!(matches!(
      Length::from_css_str(&chain(99)),
      Ok(Length::Math(_))
    ));
    assert!(Length::from_css_str(&chain(100)).is_err());
    // Terms of one unit combine as they parse, so they never deepen the tree.
    assert_eq!(
      specified(&format!("calc({})", vec!["1px"; 1000].join(" + "))),
      Some("calc(1000px)".to_string())
    );
  }

  /// An angle context takes a math function that reduces to an angle.
  #[test]
  fn angles() {
    let degrees = |source: &str| Angle::from_css_str(source).map(|angle| *angle).ok();

    assert_eq!(degrees("calc(1turn / 4)"), Some(90.0));
    assert_eq!(degrees("atan2(1, 1)"), Some(45.0));
    assert_eq!(degrees("max(10deg, 0.1rad)"), Some(10.0));
    assert_eq!(degrees("calc(10deg * 2px)"), None);
  }

  /// Every math function keeps its tree, and serializes as Chromium 158 writes the specified
  /// value.
  #[test]
  fn lengths_serialize_their_simplified_tree() {
    assert!(matches!(
      Length::from_css_str("min(10px, 20%)"),
      Ok(Length::Math(_))
    ));
    assert!(matches!(
      Length::from_css_str("calc(10px + 20%)"),
      Ok(Length::Math(_))
    ));

    for (source, expected) in [
      ("max(1in, 10px)", "calc(96px)"),
      ("min(10px, 20%)", "min(10px, 20%)"),
      ("clamp(1em, 5%, 3rem)", "clamp(1em, 5%, 3rem)"),
      ("calc(1e39px)", "calc(3.40282e+38px)"),
      // Chrome's tokenizer drops comments, so a term after one keeps its value.
      ("calc(10px + /**/2px)", "calc(12px)"),
      ("calc(/**/2px/**/)", "calc(2px)"),
      ("calc(10px + 20%)", "calc(20% + 10px)"),
      ("calc(1in + 1em)", "calc(1em + 96px)"),
      ("calc(50% + 0px)", "calc(50% + 0px)"),
      ("calc((10px + 1em) * 2)", "calc(2em + 20px)"),
      ("calc(2 * (10px - 1em))", "calc(-2em + 20px)"),
      ("calc(10px - (1em + 5%))", "calc(-5% - 1em + 10px)"),
      ("calc(10px / 3)", "calc(3.33333px)"),
      ("min(10px, 20px)", "calc(10px)"),
      ("min(10%, 20%)", "min(10%, 20%)"),
      ("calc(-1 * (1em + 10%))", "calc(-10% - 1em)"),
      ("calc(1em - -2px)", "calc(1em + 2px)"),
      ("calc(1em + calc(2px + 3%))", "calc(3% + 1em + 2px)"),
      ("calc(1px * 1px / 1px)", "calc((1px * 1px) / 1px)"),
      (
        "calc((1px + 1em) * 1px / 1px)",
        "calc(((1em + 1px) * 1px) / 1px)",
      ),
      ("calc(1em / 1px * 1px)", "calc((1em / 1px) * 1px)"),
      ("calc(1em * 1.000001)", "calc(1em)"),
      ("calc(1q + 1mm)", "calc(4.72441px)"),
      ("calc(1e-7px + 1em)", "calc(1em + 1e-07px)"),
      ("round(10.5px, 1px)", "calc(11px)"),
      ("round(1em, 1px)", "round(1em, 1px)"),
      ("round(up, 10%, 3px)", "round(up, 10%, 3px)"),
      ("abs(-1em)", "abs(-1em)"),
      ("calc(sign(1em) * 10px)", "calc(10px * sign(1em))"),
      ("calc(1px * sign(10%))", "calc(1px * sign(10%))"),
      ("calc(100% / 3)", "calc(33.3333%)"),
      ("calc(0px + 0em)", "calc(0em + 0px)"),
      ("calc(1em - 1em)", "calc(0em)"),
      ("calc(-0px)", "calc(0px)"),
      ("calc(0px - 0%)", "calc(0% + 0px)"),
      ("calc(1px * nan)", "calc(NaN * 1px)"),
      ("calc(100% * nan + 1px)", "calc(NaN * 1% + 1px)"),
      ("calc(1px * -infinity)", "calc(-infinity * 1px)"),
      ("calc(-1 * min(10px, 5%))", "calc(-1 * min(10px, 5%))"),
      ("calc(100% - min(10px, 5%))", "calc(100% - min(10px, 5%))"),
      ("clamp(none, 10%, 1em)", "min(10%, 1em)"),
      ("clamp(1px, 10%, none)", "max(1px, 10%)"),
      ("hypot(3%, 4px)", "hypot(3%, 4px)"),
      ("mod(10%, 3px)", "mod(10%, 3px)"),
    ] {
      assert_eq!(specified(source).as_deref(), Some(expected), "{source}");
    }

    assert_eq!(specified("calc(1px * 2 * 3em / 4)"), None);
  }

  /// A `<time>` math function serializes as Chromium 158 writes `animation-delay`, and computes
  /// as it computes there at a 20px font size.
  #[test]
  fn times_serialize_and_compute_as_chromium() {
    let mut sizing = SizingContext::builder()
      .viewport(Viewport::new((1000, 800)))
      .build();

    sizing.font_size = 20.0;

    for (source, specified, seconds) in [
      ("calc(1s + 500ms)", "calc(1.5s)", 1.5),
      ("calc(500ms + 1s)", "calc(1.5s)", 1.5),
      ("calc(1000ms)", "calc(1s)", 1.0),
      ("calc(1.5ms)", "calc(0.0015s)", 0.0015),
      ("min(1s, 200ms)", "calc(0.2s)", 0.2),
      ("clamp(100ms, 2s, 1s)", "calc(1s)", 1.0),
      ("calc(2s * 3)", "calc(6s)", 6.0),
      ("calc(1s / 4)", "calc(0.25s)", 0.25),
      ("calc(1s - 2s)", "calc(-1s)", -1.0),
      ("calc(1s * 1em / 1px)", "calc((1s * 1em) / 1px)", 20.0),
      ("calc(1s * 10px / 1em)", "calc((1s * 10px) / 1em)", 0.5),
      ("calc(1s * 1s / 1s)", "calc((1s * 1s) / 1s)", 1.0),
      ("round(1.4s, 1s)", "calc(1s)", 1.0),
      ("calc(1s * sign(-1s))", "calc(-1s)", -1.0),
      ("mod(7s, 2s)", "calc(1s)", 1.0),
      ("hypot(3s, 4s)", "calc(5s)", 5.0),
      ("calc(1S + 1MS)", "calc(1.001s)", 1.001),
      ("calc(nan * 1s)", "calc(NaN * 1s)", 0.0),
      ("calc(1s / 1ms * 1s)", "calc((1s / 0.001s) * 1s)", 1000.0),
      ("min(1s, 1s * 1em / 1px)", "min(1s, (1s * 1em) / 1px)", 1.0),
    ] {
      let time = AnimationTime::from_css_str(source).expect(source);

      assert_eq!(time.to_css_string(), specified, "{source}");
      assert_eq!(
        time.milliseconds(&sizing),
        (seconds * 1000.0) as f32,
        "{source}"
      );
    }

    for (source, specified) in [
      ("calc(infinity * 1s)", "calc(infinity * 1s)"),
      ("calc(1ms * 1e40)", "calc(3.40282e+35s)"),
    ] {
      assert_eq!(
        AnimationTime::from_css_str(source).map(|time| time.to_css_string()),
        Ok(specified.to_string()),
        "{source}"
      );
    }

    for source in [
      "calc(1s * 1hz)",
      "calc(1s + 1hz)",
      "calc(1s + 0)",
      "calc(1s + 10%)",
      "calc(1s + 1px)",
    ] {
      assert!(AnimationTime::from_css_str(source).is_err(), "{source}");
    }
  }

  /// A number context takes a quotient of times, frequencies or resolutions, as Chromium 158
  /// computes `z-index` and `flex-grow`.
  #[test]
  fn quotients_of_dimensions_are_numbers() {
    assert_eq!(
      ZIndex::from_css_str("calc(1s / 1ms)"),
      Ok(ZIndex::Integer(1000))
    );
    assert_eq!(
      ZIndex::from_css_str("calc(2000ms / 4s)"),
      Ok(ZIndex::Integer(1))
    );
    assert_eq!(
      FlexGrow::from_css_str("calc(2000ms / 4s)"),
      Ok(FlexGrow(0.5))
    );
    assert_eq!(
      FlexGrow::from_css_str("calc(1khz / 1hz)"),
      Ok(FlexGrow(1000.0))
    );
    assert_eq!(
      FlexGrow::from_css_str("calc(1dppx / 1x)"),
      Ok(FlexGrow(1.0))
    );
    assert_eq!(
      FlexGrow::from_css_str("calc(96dpi / 1dppx)"),
      Ok(FlexGrow(1.0))
    );
    assert!(FlexGrow::from_css_str("calc(1s * 1hz)").is_err());
    assert!(FlexGrow::from_css_str("calc(1hz * 1s)").is_err());
  }
}
