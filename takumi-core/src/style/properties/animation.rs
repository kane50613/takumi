use std::{borrow::Cow, fmt};

use cssparser::{
  BasicParseErrorKind, ParseError as CssParseError, Parser, Token, match_ignore_ascii_case,
  serialize_string,
};
use typed_builder::TypedBuilder;

use crate::style::{
  ComputedValue, FromCss, FromCssStr, LinearEasing, MathExpr, NonNegative, ParseMode, ParseResult,
  SizingContext, ToCss, impl_comma_list_from_css, impl_css_enum, is_math_function, next_is_comma,
  parse_nested_block, parse_time,
  tw::TailwindPropertyParser,
  unexpected_token,
  values::{math_expression::ValueRange, math_functions::clamp_to_f32, number::NumericLiteral},
};

/// A CSS `<time>` of an animation.
#[derive(Debug, Clone, PartialEq)]
pub enum AnimationTime {
  /// A time written in milliseconds.
  Milliseconds(f32),
  /// A time written in seconds.
  Seconds(f32),
  /// A math function, which computes against the element's lengths.
  Math(MathExpr),
}

impl Default for AnimationTime {
  fn default() -> Self {
    Self::Milliseconds(0.0)
  }
}

impl AnimationTime {
  /// Creates a time value from milliseconds.
  pub const fn from_milliseconds(milliseconds: f32) -> Self {
    Self::Milliseconds(milliseconds)
  }

  /// The time in milliseconds against `sizing`, as Blink's `ComputeSeconds` computes it.
  pub(crate) fn milliseconds(&self, sizing: &SizingContext) -> f32 {
    match self {
      Self::Milliseconds(milliseconds) => *milliseconds,
      Self::Seconds(seconds) => clamp_to_f32(f64::from(*seconds) * 1000.0),
      Self::Math(expr) => {
        clamp_to_f32(expr.compute_canonical(Some(sizing)).unwrap_or(0.0) * 1000.0)
      }
    }
  }
}

impl NonNegative for AnimationTime {
  fn non_negative(self) -> Option<Self> {
    match self {
      Self::Math(expr) => Some(Self::Math(expr.in_range(ValueRange::NonNegative))),
      Self::Milliseconds(value) | Self::Seconds(value) if value < 0.0 => None,
      time => Some(time),
    }
  }

  fn clamp_interpolated(&mut self) {
    match self {
      Self::Math(expr) => *expr = expr.clone().in_range(ValueRange::NonNegative),
      Self::Milliseconds(value) | Self::Seconds(value) => *value = value.max(0.0),
    }
  }
}

impl ComputedValue for AnimationTime {
  fn make_computed(&mut self, sizing: &SizingContext) {
    if let Self::Math(_) = self {
      *self = Self::Milliseconds(self.milliseconds(sizing));
    }
  }
}

/// Blink's `ConsumeTime`, which takes a time only with its unit.
impl<'i> FromCss<'i> for AnimationTime {
  fn from_css_in(input: &mut Parser<'i>, _mode: ParseMode) -> ParseResult<'i, Self> {
    let token = input.next()?;

    match token {
      Token::Dimension { value, unit, .. } => match_ignore_ascii_case! {unit.as_ref(),
        "ms" => Ok(Self::Milliseconds(*value)),
        "s" => Ok(Self::Seconds(*value)),
        _ => Err(unexpected_token!(token)),
      },
      Token::Function(name) if is_math_function(name) => {
        let name = name.clone();

        parse_time(&name, input).map(Self::Math)
      }
      _ => Err(unexpected_token!(token)),
    }
  }

  const VALID_TOKENS: &'static [&'static str] = &["<time>"];
}

/// Parsed value for one `animation-name`.
pub(crate) type AnimationName = Option<String>;

/// Parsed values for `animation-name`.
pub(crate) type AnimationNames = Box<[AnimationName]>;

impl ComputedValue for AnimationNames {}

impl_comma_list_from_css!(
  AnimationNames,
  AnimationName,
  &["none", "<custom-ident>", "<string>",]
);

/// Parsed values for `animation-duration` and `animation-delay`.
pub(crate) type AnimationDurations = Box<[AnimationTime]>;

impl_comma_list_from_css!(AnimationDurations, AnimationTime);

