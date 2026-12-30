//! The custom properties in scope on an element: their specified values and the
//! `@property` rules that govern them.

use std::{
  borrow::Cow,
  collections::{HashMap, HashSet},
  sync::Arc,
};

use super::{hash_trie::HashTrie, variables::TokenSequence};
use crate::style::{
  CssWideKeyword, FromCssStr, PropertySyntax, SizingContext, Stamped, contains_var_references,
  rules::property_rule::PropertyRule,
};

/// The `@property` rules in force, by name, shared by every element they reach.
pub(crate) type Registrations = Arc<Stamped<HashMap<String, PropertyRule>>>;

/// The value of a custom property.
#[derive(Debug, Clone)]
pub(crate) enum CustomPropertyValue {
  /// As declared, perhaps with `var()`.
  Specified(Arc<str>),
  /// With each `var()` substituted.
  Substituted(Arc<TokenSequence>),
}

impl PartialEq for CustomPropertyValue {
  fn eq(&self, other: &Self) -> bool {
    match (self, other) {
      (Self::Substituted(a), Self::Substituted(b)) => Arc::ptr_eq(a, b) || a == b,
      _ => self.text() == other.text(),
    }
  }
}

impl From<String> for CustomPropertyValue {
  fn from(text: String) -> Self {
    Self::Specified(text.into())
  }
}

impl CustomPropertyValue {
  fn text(&self) -> Cow<'_, str> {
    match self {
      Self::Specified(text) => Cow::Borrowed(text),
      Self::Substituted(tokens) => tokens.text(),
    }
  }

  pub(crate) fn into_tokens(self) -> Arc<TokenSequence> {
    match self {
      Self::Specified(text) => Arc::new(TokenSequence::from_text(&text)),
      Self::Substituted(tokens) => tokens,
    }
  }

  pub(crate) fn has_var(&self) -> bool {
    matches!(self, Self::Specified(text) if contains_var_references(text))
  }

  /// The CSS-wide keyword the value is.
  pub(crate) fn wide_keyword(&self) -> Option<CssWideKeyword> {
    match self {
      Self::Specified(text) => CssWideKeyword::from_css_str(text).ok(),
      Self::Substituted(tokens) => tokens.wide_keyword(),
    }
  }
}

/// Blink's `StyleInheritedVariables` and `StyleNonInheritedVariables`, with their registrations.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CustomProperties {
  inherited: HashTrie<String, Option<CustomPropertyValue>>,
  /// Registered properties that do not inherit, and the element state below.
  non_inherited: HashTrie<String, Option<CustomPropertyValue>>,
  registrations: Registrations,
  /// Names a utility engine wrote as this element's own composition state.
  /// Unlike a registration, this does not reach the children.
  element_state: Arc<HashSet<String>>,
}

