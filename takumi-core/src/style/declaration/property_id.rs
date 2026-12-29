use std::{borrow::Cow, sync::OnceLock};

use cssparser::{
  Delimiter, ParseError, ParseErrorKind, Parser, SourceLocation, ToCss as CssParserToCss,
  parse_important,
};

use smallvec::smallvec;

use crate::style::{
  CssExpectedMessage, CssInput, CssWideKeyword, DeferredDeclaration, FromCss, LonghandId,
  ParseMode, ParseResult, ParsedDeclarations, PropertyMask, ShorthandId, StyleDeclaration,
  ValueError, contains_var_references, declaration::property_table::restrict_to_range,
  merge_enum_values, rules::selector::hash_ascii_case_insensitive, unexpected_token,
};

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

  const fn normalized_name(self) -> &'static str {
    match self {
      Self::Longhand(id) => LonghandId::SNAKE_NAMES[id.index()],
      Self::Shorthand(id) => ShorthandId::SNAKE_NAMES[id as usize],
      Self::All => "all",
      Self::Custom | Self::Ignored => "",
    }
  }

  fn resolve(normalized: &str) -> Option<PropertyId> {
    // At most half full, so an unsuccessful probe always reaches an empty slot.
    const SLOTS: usize = (PropertyId::NAMED.len() * 2).next_power_of_two();
    static INDEX: [PropertyId; SLOTS] = {
      let mut entries = [PropertyId::Ignored; SLOTS];
      let mut names = PropertyId::NAMED;
      while let [property, rest @ ..] = names {
        let mut slot = hash_ascii_case_insensitive(property.normalized_name()) as usize % SLOTS;
        while !matches!(entries[slot], PropertyId::Ignored) {
          slot = (slot + 1) % SLOTS;
        }
        entries[slot] = *property;
        names = rest;
      }
      entries
    };

    let mut slot = hash_ascii_case_insensitive(normalized) as usize % SLOTS;
    loop {
      let property = INDEX[slot];
      if property == Self::Ignored {
        return legacy_alias_property_id(normalized);
      }
      if property.normalized_name() == normalized {
        return Some(property);
      }
      slot = (slot + 1) % SLOTS;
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

/// Identifies any property: longhand, shorthand, custom, or ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub(crate) enum PropertyId {
  /// An unrecognized property that is dropped.
  Ignored,
  /// A custom property (`--name`).
  Custom,
  /// A longhand property.
  Longhand(LonghandId),
  /// A shorthand property.
  Shorthand(ShorthandId),
  /// The `all` shorthand, which takes only a CSS-wide keyword.
  All,
}

/// `webkit_text_fill_color` → `-webkit-text-fill-color`.
pub(in crate::style) fn snake_to_css_name(name: &&str) -> Box<str> {
  let mut kebab = name.replace("r#", "").replace('_', "-");

  if kebab.starts_with("webkit-") {
    kebab.insert(0, '-');
  }

  kebab.into()
}

/// Whether an unsupported property changes nothing in a render, which has no pointer, scrolling, or elapsed time.
pub(in crate::style) fn is_inert_property(name: &str) -> bool {
  let name = name.to_ascii_lowercase();

  // `scroll-` leaves out `scrollbar-gutter` and `scrollbar-width`, which change the layout.
  ["transition", "scroll-", "overscroll-behavior"]
    .iter()
    .any(|prefix| name.starts_with(prefix))
    || matches!(
      name.as_str(),
      "cursor"
        | "pointer-events"
        | "user-select"
        | "touch-action"
        | "resize"
        | "caret-color"
        | "text-size-adjust"
        | "print-color-adjust"
        | "forced-color-adjust"
        | "interpolate-size"
        | "overflow-anchor"
    )
}

/// Logs the declaration of a property takumi has no support for, as a warning when it could change the render.
pub(crate) fn log_unsupported_property(name: &str, location: SourceLocation) {
  // A vendor-prefixed property is written for another engine, not by mistake.
  if name.starts_with('-') {
    return;
  }

  if is_inert_property(name) {
    log::debug!(
      target: "takumi::style",
      "ignored the property `{name}`, which changes nothing in a render"
    );
    return;
  }

  log::warn!(
    target: "takumi::style",
    "ignored the property `{name}` at line {}, column {} of its style sheet or `style` attribute, since takumi does not support it. Check its spelling.",
    location.line + 1,
    location.column
  );
}

impl LonghandId {
  pub(crate) const fn index(self) -> usize {
    self as usize
  }

  /// The `animation` longhands, which an element's animations leave as its style without
  /// them decided them.
  pub(crate) fn animation() -> PropertyMask {
    [
      Self::AnimationName,
      Self::AnimationDuration,
      Self::AnimationDelay,
      Self::AnimationTimingFunction,
      Self::AnimationIterationCount,
      Self::AnimationDirection,
      Self::AnimationFillMode,
      Self::AnimationPlayState,
    ]
    .into_iter()
    .collect()
  }

  /// Blink's high-priority longhands by their `priority` in `css_properties.json5`, the
  /// highest first. Each group applies before the next, and all before the other longhands.
  pub(crate) fn high_priority() -> [PropertyMask; 2] {
    [
      [Self::ColorScheme, Self::Position].into_iter().collect(),
      [
        Self::Color,
        Self::Direction,
        Self::FontFamily,
        Self::FontFeatureSettings,
        Self::FontKerning,
        Self::FontLanguageOverride,
        Self::FontOpticalSizing,
        Self::FontSize,
        Self::FontStretch,
        Self::FontStyle,
        Self::FontSynthesisSmallCaps,
        Self::FontSynthesisStyle,
        Self::FontSynthesisWeight,
        Self::FontVariantCaps,
        Self::FontVariantEastAsian,
        Self::FontVariantLigatures,
        Self::FontVariantNumeric,
        Self::FontVariantPosition,
        Self::FontVariationSettings,
        Self::FontWeight,
      ]
      .into_iter()
      .collect(),
    ]
  }

  /// The property's CSS name, e.g. `-webkit-text-fill-color`.
  pub(crate) fn css_name(self) -> &'static str {
    static NAMES: OnceLock<Box<[Box<str>]>> = OnceLock::new();
    let names = NAMES.get_or_init(|| {
      LonghandId::SNAKE_NAMES
        .iter()
        .map(snake_to_css_name)
        .collect()
    });

    &names[self.index()]
  }

  pub(in crate::style) fn expect_info(self) -> (CssExpectedMessage, &'static [&'static str]) {
    Self::EXPECT_INFO[self.index()]
  }
}

