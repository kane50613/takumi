use std::{
  borrow::Cow,
  collections::HashMap,
  fmt::{self, Debug, Formatter},
  mem,
  sync::Arc,
};

use cssparser::{ParseError, Parser, Token, TokenSerializationType};

use crate::{
  Xxh3HashSet,
  style::{
    ComputedStyle, CssWideKeyword, CustomProperties, CustomPropertyValue, FromCssStr,
    PropertySyntax,
  },
};

const MAX_VAR_DEPTH: u32 = 100;
const MAX_VAR_OUTPUT_BYTES: usize = 2 * 1024 * 1024;
/// A shorter value is copied where a `var()` reads it, which takes about as much as sharing it.
const MIN_SHARED_BYTES: usize = 128;

/// The start of a value, substituted at an offset of a [`TokenSequence`]'s own text.
struct SharedTokens {
  offset: usize,
  sequence: Arc<TokenSequence>,
  length: usize,
}

/// Blink's `CSSVariableData` after substitution. The long values its `var()` read are shared, so
/// it takes memory for what was written, not for what it stands for.
#[derive(Default)]
pub(crate) struct TokenSequence {
  text: String,
  shared: Vec<SharedTokens>,
  /// The bytes of the whole value, the shared ones included.
  length: usize,
  first_token: Option<TokenSerializationType>,
  last_token: TokenSerializationType,
  last_non_whitespace_token: TokenSerializationType,
}

impl Debug for TokenSequence {
  fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
    self.text().fmt(f)
  }
}

impl PartialEq for TokenSequence {
  fn eq(&self, other: &Self) -> bool {
    self.length == other.length && self.text() == other.text()
  }
}

impl Drop for TokenSequence {
  /// Frees a chain of values, as long as the element is deep, without recursion.
  fn drop(&mut self) {
    let mut pending = mem::take(&mut self.shared);

    while let Some(shared) = pending.pop() {
      if let Some(mut sequence) = Arc::into_inner(shared.sequence) {
        pending.append(&mut sequence.shared);
      }
    }
  }
}

impl TokenSequence {
  /// The value written out.
  pub(crate) fn text(&self) -> Cow<'_, str> {
    if self.shared.is_empty() {
      return Cow::Borrowed(&self.text);
    }

    let mut output = String::with_capacity(self.length);

