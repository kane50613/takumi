use rustc_hash::FxHashMap;
#[cfg(feature = "animation")]
use std::cell::Cell;
use std::{borrow::Cow, error::Error, fmt, fmt::Write as _, mem::needs_drop, sync::Arc};

use cssparser::{
  BasicParseErrorKind, ParseError as CssParseError, ParseErrorKind, Parser, ParserState, Token,
  serialize_identifier, serialize_name, serialize_string,
};

use crate::style::{
  AbsoluteColor, SizingContext, merge_enum_values,
  values::{math::lcm, number::NumericLiteral},
};

/// Parser result type alias for CSS property parsers.
pub(crate) type ParseResult<'i, T> = Result<T, CssParseError<ValueError<'i>>>;

/// Keeps every parser's result small and formats the diagnostic only when a caller displays it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ValueError<'i>(Box<ValueErrorKind<'i>>);

#[derive(Debug, Clone, PartialEq)]
enum ValueErrorKind<'i> {
  Message(Cow<'i, str>),
  /// `token` where `expect` asked for one of `valid_tokens`.
  UnexpectedToken {
    token: Token<'i>,
    expect: CssExpectedMessage,
    valid_tokens: &'static [&'static str],
  },
}

impl<'i> ValueError<'i> {
  pub(crate) fn invalid(message: impl Into<Cow<'i, str>>) -> CssParseError<Self> {
    CssParseError::custom(Self(Box::new(ValueErrorKind::Message(message.into()))))
  }

  #[cold]
  #[inline(never)]
  pub(crate) fn unexpected_token(
    token: &Token<'i>,
    expect: CssExpectedMessage,
    valid_tokens: &'static [&'static str],
  ) -> CssParseError<Self> {
    CssParseError::custom(Self(Box::new(ValueErrorKind::UnexpectedToken {
      token: token.clone(),
      expect,
      valid_tokens,
    })))
  }

  pub(crate) fn token_css(&self) -> Option<String> {
    match self.0.as_ref() {
      ValueErrorKind::UnexpectedToken { token, .. } => Some(format_token(token)),
      ValueErrorKind::Message(_) => None,
    }
  }
}

fn write_token_number(value: f32, int_value: Option<i32>, has_sign: bool, out: &mut String) {
  if value == 0.0 && value.is_sign_negative() {
    out.push_str("-0");
    return;
  }
  if has_sign && value >= 0.0 {
    out.push('+');
  }
  if let Some(int) = int_value {
    let _ = write!(out, "{int}");
  } else {
    let _ = write!(out, "{}", NumericLiteral::new(f64::from(value), ""));
    if value.fract() == 0.0 && value.abs() < 1e6 {
      out.push_str(".0");
    }
  }
}

fn format_token(token: &Token<'_>) -> String {
  let mut out = String::new();

  match token {
    Token::Ident(value) => {
      let _ = serialize_identifier(value, &mut out);
    }
    Token::AtKeyword(value) => {
      out.push('@');
      let _ = serialize_identifier(value, &mut out);
    }
    Token::Hash(value) => {
      out.push('#');
      let _ = serialize_name(value, &mut out);
    }
    Token::IDHash(value) => {
      out.push('#');
      let _ = serialize_identifier(value, &mut out);
    }
    Token::QuotedString(value) => {
      let _ = serialize_string(value, &mut out);
    }
    Token::UnquotedUrl(value) => {
      out.push_str("url(");
      let _ = serialize_string(value, &mut out);
      out.push(')');
    }
    Token::Delim(value) => {
      out.push(*value);
    }
    Token::Number {
      value,
      int_value,
      has_sign,
    } => {
      write_token_number(*value, *int_value, *has_sign, &mut out);
    }
    Token::Percentage {
      unit_value,
      int_value,
      has_sign,
    } => {
      write_token_number(*unit_value * 100.0, *int_value, *has_sign, &mut out);
      out.push('%');
    }
    Token::Dimension {
      value,
      int_value,
      has_sign,
      unit,
    } => {
      write_token_number(*value, *int_value, *has_sign, &mut out);
      let _ = serialize_identifier(unit, &mut out);
    }
    Token::WhiteSpace(content) => {
      out.push_str(content);
    }
    Token::Comment(content) => {
      out.push_str("/*");
      out.push_str(content);
      out.push_str("*/");
    }
    Token::Colon => out.push(':'),
    Token::Semicolon => out.push(';'),
    Token::Comma => out.push(','),
    Token::IncludeMatch => out.push_str("~="),
    Token::DashMatch => out.push_str("|="),
    Token::PrefixMatch => out.push_str("^="),
    Token::SuffixMatch => out.push_str("$="),
    Token::SubstringMatch => out.push_str("*="),
    Token::CDO => out.push_str("<!--"),
    Token::CDC => out.push_str("-->"),
    Token::Function(name) => {
      let _ = serialize_identifier(name, &mut out);
      out.push('(');
    }
    Token::ParenthesisBlock => out.push('('),
    Token::SquareBracketBlock => out.push('['),
    Token::CurlyBracketBlock => out.push('{'),
    Token::BadUrl(contents) => {
      out.push_str("url(");
      out.push_str(contents);
      out.push(')');
    }
    Token::BadString(value) => {
      let mut quoted = String::new();
      let _ = serialize_string(value, &mut quoted);
      out.push_str(quoted.strip_suffix('"').unwrap_or(&quoted));
    }
    Token::CloseParenthesis => out.push(')'),
    Token::CloseSquareBracket => out.push(']'),
    Token::CloseCurlyBracket => out.push('}'),
  }

  out
}

impl fmt::Display for ValueError<'_> {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    match self.0.as_ref() {
      ValueErrorKind::Message(message) => f.write_str(message),
      ValueErrorKind::UnexpectedToken {
        token,
        expect,
        valid_tokens,
      } => {
        f.write_str(&expect.build_message(&format_token(token), merge_enum_values(valid_tokens)))
      }
    }
  }
}

