mod builder;
/// The `--color-*` style prefixes a utility reads its value from.
mod namespace;
/// Parsers for Tailwind utility-class suffixes.
mod parser;
mod property_order;
mod rule;
mod utility;
mod variant;

use std::{
  borrow::Cow,
  convert::Infallible,
  str::FromStr,
  sync::{Arc, OnceLock},
};

pub(crate) use namespace::Namespace;
pub(crate) use rule::TwRule;
use serde::{Deserialize, Deserializer, de::Error as DeError};
pub(crate) use variant::{Breakpoint, ThemeWidth, ThemeWidths};
use xxhash_rust::xxh3::xxh3_64;

use crate::{
  resources::cache::{ENTRY_OVERHEAD, KindStore, Weighed},
  sort_key::sort_by,
  style::*,
  viewport::Viewport,
};

/// Tailwind v4 `--spacing` (rem per unit). Prefer [`Length::from_spacing`].
pub(crate) const TW_VAR_SPACING: f32 = 0.25;

/// Expands an `@apply` list into declarations, `None` for an unknown token or a variant.
pub(crate) fn expand_apply(source: &str) -> Option<StyleDeclarationBlock> {
  let rules = source
    .split_whitespace()
    .map(TwRule::parse)
    .collect::<Option<Vec<_>>>()?;

  if rules.iter().any(|rule| {
    !rule.breakpoint.is_empty()
      || !rule.container.is_empty()
      || !rule.media.is_empty()
      || rule.condition.is_some()
      || rule.pseudo_element.is_some()
  }) {
    return None;
  }

  Some(cascaded_block(&rules, &ThemeWidths::default()))
}

/// `rules` in the order the cascade applies them: the normal ones, then the `!important` ones,
/// each in Tailwind's sort with `theme`'s widths.
fn cascade_order<'r>(
  rules: impl IntoIterator<Item = &'r TwRule>,
  theme: &ThemeWidths,
) -> Vec<&'r TwRule> {
  let mut rules: Vec<_> = rules
    .into_iter()
    .map(|rule| ((rule.important, rule.order(theme)), rule))
    .collect();

  sort_by(&mut rules, |(left, _), (right, _)| left.cmp(right));
  rules.into_iter().map(|(_, rule)| rule).collect()
}

/// The declarations of `rules`, in the order the cascade applies them.
fn cascaded_block<'r>(
  rules: impl IntoIterator<Item = &'r TwRule>,
  theme: &ThemeWidths,
) -> StyleDeclarationBlock {
  let mut block = StyleDeclarationBlock::default();

  for rule in cascade_order(rules, theme) {
    block.extend_element_state(rule.declarations.element_state.iter().map(Box::as_ref));
    for declaration in rule.declarations.iter() {
      block.push(declaration.clone(), rule.important);
    }
  }

  block
}

/// The classes of a `tw` attribute, compiled to rules the first time a render reads them.
#[derive(Debug, Clone)]
pub struct TailwindValues {
  source: Arc<str>,
  compiled: OnceLock<Rules>,
}

/// The rules a class list compiles to, in the order they were written.
type Rules = Arc<Vec<Arc<TwRule>>>;

/// The rules a [`Cache`](crate::Cache) keeps, by the class list they compile from.
pub(crate) type TailwindCache = KindStore<CompiledClasses>;

#[derive(Clone)]
pub(crate) struct CompiledClasses {
  /// The class list, which a lookup by its hash compares.
  source: Box<str>,
  rules: Rules,
}

