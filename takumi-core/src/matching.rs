//! Selector matching over the [`Node`] tree, keeping the `selectors` crate out of the public API.

mod container;
mod element;
mod matcher;

use container::container_queries_hold;
pub(crate) use container::{QueryContainer, QueryContainers, QueryFont};

use element::{ArenaElement, StyleArena, StyleNode, text_of};
use matcher::Matcher;
use std::{collections::HashMap, ptr, rc::Rc, sync::Arc};

use rustc_hash::{FxHashMap, FxHashSet};
use selectors::{
  bloom::BloomFilter,
  matching::{QuirksMode, selector_may_match},
  parser::{AncestorHashes, Combinator, Component, Selector, SelectorList},
};
use smallvec::SmallVec;

use crate::{
  diagnostics::{WarningKind, Warnings},
  form_control::InputType,
  layout::node::Node,
  resources::cache::Allocation,
  sort_key::{sort_by, sort_by_key},
  style::{
    BreakpointOverrides, LonghandId, MediaQueryList, StyleDeclarationBlock, TwRule,
    rules::{
      selector::{PseudoElement, SelectorImpl},
      stylesheet::{Scope, StyleRule, StyleSheet},
    },
    tw::{TailwindCache, TwSelector},
  },
  timeline::TimedFlag,
  viewport::Viewport,
};

/// A document root has no ancestors. If the subject only reads the element's own
/// tag, ID or classes, matching its page style does not need an arena of descendants.
#[cfg(feature = "fragmentation")]
pub(crate) fn page_root_is_local(root: &Node, sheet: &StyleSheet) -> bool {
  sheet.rules().iter().all(|rule| {
    rule.scope.is_none()
      && rule.selectors.slice().iter().all(|selector| {
        let mut subject = selector.iter();
        subject.all(|part| {
          matches!(
            part,
            Component::Class(_)
              | Component::ID(_)
              | Component::LocalName(_)
              | Component::ExplicitUniversalType
              | Component::Root
          )
        }) && matches!(
          subject.next_sequence(),
          None | Some(Combinator::Child | Combinator::Descendant)
        )
      })
  }) && InputType::of(root) != Some(InputType::Radio)
    && root.subtree().all(|node| node.metadata.tw.is_none())
}

/// What the root of a matched tree is.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum MatchRoot {
  /// The root element, which `:root` matches.
  Element,
  /// The initial containing block, which is no element, so the nodes it holds are the root
  /// elements.
  InitialContainingBlock,
}

/// A declaration block and its place in the cascade, as in Blink's `MatchedProperties`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct MatchedProperties<'m> {
  pub(crate) block: &'m StyleDeclarationBlock,
  pub(crate) layer: usize,
  /// Sheet rules in source order, then utilities in Tailwind order.
  pub(crate) position: usize,
  /// Whether this block came from `@starting-style`.
  #[cfg(feature = "animation")]
  pub(crate) starting_style: bool,
}

/// A block of a [`RuleTable`]: the place of its rule twice, plus one for the `!important` block of
/// a sheet rule or the [`TwRule::preflight`] of a utility.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct BlockNumber(u32);

impl BlockNumber {
  /// Past `u32` places all rules share one, as [`MatchedRule`] sorts them.
  fn new(place: usize, second: bool) -> Self {
    Self(u32::try_from(place).unwrap_or(u32::MAX) << 1 | u32::from(second))
  }
}

/// The rules the lists of a render number: those of its sheets in source order, then the
/// utilities of its nodes in Tailwind's order.
#[derive(Debug, Default)]
struct RuleTable<'a> {
  sheets: Vec<TableSheet<'a>>,
  /// How many rules the sheets hold.
  sheet_rules: usize,
  utilities: Vec<Arc<TwRule>>,
  /// The named layers and the `tw` layer after them.
  layers: usize,
  /// Whether any sheet in this table contains `@starting-style` rules.
  #[cfg(feature = "animation")]
  has_starting_style: bool,
}

#[derive(Debug)]
struct TableSheet<'a> {
  rules: &'a [StyleRule],
  rule_offset: usize,
  layer_offset: usize,
}

impl RuleTable<'_> {
  fn properties(&self, number: BlockNumber) -> MatchedProperties<'_> {
    let position = (number.0 >> 1) as usize;
    let second = number.0 & 1 == 1;

    if let Some(place) = position.checked_sub(self.sheet_rules) {
      let rule = &self.utilities[place];

      return match rule.preflight().filter(|_| second) {
        Some(preflight) => MatchedProperties {
          block: &preflight.declarations,
          layer: 0,
          position: 0,
          #[cfg(feature = "animation")]
          starting_style: false,
        },
        None => MatchedProperties {
          block: &rule.declarations,
          layer: self.layers - 1,
          position,
          #[cfg(feature = "animation")]
          starting_style: false,
        },
      };
    }

    let sheet = self
      .sheets
      .partition_point(|sheet| sheet.rule_offset <= position)
      - 1;
    let sheet = &self.sheets[sheet];
    let rule = &sheet.rules[position - sheet.rule_offset];

    MatchedProperties {
      block: if second {
        &rule.important_declarations
      } else {
        &rule.normal_declarations
      },
      layer: rule
        .layer_order
        .map_or(self.layers, |layer| sheet.layer_offset + layer),
      position,
      #[cfg(feature = "animation")]
      starting_style: rule.starting_style,
    }
  }
}

/// The blocks that apply to one element or pseudo-element, the `!important` ones last. The
/// elements of a render that match the same rules share one list.
#[derive(Debug, Default, Clone)]
struct MatchedList {
  blocks: Option<Rc<[BlockNumber]>>,
  important_start: usize,
}

/// Declaration blocks that apply to one element, split by `!important`.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct MatchedDeclarationsView<'m> {
  blocks: &'m [BlockNumber],
  important_start: usize,
  table: Option<&'m RuleTable<'m>>,
}

impl<'m> MatchedDeclarationsView<'m> {
  /// The blocks marked `!important`, or the ones without it, in cascade order.
  pub(crate) fn blocks(
    &self,
    important: bool,
  ) -> impl Iterator<Item = MatchedProperties<'m>> + use<'m> {
    let (normal, last) = self.blocks.split_at(self.important_start);
    let blocks = if important { last } else { normal };

    self
      .table
      .into_iter()
      .flat_map(move |table| blocks.iter().map(|&number| table.properties(number)))
  }

  /// All matched blocks (normal and `!important`) in a single pass.
  #[cfg(feature = "animation")]
  pub(crate) fn all_blocks(&self) -> impl Iterator<Item = MatchedProperties<'m>> + use<'m> {
    let blocks = self.blocks;

    self
      .table
      .into_iter()
      .flat_map(move |table| blocks.iter().map(|&number| table.properties(number)))
  }

  /// Whether any matched block belongs to `@starting-style`.
  #[cfg(feature = "animation")]
  pub(crate) fn has_starting_style(&self) -> bool {
    self.table.is_some_and(|table| table.has_starting_style)
      && self.all_blocks().any(|props| props.starting_style)
  }

