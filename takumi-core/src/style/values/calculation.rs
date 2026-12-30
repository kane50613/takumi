//! Blink's `CalculationValue` and its shared `CalculationExpressionNode` tree.
//! <https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/platform/geometry/calculation_expression_node.cc>

use std::{
  borrow::Cow,
  fmt::{self, Write},
  ops::{Add, Sub},
  sync::Arc,
};

use crate::{
  math::clamp_to_finite,
  style::{
    ToCss,
    values::{
      math_expression::{Operator, ValueRange, write_calculation},
      math_functions::{
        Trigonometric, equals_preserving_zero_sign, hypot_step, log, pow, rad_to_deg, sign,
      },
    },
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

  /// A percentage alone.
  pub(crate) fn percent(percent: f32) -> Self {
    Self {
      pixels: 0.0,
      percent,
      has_explicit_pixels: false,
      has_explicit_percent: true,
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
  fn zoom(self, factor: f32) -> Self {
    Self {
      pixels: self.pixels * factor,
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
    self.eq_at_zoom(other, 1.0, 1.0)
  }
}

impl CalculationNode {
  fn eq_at_zoom(&self, other: &Self, zoom: f32, other_zoom: f32) -> bool {
    match (self, other) {
      (Self::Number(a), Self::Number(b)) => equals_preserving_zero_sign(*a, *b),
      (Self::PixelsAndPercent(a), Self::PixelsAndPercent(b)) => a.zoom(zoom) == b.zoom(other_zoom),
      (Self::ColorChannel(a, _), Self::ColorChannel(b, _)) => a == b,
      (Self::Operation(a, a_children), Self::Operation(b, b_children)) => {
        a == b
          && a_children.len() == b_children.len()
          && a_children
            .iter()
            .zip(b_children)
            .all(|(a, b)| a.eq_at_zoom(b, zoom, other_zoom))
      }
      _ => false,
    }
  }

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
    Self::fold(&children, operator).unwrap_or(Self::Operation(operator, children))
  }

  fn fold(children: &[Self], operator: Operator) -> Option<Self> {
    let pixels = |value: f32| Some(Self::PixelsAndPercent(PixelsAndPercent::pixels(value)));
    match (operator, children) {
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
      (Operator::Min | Operator::Max, _) => Self::all_fixed_pixels(children).and_then(|values| {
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
      (Operator::Clamp, _) => Self::all_fixed_pixels(children).and_then(|values| {
        let [min, value, max] = values[..] else {
          return None;
        };

        pixels(std_max(min, std_min(value, max)))
      }),
      (Operator::Step(step), _) => Self::all_fixed_pixels(children).and_then(|values| {
        let [a, b] = values[..] else {
          return None;
        };

        pixels(step.evaluate(a, b))
      }),
      (Operator::Log, _) => Self::all_fixed_pixels(children)
        .and_then(|values| pixels(log(*values.first()?, values.get(1).copied()))),
      (Operator::Hypot, _) => Self::all_fixed_pixels(children)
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
    }
  }

  /// Blink's `Evaluate`, `basis` as 100% and each channel keyword as `channels` gives it.
  fn evaluate(&self, basis: f32, zoom: f32, channels: &[Option<f32>]) -> f32 {
    let operation = match self {
      Self::Number(value) => return *value,
      Self::PixelsAndPercent(value) => return value.zoom(zoom).evaluate(basis),
      // A channel without a value, or without an origin colour, is 0.
      Self::ColorChannel(index, _) => {
        return channels.get(*index).copied().flatten().unwrap_or(0.0);
      }
      Self::Operation(operator, children) => (*operator, children),
    };
    let (operator, children) = operation;
    let child = |index: usize| children[index].evaluate(basis, zoom, channels);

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

  fn heap_bytes(&self) -> usize {
    match self {
      Self::Operation(_, children) => {
        size_of_val(children.as_slice()) + children.iter().map(Self::heap_bytes).sum::<usize>()
      }
      Self::Number(_) | Self::PixelsAndPercent(_) | Self::ColorChannel(..) => 0,
    }
  }

  // Typed arithmetic can retain an intermediate operation that Zoom folds after rounding its
  // operands. A simplified node cannot become foldable under zoom, which preserves its variant
  // and percentage.
  fn has_unfolded_arithmetic(&self) -> bool {
    let Self::Operation(operator, children) = self else {
      return false;
    };
    (operator.is_arithmetic() && Self::fold(children, *operator).is_some())
      || children.iter().any(Self::has_unfolded_arithmetic)
  }

  /// Blink's `Zoom`: px scaled by `factor`.
  fn zoom(&self, factor: f32) -> Self {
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
    clamp_to_finite(self.evaluate(basis, 1.0, channels))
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

/// A computed math function that needs a percentage basis to resolve.
#[derive(Clone)]
pub struct CalculationValue {
  node: Arc<CalculationNode>,
  zoom: f32,
  range: ValueRange,
  has_unfolded_arithmetic: bool,
  is_zoomed: bool,
}

impl fmt::Debug for CalculationValue {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.debug_struct("CalculationValue")
      .field("node", &self.node())
      .field("range", &self.range)
      .finish()
  }
}

impl PartialEq for CalculationValue {
  fn eq(&self, other: &Self) -> bool {
    if self.range != other.range {
      return false;
    }

    let (a, a_zoom) = self.expression();
    let (b, b_zoom) = other.expression();
    a.eq_at_zoom(&b, a_zoom, b_zoom)
  }
}

impl CalculationValue {
  /// Blink's `CalculationValue::CreateSimplified`.
  pub(crate) fn new(node: CalculationNode, range: ValueRange) -> Self {
    Self {
      has_unfolded_arithmetic: node.has_unfolded_arithmetic(),
      node: Arc::new(node),
      zoom: 1.0,
      range,
      is_zoomed: false,
    }
  }

  /// The value clamped to `range` when it evaluates.
  pub(in crate::style) fn set_range(&mut self, range: ValueRange) {
    self.range = range;
  }

  fn expression(&self) -> (Cow<'_, CalculationNode>, f32) {
    if self.is_zoomed && self.has_unfolded_arithmetic {
      (Cow::Owned(self.node.zoom(self.zoom)), 1.0)
    } else {
      (Cow::Borrowed(&self.node), self.zoom)
    }
  }

  pub(crate) fn node(&self) -> Cow<'_, CalculationNode> {
    if self.is_zoomed && (self.zoom != 1.0 || self.has_unfolded_arithmetic) {
      Cow::Owned(self.node.zoom(self.zoom))
    } else {
      Cow::Borrowed(&self.node)
    }
  }

  /// px and a percentage, when they make the value up.
  pub(crate) fn pixels_and_percent(&self) -> Option<PixelsAndPercent> {
    let (node, zoom) = self.expression();
    match *node {
      CalculationNode::PixelsAndPercent(value) => Some(value.zoom(zoom)),
      _ => None,
    }
  }

  /// Blink's `Evaluate`, `basis` as 100%, a negative result as 0 in a non-negative range.
  pub(crate) fn evaluate(&self, basis: f32) -> f32 {
    let (node, zoom) = self.expression();
    self
      .range
      .clamp(clamp_to_finite(node.evaluate(basis, zoom, &[])))
  }

  /// [`Self::evaluate`] of [`Self::zoom`], without holding the zoomed tree.
  pub(crate) fn evaluate_zoomed(&self, basis: f32, factor: f32) -> f32 {
    debug_assert!(!self.is_zoomed);
    let result = if self.has_unfolded_arithmetic {
      self.node.zoom(factor).evaluate_value(basis, &[])
    } else {
      clamp_to_finite(self.node.evaluate(basis, factor, &[]))
    };
    self.range.clamp(result)
  }

  /// The bytes of its expression, none when another value shares it.
  pub(crate) fn own_bytes(&self) -> usize {
    if Arc::strong_count(&self.node) == 1 {
      size_of::<CalculationNode>() + self.node.heap_bytes()
    } else {
      0
    }
  }

  /// Blink's `HasPercent`.
  pub(crate) fn has_percent(&self) -> bool {
    self.expression().0.has_percent()
  }

  /// Blink's `Zoom`: px scaled by `factor`.
  pub(crate) fn zoom(&self, factor: f32) -> Self {
    debug_assert!(!self.is_zoomed);
    Self {
      node: Arc::clone(&self.node),
      zoom: factor,
      range: self.range,
      has_unfolded_arithmetic: self.has_unfolded_arithmetic,
      is_zoomed: true,
    }
  }

  /// The value with its sign flipped, Blink's `CreateSimplified` of a product by -1, in the range
  /// of every value.
  pub(crate) fn negate(&self) -> Self {
    let negated = CalculationNode::simplified(
      vec![self.node().into_owned(), CalculationNode::Number(-1.0)],
      Operator::Multiply,
    );

    Self::new(negated, ValueRange::All)
  }
}

impl ToCss for CalculationValue {
  /// Blink's `CSSMathFunctionValue` of `CSSMathExpressionNode::Create(const CalculationValue&)`.
  fn to_css<W: Write>(&self, dest: &mut W) -> fmt::Result {
    write_calculation(&self.node(), dest)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn zoom_shares_the_expression_and_preserves_the_zoomed_value() {
    let px = |px| CalculationNode::PixelsAndPercent(PixelsAndPercent::pixels(px));
    let percent = CalculationNode::PixelsAndPercent(PixelsAndPercent::percent(33.3));
    let sum = CalculationNode::Operation(Operator::Add, vec![px(0.1), px(0.2)]);
    for first in [px(0.3), sum] {
      let node = CalculationNode::simplified(vec![first, percent.clone(), px(7.3)], Operator::Max);
      let value = CalculationValue::new(node.clone(), ValueRange::NonNegative);
      for factor in [1.0, 1.5, 2.0, 3.3] {
        let zoomed = value.zoom(factor);
        let expected = CalculationValue::new(node.zoom(factor), value.range);

        assert!(Arc::ptr_eq(&value.node, &zoomed.node));
        assert_eq!(zoomed, expected);
        assert_eq!(zoomed.has_percent(), expected.has_percent());
        assert_eq!(zoomed.to_css_string(), expected.to_css_string());
        for basis in [0.0, 10.0, 150.0] {
          assert_eq!(
            zoomed.evaluate(basis).to_bits(),
            expected.evaluate(basis).to_bits()
          );
          assert_eq!(
            value.evaluate_zoomed(basis, factor).to_bits(),
            expected.evaluate(basis).to_bits()
          );
        }
      }
    }
  }
}
