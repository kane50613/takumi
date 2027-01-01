use std::{fmt, str::from_utf8, sync::Arc};

use cssparser::{Parser, Token, match_ignore_ascii_case, serialize_identifier, serialize_string};
use rustc_hash::FxHashMap;

use crate::style::{
  BackgroundImage, ComputedValue, Direction, FromCss, Holds, ListStyleType, LonghandId,
  ParseResult, SizingContext, StyleDeclaration, StyleSheet, ToCss, ValueParser, parse_nested_block,
  properties::counter::counter_name, unexpected_token,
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
  /// A counter read at another element in this document.
  Target(Box<(CounterTarget, CounterFunction)>),
  /// The [alternative text](https://drafts.csswg.org/css-content-3/#alt) after a `/`, read in
  /// place of the items before it. Always last, and holds strings, `attr()` and counters only.
  Alternative(Box<[ContentItem]>),
}

/// The first argument of a cross-reference.
#[derive(Debug, Clone, PartialEq)]
pub enum CounterTarget {
  /// A URL or string literal.
  Url(Arc<str>),
  /// The originating element's attribute.
  Attr(AttrRef),
}

impl CounterTarget {
  fn parse<'i>(input: &mut Parser<'i>) -> ParseResult<'i, Self> {
    if input
      .try_parse(|i| i.expect_function_matching("attr"))
      .is_ok()
    {
      return parse_nested_block(input, |i| AttrRef::parse(i, true)).map(Self::Attr);
    }
    Ok(Self::Url(input.expect_url_or_string()?.as_ref().into()))
  }
}

/// Decodes the percent escapes an `id` fragment carries in a URL, so
/// `#section%201` finds the element with `id="section 1"`.
pub fn percent_decode(fragment: &str) -> String {
  let mut decoded = Vec::with_capacity(fragment.len());
  let bytes = fragment.as_bytes();
  let mut index = 0;

  while index < bytes.len() {
    let escape = (bytes[index] == b'%' && index + 2 < bytes.len())
      .then(|| from_utf8(&bytes[index + 1..index + 3]).ok())
      .flatten()
      .and_then(|hex| u8::from_str_radix(hex, 16).ok());

    match escape {
      Some(byte) => {
        decoded.push(byte);
        index += 3;
      }
      None => {
        decoded.push(bytes[index]);
        index += 1;
      }
    }
  }

  String::from_utf8(decoded).unwrap_or_else(|_| fragment.to_string())
}

impl StyleSheet {
  /// Whether a pseudo-element may need the page or counters of another element.
  pub fn has_target_counters(&self) -> bool {
    self.reads_targets(false)
  }

  pub(crate) fn reads_targets(&self, skip_pages: bool) -> bool {
    self.rules().iter().any(|rule| {
      rule.sets(LonghandId::Content)
        && rule
          .normal_declarations
          .iter()
          .chain(rule.important_declarations.iter())
          .any(|declaration| match declaration {
            StyleDeclaration::Content(ContentValue::Items(items)) => has_target(items, skip_pages),
            StyleDeclaration::Deferred(_) | StyleDeclaration::VarRef(_) => true,
            _ => false,
          })
    })
  }
}

fn has_target(items: &[ContentItem], skip_pages: bool) -> bool {
  items.iter().any(|item| match item {
    ContentItem::Target(target) => !skip_pages || !target.1.is_page_counter(),
    ContentItem::Alternative(items) => has_target(items, skip_pages),
    _ => false,
  })
}

/// Page counters at the first fragment of each anchor in the preceding pagination pass.
#[derive(Default, PartialEq, Eq)]
pub struct TargetPages {
  /// The number of pages in the document.
  pub count: usize,
  /// One-based page numbers, keyed by decoded element ID.
  pub anchors: FxHashMap<Box<str>, usize>,
}

impl TargetPages {
  /// Resolve a local URL, ignoring missing and external destinations.
  pub fn page(&self, url: &str) -> Option<usize> {
    self.anchors.get(fragment(url)?.as_str()).copied()
  }
}

pub(crate) fn fragment(url: &str) -> Option<String> {
  let id = url.trim_ascii().strip_prefix('#')?;
  (!id.is_empty()).then(|| percent_decode(id))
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
  pub(crate) fn is_page_counter(&self) -> bool {
    matches!(&*self.name, "page" | "pages")
  }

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
          Self::Target(target) => {
            size_of_val(target.as_ref())
              + match &target.0 {
                CounterTarget::Url(url) => held.owned(url, |_, _| 0),
                CounterTarget::Attr(attr) => {
                  held.owned(&attr.name, |_, _| 0) + held.owned(&attr.fallback, |_, _| 0)
                }
              }
              + target.1.list_bytes(held)
          }
          Self::Counter(counter) => counter.list_bytes(held),
          Self::Alternative(items) => Self::list_bytes(items, held),
        })
        .sum::<usize>()
  }
}

