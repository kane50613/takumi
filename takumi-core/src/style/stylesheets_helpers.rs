use std::{borrow::Cow, fmt::Write};

use cssparser::{
  Delimiter, ParseError, ParseErrorKind, Parser, ToCss as CssParserToCss, Token, parse_important,
};

use super::{LonghandId, ParsedDeclarations, PropertyId, ShorthandId};
use crate::style::{
  CssInput, CssNumber, CssUnexpected, CssWideKeyword, FromCss, ParseResult, ValueError,
  unexpected_token, webkit_properties::blink_webkit_property,
};

#[derive(Debug, Clone)]
pub(crate) struct CssInputParseFailure {
  detail: Option<String>,
}

pub(crate) enum CssInputParseError<'de> {
  Value {
    value: Cow<'de, str>,
    expected: Cow<'static, str>,
    failure: Option<CssInputParseFailure>,
  },
  NumberType {
    number: CssNumber,
    expected: Cow<'static, str>,
  },
  UnexpectedType {
    unexpected: CssUnexpected,
    expected: Cow<'static, str>,
  },
}

impl<'de> CssInputParseError<'de> {
  pub(crate) fn new(
    css_input: CssInput<'de>,
    expected: String,
    failure: CssInputParseFailure,
  ) -> Self {
    match css_input {
      CssInput::Str(value) => Self::Value {
        value,
        expected: expected.into(),
        failure: Some(failure),
      },
      CssInput::Number(number) => Self::NumberType {
        number,
        expected: expected.into(),
      },
      CssInput::Unexpected(unexpected) => Self::UnexpectedType {
        unexpected,
        expected: expected.into(),
      },
    }
  }

  /// The input as text, as [`CssInput::into_string`] gives it.
  pub(crate) fn value(&self) -> Cow<'_, str> {
    match self {
      Self::Value { value, .. } => Cow::Borrowed(value),
      Self::NumberType { number, .. } => Cow::Owned(number.to_string()),
      Self::UnexpectedType { .. } => Cow::Borrowed(""),
    }
  }

  pub(crate) fn message(&self, property_name: &str) -> String {
    let mut message = String::new();
    let value_kind = match self {
      Self::Value { .. } => "value",
      Self::NumberType { .. } | Self::UnexpectedType { .. } => "type",
    };
    let _ = write!(message, "invalid {} for {}", value_kind, property_name);

    if let Self::Value { failure, .. } = self
      && let Some(failure) = failure
      && let Some(detail) = &failure.detail
    {
      let _ = write!(message, " near \"{}\"", detail.escape_debug());
    }

    let input_description = match self {
      Self::Value { value, .. } => format!("string \"{}\"", value.escape_debug()),
      Self::NumberType { number, .. } => match number {
        CssNumber::Signed(value) => format!("integer `{value}`"),
        CssNumber::Unsigned(value) => format!("integer `{value}`"),
        CssNumber::Float(value) => format!("float `{value}`"),
      },
      Self::UnexpectedType { unexpected, .. } => match unexpected {
        CssUnexpected::Bool(value) => format!("boolean `{value}`"),
        CssUnexpected::Char(value) => format!("char `{value}`"),
        CssUnexpected::Bytes => "bytes".to_owned(),
        CssUnexpected::Unit => "unit".to_owned(),
        CssUnexpected::Seq => "sequence".to_owned(),
        CssUnexpected::Map => "map".to_owned(),
        CssUnexpected::Other(kind) => (*kind).to_owned(),
      },
    };

    let expected = match self {
      Self::Value { expected, .. }
      | Self::NumberType { expected, .. }
      | Self::UnexpectedType { expected, .. } => expected,
    };

    let _ = write!(
      message,
      ": {}; {}; also accepts 'initial', 'unset' or 'inherit'.",
      input_description, expected
    );

    message
  }
}

impl CssWideKeyword {
  /// The keyword a string input spells, if it is the whole value.
  pub(crate) fn from_css_input(css_input: &CssInput<'_>) -> Option<Self> {
    let CssInput::Str(value) = css_input else {
      return None;
    };
    let mut parser = Parser::new(value.as_ref());

    parser.parse_entirely(Self::from_css).ok()
  }

