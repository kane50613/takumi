use std::cell::RefCell;

use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use super::{ParsedDeclarations, PropertyId, RejectedValue};
use crate::style::CssInput;

/// The CSS values one node tree's styles parsed, reused where its nodes repeat them.
#[derive(Default)]
pub(crate) struct ParsedValues {
  texts: RefCell<FxHashMap<Box<str>, ByProperty>>,
  /// By the bits of the number.
  numbers: RefCell<FxHashMap<u64, ByProperty>>,
}

impl ParsedValues {
  /// `input` parsed as `property`, reused when the tree parsed the same value for it before.
  pub(crate) fn parse(
    &self,
    property: PropertyId,
    input: &CssInput<'_>,
  ) -> Result<ParsedDeclarations, RejectedValue> {
    let kept = match input {
      CssInput::Text(text) => find(self.texts.borrow().get(text.as_ref()), property),
      CssInput::Number(number) => find(self.numbers.borrow().get(&number.to_bits()), property),
      _ => None,
    };

    if let Some(declarations) = kept {
      return Ok(declarations);
    }

    let declarations = property.parse_input(input)?;
    let entry = (property, declarations.clone());

    match input {
      CssInput::Text(text) => {
        let mut texts = self.texts.borrow_mut();

        texts.entry(text.as_ref().into()).or_default().push(entry);
      }
      CssInput::Number(number) => {
        let mut numbers = self.numbers.borrow_mut();

        numbers.entry(number.to_bits()).or_default().push(entry);
      }
      _ => {}
    }
    Ok(declarations)
  }
}

/// One value's declarations under each property that parsed it.
type ByProperty = SmallVec<[(PropertyId, ParsedDeclarations); 1]>;

fn find(parsed: Option<&ByProperty>, property: PropertyId) -> Option<ParsedDeclarations> {
  parsed?
    .iter()
    .find(|(parsed_as, _)| *parsed_as == property)
    .map(|(_, declarations)| declarations.clone())
}
