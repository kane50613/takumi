use cssparser::{ParseError as CssParseError, Parser, Token, match_ignore_ascii_case};
use std::f64::consts::{E, PI};

use super::{
  Category, Keyword, Length, Lengths, MathExpr, Node, Operator, Rounding, Step, Trigonometric,
  Unit, ValueRange, arithmetic::simplify_sum_or_product, clamp_to_finite,
};
use crate::style::{ParseMode, ParseResult, parse_nested_block};

/// Blink's `kMaxExpressionDepth`, from css_math_expression_node.h.
const MAX_DEPTH: u32 = 100;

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
  let mut expr = parse_typed(name, input, Category::Resolution)?;
  expr.set_range(ValueRange::NonNegative);
  Ok(expr)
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
