//! A computed math function, Blink's `CalculationValue` and the `CalculationExpressionNode` tree
//! it holds when px and a percentage do not make it up.
//! <https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/platform/geometry/calculation_expression_node.cc>

use std::{
  fmt::{self, Write},
  ops::{Add, Sub},
  sync::Arc,
};

use crate::style::{
  ToCss,
  math_expression::{Operator, ValueRange, write_calculation},
  math_functions::{
    Trigonometric, clamp_length, equals_preserving_zero_sign, hypot_step, log, pow, rad_to_deg,
    sign,
  },
};

/// px and a percentage, Blink's `PixelsAndPercent`. A flag records each part a term wrote, so
/// `calc(0px + 10%)` keeps its px.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct PixelsAndPercent {
  pub(crate) pixels: f32,
  /// Percent, 50 for 50%.
  pub(crate) percent: f32,
  pub(crate) has_explicit_pixels: bool,
  pub(crate) has_explicit_percent: bool,
}

impl PixelsAndPercent {
  /// px alone.
  pub(crate) fn pixels(pixels: f32) -> Self {
    Self {
      pixels,
      percent: 0.0,
      has_explicit_pixels: true,
      has_explicit_percent: false,
    }
  }

  /// Blink's `operator*=`.
  pub(crate) fn scale(self, factor: f32) -> Self {
    Self {
      pixels: self.pixels * factor,
      percent: self.percent * factor,
      ..self
    }
  }

  /// The px plus the percentage of `basis`.
  fn evaluate(self, basis: f32) -> f32 {
    self.pixels + self.percent / 100.0 * basis
  }

  /// Blink's `Zoom` of a `CalculationExpressionPixelsAndPercentNode`.
  fn zoom(self, factor: f64) -> Self {
    Self {
      pixels: (f64::from(self.pixels) * factor) as f32,
      ..self
    }
  }
}

impl PartialEq for PixelsAndPercent {
  fn eq(&self, other: &Self) -> bool {
    equals_preserving_zero_sign(self.pixels, other.pixels)
      && equals_preserving_zero_sign(self.percent, other.percent)
      && self.has_explicit_pixels == other.has_explicit_pixels
      && self.has_explicit_percent == other.has_explicit_percent
  }
}

impl Add for PixelsAndPercent {
  type Output = Self;

  fn add(self, rhs: Self) -> Self {
    Self {
      pixels: self.pixels + rhs.pixels,
      percent: self.percent + rhs.percent,
      has_explicit_pixels: self.has_explicit_pixels | rhs.has_explicit_pixels,
      has_explicit_percent: self.has_explicit_percent | rhs.has_explicit_percent,
    }
  }
}

impl Sub for PixelsAndPercent {
  type Output = Self;

  fn sub(self, rhs: Self) -> Self {
    Self {
      pixels: self.pixels - rhs.pixels,
      percent: self.percent - rhs.percent,
      has_explicit_pixels: self.has_explicit_pixels | rhs.has_explicit_pixels,
      has_explicit_percent: self.has_explicit_percent | rhs.has_explicit_percent,
    }
  }
}

/// A node of a computed calculation, Blink's `CalculationExpressionNode`.
#[derive(Debug, Clone)]
pub(crate) enum CalculationNode {
  Number(f32),
  PixelsAndPercent(PixelsAndPercent),
  /// A relative colour's channel: its index among the channels, alpha last, and its name.
  ColorChannel(usize, &'static str),
  Operation(Operator, Vec<CalculationNode>),
}

impl PartialEq for CalculationNode {
  /// Blink's `CalculationExpressionNode::Equals`.
  fn eq(&self, other: &Self) -> bool {
    match (self, other) {
      (Self::Number(a), Self::Number(b)) => equals_preserving_zero_sign(*a, *b),
      (Self::PixelsAndPercent(a), Self::PixelsAndPercent(b)) => a == b,
      (Self::ColorChannel(a, _), Self::ColorChannel(b, _)) => a == b,
      (Self::Operation(a, a_children), Self::Operation(b, b_children)) => {
        a == b && a_children == b_children
      }
      _ => false,
    }
  }
}

impl CalculationNode {
  /// The px a node of px alone holds.
  fn fixed_pixels(&self) -> Option<f32> {
    match self {
      Self::PixelsAndPercent(value) if value.percent == 0.0 => Some(value.pixels),
      _ => None,
    }
  }

