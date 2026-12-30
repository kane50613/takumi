use std::{fmt, fmt::Write, ops::Deref, slice::from_ref};

use cssparser::{ParseError, Parser, ToCss, serialize_identifier};
use precomputed_hash::PrecomputedHash;
use selectors::attr::ParsedAttrSelectorOperation;
use selectors::parser::{
  Component, NonTSPseudoClass, ParseRelative, PseudoElement as PseudoElementTrait, Selector,
  SelectorImpl as SelectorImplTrait, SelectorList,
};

use crate::{
  diagnostics::{WarningKind, Warnings},
  error::{StyleSheetParseError, StyleSheetParseErrorKind},
  layout::node::MAXIMUM_DOM_TREE_DEPTH,
};

/// What a selector's allocation holds in front of its components: a count of owners, its
/// specificity and flags, and its length.
const SELECTOR_HEADER: usize = 3 * size_of::<usize>();

/// The bytes `selector` owns on the heap, those of the selectors in its functions included.
pub(crate) fn selector_bytes(selector: &Selector<SelectorImpl>) -> usize {
  let components = selector.iter_raw_match_order().as_slice();
  let within = components.iter().map(|component| match component {
    Component::Class(name) | Component::ID(name) => name.len(),
    Component::LocalName(name) => name.name.len() + name.lower_name.len(),
    Component::AttributeInNoNamespaceExists {
      local_name,
      local_name_lower,
    } => local_name.len() + local_name_lower.len(),
    Component::AttributeInNoNamespace {
      local_name, value, ..
    } => local_name.len() + value.len(),
    Component::AttributeOther(attribute) => {
      size_of_val(attribute.as_ref())
        + attribute.local_name.len()
        + attribute.local_name_lower.len()
        + match &attribute.operation {
          ParsedAttrSelectorOperation::Exists => 0,
          ParsedAttrSelectorOperation::WithValue { value, .. } => value.len(),
        }
    }
    Component::Negation(list) | Component::Is(list) | Component::Where(list) => {
      selector_list_bytes(list.slice())
    }
    Component::NthOf(nth) => selector_list_bytes(nth.selectors()),
    Component::Has(relative) => relative
      .iter()
      .map(|relative| size_of_val(relative) + selector_bytes(&relative.selector))
      .sum(),
    Component::Slotted(selector) | Component::Host(Some(selector)) => selector_bytes(selector),
    Component::NonTSPseudoClass(PseudoClass::Lang(name) | PseudoClass::Dir(name)) => name.len(),
    _ => 0,
  });

  SELECTOR_HEADER + size_of_val(components) + within.sum::<usize>()
}

/// [`selector_bytes`] of each of `selectors` with the list itself, which doubles as it grows and
/// does not tell how much room it has left.
pub(crate) fn selector_list_bytes(selectors: &[Selector<SelectorImpl>]) -> usize {
  2 * size_of_val(selectors) + selectors.iter().map(selector_bytes).sum::<usize>()
}

/// An ASCII-case-insensitive CSS identifier.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Ident(String);

impl Deref for Ident {
  type Target = str;

  fn deref(&self) -> &Self::Target {
    &self.0
  }
}

impl AsRef<str> for Ident {
  fn as_ref(&self) -> &str {
    &self.0
  }
}

impl PartialEq<&str> for Ident {
  fn eq(&self, other: &&str) -> bool {
    self.0 == *other
  }
}

impl PartialEq<Ident> for &str {
  fn eq(&self, other: &Ident) -> bool {
    self == &other.0
  }
}

impl From<&str> for Ident {
  fn from(s: &str) -> Self {
    Self(s.to_owned())
  }
}

impl ToCss for Ident {
  fn to_css<W>(&self, dest: &mut W) -> fmt::Result
  where
    W: Write,
  {
    serialize_identifier(&self.0, dest)
  }
}

impl PrecomputedHash for Ident {
  fn precomputed_hash(&self) -> u32 {
    hash_ascii_case_insensitive(&self.0)
  }
}

/// FNV-1a over ASCII-folded bytes. The selector and its ancestor filter must agree.
pub(crate) const fn hash_ascii_case_insensitive(value: &str) -> u32 {
  let mut bytes = value.as_bytes();
  let mut hash = 0x811c_9dc5u32;
  while let [byte, rest @ ..] = bytes {
    hash ^= byte.to_ascii_lowercase() as u32;
    hash = hash.wrapping_mul(0x0100_0193);
    bytes = rest;
  }
  hash
}

