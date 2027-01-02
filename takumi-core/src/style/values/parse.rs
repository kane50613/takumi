use std::borrow::Cow;

use cssparser::Parser;

use crate::style::{CssWideKeyword, ParseResult, ValueError};

/// Whether `ident` is a CSS-wide keyword or `default`, which a `<custom-ident>` excludes.
/// <https://drafts.csswg.org/css-values-4/#custom-idents>
pub(crate) fn is_reserved_custom_ident(ident: &str) -> bool {
  CssWideKeyword::spells(ident) || ident.eq_ignore_ascii_case("default")
}

pub(crate) fn next_is_comma<'i>(input: &mut Parser<'i>) -> bool {
  let state = input.state();
  let is_comma = input.expect_comma().is_ok();
  input.reset(&state);
  is_comma
}

/// Parses a comma-separated list of `parse_item`, requiring at least one.
pub(crate) fn parse_comma_list<'i, T>(
  input: &mut crate::style::ValueParser<'_, 'i>,
  mut parse_item: impl FnMut(&mut crate::style::ValueParser<'_, 'i>) -> ParseResult<'i, T>,
) -> ParseResult<'i, Box<[T]>> {
  let mut items = Vec::new();
  items.push(parse_item(input)?);
  while input.try_parse(Parser::expect_comma).is_ok() {
    items.push(parse_item(input)?);
  }
  Ok(items.into_boxed_slice())
}

/// [`Parser::parse_nested_block`] through one shared instance, leaving each caller only `parse`.
#[inline]
pub(crate) fn parse_nested_block<'i, T>(
  input: &mut Parser<'i>,
  mut parse: impl FnMut(&mut Parser<'i>) -> ParseResult<'i, T>,
) -> ParseResult<'i, T> {
  let mut value = None;
  parse_nested_block_erased(input, &mut |input| {
    value = Some(parse(input)?);
    Ok(())
  })?;
  // `value` is set whenever the block parsed.
  value.ok_or_else(|| ValueError::invalid("nested block produced no value"))
}

#[inline(never)]
fn parse_nested_block_erased<'i>(
  input: &mut Parser<'i>,
  parse: &mut dyn FnMut(&mut Parser<'i>) -> ParseResult<'i, ()>,
) -> ParseResult<'i, ()> {
  input.parse_nested_block(parse)
}

/// [`Parser::parse_comma_separated`] through one shared instance, leaving each caller only
/// `parse_item`.
#[inline]
pub(crate) fn parse_comma_separated<'i, T>(
  input: &mut Parser<'i>,
  mut parse_item: impl FnMut(&mut Parser<'i>) -> ParseResult<'i, T>,
) -> ParseResult<'i, Vec<T>> {
  let mut items = Vec::with_capacity(1);
  parse_comma_separated_erased(input, &mut |input| {
    items.push(parse_item(input)?);
    Ok(())
  })?;
  Ok(items)
}

#[inline(never)]
fn parse_comma_separated_erased<'i>(
  input: &mut Parser<'i>,
  parse_item: &mut dyn FnMut(&mut Parser<'i>) -> ParseResult<'i, ()>,
) -> ParseResult<'i, ()> {
  input.parse_comma_separated(parse_item).map(drop)
}

macro_rules! unexpected_token {
  ($token:expr $(,)?) => {
    $crate::style::unexpected_token!(Self, $token)
  };
  ($type:ty, $token:expr $(,)?) => {
    $crate::style::ValueError::unexpected_token(
      $token,
      <$type as $crate::style::FromCss>::EXPECT_MESSAGE,
      <$type as $crate::style::FromCss>::VALID_TOKENS,
    )
  };
}

pub(crate) use unexpected_token;

/// `tokens` as an error message lists them: keywords quoted, `<syntax>` as is, the last joined
/// with `or`. Vendor-prefixed names parse, but the message leaves them out.
pub(crate) fn merge_enum_values(tokens: &[&'static str]) -> String {
  let quoted: Vec<Cow<str>> = tokens
    .iter()
    .filter(|token| !token.starts_with('-'))
    .map(|token| {
      if token.starts_with('<') {
        Cow::Borrowed(*token)
      } else {
        Cow::Owned(format!("'{token}'"))
      }
    })
    .collect();

  match quoted.split_last() {
    None => String::new(),
    Some((last, [])) => last.to_string(),
    Some((last, rest)) => format!("{} or {last}", rest.join(", ")),
  }
}