  /// The px of every node in `children`, when each holds px alone.
  fn all_fixed_pixels(children: &[Self]) -> Option<Vec<f32>> {
    children.iter().map(Self::fixed_pixels).collect()
  }

  /// Blink's `CalculationExpressionOperationNode::CreateSimplified`: the operation, computed when
  /// its children are px alone or numbers.
  pub(crate) fn simplified(children: Vec<Self>, operator: Operator) -> Self {
    let pixels = |value: f32| Some(Self::PixelsAndPercent(PixelsAndPercent::pixels(value)));
    let simplified = match (operator, &children[..]) {
      (
        Operator::Add | Operator::Subtract,
        [Self::PixelsAndPercent(left), Self::PixelsAndPercent(right)],
      ) => Some(Self::PixelsAndPercent(if operator == Operator::Add {
        *left + *right
      } else {
        *left - *right
      })),
      (Operator::Multiply, [left, right]) => {
        let (number, other) = if matches!(left, Self::Number(_)) {
          (left, right)
        } else {
          (right, left)
        };

        match (number, other) {
          (Self::Number(number), Self::PixelsAndPercent(value)) => {
            Some(Self::PixelsAndPercent(value.scale(*number)))
          }
          _ => None,
        }
      }
      (Operator::Invert, [Self::Number(number)]) => {
        Some(Self::Number((1.0 / f64::from(*number)) as f32))
      }
      (Operator::Min | Operator::Max, _) => Self::all_fixed_pixels(&children).and_then(|values| {
        let (first, rest) = values.split_first()?;

        pixels(rest.iter().fold(*first, |result, &value| {
          let replace = if operator == Operator::Min {
            value < result
          } else {
            result < value
          };

          if replace { value } else { result }
        }))
      }),
      (Operator::Clamp, _) => Self::all_fixed_pixels(&children).and_then(|values| {
        let [min, value, max] = values[..] else {
          return None;
        };

        pixels(std_max(min, std_min(value, max)))
      }),
      (Operator::Step(step), _) => Self::all_fixed_pixels(&children).and_then(|values| {
        let [a, b] = values[..] else {
          return None;
        };

        pixels(step.evaluate(a, b))
      }),
      (Operator::Log, _) => Self::all_fixed_pixels(&children)
        .and_then(|values| pixels(log(*values.first()?, values.get(1).copied()))),
      (Operator::Hypot, _) => Self::all_fixed_pixels(&children)
        .and_then(|values| pixels(values.into_iter().fold(0.0, hypot_step))),
      (Operator::Trigonometric(Trigonometric::Atan2), [a, b]) => a
        .fixed_pixels()
        .zip(b.fixed_pixels())
        .and_then(|(a, b)| pixels(Trigonometric::Atan2.evaluate(a, Some(b)))),
      (
        Operator::Abs
        | Operator::Exp
        | Operator::Sqrt
        | Operator::Sign
        | Operator::Trigonometric(_),
        [child],
      ) => child.fixed_pixels().and_then(|value| match operator {
        Operator::Abs => pixels(value.abs()),
        Operator::Sign => Some(Self::Number(sign(value))),
        Operator::Exp => Some(Self::Number(value.exp())),
        Operator::Sqrt => Some(Self::Number(value.sqrt())),
        Operator::Trigonometric(function) => Some(Self::Number(function.evaluate(value, None))),
        _ => None,
      }),
      (Operator::Pow, [Self::Number(a), Self::Number(b)]) => Some(Self::Number(pow(*a, *b))),
      _ => None,
    };

    simplified.unwrap_or(Self::Operation(operator, children))
  }

