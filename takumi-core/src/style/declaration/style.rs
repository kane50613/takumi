use std::{borrow::Cow, mem::take, str::FromStr};

use crate::diagnostics::Warnings;
use crate::error::StyleDeclarationBlockParseError;

use crate::style::{
  CssInput, CssValueSeed, ParsedDeclarations, PropertyId, RejectedValue, StyleDeclaration,
  StyleDeclarationBlock,
};

/// Defines the style of an element.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Style {
  /// The declaration block for this style.
  pub declarations: StyleDeclarationBlock,
}

impl<'de> serde::Deserialize<'de> for Style {
  fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
  where
    D: serde::Deserializer<'de>,
  {
    let entries = StyleEntries::deserialize(deserializer)?;
    let mut style = entries.into_style(PropertyId::parse_input);

    Warnings::logged(|warnings| warnings.replay(&take(&mut style.declarations.warnings)));
    Ok(style)
  }
}

/// The keys and values of a style object, as written.
pub(crate) struct StyleEntries<'a>(Vec<(Cow<'a, str>, CssInput<'a>)>);

impl StyleEntries<'_> {
  /// The style they declare, holding the warnings of its dropped values, with each value parsed by
  /// `parse`.
  pub(crate) fn into_style(
    self,
    mut parse: impl FnMut(PropertyId, &CssInput<'_>) -> Result<ParsedDeclarations, RejectedValue>,
  ) -> Style {
    let mut style = Style::default();
    let dropped = self
      .0
      .into_iter()
      .filter_map(|(key, value)| style.declarations.push_object_entry(key, value, &mut parse))
      .collect();

    style.declarations.hold_dropped(dropped);
    style
  }

  /// Writes to `identity` the bytes only an object with the same entries in the same order has.
  pub(in crate::style) fn write_identity(&self, identity: &mut Vec<u8>) {
    identity.clear();
    let mut push = |kind: u8, bytes: &[u8]| {
      identity.push(kind);
      identity.extend_from_slice(&bytes.len().to_le_bytes());
      identity.extend_from_slice(bytes);
    };

    for (key, value) in &self.0 {
      push(0, key.as_bytes());
      match value {
        CssInput::Text(text) => push(1, text.as_bytes()),
        CssInput::Number(number) => push(2, &number.to_le_bytes()),
        CssInput::Bool(value) => push(3, &[u8::from(*value)]),
        CssInput::Nothing => push(4, &[]),
        CssInput::Other(name) => push(5, name.as_bytes()),
      }
    }
  }
}

impl<'de> serde::Deserialize<'de> for StyleEntries<'de> {
  fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
  where
    D: serde::Deserializer<'de>,
  {
    deserializer.deserialize_map(StyleEntriesVisitor)
  }
}

struct StyleEntriesVisitor;

impl<'de> serde::de::Visitor<'de> for StyleEntriesVisitor {
  type Value = StyleEntries<'de>;

  fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
    formatter.write_str("a style object")
  }

  fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
  where
    A: serde::de::MapAccess<'de>,
  {
    let mut entries = Vec::with_capacity(map.size_hint().unwrap_or(8).min(64));

    while let Some(key) = map.next_key()? {
      entries.push((key, map.next_value_seed(CssValueSeed)?));
    }
    Ok(StyleEntries(entries))
  }
}

impl From<StyleDeclarationBlock> for Style {
  fn from(declarations: StyleDeclarationBlock) -> Self {
    Self { declarations }
  }
}

impl FromStr for Style {
  type Err = StyleDeclarationBlockParseError;

  fn from_str(input: &str) -> Result<Self, Self::Err> {
    StyleDeclarationBlock::from_str(input).map(Into::into)
  }
}

impl Style {
  pub(in crate::style) fn with_declarations(
    mut self,
    declarations: impl IntoIterator<Item = StyleDeclaration>,
    important: bool,
  ) -> Self {
    for declaration in declarations {
      self.declarations.push(declaration, important);
    }
    self
  }

  /// Returns a new style with one declaration appended in source order.
  pub fn with(self, declaration: StyleDeclaration) -> Self {
    self.with_declarations([declaration], false)
  }

  /// Returns a new style with one `!important` declaration appended in source order.
  pub fn with_important(self, declaration: StyleDeclaration) -> Self {
    self.with_declarations([declaration], true)
  }

  /// Appends another declaration block in source order.
  pub(crate) fn append_block(&mut self, declarations: StyleDeclarationBlock) {
    self.declarations.append(declarations);
  }

  /// Merges a matched block declaration by declaration, and takes its element state.
  #[cfg(feature = "html")]
  pub(crate) fn merge_matched_block(&mut self, declarations: &StyleDeclarationBlock) {
    self
      .declarations
      .extend_element_state(declarations.element_state.iter().map(Box::as_ref));

    for declaration in declarations.iter() {
      self.push(declaration.clone(), false);
    }
  }

  /// Appends one declaration, recording its importance.
  pub fn push(&mut self, declaration: StyleDeclaration, important: bool) {
    self.declarations.push(declaration, important);
  }

  /// Collects resource URLs referenced by this style's declarations.
  pub fn image_urls(&self) -> impl Iterator<Item = &str> {
    self.declarations.image_urls()
  }
}