/// The error of [`FromCssStr::from_css_str`], keeping `cssparser` out of the public API.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
  message: String,
}

impl fmt::Display for ParseError {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str(&self.message)
  }
}

impl Error for ParseError {}

impl ParseError {
  /// Stringifies an internal `cssparser` error into an owned [`ParseError`].
  fn from_css_error(error: &CssParseError<ValueError<'_>>) -> Self {
    let message = match &error.kind {
      ParseErrorKind::Custom(message) => message.to_string(),
      basic => basic.to_string(),
    };

    Self { message }
  }
}

/// Parses a CSS value type from a string.
pub trait FromCssStr: Sized {
  /// Parses `source` into this value type.
  fn from_css_str(source: &str) -> Result<Self, ParseError>;
}

impl<T> FromCssStr for T
where
  T: for<'i> FromCss<'i>,
{
  fn from_css_str(source: &str) -> Result<Self, ParseError> {
    let mut parser = Parser::new(source);

    Self::from_css(&mut parser).map_err(|error| ParseError::from_css_error(&error))
  }
}

/// Compact identifiers for frequently reused CSS syntax tokens.
/// Total length of `lists` flattened, for sizing the [`merge_token_lists`] array.
pub(crate) const fn merged_token_len(lists: &[&[&'static str]]) -> usize {
  let (mut len, mut list) = (0, 0);
  while list < lists.len() {
    len += lists[list].len();
    list += 1;
  }
  len
}

/// Concatenates token lists into a single array, e.g. to build a shorthand's `VALID_TOKENS` from
/// its longhands'. `N` must be [`merged_token_len`].
pub(crate) const fn merge_token_lists<const N: usize>(
  lists: &[&[&'static str]],
) -> [&'static str; N] {
  let mut merged = [""; N];
  let (mut index, mut list) = (0, 0);
  while list < lists.len() {
    let tokens = lists[list];
    let mut token = 0;
    while token < tokens.len() {
      merged[index] = tokens[token];
      index += 1;
      token += 1;
    }
    list += 1;
  }
  merged
}

/// The index of the keyword `ident` names in `tokens`, skipping `<syntax>` entries, which an
/// escaped ident could otherwise spell.
#[inline(never)]
pub(crate) fn keyword_index(ident: &str, tokens: &[&'static str]) -> Option<usize> {
  tokens
    .iter()
    .position(|token| !token.starts_with('<') && ident.eq_ignore_ascii_case(token))
}

#[inline(never)]
pub(crate) fn try_keyword_index(input: &mut Parser<'_>, tokens: &[&'static str]) -> Option<usize> {
  input
    .try_parse(|input| {
      let ident = input.expect_ident().map_err(|_| ())?;
      keyword_index(ident, tokens).ok_or(())
    })
    .ok()
}

pub(crate) enum BoxAlignmentMatch {
  Plain(usize),
  Safe(usize, Option<bool>),
}

#[inline(never)]
pub(crate) fn parse_box_alignment<'i>(
  input: &mut Parser<'i>,
  safe: &[&'static str],
  plain: &[&'static str],
  valid_tokens: &'static [&'static str],
  expect: CssExpectedMessage,
) -> ParseResult<'i, BoxAlignmentMatch> {
  let mut overflow_position = None;

  loop {
    let token = input.next()?;

    let Token::Ident(ident) = token else {
      return Err(ValueError::unexpected_token(token, expect, valid_tokens));
    };

    if ident.eq_ignore_ascii_case("safe") || ident.eq_ignore_ascii_case("unsafe") {
      if overflow_position
        .replace(ident.eq_ignore_ascii_case("safe"))
        .is_some()
      {
        return Err(ValueError::unexpected_token(token, expect, valid_tokens));
      }
      continue;
    }

    if let Some(index) = keyword_index(ident, safe) {
      return Ok(BoxAlignmentMatch::Safe(index, overflow_position));
    }

    if overflow_position.is_none()
      && ident.eq_ignore_ascii_case("first")
      && let Some(index) = keyword_index("baseline", plain)
    {
      input.expect_ident_matching("baseline")?;
      return Ok(BoxAlignmentMatch::Plain(index));
    }

    if let Some(index) = keyword_index(ident, plain) {
      if overflow_position.unwrap_or(false) {
        return Err(ValueError::unexpected_token(token, expect, valid_tokens));
      }
      return Ok(BoxAlignmentMatch::Plain(index));
    }

    return Err(ValueError::unexpected_token(token, expect, valid_tokens));
  }
}

#[inline(never)]
pub(crate) fn parse_enum_keyword<'i>(
  input: &mut Parser<'i>,
  valid_tokens: &'static [&'static str],
  expect: CssExpectedMessage,
) -> ParseResult<'i, usize> {
  let token = input.next()?;

  let Token::Ident(ident) = token else {
    return Err(ValueError::unexpected_token(token, expect, valid_tokens));
  };

  keyword_index(ident, valid_tokens)
    .ok_or_else(|| ValueError::unexpected_token(token, expect, valid_tokens))
}

#[inline(never)]
pub(crate) fn parse_ident_enum_keyword<'i>(
  input: &mut Parser<'i>,
  valid_tokens: &'static [&'static str],
  expect: CssExpectedMessage,
) -> ParseResult<'i, usize> {
  let ident = input.expect_ident()?;

  keyword_index(ident, valid_tokens).ok_or_else(|| {
    ValueError::unexpected_token(&Token::Ident(ident.to_owned()), expect, valid_tokens)
  })
}

/// The keyword in `tokens` that `impl_css_enum` lists first for `value` among the parallel
/// `values`, which is its canonical keyword since aliases follow it.
pub(crate) fn enum_keyword<T: PartialEq>(
  value: &T,
  values: &[T],
  tokens: &[&'static str],
) -> &'static str {
  values
    .iter()
    .position(|candidate| candidate == value)
    .and_then(|index| tokens.get(index).copied())
    .unwrap_or_default()
}