    self.write_start(self.length, &mut output);
    Cow::Owned(output)
  }

  fn into_text(mut self: Arc<Self>) -> String {
    match Arc::get_mut(&mut self) {
      Some(sequence) if sequence.shared.is_empty() => mem::take(&mut sequence.text),
      _ => self.text().into_owned(),
    }
  }

  /// Appends the first `length` bytes of the value to `output`.
  fn write_start(&self, length: usize, output: &mut String) {
    // Each sequence being written, the next of its shared values, how much of its own text is
    // written, and where `output` ends with it.
    let mut open = vec![(self, 0, 0, output.len() + length)];

    while let Some((sequence, next, written, end)) = open.pop() {
      let shared = sequence.shared.get(next);
      let own_end = shared.map_or(sequence.text.len(), |shared| shared.offset);
      let own = &sequence.text[written..own_end];

      output.push_str(&own[..own.len().min(end - output.len())]);

      if let Some(shared) = shared
        && output.len() < end
      {
        let shared_end = end.min(output.len() + shared.length);

        open.push((sequence, next + 1, own_end, end));
        open.push((&shared.sequence, 0, 0, shared_end));
      }
    }
  }

  /// The length without the white space and comments after the last token.
  fn trimmed_length(&self) -> usize {
    let mut sequence = self;
    let mut length = self.length;

    loop {
      let last = sequence.shared.last();
      let tail = &sequence.text[last.map_or(0, |shared| shared.offset)..];
      let trimmed = strip_trailing_whitespace_and_comments(tail);

      length -= tail.len() - trimmed.len();

      match last {
        // A shared value has more tokens than white space, and one read in part ends with one.
        Some(shared) if trimmed.is_empty() && shared.length == shared.sequence.length => {
          sequence = &shared.sequence;
        }
        _ => return length,
      }
    }
  }

  /// The CSS-wide keyword the value is, which its first token tells.
  pub(crate) fn wide_keyword(&self) -> Option<CssWideKeyword> {
    let mut sequence = self;

    loop {
      let first = sequence.shared.first();
      let start = &sequence.text[..first.map_or(sequence.text.len(), |shared| shared.offset)];

      if !strip_trailing_whitespace_and_comments(start).is_empty() {
        return CssWideKeyword::from_css_str(start).ok();
      }

      sequence = &first?.sequence;
    }
  }

  fn append(&mut self, text: &str, budget: &mut usize) -> Result<(), ()> {
    let mut parser = Parser::new(text);
    let mut first_token = None;
    let mut last_token = None;
    let mut last_non_whitespace_token = None;

    while let Ok(token) = parser.next_including_whitespace_and_comments() {
      let token_type = token.serialization_type();
      first_token.get_or_insert(token_type);
      last_token = Some(token_type);
      if !matches!(token, Token::WhiteSpace(_) | Token::Comment(_)) {
        last_non_whitespace_token = Some(token_type);
      }
    }

    let Some(first_token) = first_token else {
      return Ok(());
    };

    self.start_tokens(first_token, text.len(), budget)?;
    self.text.push_str(text);
    self.last_token = last_token.unwrap_or(TokenSerializationType::Nothing);
    if let Some(token) = last_non_whitespace_token {
      self.last_non_whitespace_token = token;
    }
    Ok(())
  }

  /// Makes room for `length` bytes that start with `first_token`.
  fn start_tokens(
    &mut self,
    first_token: TokenSerializationType,
    length: usize,
    budget: &mut usize,
  ) -> Result<(), ()> {
    let separator = if self.last_token.needs_separator_when_before(first_token) {
      "/**/"
    } else {
      ""
    };

    charge(budget, length + separator.len())?;
    self.text.push_str(separator);
    self.length += length + separator.len();
    self.first_token.get_or_insert(first_token);
    Ok(())
  }

  fn append_sequence(
    &mut self,
    other: &Arc<Self>,
    fallback: bool,
    budget: &mut usize,
  ) -> Result<(), ()> {
    let length = if fallback {
      other.trimmed_length()
    } else {
      other.length
    };
    let Some(first_token) = other.first_token.filter(|_| length > 0) else {
      return Ok(());
    };

    self.start_tokens(first_token, length, budget)?;

    let is_blank = matches!(
      other.last_non_whitespace_token,
      TokenSerializationType::Nothing
    );

    if length < MIN_SHARED_BYTES || is_blank {
      other.write_start(length, &mut self.text);
    } else {
      self.shared.push(SharedTokens {
        offset: self.text.len(),
        sequence: Arc::clone(other),
        length,
      });
    }

    self.last_token = if fallback {
      other.last_non_whitespace_token
    } else {
      other.last_token
    };
    self.last_non_whitespace_token = other.last_non_whitespace_token;
    Ok(())
  }
}

/// `text` without the white space and comments after its last token.
fn strip_trailing_whitespace_and_comments(text: &str) -> &str {
  if !text.bytes().any(|byte| matches!(byte, b'/' | b'\\')) {
    return text.trim_end_matches([' ', '\t', '\n', '\r', '\u{0C}']);
  }

  let mut parser = Parser::new(text);
  let start = parser.position();
  let mut end = start;

  while let Ok(token) = parser.next_including_whitespace_and_comments() {
    match token {
      Token::WhiteSpace(_) | Token::Comment(_) => continue,
      Token::Function(_)
      | Token::ParenthesisBlock
      | Token::SquareBracketBlock
      | Token::CurlyBracketBlock => {
        // Moves past the block, whose content is not read.
        let _ = parser.parse_nested_block(|_| Ok::<_, ParseError<()>>(()));
      }
      _ => {}
    }
    end = parser.position();
  }

  parser.slice(start..end)
}

