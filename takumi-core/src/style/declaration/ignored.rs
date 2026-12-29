//! The declarations and at-rules the style parser drops, as Chromium DevTools strikes them through
//! in the Styles pane instead of logging them.

use std::{
  fmt,
  sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
  },
};

use cssparser::SourceLocation;
use rustc_hash::FxHashSet;
use serde::{Serialize, Serializer};

use crate::style::{PropertyId, PropertyMask};

/// Why the style parser dropped a declaration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum IgnoredReason {
  /// Takumi does not support the property.
  UnknownProperty,
  /// The property is supported, but its value does not parse.
  InvalidValue,
  /// Takumi does not implement the at-rule, so it drops the rule with its block.
  UnknownAtRule,
}

impl IgnoredReason {
  /// The reason in kebab case, such as `unknown-property`.
  pub fn as_str(self) -> &'static str {
    match self {
      Self::UnknownProperty => "unknown-property",
      Self::InvalidValue => "invalid-value",
      Self::UnknownAtRule => "unknown-at-rule",
    }
  }
}

impl Serialize for IgnoredReason {
  fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(self.as_str())
  }
}

/// Where a dropped declaration was written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum DeclarationOrigin {
  /// An HTML `style` attribute.
  StyleAttribute,
  /// A style sheet, from the `css` option or a `<style>` element.
  StyleSheet,
  /// A node's `style` object.
  StyleObject,
}

impl DeclarationOrigin {
  /// The origin in kebab case, such as `style-attribute`.
  pub fn as_str(self) -> &'static str {
    match self {
      Self::StyleAttribute => "style-attribute",
      Self::StyleSheet => "style-sheet",
      Self::StyleObject => "style-object",
    }
  }
}

impl Serialize for DeclarationOrigin {
  fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(self.as_str())
  }
}

/// A declaration or at-rule the style parser dropped.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[non_exhaustive]
pub struct IgnoredDeclaration {
  /// The property as written, or the at-rule's name with its `@`.
  pub property: String,
  /// The value as written, or the at-rule's prelude.
  pub value: String,
  /// Why it was dropped.
  pub reason: IgnoredReason,
  /// Where it was written.
  pub origin: DeclarationOrigin,
}

impl IgnoredDeclaration {
  pub(crate) fn new(
    property: impl Into<String>,
    value: &str,
    reason: IgnoredReason,
    origin: DeclarationOrigin,
  ) -> Self {
    Self {
      property: property.into(),
      value: value.trim().to_owned(),
      reason,
      origin,
    }
  }

  /// The supported property's declaration a lossy parse dropped as `source`, `None` for a rule.
  pub(crate) fn invalid_value(source: &str, origin: DeclarationOrigin) -> Option<Self> {
    let (property, value) = source.split_once(':')?;
    let property = property.trim();

    if PropertyId::from_kebab_case(property) == PropertyId::Ignored || value.contains('{') {
      return None;
    }

    Some(Self::new(
      property,
      value.trim_end().trim_end_matches(';'),
      IgnoredReason::InvalidValue,
      origin,
    ))
  }

  /// Each of `declarations` once, in order.
  pub(crate) fn unique<'a>(declarations: impl IntoIterator<Item = &'a Self>) -> Vec<Self> {
    let mut seen = FxHashSet::default();

    declarations
      .into_iter()
      .filter(|declaration| seen.insert(*declaration))
      .cloned()
      .collect()
  }
}

impl fmt::Display for IgnoredDeclaration {
  /// The declaration as CSS writes it, such as `filter: blurry(4px)` or `@counter-style thumbs`.
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    match self.reason {
      IgnoredReason::UnknownAtRule if self.value.is_empty() => f.write_str(&self.property),
      IgnoredReason::UnknownAtRule => write!(f, "{} {}", self.property, self.value),
      IgnoredReason::UnknownProperty | IgnoredReason::InvalidValue => {
        write!(f, "{}: {}", self.property, self.value)
      }
    }
  }
}

/// Whether dropping `value` of `name` changes the render: the author gave no fallback among the
/// longhands `set` by the same declaration list, and did not write either for another engine.
pub(crate) fn drop_shows(
  name: &str,
  property: PropertyId,
  value: &str,
  set: &PropertyMask,
) -> bool {
  const ENGINE_PREFIXES: [&str; 4] = ["-webkit-", "-moz-", "-ms-", "-o-"];

  let prefixed = value
    .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
    .any(|word| {
      ENGINE_PREFIXES.iter().any(|prefix| {
        word
          .get(..prefix.len())
          .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
      })
    });

  !name.starts_with('-') && !prefixed && !set.intersects(&property.target_longhands())
}

/// A dropped value's warning, said once, when the declarations around it reach an element.
#[derive(Debug)]
pub(crate) struct HeldWarning {
  message: String,
  said: AtomicBool,
}

impl HeldWarning {
  pub(crate) fn estimated_bytes(&self) -> usize {
    size_of::<Self>() + self.message.capacity()
  }

  pub(crate) fn say(&self) {
    if !self.said.swap(true, Ordering::Relaxed) {
      log::warn!(target: "takumi::style", "{}", self.message);
    }
  }
}

impl PartialEq for HeldWarning {
  fn eq(&self, other: &Self) -> bool {
    self.message == other.message
  }
}

/// The values a declaration list dropped, held until the whole list shows what stands in for them.
#[derive(Default)]
pub(crate) struct DroppedValues(Vec<(IgnoredDeclaration, SourceLocation)>);

impl DroppedValues {
  /// Holds the declaration a lossy parse dropped as `source`, unless it is not a supported
  /// property's.
  pub(crate) fn push(&mut self, source: &str, origin: DeclarationOrigin, location: SourceLocation) {
    if let Some(declaration) = IgnoredDeclaration::invalid_value(source, origin) {
      self.0.push((declaration, location));
    }
  }

  /// Records every value in `ignored`, and gives the warnings of those whose loss shows where the
  /// list's accepted declarations `set` those longhands.
  pub(crate) fn report(
    self,
    set: &PropertyMask,
    ignored: &mut impl Extend<IgnoredDeclaration>,
  ) -> Vec<Arc<HeldWarning>> {
    let mut warnings = Vec::new();

    ignored.extend(self.0.into_iter().map(|(declaration, location)| {
      let property = PropertyId::from_kebab_case(&declaration.property);

      if drop_shows(&declaration.property, property, &declaration.value, set) {
        // A `data:` URL can run to megabytes.
        let shown: String = declaration.to_string().chars().take(80).collect();

        warnings.push(Arc::new(HeldWarning {
          message: format!(
            "ignored `{shown}` at line {}, column {} of its style sheet or `style` attribute, since takumi cannot read the value. Check its spelling.",
            location.line + 1,
            location.column
          ),
          said: AtomicBool::new(false),
        }));
      }

      declaration
    }));

    warnings
  }
}