/// Defines reusable message templates for CSS parse errors.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub(crate) enum CssExpectedMessage {
  /// Expects a value or the `none` keyword.
  ValueOrNone,
  /// Expects exactly one value.
  OneValue,
  /// Expects one or two values.
  OneOrTwoValues,
  /// Expects one to four values.
  OneToFourValues,
  /// Expects the border-radius shorthand grammar.
  BorderRadius,
}

impl CssExpectedMessage {
  /// Builds the parse-error message for an unexpected token.
  pub(crate) fn build_message(&self, token: &str, valid_tokens: String) -> String {
    match self {
      Self::ValueOrNone => {
        format!("Unexpected token: {token}, expected a value of {valid_tokens} or 'none'")
      }
      Self::OneValue => format!("Unexpected token: {token}, expected a value of {valid_tokens}"),
      Self::OneOrTwoValues => {
        format!("Unexpected token: {token}, expected 1 ~ 2 values of {valid_tokens}")
      }
      Self::OneToFourValues => {
        format!("Unexpected token: {token}, expected 1 ~ 4 values of {valid_tokens}")
      }
      Self::BorderRadius => format!(
        "Unexpected token: {token}, expected 1 to 4 length values for width, optionally followed by '/' and 1 to 4 length values for height"
      ),
    }
  }
}

/// Blink's `CSSParserMode`, whose `kSVGAttributeMode` passes `ShouldAcceptUnitlessLength`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ParseMode {
  Css,
  SvgAttribute,
}

/// A CSS value and the grammar of the attribute or declaration that contains it.
pub(crate) struct ValueParser<'a, 'i> {
  input: &'a mut Parser<'i>,
  pub(crate) mode: ParseMode,
}

impl ParseMode {
  pub(crate) fn parser<'a, 'i>(self, input: &'a mut Parser<'i>) -> ValueParser<'a, 'i> {
    ValueParser { input, mode: self }
  }
}

impl<'i> std::ops::Deref for ValueParser<'_, 'i> {
  type Target = Parser<'i>;

  fn deref(&self) -> &Self::Target {
    self.input
  }
}

impl std::ops::DerefMut for ValueParser<'_, '_> {
  fn deref_mut(&mut self) -> &mut Self::Target {
    self.input
  }
}

impl<'i> ValueParser<'_, 'i> {
  pub(crate) fn try_value<T>(
    &mut self,
    parse: impl FnOnce(&mut ValueParser<'_, 'i>) -> ParseResult<'i, T>,
  ) -> ParseResult<'i, T> {
    self
      .input
      .try_parse(|input| parse(&mut self.mode.parser(input)))
  }

  pub(crate) fn nested<T>(
    &mut self,
    mut parse: impl FnMut(&mut ValueParser<'_, 'i>) -> ParseResult<'i, T>,
  ) -> ParseResult<'i, T> {
    crate::style::parse_nested_block(self.input, |input| parse(&mut self.mode.parser(input)))
  }

  pub(crate) fn comma_separated<T>(
    &mut self,
    mut parse: impl FnMut(&mut ValueParser<'_, 'i>) -> ParseResult<'i, T>,
  ) -> ParseResult<'i, Vec<T>> {
    crate::style::parse_comma_separated(self.input, |input| parse(&mut self.mode.parser(input)))
  }
}

/// Trait for types that can be parsed from CSS.
pub(crate) trait FromCss<'i> {
  /// Parses the type in the current grammar.
  fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self>
  where
    Self: Sized;

  /// Parses the type as a style sheet writes it.
  fn from_css(input: &mut Parser<'i>) -> ParseResult<'i, Self>
  where
    Self: Sized,
  {
    Self::from_css_in(&mut ParseMode::Css.parser(input))
  }

  /// The keywords this type accepts, and the `<syntax>` of each other value it takes, for
  /// parse errors.
  const VALID_TOKENS: &'static [&'static str];

  /// Message template used when building parse errors for this type.
  const EXPECT_MESSAGE: CssExpectedMessage = CssExpectedMessage::OneValue;
}

enum NonePrefix {
  None,
  NoneBeforeComma(ParserState),
  Other,
}

#[inline(never)]
fn parse_none_prefix(input: &mut Parser<'_>) -> NonePrefix {
  let start = input.state();

  if input.try_parse(|i| i.expect_ident_matching("none")).is_ok() {
    let after_none = input.state();

    if input.try_parse(Parser::expect_comma).is_err() {
      return NonePrefix::None;
    }

    // `none, ...` starts a list whose first item is `none`, as `background-image: none, none`.
    input.reset(&start);
    return NonePrefix::NoneBeforeComma(after_none);
  }

  NonePrefix::Other
}

impl<'i, T: FromCss<'i>> FromCss<'i> for Option<T> {
  // 'none' is intentionally omitted and applied in `expect_message`
  const VALID_TOKENS: &'static [&'static str] = T::VALID_TOKENS;

  const EXPECT_MESSAGE: CssExpectedMessage = CssExpectedMessage::ValueOrNone;

  #[inline(never)]
  fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    match parse_none_prefix(input) {
      NonePrefix::None => Ok(None),
      NonePrefix::NoneBeforeComma(after_none) => {
        if let Ok(value) = input.try_value(T::from_css_in) {
          Ok(Some(value))
        } else {
          input.reset(&after_none);
          Ok(None)
        }
      }
      NonePrefix::Other => T::from_css_in(input).map(Some),
    }
  }
}

impl<'i> FromCss<'i> for String {
  const VALID_TOKENS: &'static [&'static str] = &["<string>", "<custom-ident>"];

  fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    Ok(input.expect_ident_or_string()?.to_string())
  }
}