/// Supported CSS timing functions for animations.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub enum AnimationTimingFunction {
  /// Uses linear interpolation.
  Linear,
  /// Uses the CSS `ease` curve.
  #[default]
  Ease,
  /// Uses the CSS `ease-in` curve.
  EaseIn,
  /// Uses the CSS `ease-out` curve.
  EaseOut,
  /// Uses the CSS `ease-in-out` curve.
  EaseInOut,
  /// Uses the CSS `step-start` timing function.
  StepStart,
  /// Uses the CSS `step-end` timing function.
  StepEnd,
  /// Uses a stepped timing function with an explicit position.
  Steps(u32, StepPosition),
  /// Uses a custom cubic bezier timing curve.
  CubicBezier(f32, f32, f32, f32),
  /// Uses a `linear()` curve through its control points.
  LinearCurve(LinearEasing),
}

impl ComputedValue for AnimationTimingFunction {}

/// Supported step positions for CSS stepped easing functions.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum StepPosition {
  /// Jumps at the start of each step interval.
  Start,
  /// Jumps at the end of each step interval.
  End,
  /// Jumps at both ends, giving one more jump than steps.
  JumpBoth,
  /// Jumps at neither end, giving one fewer jump than steps.
  JumpNone,
}

impl<'i> FromCss<'i> for AnimationTimingFunction {
  fn from_css_in(input: &mut Parser<'i>, _mode: ParseMode) -> ParseResult<'i, Self> {
    if let Ok(function) = input.try_parse(parse_timing_keyword) {
      return Ok(function);
    }

    if let Ok(function) = input.try_parse(parse_steps_function) {
      return Ok(function);
    }

    if let Ok(curve) = input.try_parse(|input| {
      input.expect_function_matching("linear")?;
      parse_nested_block(input, LinearEasing::parse)
    }) {
      return Ok(Self::LinearCurve(curve));
    }

    input.expect_function_matching("cubic-bezier")?;
    parse_nested_block(input, |input| {
      let x1 = expect_number(input)?;
      input.expect_comma()?;
      let y1 = expect_number(input)?;
      input.expect_comma()?;
      let x2 = expect_number(input)?;
      input.expect_comma()?;
      let y2 = expect_number(input)?;

      if !(0.0..=1.0).contains(&x1) || !(0.0..=1.0).contains(&x2) {
        return Err(CssParseError::from_basic_kind(
          BasicParseErrorKind::QualifiedRuleInvalid,
        ));
      }

      Ok(Self::CubicBezier(x1, y1, x2, y2))
    })
  }

  const VALID_TOKENS: &'static [&'static str] = &[
    "linear",
    "ease",
    "ease-in",
    "ease-out",
    "ease-in-out",
    "step-start",
    "step-end",
    "<steps()>",
    "<cubic-bezier()>",
    "<linear()>",
  ];
}

/// Parsed values for `animation-timing-function`.
pub(crate) type AnimationTimingFunctions = Box<[AnimationTimingFunction]>;

impl_comma_list_from_css!(AnimationTimingFunctions, AnimationTimingFunction);

/// Supported values for `animation-iteration-count`.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum AnimationIterationCount {
  /// A finite iteration count.
  Number(f32),
  /// Repeats forever.
  Infinite,
}

impl Default for AnimationIterationCount {
  fn default() -> Self {
    Self::Number(1.0)
  }
}

impl ComputedValue for AnimationIterationCount {}

impl<'i> FromCss<'i> for AnimationIterationCount {
  fn from_css_in(input: &mut Parser<'i>, _mode: ParseMode) -> ParseResult<'i, Self> {
    if input
      .try_parse(|parser| parser.expect_ident_matching("infinite"))
      .is_ok()
    {
      return Ok(Self::Infinite);
    }

    let value = expect_number(input)?;
    if value < 0.0 {
      return Err(CssParseError::from_basic_kind(
        BasicParseErrorKind::QualifiedRuleInvalid,
      ));
    }

    Ok(Self::Number(value))
  }

  const VALID_TOKENS: &'static [&'static str] = &["<number>", "infinite"];
}

/// Parsed values for `animation-iteration-count`.
pub(crate) type AnimationIterationCounts = Box<[AnimationIterationCount]>;

impl_comma_list_from_css!(AnimationIterationCounts, AnimationIterationCount);

/// Supported values for `animation-direction`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub enum AnimationDirection {
  #[default]
  /// Plays from the first keyframe to the last keyframe.
  Normal,
  /// Plays from the last keyframe to the first keyframe.
  Reverse,
  /// Alternates between forward and reverse playback.
  Alternate,
  /// Alternates between reverse and forward playback.
  AlternateReverse,
}

