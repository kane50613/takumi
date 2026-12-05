//! The custom properties in scope on an element: their specified values and the
//! `@property` rules that govern them.

use std::sync::Arc;

use rustc_hash::{FxHashMap, FxHashSet};

use super::hash_trie::HashTrie;
use crate::style::{
  CssWideKeyword, FromCssStr, PropertySyntax, SizingContext, contains_var_references,
  selector::PropertyRule,
};

/// The `@property` rules in force, by name, shared by every element they reach.
pub(crate) type Registrations = Arc<FxHashMap<String, PropertyRule>>;

/// Blink's `StyleInheritedVariables` and `StyleNonInheritedVariables`, with their registrations.
#[derive(Debug, Clone, Default)]
pub struct CustomProperties {
  inherited: HashTrie<String, Option<String>>,
  /// Registered properties that do not inherit, and the element state below.
  non_inherited: HashTrie<String, Option<String>>,
  registrations: Option<Registrations>,
  /// Names a utility engine wrote as this element's own composition state.
  /// Unlike a registration, this does not reach the children.
  element_state: Option<Arc<FxHashSet<String>>>,
}

impl PartialEq for CustomProperties {
  fn eq(&self, other: &Self) -> bool {
    let regs_eq = match (&self.registrations, &other.registrations) {
      (None, None) => true,
      (Some(a), Some(b)) => Arc::ptr_eq(a, b) || *a == *b,
      (Some(a), None) | (None, Some(a)) => a.is_empty(),
    };
    let state_eq = match (&self.element_state, &other.element_state) {
      (None, None) => true,
      (Some(a), Some(b)) => Arc::ptr_eq(a, b) || *a == *b,
      (Some(a), None) | (None, Some(a)) => a.is_empty(),
    };

    self.inherited == other.inherited
      && self.non_inherited == other.non_inherited
      && regs_eq
      && state_eq
  }
}

impl CustomProperties {
  /// The specified value of `name`, before `var()` substitution.
  pub fn get(&self, name: &str) -> Option<&str> {
    match self.values_of(name).get(name) {
      Some(value) => value.as_deref(),
      None => self.registration(name)?.initial_value.as_deref(),
    }
  }

  /// The value this element holds for `name`, not a registered initial value.
  fn own(&self, name: &str) -> Option<&str> {
    self.values_of(name).get(name)?.as_deref()
  }

  /// Whether `name` has a specified value.
  pub fn contains(&self, name: &str) -> bool {
    self.get(name).is_some()
  }

  pub(crate) fn set(&mut self, name: String, value: String) {
    self.values_of_mut(&name).insert(name, Some(value));
  }

  /// Whether `name`'s value stops at this element instead of reaching its children.
  fn stops_here(&self, name: &str) -> bool {
    self
      .element_state
      .as_ref()
      .is_some_and(|state| state.contains(name))
      || self.registration(name).is_some_and(|rule| !rule.inherits)
  }

  fn values_of(&self, name: &str) -> &HashTrie<String, Option<String>> {
    if self.stops_here(name) {
      &self.non_inherited
    } else {
      &self.inherited
    }
  }

  fn values_of_mut(&mut self, name: &str) -> &mut HashTrie<String, Option<String>> {
    if self.stops_here(name) {
      &mut self.non_inherited
    } else {
      &mut self.inherited
    }
  }

  /// Sets `name` as a declaration specifies it. A CSS-wide keyword resolves here, as the cascade
  /// resolves it for a custom property.
  /// <https://drafts.csswg.org/css-variables-1/#defining-variables>
  pub(crate) fn declare(&mut self, name: String, value: String, parent: Option<&Self>) {
    let Ok(keyword) = CssWideKeyword::from_css_str(&value) else {
      return self.set(name, value);
    };

    match self.keyword_value(&name, keyword, parent) {
      Some(value) => self.set(name, value),
      None => self.remove(&name),
    }
  }

  /// The value a CSS-wide `keyword` gives `name`: `inherit` takes `parent`'s value, `initial` the
  /// registered initial value or none, and `unset` either one as the property inherits.
  pub(crate) fn keyword_value(
    &self,
    name: &str,
    keyword: CssWideKeyword,
    parent: Option<&Self>,
  ) -> Option<String> {
    let registration = self.registration(name);
    let inherits = registration.is_none_or(|rule| rule.inherits);
    let inherited = match keyword {
      CssWideKeyword::Inherit => true,
      CssWideKeyword::Unset
      | CssWideKeyword::Revert
      | CssWideKeyword::RevertLayer
      | CssWideKeyword::RevertRule => inherits,
      CssWideKeyword::Initial => false,
    };

    match parent {
      Some(parent) if inherited => parent.get(name).map(str::to_owned),
      _ => registration.and_then(|rule| rule.initial_value.clone()),
    }
  }