impl TailwindCache {
  /// The rules `source` compiles to, compiled once across the renders that send it.
  pub(crate) fn compile(&self, source: &str) -> Rules {
    let compiled = self
      .get_or_insert_with(xxh3_64(source.as_bytes()), || {
        let rules = compile(source);
        // Counts the compiled rules, not the heap their declarations own.
        let bytes = source.len()
          + rules.capacity() * size_of::<Arc<TwRule>>()
          + rules.len() * size_of::<TwRule>()
          + ENTRY_OVERHEAD;

        Ok::<_, Infallible>(Weighed::new(
          CompiledClasses {
            source: source.into(),
            rules: Arc::new(rules),
          },
          bytes,
        ))
      })
      .unwrap_or_else(|never| match never {});

    if *compiled.source == *source {
      compiled.rules
    } else {
      Arc::new(compile(source))
    }
  }
}

/// The rules of the classes in `source` takumi knows, in the order they were written.
fn compile(source: &str) -> Vec<Arc<TwRule>> {
  source
    .split_whitespace()
    .filter_map(|class| {
      let rule = TwRule::parse(class);

      if rule.is_none() {
        log::debug!(target: "takumi::style", "`{class}` is not a utility takumi knows");
      }

      rule
    })
    .map(Arc::new)
    .collect()
}

impl FromStr for TailwindValues {
  type Err = String;

  fn from_str(source: &str) -> Result<Self, Self::Err> {
    Ok(Self {
      source: source.into(),
      compiled: OnceLock::new(),
    })
  }
}

impl PartialEq for TailwindValues {
  fn eq(&self, other: &Self) -> bool {
    self.source == other.source || self.rules(None) == other.rules(None)
  }
}

impl TailwindValues {
  /// The utilities' rules, in the order they were written, compiled the first time through
  /// `cache`, or in place without one.
  pub(crate) fn rules(&self, cache: Option<&TailwindCache>) -> &[Arc<TwRule>] {
    self.compiled.get_or_init(|| match cache {
      Some(cache) => cache.compile(&self.source),
      None => Arc::new(compile(&self.source)),
    })
  }

  /// Collects resource URLs referenced by active Tailwind utilities for the given viewport.
  pub(crate) fn image_urls(
    &self,
    viewport: Viewport,
    theme: &ThemeWidths,
  ) -> impl Iterator<Item = &str> {
    self
      .rules(None)
      .iter()
      .filter(|rule| rule.is_active(viewport, theme))
      .flat_map(|rule| rule.declarations.image_urls())
      .collect::<Vec<_>>()
      .into_iter()
  }

  /// The declarations of the utilities active at the viewport, in the order the cascade applies
  /// them.
  #[cfg(test)]
  pub(crate) fn into_declaration_block(
    self,
    viewport: Viewport,
    theme: &ThemeWidths,
  ) -> StyleDeclarationBlock {
    cascaded_block(
      self
        .rules(None)
        .iter()
        .map(Arc::as_ref)
        .filter(|rule| rule.is_active(viewport, theme)),
      theme,
    )
  }
}

impl<'de> Deserialize<'de> for TailwindValues {
  fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
  where
    D: Deserializer<'de>,
  {
    let string = String::deserialize(deserializer)?;

    TailwindValues::from_str(&string).map_err(D::Error::custom)
  }
}

/// The percentage a `/50` colour modifier spells, within `0..=100`.
pub(crate) fn parse_opacity_modifier(modifier: &str) -> Option<f32> {
  modifier
    .parse::<f32>()
    .ok()
    .filter(|percentage| (0.0..=100.0).contains(percentage))
}

/// `color` mixed with transparent the way Tailwind's opacity modifier compiles.
pub(crate) fn with_opacity(color: &str, percentage: f32) -> String {
  format!("color-mix(in oklab, {color} {percentage}%, transparent)")
}

pub(crate) fn extract_arbitrary_value(suffix: &str) -> Option<Cow<'_, str>> {
  let value = suffix.strip_prefix('[')?.strip_suffix(']')?;
  Some(decode_arbitrary_value(value))
}

enum FnKind {
  Url,
  VarTheme,
  Other,
}

impl FnKind {
  fn from_name(name: &str) -> FnKind {
    if name == "url" || name.ends_with("_url") {
      FnKind::Url
    } else if matches!(name, "var" | "theme") || name.ends_with("_var") || name.ends_with("_theme")
    {
      FnKind::VarTheme
    } else {
      FnKind::Other
    }
  }
}