impl_css_enum!(
  AnimationDirection,
  "normal" => AnimationDirection::Normal,
  "reverse" => AnimationDirection::Reverse,
  "alternate" => AnimationDirection::Alternate,
  "alternate-reverse" => AnimationDirection::AlternateReverse,
);

/// Parsed values for `animation-direction`.
pub(crate) type AnimationDirections = Box<[AnimationDirection]>;

impl_comma_list_from_css!(AnimationDirections, AnimationDirection);

/// Supported values for `animation-fill-mode`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub enum AnimationFillMode {
  #[default]
  /// Does not apply keyframe values outside the active interval.
  None,
  /// Keeps the final keyframe value after completion.
  Forwards,
  /// Applies the starting keyframe value during delay.
  Backwards,
  /// Applies both backwards and forwards fill behavior.
  Both,
}

impl_css_enum!(
  AnimationFillMode,
  "none" => AnimationFillMode::None,
  "forwards" => AnimationFillMode::Forwards,
  "backwards" => AnimationFillMode::Backwards,
  "both" => AnimationFillMode::Both,
);

/// Parsed values for `animation-fill-mode`.
pub(crate) type AnimationFillModes = Box<[AnimationFillMode]>;

impl_comma_list_from_css!(AnimationFillModes, AnimationFillMode);

/// Supported values for `animation-play-state`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub enum AnimationPlayState {
  #[default]
  /// The animation is actively progressing with time.
  Running,
  /// The animation is frozen and does not advance.
  Paused,
}

impl_css_enum!(
  AnimationPlayState,
  "running" => AnimationPlayState::Running,
  "paused" => AnimationPlayState::Paused,
);

/// Parsed values for `animation-play-state`.
pub(crate) type AnimationPlayStates = Box<[AnimationPlayState]>;

impl_comma_list_from_css!(AnimationPlayStates, AnimationPlayState);

/// Parsed value for one `animation` shorthand item.
#[derive(Debug, Clone, PartialEq, Default, TypedBuilder)]
#[builder(field_defaults(default))]
#[non_exhaustive]
pub struct Animation {
  /// Parsed `animation-duration`.
  pub duration: AnimationTime,
  /// Parsed `animation-delay`.
  pub delay: AnimationTime,
  /// Parsed `animation-timing-function`.
  pub timing_function: AnimationTimingFunction,
  /// Parsed `animation-iteration-count`.
  pub iteration_count: AnimationIterationCount,
  /// Parsed `animation-direction`.
  pub direction: AnimationDirection,
  /// Parsed `animation-fill-mode`.
  pub fill_mode: AnimationFillMode,
  /// Parsed `animation-play-state`.
  pub play_state: AnimationPlayState,
  /// Parsed `animation-name`, with `None` representing the CSS `none` keyword.
  #[builder(setter(strip_option))]
  pub name: Option<String>,
}

impl ComputedValue for Animation {}

impl<'i> FromCss<'i> for Animation {
  fn from_css_in(input: &mut Parser<'i>, _mode: ParseMode) -> ParseResult<'i, Self> {
    let mut animation = Self::default();
    let (mut has_duration, mut has_delay) = (false, false);

    while !input.is_exhausted() && !next_is_comma(input) {
      if let Ok(value) = input.try_parse(AnimationTime::from_css) {
        // Blink's `ConsumeAnimationShorthand` offers a time to `animation-duration`, which takes
        // no negative literal, before `animation-delay`.
        if !has_duration && let Some(duration) = value.clone().non_negative() {
          animation.duration = duration;
          has_duration = true;
        } else if !has_delay {
          animation.delay = value;
          has_delay = true;
        } else {
          return Err(input.new_error_for_next_token());
        }
        continue;
      }

      if let Ok(value) = input.try_parse(AnimationTimingFunction::from_css) {
        animation.timing_function = value;
        continue;
      }

      if let Ok(value) = input.try_parse(AnimationIterationCount::from_css) {
        animation.iteration_count = value;
        continue;
      }

      if let Ok(value) = input.try_parse(AnimationDirection::from_css) {
        animation.direction = value;
        continue;
      }

      if let Ok(value) = input.try_parse(AnimationFillMode::from_css) {
        animation.fill_mode = value;
        continue;
      }

      if let Ok(value) = input.try_parse(AnimationPlayState::from_css) {
        animation.play_state = value;
        continue;
      }

      if let Ok(value) = input.try_parse(AnimationName::from_css) {
        animation.name = value;
        continue;
      }

      return Err(input.new_error_for_next_token());
    }

    Ok(animation)
  }

  const VALID_TOKENS: &'static [&'static str] = Animations::VALID_TOKENS;
}