  /// Names what it holds among the views of the same render.
  pub(crate) fn id(&self) -> MatchedListId {
    MatchedListId(ptr::from_ref(self.blocks).cast(), self.important_start)
  }
}

/// The address of a list of matched blocks and where its `!important` ones start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct MatchedListId(*const (), usize);

/// How many matched blocks the lists of one render hold, 128 MiB of them.
const MAX_MATCHED_BLOCKS: usize = 1 << 25;

/// The lists of blocks the elements of a render matched, each once.
struct MatchedLists {
  lists: FxHashSet<Rc<[BlockNumber]>>,
  /// The list being looked up.
  current: Vec<BlockNumber>,
  /// How many more blocks the lists may hold, none once a list found no room.
  room: Option<usize>,
}

impl MatchedLists {
  fn new(room: usize) -> Self {
    Self {
      lists: FxHashSet::default(),
      current: Vec::new(),
      room: Some(room),
    }
  }

  /// Takes `rules` as one list in cascade order, empty when it finds no room.
  fn take(&mut self, rules: &mut Vec<MatchedRule>) -> MatchedList {
    if rules.is_empty() {
      return MatchedList::default();
    }

    sort_by_key(rules, |rule| rule.sort_key);

    let important_start = rules.partition_point(|rule| rule.sort_key < MatchedRule::IMPORTANT);

    self.current.clear();
    self.current.extend(rules.drain(..).map(|rule| rule.block));

    let blocks = if let Some(blocks) = self.lists.get(self.current.as_slice()) {
      Rc::clone(blocks)
    } else {
      self.room = self
        .room
        .and_then(|room| room.checked_sub(self.current.len()));

      if self.room.is_none() {
        return MatchedList::default();
      }

      let blocks: Rc<[BlockNumber]> = self.current.as_slice().into();

      self.lists.insert(Rc::clone(&blocks));
      blocks
    };

    MatchedList {
      blocks: Some(blocks),
      important_start,
    }
  }
}

/// What each node of a tree matched, in tree order.
#[derive(Debug, Default)]
pub(crate) struct MatchedDeclarations<'a> {
  nodes: Vec<NodeMatches>,
  table: RuleTable<'a>,
  pub(crate) has_timed: TimedFlag,
}

impl MatchedDeclarations<'_> {
  pub(crate) fn get(&self, source_order: usize) -> Option<NodeMatchedDeclarations<'_>> {
    self
      .nodes
      .get(source_order)
      .map(|node| NodeMatchedDeclarations {
        node,
        table: &self.table,
      })
  }

  #[cfg(test)]
  pub(crate) fn iter(&self) -> impl Iterator<Item = NodeMatchedDeclarations<'_>> {
    (0..self.nodes.len()).filter_map(|source_order| self.get(source_order))
  }
}

/// The lists of an element and of any matched `::before` / `::after` pseudo-elements.
#[derive(Debug, Default, Clone)]
struct NodeMatches {
  element: MatchedList,
  /// Boxed, as few elements have one and every node of the tree holds this.
  before: Option<Box<MatchedList>>,
  after: Option<Box<MatchedList>>,
  unchecked_radio: bool,
}

/// Per-node matching result: the element's own declarations plus declarations
/// for any matched `::before` / `::after` pseudo-elements.
#[derive(Clone, Copy)]
pub(crate) struct NodeMatchedDeclarations<'m> {
  node: &'m NodeMatches,
  table: &'m RuleTable<'m>,
}

impl<'m> NodeMatchedDeclarations<'m> {
  fn view(&self, list: &'m MatchedList) -> MatchedDeclarationsView<'m> {
    MatchedDeclarationsView {
      blocks: list.blocks.as_deref().unwrap_or_default(),
      important_start: list.important_start,
      table: Some(self.table),
    }
  }

  /// Declarations matching the element itself.
  pub(crate) fn element(&self) -> MatchedDeclarationsView<'m> {
    self.view(&self.node.element)
  }

  /// Declarations matching the element's `::before`, if any rule targeted it.
  pub(crate) fn before(&self) -> Option<MatchedDeclarationsView<'m>> {
    self.node.before.as_deref().map(|list| self.view(list))
  }

  /// Declarations matching the element's `::after`, if any rule targeted it.
  pub(crate) fn after(&self) -> Option<MatchedDeclarationsView<'m>> {
    self.node.after.as_deref().map(|list| self.view(list))
  }

  /// Whether it is a radio button whose `checked` a later one of its group overrides or the node
  /// lacks.
  pub(crate) fn unchecked_radio(&self) -> bool {
    self.node.unchecked_radio
  }
}

#[derive(Debug, Clone)]
struct MatchedRule {
  sort_key: u128,
  block: BlockNumber,
}

impl MatchedRule {
  const IMPORTANT: u128 = 1 << 112;

