//! Follow the selector from the subject, or from the anchor of a relative selector.
//! Each search resumes on the heap so neither long chains nor deep trees nest calls.

use std::{borrow::Cow, cell::OnceCell, mem::replace, ptr, slice::from_ref};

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

type Query = (*const Component<SelectorImpl>, bool, Option<usize>);
type CacheByComponent = FxHashMap<(*const Component<SelectorImpl>, bool), Answers>;

struct Search<'a> {
  key: Query,
  left: Components<'a>,
  start: ArenaElement<'a>,
  current: ArenaElement<'a>,
}

impl<'a> Search<'a> {
  fn previous(&self, element: ArenaElement<'a>) -> Option<ArenaElement<'a>> {
    match self.left[0] {
      Component::Combinator(Combinator::Descendant) => element.parent_element(),
      _ => element.prev_sibling_element(),
    }
  }
}

type NthCursor = (Option<usize>, usize);

/// A search may reach just two distant elements. Only visited blocks need storage.
#[derive(Default)]
struct Answers {
  blocks: FxHashMap<usize, (u64, u64)>,
  /// Running forward `:nth-child(of)` cursor `(parent, next_sibling, next_rank)` for the last
  /// parent, with `next_rank == 0` when unset.
  nth_last: (usize, Option<usize>, usize),
  nth_more: Option<Box<FxHashMap<usize, NthCursor>>>,
}

impl Answers {
  fn get(&self, index: usize) -> Option<bool> {
    let (known, hits) = self.blocks.get(&(index / 64))?;
    let bit = 1u64 << (index % 64);
    (known & bit != 0).then_some(hits & bit != 0)
  }

  fn set(&mut self, index: usize, matched: bool) {
    let (known, hits) = self.blocks.entry(index / 64).or_default();
    let bit = 1u64 << (index % 64);
    *known |= bit;
    if matched {
      *hits |= bit;
    }
  }

  fn nth_cursor(&self, parent: usize) -> Option<NthCursor> {
    if self.nth_last.2 != 0 && self.nth_last.0 == parent {
      return Some((self.nth_last.1, self.nth_last.2));
    }
    self
      .nth_more
      .as_deref()
      .and_then(|more| more.get(&parent).copied())
  }

  fn set_nth_cursor(&mut self, parent: usize, next: Option<usize>, rank: usize) {
    if self.nth_last.2 != 0 && self.nth_last.0 != parent {
      self
        .nth_more
        .get_or_insert_with(Default::default)
        .insert(self.nth_last.0, (self.nth_last.1, self.nth_last.2));
    }
    self.nth_last = (parent, next, rank);
  }
}

struct Relative<'a> {
  key: Query,
  relation: &'a Component<SelectorImpl>,
  rest: Components<'a>,
  anchor: ArenaElement<'a>,
  candidate: Option<ArenaElement<'a>>,
  test_candidate: bool,
}

/// The selectors outlive the matcher, which knows each query by its component's address.
pub(super) struct Matcher<'a> {
  arena: &'a StyleArena<'a>,
  scope: Option<usize>,
  in_has: bool,
  pending: Vec<Search<'a>>,
  answers: CacheByComponent,
  scoped: FxHashMap<usize, CacheByComponent>,
  positions_of_type: OnceCell<Vec<[usize; 2]>>,
  #[cfg(test)]
  pub(super) tests: usize,
  #[cfg(test)]
  pub(super) swept: usize,
}

impl<'a> Matcher<'a> {
  pub(super) fn new(arena: &'a StyleArena<'a>) -> Self {
    Self {
      arena,
      scope: None,
      in_has: false,
      pending: Vec::new(),
      answers: FxHashMap::default(),
      scoped: FxHashMap::default(),
      positions_of_type: OnceCell::new(),
      #[cfg(test)]
      tests: 0,
      #[cfg(test)]
      swept: 0,
    }
  }