/// Parsed values for the `animation` shorthand.
pub(crate) type Animations = Box<[Animation]>;

impl_comma_list_from_css!(
  Animations,
  Animation,
  &[
    "<time>",
    "<easing-function>",
    "<number>",
    "infinite",
    "normal",
    "reverse",
    "alternate",
    "alternate-reverse",
    "none",
    "forwards",
    "backwards",
    "both",
    "running",
    "paused",
    "<custom-ident>",
    "<string>",
  ]
);

impl TailwindPropertyParser for Animations {
  fn parse_tw(token: &str) -> Option<Self> {
    match_ignore_ascii_case! {token,
      "none" => Some(Box::from([Animation::default()])),
      "spin" => Some(Box::from([Animation {
        duration: AnimationTime::Seconds(1.0),
        timing_function: AnimationTimingFunction::Linear,
        iteration_count: AnimationIterationCount::Infinite,
        name: Some("spin".to_string()),
        ..Animation::default()
      }])),
      "ping" => Some(Box::from([Animation {
        duration: AnimationTime::Seconds(1.0),
        timing_function: AnimationTimingFunction::CubicBezier(0.0, 0.0, 0.2, 1.0),
        iteration_count: AnimationIterationCount::Infinite,
        name: Some("ping".to_string()),
        ..Animation::default()
      }])),
      "pulse" => Some(Box::from([Animation {
        duration: AnimationTime::Seconds(2.0),
        timing_function: AnimationTimingFunction::CubicBezier(0.4, 0.0, 0.6, 1.0),
        iteration_count: AnimationIterationCount::Infinite,
        name: Some("pulse".to_string()),
        ..Animation::default()
      }])),
      "bounce" => Some(Box::from([Animation {
        duration: AnimationTime::Seconds(1.0),
        iteration_count: AnimationIterationCount::Infinite,
        name: Some("bounce".to_string()),
        ..Animation::default()
      }])),
      _ => None,
    }
  }

  fn parse_tw_with_arbitrary(token: &str) -> Option<Self> {
    if let Some(value) = token
      .strip_prefix('[')
      .and_then(|value| value.strip_suffix(']'))
    {
      let value = if value.contains('_') {
        Cow::Owned(value.replace('_', " "))
      } else {
        Cow::Borrowed(value)
      };

      return Self::from_css_str(&value).ok();
    }

    Self::parse_tw(token)
  }
}

fn parse_timing_keyword<'i>(input: &mut Parser<'i>) -> ParseResult<'i, AnimationTimingFunction> {
  let token = input.next()?;
  let Token::Ident(ident) = token else {
    return Err(unexpected_token!(AnimationTimingFunction, token));
  };

  match_ignore_ascii_case! {ident,
    "linear" => Ok(AnimationTimingFunction::Linear),
    "ease" => Ok(AnimationTimingFunction::Ease),
    "ease-in" => Ok(AnimationTimingFunction::EaseIn),
    "ease-out" => Ok(AnimationTimingFunction::EaseOut),
    "ease-in-out" => Ok(AnimationTimingFunction::EaseInOut),
    "step-start" => Ok(AnimationTimingFunction::StepStart),
    "step-end" => Ok(AnimationTimingFunction::StepEnd),
    _ => Err(unexpected_token!(AnimationTimingFunction, token)),
  }
}

fn parse_step_position<'i>(input: &mut Parser<'i>) -> ParseResult<'i, StepPosition> {
  let token = input.next()?;
  let Token::Ident(ident) = token else {
    return Err(unexpected_token!(AnimationTimingFunction, token));
  };

  match_ignore_ascii_case! {ident,
    "start" | "jump-start" => Ok(StepPosition::Start),
    "end" | "jump-end" => Ok(StepPosition::End),
    "jump-both" => Ok(StepPosition::JumpBoth),
    "jump-none" => Ok(StepPosition::JumpNone),
    _ => Err(unexpected_token!(AnimationTimingFunction, token)),
  }
}

