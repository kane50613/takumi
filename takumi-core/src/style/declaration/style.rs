use std::{borrow::Cow, str::FromStr};

use crate::diagnostics::Warnings;
use crate::error::StyleDeclarationBlockParseError;

use crate::style::{CssValueSeed, ParsedValues, StyleDeclaration, StyleDeclarationBlock};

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
    deserializer.deserialize_map(StyleVisitor(None, &Warnings::default()))
  }
}

/// A style object in a node tree, its values reused across the tree.
pub(crate) struct StyleSeed<'v>(pub(crate) &'v ParsedValues, pub(crate) &'v Warnings);

impl<'de> serde::de::DeserializeSeed<'de> for StyleSeed<'_> {
  type Value = Style;

  fn deserialize<D>(self, deserializer: D) -> Result<Style, D::Error>
  where
    D: serde::Deserializer<'de>,
  {
    deserializer.deserialize_map(StyleVisitor(Some(self.0), self.1))
  }
}

/// A style object, its values reused when it has a tree's parsed values.
struct StyleVisitor<'v>(Option<&'v ParsedValues>, &'v Warnings);

impl<'de> serde::de::Visitor<'de> for StyleVisitor<'_> {
  type Value = Style;

  fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
    formatter.write_str("a style object")
  }

  fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
  where
    A: serde::de::MapAccess<'de>,
  {
    let mut style = Style::default();

    let mut dropped = Vec::new();

    while let Some(key) = map.next_key::<Cow<'de, str>>()? {
      let css_input = map.next_value_seed(CssValueSeed)?;

      dropped.extend(style.declarations.push_object_entry(key, css_input, self.0));
    }

    style.declarations.warn_of_dropped(self.1, dropped);

    Ok(style)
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