fn is_ident_byte(byte: u8) -> bool {
  byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'
}

/// Whether `token` is a non-empty run of identifier bytes.
pub(crate) fn is_ident(token: &str) -> bool {
  !token.is_empty() && token.bytes().all(is_ident_byte)
}

/// Tailwind's `decodeArbitraryValue`.
fn decode_arbitrary_value(value: &str) -> Cow<'_, str> {
  if !value.contains('_') {
    return Cow::Borrowed(value);
  }

  let bytes = value.as_bytes();
  let mut out = String::with_capacity(value.len());
  let mut stack: Vec<(FnKind, bool)> = Vec::new();
  let mut quote: Option<u8> = None;
  let mut ident_start = 0;
  let mut index = 0;
  while index < bytes.len() {
    let byte = bytes[index];
    if byte == b'\\' && bytes.get(index + 1) == Some(&b'_') {
      out.push('_');
      index += 2;
      ident_start = index;
    } else if byte == b'_' {
      let preserved = stack.iter().any(|(kind, _)| matches!(kind, FnKind::Url))
        || matches!(stack.last(), Some((FnKind::VarTheme, true)));
      out.push(if preserved { '_' } else { ' ' });
      index += 1;
    } else if byte == b'\\' {
      // Tailwind's parser pairs `\` with the next character, while its underscore pass still
      // reads a `\_` that starts on the escaped character.
      out.push('\\');
      index += 1;
      if bytes.get(index) == Some(&b'\\') && bytes.get(index + 1) == Some(&b'_') {
        out.push('_');
        index += 2;
      } else if let Some(escaped) = value[index..].chars().next() {
        out.push(escaped);
        index += escaped.len_utf8();
      }
      ident_start = index;
    } else if let Some(open) = quote {
      let end = value.ceil_char_boundary(index + 1);
      out.push_str(&value[index..end]);
      if byte == open {
        quote = None;
        ident_start = end;
      }
      index = end;
    } else if byte == b'\'' || byte == b'"' {
      quote = Some(byte);
      out.push(byte as char);
      index += 1;
    } else if byte == b'(' {
      stack.push((FnKind::from_name(&value[ident_start..index]), true));
      out.push('(');
      index += 1;
      ident_start = index;
    } else if byte == b')' {
      stack.pop();
      out.push(')');
      index += 1;
      ident_start = index;
    } else if byte == b',' {
      if let Some((_, first_arg)) = stack.last_mut() {
        *first_arg = false;
      }
      out.push(',');
      index += 1;
      ident_start = index;
    } else if is_ident_byte(byte) {
      out.push(byte as char);
      index += 1;
    } else {
      let char_len = value[index..].chars().next().map_or(1, char::len_utf8);
      out.push_str(&value[index..index + char_len]);
      index += char_len;
      ident_start = index;
    }
  }
  Cow::Owned(out)
}

/// A trait for parsing tailwind properties.
pub(crate) trait TailwindPropertyParser: Sized + for<'i> FromCss<'i> {
  /// Parse a tailwind property from a token. Defaults to the type's `FromCss`
  /// parser; override for keywords Tailwind spells differently from CSS.
  fn parse_tw(token: &str) -> Option<Self> {
    Self::from_css_str(token).ok()
  }

  /// The variable namespaces this value type reads, in order.
  const NAMESPACES: &'static [Namespace] = &[];

  /// Parse a tailwind property from a token, with support for arbitrary values.
  fn parse_tw_with_arbitrary(token: &str) -> Option<Self> {
    if let Some(value) = extract_arbitrary_value(token) {
      return Self::from_css_str(&value).ok();
    }

    Self::parse_tw(token)
  }
}

#[cfg(test)]
#[allow(clippy::panic, clippy::unwrap_used)]
mod tests;