fn parse_steps_function<'i>(input: &mut Parser<'i>) -> ParseResult<'i, AnimationTimingFunction> {
  input.expect_function_matching("steps")?;
  parse_nested_block(input, |input| {
    let count = input.expect_integer()?;
    if count <= 0 {
      return Err(CssParseError::from_basic_kind(
        BasicParseErrorKind::QualifiedRuleInvalid,
      ));
    }

    let position = if input.try_parse(Parser::expect_comma).is_ok() {
      parse_step_position(input)?
    } else {
      StepPosition::End
    };

    if position == StepPosition::JumpNone && count < 2 {
      return Err(CssParseError::from_basic_kind(
        BasicParseErrorKind::QualifiedRuleInvalid,
      ));
    }

    Ok(AnimationTimingFunction::Steps(count as u32, position))
  })
}

fn expect_number<'i>(input: &mut Parser<'i>) -> ParseResult<'i, f32> {
  let token = input.next()?;
  let Token::Number { value, .. } = token else {
    return Err(unexpected_token!(AnimationTime, token));
  };
  Ok(*value)
}

/// The `index`th entry of an `animation-*` list, repeating the list to fit; the initial value when empty.
pub(crate) fn repeated_list_value<T: Clone + Default>(values: &[T], index: usize) -> T {
  if values.is_empty() {
    return T::default();
  }

  values[index % values.len()].clone()
}

fn cubic_bezier_sample(x1: f32, y1: f32, x2: f32, y2: f32, progress: f32) -> f32 {
  fn sample_curve(a: f32, b: f32, c: f32, t: f32) -> f32 {
    ((a * t + b) * t + c) * t
  }

  fn sample_derivative(a: f32, b: f32, c: f32, t: f32) -> f32 {
    (3.0 * a * t + 2.0 * b) * t + c
  }

  let cx = 3.0 * x1;
  let bx = 3.0 * (x2 - x1) - cx;
  let ax = 1.0 - cx - bx;
  let cy = 3.0 * y1;
  let by = 3.0 * (y2 - y1) - cy;
  let ay = 1.0 - cy - by;

  let mut t = progress.clamp(0.0, 1.0);
  for _ in 0..6 {
    let x = sample_curve(ax, bx, cx, t) - progress;
    let derivative = sample_derivative(ax, bx, cx, t);
    if derivative.abs() < f32::EPSILON {
      break;
    }
    t = (t - x / derivative).clamp(0.0, 1.0);
  }

  sample_curve(ay, by, cy, t)
}

fn steps_sample(step_count: u32, position: StepPosition, progress: f32, before: bool) -> f32 {
  let steps = step_count as f32;
  let progress = progress.clamp(0.0, 1.0);

  // Jumps differ from steps when both or neither end point is discontinuous.
  // https://drafts.csswg.org/css-easing-1/#step-easing-functions
  let (jumps, start_offset) = match position {
    StepPosition::Start => (steps, 1.0),
    StepPosition::End => (steps, 0.0),
    StepPosition::JumpBoth => (steps + 1.0, 1.0),
    StepPosition::JumpNone => ((steps - 1.0).max(1.0), 0.0),
  };

  let scaled = progress * steps;
  let mut current_step = (scaled + start_offset).floor();
  if before && scaled.fract() == 0.0 {
    current_step -= 1.0;
  }

  current_step.clamp(0.0, jumps) / jumps
}

impl AnimationTimingFunction {
  /// Samples the easing curve at `progress`. `before` marks a sample taken from
  /// the interval before the animation's active phase, where a step function
  /// sitting exactly on a jump takes the lower step.
  /// https://drafts.csswg.org/css-easing-1/#step-easing-algo
  pub(crate) fn apply(self, progress: f32, before: bool) -> f32 {
    match self {
      Self::Linear => progress,
      Self::Ease => cubic_bezier_sample(0.25, 0.1, 0.25, 1.0, progress),
      Self::EaseIn => cubic_bezier_sample(0.42, 0.0, 1.0, 1.0, progress),
      Self::EaseOut => cubic_bezier_sample(0.0, 0.0, 0.58, 1.0, progress),
      Self::EaseInOut => cubic_bezier_sample(0.42, 0.0, 0.58, 1.0, progress),
      Self::StepStart => steps_sample(1, StepPosition::Start, progress, before),
      Self::StepEnd => steps_sample(1, StepPosition::End, progress, before),
      Self::Steps(count, position) => steps_sample(count, position, progress, before),
      Self::CubicBezier(x1, y1, x2, y2) => cubic_bezier_sample(x1, y1, x2, y2, progress),
      Self::LinearCurve(curve) => curve.apply(progress),
    }
  }
}

