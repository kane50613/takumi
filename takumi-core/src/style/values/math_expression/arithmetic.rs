use std::collections::HashMap;

use super::{
  Category, MathType, Node, Operation, Operator, Step, Trigonometric, Unit, UnitCategory, log, pow,
  rad_to_deg, sign,
};

impl Node {
  /// `left operator right` as an expression parses it: simplified, then its terms combined.
  pub(super) fn parsed(left: Self, right: Self, operator: Operator) -> Option<Self> {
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
  pub(super) fn arithmetic(left: Self, right: Self, operator: Operator) -> Option<Self> {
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
  pub(super) fn invert(operand: Self) -> Option<Self> {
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
  pub(super) fn arithmetic_simplified(left: Self, right: Self, operator: Operator) -> Option<Self> {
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
  pub(super) fn comparison(operands: Vec<Self>, operator: Operator) -> Option<Self> {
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
  pub(super) fn trigonometric(operands: Vec<Self>, function: Trigonometric) -> Option<Self> {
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
  pub(super) fn stepped(operands: Vec<Self>, step: Step) -> Option<Self> {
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
  pub(super) fn exponential(operands: Vec<Self>, operator: Operator) -> Option<Self> {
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
  pub(super) fn sign_related(operands: Vec<Self>, operator: Operator) -> Option<Self> {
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
pub(super) fn negate_first(operator: Operator, node: &Node) -> Node {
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
pub(super) fn first_operator(root: &Operation) -> Operator {
  if root.operator.is_add_or_subtract() {
    Operator::Add
  } else {
    Operator::Multiply
  }
}

/// Blink's `MaybeSimplifySumOrProductNode`: the sum or product `root` with its literals of one
/// unit combined, and a product's numbers onto its first other factor.
/// <https://drafts.csswg.org/css-values-4/#calc-simplification>
pub(super) fn simplify_sum_or_product(root: &Node) -> Option<Node> {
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
pub(super) fn collect_in_order(root: &Node, operator: Operator) -> Vec<(Operator, Node)> {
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