  /// No later element in tree order can be in a scope rooted here.
  pub(super) fn leave(&mut self, index: usize) {
    self.scoped.remove(&index);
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

  /// A single compound with an implicit scope has the same answer under every strict
  /// ancestor. An explicit scope or another combinator can distinguish them.
  pub(super) fn matches_below(
    &mut self,
    selector: &'a Selector<SelectorImpl>,
    element: ArenaElement<'a>,
  ) -> Option<bool> {
    let [
      compound @ ..,
      Component::Combinator(Combinator::Descendant),
      Component::ImplicitScope,
    ] = selector.iter_raw_match_order().as_slice()
    else {
      return None;
    };
    (!compound.iter().any(Component::is_combinator))
      .then(|| self.matches_complex(compound, element))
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
    // As the search moves left, a prefix stops depending on scope past the last such component.
    let scope = self.scope.and_then(|root| {
      components
        .iter()
        .rev()
        .position(reads_scope)
        .map(|at| (root, at))
    });
    // Every step to the left decreases the element index. Only a direct :scope
    // is compulsory. A :scope inside :is() or :not() need not match.
    let required = scope.and_then(|(root, _)| {
      components
        .iter()
        .rev()
        .position(is_scope)
        .map(|at| (root, at))
    });
    let base = self.pending.len();
    'compound: loop {
      self.count_test();
      let mut matched = true;
      for (index, component) in components.iter().enumerate() {
        match component {
          Component::Combinator(relation @ (Combinator::Child | Combinator::NextSibling)) => {
            let next = if *relation == Combinator::Child {
              element.parent_element()
            } else {
              element.prev_sibling_element()
            };
            if let Some(next) = next {
              element = next;
              self.count_test();
              continue;
            }
          }
          Component::Combinator(Combinator::Descendant | Combinator::LaterSibling) => {
            let left = &components[index..];
            let root = scope.and_then(|(root, at)| (at < left.len()).then_some(root));
            let key = (left.as_ptr(), self.in_has, root);
            self.pending.push(Search {
              key,
              left,
              start: element,
              current: element,
            });
          }
          Component::Combinator(_) => {}
          _ if self.matches_simple(component, element) => continue,
          _ => {}
        }
        matched = false;
        break;
      }

      // Each step along an ancestor or sibling chain asks the same question. Remember
      // its answer for the whole path, including candidates that failed on the way.
      while self.pending.len() > base
        && let Some(mut search) = self.pending.pop()
      {
        let key = search.key;
        if !matched
          && let Some(previous) = search.previous(search.current)
          && required.is_none_or(|(root, at)| at >= search.left.len() || previous.index >= root)
        {
          self.count_step();
          if let Some(hit) = self.answer(key, previous.index) {
            matched = hit;
          } else {
            components = &search.left[1..];
            search.current = previous;
            self.pending.push(search);
            element = previous;
            continue 'compound;
          }
        }
        if search.start.index != search.current.index {
          let mut path = search.start;
          while path.index != search.current.index
            && let Some(previous) = search.previous(path)
          {
            path = previous;
            self.count_step();
            self.remember(key).set(path.index, matched);
          }
        }
      }
      return matched;
    }
  }

  fn key(&self, component: &'a Component<SelectorImpl>) -> Query {
    (
      ptr::from_ref(component),
      self.in_has,
      self.scope.filter(|_| reads_scope(component)),
    )
  }

  fn answer(&self, (component, in_has, root): Query, index: usize) -> Option<bool> {
    let cache = match root {
      Some(index) => self.scoped.get(&index)?,
      None => &self.answers,
    };
    cache.get(&(component, in_has))?.get(index)
  }

  fn remember(&mut self, (component, in_has, root): Query) -> &mut Answers {
    let cache = match root {
      Some(index) => self.scoped.entry(index).or_default(),
      None => &mut self.answers,
    };
    cache.entry((component, in_has)).or_default()
  }