impl ToCss for AnimationTime {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    match self {
      // Blink's `CSSNumericLiteralValue`, which keeps the unit the author wrote.
      Self::Milliseconds(milliseconds) => {
        write!(
          dest,
          "{}",
          NumericLiteral::new(f64::from(*milliseconds), "ms")
        )
      }
      Self::Seconds(seconds) => write!(dest, "{}", NumericLiteral::new(f64::from(*seconds), "s")),
      Self::Math(expr) => expr.to_css(dest),
    }
  }
}

impl ToCss for StepPosition {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    match self {
      Self::Start => dest.write_str("start"),
      Self::End => dest.write_str("end"),
      Self::JumpBoth => dest.write_str("jump-both"),
      Self::JumpNone => dest.write_str("jump-none"),
    }
  }
}

impl ToCss for AnimationTimingFunction {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    match self {
      Self::Linear => dest.write_str("linear"),
      Self::Ease => dest.write_str("ease"),
      Self::EaseIn => dest.write_str("ease-in"),
      Self::EaseOut => dest.write_str("ease-out"),
      Self::EaseInOut => dest.write_str("ease-in-out"),
      Self::StepStart => dest.write_str("step-start"),
      Self::StepEnd => dest.write_str("step-end"),
      Self::Steps(count, position) => {
        write!(dest, "steps({count}")?;
        if *position != StepPosition::End {
          dest.write_str(", ")?;
          position.to_css(dest)?;
        }
        dest.write_char(')')
      }
      Self::CubicBezier(x1, y1, x2, y2) => write!(dest, "cubic-bezier({x1}, {y1}, {x2}, {y2})"),
      Self::LinearCurve(curve) => curve.to_css(dest),
    }
  }
}

impl ToCss for AnimationIterationCount {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    match self {
      Self::Number(n) => write!(dest, "{n}"),
      Self::Infinite => dest.write_str("infinite"),
    }
  }
}

impl ToCss for Animation {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    if let Some(ref name) = self.name {
      let needs_quoting = name
        .chars()
        .any(|c| !matches!(c, 'a'..='z' | 'A'..='Z' | '0'..='9' | '_' | '-'));
      if needs_quoting {
        serialize_string(name, dest)?;
      } else {
        dest.write_str(name)?;
      }
    } else {
      dest.write_str("none")?;
    }
    dest.write_char(' ')?;
    self.duration.to_css(dest)?;
    dest.write_char(' ')?;
    self.timing_function.to_css(dest)?;
    dest.write_char(' ')?;
    self.delay.to_css(dest)?;
    dest.write_char(' ')?;
    self.iteration_count.to_css(dest)?;
    dest.write_char(' ')?;
    self.direction.to_css(dest)?;
    dest.write_char(' ')?;
    self.fill_mode.to_css(dest)?;
    dest.write_char(' ')?;
    self.play_state.to_css(dest)
  }
}

#[cfg(test)]
mod tests {
  use std::assert_matches;

  use super::*;
  use crate::{style::PropertySyntax, viewport::Viewport};

  /// Blink's `ConsumeTime` rejects a unitless `0`, which Chrome reads as the iteration count in
  /// the `animation` shorthand. `CSS.registerProperty` throws for it as a `<time>` initial value.
  #[test]
  fn a_time_needs_its_unit() {
    assert!(AnimationTime::from_css_str("0").is_err());
    assert!(AnimationDurations::from_css_str("1s, 0").is_err());
    assert_eq!(
      Animations::from_css_str("0 fade"),
      Ok(Box::from([Animation {
        iteration_count: AnimationIterationCount::Number(0.0),
        name: Some("fade".to_string()),
        ..Animation::default()
      }]))
    );
    assert!(
      "<time>"
        .parse::<PropertySyntax>()
        .is_ok_and(|syntax| syntax.compute("0", None).is_none())
    );
  }

  #[test]
  fn parse_animation_time() {
    assert_eq!(
      AnimationTime::from_css_str("150ms"),
      Ok(AnimationTime::from_milliseconds(150.0))
    );
    assert_eq!(
      AnimationTime::from_css_str("2s"),
      Ok(AnimationTime::Seconds(2.0))
    );
  }

