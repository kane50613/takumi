use std::fmt;

use smallvec::smallvec;

use crate::style::{
  CssWideKeyword, CustomProperties, ParseMode, ParsedDeclarations, PropertyId, StyleDeclaration,
  ToCss, resolve_var_references,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DeferredDeclaration {
  pub(crate) property: PropertyId,
  pub(crate) specified_value: String,
}

impl StyleDeclaration {
  /// The declaration that waits for `var()` to substitute, when this is one.
  pub(in crate::style) fn deferred(&self) -> Option<&DeferredDeclaration> {
    match self {
      Self::Deferred(deferred) => Some(deferred),
      Self::VarRef(themed) => Some(&themed.deferred),
      _ => None,
    }
  }

  /// Whether [`Self::substituted`] may turn it into other declarations.
  pub(in crate::style) fn stands_for_others(&self) -> bool {
    matches!(self, Self::Deferred(_) | Self::VarRef(_) | Self::All(_))
  }

  /// The declarations it stands for once `var()` substitutes into it: a pending substitution its
  /// value, or `unset` on each longhand when it is invalid at computed-value time, and a utility
  /// reference its value, its fallback, or nothing. `all` stands for every longhand it sets.
  pub(crate) fn substituted(&self, custom_properties: &CustomProperties) -> ParsedDeclarations {
    match self {
      Self::Deferred(deferred) => deferred
        .substituted(custom_properties)
        .unwrap_or_else(|| deferred.property.expand_keyword(CssWideKeyword::Unset)),
      Self::VarRef(themed) => {
        if themed
          .variables
          .iter()
          .any(|variable| custom_properties.contains(variable))
          && let Some(declarations) = themed.deferred.substituted(custom_properties)
        {
          return declarations;
        }
        themed.default.iter().flatten().cloned().collect()
      }
      Self::All(keyword) => PropertyId::All.expand_keyword(*keyword),
      declaration => smallvec![declaration.clone()],
    }
  }
}

impl DeferredDeclaration {
  /// The declarations its value parses to once `var()` substitutes into it, or `None` when it is
  /// invalid at computed-value time.
  pub(crate) fn substituted(
    &self,
    custom_properties: &CustomProperties,
  ) -> Option<ParsedDeclarations> {
    let resolved_value = resolve_var_references(&self.specified_value, custom_properties)?;

    // A presentation attribute's substituted value parses as CSS text too, as WPT
    // svg/styling/css-var-on-length-attributes-02.svg expects.
    self
      .property
      .parse_text(&resolved_value, ParseMode::Css)
      .ok()
      .map(|declarations| match declarations.as_slice() {
        [StyleDeclaration::All(keyword)] => PropertyId::All.expand_keyword(*keyword),
        _ => declarations,
      })
  }
}

/// A Tailwind declaration that reads theme variables, `padding: calc(var(--spacing) * 4)`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TwVarRef {
  /// The theme variables it reads.
  pub(crate) variables: Box<[Box<str>]>,
  pub(crate) deferred: DeferredDeclaration,
  /// What it gives where none of them is defined, or `None` for a value only the document defines.
  pub(crate) default: Option<Vec<StyleDeclaration>>,
}

impl TwVarRef {
  /// What one keeps on the heap, itself included.
  pub(crate) fn heap_bytes(&self) -> usize {
    let names = self
      .variables
      .iter()
      .map(|name| size_of_val(name) + name.len())
      .sum::<usize>();
    let default = self.default.as_ref().map_or(0, |default| {
      default.capacity() * size_of::<StyleDeclaration>()
    });

    size_of::<Self>() + names + default + self.deferred.specified_value.capacity()
  }
}

impl ToCss for DeferredDeclaration {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    let name = match self.property {
      PropertyId::Longhand(id) => id.css_name(),
      PropertyId::Shorthand(id) => id.css_name(),
      PropertyId::All => "all",
      _ => return Ok(()),
    };

    write!(dest, "{}: {};", name, self.specified_value)
  }
}