impl CounterFunction {
  fn list_bytes(&self, held: &mut Holds) -> usize {
    held.owned(&self.name, |_, _| 0)
      + self
        .separator
        .as_ref()
        .map_or(0, |separator| held.owned(separator, |_, _| 0))
      + self.style.list_bytes(held)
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
    if let Ok(keyword) = input.try_parse(|input| {
      let ident = input.expect_ident().map_err(|_| ())?;
      match_ignore_ascii_case! { ident.as_ref(),
        "none" => Ok(ContentValue::None),
        "normal" => Ok(ContentValue::Normal),
        _ => Err(()),
      }
    }) {
      return Ok(keyword);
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
      Token::Function(name) => match_ignore_ascii_case! { name.as_ref(),
        "attr" => parse_nested_block(input, AttrRef::from_css).map(ContentItem::Attr),
        "counter" | "counters" | "target-counter" | "target-counters" => {
          let targeted = name.starts_with(['t', 'T']);
          let joined = name.ends_with(['s', 'S']);
          parse_nested_block(input, |i| {
            let target = if targeted {
              let target = CounterTarget::parse(i)?;
              i.expect_comma()?;
              Some(target)
            } else {
              None
            };
            let counter = CounterFunction::parse(i, joined)?;
            Ok(match target {
              Some(target) => Self::Target(Box::new((target, counter))),
              None => Self::Counter(counter),
            })
          })
        },
        _ => Err(unexpected_token!(Self, token)),
      },
      other => Err(unexpected_token!(Self, other)),
    }
  }

  const VALID_TOKENS: &'static [&'static str] = &["<string>", "<image>", "counter()", "counters()"];
}

impl<'i> FromCss<'i> for AttrRef {
  fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    Self::parse(input, false)
  }

  const VALID_TOKENS: &'static [&'static str] = &["<ident>"];
}

impl AttrRef {
  fn parse<'i>(input: &mut Parser<'i>, url: bool) -> ParseResult<'i, Self> {
    let name: Arc<str> = input.expect_ident()?.as_ref().into();
    if url {
      let _ = input.try_parse(|i| i.expect_ident_matching("url"));
    }
    let fallback: Arc<str> = if input.try_parse(Parser::expect_comma).is_ok() {
      input.expect_string()?.as_ref().into()
    } else {
      "".into()
    };
    Ok(Self { name, fallback })
  }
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
      ContentItem::Target(target) => target.1.write_function(dest, Some(&target.0)),
      ContentItem::Alternative(items) => {
        dest.write_str("/ ")?;
        items.to_css(dest)
      }
    }
  }
}

impl ToCss for CounterFunction {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    self.write_function(dest, None)
  }
}

impl CounterFunction {
  fn write_function<W: fmt::Write>(
    &self,
    dest: &mut W,
    target: Option<&CounterTarget>,
  ) -> fmt::Result {
    if target.is_some() {
      dest.write_str("target-")?;
    }
    dest.write_str(if self.separator.is_some() {
      "counters("
    } else {
      "counter("
    })?;
    if let Some(target) = target {
      match target {
        CounterTarget::Url(url) => serialize_string(url, dest)?,
        CounterTarget::Attr(attr) => attr.to_css(dest)?,
      }
      dest.write_str(", ")?;
    }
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
  use crate::{
    context::BoxStyle,
    layout::{node::Node, tree::Boxes},
    style::FromCssStr,
  };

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
  fn target_without_a_counter_reads_zero_only_for_a_local_element() {
    let context = BoxStyle::styled(
      r##"
      .ref::before {
        content: "[" target-counter(url(#a%20b), page) "]"
          target-counter("#missing", page)
          target-counter("https://example.org/#a", page)
          target-counter("#a%20b", chapter, upper-roman);
      }
      .dest { counter-reset: chapter 4 }
    "##,
    );
    let root = Node::container([
      Node::container([]).with_class_name("ref"),
      Node::container([]).with_class_name("dest").with_id("a b"),
    ]);
    let boxes = Boxes::from_node(&context, root);
    let text: String = boxes
      .root()
      .descendants()
      .filter_map(|node| node.anonymous_text_content.clone())
      .collect();
    assert_eq!(text, "[0]IV");
  }

  #[test]
  fn target_arguments() {
    assert_eq!(
      parse("target-counter(url(#x), page)").to_css_string(),
      r##"target-counter("#x", page)"##
    );
    assert_eq!(
      parse("target-counter(attr(href url), page)").to_css_string(),
      "target-counter(attr(href), page)"
    );
    for invalid in [
      "target-counter(page)",
      "target-counter(#x, page)",
      "target-counters(attr(href), page)",
      "target-counter(attr(href), none)",
    ] {
      assert!(ContentValue::from_css_str(invalid).is_err());
    }
  }

  #[test]
  fn counter_functions_round_trip() {
    for css in [
      "target-counter(attr(href), page)",
      r##"target-counters("#section", section, ".", upper-roman)"##,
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