  /// Blink's `MatchedRule::SortKey` and position, with importance and 32-bit layer order.
  fn new(
    block: BlockNumber,
    (layer, position): (usize, usize),
    important: bool,
    layers: usize,
    specificity: u32,
    proximity: u32,
  ) -> Self {
    let layer = if important { layers - layer } else { layer };
    let layer = u32::try_from(layer).unwrap_or(u32::MAX);
    let proximity = u16::MAX - u16::try_from(proximity).unwrap_or(u16::MAX);
    let position = u32::try_from(position).unwrap_or(u32::MAX);
    let sort_key = (if important { Self::IMPORTANT } else { 0 })
      | (u128::from(layer) << 80)
      | (u128::from(specificity) << 48)
      | (u128::from(proximity) << 32)
      | u128::from(position);

    Self { sort_key, block }
  }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SelectorTarget {
  Element,
  Before,
  After,
}

/// What a selector's subject compound requires, so other nodes skip the rule. Mirrors the
/// bucket order of Blink's `RuleSet::FindBestRuleSetAndAdd`: id, class, attribute, then tag.
enum SelectorKey {
  Id(String),
  Class(String),
  /// Lowercased: attribute names match case-insensitively.
  Attribute(String),
  /// Lowercased: tag names match case-insensitively.
  Tag(String),
  Any,
}

impl SelectorKey {
  fn rank(&self) -> u8 {
    match self {
      Self::Any => 0,
      Self::Tag(_) => 1,
      Self::Attribute(_) => 2,
      Self::Class(_) => 3,
      Self::Id(_) => 4,
    }
  }
}

fn selector_key(selector: &Selector<SelectorImpl>) -> SelectorKey {
  let mut key = SelectorKey::Any;
  let mut keep = |candidate: SelectorKey| {
    if candidate.rank() > key.rank() {
      key = candidate;
    }
  };
  // `iter` stops at each combinator. A pseudo-element sits behind one, and the element's own
  // compound comes after it.
  let mut iter = selector.iter();

  loop {
    for component in &mut iter {
      match component {
        Component::ID(id) => keep(SelectorKey::Id(id.to_string())),
        Component::Class(class) => keep(SelectorKey::Class(class.to_string())),
        Component::AttributeInNoNamespaceExists {
          local_name_lower, ..
        } => keep(SelectorKey::Attribute(
          local_name_lower.to_ascii_lowercase(),
        )),
        Component::AttributeInNoNamespace { local_name, .. } => {
          keep(SelectorKey::Attribute(local_name.to_ascii_lowercase()))
        }
        Component::LocalName(name) => {
          keep(SelectorKey::Tag(name.lower_name.to_ascii_lowercase()));
        }
        _ => {}
      }
    }

    if iter.next_sequence() != Some(Combinator::PseudoElement) {
      return key;
    }
  }
}

/// A stylesheet's rules, by position, grouped by what their rightmost compound
/// requires, so a node visits only the rules that could match it.
#[derive(Debug, Default)]
pub(crate) struct RuleIndex {
  by_id: HashMap<String, SmallVec<[usize; 1]>>,
  by_class: HashMap<String, SmallVec<[usize; 1]>>,
  by_attribute: HashMap<String, SmallVec<[usize; 1]>>,
  by_tag: HashMap<String, SmallVec<[usize; 1]>>,
  unindexed: Vec<usize>,
  /// The bloom filter hashes of each rule's selectors, as Blink's `RuleData` keeps them.
  ancestor_hashes: Vec<Box<[AncestorHashes]>>,
  /// Each distinct `media_queries` list among the rules.
  media: Vec<Vec<MediaQueryList>>,
  /// The position in `media` of each rule's `media_queries`.
  rule_media: Vec<usize>,
  /// Whether a rule with a `::before` or `::after` selector sets `content`.
  sets_pseudo_content: bool,
}

impl RuleIndex {
  pub(crate) fn estimated_bytes(&self) -> usize {
    let buckets = [
      &self.by_id,
      &self.by_class,
      &self.by_attribute,
      &self.by_tag,
    ];
    let indexed: usize = buckets
      .into_iter()
      .map(|map| {
        map.capacity() * size_of::<(String, SmallVec<[usize; 1]>)>()
          + map
            .iter()
            .map(|(name, indices)| name.capacity() + indices.allocated_bytes())
            .sum::<usize>()
      })
      .sum();

    size_of::<Self>()
      + indexed
      + self.unindexed.allocated_bytes()
      + self.ancestor_hashes.allocated_bytes()
      + self
        .ancestor_hashes
        .iter()
        .map(|hashes| size_of_val(hashes.as_ref()))
        .sum::<usize>()
      + self.media.allocated_bytes()
      + self.rule_media.allocated_bytes()
  }

  pub(crate) fn build(rules: &[StyleRule]) -> Self {
    let mut index = Self {
      rule_media: Vec::with_capacity(rules.len()),
      ancestor_hashes: Vec::with_capacity(rules.len()),
      ..Self::default()
    };

    for (position, rule) in rules.iter().enumerate() {
      let media = index.media_id(&rule.media_queries);
      index.rule_media.push(media);
      index.sets_pseudo_content |= rule.selectors.slice().iter().any(|selector| {
        selector_target(selector).is_some_and(|target| target != SelectorTarget::Element)
      }) && rule.sets(LonghandId::Content);
      index.ancestor_hashes.push(
        rule
          .selectors
          .slice()
          .iter()
          .map(|selector| AncestorHashes::new(selector, QuirksMode::NoQuirks))
          .collect(),
      );

      let keys: SmallVec<[SelectorKey; 4]> =
        rule.selectors.slice().iter().map(selector_key).collect();

      // A rule with one unindexable selector has to be visited by every node,
      // so it goes wholly into the unindexed bucket.
      if keys.iter().any(|key| matches!(key, SelectorKey::Any)) {
        index.unindexed.push(position);
        continue;
      }

      for key in keys {
        let bucket = match key {
          SelectorKey::Id(name) => index.by_id.entry(name),
          SelectorKey::Class(name) => index.by_class.entry(name),
          SelectorKey::Attribute(name) => index.by_attribute.entry(name),
          SelectorKey::Tag(name) => index.by_tag.entry(name),
          SelectorKey::Any => continue,
        }
        .or_default();

        if bucket.last() != Some(&position) {
          bucket.push(position);
        }
      }
    }

    index
  }

  /// The position of `media_queries` in `media`, adding it if it is new.
  fn media_id(&mut self, media_queries: &[MediaQueryList]) -> usize {
    // Rules from one `@media` block are adjacent, so search from the latest list.
    if let Some(id) = self.media.iter().rposition(|media| media == media_queries) {
      return id;
    }

    self.media.push(media_queries.to_vec());
    self.media.len() - 1
  }

  /// Whether each distinct media query list in `media` matches `viewport`.
  fn matching_media(&self, viewport: Viewport) -> Vec<bool> {
    self
      .media
      .iter()
      .map(|media| media.iter().all(|list| list.matches(viewport)))
      .collect()
  }

  /// Rules that could match `node` and whose media queries match, in source order.
  fn candidates(&self, element: &StyleNode<'_>, matching_media: &[bool], out: &mut Vec<usize>) {
    let node = element.node;
    out.clear();
    out.extend_from_slice(&self.unindexed);

    if let Some(id) = node.id()
      && let Some(rules) = self.by_id.get(id)
    {
      out.extend_from_slice(rules);
    }

    for &class in &element.classes {
      if let Some(rules) = self.by_class.get(class) {
        out.extend_from_slice(rules);
      }
    }

    if !self.by_attribute.is_empty() {
      for name in node.attribute_names() {
        let rules = if name.bytes().any(|byte| byte.is_ascii_uppercase()) {
          self.by_attribute.get(&name.to_ascii_lowercase())
        } else {
          self.by_attribute.get(name)
        };

        if let Some(rules) = rules {
          out.extend_from_slice(rules);
        }
      }
    }

    if let Some(tag) = node.tag_name()
      && let Some(rules) = if tag.bytes().any(|byte| byte.is_ascii_uppercase()) {
        self.by_tag.get(&tag.to_ascii_lowercase())
      } else {
        self.by_tag.get(tag)
      }
    {
      out.extend_from_slice(rules);
    }

    out.retain(|&rule| matching_media[self.rule_media[rule]]);
    out.sort_unstable();
    out.dedup();
  }
}

/// A stylesheet among those a tree matches, with where its rules and named layers sit among them.
struct SheetPlacement<'a> {
  sheet: &'a StyleSheet,
  matching_media: Vec<bool>,
  rule_offset: usize,
  layer_offset: usize,
}

/// [`match_stylesheets_in_containers`] in a document without a language or query containers.
#[cfg(test)]
pub(crate) fn match_stylesheets_view<'a>(
  root: &Node,
  stylesheets: &[&'a StyleSheet],
  viewport: Viewport,
  tailwind: &TailwindCache,
) -> MatchedDeclarations<'a> {
  match_stylesheets_in_containers(
    (root, MatchRoot::Element),
    stylesheets,
    viewport,
    tailwind,
    None,
    None,
    &Warnings::empty(),
  )
}

