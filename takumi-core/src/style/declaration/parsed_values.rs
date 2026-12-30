use std::sync::Arc;

use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use crate::style::{
  CssInput, ParsedDeclarations, PropertyId, RejectedValue, Style, StyleDeclaration, StyleEntries,
};

/// The style objects and CSS values one node tree's styles parsed, reused where its nodes repeat
/// them.
#[derive(Default)]
pub(crate) struct ParsedValues {
  /// By [`StyleEntries::write_identity`].
  styles: FxHashMap<Box<[u8]>, Arc<Style>>,
  /// The identity of the style object being read, in storage each one reuses.
  identity: Vec<u8>,
  texts: FxHashMap<Box<str>, ByProperty>,
  /// By the bits of the number.
  numbers: FxHashMap<u64, ByProperty>,
}

impl ParsedValues {
  /// The style `entries` declare, shared with each node before that wrote the same.
  pub(crate) fn style(&mut self, entries: StyleEntries<'_>) -> Arc<Style> {
    entries.write_identity(&mut self.identity);

    if let Some(style) = self.styles.get(self.identity.as_slice()) {
      return Arc::clone(style);
    }

    let style = Arc::new(entries.into_style(|property, input| self.parse(property, input)));

    self
      .styles
      .insert(self.identity.as_slice().into(), Arc::clone(&style));
    style
  }

  /// `input` parsed as `property`, reused when the tree parsed the same value for it before.
  pub(crate) fn parse(
    &mut self,
    property: PropertyId,
    input: &CssInput<'_>,
  ) -> Result<ParsedDeclarations, RejectedValue> {
    let kept = match input {
      CssInput::Text(text) => find(self.texts.get(text.as_ref()), property),
      CssInput::Number(number) => find(self.numbers.get(&number.to_bits()), property),
      _ => None,
    };

    if let Some(declarations) = kept {
      return Ok(declarations);
    }

    let declarations = property.parse_input(input)?;
    let entry = (property, declarations.as_slice().into());

    match input {
      CssInput::Text(text) => {
        self
          .texts
          .entry(text.as_ref().into())
          .or_default()
          .push(entry);
      }
      CssInput::Number(number) => {
        self
          .numbers
          .entry(number.to_bits())
          .or_default()
          .push(entry);
      }
      _ => {}
    }
    Ok(declarations)
  }
}

/// One value's declarations under each property that parsed it.
type ByProperty = SmallVec<[(PropertyId, Box<[StyleDeclaration]>); 1]>;

fn find(parsed: Option<&ByProperty>, property: PropertyId) -> Option<ParsedDeclarations> {
  parsed?
    .iter()
    .find(|(parsed_as, _)| *parsed_as == property)
    .map(|(_, declarations)| declarations.iter().cloned().collect())
}