  /// Chrome serializes a specified literal time in the unit it was written in, as Blink's
  /// `CSSNumericLiteralValue` keeps it: `animation-duration: 1.5s` reads back as `1.5s`.
  #[test]
  fn a_time_keeps_its_unit() {
    for (source, specified) in [
      ("1.5s", "1.5s"),
      ("1500ms", "1500ms"),
      ("0s", "0s"),
      ("0.1234567s", "0.123457s"),
      ("1e7ms", "1e+07ms"),
      ("-0s", "0s"),
    ] {
      assert_eq!(
        AnimationTime::from_css_str(source).map(|time| time.to_css_string()),
        Ok(specified.to_owned()),
        "{source}"
      );
    }
    assert_eq!(
      AnimationTime::from_css_str("1.5s").map(|time| {
        time.milliseconds(
          &SizingContext::builder()
            .viewport(Viewport::new((100, 100)))
            .build(),
        )
      }),
      Ok(1500.0)
    );
  }

  #[test]
  fn parse_animation_names() {
    assert_matches!(
      AnimationNames::from_css_str("fade, slide"),
      Ok(names) if names.as_ref() == [Some("fade".to_string()), Some("slide".to_string())]
    );
  }

  #[test]
  fn parse_quoted_animation_names() {
    assert_matches!(
      AnimationNames::from_css_str("\"fade\", slide"),
      Ok(names) if names.as_ref() == [Some("fade".to_string()), Some("slide".to_string())]
    );
  }

  #[test]
  fn parse_animation_names_with_none_entry() {
    assert_matches!(
      AnimationNames::from_css_str("none, slide"),
      Ok(names) if names.as_ref() == [None, Some("slide".to_string())]
    );
  }

  #[test]
  fn parse_steps_timing_functions() {
    assert_eq!(
      AnimationTimingFunction::from_css_str("step-start"),
      Ok(AnimationTimingFunction::StepStart)
    );
    assert_eq!(
      AnimationTimingFunction::from_css_str("step-end"),
      Ok(AnimationTimingFunction::StepEnd)
    );
    assert_eq!(
      AnimationTimingFunction::from_css_str("steps(4, end)"),
      Ok(AnimationTimingFunction::Steps(4, StepPosition::End))
    );
    assert_eq!(
      AnimationTimingFunction::from_css_str("steps(4)"),
      Ok(AnimationTimingFunction::Steps(4, StepPosition::End))
    );
    assert_eq!(
      AnimationTimingFunction::from_css_str("steps(4, jump-start)"),
      Ok(AnimationTimingFunction::Steps(4, StepPosition::Start))
    );
    assert_eq!(
      AnimationTimingFunction::from_css_str("steps(4, jump-none)"),
      Ok(AnimationTimingFunction::Steps(4, StepPosition::JumpNone))
    );
    assert_eq!(
      AnimationTimingFunction::from_css_str("steps(4, jump-both)"),
      Ok(AnimationTimingFunction::Steps(4, StepPosition::JumpBoth))
    );
  }

  #[test]
  fn reject_single_step_jump_none() {
    assert!(AnimationTimingFunction::from_css_str("steps(1, jump-none)").is_err());
  }

  #[test]
  fn steps_timing_functions_sample_as_staircase() {
    let sample = |css: &str, progress: f32| {
      AnimationTimingFunction::from_css_str(css)
        .unwrap()
        .apply(progress, false)
    };

    for (progress, expected) in [(0.0, 0.0), (0.3, 0.25), (0.6, 0.5), (1.0, 1.0)] {
      assert_eq!(sample("steps(4, jump-end)", progress), expected);
    }

    for (progress, expected) in [(0.0, 0.0), (0.3, 1.0 / 3.0), (0.6, 2.0 / 3.0), (1.0, 1.0)] {
      assert_eq!(sample("steps(4, jump-none)", progress), expected);
    }

    for (progress, expected) in [(0.0, 0.2), (0.3, 0.4), (0.6, 0.6), (1.0, 1.0)] {
      assert_eq!(sample("steps(4, jump-both)", progress), expected);
    }

    for (progress, expected) in [(0.0, 0.25), (0.3, 0.5), (0.6, 0.75), (1.0, 1.0)] {
      assert_eq!(sample("steps(4, jump-start)", progress), expected);
    }
  }

  #[test]
  fn steps_timing_functions_hold_the_lower_step_before_the_active_phase() {
    let sample = |css: &str, progress: f32| {
      AnimationTimingFunction::from_css_str(css)
        .unwrap()
        .apply(progress, true)
    };

    // A backwards-filled delay samples progress 0, which sits on a jump for
    // every start-anchored position.
    assert_eq!(sample("steps(4, jump-start)", 0.0), 0.0);
    assert_eq!(sample("steps(4, jump-both)", 0.0), 0.0);
    assert_eq!(sample("steps(4, jump-end)", 0.0), 0.0);
    assert_eq!(sample("step-start", 0.0), 0.0);

    // Reverse playback fills from the far end instead.
    assert_eq!(sample("steps(4, jump-end)", 1.0), 0.75);
    assert_eq!(sample("steps(4, jump-start)", 1.0), 1.0);

    // Away from a jump the flag changes nothing.
    assert_eq!(sample("steps(4, jump-end)", 0.3), 0.25);
  }

