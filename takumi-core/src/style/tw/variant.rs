//! Tailwind's variants, such as `md:`, `first:`, and `before:`: the conditions a utility applies
//! under, and where they sort it.

use std::{cmp::Ordering, collections::HashMap, sync::Arc};

use cssparser::{Parser, ToCss as _};
use selectors::parser::{Component, ParseRelative, Selector, SelectorList};

use super::{extract_arbitrary_value, is_ident, rule::TwSelector};
use crate::{
  style::{
    FromCssStr, Length, ToCss,
    rules::{
      media_query::{ContainerQuery, MediaQueryList, is_media_length, viewport_width_matches},
      selector::{PseudoClass, PseudoElement, SelectorImpl, TakumiSelectorParser},
    },
  },
  viewport::Viewport,
};

/// Widths a stylesheet's `--breakpoint-*` variables assign, keyed by token.
pub(crate) type BreakpointOverrides = HashMap<String, Length>;

/// A breakpoint variant, `md:`, `min-md:`, or `max-[600px]:`, which applies from a viewport width
/// on, or below one.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Breakpoint {
  /// Built-in width; `None` for a token only a `--breakpoint-*` variable defines.
  pub width: Option<Length>,
  /// The variant token, which a `--breakpoint-<token>` variable re-sizes.
  pub token: Arc<str>,
  /// Whether the variant applies below its width, as `max-*` does.
  below: bool,
}

impl Breakpoint {
  /// Parse a breakpoint from a token, `max-` and `min-` prefixed or not.
  pub fn parse(token: &str) -> Option<Self> {
    match token.strip_prefix("max-") {
      Some(value) => Self::with_width(value, true),
      None => Self::with_width(token.strip_prefix("min-").unwrap_or(token), false),
    }
  }

  fn with_width(value: &str, below: bool) -> Option<Self> {
    if let Some(arbitrary) = extract_arbitrary_value(value) {
      let width = Length::from_css_str(&arbitrary)
        .ok()
        .filter(is_media_length)?;

      return Some(Breakpoint {
        width: Some(width),
        token: value.into(),
        below,
      });
    }

    let width = match value {
      "sm" => Some(Length::Rem(40.0)),
      "md" => Some(Length::Rem(48.0)),
      "lg" => Some(Length::Rem(64.0)),
      "xl" => Some(Length::Rem(80.0)),
      "2xl" => Some(Length::Rem(96.0)),
      _ => None,
    };

    if width.is_none() && !is_ident(value) {
      return None;
    }

    Some(Breakpoint {
      width,
      token: value.into(),
      below,
    })
  }

  /// Whether the media query the breakpoint compiles to matches the viewport.
  pub fn matches(&self, viewport: Viewport, overrides: &BreakpointOverrides) -> bool {
    overrides
      .get(&*self.token)
      .or(self.width.as_ref())
      .is_some_and(|width| viewport_width_matches(viewport, width, self.below))
  }

  /// Where the breakpoint sorts among others: `max-*` first, then the rest, each by its built-in
  /// width as Tailwind's `compareBreakpoints` compares it, then its token. Approximate: Tailwind
  /// compares the widths a theme gives.
  fn order(&self) -> BreakpointOrder {
    let at_least = !self.below;
    let width = self
      .width
      .clone()
      .map(|width| width.to_css_string().into())
      .unwrap_or_default();

    (WidthOrder::new(at_least, width), Arc::clone(&self.token))
  }
}

/// A breakpoint's sort key, from `Breakpoint::order`.
type BreakpointOrder = (WidthOrder, Arc<str>);

/// A container query variant, `@md:` or `@max-[400px]/sidebar:`, which applies while the nearest
/// inline-size container, or the one it names, meets a width. Approximate: a named width is
/// Tailwind's default, which a stylesheet's `--container-*` does not re-size.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ContainerVariant {
  pub(crate) query: ContainerQuery,
  order: WidthOrder,
}

/// Where a breakpoint or container variant sorts: `max-*` first, then the rest, each by its width
/// as Tailwind's `compareBreakpoints` compares them.
#[derive(Debug, Clone, PartialEq, Eq)]
struct WidthOrder {
  at_least: bool,
  width: Box<str>,
}