#[derive(Default)]
struct CycleResolver {
  stack: Vec<String>,
  cycle_start: Option<usize>,
  cycle_end: Option<usize>,
}

impl CycleResolver {
  fn detect_cycle(&mut self, name: &str) -> bool {
    let Some(index) = self.stack.iter().position(|entry| entry == name) else {
      return false;
    };
    self.cycle_start = Some(self.cycle_start.map_or(index, |start| start.min(index)));
    self.cycle_end = Some(self.stack.len());
    true
  }

  fn in_cycle(&self) -> bool {
    matches!((self.cycle_start, self.cycle_end), (Some(start), Some(end))
      if self.stack.len() > start && self.stack.len() <= end)
  }

  fn push(&mut self, name: &str) {
    self.stack.push(name.to_owned());
  }

  fn pop(&mut self) {
    self.stack.pop();
    if let Some(end) = &mut self.cycle_end {
      *end = (*end).min(self.stack.len());
      if self.cycle_start.is_some_and(|start| *end <= start) {
        self.cycle_start = None;
        self.cycle_end = None;
      }
    }
  }
}

/// The longhands a registered custom property reads through font-relative units, with the units
/// that read them and the ones that read them only on the root, as nodes of the cycle graph.
/// <https://drafts.css-houdini.org/css-properties-values-api-1/#dependency-cycles>
const FONT_LONGHANDS: [(&str, &[&str], &[&str]); 2] = [
  (
    "font-size",
    &["em", "ex", "cap", "ch", "ic", "lh"],
    &["rem", "rcap", "rlh"],
  ),
  ("line-height", &["lh"], &["rlh"]),
];

/// The `var()` values of [`FONT_LONGHANDS`] an element declares, which a registered custom
/// property with font-relative units reads.
#[derive(Clone, Copy)]
struct FontDependencies<'a> {
  values: [Option<&'a str>; 2],
  is_document_root: bool,
}

struct Resolver<'a> {
  specified: &'a CustomProperties,
  /// The inherited custom properties a substituted CSS-wide keyword reads, if it resolves.
  parent: Option<&'a CustomProperties>,
  /// Each property read so far, with its value unless it is invalid.
  resolved: HashMap<String, Option<Arc<TokenSequence>>>,
  cycles: CycleResolver,
  budget: usize,
  fonts: Option<FontDependencies<'a>>,
  /// Which of [`FONT_LONGHANDS`] a cycle reached.
  font_cycles: [bool; 2],
  /// The custom properties a cycle reached.
  cycle_names: Xxh3HashSet<String>,
}

impl<'a> Resolver<'a> {
  fn new(specified: &'a CustomProperties, parent: Option<&'a CustomProperties>) -> Self {
    Self {
      specified,
      parent,
      resolved: HashMap::new(),
      cycles: CycleResolver::default(),
      budget: MAX_VAR_OUTPUT_BYTES,
      fonts: None,
      font_cycles: [false; 2],
      cycle_names: Xxh3HashSet::default(),
    }
  }

  /// Walks the font longhand values the registered `name`, resolved to `value`, reads through its
  /// font-relative units, as Blink's `CascadeResolver` does, so a cycle back to `name` reaches both.
  fn follow_font_longhands(&mut self, name: &str, value: &TokenSequence, depth: u32) {
    let Some(fonts) = self.fonts else {
      return;
    };

    if self
      .specified
      .registration(name)
      .is_none_or(|rule| rule.syntax == PropertySyntax::Universal)
    {
      return;
    }

    let value = value.text();

    for (index, ((longhand, units, root_units), longhand_value)) in
      FONT_LONGHANDS.into_iter().zip(fonts.values).enumerate()
    {
      let Some(longhand_value) = longhand_value else {
        continue;
      };

      if !has_unit(&value, units) && !(fonts.is_document_root && has_unit(&value, root_units)) {
        continue;
      }
      self.cycles.push(longhand);
      let _ = self.resolve_value(longhand_value, depth);
      if self.cycles.in_cycle() {
        self.font_cycles[index] = true;
      }
      self.cycles.pop();
    }
  }

