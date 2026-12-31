use std::{fmt, sync::Arc};

use cssparser::{Parser, Token, serialize_identifier, serialize_string};

use crate::style::{
  BackgroundImage, ComputedValue, Direction, FromCss, Holds, ListStyleType, ParseResult,
  SizingContext, ToCss, ValueParser, parse_nested_block, properties::counter::counter_name,
  unexpected_token,
};

/// CSS `content` property value for `::before` / `::after` pseudo-elements.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub enum ContentValue {
  /// `content: normal`. For `::before` / `::after` this behaves as `None`.
  #[default]
  Normal,
  /// `content: none`. Suppresses pseudo-element box generation.
  None,
  /// A non-empty list of generated content items.
  Items(Box<[ContentItem]>),
}

/// A single item in a `content: ...` list.
#[derive(Debug, Clone, PartialEq)]
pub enum ContentItem {
  /// A literal string, e.g. `content: "Hello"`.
  Text(Arc<str>),
  /// An image value: `url(...)`, `linear-gradient(...)`, etc.
  Image(Box<BackgroundImage>),
  /// `attr(name [, "fallback"])`, resolved at render-tree-build time against
  /// the originating element's attributes.
  Attr(AttrRef),
  /// `counter()` or `counters()`, resolved at render-tree-build time against the counters in
  /// scope.
  Counter(CounterFunction),
  /// The [alternative text](https://drafts.csswg.org/css-content-3/#alt) after a `/`, read in
  /// place of the items before it. Always last, and holds strings, `attr()` and counters only.
  Alternative(Box<[ContentItem]>),
}

/// The most bytes one `counters()` writes, a resource limit: nested counters and a long separator
/// would otherwise grow generated text with the square of the nesting depth.
const MAX_COUNTERS_TEXT_BYTES: usize = 16 * 1024;

/// A `counter(<name>, <counter-style>?)` or `counters(<name>, <string>, <counter-style>?)`.
#[derive(Debug, Clone, PartialEq)]
pub struct CounterFunction {
  /// The counter's name.
  pub name: Arc<str>,
  /// The string `counters()` joins every counter of the name in scope with, or `None` for
  /// `counter()`, which reads the innermost one alone.
  pub separator: Option<Arc<str>>,
  /// The counter style the values are written in.
  pub style: ListStyleType,
}

impl CounterFunction {
  /// The text of `values`, the counters in scope from the innermost out, as Blink's
  /// `LayoutCounter::GenerateCounterText` writes them: the outermost first, up to
  /// [`MAX_COUNTERS_TEXT_BYTES`].
  pub(crate) fn text(&self, values: &[i32], direction: Direction) -> String {
    let represent = |value: &i32| {
      self
        .style
        .representation(*value, direction)
        .unwrap_or_default()
    };
    let Some(separator) = &self.separator else {
      return values.first().map(represent).unwrap_or_default();
    };
    let mut text = String::new();

    for (index, value) in values.iter().rev().enumerate() {
      let part = represent(value);
      let joined = if index == 0 { 0 } else { separator.len() };

      if text.len() + joined + part.len() > MAX_COUNTERS_TEXT_BYTES {
        break;
      }

      if index > 0 {
        text.push_str(separator);
      }

      text.push_str(&part);
    }

    text
  }

  /// The arguments of `counters()` when `joined` is set, of `counter()` otherwise.
  fn parse<'i>(input: &mut Parser<'i>, joined: bool) -> ParseResult<'i, Self> {
    let name = counter_name::<ContentItem>(input)?;
    let separator = if joined {
      input.expect_comma()?;

      Some(input.expect_string()?.as_ref().into())
    } else {
      None
    };
    let style = if input.try_parse(Parser::expect_comma).is_ok() {
      let token = input.next()?;

      match token {
        Token::Ident(ident) => ListStyleType::from_ident(ident),
        _ => None,
      }
      .ok_or_else(|| unexpected_token!(ContentItem, &token))?
    } else {
      ListStyleType::Decimal
    };

    Ok(Self {
      name,
      separator,
      style,
    })
  }
}
/// A parsed `attr(<name> [, <fallback>])` expression.
#[derive(Debug, Clone, PartialEq)]
pub struct AttrRef {
  /// The attribute name (case-insensitive lookup).
  pub name: Arc<str>,
  /// Fallback string when the attribute is missing.
  pub fallback: Arc<str>,
}

impl ContentItem {
  fn list_bytes(items: &[Self], held: &mut Holds) -> usize {
    size_of_val(items)
      + items
        .iter()
        .map(|item| match item {
          Self::Text(text) => held.owned(text, |_, _| 0),
          Self::Image(image) => size_of::<BackgroundImage>() + image.list_bytes(held),
          Self::Attr(attr) => {
            held.owned(&attr.name, |_, _| 0) + held.owned(&attr.fallback, |_, _| 0)
          }
          Self::Counter(counter) => {
            held.owned(&counter.name, |_, _| 0)
              + counter
                .separator
                .as_ref()
                .map_or(0, |separator| held.owned(separator, |_, _| 0))
              + counter.style.list_bytes(held)
          }
          Self::Alternative(items) => Self::list_bytes(items, held),
        })
        .sum::<usize>()
  }
}