impl WidthOrder {
  fn new(at_least: bool, width: Box<str>) -> Self {
    Self { at_least, width }
  }
}

impl Ord for WidthOrder {
  fn cmp(&self, other: &Self) -> Ordering {
    self
      .at_least
      .cmp(&other.at_least)
      .then_with(|| compare_breakpoints(&self.width, &other.width, self.at_least))
  }
}

impl PartialOrd for WidthOrder {
  fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
    Some(self.cmp(other))
  }
}

/// Tailwind's `compareBreakpoints`: by unit, or by function name for a CSS function, then by the
/// number the width starts with, then by text when no number decides.
fn compare_breakpoints(a: &str, z: &str, ascending: bool) -> Ordering {
  if a == z {
    return Ordering::Equal;
  }

  let bucket = |width: &str| match width.find('(') {
    Some(function) => width[..function].to_owned(),
    None => width
      .chars()
      .filter(|character| !character.is_ascii_digit() && *character != '.')
      .collect(),
  };

  bucket(a)
    .cmp(&bucket(z))
    .then_with(|| match leading_number(a).partial_cmp(&leading_number(z)) {
      Some(order) if ascending => order,
      Some(order) => order.reverse(),
      None => a.cmp(z),
    })
}

/// JavaScript's `parseFloat`: the number `text` starts with, `NaN` without one.
fn leading_number(text: &str) -> f64 {
  let end = text
    .char_indices()
    .find(|&(index, character)| {
      !(character.is_ascii_digit()
        || character == '.'
        || (index == 0 && matches!(character, '-' | '+')))
    })
    .map_or(text.len(), |(index, _)| index);

  text[..end].parse().unwrap_or(f64::NAN)
}

impl ContainerVariant {
  /// The container variant `token` names, `@` then an optional `min-` or `max-`, a width, and an
  /// optional `/name`.
  fn parse(token: &str) -> Option<Self> {
    let rest = token.strip_prefix('@')?;
    let (rest, name) = match split_top_level(rest, b'/') {
      Some((_, name)) if split_top_level(name, b'/').is_some() => return None,
      Some(split) => split,
      None => (rest, ""),
    };
    let (at_least, value) = match rest.strip_prefix("max-") {
      Some(value) => (false, value),
      None => (true, rest.strip_prefix("min-").unwrap_or(rest)),
    };
    let width = match extract_arbitrary_value(value) {
      Some(arbitrary) if arbitrary.contains("var(") => return None,
      Some(arbitrary) => arbitrary.into_owned(),
      None => Length::container_width(value)?.to_css_string(),
    };
    let operator = if at_least { ">=" } else { "<" };
    let text = format!("{name} (width {operator} {width})");
    let query = ContainerQuery::parse(&mut Parser::new(&text)).ok()?;

    Some(Self {
      query,
      order: WidthOrder::new(at_least, width.into()),
    })
  }
}