/// The declaration blocks of `stylesheets` that apply to each node under `root`, in tree order, in a
/// document of `document_lang`, with the query containers `@container` rules read, by their place in
/// `root`, without which no container query holds.
/// Approximate: same-named layers of different sheets stay apart.
pub(crate) fn match_stylesheets_in_containers<'a>(
  (root, root_kind): (&Node, MatchRoot),
  stylesheets: &[&'a StyleSheet],
  viewport: Viewport,
  tailwind: &TailwindCache,
  containers: Option<&QueryContainers>,
  document_lang: Option<&str>,
  warnings: &Warnings,
) -> MatchedDeclarations<'a> {
  let mut placements = Vec::with_capacity(stylesheets.len());
  let (mut rule_offset, mut layer_offset) = (0, 0);

  for &sheet in stylesheets {
    placements.push(SheetPlacement {
      sheet,
      matching_media: sheet.rule_index().matching_media(viewport),
      rule_offset,
      layer_offset,
    });
    rule_offset += sheet.rules().len();
    layer_offset += sheet.layer_count;
  }

  let no_breakpoints = BreakpointOverrides::default();
  let breakpoints = stylesheets
    .last()
    .map_or(&no_breakpoints, |sheet| &sheet.breakpoints);

  let arena = StyleArena::new(root, document_lang, root_kind, tailwind);
  let node_count = arena.nodes.len();
  let mut per_node = vec![NodeMatches::default(); node_count];

  for (index, matched) in per_node.iter_mut().enumerate() {
    let element = arena.element(index);

    matched.unchecked_radio =
      InputType::of(element.node()) == Some(InputType::Radio) && !element.is_checked();
  }
  let (tw_order, reaching_tw_rules, utilities) = tw_rule_order(&arena, tailwind);
  // A sheet rule or a utility reaching past its owner can give any element's pseudo-element
  // `content`.
  let shared_pseudo_content = placements
    .iter()
    .any(|placement| placement.sheet.rule_index().sets_pseudo_content)
    || reaching_tw_rules
      .iter()
      .any(|reaching| reaching.rule.sets_pseudo_content());
  // The named layers, then the `tw` layer, declared last.
  let layers = layer_offset + 1;
  let table = RuleTable {
    sheets: placements
      .iter()
      .map(|placement| TableSheet {
        rules: placement.sheet.rules(),
        rule_offset: placement.rule_offset,
        layer_offset: placement.layer_offset,
      })
      .collect(),
    sheet_rules: rule_offset,
    utilities,
    layers,
    #[cfg(feature = "animation")]
    has_starting_style: placements.iter().any(|placement| {
      placement
        .sheet
        .rules()
        .iter()
        .any(|rule| rule.starting_style)
    }),
  };

  // Every distinct media query list gates some rule, so none matching means no
  // stylesheet rule applies. Without utilities either, skip the matching walk.
  let has_timed = arena.has_timed;

  if placements
    .iter()
    .all(|placement| !placement.matching_media.contains(&true))
    && tw_order.is_empty()
  {
    return MatchedDeclarations {
      nodes: per_node,
      table,
      has_timed,
    };
  }

  // Indexed by `SelectorTarget`, each emptied into the node's view once it is matched.
  let mut node_rules: [Vec<MatchedRule>; 3] = Default::default();
  let mut lists = MatchedLists::new(MAX_MATCHED_BLOCKS);

  let mut ancestor_bloom_filter = BloomFilter::new();
  let mut ancestor_stack: Vec<usize> = Vec::new();

  let mut candidates = Vec::new();

  let mut matcher = Matcher::new(&arena);
  let mut scope_roots = ScopeRoots::default();

  // In preorder, one counting filter along the ancestor chain stands in for a filter per node.
  for (i, matched) in per_node.iter_mut().enumerate() {
    while ancestor_stack.last().copied() != arena.nodes[i].parent {
      let Some(left) = ancestor_stack.pop() else {
        break;
      };
      matcher.leave(left);
      arena.nodes[left].remove_hashes(&mut ancestor_bloom_filter);
    }

    let element = arena.element(i);

    // No rule reaches the initial containing block, as it is no element.
    if element.is_initial_containing_block() {
      ancestor_stack.push(i);
      continue;
    }

    let is_replaced = arena.nodes[i].node.is_replaced_element();
    // A pseudo-element whose `content` no rule sets generates no box, so its rules need no match.
    let matches_pseudo = !is_replaced
      && (shared_pseudo_content
        || arena.nodes[i]
          .node
          .tw_rules(tailwind)
          .any(|rule| rule.sets_pseudo_content()));

    for placement in &placements {
      let rule_index = placement.sheet.rule_index();

      rule_index.candidates(&arena.nodes[i], &placement.matching_media, &mut candidates);

      for &position in &candidates {
        let rule = &placement.sheet.rules()[position];
        let source_order = placement.rule_offset + position;
        let ancestor_hashes = &rule_index.ancestor_hashes[position];
        // A container query asks the element's ancestors, and a pseudo-element's its originating
        // element and up, as Blink's `ContainerQueryEvaluator` starts from each.
        let holds = |start: Option<ArenaElement<'_>>| {
          container_queries_hold(&rule.container_queries, start, containers, viewport)
        };
        let element_holds = holds(element.parent_element());
        let pseudo_holds =
          matches_pseudo && (rule.container_queries.is_empty() || holds(Some(element)));

        if !element_holds && !pseudo_holds {
          continue;
        }

        let chain = rule
          .scope
          .as_deref()
          .map(|scope| scope_roots.of(scope, element, &mut matcher));
        let mut best: [Option<(u32, u32)>; 3] = [None; 3];

        for (selector, hashes) in rule.selectors.slice().iter().zip(ancestor_hashes) {
          let Some(target) = selector_target(selector) else {
            continue;
          };
          let holds = if target == SelectorTarget::Element {
            element_holds
          } else {
            pseudo_holds
          };
          if !holds || !selector_may_match(hashes, &ancestor_bloom_filter) {
            continue;
          }

          // Specificity belongs to the selector. Among its matches the closest root wins.
          let proximity = match chain {
            Some(chain) => chain.proximity(selector, element, &mut matcher),
            None => matcher.matches(selector, element).then_some(u32::MAX),
          };
          if let Some(proximity) = proximity {
            let slot = &mut best[target as usize];
            let specificity = selector.specificity();
            if slot.is_none_or(|(previous, closest)| {
              specificity > previous || specificity == previous && proximity < closest
            }) {
              *slot = Some((specificity, proximity));
            }
          }
        }

        for (best, bucket) in best.into_iter().zip(node_rules.iter_mut()) {
          record_matches(
            warnings,
            rule,
            source_order,
            placement.layer_offset,
            layers,
            best,
            bucket,
          );
        }
      }
    }

    // A rule only its owner can match is visited by its owner alone, and the others by every
    // element.
    let owned_rules = arena.nodes[i]
      .node
      .tw_rules(tailwind)
      .filter(|rule| !matches!(rule.selector, TwSelector::Nested { owned: false, .. }))
      .map(|rule| (rule, None));
    // A selector's `*` takes any node it is handed, so a text node is never handed one.
    let reaching_rules = text_of(arena.nodes[i].node)
      .is_none()
      .then_some(reaching_tw_rules.iter())
      .into_iter()
      .flatten()
      .map(|reaching| (reaching.rule, Some(&*reaching.ancestor_hashes)));

    for (rule, ancestor_hashes) in owned_rules.chain(reaching_rules) {
      let target = match &rule.pseudo_element {
        None => SelectorTarget::Element,
        Some(PseudoElement::Before) => SelectorTarget::Before,
        Some(_) => SelectorTarget::After,
      };
      // A container query asks from the element's parent, or a pseudo-element's originating
      // element, as for a stylesheet rule.
      let container_start = match target {
        SelectorTarget::Element => element.parent_element(),
        _ => Some(element),
      };
      let applies = (!is_replaced || target == SelectorTarget::Element)
        && rule.is_active(viewport, breakpoints)
        && container_queries_hold(&rule.container, container_start, containers, viewport);
      let specificity = match &rule.selector {
        _ if !applies => None,
        TwSelector::Class(condition) => condition
          .as_ref()
          .is_none_or(|condition| matcher.matches(condition, element))
          .then(|| rule.specificity(None)),
        TwSelector::Nested { list, .. } => list
          .slice()
          .iter()
          .enumerate()
          .filter(|&(index, selector)| {
            ancestor_hashes.is_none_or(|hashes: &[AncestorHashes]| {
              selector_may_match(&hashes[index], &ancestor_bloom_filter)
            }) && matcher.matches(selector, element)
          })
          .map(|(_, selector)| rule.specificity(Some(selector)))
          .max(),
      };

      if let Some(specificity) = specificity {
        record_tw_match(
          rule,
          specificity,
          rule_offset + tw_order[&rule.id],
          layers,
          &mut node_rules[target as usize],
        );
      }
    }

    let [element_rules, before, after] = &mut node_rules;

    matched.element = lists.take(element_rules);
    matched.before = take_pseudo_bucket(before, &mut lists, &table);
    matched.after = take_pseudo_bucket(after, &mut lists, &table);

    if lists.room.is_none() {
      warnings.push_once("matched rules", || WarningKind::DroppedValue {
        message: format!(
          "left out the rules of the elements from the {}th on, since the elements before match \
           more than {MAX_MATCHED_BLOCKS} rules in different sets.",
          i + 1
        ),
      });
      break;
    }

    ancestor_stack.push(i);
    arena.nodes[i].add_hashes(&mut ancestor_bloom_filter);
  }

  MatchedDeclarations {
    nodes: per_node,
    table,
    has_timed,
  }
}

