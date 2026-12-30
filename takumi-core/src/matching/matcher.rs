//! Matching a selector against the elements of a tree.
//!
//! A selector that combines compounds is a search: for some ancestor or earlier sibling, and in
//! `:has()` for some descendant or later sibling. Each combinator remembers how far its search has
//! gone, so that it tests no element twice on the way down the tree, as Blink's
//! `CheckPseudoHasCacheScope` does for `:has()`. It keeps where the search stands, and not an answer
//! for each element.

use std::{
  borrow::Cow,
  cell::OnceCell,
  mem::{replace, take},
  slice::from_ref,
};

use rustc_hash::FxHashMap;
use selectors::{
  attr::{
    AttrSelectorOperator, CaseSensitivity, NamespaceConstraint, ParsedAttrSelectorOperation,
    ParsedCaseSensitivity,
  },
  parser::{Combinator, Component, NthSelectorData, Selector},
};

use super::element::{ArenaElement, StyleArena, StyleNode, text_of};
use crate::style::rules::selector::{Ident, SelectorImpl};

/// A part of a selector in match order: its compounds from right to left.
type Components<'s> = &'s [Component<SelectorImpl>];

/// A combinator, and the components it leads to.
type Step<'a> = (&'a Component<SelectorImpl>, Components<'a>);

/// What is known at each combinator, or `:nth-child(of)`, apart for one inside a `:has()`, where
/// another `:has()` matches nothing.
type Places<T> = FxHashMap<(*const Component<SelectorImpl>, bool), Known<T>>;

struct Known<T> {
  /// The scope it holds in, where the selector reads one.
  scope: Option<Option<usize>>,
  value: T,
}

/// The ancestors a search went through.
#[derive(Clone, Copy, Default)]
struct Ancestors {
  /// Neither this element nor an ancestor of it matches.
  clear: Option<usize>,
  hit: Option<usize>,
}

/// The elements a search went through in tree order.
#[derive(Clone, Copy)]
struct Run {
  /// No element between `from` and `to` matches.
  from: usize,
  to: usize,
  /// Whether `to` matches. Otherwise it was not tested.
  hit: bool,
}

impl Run {
  /// Whether it stays beside a run of `length` elements. Only a search that spans both asks for it
  /// again, so forgetting the shorter ones repeats a test once for each time a search doubles.
  fn outweighs(self, length: usize) -> bool {
    self.length() > 2 * length
  }

  fn length(self) -> usize {
    self.to - self.from
  }
}

/// Which children of one parent match, as far as they were tested, so that nested `:nth-child(of)`
/// do not test one again however they go through them.
struct Matching {
  /// How many children were tested, from the first on.
  tested: usize,
  /// The child to test next.
  next: usize,
  matches: usize,
  /// A bit for each tested child, with how many match before each word.
  words: Vec<(u64, usize)>,
}

impl Matching {
  fn push(&mut self, matches: bool) {
    if self.tested.is_multiple_of(64) {
      self.words.push((0, self.matches));
    }
    if let Some((bits, _)) = self.words.last_mut() {
      *bits |= u64::from(matches) << (self.tested % 64);
    }
    self.matches += usize::from(matches);
    self.tested += 1;
  }

  /// How many of the first `children` match, all of them tested.
  fn before(&self, children: usize) -> usize {
    self
      .words
      .get(children / 64)
      .map_or(self.matches, |&(bits, before)| {
        before + (bits & ((1 << (children % 64)) - 1)).count_ones() as usize
      })
  }
}

/// The end of its siblings a search starts from. It looks for the first match from there, which
/// answers for every sibling past it.
#[derive(Clone, Copy)]
enum Side {
  /// For an earlier sibling, from the first on.
  First,
  /// For a later sibling of `:has()`, from the last on.
  Last,
}

impl Side {
  /// Whether a search from there comes by `child` before `bound`.
  fn reaches(self, child: usize, bound: usize) -> bool {
    match self {
      Self::First => child < bound,
      Self::Last => child > bound,
    }
  }
}

/// A search through the children of one parent.
#[derive(Clone, Copy)]
struct Front {
  /// The child it stands at, past every bound when none is left.
  child: usize,
  /// Whether `child` matches. Otherwise it was not tested.
  hit: bool,
}

impl Front {
  /// The child before `bound` that matches, if any, and `None` while one is left to test.
  fn answer(self, side: Side, bound: usize) -> Option<Option<usize>> {
    let is_reached = side.reaches(self.child, bound);

    (self.hit || !is_reached).then_some(is_reached.then_some(self.child))
  }
}

/// What is known of the children of each element on the way down to the last one asked about, by
/// parent.
type Levels<T> = Vec<(usize, T)>;