/// The point between two keyframes and the values needed to resolve their units.
#[derive(Clone, Copy)]
pub(crate) struct InterpolationContext<'a> {
  pub(crate) progress: f32,
  pub(crate) sizing: &'a SizingContext,
  pub(crate) current_color: AbsoluteColor,
  /// Set to `true` when any value along the interpolation fell back to a discrete step.
  #[cfg(feature = "animation")]
  pub(crate) discrete_fallback: Option<&'a Cell<bool>>,
}

impl<'a> InterpolationContext<'a> {
  pub(crate) fn new(
    progress: f32,
    sizing: &'a SizingContext,
    current_color: AbsoluteColor,
  ) -> Self {
    Self {
      progress,
      sizing,
      current_color,
      #[cfg(feature = "animation")]
      discrete_fallback: None,
    }
  }

  #[cfg(feature = "animation")]
  pub(crate) fn with_discrete_fallback(mut self, flag: &'a Cell<bool>) -> Self {
    self.discrete_fallback = Some(flag);
    self
  }

  pub(crate) fn between<T: ComputedValue>(&self, from: &T, to: &T) -> T {
    T::between(from, to, self)
  }

  /// Discrete fallback step when the two endpoints cannot be interpolated smoothly.
  pub(crate) fn discrete<T: Clone>(&self, from: &T, to: &T) -> T {
    #[cfg(feature = "animation")]
    if let Some(flag) = self.discrete_fallback {
      flag.set(true);
    }
    discrete(from, to, self.progress)
  }

  /// Discrete fallback for sub-values that may be equal while a sibling sub-value changes.
  pub(crate) fn discrete_if_changed<T: Clone + PartialEq>(&self, from: &T, to: &T) -> T {
    #[cfg(feature = "animation")]
    if let Some(flag) = self.discrete_fallback
      && from != to
    {
      flag.set(true);
    }
    discrete(from, to, self.progress)
  }
}

/// The references one style holds to each value behind an `Arc`, seen so far.
#[derive(Default)]
pub(crate) struct Holds(FxHashMap<usize, usize>);

impl Holds {
  /// The bytes `value` points to and `inner` counts in it, given once, when every reference to it
  /// is one of the style's own. None while the parent, the style sheet or anything else holds it.
  pub(crate) fn owned<T: ?Sized>(
    &mut self,
    value: &Arc<T>,
    inner: impl FnOnce(&T, &mut Self) -> usize,
  ) -> usize {
    let holders = Arc::strong_count(value);

    if holders > 1 {
      let seen = self.0.entry(Arc::as_ptr(value).addr()).or_default();

      *seen += 1;
      if *seen != holders {
        return 0;
      }
    }
    size_of_val(&**value) + inner(value, self)
  }
}

/// A value a computed style holds. Without methods of its own it computes to itself and animates
/// discretely.
pub(crate) trait ComputedValue: Sized + Clone {
  /// Whether this value animates discretely (switching at progress 0.5).
  const IS_DISCRETE: bool = true;

  /// How a list of these values pairs items during interpolation.
  const LIST_INTERPOLATION: ListInterpolationStrategy = ListInterpolationStrategy::Discrete;

  /// Makes a specified value absolute against `sizing`.
  fn make_computed(&mut self, _sizing: &SizingContext) {}

  /// The bytes of the lists, strings and calculations each copy of the value has of its own, by
  /// which a render limits what the copies take. A type that owns memory has to say, and counts what
  /// is behind an `Arc` through `held`, which leaves out what anything outside the style holds.
  fn list_bytes(&self, _: &mut Holds) -> usize {
    const {
      assert!(
        !needs_drop::<Self>(),
        "a value with memory of its own counts it"
      );
    }
    0
  }

  fn between(from: &Self, to: &Self, at: &InterpolationContext<'_>) -> Self {
    at.discrete(from, to)
  }

  /// The value `progress` of the way from `from` to `to`.
  fn interpolated(
    from: &Self,
    to: &Self,
    progress: f32,
    sizing: &SizingContext,
    current_color: AbsoluteColor,
  ) -> Self {
    InterpolationContext::new(progress, sizing, current_color).between(from, to)
  }

  fn neutral_value_like(_other: &Self) -> Option<Self> {
    None
  }

  /// Whether a repeatable list holding this value pairs its items. A list with one that does not
  /// animates discretely as a whole.
  fn pairs_in_list(&self) -> bool {
    true
  }

  fn missing_value() -> Option<Self> {
    None
  }
}

/// The discrete animation step: `from` before the midpoint, `to` from it on.
pub(crate) fn discrete<T: Clone>(from: &T, to: &T, progress: f32) -> T {
  if progress >= 0.5 {
    to.clone()
  } else {
    from.clone()
  }
}

pub(crate) enum ListInterpolationStrategy {
  Discrete,
  RepeatToLcm,
  PadToLongestWithNeutral,
}

#[cfg(feature = "animation")]
impl<T: ComputedValue> ComputedValue for Box<T> {
  const IS_DISCRETE: bool = T::IS_DISCRETE;

  fn make_computed(&mut self, sizing: &SizingContext) {
    (**self).make_computed(sizing);
  }

  fn list_bytes(&self, held: &mut Holds) -> usize {
    (**self).list_bytes(held)
  }

  fn between(from: &Self, to: &Self, at: &InterpolationContext<'_>) -> Self {
    Box::new(at.between(&**from, &**to))
  }
}

impl<T: ComputedValue> ComputedValue for Option<T> {
  const IS_DISCRETE: bool = T::IS_DISCRETE;

  fn make_computed(&mut self, sizing: &SizingContext) {
    if let Some(value) = self.as_mut() {
      value.make_computed(sizing);
    }
  }

  fn list_bytes(&self, held: &mut Holds) -> usize {
    self.as_ref().map_or(0, |value| value.list_bytes(held))
  }

  fn between(from: &Self, to: &Self, at: &InterpolationContext<'_>) -> Self {
    match (from, to) {
      (Some(start), Some(end)) => Some(at.between(start, end)),
      (Some(start), None) => T::missing_value().map_or_else(
        || at.discrete(from, to),
        |missing| Some(at.between(start, &missing)),
      ),
      (None, Some(end)) => T::missing_value().map_or_else(
        || at.discrete(from, to),
        |missing| Some(at.between(&missing, end)),
      ),
      (None, None) => None,
    }
  }
}