  /// Leaves `name` guaranteed-invalid, a registered one without even its initial value, as Blink's
  /// `SetVariableData` stores none.
  pub(crate) fn remove(&mut self, name: &str) {
    if self.registration(name).is_some() {
      self.values_of_mut(name).insert(name.to_owned(), None);
    } else if self.own(name).is_some() {
      self.values_of_mut(name).remove(name);
    }
  }

  /// The `@property` rule governing `name`, if one registered it.
  pub(crate) fn registration(&self, name: &str) -> Option<&PropertyRule> {
    self.registrations.as_ref()?.get(name)
  }

  /// Whether any `@property` registration is in scope here.
  pub(crate) fn has_registrations(&self) -> bool {
    self.registrations.as_ref().is_some_and(|r| !r.is_empty())
  }

  /// Whether `registrations` are the ones in scope here.
  pub(crate) fn registers(&self, registrations: &Registrations) -> bool {
    match &self.registrations {
      Some(existing) => Arc::ptr_eq(existing, registrations) || *existing == *registrations,
      None => registrations.is_empty(),
    }
  }

  /// Puts `registrations` in scope. A registered property reads the value already here when it
  /// inherits, and its initial value otherwise.
  pub(crate) fn register_in_scope(&mut self, registrations: &Registrations) {
    self.registrations = (!registrations.is_empty()).then(|| Arc::clone(registrations));
  }

  /// A copy with each registered value computed against `sizing`, if any changes.
  /// <https://drafts.css-houdini.org/css-properties-values-api-1/#calculation-of-computed-values>
  pub(crate) fn with_computed_values(&self, sizing: &SizingContext) -> Option<Self> {
    if self.inherited.is_empty() && self.non_inherited.is_empty() {
      return None;
    }
    let registrations = self.registrations.as_ref()?;
    let mut computed: Option<Self> = None;

    // Registered `initial-value`s are already validated as computationally independent and
    // normalized at `@property` parse time, so only explicitly stored entries can change with
    // `sizing`.
    for (name, value) in self.inherited.iter().chain(self.non_inherited.iter()) {
      let Some(value) = value.as_deref() else {
        continue;
      };
      let Some(rule) = registrations.get(name) else {
        continue;
      };
      if rule.syntax == PropertySyntax::Universal {
        continue;
      }
      let Some(computed_value) = rule.syntax.compute(value, Some(sizing)) else {
        continue;
      };

      if computed_value != value {
        computed
          .get_or_insert_with(|| self.clone())
          .set(rule.name.clone(), computed_value);
      }
    }
    computed
  }

  /// Computes each `declared` value its registered syntax takes and makes the rest invalid.
  /// <https://drafts.csswg.org/css-variables-1/#invalid-at-computed-value-time>
  pub(crate) fn enforce_syntax(&mut self, declared: &[String], parent: &Self) {
    let Some(registrations) = self.registrations.as_ref().map(Arc::clone) else {
      return;
    };

    for name in declared {
      let Some(rule) = registrations.get(name) else {
        continue;
      };
      let value = self.own(name);

      // A revert keyword `var()` substituted waits for the cascade to roll it back.
      if value.is_some_and(|value| {
        contains_var_references(value)
          || CssWideKeyword::from_css_str(value).is_ok_and(CssWideKeyword::reverts)
      }) {
        continue;
      }
      if rule.syntax == PropertySyntax::Universal {
        if value.is_none() {
          self.remove(name);
        }
        continue;
      }
      if let Some(computed) = value.and_then(|value| rule.syntax.compute(value, None)) {
        if Some(computed.as_str()) != value {
          self.set(name.clone(), computed);
        }
        continue;
      }

      match rule
        .inherits
        .then(|| parent.get(name))
        .flatten()
        .or(rule.initial_value.as_deref())
      {
        Some(value) => self.set(name.clone(), value.to_owned()),
        None => self.remove(name),
      }
    }
  }

  /// Records state a utility engine wrote for this element alone, as Tailwind's `@property` does.
  pub(crate) fn register_element_state(&mut self, name: &str) {
    if self.registration(name).is_some()
      || self
        .element_state
        .as_ref()
        .is_some_and(|state| state.contains(name))
    {
      return;
    }

    let inherited = self.inherited.remove(name);

    Arc::make_mut(
      self
        .element_state
        .get_or_insert_with(|| Arc::new(FxHashSet::default())),
    )
    .insert(name.to_owned());
    if let Some(value) = inherited {
      self.values_of_mut(name).insert(name.to_owned(), value);
    }
  }

  /// The properties a child starts from: the values that inherit, shared, and none of the ones
  /// that stop here.
  pub(crate) fn inherited(&self) -> Self {
    Self {
      inherited: self.inherited.clone(),
      non_inherited: Default::default(),
      registrations: self.registrations.clone(),
      element_state: None,
    }
  }
}