  fn resolve_property(&mut self, name: &str, depth: u32) -> Option<Arc<TokenSequence>> {
    if depth >= MAX_VAR_DEPTH {
      return None;
    }

    if let Some(resolved) = self.resolved.get(name) {
      return resolved.clone();
    }

    let Some(specified) = self.specified.value(name) else {
      self.resolved.insert(name.to_owned(), None);
      return None;
    };

    self.cycles.push(name);
    let saved_budget = mem::replace(&mut self.budget, MAX_VAR_OUTPUT_BYTES);
    let value = match specified {
      CustomPropertyValue::Specified(text) => self.resolve_value(&text, depth + 1),
      CustomPropertyValue::Substituted(sequence) => Some(sequence),
    }
    .and_then(|value| match value.wide_keyword() {
      Some(keyword) if !keyword.reverts() && self.parent.is_some() => self
        .specified
        .keyword_value(name, keyword, self.parent)
        .map(CustomPropertyValue::into_tokens),
      _ => Some(value),
    });

    if let Some(value) = &value {
      self.follow_font_longhands(name, value, depth + 1);
    }
    self.budget = saved_budget;
    let in_cycle = self.cycles.in_cycle();

    if in_cycle {
      self.cycle_names.insert(name.to_owned());
    }
    self.cycles.pop();

    let value = value.filter(|_| !in_cycle);

    self.resolved.insert(name.to_owned(), value.clone());
    value
  }

  fn resolve_value(&mut self, specified: &str, depth: u32) -> Option<Arc<TokenSequence>> {
    let mut input = Parser::new(specified);
    let mut sequence = TokenSequence::default();
    self
      .resolve_tokens_into(&mut input, depth, &mut sequence)
      .ok()?;

    // An alias is the value it names.
    if let ("", [alias]) = (sequence.text.as_str(), sequence.shared.as_slice())
      && alias.length == alias.sequence.length
    {
      return Some(Arc::clone(&alias.sequence));
    }

    Some(Arc::new(sequence))
  }

  fn resolve_tokens_into(
    &mut self,
    input: &mut Parser<'_>,
    depth: u32,
    output: &mut TokenSequence,
  ) -> Result<(), ()> {
    if depth >= MAX_VAR_DEPTH {
      return Err(());
    }

    loop {
      let start = input.position();
      let Ok(token) = input.next_including_whitespace_and_comments() else {
        break;
      };

      match token {
        Token::Function(name) if name.eq_ignore_ascii_case("var") => {
          input
            .parse_nested_block(|input| {
              self
                .resolve_var_into(input, depth + 1, output)
                .map_err(|_| input.new_error_for_next_token::<()>())
            })
            .map_err(|_| ())?;
        }
        Token::Function(_) => {
          let prefix = input.slice_from(start).to_owned();
          output.append(&prefix, &mut self.budget)?;
          input
            .parse_nested_block(|input| {
              self
                .resolve_tokens_into(input, depth + 1, output)
                .map_err(|_| input.new_error_for_next_token::<()>())
            })
            .map_err(|_| ())?;
          output.append(")", &mut self.budget)?;
        }
        Token::ParenthesisBlock | Token::SquareBracketBlock | Token::CurlyBracketBlock => {
          let (open, close) = match token {
            Token::ParenthesisBlock => ("(", ")"),
            Token::SquareBracketBlock => ("[", "]"),
            _ => ("{", "}"),
          };
          output.append(open, &mut self.budget)?;
          input
            .parse_nested_block(|input| {
              self
                .resolve_tokens_into(input, depth + 1, output)
                .map_err(|_| input.new_error_for_next_token::<()>())
            })
            .map_err(|_| ())?;
          output.append(close, &mut self.budget)?;
        }
        _ => output.append(input.slice_from(start), &mut self.budget)?,
      }
    }

    Ok(())
  }