/// Selector type bindings for the `selectors` crate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SelectorImpl;

// Pseudo-classes parse so a selector list keeps its other selectors, and only the static ones,
// such as `:lang()`, `:dir()`, and the form control states, match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PseudoClass {
  /// `:lang(en)`, by the one identifier stable Blink takes, as its `CSSSelectorParser` parses it
  /// without `CSSLangExtendedRanges`.
  Lang(Ident),
  /// `:dir(ltr)` or `:dir(rtl)`, by the keyword it names; any other keyword matches nothing.
  Dir(Ident),
  /// A form control state, such as `:disabled`.
  FormState(FormState),
  /// `:-takumi-utility("<id>")`, an element owning the `tw` rule `id`, which stands in for the
  /// utility's class in the selector Tailwind builds around it.
  Utility(u64),
  /// Any other pseudo-class, parsed but never matched.
  Other(Ident),
}

impl PseudoClass {
  const UTILITY: &str = "-takumi-utility";

  /// The selector matching the elements that own the `tw` rule `id`, as Tailwind's `.class` does.
  pub(crate) fn utility_selector(id: u64) -> String {
    format!(":{}(\"{id}\")", Self::UTILITY)
  }
}

impl ToCss for PseudoClass {
  fn to_css<W>(&self, dest: &mut W) -> fmt::Result
  where
    W: Write,
  {
    match self {
      Self::Lang(range) => {
        dest.write_str(":lang(")?;
        range.to_css(dest)?;
        dest.write_char(')')
      }
      Self::Dir(direction) => {
        dest.write_str(":dir(")?;
        direction.to_css(dest)?;
        dest.write_char(')')
      }
      Self::FormState(state) => {
        dest.write_char(':')?;
        dest.write_str(state.name())
      }
      Self::Utility(id) => write!(dest, ":{}(\"{id}\")", Self::UTILITY),
      Self::Other(name) => {
        dest.write_char(':')?;
        name.to_css(dest)
      }
    }
  }
}

/// A pseudo-class HTML defines on form control state.
/// <https://html.spec.whatwg.org/multipage/semantics-other.html#pseudo-classes>
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FormState {
  Disabled,
  Enabled,
  Checked,
  Indeterminate,
  PlaceholderShown,
  ReadOnly,
  ReadWrite,
  Required,
  Optional,
}

impl FormState {
  const NAMES: [(&'static str, Self); 9] = [
    ("disabled", Self::Disabled),
    ("enabled", Self::Enabled),
    ("checked", Self::Checked),
    ("indeterminate", Self::Indeterminate),
    ("placeholder-shown", Self::PlaceholderShown),
    ("read-only", Self::ReadOnly),
    ("read-write", Self::ReadWrite),
    ("required", Self::Required),
    ("optional", Self::Optional),
  ];

  pub(super) fn from_name(name: &str) -> Option<Self> {
    Self::NAMES
      .iter()
      .find(|(state_name, _)| state_name.eq_ignore_ascii_case(name))
      .map(|&(_, state)| state)
  }

  pub(super) fn name(self) -> &'static str {
    Self::NAMES
      .iter()
      .find(|&&(_, state)| state == self)
      .map_or("", |&(name, _)| name)
  }
}

impl NonTSPseudoClass for PseudoClass {
  fn is_active_or_hover(&self) -> bool {
    false
  }
  fn is_user_action_state(&self) -> bool {
    false
  }
}

/// A pseudo-element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PseudoElement {
  /// `::before`.
  Before,
  /// `::after`.
  After,
  /// Any other pseudo-element, kept but never matched.
  Other(Ident),
}

impl PseudoElement {
  pub(super) fn from_name(name: &str) -> Self {
    if name.eq_ignore_ascii_case("before") {
      Self::Before
    } else if name.eq_ignore_ascii_case("after") {
      Self::After
    } else {
      Self::Other(Ident::from(name))
    }
  }

  pub(super) fn as_str(&self) -> &str {
    match self {
      Self::Before => "before",
      Self::After => "after",
      Self::Other(name) => name,
    }
  }
}

