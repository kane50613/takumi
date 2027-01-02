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

/// Parses a CSS-wide keyword without invoking `cssparser` on ordinary values.
pub(super) fn parse_wide_keyword(value: &str) -> Option<CssWideKeyword> {
  let trimmed = value.trim_ascii();
  if trimmed.eq_ignore_ascii_case("initial") {
    return Some(CssWideKeyword::Initial);
  }
  if (trimmed.len() <= 12
    && matches!(
      trimmed.as_bytes().first(),
      Some(b'i' | b'I' | b'u' | b'U' | b'r' | b'R')
    ))
    || trimmed.contains("/*")
    || trimmed.contains('\\')
  {
    return CssWideKeyword::from_css_str(value).ok();
  }
  None
}

/// Active `@property` rules with sizing-dependence metadata computed once at registration.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct RegistrationSet {
  rules: HashMap<String, PropertyRule>,
  sizing_dependent_initials: HashSet<String>,
  any_inherited_non_universal: bool,
}

impl RegistrationSet {
  pub(crate) fn is_empty(&self) -> bool {
    self.rules.is_empty()
  }

  pub(crate) fn from_rules(mut rules: HashMap<String, PropertyRule>) -> Self {
    let mut sizing_dependent_initials = HashSet::new();
    let mut any_inherited_non_universal = false;

    for rule in rules.values_mut() {
      if rule.syntax == PropertySyntax::Universal {
        continue;
      }
      if rule.inherits {
        any_inherited_non_universal = true;
      }
      let Some(initial) = rule.initial_value.as_deref() else {
        continue;
      };

      if rule.syntax.value_depends_on_sizing(initial) {
        sizing_dependent_initials.insert(rule.name.clone());
      } else if let Some(computed) = rule.syntax.compute(initial, None) {
        rule.initial_value = Some(computed);
      }
    }

    Self {
      rules,
      sizing_dependent_initials,
      any_inherited_non_universal,
    }
  }
}

/// The `@property` rules in force, by name, shared by every element they reach.
pub(crate) type Registrations = Arc<Stamped<RegistrationSet>>;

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
      Self::Specified(text) => parse_wide_keyword(text),
      Self::Substituted(tokens) => tokens.wide_keyword(),
    }
  }
}

enum NextValue<'a> {
  Removed,
  Initial,
  Text(&'a str),
  Owned(CustomPropertyValue),
}

impl NextValue<'_> {
  fn text(&self) -> Cow<'_, str> {
    match self {
      Self::Text(text) => Cow::Borrowed(text),
      Self::Owned(value) => value.text(),
      Self::Removed | Self::Initial => Cow::Borrowed(""),
    }
  }

  fn has_var(&self) -> bool {
    match self {
      Self::Text(text) => contains_var_references(text),
      Self::Owned(value) => value.has_var(),
      Self::Removed | Self::Initial => false,
    }
  }

  fn into_owned(self) -> CustomPropertyValue {
    match self {
      Self::Text(text) => CustomPropertyValue::from(text.to_owned()),
      Self::Owned(value) => value,
      Self::Removed | Self::Initial => CustomPropertyValue::from(String::new()),
    }
  }
}