  fn resolve_var_into(
    &mut self,
    input: &mut Parser<'_>,
    depth: u32,
    output: &mut TokenSequence,
  ) -> Result<(), ()> {
    let property_name = input.expect_ident_cloned().map_err(|_| ())?;
    if !property_name.starts_with("--") {
      return Err(());
    }

    if !self.cycles.detect_cycle(property_name.as_ref()) {
      self.resolve_property(property_name.as_ref(), depth + 1);
    }
    if self.cycles.in_cycle() {
      return Err(());
    }

    let value = self.resolved.get(property_name.as_ref()).cloned().flatten();
    let has_fallback = input.try_parse(Parser::expect_comma).is_ok();

    match (value, has_fallback) {
      (Some(value), true) => {
        skip_tokens(input)?;
        input.expect_exhausted().map_err(|_| ())?;
        output.append_sequence(&value, false, &mut self.budget)
      }
      (Some(value), false) => {
        input.expect_exhausted().map_err(|_| ())?;
        output.append_sequence(&value, false, &mut self.budget)
      }
      (None, false) => Err(()),
      (None, true) => {
        let mut fallback = TokenSequence::default();
        self.resolve_tokens_into(input, depth + 1, &mut fallback)?;
        input.expect_exhausted().map_err(|_| ())?;
        output.append_sequence(&Arc::new(fallback), true, &mut self.budget)
      }
    }
  }
}

impl TokenSequence {
  pub(crate) fn from_text(text: &str) -> Self {
    let mut sequence = Self::default();
    let mut budget = usize::MAX;
    let _ = sequence.append(text, &mut budget);
    sequence
  }
}

fn skip_tokens(input: &mut Parser<'_>) -> Result<(), ()> {
  while !input.is_exhausted() {
    match input
      .next_including_whitespace_and_comments()
      .map_err(|_| ())?
    {
      Token::Function(_)
      | Token::ParenthesisBlock
      | Token::SquareBracketBlock
      | Token::CurlyBracketBlock => {
        input
          .parse_nested_block(|input| {
            skip_tokens(input).map_err(|_| input.new_error_for_next_token::<()>())
          })
          .map_err(|_| ())?;
      }
      _ => {}
    }
  }
  Ok(())
}

fn charge(budget: &mut usize, bytes: usize) -> Result<(), ()> {
  *budget = budget.checked_sub(bytes).ok_or(())?;
  Ok(())
}

/// Resolves `var()` in `declared`, returning which of `font-size` and `line-height` a cycle reaches.
pub(crate) fn resolve_declared_custom_properties(
  style: &mut ComputedStyle,
  declared: &[String],
  parent: &ComputedStyle,
  fonts: [Option<&str>; 2],
  is_document_root: bool,
) -> [bool; 2] {
  let properties = &mut style.custom_properties;

  properties.enforce_syntax(declared, &parent.custom_properties);

  let follows_fonts = fonts.iter().any(Option::is_some) && properties.has_registrations();

  if !follows_fonts
    && !declared
      .iter()
      .any(|name| properties.value(name).is_some_and(|value| value.has_var()))
  {
    return [false; 2];
  }

  let specified: Vec<(&String, Option<CustomPropertyValue>)> = declared
    .iter()
    .map(|name| (name, properties.value(name)))
    .collect();
  let (resolved, font_cycles, cycle_names) = {
    let mut resolver = Resolver::new(properties, Some(&parent.custom_properties));

    resolver.fonts = Some(FontDependencies {
      values: fonts,
      is_document_root,
    });
    let resolved: Vec<_> = declared
      .iter()
      .map(|name| resolver.resolve_property(name, 0))
      .collect();

    (resolved, resolver.font_cycles, resolver.cycle_names)
  };

  set_resolved(properties, declared, resolved, &cycle_names);

  let registered_in_cycle = cycle_names.iter().any(|name| {
    properties
      .registration(name)
      .is_some_and(|rule| rule.syntax != PropertySyntax::Universal)
  });

  // The first pass computed every value without `var()`, and a computed value need not parse
  // again, so only one with `var()` or dropped in a cycle is enforced again.
  let pending: Vec<&String> = specified
    .iter()
    .filter(|(name, value)| {
      cycle_names.contains(*name) || value.as_ref().is_some_and(CustomPropertyValue::has_var)
    })
    .map(|&(name, _)| name)
    .collect();

  properties.enforce_syntax(pending.iter().copied(), &parent.custom_properties);
  if registered_in_cycle {
    let mut others: Vec<&String> = specified
      .into_iter()
      .filter(|(name, _)| !cycle_names.contains(*name))
      .map(|(name, value)| {
        if let Some(value) = value {
          properties.set(name, value);
        }
        name
      })
      .collect();
    let resolved: Vec<_> = {
      let mut resolver = Resolver::new(properties, Some(&parent.custom_properties));

      others
        .iter()
        .map(|name| resolver.resolve_property(name, 0))
        .collect()
    };

    set_resolved(
      properties,
      others.iter().copied(),
      resolved,
      &Xxh3HashSet::default(),
    );
    others.retain(|name| pending.contains(name));
    properties.enforce_syntax(others, &parent.custom_properties);
  }
  font_cycles
}