/// Matches selectors that outlive it, since it knows them by where they are.
pub(super) struct Matcher<'a> {
  arena: &'a StyleArena<'a>,
  /// The element `:scope` matches. Without one it is the root element.
  scope: Option<usize>,
  in_has: bool,
  ancestors: Places<Ancestors>,
  children: Places<Levels<Front>>,
  descendants: Places<Vec<Run>>,
  matching: Places<Levels<Matching>>,
  /// The [`position`] of each element among the siblings of its type.
  positions_of_type: OnceCell<Vec<[usize; 2]>>,
  /// How many times a compound selector was tested at an element.
  #[cfg(test)]
  pub(super) tests: usize,
}

impl<'a> Matcher<'a> {
  pub(super) fn new(arena: &'a StyleArena<'a>) -> Self {
    Self {
      arena,
      scope: None,
      in_has: false,
      ancestors: Places::default(),
      children: Places::default(),
      descendants: Places::default(),
      matching: Places::default(),
      positions_of_type: OnceCell::new(),
      #[cfg(test)]
      tests: 0,
    }
  }

  /// Runs `ask` with `scope` as the element `:scope` matches.
  pub(super) fn within<T>(&mut self, scope: Option<usize>, ask: impl FnOnce(&mut Self) -> T) -> T {
    let outer = replace(&mut self.scope, scope);
    let answer = ask(self);

    self.scope = outer;
    answer
  }

  /// Whether `selector` matches `element`, or the pseudo-element of it the selector ends in.
  pub(super) fn matches(
    &mut self,
    selector: &'a Selector<SelectorImpl>,
    element: ArenaElement<'a>,
  ) -> bool {
    let components = selector.iter_raw_match_order().as_slice();
    let Some((Component::PseudoElement(_), components)) = components.split_first() else {
      return self.matches_complex(components, element);
    };
    let (states, rest) = split_compound(components);

    states.iter().all(holds_of_pseudo_elements)
      && rest.is_some_and(|(_, components)| self.matches_complex(components, element))
  }

  fn matches_any(
    &mut self,
    selectors: &'a [Selector<SelectorImpl>],
    element: ArenaElement<'a>,
  ) -> bool {
    selectors
      .iter()
      .any(|selector| self.matches_complex(selector.iter_raw_match_order().as_slice(), element))
  }

  fn matches_complex(
    &mut self,
    mut components: Components<'a>,
    mut element: ArenaElement<'a>,
  ) -> bool {
    loop {
      self.count_test();

      let mut rest = components.iter();
      let (combinator, place) = loop {
        match rest.next() {
          None => return true,
          Some(place @ Component::Combinator(combinator)) => break (combinator, place),
          Some(component) if !self.matches_simple(component, element) => return false,
          Some(_) => {}
        }
      };

      components = rest.as_slice();
      let next = match combinator {
        Combinator::Child => element.parent_element(),
        Combinator::NextSibling => element.prev_sibling_element(),
        Combinator::Descendant => return self.matches_ancestor(place, components, element),
        Combinator::LaterSibling => {
          return self.matches_earlier_sibling(place, components, element);
        }
        Combinator::PseudoElement | Combinator::SlotAssignment | Combinator::Part => None,
      };
      let Some(next) = next else {
        return false;
      };

      element = next;
    }
  }

  /// Whether `element` leads to the elements `relative` asks for, the selector of a `:has()` from
  /// the combinator after its anchor on. Read from there, it is the same question whatever the
  /// anchor is.
  fn leads_to(&mut self, mut relative: Components<'a>, mut element: ArenaElement<'a>) -> bool {
    while let Some((place, components)) = relative.split_last() {
      let Component::Combinator(Combinator::NextSibling) = place else {
        return match place {
          Component::Combinator(Combinator::Child) => self
            .find_child(
              Side::Last,
              place,
              components,
              (element, element.index),
              None,
            )
            .is_some(),
          Component::Combinator(Combinator::Descendant) => {
            self.matches_descendant(place, components, element)
          }
          Component::Combinator(Combinator::LaterSibling) => {
            self.matches_later_sibling(place, components, element)
          }
          _ => false,
        };
      };
      let Some(sibling) = element.next_sibling_element() else {
        return false;
      };
      let Some(rest) = self.matches_leftmost(components, sibling) else {
        return false;
      };

      (relative, element) = (rest, sibling);
    }
    true
  }

  /// What is left of `components` before their leftmost compound, if `element` matches that.
  fn matches_leftmost(
    &mut self,
    components: Components<'a>,
    element: ArenaElement<'a>,
  ) -> Option<Components<'a>> {
    self.count_test();

    let (rest, compound) = components.split_at(
      components
        .iter()
        .rposition(Component::is_combinator)
        .map_or(0, |combinator| combinator + 1),
    );