/// A variant Tailwind registers after its container queries: a media query the viewport meets,
/// or a selector the element matches.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum LateCondition {
  Media(&'static str),
  PseudoClass(&'static str),
}

/// The late variants in the order Tailwind registers them.
const LATE: [(&str, LateCondition); 8] = [
  ("portrait", LateCondition::Media("(orientation: portrait)")),
  (
    "landscape",
    LateCondition::Media("(orientation: landscape)"),
  ),
  (
    "ltr",
    LateCondition::PseudoClass(r#":where(:dir(ltr), [dir="ltr"], [dir="ltr"] *)"#),
  ),
  (
    "rtl",
    LateCondition::PseudoClass(r#":where(:dir(rtl), [dir="rtl"], [dir="rtl"] *)"#),
  ),
  ("dark", LateCondition::Media("(prefers-color-scheme: dark)")),
  ("print", LateCondition::Media("print")),
  (
    "forced-colors",
    LateCondition::Media("(forced-colors: active)"),
  ),
  (
    "inverted-colors",
    LateCondition::Media("(inverted-colors: inverted)"),
  ),
];

/// The preference variants in the order Tailwind registers them, ahead of its breakpoints.
const PREFERENCES: [(&str, &str); 4] = [
  ("motion-safe", "(prefers-reduced-motion: no-preference)"),
  ("motion-reduce", "(prefers-reduced-motion: reduce)"),
  ("contrast-more", "(prefers-contrast: more)"),
  ("contrast-less", "(prefers-contrast: less)"),
];

/// The states of an element no static render is in, whose `not-` variants always apply.
const UNREACHED_STATES: [&str; 7] = [
  "focus-within",
  "hover",
  "focus",
  "focus-visible",
  "active",
  "visited",
  "target",
];

/// The utility of `class` after its variants, and whether one of them waits for a user, as
/// `hover:` and `group-hover:` do.
pub(crate) fn waits_for_interaction(class: &str) -> (&str, bool) {
  let mut utility = class;
  let mut waits = false;

  while let Some((variant, rest)) = split_top_level(utility, b':') {
    waits |= UNREACHED_STATES.contains(&variant)
      || ["group-", "peer-"]
        .iter()
        .any(|prefix| variant.starts_with(prefix));
    utility = rest;
  }

  (utility.trim_matches('!'), waits)
}

/// One variant of a utility, as Tailwind's `parseVariant` reads it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Variant {
  Breakpoint(Breakpoint),
  Container(ContainerVariant),
  Late {
    condition: LateCondition,
    rank: u8,
  },
  /// A preference media query, `motion-safe:` or `contrast-more:`.
  Preference {
    query: &'static str,
    rank: u8,
  },
  /// A pseudo-class on the element itself, such as `:first-child` for `first:`.
  Structural {
    pseudo_class: String,
    rank: u8,
  },
  /// An arbitrary variant, `[&:nth-child(4)]`, which sorts after every registered one.
  Arbitrary(String),
  /// An arbitrary variant whose selector reaches past the element, such as `[&_p]` or
  /// `[.dark_&]`, with `&` standing for the utility.
  Nesting(String),
  PseudoElement(PseudoElement),
}

/// Where Tailwind registers `before:` and `after:`, after `not-*` and ahead of every structural
/// variant.
const BEFORE_RANK: u8 = 1;
const AFTER_RANK: u8 = 2;

/// The structural variants in the order Tailwind registers them, from `STRUCTURAL_RANK` on.
const REGISTERED: [&str; 9] = [
  "first",
  "last",
  "only",
  "odd",
  "even",
  "first-of-type",
  "last-of-type",
  "only-of-type",
  "empty",
];
const STRUCTURAL_RANK: u8 = 3;
const FUNCTIONAL: [&str; 4] = ["nth-", "nth-last-", "nth-of-type-", "nth-last-of-type-"];

impl Variant {
  /// The variant `token` names, or `None` for one takumi does not support.
  pub(super) fn parse(token: &str) -> Option<Self> {
    match token {
      "before" => return Some(Self::PseudoElement(PseudoElement::Before)),
      "after" => return Some(Self::PseudoElement(PseudoElement::After)),
      _ => {}
    }

    if let Some(rank) = LATE.iter().position(|(name, _)| *name == token) {
      return Some(Self::Late {
        condition: LATE[rank].1,
        rank: rank as u8,
      });
    }

    if let Some(rank) = PREFERENCES.iter().position(|(name, _)| *name == token) {
      return Some(Self::Preference {
        query: PREFERENCES[rank].1,
        rank: rank as u8,
      });
    }

    if token.starts_with('@') {
      return ContainerVariant::parse(token).map(Self::Container);
    }

    if let Some(compound) = arbitrary_compound(token) {
      return Some(Self::Arbitrary(compound));
    }

    // Tailwind's `parseVariant` reads a selector without `&` as `&:is(selector)`, and leaves a
    // relative one to compound variants such as `has-`.
    if let Some(selector) = token
      .strip_prefix('[')
      .and_then(|rest| rest.strip_suffix(']'))
      .filter(|selector| !selector.trim().is_empty() && !selector.starts_with(['>', '+', '~', '@']))
    {
      let selector = arbitrary(selector);

      return Some(if selector.contains('&') {
        Self::Nesting(selector)
      } else {
        Self::Arbitrary(format!(":is({selector})"))
      });
    }

    if let Some(pseudo_class) = pseudo_class(token) {
      return Some(Self::Structural {
        rank: structural_rank(token),
        pseudo_class,
      });
    }

    Breakpoint::parse(token).map(Self::Breakpoint)
  }
}

/// Where a structural variant sorts. Approximate: values of one variant keep their order.
fn structural_rank(token: &str) -> u8 {
  if token.starts_with("not-") {
    return 0;
  }

  if let Some(index) = REGISTERED.iter().position(|name| *name == token) {
    return STRUCTURAL_RANK + index as u8;
  }

  let functional = FUNCTIONAL
    .iter()
    .rposition(|prefix| token.starts_with(prefix))
    .unwrap_or(FUNCTIONAL.len());

  STRUCTURAL_RANK + REGISTERED.len() as u8 + functional as u8
}

/// The variants of one utility: its breakpoints, at most one pseudo-element, and the
/// pseudo-classes they put on the element.
#[derive(Debug, Default)]
pub(super) struct Variants {
  /// The breakpoints, every one of which must hold.
  pub(super) breakpoint: Vec<Breakpoint>,
  /// The container queries `@` variants ask, every one of which must hold.
  pub(super) container: Vec<ContainerVariant>,
  /// The media queries the late and preference variants require of the viewport.
  pub(super) media: Vec<MediaQueryList>,
  pub(super) pseudo_element: Option<PseudoElement>,
  pseudo_classes: String,
  /// The compounds of the arbitrary variants.
  arbitrary: Vec<String>,
  /// Each selector variant with `&` for the rule so far, in written order, which Tailwind nests
  /// left to right.
  nesting: Vec<String>,
  /// Whether a variant's selector reaches past the element.
  reaches: bool,
  /// A bit per variant rank, so comparing two sorts them as Tailwind's variant bit sets do.
  ranks: u32,
  /// A bit per late variant, which outranks every other variant.
  late: u8,
  /// A bit per preference variant, which outranks the structural ones but no breakpoint.
  preference: u8,
}

impl Variants {
  /// The variants a token opens with and the utility after them, or `None` when a variant is
  /// unknown or repeats a pseudo-element.
  pub(super) fn parse(mut token: &str) -> Option<(Self, &str)> {
    let mut variants = Self::default();

    while let Some((variant, rest)) = split_variant(token) {
      variants.push(Variant::parse(variant)?)?;
      token = rest;
    }

    Some((variants, token))
  }

  /// Adds `variant`, or `None` for a second pseudo-element.
  pub(super) fn push(&mut self, variant: Variant) -> Option<()> {
    match variant {
      Variant::Breakpoint(breakpoint) => self.breakpoint.push(breakpoint),
      Variant::Container(container) => self.container.push(container),
      Variant::Late { condition, rank } => {
        match condition {
          LateCondition::Media(query) => self
            .media
            .push(MediaQueryList::parse(&mut Parser::new(query)).ok()?),
          LateCondition::PseudoClass(pseudo_class) => self.push_pseudo_class(pseudo_class),
        }
        self.late |= 1 << rank;
      }
      Variant::Preference { query, rank } => {
        self
          .media
          .push(MediaQueryList::parse(&mut Parser::new(query)).ok()?);
        self.preference |= 1 << rank;
      }
      Variant::Structural { pseudo_class, rank } => {
        self.push_pseudo_class(&pseudo_class);
        self.ranks |= 1 << rank;
      }
      Variant::Arbitrary(compound) => {
        self.push_pseudo_class(&compound);
        self.arbitrary.push(compound);
      }
      // `&` cannot stand for a pseudo-element, so a nesting variant after one matches nothing.
      Variant::Nesting(selector) => {
        if self.pseudo_element.is_some() {
          return None;
        }
        self.arbitrary.push(selector.clone());
        self.nesting.push(selector);
        self.reaches = true;
      }
      Variant::PseudoElement(pseudo_element) => {
        let rank = match pseudo_element {
          PseudoElement::Before => BEFORE_RANK,
          _ => AFTER_RANK,
        };

        if self.pseudo_element.replace(pseudo_element).is_some() {
          return None;
        }
        self.ranks |= 1 << rank;
      }
    }

    Some(())
  }

  /// Moves the rule to every child but the last, as Tailwind's `space-x-2` and `divide-y` do, or
  /// `None` on a pseudo-element, which has no children.
  pub(super) fn push_between_children(&mut self) -> Option<()> {
    if self.pseudo_element.is_some() {
      return None;
    }

    self
      .nesting
      .push(":where(& > :not(:last-child))".to_owned());
    self.reaches = true;
    Some(())
  }

  fn push_pseudo_class(&mut self, pseudo_class: &str) {
    self.pseudo_classes.push_str(pseudo_class);
    self.nesting.push(format!("&{pseudo_class}"));
  }

  /// Tailwind's selector for the `tw` rule `id`, or `None` when the variants form none.
  pub(super) fn selector(&self, id: u64) -> Option<TwSelector> {
    let condition = match self.pseudo_classes.as_str() {
      "" => None,
      pseudo_classes => Some(condition(pseudo_classes)?),
    };

    if !self.reaches {
      return Some(TwSelector::Class(condition));
    }

    // Each `&`, written or implied, copies the selector so far, so the copies multiply across
    // nesting variants and matching walks every one. Past these, the class is dropped before any
    // copy is made.
    const MAX_NESTING: usize = 16;
    const MAX_NESTING_LEN: usize = 256;
    const MAX_SELECTOR_LEN: usize = 4096;
    // Each combinator nested inside another's `:is()` walks the ancestors again for every
    // ancestor the outer one tries, so matching grows as the tree's depth to their number.
    const MAX_COMBINATORS: usize = 3;
    // What `:is()` adds around a copy.
    const COPY_OVERHEAD: usize = 6;

    if self.nesting.len() > MAX_NESTING
      || self
        .nesting
        .iter()
        .any(|nesting| nesting.len() > MAX_NESTING_LEN)
    {
      return None;
    }

    let utility = PseudoClass::utility_selector(id);
    let stand_in = parse_selector(&utility, ParseRelative::No)?;
    let mut list = stand_in.clone();
    let mut len = utility.len();
    let mut owned = true;
    let mut combinators = 0;

    // Each variant wraps the rule built so far, as Tailwind's `applyVariant` does.
    for nesting in &self.nesting {
      let variant = parse_selector(nesting, ParseRelative::ForNesting)?;
      // The copies the variant makes, counted around the bare utility.
      let copies = variant
        .replace_parent_selector(&stand_in)
        .to_css_string()
        .matches(utility.as_str())
        .count();

      len = copies * (len + COPY_OVERHEAD) + nesting.len();

      combinators += variant
        .slice()
        .iter()
        .map(count_combinators)
        .max()
        .unwrap_or(0);

      if len > MAX_SELECTOR_LEN || combinators > MAX_COMBINATORS {
        return None;
      }

      owned &= variant.slice().iter().all(subject_is_parent);
      list = variant.replace_parent_selector(&list);
    }

    Some(TwSelector::Nested { list, owned })
  }

  /// The variants' sort key, the latest Tailwind registers first: the arbitrary variants, the late variants, a container
  /// query, a breakpoint, the preference variants, then the structural variant bits.
  pub(super) fn order(&self) -> VariantOrder {
    VariantOrder {
      arbitrary: descending(self.arbitrary.iter().cloned()),
      late: self.late,
      container: descending(
        self
          .container
          .iter()
          .map(|container| container.order.clone()),
      ),
      breakpoint: descending(self.breakpoint.iter().map(Breakpoint::order)),
      preference: self.preference,
      ranks: self.ranks,
    }
  }
}

/// `orders`, the greatest first.
fn descending<T: Ord>(orders: impl Iterator<Item = T>) -> Vec<T> {
  let mut orders: Vec<T> = orders.collect();

  orders.sort_unstable_by(|left, right| right.cmp(left));
  orders
}

/// Tailwind's variant order for one utility.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct VariantOrder {
  /// Approximate: Tailwind gives each arbitrary variant a bit by its selector's text, where this
  /// compares the compound's text without the `&`.
  arbitrary: Vec<String>,
  late: u8,
  /// Approximate: several container variants sort by their latest first, where Tailwind's variant
  /// bit set gives each group one bit.
  container: Vec<WidthOrder>,
  breakpoint: Vec<BreakpointOrder>,
  preference: u8,
  ranks: u32,
}

/// The pseudo-class a structural variant compiles to, or `None` for any other variant.
fn pseudo_class(variant: &str) -> Option<String> {
  let fixed = match variant {
    "first" => ":first-child",
    "last" => ":last-child",
    "only" => ":only-child",
    "odd" => ":nth-child(odd)",
    "even" => ":nth-child(even)",
    "first-of-type" => ":first-of-type",
    "last-of-type" => ":last-of-type",
    "only-of-type" => ":only-of-type",
    "empty" => ":empty",
    _ => "",
  };

  if !fixed.is_empty() {
    return Some(fixed.to_owned());
  }

  let negated = variant.trim_start_matches("not-");

  if negated.len() < variant.len() {
    let mut depth = (variant.len() - negated.len()) / 4;
    let innermost = if UNREACHED_STATES.contains(&negated) {
      depth -= 1;
      format!(":not(:{negated})")
    } else {
      pseudo_class(negated)?
    };

    return Some(format!(
      "{}{innermost}{}",
      ":not(".repeat(depth),
      ")".repeat(depth)
    ));
  }

  if let Some(compound) = arbitrary_compound(variant) {
    return Some(compound);
  }

  for (prefix, function) in [
    ("nth-last-of-type-", "nth-last-of-type"),
    ("nth-of-type-", "nth-of-type"),
    ("nth-last-", "nth-last-child"),
    ("nth-", "nth-child"),
  ] {
    let Some(argument) = variant.strip_prefix(prefix) else {
      continue;
    };
    let argument = match argument
      .strip_prefix('[')
      .and_then(|rest| rest.strip_suffix(']'))
    {
      Some(bracketed) => arbitrary(bracketed),
      None => argument
        .parse::<u32>()
        .ok()
        .filter(|number| number.to_string() == argument)?
        .to_string(),
    };

    return Some(format!(":{function}({argument})"));
  }

  None
}

/// The compound an arbitrary variant such as `[&:nth-child(3)]` or `[&.active]` adds to the
/// element itself. Approximate: one that reaches past the element, `[&_p]`, and an at-rule one,
/// `[@media(…)]`, are unsupported.
fn arbitrary_compound(variant: &str) -> Option<String> {
  let compound = variant
    .strip_prefix("[&")
    .and_then(|rest| rest.strip_suffix(']'))?;

  compound
    .starts_with([':', '.', '#', '['])
    .then(|| arbitrary(compound))
}

/// An arbitrary value, which Tailwind writes with underscores for spaces and `\_` for an
/// underscore.
fn arbitrary(value: &str) -> String {
  let mut decoded = String::with_capacity(value.len());
  let mut chars = value.chars();

  while let Some(character) = chars.next() {
    match character {
      '\\' if chars.as_str().starts_with('_') => {
        decoded.push('_');
        chars.next();
      }
      '_' => decoded.push(' '),
      character => decoded.push(character),
    }
  }

  decoded
}

fn parse_selector(selector: &str, relative: ParseRelative) -> Option<SelectorList<SelectorImpl>> {
  SelectorList::parse(&TakumiSelectorParser, &mut Parser::new(selector), relative).ok()
}

/// The combinators `selector` holds, those inside its `:is()`, `:where()`, `:not()`, and `:has()`
/// included, along its deepest branch.
fn count_combinators(selector: &Selector<SelectorImpl>) -> usize {
  let nested = |list: &SelectorList<SelectorImpl>| {
    list
      .slice()
      .iter()
      .map(count_combinators)
      .max()
      .unwrap_or(0)
  };

  selector
    .iter_raw_match_order()
    .map(|component| match component {
      Component::Combinator(_) => 1,
      Component::Is(list) | Component::Where(list) | Component::Negation(list) => nested(list),
      Component::Has(relatives) => relatives
        .iter()
        .map(|relative| count_combinators(&relative.selector))
        .max()
        .unwrap_or(0),
      _ => 0,
    })
    .sum()
}

/// Whether `selector`'s subject compound is `&` itself, so it matches only what `&` does.
fn subject_is_parent(selector: &Selector<SelectorImpl>) -> bool {
  selector
    .iter()
    .any(|component| matches!(component, Component::ParentSelector))
}

/// The selector `pseudo_classes` form on the element itself, or `None` when they do not parse or
/// reach past it through a combinator.
fn condition(pseudo_classes: &str) -> Option<Selector<SelectorImpl>> {
  let list = parse_selector(pseudo_classes, ParseRelative::No)?;
  let [selector] = list.slice() else {
    return None;
  };
  let mut components = selector.iter();

  components.by_ref().for_each(drop);

  components
    .next_sequence()
    .is_none()
    .then(|| selector.clone())
}

/// Splits a token at the first top-level variant `:`.
fn split_variant(token: &str) -> Option<(&str, &str)> {
  split_top_level(token, b':')
}

/// Splits `token` at the first top-level `separator`, mirroring Tailwind's `segment`: one nested
/// in brackets, quotes, or escaped by `\` is not a separator, so `url('https://…')` stays intact.
fn split_top_level(token: &str, separator: u8) -> Option<(&str, &str)> {
  let bytes = token.as_bytes();
  let mut stack: Vec<u8> = Vec::new();
  let mut index = 0;
  while index < bytes.len() {
    match bytes[index] {
      b'\\' => index += 1, // skip the escaped character
      quote @ (b'\'' | b'"') => {
        index += 1;
        while index < bytes.len() && bytes[index] != quote {
          index += if bytes[index] == b'\\' { 2 } else { 1 };
        }
      }
      b'(' => stack.push(b')'),
      b'[' => stack.push(b']'),
      b'{' => stack.push(b'}'),
      closing @ (b')' | b']' | b'}') => {
        if stack.last() == Some(&closing) {
          stack.pop();
        }
      }
      byte if byte == separator && stack.is_empty() => {
        return Some((&token[..index], &token[index + 1..]));
      }
      _ => {}
    }
    index += 1;
  }
  None
}

#[cfg(test)]
mod tests {
  use super::{Breakpoint, Variant, Variants, condition, pseudo_class, split_variant};
  use crate::{style::rules::selector::PseudoElement, viewport::Viewport};

  #[test]
  fn structural_variants_compile_to_pseudo_classes() {
    for (variant, expected) in [
      ("first", Some(":first-child")),
      ("odd", Some(":nth-child(odd)")),
      ("nth-3", Some(":nth-child(3)")),
      ("nth-last-of-type-2", Some(":nth-last-of-type(2)")),
      ("nth-[2n_+_1]", Some(":nth-child(2n + 1)")),
      ("not-first", Some(":not(:first-child)")),
      ("not-hover", Some(":not(:hover)")),
      ("not-focus-within", Some(":not(:focus-within)")),
      ("not-enabled", None),
      ("[&:nth-child(4)]", Some(":nth-child(4)")),
      ("[&.active]", Some(".active")),
      ("[&[data-x]]", Some("[data-x]")),
      ("[&_p]", None),
      (
        "[&:is([data-state=foo\\_bar])]",
        Some(":is([data-state=foo_bar])"),
      ),
      ("nth-x", None),
      ("nth-007", None),
      ("nth-last-of-type-01", None),
      ("hover", None),
      ("md", None),
    ] {
      assert_eq!(pseudo_class(variant).as_deref(), expected, "{variant}");
    }
  }

  #[test]
  fn a_long_not_chain_nests_without_recursing() {
    assert_eq!(
      pseudo_class("not-not-first").as_deref(),
      Some(":not(:not(:first-child))")
    );
    assert_eq!(
      pseudo_class("not-not-hover").as_deref(),
      Some(":not(:not(:hover))")
    );

    let chain = format!("{}first", "not-".repeat(200_000));
    let selector = pseudo_class(&chain).unwrap_or_default();

    assert!(selector.starts_with(":not(:not("));
    let _ = condition(&selector);
  }

  #[test]
  fn variant_names_and_theme_keys_are_case_sensitive() {
    assert_eq!(
      Breakpoint::parse("SM").map(|breakpoint| breakpoint.width),
      Some(None)
    );
    assert!(Variant::parse("@MD").is_none());
    assert!(Variant::parse("@max-LG").is_none());
  }

  #[test]
  fn a_condition_stays_on_the_element() {
    assert!(condition(":first-child:nth-child(odd)").is_some());
    assert!(condition(":first-child > span").is_none());
    assert!(condition(":first-child, :last-child").is_none());
  }

  #[test]
  fn variants_parse_by_kind() {
    assert_eq!(
      Variant::parse("before"),
      Some(Variant::PseudoElement(PseudoElement::Before))
    );
    assert!(matches!(
      Variant::parse("first"),
      Some(Variant::Structural { .. })
    ));
    assert!(matches!(Variant::parse("md"), Some(Variant::Breakpoint(_))));
  }

  #[test]
  fn a_utility_takes_several_breakpoints_and_one_pseudo_element() {
    let mut variants = Variants::default();

    assert!(variants.push(Variant::parse("md").unwrap()).is_some());
    assert!(variants.push(Variant::parse("max-lg").unwrap()).is_some());

    let mut variants = Variants::default();

    assert!(variants.push(Variant::parse("before").unwrap()).is_some());
    assert!(variants.push(Variant::parse("after").unwrap()).is_none());
  }

  #[test]
  fn variants_order_as_tailwind_registers_them() {
    let ordered = [
      "not-first",
      "before",
      "after",
      "first",
      "odd",
      "empty",
      "nth-3",
      "nth-last-of-type-2",
      "motion-safe",
      "motion-reduce",
      "contrast-more",
      "contrast-less",
      "sm",
      "md",
      "@max-[100px]",
      "@max-lg",
      "@max-sm",
      "@[10em]",
      "@[400px]",
      "@sm",
      "@min-md",
      "portrait",
      "ltr",
      "rtl",
      "dark",
      "print",
      "forced-colors",
      "inverted-colors",
      "[&:nth-child(4)]",
      "[&:nth-child(5)]",
    ];
    let order = |token: &str| {
      let mut variants = Variants::default();

      variants.push(Variant::parse(token).unwrap()).unwrap();
      variants.order()
    };

    for pair in ordered.windows(2) {
      assert!(order(pair[0]) < order(pair[1]), "{pair:?}");
    }
    assert_eq!(order("@md/sidebar"), order("@min-md"));
  }

  #[test]
  fn breakpoints_order_max_widest_first_then_min_narrowest_first() {
    let order = |token: &str| {
      let mut variants = Variants::default();

      variants.push(Variant::parse(token).unwrap()).unwrap();
      variants.order()
    };

    for pair in [
      "max-[600px]",
      "max-lg",
      "max-md",
      "min-[900px]",
      "min-[1000px]",
      "sm",
      "min-md",
      "lg",
    ]
    .windows(2)
    {
      assert!(order(pair[0]) < order(pair[1]), "{pair:?}");
    }
    assert_eq!(order("min-md"), order("md"));
  }

  #[test]
  fn min_and_max_never_both_match() {
    let viewport = Viewport::new((600, 400));
    let matches = |token: &str| {
      Breakpoint::parse(token)
        .unwrap()
        .matches(viewport, &Default::default())
    };

    assert!(!matches("min-[600.5px]"));
    assert!(matches("max-[600.5px]"));
  }

  #[test]
  fn test_split_variant_ignores_colons_in_arbitrary_values() {
    assert_eq!(split_variant("sm:mt-0"), Some(("sm", "mt-0")));
    assert_eq!(split_variant("sm:hover:mt-0"), Some(("sm", "hover:mt-0")));
    assert_eq!(split_variant("mt-0"), None);
    assert_eq!(
      split_variant("mask-[url('https://example.com/a.svg')]"),
      None
    );
    assert_eq!(split_variant("grid-cols-[repeat(2,minmax(0,1fr))]"), None);
    assert_eq!(split_variant("[mask:foo]"), None);
    assert_eq!(
      split_variant("md:mask-[url('https://example.com/a.svg')]"),
      Some(("md", "mask-[url('https://example.com/a.svg')]"))
    );
    assert_eq!(split_variant(r#"content-['a:b]']"#), None);
    assert_eq!(split_variant(r#"content-["a\":b"]"#), None);
  }
}