/// Implements a trait, or `ComputedValue::make_computed`, for an enum whose `Length` variant is the
/// only one it touches.
macro_rules! impl_length_variant {
  (make_computed) => {
    fn make_computed(&mut self, sizing: &$crate::style::SizingContext) {
      if let Self::Length(length) = self {
        length.make_computed(sizing);
      }
    }

    fn list_bytes(&self, held: &mut $crate::style::Holds) -> usize {
      if let Self::Length(length) = self {
        length.list_bytes(held)
      } else {
        0
      }
    }
  };
  (NonNegative for $type:ty) => {
    impl $crate::style::NonNegative for $type {
      fn restrict(&mut self) -> bool {
        match self {
          Self::Length(length) => length.restrict(),
          _ => true,
        }
      }

      fn clamp_interpolated(&mut self) {
        if let Self::Length(length) = self {
          length.clamp_interpolated();
        }
      }
    }
  };
}

pub(crate) use impl_length_variant;

/// Implements forwarding `ComputedValue` and newtype `ToCss` impls without boilerplate.
macro_rules! impl_computed_fields {
  ($type:ty => $($field:tt),+ $(,)?) => {
    impl $crate::style::ComputedValue for $type {
      fn make_computed(&mut self, sizing: &$crate::style::SizingContext) {
        $(self.$field.make_computed(sizing);)+
      }

      fn list_bytes(&self, held: &mut $crate::style::Holds) -> usize {
        0 $(+ self.$field.list_bytes(held))+
      }
    }
  };
  (make_only $type:ty => $($field:tt),+ $(,)?) => {
    impl $crate::style::ComputedValue for $type {
      fn make_computed(&mut self, sizing: &$crate::style::SizingContext) {
        $(self.$field.make_computed(sizing);)+
      }
    }
  };
  (newtype $type:ty $(, list = $strategy:ident)?) => {
    impl $crate::style::ComputedValue for $type {
      fn make_computed(&mut self, sizing: &$crate::style::SizingContext) {
        self.0.make_computed(sizing);
      }

      fn list_bytes(&self, held: &mut $crate::style::Holds) -> usize {
        self.0.list_bytes(held)
      }

      $(const LIST_INTERPOLATION: $crate::style::ListInterpolationStrategy =
        $crate::style::ListInterpolationStrategy::$strategy;)?

      const IS_DISCRETE: bool = false;

      fn between(
        from: &Self,
        to: &Self,
        at: &$crate::style::InterpolationContext<'_>,
      ) -> Self {
        Self(at.between(&from.0, &to.0))
      }
    }
  };
  (to_css $($type:ty),+ $(,)?) => {
    $(
      impl $crate::style::ToCss for $type {
        fn to_css<W: ::std::fmt::Write>(&self, dest: &mut W) -> ::std::fmt::Result {
          self.0.to_css(dest)
        }
      }
    )+
  };
}

pub(crate) use impl_computed_fields;

impl ComputedValue for i32 {
  const IS_DISCRETE: bool = false;

  fn between(from: &Self, to: &Self, at: &InterpolationContext<'_>) -> Self {
    crate::style::lerp(*from as f32, *to as f32, at.progress).round() as Self
  }
}

macro_rules! impl_list_computed {
  ($($list:ty),+) => {$(
    impl<T: ComputedValue> ComputedValue for $list {
      const IS_DISCRETE: bool =
        T::IS_DISCRETE && matches!(T::LIST_INTERPOLATION, ListInterpolationStrategy::Discrete);

      fn make_computed(&mut self, sizing: &SizingContext) {
        for value in self.iter_mut() {
          value.make_computed(sizing);
        }
      }

      fn list_bytes(&self, held: &mut $crate::style::Holds) -> usize {
        size_of_val::<[T]>(self) + self.iter().map(|value| value.list_bytes(held)).sum::<usize>()
      }

      fn missing_value() -> Option<Self> {
        match T::LIST_INTERPOLATION {
          ListInterpolationStrategy::Discrete => None,
          ListInterpolationStrategy::RepeatToLcm
          | ListInterpolationStrategy::PadToLongestWithNeutral => Some(Self::default()),
        }
      }

      fn between(from: &Self, to: &Self, at: &InterpolationContext<'_>) -> Self {
interpolate_list(from, to, at)
          .map_or_else(|| at.discrete(from, to), Into::into)
      }
    }
  )+};
}

impl_list_computed!(Box<[T]>, Vec<T>);

// Blink's `kRepeatableListMaxLength`, bounding the LCM expansion (crbug.com/739197).
const MAX_INTERPOLATED_LIST_LEN: usize = 1000;

fn interpolate_list<T: ComputedValue>(
  from: &[T],
  to: &[T],
  at: &InterpolationContext<'_>,
) -> Option<Vec<T>> {
  match T::LIST_INTERPOLATION {
    ListInterpolationStrategy::Discrete => {
      (from.len() == to.len()).then(|| from.iter().zip(to).map(|(a, b)| at.between(a, b)).collect())
    }
    ListInterpolationStrategy::RepeatToLcm => from
      .iter()
      .chain(to)
      .all(T::pairs_in_list)
      .then(|| interpolate_repeated_list(from, to, at))
      .flatten(),
    ListInterpolationStrategy::PadToLongestWithNeutral => (0..from.len().max(to.len()))
      .map(|i| match (from.get(i), to.get(i)) {
        (Some(a), Some(b)) => Some(at.between(a, b)),
        (Some(a), None) => Some(at.between(a, &T::neutral_value_like(a)?)),
        (None, Some(b)) => Some(at.between(&T::neutral_value_like(b)?, b)),
        (None, None) => None,
      })
      .collect(),
  }
}