  /// Blink's `Evaluate`, `basis` as 100% and each channel keyword as `channels` gives it.
  fn evaluate(&self, basis: f32, channels: &[Option<f32>]) -> f32 {
    let operation = match self {
      Self::Number(value) => return *value,
      Self::PixelsAndPercent(value) => return value.evaluate(basis),
      // A channel without a value, or without an origin colour, is 0.
      Self::ColorChannel(index, _) => {
        return channels.get(*index).copied().flatten().unwrap_or(0.0);
      }
      Self::Operation(operator, children) => (*operator, children),
    };
    let (operator, children) = operation;
    let child = |index: usize| children[index].evaluate(basis, channels);

    match operator {
      Operator::Add => child(0) + child(1),
      Operator::Subtract => child(0) - child(1),
      Operator::Multiply => child(0) * child(1),
      Operator::Invert => (1.0 / f64::from(child(0))) as f32,
      Operator::Min | Operator::Max => {
        let mut result = child(0);

        for index in 1..children.len() {
          let value = child(index);

          // Blink returns a NaN past the first argument, which `std::min()` would drop.
          if value.is_nan() {
            return value;
          }
          result = if operator == Operator::Min {
            std_min(result, value)
          } else {
            std_max(result, value)
          };
        }
        result
      }
      Operator::Clamp => {
        let (min, value, max) = (child(0), child(1), child(2));

        if min.is_nan() || value.is_nan() || max.is_nan() {
          return f32::NAN;
        }
        std_max(min, std_min(value, max))
      }
      Operator::Step(step) => step.evaluate(child(0), child(1)),
      Operator::Log => log(child(0), (children.len() == 2).then(|| child(1))),
      Operator::Hypot => {
        (0..children.len()).fold(0.0, |value, index| hypot_step(value, child(index)))
      }
      Operator::Abs => child(0).abs(),
      Operator::Exp => child(0).exp(),
      Operator::Sign => sign(child(0)),
      Operator::Sqrt => child(0).sqrt(),
      Operator::Pow => pow(child(0), child(1)),
      Operator::Trigonometric(function) => {
        let mut a = child(0);

        if function.takes_angle() && children[0].evaluates_to_number() {
          a = rad_to_deg(a);
        }

        let b = (function == Trigonometric::Atan2).then(|| child(1));

        function.evaluate(a, b)
      }
      Operator::Divide => f32::NAN,
    }
  }

  /// Blink's `EvaluatesToNumber`.
  fn evaluates_to_number(&self) -> bool {
    match self {
      Self::Number(_) | Self::ColorChannel(..) => true,
      Self::PixelsAndPercent(_) => false,
      Self::Operation(operator, children) => match operator {
        Operator::Log | Operator::Exp | Operator::Sqrt | Operator::Sign | Operator::Pow => true,
        Operator::Trigonometric(function) => function.takes_angle(),
        Operator::Multiply => children.iter().all(Self::evaluates_to_number),
        _ => children[0].evaluates_to_number(),
      },
    }
  }

  /// Blink's `HasPercent`.
  fn has_percent(&self) -> bool {
    match self {
      Self::PixelsAndPercent(value) => value.has_explicit_percent,
      Self::Number(_) | Self::ColorChannel(..) => false,
      Self::Operation(_, children) => children.iter().any(Self::has_percent),
    }
  }

  /// Blink's `Zoom`: px scaled by `factor`.
  fn zoom(&self, factor: f64) -> Self {
    match self {
      Self::PixelsAndPercent(value) => Self::PixelsAndPercent(value.zoom(factor)),
      Self::Number(_) | Self::ColorChannel(..) => self.clone(),
      Self::Operation(operator, children) => Self::simplified(
        children.iter().map(|child| child.zoom(factor)).collect(),
        *operator,
      ),
    }
  }

