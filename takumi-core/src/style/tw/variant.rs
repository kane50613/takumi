//! Tailwind's variants, such as `md:`, `first:`, and `before:`: the conditions a utility applies
//! under, and where they sort it.

use std::{cmp::Ordering, collections::HashMap, sync::Arc};

use cssparser::Parser;
use selectors::parser::{Component, ParseRelative, Selector, SelectorList};

use super::{
  extract_arbitrary_value, is_ident,
  rule::TwSelector,
  table::{theme_variable, variant},
  value::find_top_level,
};
use crate::{
  resources::cache::{Allocation, HeapSize},
  style::{
    FromCssStr, Length, ToCss,
    rules::{
      media_query::{ContainerQuery, MediaQueryList, is_media_length, viewport_width_matches},
      selector::{
        PseudoClass, PseudoElement, SelectorImpl, TakumiSelectorParser, count_combinators,
      },
      supports::parse_supports_condition,
    },
    values::number,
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

    let width = theme_variable(&format!("--breakpoint-{value}"))
      .as_deref()
      .and_then(|width| Length::from_css_str(width).ok());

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
  pub(super) fn order(&self) -> BreakpointOrder {
    let at_least = !self.below;
    let width = self
      .width
      .as_ref()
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
pub(super) struct WidthOrder {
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

  bucket(a).cmp(&bucket(z)).then_with(|| {
    let (left, right) = (leading_number(a), leading_number(z));

    // Tailwind compares by text when either has no number, which contradicts itself among three.
    match left.partial_cmp(&right) {
      Some(order) if ascending => order,
      Some(order) => order.reverse(),
      None => left.is_nan().cmp(&right.is_nan()).then_with(|| a.cmp(z)),
    }
  })
}

/// JavaScript's `parseFloat`: the number `text` starts with, `NaN` without one.
fn leading_number(text: &str) -> f64 {
  number::read(text.as_bytes()).map_or(f64::NAN, |(number, _)| number)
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
      None => theme_variable(&format!("--container-{value}"))?.into_owned(),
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
    let state = variant
      .strip_prefix("group-")
      .or_else(|| variant.strip_prefix("peer-"))
      .unwrap_or(variant);
    let state = split_top_level(state, b'/').map_or(state, |(name, _)| name);
    waits |= UNREACHED_STATES.contains(&state);
    utility = rest;
  }

  (utility.trim_matches('!'), waits)
}

/// A condition and the order Tailwind gives its variant.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Variant {
  Breakpoint(Breakpoint),
  Container(ContainerVariant),
  Media(String, u8),
  Structural { pseudo_class: String, rank: u8 },
  Arbitrary(String),
  Nesting(String),
  PseudoElement(PseudoElement, u8),
}

impl Variant {
  pub(super) fn parse(token: &str) -> Option<Self> {
    if token.starts_with('@') {
      return ContainerVariant::parse(token).map(Self::Container);
    }
    if let Some(selector) = extract_arbitrary_value(token) {
      let selector = selector.trim();
      if let Some(media) = selector.strip_prefix("@media") {
        return Some(Self::Media(media.trim().into(), 0));
      }
      if let Some(query) = selector.strip_prefix("@supports") {
        return supports(query.trim(), false, 0);
      }
      if selector.is_empty() || selector.starts_with(['>', '+', '~', '@']) {
        return None;
      }
      return Some(
        if let Some(compound) = selector
          .strip_prefix('&')
          .filter(|s| s.starts_with([':', '.', '#', '[']))
        {
          Self::Arbitrary(compound.to_owned())
        } else if selector.contains('&') {
          Self::Nesting(selector.into())
        } else {
          Self::Arbitrary(format!(":is({selector})"))
        },
      );
    }

    if let Some((rank, pattern)) = variant(token) {
      match pattern {
        "&::before" => return Some(Self::PseudoElement(PseudoElement::Before, rank)),
        "&::after" => return Some(Self::PseudoElement(PseudoElement::After, rank)),
        _ => {}
      }
      if let Some(query) = pattern.strip_prefix("@media ") {
        return Some(Self::Media(query.into(), rank));
      }
      if !pattern.contains("{}") && !pattern.contains("{marker}") {
        return Some(Self::Structural {
          pseudo_class: pattern.into(),
          rank,
        });
      }
    }
    let bare = token.trim_start_matches("not-");
    let depth = (token.len() - bare.len()) / 4;
    if depth > 0 {
      let (rank, _) = variant("not")?;
      if let Some((_, pattern)) = variant(bare)
        && let Some(query) = pattern.strip_prefix("@media ")
      {
        return Some(Self::Media(
          if depth % 2 == 1 {
            format!("not {query}")
          } else {
            query.to_owned()
          },
          rank,
        ));
      }
      if let Some(mut breakpoint) = Breakpoint::parse(bare)
        && breakpoint.width.is_some()
      {
        breakpoint.below ^= depth % 2 == 1;
        return Some(Self::Breakpoint(breakpoint));
      }
    }
    if let Some(value) = bare.strip_prefix("supports-") {
      let (rank, _) = variant(if depth > 0 { "not" } else { "supports" })?;
      let value = extract_arbitrary_value(value).unwrap_or_else(|| value.into());
      let query = if value.starts_with('(') {
        value.into_owned()
      } else if value.contains(':') {
        format!("({value})")
      } else {
        let (_, pattern) = variant("supports")?;
        pattern.strip_prefix("@supports ")?.replace("{}", &value)
      };
      return supports(&query, depth % 2 == 1, rank);
    }

    let (selector, mut modifier) =
      split_top_level(token, b'/').map_or((token, None), |(selector, name)| (selector, Some(name)));

    if let Some((rank, pseudo_class)) = selector_pattern(selector, &mut modifier, 0)
      && modifier.is_none()
    {
      return Some(Self::Structural { pseudo_class, rank });
    }
    Breakpoint::parse(token).map(Self::Breakpoint)
  }
}

fn supports(query: &str, negative: bool, rank: u8) -> Option<Variant> {
  let matches = parse_supports_condition(&mut Parser::new(query)).unwrap_or(false);
  (matches != negative).then(|| Variant::Structural {
    pseudo_class: "&".into(),
    rank,
  })
}

/// The selector of `token` with `&` for the element, and where it sorts. A compound such as `not-` or
/// `group-` wraps the variant after it, past [`MAX_COMPOUNDS`] of them none. The marker of a `group-`
/// or `peer-` has the name in `modifier`, the innermost one's, and stands in either attribute.
fn selector_pattern(
  token: &str,
  modifier: &mut Option<&str>,
  compounds: usize,
) -> Option<(u8, String)> {
  if let Some((root, rest)) = token.split_once('-')
    && let Some((rank, pattern)) = variant(root)
    && let Some(pattern) = pattern.strip_prefix('~')
  {
    if compounds == MAX_COMPOUNDS {
      return None;
    }

    let (_, inner) = selector_pattern(rest, modifier, compounds + 1)?;

    if !pattern.contains("{marker}") {
      let inner = match inner.strip_prefix('&') {
        Some(compound) => compound.to_owned(),
        None => inner.replace('&', "*"),
      };

      return Some((rank, pattern.replace("{}", &inner)));
    }

    let marker = match modifier.take() {
      Some(name) if is_ident(name) => format!("{root}/{name}"),
      Some(_) => return None,
      None => root.to_owned(),
    };
    let marker = format!(":where([class~=\"{marker}\"],[tw~=\"{marker}\"])");

    return (inner.matches('&').count() == 1).then(|| {
      (
        rank,
        pattern.replace("{marker}", &inner.replace('&', &marker)),
      )
    });
  }

  if let Some(value) = extract_arbitrary_value(token) {
    return (compounds > 0 && !value.is_empty() && !value.starts_with('@')).then(|| {
      let is_relative = value.contains('&') || value.starts_with(['>', '~', '+']);

      (
        0,
        if is_relative {
          value.into_owned()
        } else {
          format!("&:is({value})")
        },
      )
    });
  }
  if let Some((rank, pattern)) = variant(token) {
    return (!pattern.starts_with('@') && !pattern.contains("::") && !pattern.contains('{'))
      .then(|| (rank, pattern.to_owned()));
  }

  token.rmatch_indices('-').find_map(|(at, _)| {
    let (rank, pattern) = variant(&token[..at])?;
    let raw = &token[at + 1..];
    let (bracket, named) = pattern.split_once('\t').unwrap_or((pattern, pattern));

    if !pattern.contains("{}") || pattern.starts_with(['@', '~']) {
      return None;
    }

    let pattern = match extract_arbitrary_value(raw) {
      Some(value) if bracket.contains('[') => bracket.replace("{}", &attribute_value(&value)),
      Some(value) => bracket.replace("{}", &value),
      None if named.contains("nth-") && raw.parse::<u32>().ok()?.to_string() != raw => return None,
      None => named.replace("{}", is_ident(raw).then_some(raw)?),
    };

    Some((rank, pattern))
  })
}

/// How many compounds [`selector_pattern`] follows.
const MAX_COMPOUNDS: usize = 16;

fn attribute_value(value: &str) -> String {
  let Some((name, raw)) = value.split_once('=') else {
    return value.into();
  };
  if raw.starts_with(['\'', '"']) {
    return value.into();
  }
  let (raw, flag) = raw.strip_suffix(" i").map_or((raw, ""), |raw| (raw, " i"));
  format!("{name}=\"{}\"{flag}", raw.replace('"', "\\\""))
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
  ranks: u128,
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
  pub(super) fn push(&mut self, item: Variant) -> Option<()> {
    match item {
      Variant::Breakpoint(breakpoint) => self.breakpoint.push(breakpoint),
      Variant::Container(container) => self.container.push(container),
      Variant::Media(query, rank) => {
        self
          .media
          .push(MediaQueryList::parse(&mut Parser::new(&query)).ok()?);
        self.ranks |= 1 << rank;
      }
      Variant::Structural { pseudo_class, rank } => {
        if let Some(compound) = pseudo_class.strip_prefix('&') {
          self.push_pseudo_class(compound);
        } else {
          if self.pseudo_element.is_some() {
            return None;
          }
          self.nesting.push(pseudo_class);
          self.reaches = true;
        }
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
      Variant::PseudoElement(pseudo_element, rank) => {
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
      let copies = count_utility(variant.replace_parent_selector(&stand_in).slice(), id);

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
      late: (self.ranks >> 64) as u64,
      container: descending(
        self
          .container
          .iter()
          .map(|container| container.order.clone()),
      ),
      breakpoint: descending(self.breakpoint.iter().map(Breakpoint::order)),
      ranks: self.ranks as u64,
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
  late: u64,
  /// Approximate: several container variants sort by their latest first, where Tailwind's variant
  /// bit set gives each group one bit.
  container: Vec<WidthOrder>,
  breakpoint: Vec<BreakpointOrder>,
  ranks: u64,
}

impl VariantOrder {
  pub(super) fn heap_bytes(&self) -> usize {
    let Self {
      arbitrary,
      late: _,
      container,
      breakpoint,
      ranks: _,
    } = self;

    arbitrary.allocated_bytes()
      + arbitrary.iter().map(String::capacity).sum::<usize>()
      + container.allocated_bytes()
      + container
        .iter()
        .map(|order| order.width.len())
        .sum::<usize>()
      + breakpoint.allocated_bytes()
      + breakpoint
        .iter()
        .map(|(order, token)| order.width.len() + token.heap_bytes())
        .sum::<usize>()
  }
}

fn parse_selector(selector: &str, relative: ParseRelative) -> Option<SelectorList<SelectorImpl>> {
  SelectorList::parse(&TakumiSelectorParser, &mut Parser::new(selector), relative).ok()
}

/// Whether `selector`'s subject compound is `&` itself, so it matches only what `&` does.
fn subject_is_parent(selector: &Selector<SelectorImpl>) -> bool {
  selector
    .iter()
    .any(|component| matches!(component, Component::ParentSelector))
}

fn count_utility(selectors: &[Selector<SelectorImpl>], id: u64) -> usize {
  selectors
    .iter()
    .map(|selector| count_utility_in_selector(selector, id))
    .sum()
}

fn count_utility_in_selector(selector: &Selector<SelectorImpl>, id: u64) -> usize {
  selector
    .iter_raw_match_order()
    .map(|component| match component {
      Component::NonTSPseudoClass(PseudoClass::Utility(found)) if *found == id => 1,
      Component::Negation(list) | Component::Is(list) | Component::Where(list) => {
        count_utility(list.slice(), id)
      }
      Component::NthOf(nth) => count_utility(nth.selectors(), id),
      Component::Has(relatives) => relatives
        .iter()
        .map(|relative| count_utility_in_selector(&relative.selector, id))
        .sum(),
      Component::Slotted(inner) | Component::Host(Some(inner)) => {
        count_utility_in_selector(inner, id)
      }
      _ => 0,
    })
    .sum()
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
  let at = find_top_level(token, char::from(separator))?;
  Some((&token[..at], &token[at + 1..]))
}

#[cfg(test)]
mod tests {
  use std::cmp::Ordering;

  use super::{Breakpoint, Variant, Variants, compare_breakpoints, condition, split_variant};
  use crate::{style::rules::selector::PseudoElement, viewport::Viewport};

  /// Widths without a number sort after those with one, whatever their text.
  #[test]
  fn widths_sort_in_one_order() {
    let ordered = [".2/**/", ".5/**/", "/**/0"];

    for (index, left) in ordered.iter().enumerate() {
      for right in &ordered[index + 1..] {
        assert_eq!(compare_breakpoints(left, right, true), Ordering::Less);
        assert_eq!(compare_breakpoints(right, left, true), Ordering::Greater);
      }
    }
  }

  fn pseudo_class(token: &str) -> Option<String> {
    match Variant::parse(token)? {
      Variant::Structural { pseudo_class, .. } => Some(pseudo_class.strip_prefix('&')?.into()),
      Variant::Arbitrary(compound) => Some(compound),
      _ => None,
    }
  }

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
      ("not-enabled", Some(":not(:enabled)")),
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
      ("hover", Some(":hover")),
      ("md", None),
    ] {
      assert_eq!(pseudo_class(variant).as_deref(), expected, "{variant}");
    }
  }

  #[test]
  fn a_not_nests_and_a_long_chain_of_them_is_no_variant() {
    assert_eq!(
      pseudo_class("not-not-first").as_deref(),
      Some(":not(:not(:first-child))")
    );
    assert_eq!(
      pseudo_class("not-not-hover").as_deref(),
      Some(":not(:not(:hover))")
    );

    let chain = format!("{}first", "not-".repeat(200_000));

    assert_eq!(pseudo_class(&chain), None);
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
    assert!(matches!(
      Variant::parse("before"),
      Some(Variant::PseudoElement(PseudoElement::Before, _))
    ));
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