/// Sets each of `names` to its `resolved` value, removing one that has none: one that reads
/// `var()` or is among `cycle_names`. A value without `var()` reads nothing, so one too deep to
/// walk stays as specified.
fn set_resolved<'a>(
  properties: &mut CustomProperties,
  names: impl IntoIterator<Item = &'a String>,
  resolved: Vec<Option<Arc<TokenSequence>>>,
  cycle_names: &Xxh3HashSet<String>,
) {
  for (name, value) in names.into_iter().zip(resolved) {
    match value {
      Some(value) => properties.set(name, CustomPropertyValue::Substituted(value)),
      None
        if cycle_names.contains(name)
          || properties.value(name).is_some_and(|value| value.has_var()) =>
      {
        properties.remove(name);
      }
      None => {}
    }
  }
}

/// Whether `value` holds a dimension in one of `units`, at any depth.
fn has_unit(value: &str, units: &[&str]) -> bool {
  contains_token(
    value,
    |token| matches!(token, Token::Dimension { unit, .. } if units.iter().any(|known| unit.eq_ignore_ascii_case(known))),
  )
}

pub(crate) fn contains_var_references(value: &str) -> bool {
  // A reference spells `var(`, or escapes it, so text with neither skips tokenizing.
  let bytes = value.as_bytes();

  if !bytes.contains(&b'\\')
    && !bytes
      .windows(4)
      .any(|window| window.eq_ignore_ascii_case(b"var("))
  {
    return false;
  }

  contains_token(value, is_var_function)
}

fn is_var_function(token: &Token<'_>) -> bool {
  matches!(token, Token::Function(name) if name.eq_ignore_ascii_case("var"))
}

/// Whether any token of `value`, at any depth of its blocks and functions, `matches`.
pub(crate) fn contains_token(value: &str, matches: impl Fn(&Token<'_>) -> bool) -> bool {
  contains_token_in(&mut Parser::new(value), &matches)
}

fn contains_token_in(input: &mut Parser<'_>, matches: &impl Fn(&Token<'_>) -> bool) -> bool {
  while let Ok(token) = input.next_including_whitespace_and_comments() {
    if matches(token) {
      return true;
    }
    if matches!(
      token,
      Token::Function(_)
        | Token::ParenthesisBlock
        | Token::SquareBracketBlock
        | Token::CurlyBracketBlock
    ) && input
      .parse_nested_block(|input| {
        let found = contains_token_in(input, matches);

        // `parse_nested_block` fails a block its closure leaves unread.
        while input.next_including_whitespace_and_comments().is_ok() {}
        Ok::<_, ParseError<()>>(found)
      })
      .unwrap_or(false)
    {
      return true;
    }
  }

  false
}

pub(crate) fn resolve_var_references(
  specified_value: &str,
  custom_properties: &CustomProperties,
) -> Option<String> {
  let mut resolver = Resolver::new(custom_properties, None);
  resolver
    .resolve_value(specified_value, 0)
    .map(TokenSequence::into_text)
}