    compound
      .iter()
      .all(|component| self.matches_simple(component, element))
      .then_some(rest)
  }

  /// Whether `element` matches the leftmost compound of `components` and leads to the rest.
  fn matches_relative(&mut self, components: Components<'a>, element: ArenaElement<'a>) -> bool {
    self
      .matches_leftmost(components, element)
      .is_some_and(|rest| self.leads_to(rest, element))
  }

  /// Whether an ancestor of `element` matches `components`.
  fn matches_ancestor(
    &mut self,
    place: &'a Component<SelectorImpl>,
    components: Components<'a>,
    element: ArenaElement<'a>,
  ) -> bool {
    let Some(parent) = element.parent_element() else {
      return false;
    };
    let arena = self.arena;
    let key = (&raw const *place, self.in_has);
    let Ancestors { clear, hit } = *known(&mut self.ancestors, key, components, self.scope);
    let is_clear = |ancestor: usize| {
      clear.is_some_and(|clear| ancestor <= clear && clear < arena.nodes[ancestor].end)
    };

    if hit.is_some_and(|hit| hit < element.index && element.index < arena.nodes[hit].end) {
      return true;
    }
    if is_clear(parent.index) {
      return false;
    }

    let mut ancestor = Some(parent);

    while let Some(tested) = ancestor.filter(|tested| !is_clear(tested.index)) {
      if self.matches_complex(components, tested) {
        known(&mut self.ancestors, key, components, self.scope).hit = Some(tested.index);
        return true;
      }
      ancestor = tested.parent_element();
    }
    known(&mut self.ancestors, key, components, self.scope).clear = Some(parent.index);
    false
  }

  /// Whether an earlier sibling of `element` matches `components`.
  ///
  /// The searches among the same siblings go one after another, from the left end of the selector
  /// on, each past what the one before it found. A selector can hold more of them than fit on the
  /// stack.
  fn matches_earlier_sibling(
    &mut self,
    place: &'a Component<SelectorImpl>,
    components: Components<'a>,
    element: ArenaElement<'a>,
  ) -> bool {
    let level = components
      .iter()
      .position(is_tree_combinator)
      .unwrap_or(components.len());

    let chain = (0..level)
      .rev()
      .filter(|&index| is_later_sibling(&components[index]))
      .map(|index| (&components[index], &components[index + 1..]))
      .chain([(place, components)]);

    self.matches_chain(Side::First, (place, components), chain, element)
  }

  /// Whether a later sibling of `element` matches `components` of a `:has()`, as
  /// [`Self::matches_earlier_sibling`] from the right end of the selector on.
  fn matches_later_sibling(
    &mut self,
    place: &'a Component<SelectorImpl>,
    components: Components<'a>,
    element: ArenaElement<'a>,
  ) -> bool {
    let level = components
      .iter()
      .rposition(is_tree_combinator)
      .map_or(0, |combinator| combinator + 1);

    let chain = (level..components.len())
      .filter(|&index| is_later_sibling(&components[index]))
      .map(|index| (&components[index], &components[..index]))
      .chain([(place, components)]);

    self.matches_chain(Side::Last, (place, components), chain, element)
  }

  /// Whether a sibling of `element` answers the last of `chain`, the searches among siblings that
  /// need one another in turn.
  fn matches_chain(
    &mut self,
    side: Side,
    (place, components): Step<'a>,
    chain: impl Iterator<Item = Step<'a>>,
    element: ArenaElement<'a>,
  ) -> bool {
    let arena = self.arena;
    let Some(parent) = arena.nodes[element.index].parent else {
      return false;
    };
    let key = (&raw const *place, self.in_has);
    let levels = known(&mut self.children, key, components, self.scope);

    if let Ok(level) = levels.binary_search_by_key(&parent, |&(parent, _)| parent)
      && let Some(answer) = levels[level].1.answer(side, element.index)
    {
      return answer.is_some();
    }

    let span = (arena.element(parent), element.index);
    let mut found = None;

    for (place, components) in chain {
      found = self.find_child(side, place, components, span, found);
      if found.is_none() {
        return false;
      }
    }
    true
  }

  /// The first child of `parent` from `side` on, `past` the one given and before `bound`, that
  /// matches `components`.
  fn find_child(
    &mut self,
    side: Side,
    place: &'a Component<SelectorImpl>,
    components: Components<'a>,
    (parent, bound): (ArenaElement<'a>, usize),
    past: Option<usize>,
  ) -> Option<usize> {
    let arena = self.arena;
    let key = (&raw const *place, self.in_has);
    let after = |child: usize| match side {
      Side::First => next_child(arena, parent.index, child),
      Side::Last => arena
        .element(child)
        .prev_sibling_element()
        .map_or(0, |child| child.index),
    };
    let mut levels = take(known(&mut self.children, key, components, self.scope));
    let front = level_of(&mut levels, &arena.nodes, parent.index, bound, || Front {
      child: match side {
        Side::First => after(parent.index),
        Side::Last => parent.last_element_child().map_or(0, |child| child.index),
      },
      hit: false,
    });

    if let Some(past) = past
      && !side.reaches(past, front.child)
    {
      front.child = after(past);
    }

    let answer = loop {
      if let Some(answer) = front.answer(side, bound) {
        break answer;
      }
      let child = arena.element(front.child);

      front.hit = match side {
        Side::First => self.matches_complex(components, child),
        Side::Last => self.matches_relative(components, child),
      };
      if !front.hit {
        front.child = after(front.child);
      }
    };

    *known(&mut self.children, key, components, self.scope) = levels;
    answer
  }

  /// Whether a descendant of `element` matches `components` of a `:has()`.
  fn matches_descendant(
    &mut self,
    place: &'a Component<SelectorImpl>,
    components: Components<'a>,
    element: ArenaElement<'a>,
  ) -> bool {
    let arena = self.arena;
    let node = &arena.nodes[element.index];

    if node.first_child.is_none() {
      return false;
    }

    let key = (&raw const *place, self.in_has);
    let mut runs = take(known(&mut self.descendants, key, components, self.scope));
    let next = |after| {
      (after + 1..arena.nodes.len())
        .find(|&index| text_of(arena.nodes[index].node).is_none())
        .unwrap_or(arena.nodes.len())
    };
    let mut end = runs.partition_point(|run| run.from <= element.index);
    let mut start = end;
    let mut run = match end.checked_sub(1).map(|last| runs[last]) {
      Some(known) if element.index < known.to => {
        start -= 1;
        known
      }
      _ => Run {
        from: element.index,
        to: next(element.index),
        hit: false,
      },
    };

    while !run.hit && run.to < node.end {
      if let Some(known) = runs.get(end).filter(|known| known.from < run.to) {
        (run.to, run.hit) = (known.to, known.hit);
        end += 1;
      } else if self.matches_relative(components, arena.element(run.to)) {
        run.hit = true;
      } else {
        run.to = next(run.to);
      }
    }

    runs.splice(start..end, [run]);
    forget_shorter(&mut runs, start);
    *known(&mut self.descendants, key, components, self.scope) = runs;
    run.hit && run.to < node.end
  }

  fn count_test(&mut self) {
    #[cfg(test)]
    {
      self.tests += 1;
    }
  }

  fn matches_simple(
    &mut self,
    component: &'a Component<SelectorImpl>,
    element: ArenaElement<'a>,
  ) -> bool {
    let node = element.node();

    match component {
      Component::ID(id) => node.id() == Some(id.as_ref()),
      Component::Class(class) => element.has_class(class),
      Component::LocalName(name) => node
        .tag_name()
        .is_some_and(|tag| tag.eq_ignore_ascii_case(&name.lower_name)),
      Component::AttributeInNoNamespaceExists {
        local_name_lower, ..
      } => node.attribute(local_name_lower).is_some(),
      Component::AttributeInNoNamespace {
        local_name,
        operator,
        value,
        case_sensitivity,
      } => attribute_matches(element, local_name, *operator, value, *case_sensitivity),
      Component::AttributeOther(selector) => {
        !matches!(selector.namespace(), Some(NamespaceConstraint::Specific(url)) if !url.is_empty())
          && match &selector.operation {
            ParsedAttrSelectorOperation::Exists => {
              node.attribute(&selector.local_name_lower).is_some()
            }
            ParsedAttrSelectorOperation::WithValue {
              operator,
              case_sensitivity,
              value,
            } => attribute_matches(
              element,
              &selector.local_name_lower,
              *operator,
              value,
              *case_sensitivity,
            ),
          }
      }
      Component::ExplicitUniversalType | Component::ExplicitAnyNamespace => true,
      Component::Root => element.is_root(),
      Component::Empty => element.is_empty(),
      Component::Scope | Component::ImplicitScope | Component::ParentSelector => self
        .scope
        .map_or_else(|| element.is_root(), |scope| scope == element.index),
      Component::NonTSPseudoClass(class) => element.matches_pseudo_class(class),
      Component::Is(list) | Component::Where(list) => self.matches_any(list.slice(), element),
      Component::Negation(list) => !self.matches_any(list.slice(), element),
      Component::Nth(nth) if nth.ty.is_of_type() => nth_matches(
        nth,
        self
          .positions_of_type
          .get_or_init(|| positions_of_type(self.arena))[element.index],
      ),
      Component::Nth(nth) => {
        let node = &self.arena.nodes[element.index];
        let total = node
          .parent
          .map_or(1, |parent| self.arena.nodes[parent].child_elements);

        nth_matches(nth, position(element, node.place, total))
      }
      Component::NthOf(nth) => {
        self.matches_nth_of(component, nth.nth_data(), nth.selectors(), element)
      }
      Component::Has(relatives) => {
        // Nesting can put a `:has()` in another, where Blink matches nothing either. A text node is
        // no element, so nothing leads on from one.
        if self.in_has || text_of(node).is_some() {
          return false;
        }
        self.in_has = true;
        let found = relatives.iter().any(|relative| {
          relative
            .selector
            .iter_raw_match_order()
            .as_slice()
            .split_last()
            .is_some_and(|(_anchor, relative)| self.leads_to(relative, element))
        });
        self.in_has = false;
        found
      }
      Component::Combinator(_)
      | Component::RelativeSelectorAnchor
      | Component::ExplicitNoNamespace
      | Component::DefaultNamespace(_)
      | Component::Namespace(..)
      | Component::Slotted(_)
      | Component::Part(_)
      | Component::Host(_)
      | Component::Invalid(_)
      | Component::PseudoElement(_) => false,
    }
  }

  /// Whether `element` matches one of `selectors` and `nth` takes its place among the siblings that
  /// do.
  fn matches_nth_of(
    &mut self,
    place: &'a Component<SelectorImpl>,
    nth: &NthSelectorData,
    selectors: &'a [Selector<SelectorImpl>],
    element: ArenaElement<'a>,
  ) -> bool {
    let arena = self.arena;
    let node = &arena.nodes[element.index];
    let is_text = text_of(node.node).is_some();
    let Some(parent) = node.parent else {
      return self.matches_any(selectors, element) && nth_matches(nth, [1, 1]);
    };
    let key = (&raw const *place, self.in_has);
    let mut levels = take(known(&mut self.matching, key, from_ref(place), self.scope));
    let matching = level_of(&mut levels, &arena.nodes, parent, element.index, || {
      Matching {
        tested: 0,
        next: next_child(arena, parent, parent),
        matches: 0,
        words: Vec::new(),
      }
    });
    let mut test_first = |matching: &mut Matching, children: usize| {
      while matching.tested < children {
        let child = matching.next;

        matching.push(self.matches_any(selectors, arena.element(child)));
        matching.next = next_child(arena, parent, child);
      }
    };

    test_first(matching, node.place + usize::from(!is_text));
    let before = matching.before(node.place);
    let is_counted = !is_text && matching.before(node.place + 1) > before;

    if is_counted && nth.ty.is_from_end() || is_text {
      test_first(matching, arena.nodes[parent].child_elements);
    }
    let total = matching.matches;

    *known(&mut self.matching, key, from_ref(place), self.scope) = levels;
    (is_counted || is_text && self.matches_any(selectors, element))
      && nth_matches(nth, position(element, before, total))
  }
}