/// Repeat both lists to their least common multiple before pairing items.
pub(crate) fn interpolate_repeated_list<T: ComputedValue>(
  from: &[T],
  to: &[T],
  at: &InterpolationContext<'_>,
) -> Option<Vec<T>> {
  if from.is_empty() || to.is_empty() {
    return None;
  }
  let len = lcm(from.len(), to.len()).min(MAX_INTERPOLATED_LIST_LEN);
  Some(
    (0..len)
      .map(|i| at.between(&from[i % from.len()], &to[i % to.len()]))
      .collect(),
  )
}

/// Serialize a style value to its CSS string representation.
pub trait ToCss {
  /// The separator between list items, `", "` unless the grammar is space-separated.
  const LIST_SEPARATOR: &'static str = ", ";

  /// The keyword an empty list serializes to, such as `none`, or `None` for an empty string.
  const EMPTY_LIST_KEYWORD: Option<&'static str> = None;

  /// Write the CSS representation of this value into `dest`.
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result;

  /// The CSS representation of this value as an owned `String`.
  fn to_css_string(&self) -> String {
    let mut css = String::new();
    let _ = self.to_css(&mut css);
    css
  }
}

impl<T: ToCss + ?Sized> ToCss for &T {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    (*self).to_css(dest)
  }
}

impl<T: ToCss> ToCss for Option<T> {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    match self {
      Some(v) => v.to_css(dest),
      None => dest.write_str("none"),
    }
  }
}

/// Writes `keywords` space-separated, or `empty` when there are none.
pub(crate) fn write_keywords<'k, W: fmt::Write>(
  dest: &mut W,
  keywords: impl IntoIterator<Item = &'k str>,
  empty: &str,
) -> fmt::Result {
  let mut keywords = keywords.into_iter().peekable();

  if keywords.peek().is_none() {
    return dest.write_str(empty);
  }

  for (index, keyword) in keywords.enumerate() {
    if index > 0 {
      dest.write_char(' ')?;
    }

    dest.write_str(keyword)?;
  }

  Ok(())
}

fn write_css_list<W: fmt::Write, T: ToCss>(items: &[T], dest: &mut W) -> fmt::Result {
  if items.is_empty() {
    return match T::EMPTY_LIST_KEYWORD {
      Some(keyword) => dest.write_str(keyword),
      None => Ok(()),
    };
  }

  for (i, item) in items.iter().enumerate() {
    if i > 0 {
      dest.write_str(T::LIST_SEPARATOR)?;
    }
    item.to_css(dest)?;
  }
  Ok(())
}

impl<T: ToCss> ToCss for Box<[T]> {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    write_css_list(self, dest)
  }
}

impl<T: ToCss> ToCss for Arc<[T]> {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    write_css_list(self, dest)
  }
}

impl<T: ToCss> ToCss for Vec<T> {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    write_css_list(self, dest)
  }
}

impl ToCss for f32 {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    write!(dest, "{self}")
  }
}

impl ToCss for u32 {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    write!(dest, "{self}")
  }
}

impl ComputedValue for u32 {}
impl<'i> FromCss<'i> for u32 {
  const VALID_TOKENS: &'static [&'static str] = &["<integer>"];

  fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    let value = input.expect_integer()?;
    if value < 0 {
      return Err(CssParseError::from_basic_kind(
        BasicParseErrorKind::QualifiedRuleInvalid,
      ));
    }
    Ok(value as u32)
  }
}

impl ToCss for i32 {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    write!(dest, "{self}")
  }
}

impl ToCss for String {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    dest.write_str(self)
  }
}

impl ToCss for Arc<str> {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    dest.write_str(self)
  }
}

/// Implements `FromCss` for a `Box<[$elem]>` list as a comma-separated list of `$elem`.
macro_rules! impl_comma_list_from_css {
  ($list:ty, $elem:ty) => {
    $crate::style::impl_comma_list_from_css!($list, $elem, <$elem>::VALID_TOKENS);
  };
  ($list:ty, $elem:ty, $valid:expr) => {
    impl<'i> $crate::style::FromCss<'i> for $list {
      fn from_css_in(
        input: &mut $crate::style::ValueParser<'_, 'i>,
      ) -> $crate::style::ParseResult<'i, Self> {
        input
          .comma_separated(<$elem as $crate::style::FromCss>::from_css_in)
          .map(Vec::into_boxed_slice)
      }

      const VALID_TOKENS: &'static [&'static str] = $valid;
    }
  };
}

pub(crate) use impl_comma_list_from_css;