/// The roots of each `@scope` rule along the ancestor chain of the element being matched, so that
/// an element reads what its parent found instead of walking its ancestors again.
#[derive(Default)]
struct ScopeRoots {
  chains: FxHashMap<*const Scope, ScopeChain>,
  /// How many elements were asked whether they start or end a scope.
  #[cfg(test)]
  steps: usize,
}

/// Active roots along the current branch, outermost first.
#[derive(Default)]
struct ScopeChain {
  path: Vec<ScopeFrame>,
  roots: Vec<ScopeRoot>,
}

struct ScopeFrame {
  index: usize,
  /// Only a limit or an enclosing scope can remove inherited roots.
  previous: Option<Vec<ScopeRoot>>,
}

impl ScopeChain {
  fn leave(&mut self) {
    if let Some(frame) = self.path.pop() {
      if let Some(previous) = frame.previous {
        self.roots = previous;
      } else if self
        .roots
        .last()
        .is_some_and(|root| root.index == frame.index)
      {
        self.roots.pop();
      }
    }
  }

  fn proximity<'a>(
    &self,
    selector: &'a Selector<SelectorImpl>,
    element: ArenaElement<'a>,
    matcher: &mut Matcher<'a>,
  ) -> Option<u32> {
    let mut roots = self.roots.iter().rev();
    let nearest = roots.next()?;
    let root = match matcher.matches_below(selector, element) {
      Some(false) => return None,
      Some(true) if nearest.index == element.index => roots.next()?,
      Some(true) => nearest,
      None => self.roots.iter().rev().find(|root| {
        matcher.within(Some(root.index), |matcher| {
          matcher.matches(selector, element)
        })
      })?,
    };
    Some((self.path.len() - 1 - root.depth) as u32)
  }
}

/// An element a scope is rooted at.
#[derive(Clone)]
struct ScopeRoot {
  /// Its place in the arena.
  index: usize,
  /// How many ancestors the root has.
  depth: usize,
  /// The depths of the enclosing scope's roots it is a root under, outermost first. Empty without
  /// an enclosing scope.
  outer: Rc<[usize]>,
}

impl ScopeChain {
  /// Whether the element is still in scope of one of the roots at `depths`.
  fn holds_any(&self, depths: &[usize]) -> bool {
    depths.iter().any(|depth| {
      self
        .roots
        .binary_search_by_key(depth, |root| root.depth)
        .is_ok()
    })
  }
}

