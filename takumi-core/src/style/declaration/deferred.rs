use std::{fmt, sync::Arc};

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
      Self::VarRef(var_ref) => Some(&var_ref.deferred),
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
  pub(crate) fn substituted(self, custom_properties: &CustomProperties) -> ParsedDeclarations {
    match self {
      Self::Deferred(deferred) => deferred
        .substituted(custom_properties)
        .unwrap_or_else(|| deferred.property.expand_keyword(CssWideKeyword::Unset)),
      Self::VarRef(var_ref) => {
        if custom_properties.contains(var_ref.name.as_ref())
          && let Some(declarations) = var_ref.deferred.substituted(custom_properties)
        {
          return declarations;
        }
        var_ref
          .fallback
          .map(|fallback| fallback.substituted(custom_properties))
          .unwrap_or_default()
      }
      Self::All(keyword) => PropertyId::All.expand_keyword(keyword),
      declaration => smallvec![declaration],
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

/// A utility value read from a custom property, with the built-in scale as its
/// fallback. Tailwind compiles `bg-red-500` to `var(--color-red-500)`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TwVarRef {
  pub(crate) name: Arc<str>,
  pub(crate) deferred: DeferredDeclaration,
  pub(crate) fallback: Option<Box<StyleDeclaration>>,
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