  /// Blink's `CalculationValue::Evaluate` of the node: `basis` as 100%, NaN as 0, and the result
  /// within the float range.
  pub(crate) fn evaluate_value(&self, basis: f32, channels: &[Option<f32>]) -> f32 {
    clamp_length(self.evaluate(basis, channels))
  }
}

/// `std::min()`, which keeps its first argument unless the second is less.
fn std_min(a: f32, b: f32) -> f32 {
  if b < a { b } else { a }
}

/// `std::max()`, which keeps its first argument unless it is less.
fn std_max(a: f32, b: f32) -> f32 {
  if a < b { b } else { a }
}

/// A computed math function, Blink's `CalculationValue`: px and a percentage, or a tree of
/// operations that needs its basis to compute, shared as Blink's garbage-collected tree is.
#[derive(Debug, Clone, PartialEq)]
pub struct CalculationValue {
  calculation: Calculation,
  range: ValueRange,
}

/// Blink's `value_` and `expression_`, of which a value holds one.
#[derive(Debug, Clone, PartialEq)]
enum Calculation {
  PixelsAndPercent(PixelsAndPercent),
  Expression(Arc<CalculationNode>),
}

impl CalculationValue {
  /// Blink's `CalculationValue::CreateSimplified`.
  pub(crate) fn new(node: CalculationNode, range: ValueRange) -> Self {
    let calculation = match node {
      CalculationNode::PixelsAndPercent(value) => Calculation::PixelsAndPercent(value),
      node => Calculation::Expression(Arc::new(node)),
    };

    Self { calculation, range }
  }

  /// The value clamped to `range` when it evaluates.
  pub(crate) fn in_range(self, range: ValueRange) -> Self {
    Self { range, ..self }
  }

  /// What `read` makes of the tree, Blink's `GetOrCreateExpression`.
  fn with<R>(&self, read: impl FnOnce(&CalculationNode) -> R) -> R {
    match &self.calculation {
      Calculation::PixelsAndPercent(value) => read(&CalculationNode::PixelsAndPercent(*value)),
      Calculation::Expression(node) => read(node),
    }
  }

  /// px and a percentage, when they make the value up.
  pub(crate) fn pixels_and_percent(&self) -> Option<PixelsAndPercent> {
    match self.calculation {
      Calculation::PixelsAndPercent(value) => Some(value),
      Calculation::Expression(_) => None,
    }
  }

  /// Blink's `Evaluate`, `basis` as 100%, a negative result as 0 in a non-negative range.
  pub(crate) fn evaluate(&self, basis: f32) -> f32 {
    let value = match &self.calculation {
      Calculation::PixelsAndPercent(value) => clamp_length(value.evaluate(basis)),
      Calculation::Expression(node) => node.evaluate_value(basis, &[]),
    };

    self.range.clamp(value)
  }

  /// [`Self::evaluate`] of [`Self::zoom`], without holding the zoomed tree.
  pub(crate) fn evaluate_zoomed(&self, basis: f32, factor: f64) -> f32 {
    self
      .range
      .clamp(self.with(|node| node.zoom(factor).evaluate_value(basis, &[])))
  }

  /// Blink's `HasPercent`.
  pub(crate) fn has_percent(&self) -> bool {
    match &self.calculation {
      Calculation::PixelsAndPercent(value) => value.has_explicit_percent,
      Calculation::Expression(node) => node.has_percent(),
    }
  }

  /// Blink's `Zoom`: px scaled by `factor`.
  pub(crate) fn zoom(&self, factor: f64) -> Self {
    match &self.calculation {
      Calculation::PixelsAndPercent(value) => Self {
        calculation: Calculation::PixelsAndPercent(value.zoom(factor)),
        range: self.range,
      },
      Calculation::Expression(node) => Self::new(node.zoom(factor), self.range),
    }
  }

  /// The value with its sign flipped, Blink's `CreateSimplified` of a product by -1, in the range
  /// of every value.
  pub(crate) fn negate(&self) -> Self {
    let negated = self.with(|node| {
      CalculationNode::simplified(
        vec![node.clone(), CalculationNode::Number(-1.0)],
        Operator::Multiply,
      )
    });

    Self::new(negated, ValueRange::All)
  }
}

impl ToCss for CalculationValue {
  /// Blink's `CSSMathFunctionValue` of `CSSMathExpressionNode::Create(const CalculationValue&)`.
  fn to_css<W: Write>(&self, dest: &mut W) -> fmt::Result {
    self.with(|node| write_calculation(node, dest))
  }
}