/// Whether `component` leads to another level of the tree.
fn is_tree_combinator(component: &Component<SelectorImpl>) -> bool {
  matches!(
    component,
    Component::Combinator(Combinator::Child | Combinator::Descendant)
  )
}

fn is_later_sibling(component: &Component<SelectorImpl>) -> bool {
  matches!(component, Component::Combinator(Combinator::LaterSibling))
}

/// The compound `components` start with, and the combinator after it with what that leads to.
fn split_compound(
  components: Components<'_>,
) -> (
  Components<'_>,
  Option<(&Component<SelectorImpl>, Components<'_>)>,
) {
  let end = components
    .iter()
    .position(Component::is_combinator)
    .unwrap_or(components.len());
  let (compound, rest) = components.split_at(end);

  (compound, rest.split_first())
}

/// Whether `component` matches every pseudo-element. None is in a state, so only a negation does.
fn holds_of_pseudo_elements(component: &Component<SelectorImpl>) -> bool {
  let holds = |selector: &Selector<SelectorImpl>| {
    selector
      .iter_raw_match_order()
      .all(holds_of_pseudo_elements)
  };

  match component {
    Component::Negation(list) => !list.slice().iter().all(holds),
    Component::Is(list) | Component::Where(list) => list.slice().iter().any(holds),
    _ => false,
  }
}

/// Whether what `components` match depends on the element `:scope` matches.
fn reads_scope(components: Components<'_>) -> bool {
  let any = |selectors: &[Selector<SelectorImpl>]| {
    selectors
      .iter()
      .any(|selector| reads_scope(selector.iter_raw_match_order().as_slice()))
  };

  components.iter().any(|component| match component {
    Component::Scope | Component::ImplicitScope | Component::ParentSelector => true,
    Component::Is(list) | Component::Where(list) | Component::Negation(list) => any(list.slice()),
    Component::NthOf(nth) => any(nth.selectors()),
    Component::Has(relatives) => relatives
      .iter()
      .any(|relative| any(from_ref(&relative.selector))),
    _ => false,
  })
}

/// What `places` know at `key`, where `components` are searched for in `scope`.
fn known<'p, T: Default>(
  places: &'p mut Places<T>,
  key: (*const Component<SelectorImpl>, bool),
  components: Components<'_>,
  scope: Option<usize>,
) -> &'p mut T {
  let known = places.entry(key).or_insert_with(|| Known {
    scope: reads_scope(components).then_some(scope),
    value: T::default(),
  });

  if known.scope.is_some_and(|known| known != scope) {
    known.scope = Some(scope);
    known.value = T::default();
  }
  &mut known.value
}