  /// The keyword when it is the whole value but for a trailing `!important`, which it leaves
  /// unread, as Blink's `CSSPropertyParser::ConsumeCSSWideKeyword` takes one, so `revert-rule
  /// Display` stays a family name.
  pub(crate) fn parse_whole_value<'i>(input: &mut Parser<'i>) -> ParseResult<'i, Self> {
    let keyword = Self::from_css(input)?;
    let state = input.state();
    let ends = input.is_exhausted()
      || input
        .try_parse(|input| {
          parse_important(input)?;
          input.expect_exhausted()
        })
        .is_ok();

    input.reset(&state);

    if ends {
      return Ok(keyword);
    }

    let token = input.next()?.clone();

    Err(unexpected_token!(&token))
  }
}

impl CssInputParseFailure {
  /// The token a parse stopped at, when its error names one.
  pub(crate) fn new(error: &ParseError<ValueError<'_>>) -> Self {
    let detail = match &error.kind {
      ParseErrorKind::Custom(ValueError::UnexpectedToken { token, .. }) => {
        Some(token.to_css_string())
      }
      _ => None,
    }
    .map(|token| {
      token
        .trim_matches('"')
        .trim_matches('\'')
        .chars()
        .take(24)
        .collect::<String>()
    })
    .filter(|snippet| !snippet.is_empty());

    Self { detail }
  }
}

impl PropertyId {
  pub(crate) fn from_name(name: &str, normalize: fn(&str) -> Cow<'_, str>) -> PropertyId {
    if name.starts_with("--") {
      return PropertyId::Custom;
    }

    let normalized = normalize(name);

    Self::resolve(normalized.as_ref())
      .or_else(|| blink_webkit_property(normalized.as_ref()).and_then(Self::resolve))
      .unwrap_or(PropertyId::Ignored)
  }

  fn resolve(normalized: &str) -> Option<PropertyId> {
    if let Some(property) = legacy_alias_property_id(normalized) {
      return Some(property);
    }

    match PropertyId::from_normalized_name(normalized) {
      PropertyId::Ignored => None,
      property => Some(property),
    }
  }
}

// Ref: https://developer.mozilla.org/en-US/docs/Web/CSS/Reference/Properties/row-gap
fn legacy_alias_property_id(name: &str) -> Option<PropertyId> {
  match name {
    "grid_gap" => Some(PropertyId::Shorthand(ShorthandId::Gap)),
    "grid_row_gap" => Some(PropertyId::Longhand(LonghandId::RowGap)),
    "grid_column_gap" => Some(PropertyId::Longhand(LonghandId::ColumnGap)),
    // `continue` is a Rust keyword; its longhand field is `r#continue`, so the
    // name-derived lookup can't reach it.
    "continue" => Some(PropertyId::Longhand(LonghandId::Continue)),
    "page_break_before" => Some(PropertyId::Longhand(LonghandId::BreakBefore)),
    "page_break_after" => Some(PropertyId::Longhand(LonghandId::BreakAfter)),
    "page_break_inside" => Some(PropertyId::Longhand(LonghandId::BreakInside)),
    _ => None,
  }
}