impl CustomProperties {
  /// The text of `name`'s value.
  pub fn get(&self, name: &str) -> Option<Cow<'_, str>> {
    match self.values_of(name).get(name) {
      Some(value) => value.as_ref().map(CustomPropertyValue::text),
      None => self
        .registration(name)?
        .initial_value
        .as_deref()
        .map(Cow::Borrowed),
    }
  }

  /// The value of `name`, which shares its text.
  pub(crate) fn value(&self, name: &str) -> Option<CustomPropertyValue> {
    match self.values_of(name).get(name) {
      Some(value) => value.clone(),
      None => self
        .registration(name)?
        .initial_value
        .clone()
        .map(CustomPropertyValue::from),
    }
  }

  /// The value this element holds for `name`, not a registered initial value.
  fn own(&self, name: &str) -> Option<&CustomPropertyValue> {
    self.values_of(name).get(name)?.as_ref()
  }

  /// Whether `name` has a specified value.
  pub fn contains(&self, name: &str) -> bool {
    self.value(name).is_some()
  }

  pub(crate) fn set(&mut self, name: &str, value: impl Into<CustomPropertyValue>) {
    self.values_of_mut(name).insert(name, Some(value.into()));
  }

  /// Whether `name`'s value stops at this element instead of reaching its children.
  fn stops_here(&self, name: &str) -> bool {
    self.element_state.contains(name) || self.registration(name).is_some_and(|rule| !rule.inherits)
  }

  fn values_of(&self, name: &str) -> &HashTrie<String, Option<CustomPropertyValue>> {
    if self.stops_here(name) {
      &self.non_inherited
    } else {
      &self.inherited
    }
  }

  fn values_of_mut(&mut self, name: &str) -> &mut HashTrie<String, Option<CustomPropertyValue>> {
    if self.stops_here(name) {
      &mut self.non_inherited
    } else {
      &mut self.inherited
    }
  }

  /// Sets `name` as a declaration specifies it. A CSS-wide keyword resolves here, as the cascade
  /// resolves it for a custom property.
  /// <https://drafts.csswg.org/css-variables-1/#defining-variables>
  pub(crate) fn declare(&mut self, name: &str, value: String, parent: Option<&Self>) {
    let Ok(keyword) = CssWideKeyword::from_css_str(&value) else {
      return self.set(name, value);
    };

    match self.keyword_value(name, keyword, parent) {
      Some(value) => self.set(name, value),
      None => self.remove(name),
    }
  }

  /// The value a CSS-wide `keyword` gives `name`: `inherit` takes `parent`'s value, `initial` the
  /// registered initial value or none, and `unset` either one as the property inherits.
  pub(crate) fn keyword_value(
    &self,
    name: &str,
    keyword: CssWideKeyword,
    parent: Option<&Self>,
  ) -> Option<CustomPropertyValue> {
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
      Some(parent) if inherited => parent.value(name),
      _ => registration
        .and_then(|rule| rule.initial_value.clone())
        .map(CustomPropertyValue::from),
    }
  }

  /// Leaves `name` guaranteed-invalid, a registered one without even its initial value, as Blink's
  /// `SetVariableData` stores none.
  pub(crate) fn remove(&mut self, name: &str) {
    if self.registration(name).is_some() {
      self.values_of_mut(name).insert(name, None);
    } else if self.own(name).is_some() {
      self.values_of_mut(name).remove(name);
    }
  }

  /// The `@property` rule governing `name`, if one registered it.
  pub(crate) fn registration(&self, name: &str) -> Option<&PropertyRule> {
    self.registrations.get(name)
  }

  /// Whether any `@property` registration is in scope here.
  pub(crate) fn has_registrations(&self) -> bool {
    !self.registrations.is_empty()
  }

  /// Whether `registrations` are the ones in scope here.
  pub(crate) fn registers(&self, registrations: &Registrations) -> bool {
    self.registrations == *registrations
  }

  /// Puts `registrations` in scope. A registered property reads the value already here when it
  /// inherits, and its initial value otherwise.
  pub(crate) fn register_in_scope(&mut self, registrations: &Registrations) {
    self.registrations = Arc::clone(registrations);
  }

  /// A copy with each registered value computed against `sizing`, if any changes.
  /// <https://drafts.css-houdini.org/css-properties-values-api-1/#calculation-of-computed-values>
  pub(crate) fn with_computed_values(&self, sizing: &SizingContext) -> Option<Self> {
    let mut computed: Option<Self> = None;

    for rule in self
      .registrations
      .values()
      .filter(|rule| rule.syntax != PropertySyntax::Universal)
    {
      let Some(value) = self.get(&rule.name) else {
        continue;
      };
      let Some(computed_value) = rule.syntax.compute(&value, Some(sizing)) else {
        continue;
      };

      if computed_value != value {
        computed
          .get_or_insert_with(|| self.clone())
          .set(&rule.name, computed_value);
      }
    }
    computed
  }

  /// Computes each `declared` value its registered syntax takes and makes the rest invalid.
  /// <https://drafts.csswg.org/css-variables-1/#invalid-at-computed-value-time>
  pub(crate) fn enforce_syntax<'a>(
    &mut self,
    declared: impl IntoIterator<Item = &'a String>,
    parent: &Self,
  ) {
    let registrations = Arc::clone(&self.registrations);

    for name in declared {
      let Some(rule) = registrations.get(name) else {
        continue;
      };
      let value = self.own(name);

      // A revert keyword `var()` substituted waits for the cascade to roll it back.
      if value.is_some_and(|value| {
        value.has_var() || value.wide_keyword().is_some_and(CssWideKeyword::reverts)
      }) {
        continue;
      }
      // Any value computes to itself.
      if rule.syntax == PropertySyntax::Universal {
        if value.is_none() {
          self.remove(name);
        }
        continue;
      }

      // The computed text, or none where the value is that already.
      let computed = value.map(CustomPropertyValue::text).and_then(|text| {
        let computed = rule.syntax.compute(&text, None)?;

        Some((computed != text).then_some(computed))
      });

      if let Some(changed) = computed {
        if let Some(computed) = changed {
          self.set(name, computed);
        }
        continue;
      }

      match rule
        .inherits
        .then(|| parent.value(name))
        .flatten()
        .or_else(|| rule.initial_value.clone().map(CustomPropertyValue::from))
      {
        Some(value) => self.set(name, value),
        None => self.remove(name),
      }
    }
  }

  /// Records state a utility engine wrote for this element alone, as Tailwind's `@property` does.
  pub(crate) fn register_element_state(&mut self, name: &str) {
    if self.registration(name).is_some() || self.element_state.contains(name) {
      return;
    }

    let inherited = self.inherited.remove(name);

    Arc::make_mut(&mut self.element_state).insert(name.to_owned());
    if let Some(value) = inherited {
      self.values_of_mut(name).insert(name, value);
    }
  }

  /// The properties a child starts from: the values that inherit, shared, and none of the ones
  /// that stop here.
  pub(crate) fn inherited(&self) -> Self {
    Self {
      inherited: self.inherited.clone(),
      non_inherited: Default::default(),
      registrations: self.registrations.clone(),
      element_state: Default::default(),
    }
  }
}