impl ScopeRoots {
  /// An active root is an inclusive ancestor the start selectors match, or without them the parent of the
  /// `<style>` or `<link>` element holding the rule, the tree's root for a sheet no element holds,
  /// with no element its end selectors match from `element` up to and including it. Inside another
  /// `@scope`, a root must be in that scope from an outer root `element` is in scope of too.
  /// <https://drafts.csswg.org/css-cascade-6/#scope-limits>
  ///
  /// Approximate: a sheet no element holds, such as one a caller passes in, roots at the tree's
  /// root, where Blink's `ImplicitScopeTrigger` roots nothing for a sheet without an owner node.
  fn of<'a>(
    &mut self,
    scope: &'a Scope,
    element: ArenaElement<'a>,
    matcher: &mut Matcher<'a>,
  ) -> &ScopeChain {
    let key = ptr::from_ref(scope);
    if self
      .chains
      .get(&key)
      .and_then(|chain| chain.path.last())
      .is_some_and(|frame| frame.index == element.index)
    {
      return &self.chains[&key];
    }
    let mut chain = self.chains.remove(&key).unwrap_or_default();
    let mut missing: SmallVec<[ArenaElement<'a>; 8]> = SmallVec::new();
    let mut current = Some(element);

    while let Some(ancestor) = current {
      while chain
        .path
        .last()
        .is_some_and(|frame| frame.index > ancestor.index)
      {
        chain.leave();
      }
      if chain
        .path
        .last()
        .is_some_and(|frame| frame.index == ancestor.index)
      {
        break;
      }
      missing.push(ancestor);
      current = ancestor.parent_element();
    }

    for element in missing.into_iter().rev() {
      if let Some(parent) = &scope.parent {
        self.of(parent, element, matcher);
      }
      self.enter(scope, element, &mut chain, matcher);
    }
    self.chains.entry(key).or_insert(chain)
  }

  /// What `scope` holds at `element`, `depth` generations below the tree's root, from what it holds
  /// at the element's parent.
  fn enter<'a>(
    &mut self,
    scope: &'a Scope,
    element: ArenaElement<'a>,
    chain: &mut ScopeChain,
    matcher: &mut Matcher<'a>,
  ) {
    let depth = chain.path.len();
    #[cfg(test)]
    let mut steps = 0;
    // A plain limit is relative to a strict ancestor. Test it once for the whole chain
    // before adding the element's own root.
    let mut previous = None;
    let mut check_end = false;
    if let Some(end) = &scope.end {
      for selector in end.slice() {
        match matcher.matches_below(selector, element) {
          Some(true) => {
            previous.get_or_insert_with(|| std::mem::take(&mut chain.roots));
          }
          Some(false) => {}
          None => check_end = true,
        }
      }
    }
    let mut matches = |selectors: &'a SelectorList<SelectorImpl>, root: Option<usize>| {
      #[cfg(test)]
      {
        steps += 1;
      }
      matcher.within(root, |matcher| {
        selectors
          .slice()
          .iter()
          .any(|selector| matcher.matches(selector, element))
      })
    };
    let enclosing = scope
      .parent
      .as_deref()
      .and_then(|parent| self.chains.get(&ptr::from_ref(parent)));
    let is_owner = |element: ArenaElement<'_>| match scope.owner {
      Some(owner) => element.node().metadata.style_owner == Some(owner),
      None => depth == 0,
    };
    let is_root =
      |matches: &mut dyn FnMut(&'a SelectorList<SelectorImpl>, Option<usize>) -> bool,
       outer: Option<usize>| match &scope.start {
        Some(start) => matches(start, outer),
        None => is_owner(element),
      };
    let own = match enclosing {
      None => is_root(&mut matches, None).then(|| Rc::from([])),
      Some(enclosing) => {
        let outer: SmallVec<[usize; 8]> = enclosing
          .roots
          .iter()
          .filter(|outer| is_root(&mut matches, Some(outer.index)))
          .map(|outer| outer.depth)
          .collect();

        (!outer.is_empty()).then(|| Rc::from(&*outer))
      }
    }
    .map(|outer| ScopeRoot {
      index: element.index,
      depth,
      outer,
    });
    let mut in_bounds = |root: &ScopeRoot| {
      !check_end
        || scope
          .end
          .as_ref()
          .is_none_or(|end| !matches(end, Some(root.index)))
    };
    if enclosing.is_some() || check_end {
      let mut keep = |root: &ScopeRoot| {
        enclosing.is_none_or(|enclosing| enclosing.holds_any(&root.outer)) && in_bounds(root)
      };
      if let Some(at) = chain.roots.iter().position(|root| !keep(root)) {
        let roots = std::mem::take(&mut chain.roots);
        chain.roots.extend_from_slice(&roots[..at]);
        chain
          .roots
          .extend(roots[at + 1..].iter().filter(|root| keep(root)).cloned());
        previous = Some(roots);
      }
    }
    if let Some(root) = own
      && in_bounds(&root)
    {
      chain.roots.push(root);
    }
    chain.path.push(ScopeFrame {
      index: element.index,
      previous,
    });
    #[cfg(test)]
    {
      self.steps += steps;
    }
  }
}

fn selector_target(selector: &Selector<SelectorImpl>) -> Option<SelectorTarget> {
  match selector.pseudo_element() {
    None => Some(SelectorTarget::Element),
    Some(PseudoElement::Before) => Some(SelectorTarget::Before),
    Some(PseudoElement::After) => Some(SelectorTarget::After),
    Some(PseudoElement::Other(_)) => None,
  }
}

/// Records `rule`'s blocks in `bucket` at the specificity and scope proximity it matched with,
/// when one of its selectors matched.
fn record_matches(
  warnings: &Warnings,
  rule: &StyleRule,
  source_order: usize,
  layer_offset: usize,
  layers: usize,
  best_specificity: Option<(u32, u32)>,
  bucket: &mut Vec<MatchedRule>,
) {
  let Some((specificity, proximity)) = best_specificity else {
    return;
  };
  let layer = rule.layer_order.map(|layer| layer_offset + layer);

  warnings.replay(&rule.normal_declarations.warnings);

  for (important, declarations) in [
    (false, &rule.normal_declarations),
    (true, &rule.important_declarations),
  ] {
    if !declarations.is_empty() {
      bucket.push(MatchedRule::new(
        BlockNumber::new(source_order, important),
        (layer.unwrap_or(layers), source_order),
        important,
        layers,
        specificity,
        proximity,
      ));
    }
  }
}

/// Records the rule `tw_rule` compiles to in `bucket` at the specificity it matched with, in the
/// `tw` layer, the last of `layers`.
fn record_tw_match(
  tw_rule: &Arc<TwRule>,
  specificity: u32,
  source_order: usize,
  layers: usize,
  bucket: &mut Vec<MatchedRule>,
) {
  if tw_rule.preflight().is_some() {
    // The lowest key, and in front of the author rules that share it, since the sort is stable.
    bucket.insert(
      0,
      MatchedRule {
        sort_key: 0,
        block: BlockNumber::new(source_order, true),
      },
    );
  }

  bucket.push(MatchedRule::new(
    BlockNumber::new(source_order, false),
    (layers - 1, source_order),
    tw_rule.important,
    layers,
    specificity,
    u32::MAX,
  ));
}

fn take_pseudo_bucket(
  rules: &mut Vec<MatchedRule>,
  lists: &mut MatchedLists,
  table: &RuleTable<'_>,
) -> Option<Box<MatchedList>> {
  // `content` does not inherit, and its initial `normal` computes to `none` on these pseudo-elements.
  let sets_content = rules.iter().any(|rule| {
    table
      .properties(rule.block)
      .block
      .iter()
      .any(|declaration| declaration.affects(LonghandId::Content))
  });

  if !sets_content {
    rules.clear();
    return None;
  }
  Some(Box::new(lists.take(rules)))
}

/// The places of the rules `tw` utilities in `arena` compile to, in Tailwind's sort of them: the
/// stylesheet a render's utilities would compile to. With them, the rules whose selectors reach
/// past their owners.
fn tw_rule_order<'a>(
  arena: &StyleArena<'a>,
  tailwind: &TailwindCache,
) -> (
  FxHashMap<u64, usize>,
  Vec<ReachingTwRule<'a>>,
  Vec<Arc<TwRule>>,
) {
  let mut rules: FxHashMap<u64, &'a Arc<TwRule>> = FxHashMap::default();

  for style_node in &arena.nodes {
    for rule in style_node.node.tw_rules(tailwind) {
      rules.entry(rule.id).or_insert(rule);
    }
  }

  let mut sorted: Vec<&Arc<TwRule>> = rules.into_values().collect();

  sort_by(&mut sorted, |left, right| left.order.cmp(&right.order));

  let reaching = sorted
    .iter()
    .filter_map(|&rule| match &rule.selector {
      TwSelector::Nested { list, owned: false } => Some(ReachingTwRule {
        rule,
        ancestor_hashes: list
          .slice()
          .iter()
          .map(|selector| AncestorHashes::new(selector, QuirksMode::NoQuirks))
          .collect(),
      }),
      _ => None,
    })
    .collect();
  let utilities = sorted.iter().map(|&rule| Arc::clone(rule)).collect();
  let order = sorted
    .into_iter()
    .enumerate()
    .map(|(place, rule)| (rule.id, place))
    .collect();

  (order, reaching, utilities)
}