impl ComputedValue for ContentValue {
  fn make_computed(&mut self, sizing: &SizingContext) {
    if let ContentValue::Items(items) = self {
      for item in items.iter_mut() {
        if let ContentItem::Image(image) = item {
          image.as_mut().make_computed(sizing);
        }
      }
    }
  }

  fn list_bytes(&self, held: &mut Holds) -> usize {
    match self {
      Self::Items(items) => ContentItem::list_bytes(items, held),
      Self::Normal | Self::None => 0,
    }
  }
}

// `content-normal` is Tailwind's `align-content: normal`, so only `none` names a content.
impl<'i> FromCss<'i> for ContentValue {
  fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    if input
      .try_parse(|input| input.expect_ident_matching("none"))
      .is_ok()
    {
      return Ok(ContentValue::None);
    }

    if input
      .try_parse(|input| input.expect_ident_matching("normal"))
      .is_ok()
    {
      return Ok(ContentValue::Normal);
    }

    let mut items = vec![ContentItem::from_css_in(input)?];

    while !input.is_exhausted() {
      if input.try_parse(|input| input.expect_delim('/')).is_ok() {
        items.push(parse_alternative_text(input)?);
        break;
      }

      items.push(ContentItem::from_css_in(input)?);
    }

    Ok(ContentValue::Items(items.into_boxed_slice()))
  }

  const VALID_TOKENS: &'static [&'static str] = &["none", "normal", "<string>", "<image>"];
}

/// Reads the [`ContentItem::Alternative`] after the `/`.
fn parse_alternative_text<'i>(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, ContentItem> {
  let mut items = Vec::new();

  loop {
    let start = input.state();
    let item = ContentItem::from_css_in(input)?;

    if matches!(item, ContentItem::Image(_)) {
      input.reset(&start);
      let token = input.next()?;

      return Err(unexpected_token!(ContentItem, token));
    }

    items.push(item);

    if input.is_exhausted() {
      return Ok(ContentItem::Alternative(items.into_boxed_slice()));
    }
  }
}

impl<'i> FromCss<'i> for ContentItem {
  fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    let start = input.state();
    if let Ok(image) = input.try_value(BackgroundImage::from_css_in) {
      if !matches!(image, BackgroundImage::None) {
        return Ok(ContentItem::Image(Box::new(image)));
      }
      // Bare `none` ident inside a list isn't a valid item; report it from
      // the same position rather than letting it pass as an image.
      input.reset(&start);
    }

    let token = input.next()?;
    match token {
      Token::QuotedString(value) => Ok(ContentItem::Text(value.as_ref().into())),
      Token::Function(name) if name.eq_ignore_ascii_case("attr") => {
        parse_nested_block(input, AttrRef::from_css).map(ContentItem::Attr)
      }
      Token::Function(name) if name.eq_ignore_ascii_case("counter") => {
        parse_nested_block(input, |input| CounterFunction::parse(input, false))
          .map(ContentItem::Counter)
      }
      Token::Function(name) if name.eq_ignore_ascii_case("counters") => {
        parse_nested_block(input, |input| CounterFunction::parse(input, true))
          .map(ContentItem::Counter)
      }
      other => Err(unexpected_token!(Self, other)),
    }
  }

  const VALID_TOKENS: &'static [&'static str] = &["<string>", "<image>", "counter()", "counters()"];
}

impl<'i> FromCss<'i> for AttrRef {
  fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    let name: Arc<str> = input.expect_ident()?.as_ref().into();
    let fallback: Arc<str> = if input.try_parse(Parser::expect_comma).is_ok() {
      input.expect_string()?.as_ref().into()
    } else {
      "".into()
    };
    Ok(Self { name, fallback })
  }

  const VALID_TOKENS: &'static [&'static str] = &["<ident>"];
}

impl ToCss for ContentValue {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    match self {
      ContentValue::Normal => dest.write_str("normal"),
      ContentValue::None => dest.write_str("none"),
      ContentValue::Items(items) => items.to_css(dest),
    }
  }
}

impl ToCss for ContentItem {
  const LIST_SEPARATOR: &'static str = " ";

  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    match self {
      ContentItem::Text(value) => serialize_string(value, dest),
      ContentItem::Image(image) => image.to_css(dest),
      ContentItem::Attr(attr) => attr.to_css(dest),
      ContentItem::Counter(counter) => counter.to_css(dest),
      ContentItem::Alternative(items) => {
        dest.write_str("/ ")?;
        items.to_css(dest)
      }
    }
  }
}