/// Single owner for writing a custom property value to its target trie, skipping equal writes.
fn store_in(
  inherited: &mut HashTrie<String, Option<CustomPropertyValue>>,
  non_inherited: &mut HashTrie<String, Option<CustomPropertyValue>>,
  element_state: &HashSet<String>,
  reg: Option<&PropertyRule>,
  name: &str,
  next: NextValue<'_>,
) {
  let stops = (!element_state.is_empty() && element_state.contains(name))
    || reg.is_some_and(|rule| !rule.inherits);
  let trie = if stops { non_inherited } else { inherited };
  let initial = reg.and_then(|rule| rule.initial_value.as_deref());
  let target = match next {
    NextValue::Initial => initial.map(NextValue::Text),
    NextValue::Removed => None,
    other => Some(other),
  };
  let unchanged = match (trie.get(name), &target) {
    // Equal shared tokens are found by their pointer, without writing out the text.
    (Some(Some(cur)), Some(NextValue::Owned(next))) => {
      !cur.has_var() && !next.has_var() && cur == next
    }
    (Some(Some(cur)), Some(next)) => !cur.has_var() && !next.has_var() && cur.text() == next.text(),
    (None, Some(next)) => !next.has_var() && initial.is_some_and(|init| init == next.text()),
    (Some(None), None) => true,
    (None, None) => initial.is_none(),
    _ => false,
  };

  if unchanged {
    return;
  }

  match target {
    Some(value) => trie.insert(name, Some(value.into_owned())),
    None if reg.is_some() => trie.insert(name, None),
    None => {
      trie.remove(name);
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

  /// Whether `name` has a specified value.
  pub fn contains(&self, name: &str) -> bool {
    self.value(name).is_some()
  }

  /// Stores `next` for `name` in the trie it belongs to, skipping the write when the effective
  /// value is already equal.
  fn store(&mut self, name: &str, next: NextValue<'_>) {
    let reg = self.registrations.rules.get(name);
    store_in(
      &mut self.inherited,
      &mut self.non_inherited,
      &self.element_state,
      reg,
      name,
      next,
    );
  }

  pub(crate) fn set(&mut self, name: &str, value: impl Into<CustomPropertyValue>) {
    self.store(name, NextValue::Owned(value.into()));
  }

  /// Whether `name`'s value stops at this element instead of reaching its children.
  fn stops_here(&self, name: &str) -> bool {
    (!self.element_state.is_empty() && self.element_state.contains(name))
      || self.registration(name).is_some_and(|rule| !rule.inherits)
  }

  fn values_of(&self, name: &str) -> &HashTrie<String, Option<CustomPropertyValue>> {
    if self.stops_here(name) {
      &self.non_inherited
    } else {
      &self.inherited
    }
  }

  /// Sets `name` as a declaration specifies it. A CSS-wide keyword resolves here, as the cascade
  /// resolves it for a custom property.
  /// <https://drafts.csswg.org/css-variables-1/#defining-variables>
  pub(crate) fn declare(&mut self, name: &str, value: String, parent: Option<&Self>) {
    let _ = self.declare_cascaded(name, &value, parent);
  }

  /// Sets `name` as a declaration specifies it, returning whether `name` still needs `var()`
  /// substitution or syntax / font-cycle resolution.
  pub(crate) fn declare_cascaded(
    &mut self,
    name: &str,
    value: &str,
    parent: Option<&Self>,
  ) -> bool {
    if let Some(keyword) = parse_wide_keyword(value) {
      let next = match keyword {
        CssWideKeyword::Initial => NextValue::Initial,
        _ => match self.keyword_value(name, keyword, parent) {
          Some(val) => NextValue::Owned(val),
          None => NextValue::Removed,
        },
      };
      self.store(name, next);
      return false;
    }

    if contains_var_references(value) {
      self.store(name, NextValue::Text(value));
      return true;
    }

    let reg = self.registrations.rules.get(name);
    let (next, needs_resolve) = match reg {
      None => (NextValue::Text(value), false),
      Some(rule) if rule.syntax == PropertySyntax::Universal => (NextValue::Text(value), false),
      Some(rule) if rule.initial_value.as_deref() == Some(value) => (NextValue::Initial, false),
      Some(rule) if rule.syntax.is_computationally_independent(value) => {
        match rule.syntax.compute(value, None) {
          Some(computed) => (NextValue::Owned(computed.into()), false),
          None => (NextValue::Text(value), true),
        }
      }
      Some(_) => (NextValue::Text(value), true),
    };

    store_in(
      &mut self.inherited,
      &mut self.non_inherited,
      &self.element_state,
      reg,
      name,
      next,
    );
    needs_resolve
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
    self.store(name, NextValue::Removed);
  }

  /// The `@property` rule governing `name`, if one registered it.
  pub(crate) fn registration(&self, name: &str) -> Option<&PropertyRule> {
    self.registrations.rules.get(name)
  }

  /// Whether any `@property` registration is in scope here.
  pub(crate) fn has_registrations(&self) -> bool {
    !self.registrations.rules.is_empty()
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
    if self.non_inherited.is_empty()
      && self.registrations.sizing_dependent_initials.is_empty()
      && (self.inherited.is_empty() || !self.registrations.any_inherited_non_universal)
    {
      return None;
    }

    let mut computed: Option<Self> = None;

    for rule in self
      .registrations
      .rules
      .values()
      .filter(|rule| rule.syntax != PropertySyntax::Universal)
    {
      let value = match self.values_of(&rule.name).get(&rule.name) {
        Some(Some(value)) => value.text(),
        Some(None) => continue,
        None => {
          if !self
            .registrations
            .sizing_dependent_initials
            .contains(&rule.name)
          {
            continue;
          }
          let Some(initial) = rule.initial_value.as_deref() else {
            continue;
          };
          Cow::Borrowed(initial)
        }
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
      let Some(rule) = registrations.rules.get(name) else {
        continue;
      };
      let value = self.value(name);

      // A revert keyword `var()` substituted waits for the cascade to roll it back.
      if value.as_ref().is_some_and(|value| {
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
      let computed = value
        .as_ref()
        .map(CustomPropertyValue::text)
        .and_then(|text| {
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
      self.non_inherited.insert(name, value);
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

#[cfg(test)]
mod fast_path_tests {
  use std::{collections::HashMap, sync::Arc};

  use super::RegistrationSet;
  use crate::{
    context::{BoxStyle, RenderResources},
    layout::{node::Node, tree::Boxes},
    resources::font::Fonts,
    style::{SizingContext, StyleSheet},
    viewport::{ColorScheme, Viewport},
  };

  #[test]
  fn a_registered_initial_value_is_computed_once() {
    let css = r#"@property --n { syntax: "<integer>"; inherits: true; initial-value: 1; }"#;
    let sheet = StyleSheet::parse(css).expect("parses");
    let mut rule = sheet.property_rules[0].clone();
    rule.initial_value = Some("calc(2.6)".to_owned());
    let set = RegistrationSet::from_rules(HashMap::from([(rule.name.clone(), rule)]));

    assert_eq!(set.rules["--n"].initial_value.as_deref(), Some("3"));
  }

  #[test]
  fn store_skips_unchanged_writes_and_keeps_sizing_dependent_initials() {
    let css = r#"
      @property --v-len { syntax: "<length>"; inherits: false; initial-value: 0px; }
      @property --v-vw { syntax: "<length>"; inherits: true; initial-value: 10vw; }
      @property --v-vw-ni { syntax: "<length>"; inherits: false; initial-value: 10vw; }
      @property --v-col { syntax: "<color>"; inherits: false; initial-value: #0000; }
      @property --v-scheme { syntax: "<color>"; inherits: true; initial-value: light-dark(#111, #eee); }
      @property --v-any { syntax: "*"; inherits: false; initial-value: 0; }
      :root { color-scheme: light dark; --inherited-gap: 8px; }
      * { --v-len: 0; --v-col: #0000; --v-any: 0; --inherited-gap: 8px; }
      .inherit-vw { --v-vw-ni: inherit; }
      .override { --v-len: 12px; --v-col: #ff0000; --v-any: 4px; --inherited-gap: 16px; }
      .reset-initial { --v-len: initial; --v-any: initial; }
      .font-cycle { --v-len: 2em; font-size: var(--v-len); }
    "#;
    let fonts = Fonts::default();
    let context = BoxStyle::root(
      RenderResources::builder()
        .fonts(fonts.snapshot())
        .stylesheet(Arc::new(StyleSheet::parse(css).expect("parses")))
        .build(),
      SizingContext::builder()
        .viewport(Viewport::new((400, 200)).with_color_scheme(ColorScheme::Dark))
        .build()
        .with_color_scheme(ColorScheme::Dark),
    );
    let tree = Boxes::from_node(
      &context,
      Node::container([
        Node::container([]).with_class_name("plain"),
        Node::container([]).with_class_name("inherit-vw"),
        Node::container([Node::container([]).with_class_name("child")]).with_class_name("override"),
        Node::container([]).with_class_name("override reset-initial"),
        Node::container([]).with_class_name("font-cycle"),
      ]),
    );
    let children: Vec<_> = tree.root().children().collect();

    let plain = &children[0].context.style.custom_properties;
    assert_eq!(plain.get("--v-len").as_deref(), Some("0px"));
    assert_eq!(plain.get("--v-vw").as_deref(), Some("40px"));
    assert_eq!(plain.get("--v-col").as_deref(), Some("rgba(0, 0, 0, 0)"));
    assert_eq!(
      plain.get("--v-scheme").as_deref(),
      Some("rgb(238, 238, 238)")
    );
    assert_eq!(plain.get("--v-any").as_deref(), Some("0"));
    assert_eq!(plain.get("--inherited-gap").as_deref(), Some("8px"));
    assert!(plain.non_inherited.is_empty());

    let inherit_vw = &children[1].context.style.custom_properties;
    assert_eq!(inherit_vw.get("--v-vw-ni").as_deref(), Some("40px"));

    let overridden = &children[2].context.style.custom_properties;
    assert_eq!(overridden.get("--v-len").as_deref(), Some("12px"));
    assert_eq!(overridden.get("--v-col").as_deref(), Some("rgb(255, 0, 0)"));
    assert_eq!(overridden.get("--v-any").as_deref(), Some("4px"));
    assert_eq!(overridden.get("--inherited-gap").as_deref(), Some("16px"));

    let child = &children[2]
      .children()
      .next()
      .expect("child")
      .context
      .style
      .custom_properties;
    assert_eq!(child.get("--v-len").as_deref(), Some("0px"));
    assert_eq!(child.get("--inherited-gap").as_deref(), Some("8px"));

    let reset = &children[3].context.style.custom_properties;
    assert_eq!(reset.get("--v-len").as_deref(), Some("0px"));
    assert_eq!(reset.get("--v-any").as_deref(), Some("0"));

    // Cycle through `--v-len: 2em` and `font-size: var(--v-len)` invalidates `font-size`.
    assert_eq!(children[4].context.font_size(), 16.0);
  }
}