impl ToCss for PseudoElement {
  fn to_css<W>(&self, dest: &mut W) -> fmt::Result
  where
    W: Write,
  {
    dest.write_str("::")?;
    serialize_identifier(self.as_str(), dest)
  }
}

impl PseudoElementTrait for PseudoElement {}

impl SelectorImplTrait for SelectorImpl {
  type ExtraMatchingData<'a> = ();
  type AttrValue = Ident;
  type Identifier = Ident;
  type LocalName = Ident;
  type NamespaceUrl = Ident;
  type NamespacePrefix = Ident;
  type BorrowedNamespaceUrl = Ident;
  type BorrowedLocalName = Ident;
  type NonTSPseudoClass = PseudoClass;
  type PseudoElement = PseudoElement;
}

pub(crate) struct TakumiSelectorParser;

impl<'i> selectors::Parser<'i> for TakumiSelectorParser {
  type Impl = SelectorImpl;
  type Error = StyleSheetParseError;

  fn parse_parent_selector(&self) -> bool {
    true
  }

  fn parse_host(&self) -> bool {
    true
  }

  fn parse_is_and_where(&self) -> bool {
    true
  }

  fn parse_has(&self) -> bool {
    true
  }

  fn parse_nth_child_of(&self) -> bool {
    true
  }

  fn parse_non_ts_pseudo_class(
    &self,
    name: &str,
  ) -> Result<<Self::Impl as SelectorImplTrait>::NonTSPseudoClass, ParseError<Self::Error>> {
    Ok(FormState::from_name(name).map_or_else(
      || PseudoClass::Other(Ident::from(name)),
      PseudoClass::FormState,
    ))
  }

  fn parse_non_ts_functional_pseudo_class(
    &self,
    name: &str,
    parser: &mut Parser<'i>,
    _after_part: bool,
  ) -> Result<<Self::Impl as SelectorImplTrait>::NonTSPseudoClass, ParseError<Self::Error>> {
    if name.eq_ignore_ascii_case("lang") {
      let range = parser.expect_ident()?;

      return Ok(PseudoClass::Lang(Ident::from(range.as_ref())));
    }

    if name == PseudoClass::UTILITY
      && let Some(id) = parser
        .expect_string()
        .ok()
        .and_then(|id| id.parse::<u64>().ok())
    {
      return Ok(PseudoClass::Utility(id));
    }

    if name.eq_ignore_ascii_case("dir") {
      let direction = parser.expect_ident()?;

      return Ok(PseudoClass::Dir(Ident::from(
        &*direction.to_ascii_lowercase(),
      )));
    }

    while parser.next_including_whitespace_and_comments().is_ok() {}
    Ok(PseudoClass::Other(Ident::from(name)))
  }

  fn parse_pseudo_element(
    &self,
    name: &str,
  ) -> Result<<Self::Impl as SelectorImplTrait>::PseudoElement, ParseError<Self::Error>> {
    Ok(PseudoElement::from_name(name))
  }

  fn parse_functional_pseudo_element(
    &self,
    name: &str,
    arguments: &mut Parser<'i>,
  ) -> Result<<Self::Impl as SelectorImplTrait>::PseudoElement, ParseError<Self::Error>> {
    while arguments.next_including_whitespace_and_comments().is_ok() {}
    Ok(PseudoElement::Other(Ident::from(name)))
  }
}

/// Parses the whole list before applying the matching limit to individual selectors.
pub(super) fn parse_selectors<'i>(
  input: &mut Parser<'i>,
  relative: ParseRelative,
) -> Result<SelectorList<SelectorImpl>, ParseError<StyleSheetParseError>> {
  SelectorList::parse(&TakumiSelectorParser, input, relative)
}

/// Every combinator counts, also a step to a sibling on the same level.
pub(super) fn check_combinators(
  selectors: SelectorList<SelectorImpl>,
  warnings: &Warnings,
) -> Result<SelectorList<SelectorImpl>, ParseError<StyleSheetParseError>> {
  let fits =
    |selector: &Selector<SelectorImpl>| count_combinators(selector) <= MAXIMUM_DOM_TREE_DEPTH;
  let list = selectors.slice();
  let Some(first) = list.iter().position(|selector| !fits(selector)) else {
    return Ok(selectors);
  };

  let message = format!("Skipped a selector with more than {MAXIMUM_DOM_TREE_DEPTH} combinators.");
  warnings.push(WarningKind::UnsupportedValue { message });
  let mut kept = list[..first].to_vec();
  kept.extend(
    list[first + 1..]
      .iter()
      .filter(|selector| fits(selector))
      .cloned(),
  );
  if kept.is_empty() {
    return Err(ParseError::custom(
      StyleSheetParseErrorKind::InvalidStyleSheet("selector exceeds the matching limit".to_owned()),
    ));
  }
  Ok(SelectorList::from_iter(kept.into_iter()))
}