/// A `tw` rule whose selector reaches past its owner, which every element is matched against, with
/// the bloom filter hashes of its selectors.
struct ReachingTwRule<'a> {
  rule: &'a Arc<TwRule>,
  ancestor_hashes: Box<[AncestorHashes]>,
}

#[cfg(test)]
mod tests {
  use std::{collections::BTreeMap, sync::Arc};

  use super::{
    BlockNumber, MatchRoot, MatchedLists, MatchedProperties, MatchedRule, Matcher, ScopeRoots,
    StyleArena, match_stylesheets_view,
  };
  use crate::{
    context::{BoxStyle, RenderResources},
    layout::{node::Node, tree::Boxes},
    matching::element::{StyleNode, lang_matches, language_tag},
    resources::{cache::Cache, font::Fonts},
    style::{Direction, Lang, Length, SizingContext, StyleSheet},
    viewport::Viewport,
  };

  fn context(css: &str) -> BoxStyle {
    BoxStyle::root(
      RenderResources::builder()
        .fonts(Fonts::default().snapshot())
        .stylesheet(Arc::new(StyleSheet::parse(css).expect("stylesheet parses")))
        .build(),
      SizingContext::builder()
        .viewport(Viewport::default())
        .build(),
    )
  }

  #[test]
  fn elements_that_match_the_same_rules_share_one_list() {
    let sheet =
      StyleSheet::parse("i { top: 0 } i { left: 0 !important } .a { top: 1px }").expect("parses");
    let element = |class_name: &str| {
      Node::container([])
        .with_tag_name("i")
        .with_class_name(class_name)
    };
    let root = Node::container([element("a"), element("b"), element("a"), element("")]);
    let cache = Cache::default();
    let matched = match_stylesheets_view(&root, &[&sheet], Viewport::default(), cache.tailwind());
    let ids: Vec<_> = matched.iter().map(|node| node.element().id()).collect();

    assert_eq!(ids[1], ids[3]);
    assert_eq!(ids[2], ids[4]);
    assert_ne!(ids[1], ids[2]);
    let first = matched.get(1).unwrap().element();

    assert_eq!(first.blocks(false).count(), 2);
    assert_eq!(first.blocks(true).count(), 1);

    let mut lists = MatchedLists::new(3);
    let mut take = |blocks: &[usize]| {
      let mut rules = blocks
        .iter()
        .map(|&place| MatchedRule {
          sort_key: 0,
          block: BlockNumber::new(place, false),
        })
        .collect();

      lists.take(&mut rules).blocks.map(|blocks| blocks.len())
    };

    // The second list finds room for one block of its two, and the first is still shared.
    assert_eq!(
      [take(&[0, 1]), take(&[0, 2]), take(&[0, 1])],
      [Some(2), None, Some(2)]
    );
  }

  /// Each number reads the rule it was made from, whatever sheet or utility that is.
  #[test]
  fn a_block_number_finds_its_rule_layer_and_place() {
    let [first, second] = [
      "i { top: 0 }",
      "@layer x { i { left: 0; right: 0 !important } }",
    ]
    .map(|css| StyleSheet::parse(css).expect("parses"));
    let root = Node::container([])
      .with_tag_name("i")
      .with_tw("border-solid".parse().expect("a class list parses"));
    let cache = Cache::default();
    let matched = match_stylesheets_view(
      &root,
      &[&first, &second],
      Viewport::default(),
      cache.tailwind(),
    );
    let element = matched.get(0).unwrap().element();
    let places = |blocks: Vec<MatchedProperties<'_>>| {
      blocks
        .iter()
        .map(|matched| {
          (
            matched.layer,
            matched.position,
            matched.block.iter().count() > 0,
          )
        })
        .collect::<Vec<_>>()
    };