#[cfg(test)]
mod tests {
  use std::sync::Arc;

  use cssparser::Token;

  use super::{
    TokenSequence, contains_token, contains_var_references, is_var_function,
    resolve_var_references, strip_trailing_whitespace_and_comments,
  };
  use crate::style::CustomProperties;

  #[test]
  fn the_byte_scan_agrees_with_the_tokenizer() {
    for value in [
      "red",
      "foo(",
      "a)",
      "[(",
      "\"unterminated",
      "url(x",
      "calc(1px + 2px",
    ] {
      assert_eq!(
        contains_var_references(value),
        contains_token(value, is_var_function),
        "{value}"
      );
    }
  }

  #[test]
  fn finds_a_token_with_more_of_its_block_after_it() {
    let is_em = |token: &Token<'_>| matches!(token, Token::Dimension { unit, .. } if unit.eq_ignore_ascii_case("em"));

    assert!(contains_token("calc(1em + 1px)", is_em));
    assert!(contains_token("max(1px, calc(2em * 3)) 4px", is_em));
    assert!(!contains_token("calc(1px + 1rem)", is_em));
  }

  /// Long values are shared, and read as they would with their text in place.
  #[test]
  fn substitutes_shared_values_as_text() {
    let long = "b".repeat(200);
    let mut properties = CustomProperties::default();

    properties.set("--long", format!("{long} /* c */ "));
    properties.set("--twice", "var(--long)var(--long)".to_owned());
    for (value, expected) in [
      ("var(--long)", format!("{long} /* c */ ")),
      ("var(--no, var(--long) )x", format!(" {long}/**/x")),
      ("var(--no,var(--twice) )", format!("{long} /* c */ {long}")),
      (
        "calc(var(--no,a var(--long)))/**/",
        format!("calc(a {long})/**/"),
      ),
      (
        "var(--twice)1px",
        format!("{long} /* c */ {long} /* c */ 1px"),
      ),
    ] {
      assert_eq!(
        resolve_var_references(value, &properties).as_deref(),
        Some(expected.as_str()),
        "{value}"
      );
    }
  }

  /// A value that grows with each level of a deep document drops without recursion.
  #[test]
  fn frees_a_long_chain_of_shared_values() {
    let mut value = Arc::new(TokenSequence::from_text(&"b".repeat(200)));

    for _ in 0..200_000 {
      let mut next = TokenSequence::default();

      next
        .append_sequence(&value, false, &mut usize::MAX.clone())
        .expect("fits");
      value = Arc::new(next);
    }

    assert_eq!(value.text().len(), 200);
  }

  #[test]
  fn strips_only_trailing_whitespace_and_comments() {
    assert_eq!(
      strip_trailing_whitespace_and_comments("rgb(251, 44, 54) /* fallback */ \t"),
      "rgb(251, 44, 54)"
    );
    assert_eq!(
      strip_trailing_whitespace_and_comments("'/* literal */' /* comment */"),
      "'/* literal */'"
    );
    assert_eq!(
      strip_trailing_whitespace_and_comments("url(https://a.test/b.png/*c) /* d */ "),
      "url(https://a.test/b.png/*c)"
    );
    assert_eq!(
      strip_trailing_whitespace_and_comments("image-set(url(a/*b) 1x) /* c */"),
      "image-set(url(a/*b) 1x)"
    );
    assert_eq!(
      strip_trailing_whitespace_and_comments("value /* unfinished"),
      "value"
    );
    assert_eq!(
      strip_trailing_whitespace_and_comments("foo\\  \t"),
      "foo\\ "
    );
  }

  #[test]
  fn finds_variable_references_in_nested_and_escaped_functions() {
    assert!(!contains_var_references("rgb(251, 44, 54)"));
    assert!(contains_var_references("calc(var(--space) + 2px)"));
    assert!(contains_var_references("v\\61r(--space)"));
  }
}