/// `table` sorted by name, for [`find_by_name`].
pub(crate) const fn sorted_by_name<V: Copy, const N: usize>(
  mut table: [(&'static str, V); N],
) -> [(&'static str, V); N] {
  let mut sorted = 1;

  while sorted < N {
    let mut index = sorted;

    while index > 0 && name_precedes(table[index].0, table[index - 1].0) {
      table.swap(index, index - 1);
      index -= 1;
    }
    sorted += 1;
  }
  table
}

/// Whether `name` sorts before `other` byte by byte, as `str`'s `Ord` sorts it.
const fn name_precedes(name: &str, other: &str) -> bool {
  let (name, other) = (name.as_bytes(), other.as_bytes());
  let mut index = 0;

  while index < name.len() && index < other.len() {
    if name[index] != other[index] {
      return name[index] < other[index];
    }
    index += 1;
  }
  name.len() < other.len()
}

/// The value `name` has in `table`, which is sorted by name.
pub(crate) fn find_by_name<V: Copy>(table: &[(&str, V)], name: &str) -> Option<V> {
  table
    .binary_search_by(|(candidate, _)| (*candidate).cmp(name))
    .ok()
    .map(|index| table[index].1)
}

pub(crate) fn expand_shorthand<T>(
  value: T,
  expand: impl FnOnce(T, &mut ParsedDeclarations),
) -> ParsedDeclarations {
  let mut declarations = ParsedDeclarations::new();
  expand(value, &mut declarations);
  declarations
}

pub(crate) fn normalize_kebab_property_name(name: &str) -> Cow<'_, str> {
  if !name
    .bytes()
    .any(|byte| byte == b'-' || byte.is_ascii_uppercase())
  {
    return Cow::Borrowed(name);
  }

  let normalized = name
    .chars()
    .map(|ch| match ch {
      '-' => '_',
      _ => ch.to_ascii_lowercase(),
    })
    .collect();

  without_leading_underscores(normalized)
}

pub(crate) fn normalize_camel_property_name(name: &str) -> Cow<'_, str> {
  if !name.starts_with('_') && !name.bytes().any(|byte| byte.is_ascii_uppercase()) {
    return Cow::Borrowed(name);
  }

  let mut normalized = String::with_capacity(name.len() + 4);
  for ch in name.chars() {
    if ch.is_ascii_uppercase() {
      normalized.push('_');
      normalized.push(ch.to_ascii_lowercase());
    } else {
      normalized.push(ch);
    }
  }

  without_leading_underscores(normalized)
}

fn without_leading_underscores(mut normalized: String) -> Cow<'static, str> {
  let leading = normalized.len() - normalized.trim_start_matches('_').len();

  normalized.drain(..leading);
  Cow::Owned(normalized)
}

pub(crate) fn contains_var_function(specified_value: &str) -> bool {
  fn contains_in_parser(input: &mut Parser<'_>) -> bool {
    loop {
      let should_check_nested_block = match input.next_including_whitespace_and_comments() {
        Ok(Token::Function(name)) if name.eq_ignore_ascii_case("var") => return true,
        Ok(
          Token::Function(_)
          | Token::ParenthesisBlock
          | Token::SquareBracketBlock
          | Token::CurlyBracketBlock,
        ) => true,
        Ok(_) => false,
        Err(_) => break,
      };

      if should_check_nested_block
        && input
          .parse_nested_block(|input| Ok::<_, ParseError<Cow<'_, str>>>(contains_in_parser(input)))
          .unwrap_or(true)
      {
        return true;
      }
    }

    false
  }

  let mut parser = Parser::new(specified_value);
  contains_in_parser(&mut parser)
}

/// Advances to the first top-level `!`, leaving it unread.
pub(crate) fn skip_to_bang(parser: &mut Parser<'_>) {
  let _ = parser.parse_until_before(Delimiter::Bang, |parser| {
    while parser.next_including_whitespace_and_comments().is_ok() {}

    Ok::<_, ParseError<()>>(())
  });
}

/// The byte index where a trailing `!important` starts, if the value ends with one.
pub(crate) fn important_start(value: &str) -> Option<usize> {
  if !value.contains('!') {
    return None;
  }

  let mut parser = Parser::new(value);

  skip_to_bang(&mut parser);
  let end = parser.position().byte_index();

  (parse_important(&mut parser).is_ok() && parser.is_exhausted()).then_some(end)
}

/// Splits a trailing `!important` off a declaration value.
pub(crate) fn split_important(css_input: CssInput<'_>) -> (CssInput<'_>, bool) {
  let CssInput::Str(value) = css_input else {
    return (css_input, false);
  };

  let Some(end) = important_start(value.as_ref()) else {
    return (CssInput::Str(value), false);
  };

  let value = match value {
    Cow::Borrowed(value) => Cow::Borrowed(&value[..end]),
    Cow::Owned(mut value) => {
      value.truncate(end);
      Cow::Owned(value)
    }
  };

  (CssInput::Str(value), true)
}