    // The preflight of the utility, the layered rule, the utility, then the rule outside a layer.
    assert_eq!(
      places(element.blocks(false).collect()),
      [(0, 0, true), (0, 1, true), (1, 2, true), (2, 0, true)]
    );
    assert_eq!(places(element.blocks(true).collect()), [(0, 1, true)]);
  }

  #[test]
  fn a_malformed_or_empty_lang_never_matches() {
    let matches = |lang| language_tag(lang).is_some_and(|lang| lang_matches(lang, "en"));

    assert!(matches("en-US"));
    assert!(matches("EN"));
    assert!(!matches("en-"));
    assert!(!matches("en_US"));
    assert!(!matches("english-x"));
    assert!(!matches(""));
  }

  #[test]
  fn a_class_splits_on_ascii_whitespace_only() {
    let context = context(".a > .c { display: none }");
    let parent = |class_name: &str| {
      Node::container([Node::container([]).with_class_name("c")]).with_class_name(class_name)
    };
    let root = Boxes::from_node(
      &context,
      Node::container([parent("x\ta\n"), parent("a\u{a0}x")]),
    );
    let kept: Vec<_> = root
      .root()
      .children()
      .map(|parent| parent.children().count())
      .collect();

    // U+00A0 is not ASCII whitespace, so `a\u{a0}x` is one class and its child stays.
    assert_eq!(kept, [0, 1]);
  }

  #[test]
  fn root_matches_the_document_element_under_an_initial_containing_block() {
    let context = context(
      "html { width: 10px } :root { width: 20px } :root > body { width: 30px } \
       * > html { height: 40px } * { padding-left: 5px }",
    );
    let html = Node::container([Node::container([]).with_tag_name("body")]).with_tag_name("html");
    let initial_containing_block =
      Boxes::from_initial_containing_block(&context, Node::container([html]));
    let html = initial_containing_block.root().child(0);
    let body = html.child(0);

    // The initial containing block is no element, so no selector reaches it or past it.
    assert_ne!(
      initial_containing_block
        .root()
        .context
        .style
        .box_data
        .padding_left,
      Length::Px(5.0)
    );
    assert_eq!(html.context.style.box_data.width, Length::Px(20.0).into());
    assert_eq!(html.context.style.box_data.height, Length::Auto.into());
    assert_eq!(body.context.style.box_data.width, Length::Px(30.0).into());
  }

  fn list_is_drawn(css: &str, first_off: bool) -> bool {
    let context = context(css);
    let li = |off: bool, children| {
      Node::container(children)
        .with_tag_name("li")
        .with_attributes(BTreeMap::from_iter(
          off.then(|| ("data-off".into(), "".into())),
        ))
    };
    let list = Node::container([
      li(first_off, vec![Node::container([]).with_tag_name("span")]),
      li(true, vec![]),
    ])
    .with_tag_name("ul")
    .with_class_name("b");
    let siblings = [
      list,
      Node::container([]).with_tag_name("div"),
      Node::container([]).with_tag_name("p"),
    ];
    let root = Boxes::from_node(&context, Node::container(siblings));

    root.root().children().count() == 3
  }

  #[test]
  fn has_matches_by_its_relative_selector() {
    let drawn = |selector: &str| list_is_drawn(&format!("{selector} {{ display: none }}"), false);

    assert!(!drawn(".b:has(li)"));
    assert!(!drawn(".b:has(> li)"));
    assert!(!drawn(".b:has(li[data-off])"));
    assert!(!drawn(".b:has(span)"));
    assert!(drawn(".b:has(> span)"));
    assert!(drawn(".b:has(p)"));
    assert!(!drawn(".b:has(+ div)"));
    assert!(drawn(".b:has(+ p)"));
    assert!(!drawn(".b:has(~ p)"));
    assert!(drawn(".b:has(~ span)"));
    assert!(drawn(".b:not(:has(> li:not([data-off])))"));
    assert!(!list_is_drawn(
      ".b:not(:has(> li:not([data-off]))) { display: none }",
      true
    ));
  }

  fn candidates(css: &str, node: &Node) -> Vec<usize> {
    let stylesheet = StyleSheet::parse(css).expect("stylesheet parses");
    let index = stylesheet.rule_index();
    let mut out = Vec::new();

    let element = StyleNode::new(node, Direction::Ltr, None, None);
    index.candidates(
      &element,
      &index.matching_media(Viewport::default()),
      &mut out,
    );
    out
  }

  #[test]
  fn repeated_classes_collect_each_rule_once() {
    let node = Node::container([]).with_class_name("b a b a");
    assert_eq!(
      candidates(".a { color: red } .b { color: blue }", &node),
      [0, 1]
    );
  }

  #[test]
  fn a_pseudo_element_rule_waits_for_its_host_class() {
    let css = ".a::after { content: 'x' }";

    assert_eq!(candidates(css, &Node::container([])), [0; 0]);
    assert_eq!(
      candidates(css, &Node::container([]).with_class_name("a")),
      [0]
    );
  }

  #[test]
  fn an_attribute_rule_reaches_nodes_with_the_attribute_in_any_case() {
    let css = "[DATA-X] { color: red } [data-y='1'] { color: red } [id] { color: red }";
    let node = Node::container([]).with_attributes(BTreeMap::from([("data-X".into(), "".into())]));

    assert_eq!(candidates(css, &node), [0]);
    assert_eq!(candidates(css, &Node::container([]).with_id("x")), [2]);
    assert_eq!(candidates(css, &Node::container([])), [0; 0]);
  }

  #[test]
  fn scopes_share_their_roots_and_test_plain_limits_once() {
    let sheet = StyleSheet::parse(
      "@scope (.a) to (.b) { .a { color: red } } @scope (.a) to (.b) { .a { width: 1px } }",
    )
    .expect("stylesheet parses");
    let mut root = Node::container([]).with_class_name("a");
    for _ in 1..32 {
      root = Node::container([root]).with_class_name("a");
    }
    let cache = Cache::default();
    let arena = StyleArena::new(&root, None, MatchRoot::Element, cache.tailwind());
    let mut matcher = Matcher::new(&arena);
    let mut scopes = ScopeRoots::default();
    for index in 0..32 {
      let element = arena.element(index);
      for rule in sheet.rules() {
        let chain = scopes.of(
          rule.scope.as_deref().expect("a scope"),
          element,
          &mut matcher,
        );
        assert_eq!(
          chain.proximity(&rule.selectors.slice()[0], element, &mut matcher),
          (index > 0).then_some(1)
        );
      }
    }
    assert_eq!(scopes.chains.len(), 1);
    assert!(matcher.tests <= 32 * 4);
  }

  #[test]
  fn nested_scopes_ask_each_element_about_its_open_roots_once() {
    let depth = 24;
    let sheet = StyleSheet::parse(
      "@scope (.a) { @scope (.a) { @scope (.a) { @scope (.a) { .a { width: 1px } } } } }",
    )
    .expect("stylesheet parses");
    let mut root = Node::container([]).with_class_name("a");

    for _ in 1..depth {
      root = Node::container([root]).with_class_name("a");
    }

    let cache = Cache::default();
    let arena = StyleArena::new(&root, None, MatchRoot::Element, cache.tailwind());
    let mut matcher = Matcher::new(&arena);
    let mut scope_roots = ScopeRoots::default();
    let scope = sheet.rules()[0].scope.as_deref().expect("a scope");

    for index in 0..depth {
      let element = arena.element(index);

      let roots = scope_roots.of(scope, element, &mut matcher);

      // Each nested start matches descendants of the enclosing root.
      assert_eq!(roots.roots.len(), index.saturating_sub(2));
    }
    // One question for each scope, element and root around it, where walking the ancestors at every
    // level asks about their product.
    assert!(scope_roots.steps <= 4 * depth * depth);
  }

  /// How many of the `children` under `depth` boxes of an English document `rules` leaves.
  fn leaves_left(rules: &str, depth: usize, children: Vec<Node>) -> usize {
    let mut root = Node::container(children);
    for _ in 0..depth {
      root = Node::container([root]);
    }
    let context = context(rules);
    let boxes = Boxes::from_node(
      &context,
      root.with_lang(Lang::parse("en").expect("a language")),
    );
    let mut node = boxes.root();
    for _ in 0..depth {
      node = node.children().next().expect("the chain");
    }

    node.children().count()
  }

  // Walking up to the root, or cleaning the value again, for each question is far too slow here.
  #[test]
  fn many_rules_read_an_inherited_state_and_a_long_value_at_once() {
    let many = |selector: &str| format!("{} {{ display: none }}", vec![selector; 2000].join(","));
    let rows = || (0..2000).map(|_| Node::container([]).with_tag_name("p"));

    for selector in ["p:read-only:lang(fr)", "p:read-write:lang(en)"] {
      assert_eq!(
        leaves_left(&many(selector), 150, rows().collect()),
        2000,
        "{selector}"
      );
    }
    assert_eq!(
      leaves_left(
        "p:read-only:lang(en) { display: none }",
        150,
        rows().collect()
      ),
      0
    );

    let input = Node::container([])
      .with_tag_name("input")
      .with_attributes(BTreeMap::from([
        ("placeholder".into(), "p".into()),
        ("value".into(), "a".repeat(10 << 20).into()),
      ]));

    assert_eq!(
      leaves_left(&many("input:placeholder-shown"), 1, vec![input]),
      1
    );
  }
  // Trying every way to divide the ancestors among the rules takes minutes here.
  #[test]
  fn nested_rules_look_for_an_ancestor_that_is_missing_at_once() {
    let rules = |outer: &str| {
      let levels = 8;
      format!(
        "{outer} {{ {} & p {{ display: none }} {}",
        "& * { ".repeat(levels),
        "}".repeat(levels + 1)
      )
    };
    let paragraph = || vec![Node::container([]).with_tag_name("p")];

    assert_eq!(leaves_left(&rules("[data-ready]"), 60, paragraph()), 1);
    assert_eq!(leaves_left(&rules(":root"), 60, paragraph()), 0);
  }
}