impl ToCss for CounterFunction {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    dest.write_str(if self.separator.is_some() {
      "counters("
    } else {
      "counter("
    })?;
    serialize_identifier(&self.name, dest)?;

    if let Some(separator) = &self.separator {
      dest.write_str(", ")?;
      serialize_string(separator, dest)?;
    }

    if self.style != ListStyleType::Decimal {
      dest.write_str(", ")?;
      self.style.to_css(dest)?;
    }

    dest.write_char(')')
  }
}

impl ToCss for AttrRef {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    dest.write_str("attr(")?;
    dest.write_str(&self.name)?;
    if !self.fallback.is_empty() {
      dest.write_str(", ")?;
      serialize_string(&self.fallback, dest)?;
    }
    dest.write_char(')')
  }
}

#[cfg(test)]
#[allow(clippy::panic, clippy::expect_used)]
mod tests {
  use std::assert_matches;

  use super::*;
  use crate::style::FromCssStr;

  fn parse(input: &str) -> ContentValue {
    ContentValue::from_css_str(input).expect("parse")
  }

  #[test]
  fn parses_none_and_normal() {
    assert_eq!(parse("none"), ContentValue::None);
    assert_eq!(parse("normal"), ContentValue::Normal);
  }

  fn attr(name: &str, fallback: &str) -> ContentItem {
    ContentItem::Attr(AttrRef {
      name: name.into(),
      fallback: fallback.into(),
    })
  }

  #[test]
  fn parses_single_string() {
    assert_eq!(
      parse("\"hello\""),
      ContentValue::Items(vec![ContentItem::Text("hello".into())].into())
    );
  }

  #[test]
  fn round_trips_control_characters() {
    let parsed = parse("\"a\\a b\"");

    assert_eq!(parse(&parsed.to_css_string()), parsed);
  }

  #[test]
  fn parses_multiple_strings_as_list() {
    assert_eq!(
      parse("\"a\" \"b\""),
      ContentValue::Items(
        vec![ContentItem::Text("a".into()), ContentItem::Text("b".into())].into()
      )
    );
  }

  #[test]
  fn parses_attr_without_fallback() {
    assert_eq!(
      parse("attr(label)"),
      ContentValue::Items(vec![attr("label", "")].into())
    );
  }

  #[test]
  fn parses_attr_with_fallback() {
    assert_eq!(
      parse("attr(label, \"unknown\")"),
      ContentValue::Items(vec![attr("label", "unknown")].into())
    );
  }

  #[test]
  fn parses_url_image() {
    assert_matches!(
      parse("url(\"icon.png\")"),
      ContentValue::Items(items)
        if matches!(&items[0], ContentItem::Image(image) if matches!(**image, BackgroundImage::Url(_)))
    );
  }

  #[test]
  fn parses_mixed_list() {
    assert_matches!(
      parse("\"Prefix: \" attr(name) url(\"icon.png\")"),
      ContentValue::Items(items) if items.len() == 3
    );
  }

  #[test]
  fn alternative_text_follows_the_drawn_items() {
    let ContentValue::Items(items) = parse("\"x\" / \"Go \" attr(label)") else {
      panic!("items");
    };

    assert_eq!(
      items.as_ref(),
      [
        ContentItem::Text("x".into()),
        ContentItem::Alternative([ContentItem::Text("Go ".into()), attr("label", "")].into()),
      ]
    );

    for css in ["\"x\" / \"\"", "\"x\" / \"Go \" attr(label) counter(item)"] {
      assert_eq!(parse(css).to_css_string(), css);
    }

    for css in [
      "\"x\" /",
      "/ \"x\"",
      "\"x\" / \"y\" / \"z\"",
      "\"x\" / url(\"icon.png\")",
    ] {
      assert!(ContentValue::from_css_str(css).is_err(), "{css}");
    }
  }

  #[test]
  fn unsupported_function_is_rejected() {
    assert!(ContentValue::from_css_str("target-counter(attr(href), page)").is_err());
    assert!(ContentValue::from_css_str("\"prefix\" target-counter(attr(href), page)").is_err());
  }

  #[test]
  fn counter_functions_round_trip() {
    for css in [
      "counter(chapter)",
      "counter(chapter, upper-roman)",
      "counters(item, \".\")",
      "counters(item, \".\", lower-alpha)",
    ] {
      assert_eq!(parse(css).to_css_string(), css);
    }

    assert!(ContentValue::from_css_str("counter(none)").is_err());
    assert!(ContentValue::from_css_str("counters(item)").is_err());
  }

  #[test]
  fn unsupported_keyword_is_rejected() {
    assert!(ContentValue::from_css_str("open-quote").is_err());
    assert!(ContentValue::from_css_str("\"x\" close-quote").is_err());
  }
}