/// Treats the first keyword in each group as canonical and the rest as aliases.
macro_rules! impl_css_enum {
  // Public keyword sets can gain values. Keep the extra trait explicit for
  // types that already implement Eq.
  ($(#[doc = $doc:literal])* keywords $name:ident $(: $eq:ident)? { $($values:tt)* }) => {
    $crate::style::impl_css_enum! {
      $(#[doc = $doc])*
      #[derive(Debug, Clone, Copy, PartialEq, $($eq,)? Default)]
      #[non_exhaustive]
      pub enum $name { $($values)* }
    }
  };

  (
    $([$order:ident])?
    $(#[$attr:meta])+
    $vis:vis enum $name:ident {
      $($(#[$variant_attr:meta])* $variant:ident => $canonical:literal $(| $alias:literal)*,)*
      ;
      $([$(#[$alt_attr:meta])* $alt:ident($alt_ty:ty)])*
      $(#[$field_attr:meta])* $field:ident($ty:ty) => $tokens:expr $(, $parse:expr)?,
    }
    $($animation:tt)?
  ) => {
    $(#[$attr])*
    $vis enum $name {
      $($(#[$variant_attr])* $variant,)*
      $($(#[$alt_attr])* $alt($alt_ty),)*
      $(#[$field_attr])* $field($ty),
    }

    impl<'i> FromCss<'i> for $name {
      const VALID_TOKENS: &'static [&'static str] = {
        const KEYWORDS: &[&str] = &[$($canonical, $($alias,)*)*];
        const LISTS: &[&[&str]] = $crate::style::impl_css_enum!(@tokens [$(<$alt_ty>::VALID_TOKENS,)*] KEYWORDS, $tokens $(, $order)?);
        &$crate::style::merge_token_lists::<{ $crate::style::merged_token_len(LISTS) }>(LISTS)
      };

      fn from_css_in(input: &mut $crate::style::ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
        $(
          if let Ok(value) = input.try_value(<$alt_ty>::from_css_in) {
            return Ok(Self::$alt(value));
          }
        )*
        $crate::style::impl_css_enum!(@keywords input, $($canonical $(| $alias)* => Self::$variant,)*);
        $crate::style::impl_css_enum!(@parse $ty, input $(, $parse)?).map(Self::$field)
      }
    }

    impl ToCss for $name {
      fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
        match self {
          $(Self::$variant => dest.write_str($canonical),)*
          $(Self::$alt(value) => value.to_css(dest),)*
          Self::$field(value) => value.to_css(dest),
        }
      }
    }

    impl ComputedValue for $name {
      fn make_computed(&mut self, sizing: &$crate::style::SizingContext) {
        match self {
          $(Self::$variant => (),)*
          $(Self::$alt(value) => value.make_computed(sizing),)*
          Self::$field(value) => value.make_computed(sizing),
        }
      }

      fn list_bytes(&self, held: &mut $crate::style::Holds) -> usize {
        match self {
          $(Self::$variant => 0,)*
          $(Self::$alt(value) => value.list_bytes(held),)*
          Self::$field(value) => value.list_bytes(held),
        }
      }

      $crate::style::impl_css_enum!(@animate $field $($animation)?);
    }
  };

  (@keywords $input:ident,) => {};
  (@keywords $input:ident, $($canonical:literal $(| $alias:literal)* => $variant:path,)+) => {
    const _KEYWORDS: &[&str] = &[$($canonical $(, $alias)*),+];
    if let Some(mut _index) = $crate::style::try_keyword_index($input, _KEYWORDS) {
      $({
        const _COUNT: usize = 1 $(+ { let _ = $alias; 1 })*;
        if _index < _COUNT {
          return Ok($variant);
        }
        _index -= _COUNT;
      })+
      unreachable!()
    }
  };

  (@animate $field:ident discrete) => {};
  (@animate $field:ident { $($animation:item)* }) => {
    const IS_DISCRETE: bool = false;
    $($animation)*
  };
  (@animate $field:ident) => {
    const IS_DISCRETE: bool = false;
    fn between(from: &Self, to: &Self, at: &$crate::style::InterpolationContext<'_>) -> Self {
      match (from, to) {
        (Self::$field(a), Self::$field(b)) => Self::$field(at.between(a, b)),
        _ => at.discrete(from, to),
      }
    }
  };
  (@tokens [$($alt:expr,)*] $keywords:ident, $values:expr) => { &[$($alt,)* $keywords, $values] };
  (@tokens [] $keywords:ident, $values:expr, value_first) => { &[$values, $keywords] };
  (@parse $ty:ty, $input:ident) => { <$ty>::from_css_in($input) };
  (@parse $ty:ty, $input:ident, $parse:expr) => { ($parse)($input) };

  (
    $([$($mode:ident)+])?
    $(#[$attr:meta])+
    $vis:vis enum $name:ident {
      $($(#[$variant_attr:meta])* $variant:ident => $canonical:literal $(| $alias:literal)*,)+
    }
  ) => {
    $(#[$attr])*
    $vis enum $name {
      $($(#[$variant_attr])* $variant,)+
    }

    $crate::style::impl_css_enum!(
      $($($mode)+)? $name,
      $($canonical $(| $alias)* => $name::$variant),+
    );
  };

  (
    $enum_type:ty,
    $($canonical:literal $(| $alias:literal)* => $variant:path),* $(,)?
  ) => {
    $crate::style::impl_css_enum!(@impl
      $crate::style::parse_enum_keyword,
      default,
      $enum_type,
      $($canonical $(| $alias)* => $variant),*
    );
  };

  (
    custom_computed $enum_type:ty,
    $($canonical:literal $(| $alias:literal)* => $variant:path),* $(,)?
  ) => {
    $crate::style::impl_css_enum!(@impl
      $crate::style::parse_enum_keyword,
      custom,
      $enum_type,
      $($canonical $(| $alias)* => $variant),*
    );
  };

  (ident $enum_type:ty, $($canonical:literal $(| $alias:literal)* => $variant:path),* $(,)?) => {
    $crate::style::impl_css_enum!(@impl
      $crate::style::parse_ident_enum_keyword,
      default,
      $enum_type,
      $($canonical $(| $alias)* => $variant),*
    );
  };

  (ident keyword $enum_type:ty, $($canonical:literal $(| $alias:literal)* => $variant:path),* $(,)?) => {
    $crate::style::impl_css_enum!(
      ident $enum_type,
      $($canonical $(| $alias)* => $variant),*
    );

    impl $enum_type {
      fn from_keyword(ident: &str) -> Option<Self> {
        $crate::style::keyword_index(
          ident,
          <Self as $crate::style::FromCss>::VALID_TOKENS,
        )
          .map(|index| Self::KEYWORD_VALUES[index])
      }
    }
  };

  (@impl $parser:path, $computed:ident, $enum_type:ty, $($canonical:literal $(| $alias:literal)* => $variant:path),* $(,)?) => {
    impl $enum_type {
      pub(crate) const KEYWORD_VALUES: &'static [Self] = &[
        $($variant $(, $crate::style::impl_css_enum!(@value $variant, $alias))*),*
      ];
    }

    $crate::style::impl_css_enum!(@computed $computed $enum_type);

    impl<'i> crate::style::FromCss<'i> for $enum_type {
      const VALID_TOKENS: &'static [&'static str] = &[
        $(
          $canonical
          $(, $alias)*
        ),*
      ];

      fn from_css_in(input: &mut $crate::style::ValueParser<'_, 'i>) -> crate::style::ParseResult<'i, Self> {
        let index = $parser(
          input,
          Self::VALID_TOKENS,
          <Self as crate::style::FromCss>::EXPECT_MESSAGE,
        )?;

        Ok(Self::KEYWORD_VALUES[index])
      }
    }

    impl crate::style::ToCss for $enum_type {
      fn to_css<W: std::fmt::Write>(&self, dest: &mut W) -> std::fmt::Result {
        dest.write_str($crate::style::enum_keyword(
          self,
          Self::KEYWORD_VALUES,
          <Self as crate::style::FromCss>::VALID_TOKENS,
        ))
      }
    }

  };

  (@computed default $enum_type:ty) => {
    impl $crate::style::ComputedValue for $enum_type {}
  };

  (@computed custom $enum_type:ty) => {};

  (@value $variant:path, $alias:literal) => {
    $variant
  };
}

pub(crate) use impl_css_enum;

/// Declares a box-alignment enum parser that accepts the optional `safe`/`unsafe`
/// overflow-position prefix on its positional keywords.
macro_rules! declare_box_alignment_enum_impl {
  (@unsafe $enum_type:ty, $base:ident,) => { <$enum_type>::$base };
  (@unsafe $enum_type:ty, $base:ident, $unsafe:ident) => { <$enum_type>::$unsafe };
  (
    $enum_type:ty,
    safe { $($safe_css:literal => $base_variant:ident / $safe_variant:ident $(/ $unsafe_variant:ident)?),+ $(,)? },
    plain { $($plain_css:literal => $plain_variant:ident),* $(,)? }
  ) => {
    impl $crate::style::ComputedValue for $enum_type {}

    impl<'i> crate::style::FromCss<'i> for $enum_type {
      const VALID_TOKENS: &'static [&'static str] = &[
        $($plain_css,)*
        $($safe_css,)*
        "safe",
        "unsafe",
      ];

      #[inline(never)]
      fn from_css_in(input: &mut $crate::style::ValueParser<'_, 'i>) -> crate::style::ParseResult<'i, Self> {
        const SAFE_TOKENS: &[&str] = &[$($safe_css,)+];
        const PLAIN_TOKENS: &[&str] = &[$($plain_css,)*];
        const BASE_VALUES: &[$enum_type] = &[$(<$enum_type>::$base_variant,)+];
        const SAFE_VALUES: &[$enum_type] = &[$(<$enum_type>::$safe_variant,)+];
        const UNSAFE_VALUES: &[$enum_type] = &[$(
          $crate::style::declare_box_alignment_enum_impl!(@unsafe $enum_type, $base_variant, $($unsafe_variant)?)
        ,)+];
        const PLAIN_VALUES: &[$enum_type] = &[$(<$enum_type>::$plain_variant,)*];

        match $crate::style::parse_box_alignment(
          input,
          SAFE_TOKENS,
          PLAIN_TOKENS,
          Self::VALID_TOKENS,
          <Self as $crate::style::FromCss>::EXPECT_MESSAGE,
        )? {
          $crate::style::BoxAlignmentMatch::Plain(index) => Ok(PLAIN_VALUES[index]),
          $crate::style::BoxAlignmentMatch::Safe(index, Some(true)) => Ok(SAFE_VALUES[index]),
          $crate::style::BoxAlignmentMatch::Safe(index, Some(false)) => Ok(UNSAFE_VALUES[index]),
          $crate::style::BoxAlignmentMatch::Safe(index, None) => Ok(BASE_VALUES[index]),
        }
      }
    }

    impl crate::style::ToCss for $enum_type {
      fn to_css<W: std::fmt::Write>(&self, dest: &mut W) -> std::fmt::Result {
        match self {
          $(Self::$plain_variant => dest.write_str($plain_css),)*
          $(Self::$base_variant => dest.write_str($safe_css),)*
          $(Self::$safe_variant => {
            dest.write_str("safe ")?;
            dest.write_str($safe_css)
          })*
          $($(Self::$unsafe_variant => {
            dest.write_str("unsafe ")?;
            dest.write_str($safe_css)
          })?)*
        }
      }
    }

    impl $enum_type {
      /// The alignment on its own, and whether it says `safe` or `unsafe`.
      pub(crate) fn split_overflow(self) -> (Self, Option<bool>) {
        match self {
          $(Self::$safe_variant => (Self::$base_variant, Some(true)),)*
          $($(Self::$unsafe_variant => (Self::$base_variant, Some(false)),)?)*
          value => (value, None),
        }
      }
    }
  };
}

pub(crate) use declare_box_alignment_enum_impl;

#[cfg(test)]
mod tests {
  use super::*;
  use crate::{
    style::{BackgroundRepeat, BackgroundRepeatStyle},
    viewport::Viewport,
  };

  fn repeats(len: usize, style: BackgroundRepeatStyle) -> Vec<BackgroundRepeat> {
    vec![BackgroundRepeat(style, style); len]
  }

  fn interpolated(from_len: usize, to_len: usize) -> Option<Vec<BackgroundRepeat>> {
    let sizing = SizingContext::builder()
      .viewport(Viewport::default())
      .build();

    interpolate_list(
      &repeats(from_len, BackgroundRepeatStyle::Repeat),
      &repeats(to_len, BackgroundRepeatStyle::NoRepeat),
      &InterpolationContext::new(0.75, &sizing, AbsoluteColor::BLACK),
    )
  }

  #[test]
  fn repeat_to_lcm_interpolates_under_the_cap() {
    assert_eq!(interpolated(2, 3).map(|values| values.len()), Some(6));
  }

  #[test]
  fn repeat_to_lcm_clamps_past_the_cap() {
    assert_eq!(
      interpolated(61, 67).map(|values| values.len()),
      Some(MAX_INTERPOLATED_LIST_LEN)
    );
  }
}