/// What `levels` know of the children of `parent`, `initial` if nothing yet, once they forget the
/// parents before `asker`, one of those children or `parent` itself.
fn level_of<'l, T>(
  levels: &'l mut Levels<T>,
  nodes: &[StyleNode<'_>],
  parent: usize,
  asker: usize,
  initial: impl FnOnce() -> T,
) -> &'l mut T {
  let mut at = levels.partition_point(|&(known, _)| known < parent);

  while at > 0 && nodes[levels[at - 1].0].end <= parent {
    at -= 1;
    levels.remove(at);
  }
  if levels.get(at).is_none_or(|&(known, _)| known != parent) {
    levels.insert(at, (parent, initial()));
  }
  while levels
    .get(at + 1)
    .is_some_and(|&(known, _)| nodes[known].end <= asker)
  {
    levels.remove(at + 1);
  }
  &mut levels[at].1
}

/// Drops the runs beside the one at `at` that a longer one makes not worth keeping.
fn forget_shorter(runs: &mut Vec<Run>, mut at: usize) {
  let mut longest = runs[at].length();

  for index in (0..at).rev() {
    if runs[index].outweighs(longest) {
      longest = runs[index].length();
    } else {
      runs.remove(index);
      at -= 1;
    }
  }
  longest = 0;
  while let Some(&run) = runs.get(at + 1) {
    if run.outweighs(longest) {
      longest = run.length();
      at += 1;
    } else {
      runs.remove(at + 1);
    }
  }
}

