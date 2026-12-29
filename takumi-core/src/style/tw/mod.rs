mod rule;
mod table;
mod utility;
mod value;
mod variant;

use std::{
  borrow::Cow,
  convert::Infallible,
  str::FromStr,
  sync::{Arc, LazyLock, OnceLock},
};

pub(crate) use rule::{TwRule, TwSelector};
use serde::{Deserialize, Deserializer, de::Error as DeError};
pub(crate) use variant::{Breakpoint, BreakpointOverrides, waits_for_interaction};
use xxhash_rust::xxh3::xxh3_64;

use crate::{
  resources::cache::{Allocation, KindStore, Weighed},
  sort_key::sort_by,
  style::*,
  viewport::Viewport,
};

/// The `@keyframes` of Tailwind's default theme.
pub(crate) static THEME_KEYFRAMES: LazyLock<StyleSheet> =
  LazyLock::new(|| StyleSheet::parse_loosy(include_str!("keyframes.css")));

/// Expands an `@apply` list into declarations, `None` for an unknown token or a variant.
pub(crate) fn expand_apply(source: &str) -> Option<StyleDeclarationBlock> {
  let rules = source
    .split_whitespace()
    .map(|class| Some(TwRule::parse(class)).filter(|rules| !rules.is_empty()))
    .collect::<Option<Vec<_>>>()?
    .into_iter()
    .flatten()
    .collect::<Vec<_>>();

  if rules.iter().any(|rule| {
    !rule.breakpoint.is_empty()
      || !rule.container.is_empty()
      || !rule.media.is_empty()
      || rule.selector != TwSelector::Class(None)
      || rule.pseudo_element.is_some()
  }) {
    return None;
  }

  Some(cascaded_block(&rules))
}

/// `rules` in the order the cascade applies them: the normal ones, then the `!important` ones,
/// each in Tailwind's sort.
fn cascade_order<'r>(rules: impl IntoIterator<Item = &'r TwRule>) -> Vec<&'r TwRule> {
  let mut rules: Vec<&TwRule> = rules.into_iter().collect();

  sort_by(&mut rules, |left, right| {
    (left.important, &left.order).cmp(&(right.important, &right.order))
  });
  rules
}

/// The declarations of `rules`, in the order the cascade applies them.
fn cascaded_block<'r>(rules: impl IntoIterator<Item = &'r TwRule>) -> StyleDeclarationBlock {
  let mut block = StyleDeclarationBlock::default();

  for rule in cascade_order(rules) {
    block.extend_element_state(rule.declarations.element_state.iter().map(Box::as_ref));
    for declaration in rule.declarations.iter() {
      let declaration = match declaration {
        // In one block, what `revert-rule` rolls back to is the declaration before it.
        StyleDeclaration::CustomProperty(name, value) if value.contains("revert-rule") => {
          let earlier = block.iter().rev().find_map(|earlier| match earlier {
            StyleDeclaration::CustomProperty(other, value) if other == name => Some(value),
            _ => None,
          });
          let value = match earlier {
            Some(earlier) => value.replace("revert-rule", earlier),
            None => value.clone(),
          };

          StyleDeclaration::CustomProperty(name.clone(), value)
        }
        declaration => declaration.clone(),
      };

      block.push(declaration, rule.important);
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
  source: Arc<str>,
  rules: Rules,
}

impl CompiledClasses {
  /// Whether it is a list of several, whose rules the entries of its classes hold.
  fn is_shared(&self) -> bool {
    self.source.contains(char::is_whitespace)
  }

  fn estimated_bytes(&self) -> usize {
    let owned: &[Arc<TwRule>] = if self.is_shared() { &[] } else { &self.rules };

    self.source.len()
      + size_of_val(self.rules.as_ref())
      + self.rules.allocated_bytes()
      + owned
        .iter()
        .map(|rule| {
          size_of::<TwRule>()
            + rule.declarations.heap_bytes()
            + rule.breakpoint.allocated_bytes()
            + rule.container.allocated_bytes()
            + rule.media.allocated_bytes()
        })
        .sum::<usize>()
  }
}

impl TailwindCache {
  /// The rules `source` compiles to, compiled once across the renders that send it. Each of its
  /// classes is kept as a list of one, which the lists that share it read.
  pub(crate) fn compile(&self, source: &Arc<str>) -> Rules {
    let compiled = self
      .get_or_insert_with(xxh3_64(source.as_bytes()), || {
        let rules = if source.contains(char::is_whitespace) {
          source
            .split_whitespace()
            .flat_map(|class| Vec::clone(&self.compile(&class.into())))
            .collect()
        } else {
          compile(source)
        };
        let compiled = CompiledClasses {
          source: Arc::clone(source),
          rules: Arc::new(rules),
        };
        let bytes = compiled.estimated_bytes();

        Ok::<_, Infallible>(Weighed::new(compiled, bytes))
      })
      .unwrap_or_else(|never| match never {});

    if compiled.source == *source {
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
    .flat_map(|class| {
      let rules = TwRule::parse(class);

      if rules.is_empty() {
        log::debug!(target: "takumi::style", "`{class}` is not a utility takumi knows");
      }

      rules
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
  /// The class list as written.
  pub(crate) fn source(&self) -> &Arc<str> {
    &self.source
  }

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
    breakpoints: &BreakpointOverrides,
  ) -> impl Iterator<Item = &str> {
    self
      .rules(None)
      .iter()
      .filter(|rule| rule.is_active(viewport, breakpoints))
      .flat_map(|rule| rule.declarations.image_urls())
      .collect::<Vec<_>>()
      .into_iter()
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

#[cfg(test)]
#[allow(clippy::panic, clippy::unwrap_used)]
mod tests;
