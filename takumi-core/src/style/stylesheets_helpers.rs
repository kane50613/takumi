use std::borrow::Cow;

use cssparser::{
  Delimiter, ParseError, ParseErrorKind, Parser, ToCss as CssParserToCss, Token, parse_important,
};

use super::{LonghandId, PropertyId, ShorthandId};
use crate::style::{CssInput, CssWideKeyword, FromCss, ParseResult, ValueError, unexpected_token};

/// A value its property does not take, and the token the parse stopped at when there is one.
#[derive(Debug, Default)]
pub(crate) struct RejectedValue {
  token: Option<String>,
}

impl RejectedValue {
  /// What to warn when a style object's `key` holds the rejected `input`.
  pub(crate) fn message(&self, key: &str, property: PropertyId, input: &CssInput<'_>) -> String {
    let (kind, description, source) = match input {
      CssInput::Text(value) => (
        "value",
        format!("string \"{}\"", value.escape_debug()),
        value.as_ref().into(),
      ),
      CssInput::Number(number) => {
        let kind = if number.fract() == 0.0 {
          "integer"
        } else {
          "float"
        };

        (
          "type",
          format!("{kind} `{number}`"),
          Cow::Owned(property.number_css(*number)),
        )
      }
      CssInput::Bool(value) => ("type", format!("boolean `{value}`"), "input".into()),
      CssInput::Nothing => ("type", "nothing".to_owned(), "input".into()),
      CssInput::Other(name) => ("type", (*name).to_owned(), "input".into()),
    };
    let near = match (input, &self.token) {
      (CssInput::Text(_), Some(token)) => format!(" near \"{}\"", token.escape_debug()),
      _ => String::new(),
    };
    let expected = property.expected_message(&source);

    format!(
      "invalid {kind} for {key}{near}: {description}; {expected}; also accepts 'initial', 'unset' or 'inherit'."
    )
  }
}

impl CssWideKeyword {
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

impl From<ParseError<ValueError<'_>>> for RejectedValue {
  fn from(error: ParseError<ValueError<'_>>) -> Self {
    let token = match &error.kind {
      ParseErrorKind::Custom(error) => error.token().map(CssParserToCss::to_css_string),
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
    .filter(|token| !token.is_empty());

    Self { token }
  }
}

impl PropertyId {
  pub(crate) fn from_name(name: &str, normalize: fn(&str) -> Cow<'_, str>) -> PropertyId {
    if name.starts_with("--") {
      return PropertyId::Custom;
    }

    let normalized = normalize(name);

    Self::resolve(normalized.as_ref())
      .or_else(|| strip_vendor_prefix(normalized.as_ref()).and_then(Self::resolve))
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
    "word_wrap" => Some(PropertyId::Longhand(LonghandId::OverflowWrap)),
    "page_break_before" => Some(PropertyId::Longhand(LonghandId::BreakBefore)),
    "page_break_after" => Some(PropertyId::Longhand(LonghandId::BreakAfter)),
    "page_break_inside" => Some(PropertyId::Longhand(LonghandId::BreakInside)),
    _ => None,
  }
}

fn strip_vendor_prefix(normalized: &str) -> Option<&str> {
  ["webkit_", "moz_", "ms_", "o_"]
    .into_iter()
    .find_map(|prefix| normalized.strip_prefix(prefix))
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
  let CssInput::Text(value) = css_input else {
    return (css_input, false);
  };

  let Some(end) = important_start(value.as_ref()) else {
    return (CssInput::Text(value), false);
  };

  let value = match value {
    Cow::Borrowed(value) => Cow::Borrowed(&value[..end]),
    Cow::Owned(mut value) => {
      value.truncate(end);
      Cow::Owned(value)
    }
  };

  (CssInput::Text(value), true)
}