/// The child of `parent` after another one, or after `parent` itself its first, `usize::MAX`
/// without one.
fn next_child(arena: &StyleArena<'_>, parent: usize, after: usize) -> usize {
  let after = arena.element(after);

  if after.index == parent {
    after.first_element_child()
  } else {
    after.next_sibling_element()
  }
  .map_or(usize::MAX, |child| child.index)
}

fn attribute_matches(
  element: ArenaElement<'_>,
  name: &Ident,
  operator: AttrSelectorOperator,
  value: &Ident,
  case_sensitivity: ParsedCaseSensitivity,
) -> bool {
  let case_sensitivity = match case_sensitivity {
    ParsedCaseSensitivity::CaseSensitive | ParsedCaseSensitivity::ExplicitCaseSensitive => {
      CaseSensitivity::CaseSensitive
    }
    ParsedCaseSensitivity::AsciiCaseInsensitive
    | ParsedCaseSensitivity::AsciiCaseInsensitiveIfInHtmlElementInHtmlDocument => {
      CaseSensitivity::AsciiCaseInsensitive
    }
  };

  element
    .node()
    .attribute(name)
    .is_some_and(|attribute| operator.eval_str(attribute, value, case_sensitivity))
}

/// The place of `element` from the first and from the last of `total` siblings, `before` of which
/// come before it.
fn position(element: ArenaElement<'_>, before: usize, total: usize) -> [usize; 2] {
  // A text node is matched, but no sibling counts it.
  let counted = usize::from(text_of(element.node()).is_none());

  [before + 1, total - before - counted + 1]
}

fn positions_of_type(arena: &StyleArena<'_>) -> Vec<[usize; 2]> {
  fn kind<'n>(node: &StyleNode<'n>) -> (Option<usize>, Option<Cow<'n, str>>) {
    let tag = node.node.tag_name().map(|tag| {
      if tag.bytes().any(|byte| byte.is_ascii_uppercase()) {
        Cow::Owned(tag.to_ascii_lowercase())
      } else {
        Cow::Borrowed(tag)
      }
    });
    (node.parent, tag)
  }

  let mut totals: FxHashMap<_, usize> = FxHashMap::default();
  let before: Vec<usize> = arena
    .nodes
    .iter()
    .map(|node| {
      let total = totals.entry(kind(node)).or_default();
      let before = *total;

      *total += usize::from(text_of(node.node).is_none());
      before
    })
    .collect();

  before
    .into_iter()
    .enumerate()
    .map(|(index, before)| {
      position(
        arena.element(index),
        before,
        totals[&kind(&arena.nodes[index])],
      )
    })
    .collect()
}

fn nth_matches(nth: &NthSelectorData, [first, last]: [usize; 2]) -> bool {
  let takes =
    |place: usize| i32::try_from(place).is_ok_and(|place| nth.an_plus_b.matches_index(place));

  if nth.ty.is_only() {
    first == 1 && last == 1
  } else if nth.ty.is_from_end() {
    takes(last)
  } else {
    takes(first)
  }
}

#[cfg(test)]
mod tests {
  use std::iter::successors;

  use cssparser::Parser;
  use selectors::{SelectorList, parser::ParseRelative};

  use super::*;
  use crate::{
    layout::node::Node,
    matching::MatchRoot,
    resources::cache::Cache,
    style::{StyleSheet, rules::selector::TakumiSelectorParser},
  };