/// The combinators `selector` holds, those inside its `:is()`, `:where()`, `:not()`, `:has()`, and
/// `:nth-child(of)` included, along its deepest branch.
pub(crate) fn count_combinators(selector: &Selector<SelectorImpl>) -> usize {
  let nested = |selectors: &[Selector<SelectorImpl>]| {
    selectors.iter().map(count_combinators).max().unwrap_or(0)
  };

  selector
    .iter_raw_match_order()
    .map(|component| match component {
      Component::Combinator(_) => 1,
      Component::Is(list) | Component::Where(list) | Component::Negation(list) => {
        nested(list.slice())
      }
      Component::NthOf(nth) => nested(nth.selectors()),
      Component::Has(relatives) => relatives
        .iter()
        .map(|relative| count_combinators(&relative.selector))
        .max()
        .unwrap_or(0),
      _ => 0,
    })
    .sum()
}

/// The most simple selectors and combinators one selector of a nested rule has once expanded.
/// Matching walks every copy of the parent, so two `&` in each rule double the work a level.
pub(super) const MAX_NESTED_SELECTOR_SIZE: usize = 1 << 14;

/// `nested` with each `&` standing for `parent`, or an error past [`MAX_NESTED_SELECTOR_SIZE`].
pub(super) fn expand_nested_selector(
  nested: &SelectorList<SelectorImpl>,
  parent: &SelectorList<SelectorImpl>,
) -> Result<SelectorList<SelectorImpl>, ParseError<StyleSheetParseError>> {
  let fits = selector_room(parent.slice(), 1, MAX_NESTED_SELECTOR_SIZE).is_some_and(|left| {
    // `&` becomes an `:is()` around the parent.
    let parent = MAX_NESTED_SELECTOR_SIZE - left + 1;

    nested
      .slice()
      .iter()
      .all(|selector| selector_room(from_ref(selector), parent, MAX_NESTED_SELECTOR_SIZE).is_some())
  });

  if !fits {
    return Err(ParseError::custom(
      StyleSheetParseErrorKind::InvalidStyleSheet("nested selector is too large".to_owned()),
    ));
  }
  Ok(nested.replace_parent_selector(parent))
}

/// What `selectors` leave of `room`, each `&` in them taking `parent`, or `None` when they do not
/// fit.
pub(super) fn selector_room(
  selectors: &[Selector<SelectorImpl>],
  parent: usize,
  room: usize,
) -> Option<usize> {
  selectors
    .iter()
    .flat_map(Selector::iter_raw_match_order)
    .try_fold(room, |room, component| match component {
      Component::ParentSelector => room.checked_sub(parent),
      Component::Is(list) | Component::Where(list) | Component::Negation(list) => {
        selector_room(list.slice(), parent, room.checked_sub(1)?)
      }
      Component::NthOf(nth) => selector_room(nth.selectors(), parent, room.checked_sub(1)?),
      Component::Host(Some(host)) => selector_room(from_ref(host), parent, room.checked_sub(1)?),
      Component::Has(relatives) => relatives
        .iter()
        .try_fold(room.checked_sub(1)?, |room, relative| {
          selector_room(from_ref(&relative.selector), parent, room)
        }),
      _ => room.checked_sub(1),
    })
}

/// The selectors of the declarations directly in an `@scope`, which apply to its root with no
/// specificity. <https://drafts.csswg.org/css-cascade-6/#scoped-declarations>
pub(super) fn scope_root_selectors()
-> Result<SelectorList<SelectorImpl>, ParseError<StyleSheetParseError>> {
  SelectorList::parse(
    &TakumiSelectorParser,
    &mut Parser::new(":where(:scope)"),
    ParseRelative::No,
  )
  .map_err(ParseError::into)
}
