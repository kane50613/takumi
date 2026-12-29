//! CSS math functions, as Blink's `CSSMathExpressionNode` parses, simplifies and serializes them,
//! and as its `ToCalcValue` computes them into a [`CalculationValue`].
//! <https://drafts.csswg.org/css-values-4/#math>
//! <https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/css/css_math_expression_node.cc>

mod arithmetic;
mod parser;
mod types;

pub(crate) use super::length::Unit;
use arithmetic::{collect_in_order, first_operator, negate_first};
pub(crate) use parser::{
  ColorMathKind, is_math_function, numeric_value, parse_angle, parse_color_math, parse_length,
  parse_number, parse_percentage, parse_resolution, parse_time, parse_typed,
};
pub(crate) use types::Category;
use types::{Lengths, MathType, UnitCategory};

use std::{
  fmt::{self, Write},
  sync::Arc,
};

use crate::{
  layout::layout_style::LayoutLength,
  math::clamp_to_finite,
  style::{
    Length, SizingContext, ToCss,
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
  pub(in crate::style) fn set_range(&mut self, range: ValueRange) {
    self.range = range;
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