  // A relative selector ends in its anchor. A child can match the next compound
  // itself or, for a descendant combinator, lead to it. The same holds for siblings.
  fn relative(&mut self, parts: Components<'a>, anchor: ArenaElement<'a>) -> bool {
    let scope = self
      .scope
      .and_then(|root| parts.iter().position(reads_scope).map(|at| (root, at)));
    let frame =
      |last: &'a Component<SelectorImpl>, rest: Components<'a>, anchor: ArenaElement<'a>| {
        let key = (
          ptr::from_ref(last),
          true,
          scope.and_then(|(root, at)| (at < rest.len()).then_some(root)),
        );
        let candidate = match last {
          Component::Combinator(Combinator::Child | Combinator::Descendant) => {
            anchor.first_element_child()
          }
          _ => anchor.next_sibling_element(),
        };
        Relative {
          key,
          relation: last,
          rest,
          anchor,
          candidate,
          test_candidate: true,
        }
      };
    let Some((relation, rest)) = parts.split_last() else {
      return false;
    };
    let mut stack = vec![frame(relation, rest, anchor)];
    let mut matched = false;
    while let Some(mut search) = stack.pop() {
      self.count_step();
      let key = search.key;
      if let Some(hit) = self.answer(key, search.anchor.index) {
        matched = hit;
        continue;
      }
      if !matched && let Some(candidate) = search.candidate {
        let (relation, rest) = (search.relation, search.rest);
        if search.test_candidate {
          self.count_test();
          search.test_candidate = false;
          let len = rest
            .iter()
            .rposition(Component::is_combinator)
            .map_or(0, |i| i + 1);
          if rest[len..]
            .iter()
            .all(|component| self.matches_simple(component, candidate))
          {
            if let Some((next, tail)) = rest[..len].split_last() {
              stack.push(search);
              stack.push(frame(next, tail, candidate));
              continue;
            }
            matched = true;
          }
        }
        if !matched {
          let more = match relation {
            Component::Combinator(Combinator::Child | Combinator::Descendant) => {
              candidate.next_sibling_element()
            }
            _ => None,
          };
          search.test_candidate = true;
          search.candidate = more;
          stack.push(search);
          if matches!(
            relation,
            Component::Combinator(Combinator::LaterSibling | Combinator::Descendant)
          ) {
            stack.push(frame(relation, rest, candidate));
          }
          continue;
        }
      }
      self.remember(key).set(search.anchor.index, matched);
    }
    matched
  }

  fn count_step(&mut self) {
    #[cfg(test)]
    {
      self.swept += 1;
    }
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
        let key = self.key(component);
        if let Some(hit) = self.answer(key, element.index) {
          return hit;
        }
        let arena = self.arena;
        let data = nth.nth_data();
        if !self.matches_any(nth.selectors(), element) {
          self.remember(key).set(element.index, false);
          return false;
        }
        let Some(parent) = arena.nodes[element.index].parent else {
          let hit = nth_takes(data, 1);
          self.remember(key).set(element.index, hit);
          return hit;
        };
        // Until a child belongs to the filter, no sibling ranks are needed.
        if !data.ty.is_from_end() {
          let answers = self.remember(key);
          let (mut next, mut rank) = answers
            .nth_cursor(parent)
            .unwrap_or((arena.nodes[parent].first_child, 1));
          if next == Some(element.index) {
            let hit = nth_takes(data, rank);
            let next_sibling = arena.nodes[element.index].next_sibling;
            // Text can match, but never contributes to the rank of another node.
            let next_rank = rank + usize::from(text_of(arena.nodes[element.index].node).is_none());
            answers.set_nth_cursor(parent, next_sibling, next_rank);
            answers.set(element.index, hit);
            self.count_step();
            return hit;
          }
          let mut hit = false;
          while let Some(index) = next {
            self.count_step();
            next = arena.nodes[index].next_sibling;
            if index == element.index {
              hit = nth_takes(data, rank);
              self.remember(key).set(index, hit);
              rank += usize::from(text_of(arena.nodes[index].node).is_none());
              break;
            }
            if self.answer(key, index).is_none() {
              if self.matches_any(nth.selectors(), arena.element(index)) {
                self.remember(key).set(index, nth_takes(data, rank));
                rank += usize::from(text_of(arena.nodes[index].node).is_none());
              } else {
                self.remember(key).set(index, false);
              }
            }
          }
          self.remember(key).set_nth_cursor(parent, next, rank);
          return hit;
        }
        let mut children = Vec::new();
        let mut current = arena.nodes[parent].first_child;
        while let Some(index) = current {
          self.count_step();
          if self.answer(key, index).is_none() {
            if index == element.index || self.matches_any(nth.selectors(), arena.element(index)) {
              children.push(index);
            } else {
              self.remember(key).set(index, false);
            }
          }
          current = arena.nodes[index].next_sibling;
        }
        children.reverse();
        let answers = self.remember(key);
        let mut place = 1;
        for index in children {
          // Text can match, but never contributes to the rank of another node.
          answers.set(index, nth_takes(data, place));
          place += usize::from(text_of(arena.nodes[index].node).is_none());
        }
        answers.get(element.index).unwrap_or(false)
      }
      Component::Has(relatives) => {
        if self.in_has || text_of(node).is_some() {
          return false;
        }
        let key = self.key(component);
        if let Some(hit) = self.answer(key, element.index) {
          return hit;
        }
        self.in_has = true;
        let matched = relatives.iter().any(|relative| {
          let parts = relative.selector.iter_raw_match_order().as_slice();
          self.relative(&parts[..parts.len() - 1], element)
        });
        self.in_has = false;
        self.remember(key).set(element.index, matched);
        matched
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

fn is_scope(component: &Component<SelectorImpl>) -> bool {
  matches!(
    component,
    Component::Scope | Component::ImplicitScope | Component::ParentSelector
  )
}

fn reads_scope(component: &Component<SelectorImpl>) -> bool {
  let any = |selectors: &[Selector<SelectorImpl>]| {
    selectors
      .iter()
      .any(|selector| selector.has_scope_selector() || selector.has_parent_selector())
  };

  match component {
    _ if is_scope(component) => true,
    Component::Is(list) | Component::Where(list) | Component::Negation(list) => any(list.slice()),
    Component::NthOf(nth) => any(nth.selectors()),
    Component::Has(relatives) => relatives
      .iter()
      .any(|relative| any(from_ref(&relative.selector))),
    _ => false,
  }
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
  if nth.ty.is_only() {
    first == 1 && last == 1
  } else {
    nth_takes(nth, if nth.ty.is_from_end() { last } else { first })
  }
}

fn nth_takes(nth: &NthSelectorData, index: usize) -> bool {
  i32::try_from(index).is_ok_and(|place| nth.an_plus_b.matches_index(place))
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
    let kept = matcher.answers.len();

    (matched, matcher.tests, kept)
  }

  #[test]
  fn ancestor_search_visits_only_the_candidate_path() {
    let mut children = vec![element("i", []); 1000];
    children.push(element("section", [element("p", [])]));
    let root = element("main", children);
    let (found, tests, _) = work(&root, "main section > p { color: red }");
    assert_eq!(found, 1);
    assert_eq!(tests, 1003 + 2);
    let (found, tests, _) = work(&root, "i + section { color: red }");
    assert_eq!(found, 1);
    assert_eq!(tests, 1003 + 1);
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
        tests <= compounds * elements,
        "{selector}: {tests} tests of {elements} elements"
      );
      assert!(kept <= 200, "{selector}: {kept} kept");
    }
  }

  #[test]
  fn interleaved_scopes_share_only_scope_independent_answers() {
    let root = element("ul", [element("li", [element("b", [])]), element("li", [])]);
    let cache = Cache::default();
    let arena = StyleArena::new(&root, None, MatchRoot::Element, cache.tailwind());
    for (css, index, root) in [
      ("li:has(:scope)", 1, 2),
      ("b:nth-child(n of :scope)", 2, 2),
      (":scope li b", 2, 0),
    ] {
      let sheet = StyleSheet::parse(&format!("{css} {{color:red}}")).expect("stylesheet parses");
      let selector = &sheet.rules()[0].selectors.slice()[0];
      let mut matcher = Matcher::new(&arena);
      for round in 0..2 {
        let before = matcher.tests;
        for scope in [root, 3] {
          assert_eq!(
            matcher.within(Some(scope), |m| m.matches(selector, arena.element(index))),
            scope == root
          );
        }
        if round == 1 {
          // Only the two subject compounds need testing again.
          assert_eq!(matcher.tests - before, 2);
        }
      }
    }
  }

  #[test]
  fn scoped_searches_stay_within_their_cards() {
    let cache = Cache::default();
    let card = element(
      "article",
      [element("img", []), element("p", []), element("p", [])],
    );
    for selector in [
      ":scope > img ~ p",
      ":scope ~ p",
      ":scope ~ article p",
      ":scope:has(img) p",
      ":nth-child(2 of :scope > *)",
      ":has(> :is(:scope > img))",
    ] {
      let css = format!("{selector} {{color:red}}");
      let sheet = StyleSheet::parse(&css).expect("stylesheet parses");
      let selector = &sheet.rules()[0].selectors.slice()[0];
      let work = |count| {
        let root = element("main", vec![card.clone(); count]);
        let arena = StyleArena::new(&root, None, MatchRoot::Element, cache.tailwind());
        let mut matcher = Matcher::new(&arena);
        for index in (1..arena.nodes.len()).step_by(4) {
          matcher.within(Some(index), |matcher| {
            for child in index..index + 4 {
              matcher.matches(selector, arena.element(child));
            }
          });
          matcher.leave(index);
          assert!(matcher.scoped.is_empty());
        }
        matcher.tests + matcher.swept
      };
      let one = work(1);
      for count in [250, 500, 1000] {
        assert_eq!(work(count), count * one, "{css}");
      }
    }
  }

  #[test]
  fn scope_bounds_only_a_path_that_must_reach_it() {
    let root = element(
      "main",
      [
        element("aside", []),
        element("article", vec![element("p", []); 1000]),
      ],
    );
    let cache = Cache::default();
    let arena = StyleArena::new(&root, None, MatchRoot::Element, cache.tailwind());
    let sheet = StyleSheet::parse(
      ":not(:scope) ~ article, :is(:scope, aside) ~ article, :scope > img ~ p { color:red }",
    )
    .expect("valid selectors");
    let selectors = sheet.rules()[0].selectors.slice();
    let mut matcher = Matcher::new(&arena);
    for selector in &selectors[..2] {
      assert!(matcher.within(Some(2), |m| m.matches(selector, arena.element(2))));
    }
    let before = matcher.swept;
    for index in 3..arena.nodes.len() {
      assert!(!matcher.within(Some(2), |m| m.matches(&selectors[2], arena.element(index))));
    }
    // Each previous sibling is tested and remembered once, then read at most once.
    assert!(matcher.swept - before <= 3 * 1000);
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

  #[test]
  fn nth_of_stops_at_subject_and_resumes_for_later_siblings() {
    let root = element(
      "ul",
      [
        element("li", []),
        element("span", []),
        element("li", []),
        element("li", []),
        element("li", []),
        element("li", []),
        element("li", []),
        element("li", []),
      ],
    );
    let sheet = StyleSheet::parse(":nth-child(2n + 1 of li) { color: red }").expect("parses");
    let selector = &sheet.rules()[0].selectors.slice()[0];
    let cache = Cache::default();
    let arena = StyleArena::new(&root, None, MatchRoot::Element, cache.tailwind());
    let mut matcher = Matcher::new(&arena);

    // Asking the first child stops there without testing later siblings.
    assert!(matcher.matches(selector, arena.element(1)));
    assert_eq!(matcher.swept, 1);

    // Asking a later child resumes from the saved sibling rank.
    assert!(matcher.matches(selector, arena.element(4)));
    assert_eq!(matcher.swept, 4);

    // Earlier siblings scanned along the way are answered from cache.
    assert!(!matcher.matches(selector, arena.element(3)));
    assert_eq!(matcher.swept, 4);
  }
}