  fn element(tag: &str, children: impl Into<Vec<Node>>) -> Node {
    Node::container(children).with_tag_name(tag)
  }

  /// How many elements under `root` the first rule of `css` matches, how many compounds that
  /// tested, and how many searches are remembered after it.
  fn work(root: &Node, css: &str) -> (usize, usize, usize) {
    let sheet = StyleSheet::parse(css).expect("stylesheet parses");
    let selectors = sheet.rules()[0].selectors.slice();
    let cache = Cache::default();
    let arena = StyleArena::new(root, None, MatchRoot::Element, cache.tailwind());
    let mut matcher = Matcher::new(&arena);
    let matched = (0..arena.nodes.len())
      .filter(|&index| matcher.matches_any(selectors, arena.element(index)))
      .count();
    let kept = matcher.ancestors.len()
      + (matcher.children.values())
        .map(|known| known.value.len())
        .sum::<usize>()
      + (matcher.descendants.values())
        .map(|known| known.value.len())
        .sum::<usize>();

    (matched, matcher.tests, kept)
  }

  #[test]
  fn nested_rules_test_each_ancestor_once() {
    let mut root = element("b", []);
    for _ in 0..60 {
      root = element("i", [root]);
    }
    let nested = |rule: &str, levels: usize| {
      format!(
        "{rule} {{ {} & b {{ color: red }} {}",
        "& * { ".repeat(levels),
        "}".repeat(levels + 1)
      )
    };
    let rules = |css: &str| {
      let sheet = StyleSheet::parse(css).expect("stylesheet parses");
      sheet.rules().len()
    };

    for (rule, matched) in [("u", 0), ("i", 1)] {
      let css = nested(rule, 8);
      assert_eq!(rules(&css), 1);
      let (found, tests, kept) = work(&root, &css);

      assert_eq!(found, matched);
      assert!(tests <= 61 * 20, "{tests} tests");
      assert!(kept <= 10);
    }
  }

  #[test]
  fn searches_test_each_element_once_for_each_compound() {
    let list = |depth: usize, width: usize| {
      successors(Some(element("i", [])), |inner| {
        let mut items: Vec<Node> = (0..width)
          .map(|_| element("li", [element("u", [])]))
          .collect();
        items[width / 2] = element("li", [inner.clone()]);
        Some(element("ul", items))
      })
      .nth(depth)
      .expect("a list")
    };
    // The search for an `i` ends below each `p` before the one above it starts.
    let post_order = successors(Some(element("u", [])), |inner| {
      let small = element("p", [element("u", []), element("b", [])]);
      Some(element("p", [inner.clone(), small, element("b", [])]))
    })
    .nth(200)
    .expect("a chain");

    for (root, selector, compounds) in [
      (list(1, 2000), "li:has(~ li q + u s)", 5),
      (list(1, 2000), "q ~ li ~ li", 3),
      (list(40, 40), "li:has(~ li u q)", 4),
      (list(40, 40), "q ~ li ~ li", 3),
      (list(40, 40), "li:nth-last-child(2n of li:has(> q)) ~ li", 4),
      (
        list(1, 200),
        "li:nth-child(n of :nth-child(n of :nth-last-child(n of :nth-child(n of :nth-child(n of *)))))",
        6,
      ),
      (post_order, "p:has(i) > b", 3),
    ] {
      let mut elements = 0;
      let mut stack = vec![&root];
      while let Some(node) = stack.pop() {
        elements += 1;
        stack.extend(node.children().into_iter().flatten());
      }
      let (_, tests, kept) = work(&root, &format!("{selector} {{ color: red }}"));

      assert!(
        tests <= 3 * compounds * elements,
        "{selector}: {tests} tests of {elements} elements"
      );
      assert!(kept <= 200, "{selector}: {kept} kept");
    }
  }

  #[test]
  fn sibling_combinators_do_not_nest_on_the_stack() {
    let length = 5000;
    let chain = |combinator: &str| vec!["i"; length].join(combinator);

    for (selector, matched) in [
      (chain(" + "), 1),
      (chain(" ~ "), 1),
      (format!("i:has(+ {})", chain(" + ")), 1),
      (format!("i:has(~ {})", chain(" ~ ")), 1),
      (format!("u ~ {}", chain(" ~ ")), 0),
    ] {
      let count = if selector.contains(":has") {
        length + 1
      } else {
        length
      };
      let root = element("ul", vec![element("i", []); count]);
      let mut parser = Parser::new(&selector);
      // As a parser without a limit on combinators leaves it.
      let list = SelectorList::parse(&TakumiSelectorParser, &mut parser, ParseRelative::No)
        .expect("selector parses");
      let cache = Cache::default();
      let arena = StyleArena::new(&root, None, MatchRoot::Element, cache.tailwind());
      let mut matcher = Matcher::new(&arena);
      // Only the ends of the list, as each element has all of the compounds to go through.
      let found = [1, 2, count - 1, count]
        .into_iter()
        .filter(|&index| matcher.matches(&list.slice()[0], arena.element(index)))
        .count();

      assert_eq!(found, matched);
    }
  }