  #[test]
  fn steps_timing_functions_serialize_without_a_default_position() {
    let round_trip = |css: &str| {
      AnimationTimingFunction::from_css_str(css)
        .unwrap()
        .to_css_string()
    };

    assert_eq!(round_trip("steps(4)"), "steps(4)");
    assert_eq!(round_trip("steps(4, end)"), "steps(4)");
    assert_eq!(round_trip("steps(4, jump-end)"), "steps(4)");
    assert_eq!(round_trip("steps(4, jump-start)"), "steps(4, start)");
    assert_eq!(round_trip("steps(4, jump-none)"), "steps(4, jump-none)");
    assert_eq!(round_trip("steps(4, jump-both)"), "steps(4, jump-both)");
  }

  #[test]
  fn parse_animation_shorthand_with_steps() {
    assert_eq!(
      Animations::from_css_str("fade 1s steps(4, jump-none)"),
      Ok(Box::from([Animation {
        duration: AnimationTime::Seconds(1.0),
        timing_function: AnimationTimingFunction::Steps(4, StepPosition::JumpNone),
        name: Some("fade".to_string()),
        ..Animation::default()
      }]))
    );
  }

  #[test]
  fn reject_invalid_cubic_bezier_x_coordinates() {
    assert!(AnimationTimingFunction::from_css_str("cubic-bezier(-0.1, 0, 0.2, 1)").is_err());
    assert!(AnimationTimingFunction::from_css_str("cubic-bezier(0.1, 0, 1.2, 1)").is_err());
  }

  #[test]
  fn reject_negative_animation_iteration_count() {
    assert!(AnimationIterationCount::from_css_str("-1").is_err());
  }

  #[test]
  fn cubic_bezier_preserves_overshoot() {
    let function =
      AnimationTimingFunction::from_css_str("cubic-bezier(0.68, -0.6, 0.32, 1.6)").unwrap();

    let early = function.apply(0.2, false);
    let late = function.apply(0.8, false);

    assert!(early < 0.0, "expected negative overshoot, got {early}");
    assert!(late > 1.0, "expected positive overshoot, got {late}");
  }

  #[test]
  fn repeated_list_value_wraps() {
    let values: AnimationDirections =
      [AnimationDirection::Normal, AnimationDirection::Reverse].into();
    assert_eq!(repeated_list_value(&values, 2), AnimationDirection::Normal);
  }

  #[test]
  fn parse_animation_shorthand() {
    assert_eq!(
      Animations::from_css_str("fade 1s ease-in 200ms 2 alternate both paused"),
      Ok(Box::from([Animation {
        duration: AnimationTime::Seconds(1.0),
        delay: AnimationTime::from_milliseconds(200.0),
        timing_function: AnimationTimingFunction::EaseIn,
        iteration_count: AnimationIterationCount::Number(2.0),
        direction: AnimationDirection::Alternate,
        fill_mode: AnimationFillMode::Both,
        play_state: AnimationPlayState::Paused,
        name: Some("fade".to_string()),
      }]))
    );
  }

  #[test]
  fn parse_animation_shorthand_with_quoted_name() {
    assert_eq!(
      Animations::from_css_str("\"fade\" 1s linear"),
      Ok(Box::from([Animation {
        duration: AnimationTime::Seconds(1.0),
        timing_function: AnimationTimingFunction::Linear,
        name: Some("fade".to_string()),
        ..Animation::default()
      }]))
    );
  }

  #[test]
  fn parse_multiple_animation_shorthand_values() {
    assert_eq!(
      Animations::from_css_str("fade 1s linear, 2s slide"),
      Ok(Box::from([
        Animation {
          duration: AnimationTime::Seconds(1.0),
          timing_function: AnimationTimingFunction::Linear,
          name: Some("fade".to_string()),
          ..Animation::default()
        },
        Animation {
          duration: AnimationTime::Seconds(2.0),
          name: Some("slide".to_string()),
          ..Animation::default()
        },
      ]))
    );
  }
}