impl ShorthandId {
  pub(in crate::style) fn expect_info(self) -> (CssExpectedMessage, &'static [&'static str]) {
    Self::EXPECT_INFO[self as usize]
  }
}

impl PropertyId {
  pub(crate) fn from_kebab_case(name: &str) -> Self {
    PropertyId::from_name(name, normalize_kebab_property_name)
  }

  /// Resolves a property from a camelCase name.
  pub(crate) fn from_camel_case(name: &str) -> Self {
    PropertyId::from_name(name, normalize_camel_property_name)
  }

  pub(in crate::style) fn parse_declarations<'i>(
    self,
    name: &str,
    input: &mut cssparser::Parser<'i>,
    mode: ParseMode,
  ) -> ParseResult<'i, ParsedDeclarations> {
    match self {
      Self::Ignored => {
        while input.next_including_whitespace_and_comments().is_ok() {}
        Ok(ParsedDeclarations::new())
      }
      Self::Custom => {
        // A custom property keeps its value verbatim, `!` included, so
        // only an exact trailing `!important` is left for the caller.
        let start = input.position();
        let state = input.state();

        while input.next_including_whitespace_and_comments().is_ok() {}

        if important_start(input.slice_from(start)).is_some() {
          input.reset(&state);
          skip_to_bang(input);
        }

        Ok(smallvec![StyleDeclaration::CustomProperty(
          name.to_owned(),
          input.slice_from(start).trim().to_owned(),
        )])
      }
      Self::All => Ok(smallvec![StyleDeclaration::All(
        CssWideKeyword::parse_whole_value(input)?
      )]),
      Self::Longhand(_) | Self::Shorthand(_) => {
        if let Ok(keyword) = input.try_parse(CssWideKeyword::parse_whole_value) {
          return Ok(self.expand_keyword(keyword));
        }

        restrict_to_range(match self {
          Self::Longhand(property) => smallvec![property.parse_value(input, mode)?],
          Self::Shorthand(property) => property.parse_values(input, mode)?,
          _ => ParsedDeclarations::new(),
        })
      }
    }
  }

  /// The declaration that waits for the `var()` in `text`, when there is one.
  pub(in crate::style) fn deferred(self, text: &str) -> Option<ParsedDeclarations> {
    contains_var_references(text).then(|| {
      smallvec![StyleDeclaration::Deferred(DeferredDeclaration {
        property: self,
        specified_value: text.to_owned(),
      })]
    })
  }

  /// The declarations a value written on its own gives, nothing after it.
  pub(crate) fn parse_text(
    self,
    text: &str,
    mode: ParseMode,
  ) -> Result<ParsedDeclarations, RejectedValue> {
    debug_assert!(self != Self::Custom, "a custom property takes any text");

    if self == Self::Ignored {
      return Ok(ParsedDeclarations::new());
    }

    if let Some(deferred) = self.deferred(text) {
      return Ok(deferred);
    }

    Parser::new(text)
      .parse_entirely(|input| self.parse_declarations("", input, mode))
      .map_err(RejectedValue::from)
  }

  /// The declarations a style object's `input` gives.
  pub(crate) fn parse_input(
    self,
    input: &CssInput<'_>,
  ) -> Result<ParsedDeclarations, RejectedValue> {
    match input {
      CssInput::Text(text) => self.parse_text(text, ParseMode::Css),
      CssInput::Number(number) => self.parse_text(&self.number_css(*number), ParseMode::Css),
      CssInput::Bool(_) | CssInput::Nothing | CssInput::Other(_) => Err(RejectedValue::default()),
    }
  }

  /// The CSS text a style object's `number` stands for: the number where the property
  /// takes it, else the number in px.
  ///
  /// Approximate: React writes px after a number for every property outside its
  /// `isUnitlessNumber` list, where this writes it wherever the property rejects the number.
  pub(crate) fn number_css(self, number: f64) -> String {
    let number = number.to_string();

    if matches!(self, Self::Ignored | Self::Custom)
      || self.parse_text(&number, ParseMode::Css).is_ok()
    {
      return number;
    }

    format!("{number}px")
  }

  /// Parse-error "expected ..." text for this property's value type.
  pub(super) fn expected_message(self, token: &str) -> String {
    let (message, valid_tokens) = match self {
      Self::Longhand(property) => property.expect_info(),
      Self::Shorthand(property) => property.expect_info(),
      Self::All => (CssExpectedMessage::OneValue, CssWideKeyword::VALID_TOKENS),
      Self::Ignored | Self::Custom => return String::new(),
    };

    message.build_message(token, merge_enum_values(valid_tokens))
  }

  /// `keyword` set on every longhand this property expands into.
  pub(in crate::style) fn expand_keyword(self, keyword: CssWideKeyword) -> ParsedDeclarations {
    self
      .target_longhands()
      .iter()
      .map(|longhand| StyleDeclaration::CssWideKeyword(longhand, keyword))
      .collect()
  }
}

#[cfg(test)]
mod lookup_tests {
  use super::PropertyId;

  #[test]
  fn all_property_names_resolve_to_their_own_ids() {
    for &property in PropertyId::NAMED {
      let name = property.normalized_name();
      assert_eq!(PropertyId::resolve(name), Some(property), "{name}");
    }
  }
}