  #[test]
  fn many_selectors_keep_no_answer_for_each_element() {
    let root = element(
      "ul",
      (0..200)
        .map(|_| element("li", [element("u", [])]))
        .collect::<Vec<_>>(),
    );
    let selectors = vec![":has(i), q ~ li, q li"; 50].join(",");
    let (matched, _, kept) = work(&root, &format!("li:not({selectors}) {{ color: red }}"));

    assert_eq!(matched, 200);
    assert!(kept <= 50 * 4, "{kept} kept");
  }

  /// What `components` match by their definition, going through every element at each combinator.
  fn plain<'a>(
    arena: &'a StyleArena<'a>,
    components: Components<'a>,
    element: ArenaElement<'a>,
    anchor: Option<usize>,
  ) -> bool {
    let (compound, rest) = split_compound(components);
    let any = |selectors: &'a [Selector<SelectorImpl>]| {
      selectors.iter().any(|selector| {
        plain(
          arena,
          selector.iter_raw_match_order().as_slice(),
          element,
          anchor,
        )
      })
    };
    let holds = |component: &'a Component<SelectorImpl>| match component {
      Component::Is(list) => any(list.slice()),
      Component::Negation(list) => !any(list.slice()),
      Component::RelativeSelectorAnchor => anchor == Some(element.index),
      Component::Has(relatives) => (0..arena.nodes.len()).any(|index| {
        relatives.iter().any(|relative| {
          plain(
            arena,
            relative.selector.iter_raw_match_order().as_slice(),
            arena.element(index),
            Some(element.index),
          )
        })
      }),
      _ => Matcher::new(arena).matches_simple(component, element),
    };
    let parents = successors(element.parent_element(), ArenaElement::parent_element);
    let siblings = successors(
      element.prev_sibling_element(),
      ArenaElement::prev_sibling_element,
    );
    let reached: Vec<_> = match rest {
      None => return compound.iter().all(holds),
      Some((Component::Combinator(Combinator::Child), _)) => parents.take(1).collect(),
      Some((Component::Combinator(Combinator::Descendant), _)) => parents.collect(),
      Some((Component::Combinator(Combinator::NextSibling), _)) => siblings.take(1).collect(),
      Some(_) => siblings.collect(),
    };

    compound.iter().all(holds)
      && rest.is_some_and(|(_, left)| {
        reached
          .into_iter()
          .any(|element| plain(arena, left, element, anchor))
      })
  }

  #[test]
  fn searches_find_what_going_through_every_element_finds() {
    let mut state = 1u64;
    let mut below = |limit: usize| {
      state = state
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
      (state >> 33) as usize % limit
    };
    let combinators = [" ", " > ", " + ", " ~ "];
    let mut matched = 0;

    for _ in 0..60 {
      let mut nodes: Vec<Node> = Vec::new();
      for _ in 0..40 {
        // The latest nodes become the children of the next one.
        let children = nodes.split_off(nodes.len() - below(nodes.len().min(4) + 1));
        nodes.push(element(["a", "b", "i"][below(3)], children));
      }
      let root = element("a", nodes);
      let cache = Cache::default();
      let arena = StyleArena::new(&root, None, MatchRoot::Element, cache.tailwind());
      let mut complex = |leaves: &[String], lengths: usize| {
        let mut selector = leaves[below(leaves.len())].clone();
        for _ in 0..below(lengths) {
          selector += combinators[below(4)];
          selector += &leaves[below(leaves.len())];
        }
        selector
      };
      let mut leaves: Vec<String> = ["a", "b", "i", "*"].map(String::from).to_vec();

      for wrapper in [":is", ":not", ":has", ":has", ":not"] {
        let inner = complex(
          &leaves[..if wrapper == ":has" { 4 } else { leaves.len() }],
          4,
        );
        let lead = if wrapper == ":has" {
          ["", "> ", "+ ", "~ "][inner.len() % 4]
        } else {
          ""
        };
        leaves.push(format!("{wrapper}({lead}{inner})"));
      }
      for _ in 0..20 {
        let selector = complex(&leaves, 4);
        let sheet =
          StyleSheet::parse(&format!("{selector} {{ color: red }}")).expect("stylesheet parses");
        let selectors = sheet.rules()[0].selectors.slice();
        let mut matcher = Matcher::new(&arena);

        for index in 0..arena.nodes.len() {
          let element = arena.element(index);
          let expected = plain(
            &arena,
            selectors[0].iter_raw_match_order().as_slice(),
            element,
            None,
          );

          matched += usize::from(expected);
          assert_eq!(
            matcher.matches(&selectors[0], element),
            expected,
            "{selector}"
          );
        }
      }
    }
    assert!(matched > 1000);
  }
}
