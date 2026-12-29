//! Selector matching over the [`Node`] tree, keeping the `selectors` crate out of the public API.

use std::{
  borrow::Borrow, cell::OnceCell, collections::HashMap, fmt, iter::successors, ops::Deref, ptr,
  rc::Rc, sync::Arc,
};

use rustc_hash::FxHashMap;
use selectors::{
  Element, OpaqueElement, SelectorImpl as SelectorImplTrait,
  attr::{CaseSensitivity, NamespaceConstraint},
  bloom::BloomFilter,
  matching::*,
  parser::{AncestorHashes, Combinator, Component, Selector, SelectorList},
};
use smallvec::SmallVec;

use crate::{
  form_control::{
    InputType, has_attribute, is_disableable_form_control, is_mutable_text_control,
    is_placeholder_shown, required_state, select_display_size, selected_option,
  },
  geometry::Size,
  layout::node::{HtmlTag, Node, NodeKind},
  sort_key::{sort_by, sort_by_key},
  style::{
    BreakpointOverrides, ContainerName, ContainerQuery, ContainerType, Direction, FontUnits,
    LonghandId, MediaQueryList, SizingContext, StyleDeclarationBlock, TwRule,
    rules::{
      selector::{FormState, Ident, PseudoClass, PseudoElement, SelectorImpl},
      stylesheet::{Scope, StyleRule, StyleSheet},
    },
    tw::{TailwindCache, TwSelector},
  },
  viewport::Viewport,
};

/// What the root of a matched tree is.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum MatchRoot {
  /// The root element, which `:root` matches.
  Element,
  /// The initial containing block, which is no element, so the nodes it holds are the root
  /// elements.
  InitialContainingBlock,
}

struct StyleArena<'a> {
  nodes: Vec<StyleNode<'a>>,
  /// Built on the first form state query, so a match pass reads the tree for it once.
  form_controls: OnceCell<FormControls>,
  /// Each node's directionality, built on the first `:dir()` query, as Blink caches it on the node.
  directionality: OnceCell<Box<[Direction]>>,
  /// The language past the root, Blink's `Document::ContentLanguage`, or the inherited language of
  /// an inline `svg` element's host.
  document_lang: Option<&'a str>,
  /// What the root node is.
  root: MatchRoot,
  /// The compiled `tw` rules, which `:-takumi-utility` reads.
  tailwind: &'a TailwindCache,
}

/// Checkedness and selectedness the whole tree decides, by arena index.
#[derive(Default)]
struct FormControls {
  /// The group of each radio button.
  radio_groups: FxHashMap<usize, usize>,
  /// The radio button each group keeps checked, the last one the markup checks.
  checked_radios: Vec<Option<usize>>,
  /// The option each single-selection `<select>` shows selected.
  selected_options: FxHashMap<usize, Option<usize>>,
  /// The first `<legend>` child of each `<fieldset>`.
  first_legends: FxHashMap<usize, usize>,
}

impl FormControls {
  fn new(arena: &StyleArena<'_>) -> Self {
    let mut controls = Self::default();
    let mut form_owners: Vec<Option<usize>> = Vec::with_capacity(arena.nodes.len());
    let mut named_groups: FxHashMap<(Option<usize>, &str), usize> = FxHashMap::default();

    for (index, style_node) in arena.nodes.iter().enumerate() {
      // Tree order puts every parent before its children.
      let form_owner = style_node.parent.and_then(|parent| {
        if arena.nodes[parent].node.is_element(HtmlTag::Form) {
          Some(parent)
        } else {
          form_owners[parent]
        }
      });
      let node = style_node.node;

      form_owners.push(form_owner);

      if let Some(parent) = style_node.parent
        && node.is_element(HtmlTag::Legend)
        && arena.nodes[parent].node.is_element(HtmlTag::Fieldset)
      {
        controls.first_legends.entry(parent).or_insert(index);
      }

      if InputType::of(node) == Some(InputType::Radio) {
        let next_group = controls.checked_radios.len();
        let group = match node.attribute("name").filter(|name| !name.is_empty()) {
          Some(name) => *named_groups.entry((form_owner, name)).or_insert(next_group),
          None => next_group,
        };

        if group == next_group {
          controls.checked_radios.push(None);
        }

        if has_attribute(node, "checked") {
          controls.checked_radios[group] = Some(index);
        }

        controls.radio_groups.insert(index, group);
      } else if node.is_element(HtmlTag::Select) && !has_attribute(node, "multiple") {
        let select = ArenaElement { tree: arena, index };

        controls
          .selected_options
          .insert(index, select.selected_option());
      }
    }

    controls
  }

  /// The radio button its group keeps checked, if any.
  fn checked_radio(&self, radio: usize) -> Option<usize> {
    self
      .radio_groups
      .get(&radio)
      .and_then(|&group| self.checked_radios[group])
  }
}
struct StyleNode<'a> {
  node: &'a Node,
  /// The node's classes, split once for every selector that reads them.
  classes: Box<[&'a str]>,
  parent: Option<usize>,
  prev_sibling: Option<usize>,
  next_sibling: Option<usize>,
  first_child: Option<usize>,
}
#[derive(Clone, Copy)]
struct ArenaElement<'a> {
  tree: &'a StyleArena<'a>,
  index: usize,
}

impl fmt::Debug for ArenaElement<'_> {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.debug_struct("ArenaElement")
      .field("index", &self.index)
      .finish()
  }
}

impl<'a> StyleArena<'a> {
  /// Every node's directionality, in one pass: an `auto` scan stops at descendants with their own
  /// `dir`, so each text is read once.
  fn directionalities(&self) -> Box<[Direction]> {
    let mut directions: Vec<Direction> = Vec::with_capacity(self.nodes.len());

    for style_node in &self.nodes {
      // Tree order puts every parent before its children.
      let node = style_node.node;
      let direction = node
        .own_directionality()
        .unwrap_or_else(|| match style_node.parent {
          Some(parent) if !node.keeps_ltr_directionality() => directions[parent],
          _ => Direction::Ltr,
        });

      directions.push(direction);
    }

    directions.into()
  }

  fn new(
    root: &'a Node,
    document_lang: Option<&'a str>,
    root_kind: MatchRoot,
    tailwind: &'a TailwindCache,
  ) -> Self {
    let mut arena = StyleArena {
      nodes: Vec::new(),
      form_controls: OnceCell::new(),
      directionality: OnceCell::new(),
      document_lang,
      root: root_kind,
      tailwind,
    };
    arena.add_tree(root);
    arena
  }

  /// Adds `root` and its descendants in tree order.
  fn add_tree(&mut self, root: &'a Node) {
    struct ChildFrame<'a> {
      parent_index: usize,
      children: &'a [Node],
      next_child: usize,
      current_prev: Option<usize>,
    }

    let root_index = self.push_node(root, None, None);
    let mut stack = Vec::new();

    if let Some(children) = root.children() {
      stack.push(ChildFrame {
        parent_index: root_index,
        children,
        next_child: 0,
        current_prev: None,
      });
    }

    while let Some(frame) = stack.last_mut() {
      if frame.next_child >= frame.children.len() {
        stack.pop();
        continue;
      }

      let child = &frame.children[frame.next_child];
      let child_prev = frame.current_prev;
      frame.next_child += 1;

      let child_index = self.push_node(child, Some(frame.parent_index), child_prev);
      if child_prev.is_none() {
        self.nodes[frame.parent_index].first_child = Some(child_index);
      }
      frame.current_prev = Some(child_index);

      if let Some(children) = child.children() {
        stack.push(ChildFrame {
          parent_index: child_index,
          children,
          next_child: 0,
          current_prev: None,
        });
      }
    }
  }

  fn push_node(
    &mut self,
    node: &'a Node,
    parent: Option<usize>,
    prev_sibling: Option<usize>,
  ) -> usize {
    let index = self.nodes.len();
    self.nodes.push(StyleNode {
      node,
      classes: node.classes().collect(),
      parent,
      prev_sibling,
      next_sibling: None,
      first_child: None,
    });

    if let Some(prev) = prev_sibling {
      self.nodes[prev].next_sibling = Some(index);
    }

    index
  }
}

fn hash_ascii_case_insensitive(value: &str) -> u32 {
  let mut hash = 0x811c_9dc5u32;
  for byte in value.as_bytes() {
    hash ^= u32::from(byte.to_ascii_lowercase());
    hash = hash.wrapping_mul(0x0100_0193);
  }
  hash
}

/// The hashes of the node's tag, id and classes, as the ancestor bloom filter holds them.
fn node_unique_hashes(node: &Node) -> impl Iterator<Item = u32> {
  node
    .tag_name()
    .into_iter()
    .chain(node.id())
    .chain(node.classes())
    .map(hash_ascii_case_insensitive)
}

fn add_node_unique_hashes_to_filter(node: &Node, filter: &mut BloomFilter) -> bool {
  let mut added = false;

  for hash in node_unique_hashes(node) {
    filter.insert_hash(hash);
    added = true;
  }

  added
}

fn remove_node_unique_hashes_from_filter(node: &Node, filter: &mut BloomFilter) {
  for hash in node_unique_hashes(node) {
    filter.remove_hash(hash);
  }
}

impl<'a> ArenaElement<'a> {
  fn style_node(&self) -> &'a StyleNode<'a> {
    &self.tree.nodes[self.index]
  }

  fn is_initial_containing_block(&self) -> bool {
    self.tree.root == MatchRoot::InitialContainingBlock && self.index == 0
  }

  fn node(&self) -> &'a Node {
    self.style_node().node
  }

  fn matches_form_state(&self, state: FormState) -> bool {
    let node = self.node();

    match state {
      FormState::Disabled => self.is_actually_disabled(),
      FormState::Enabled => {
        (is_disableable_form_control(node)
          || matches!(
            node.html_tag(),
            Some(HtmlTag::Fieldset | HtmlTag::Optgroup | HtmlTag::Option)
          ))
          && !self.is_actually_disabled()
      }
      FormState::Checked => self.is_checked(),
      FormState::Indeterminate => match InputType::of(node) {
        Some(InputType::Radio) => self.form_controls().checked_radio(self.index).is_none(),
        _ => node.is_element(HtmlTag::Progress) && !has_attribute(node, "value"),
      },
      FormState::PlaceholderShown => is_placeholder_shown(node),
      FormState::ReadWrite => self.is_read_write(),
      FormState::ReadOnly => !self.is_read_write(),
      FormState::Required => required_state(node) == Some(true),
      FormState::Optional => required_state(node) == Some(false),
    }
  }

  /// HTML's "actually disabled".
  /// <https://html.spec.whatwg.org/multipage/semantics-other.html#concept-element-disabled>
  fn is_actually_disabled(&self) -> bool {
    let node = self.node();

    if is_disableable_form_control(node) || node.is_element(HtmlTag::Fieldset) {
      return has_attribute(node, "disabled") || self.is_in_disabled_fieldset();
    }

    if node.is_element(HtmlTag::Optgroup) {
      return has_attribute(node, "disabled");
    }

    node.is_element(HtmlTag::Option)
      && (has_attribute(node, "disabled")
        || self.parent_element().is_some_and(|parent| {
          parent.node().is_element(HtmlTag::Optgroup) && has_attribute(parent.node(), "disabled")
        }))
  }

  /// Whether a `<fieldset disabled>` holds it outside that fieldset's first `<legend>` child.
  fn is_in_disabled_fieldset(&self) -> bool {
    let first_legends = &self.form_controls().first_legends;
    let mut child = *self;

    while let Some(parent) = child.parent_element() {
      if parent.node().is_element(HtmlTag::Fieldset)
        && has_attribute(parent.node(), "disabled")
        && first_legends.get(&parent.index) != Some(&child.index)
      {
        return true;
      }

      child = parent;
    }

    false
  }

  /// A checkbox or radio button's checkedness, or an option's selectedness, as parsing the markup
  /// leaves them.
  fn is_checked(&self) -> bool {
    let node = self.node();

    match InputType::of(node) {
      Some(InputType::Checkbox) => has_attribute(node, "checked"),
      Some(InputType::Radio) => self.form_controls().checked_radio(self.index) == Some(self.index),
      _ => node.is_element(HtmlTag::Option) && self.is_selected_option(),
    }
  }

  fn form_controls(&self) -> &'a FormControls {
    self
      .tree
      .form_controls
      .get_or_init(|| FormControls::new(self.tree))
  }

  /// HTML's selectedness of an `<option>`, from `selected` attributes.
  fn is_selected_option(&self) -> bool {
    match self.owner_select() {
      Some(select) if !has_attribute(select.node(), "multiple") => {
        self.form_controls().selected_options.get(&select.index) == Some(&Some(self.index))
      }
      _ => has_attribute(self.node(), "selected"),
    }
  }

  /// The option a single-selection `<select>` shows selected.
  fn selected_option(&self) -> Option<usize> {
    let options: SmallVec<[ArenaElement<'a>; 8]> = self.options().collect();

    selected_option(
      &options,
      select_display_size(self.node()),
      |option| has_attribute(option.node(), "selected"),
      |option| option.is_actually_disabled(),
    )
    .map(|option| option.index)
  }

  /// The `<select>` whose list of options holds this `<option>`.
  fn owner_select(&self) -> Option<Self> {
    let parent = self.parent_element()?;

    if parent.node().is_element(HtmlTag::Select) {
      return Some(parent);
    }

    let grandparent = parent.parent_element()?;

    (parent.node().is_element(HtmlTag::Optgroup) && grandparent.node().is_element(HtmlTag::Select))
      .then_some(grandparent)
  }

  /// A `<select>`'s list of options: its `<option>` children and those of its `<optgroup>`
  /// children, in tree order.
  fn options(&self) -> impl Iterator<Item = ArenaElement<'a>> {
    self.element_children().flat_map(|child| {
      let options: SmallVec<[ArenaElement<'a>; 8]> = if child.node().is_element(HtmlTag::Optgroup) {
        child
          .element_children()
          .filter(|option| option.node().is_element(HtmlTag::Option))
          .collect()
      } else {
        SmallVec::from_iter(child.node().is_element(HtmlTag::Option).then_some(child))
      };

      options
    })
  }

  fn element_children(&self) -> impl Iterator<Item = ArenaElement<'a>> {
    successors(self.first_element_child(), |child| {
      child.next_sibling_element()
    })
  }

  /// HTML's `:read-write`: a mutable text control, or an editable element other than one.
  fn is_read_write(&self) -> bool {
    let node = self.node();

    if InputType::of(node).is_some() || node.is_element(HtmlTag::Textarea) {
      return is_mutable_text_control(node, self.is_actually_disabled());
    }

    let mut current = Some(*self);

    while let Some(element) = current {
      match element.node().attribute("contenteditable") {
        Some(value)
          if value.is_empty()
            || value.eq_ignore_ascii_case("true")
            || value.eq_ignore_ascii_case("plaintext-only") =>
        {
          return true;
        }
        Some(value) if value.eq_ignore_ascii_case("false") => return false,
        _ => current = element.parent_element(),
      }
    }

    false
  }

  /// HTML's [directionality](https://html.spec.whatwg.org/multipage/dom.html#the-directionality).
  fn directionality(&self) -> Direction {
    self
      .tree
      .directionality
      .get_or_init(|| self.tree.directionalities())[self.index]
  }

  fn at(&self, index: Option<usize>) -> Option<Self> {
    index.map(|index| ArenaElement {
      tree: self.tree,
      index,
    })
  }

  /// The first element from `index` on, following `next` past text nodes, which selectors do
  /// not count as siblings or children.
  fn element_from(
    &self,
    mut index: Option<usize>,
    next: impl Fn(&StyleNode<'_>) -> Option<usize>,
  ) -> Option<Self> {
    while let Some(current) = index {
      let style_node = &self.tree.nodes[current];

      if text_of(style_node.node).is_none() {
        return self.at(Some(current));
      }
      index = next(style_node);
    }

    None
  }
}

/// The text of a text node, which selectors do not count as an element; `None` for an element.
fn text_of(node: &Node) -> Option<&str> {
  match &node.kind {
    NodeKind::Text(data) if node.tag_name().is_none() => Some(&data.text),
    _ => None,
  }
}

impl Element for ArenaElement<'_> {
  type Impl = SelectorImpl;

  fn opaque(&self) -> OpaqueElement {
    OpaqueElement::new(self.node())
  }

  fn parent_element(&self) -> Option<Self> {
    self
      .at(self.style_node().parent)
      .filter(|parent| !parent.is_initial_containing_block())
  }

  fn parent_node_is_shadow_root(&self) -> bool {
    false
  }

  fn containing_shadow_host(&self) -> Option<Self> {
    None
  }

  fn is_pseudo_element(&self) -> bool {
    false
  }

  fn prev_sibling_element(&self) -> Option<Self> {
    self.element_from(self.style_node().prev_sibling, |node| node.prev_sibling)
  }

  fn next_sibling_element(&self) -> Option<Self> {
    self.element_from(self.style_node().next_sibling, |node| node.next_sibling)
  }

  fn first_element_child(&self) -> Option<Self> {
    self.element_from(self.style_node().first_child, |node| node.next_sibling)
  }

  fn is_html_element_in_html_document(&self) -> bool {
    true
  }

  fn has_local_name(&self, local_name: &Ident) -> bool {
    self
      .style_node()
      .node
      .tag_name()
      .is_some_and(|tag| tag.eq_ignore_ascii_case(local_name))
  }

  fn has_namespace(&self, _ns: &Ident) -> bool {
    false
  }

  fn is_same_type(&self, other: &Self) -> bool {
    match (self.node().tag_name(), other.node().tag_name()) {
      (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
      (a, b) => a == b,
    }
  }

  fn has_id(&self, id: &Ident, _case_sensitivity: CaseSensitivity) -> bool {
    self.node().id() == Some(&**id)
  }

  fn has_class(&self, name: &Ident, _case_sensitivity: CaseSensitivity) -> bool {
    self
      .style_node()
      .classes
      .iter()
      .any(|class| *class == &**name)
  }

  fn imported_part(&self, _name: &Ident) -> Option<Ident> {
    None
  }

  fn is_part(&self, _name: &Ident) -> bool {
    false
  }

  /// Blink's `:empty`: no element child, and no text with a character in it.
  fn is_empty(&self) -> bool {
    let mut index = self.style_node().first_child;

    while let Some(current) = index {
      let style_node = &self.tree.nodes[current];

      if text_of(style_node.node).is_none_or(|text| !text.is_empty()) {
        return false;
      }
      index = style_node.next_sibling;
    }

    true
  }

  /// Blink's `kPseudoRoot`, the document element.
  fn is_root(&self) -> bool {
    !self.is_initial_containing_block() && self.parent_element().is_none()
  }

  fn has_custom_state(&self, _name: &Ident) -> bool {
    false
  }

  fn attr_matches(
    &self,
    ns: &NamespaceConstraint<&Ident>,
    local_name: &Ident,
    operation: &selectors::attr::AttrSelectorOperation<&Ident>,
  ) -> bool {
    let namespace_supported = match ns {
      NamespaceConstraint::Any => true,
      NamespaceConstraint::Specific(url) => url.is_empty(),
    };
    if !namespace_supported {
      return false;
    }

    self
      .style_node()
      .node
      .attribute(local_name)
      .is_some_and(|value| operation.eval_str(value))
  }
  fn match_non_ts_pseudo_class(
    &self,
    pc: &<Self::Impl as SelectorImplTrait>::NonTSPseudoClass,
    _context: &mut MatchingContext<'_, Self::Impl>,
  ) -> bool {
    let range = match pc {
      PseudoClass::Lang(range) => range,
      PseudoClass::Dir(direction) => {
        return *direction == self.directionality().as_str();
      }
      PseudoClass::FormState(state) => return self.matches_form_state(*state),
      PseudoClass::Utility(id) => {
        return self
          .node()
          .tw_rules(self.tree.tailwind)
          .any(|rule| rule.id == *id);
      }
      PseudoClass::Other(_) => return false,
    };

    // The nearest `lang`, then the document's, as Blink's `Element::ComputeInheritedLanguage` reads
    // them. With none, `:lang()` never matches.
    let mut current = Some(*self);
    while let Some(element) = current {
      if let Some(lang) = element.node().attribute("lang") {
        return lang_matches(lang, range);
      }
      current = element.parent_element();
    }
    self
      .tree
      .document_lang
      .is_some_and(|lang| lang_matches(lang, range))
  }
  fn match_pseudo_element(
    &self,
    _pe: &<Self::Impl as SelectorImplTrait>::PseudoElement,
    _context: &mut MatchingContext<'_, Self::Impl>,
  ) -> bool {
    false
  }

  fn apply_selector_flags(&self, _flags: ElementSelectorFlags) {}
  fn is_link(&self) -> bool {
    false
  }
  fn is_html_slot_element(&self) -> bool {
    false
  }
  fn add_element_unique_hashes(&self, filter: &mut BloomFilter) -> bool {
    add_node_unique_hashes_to_filter(self.node(), filter)
  }
}

/// A matched declaration block: a stylesheet rule's, or the rule a `tw` utility compiles to.
#[derive(Debug, Clone)]
enum MatchedBlock<'a> {
  Sheet(&'a StyleDeclarationBlock),
  Tw(Arc<TwRule>),
}

/// A declaration block and its place in the cascade, as in Blink's `MatchedProperties`.
#[derive(Debug, Clone)]
pub(crate) struct MatchedProperties<'a> {
  block: MatchedBlock<'a>,
  pub(crate) layer: usize,
  /// Sheet rules in source order, then utilities in Tailwind order.
  pub(crate) position: usize,
}

impl Deref for MatchedProperties<'_> {
  type Target = StyleDeclarationBlock;

  fn deref(&self) -> &StyleDeclarationBlock {
    match &self.block {
      MatchedBlock::Sheet(declarations) => declarations,
      MatchedBlock::Tw(rule) => &rule.declarations,
    }
  }
}

/// Names a matched rule the same on every element of a render: a stylesheet rule by its position,
/// a `tw` rule by its utility.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum RuleId {
  Sheet(usize),
  Tw(u64),
}

/// Declaration blocks that apply to one element, split by `!important`.
#[derive(Debug, Default, Clone)]
pub(crate) struct MatchedDeclarationsView<'a> {
  blocks: SmallVec<[MatchedProperties<'a>; 4]>,
  important_start: usize,
}

impl<'a> MatchedDeclarationsView<'a> {
  /// Blocks without `!important`, in cascade order.
  pub(crate) fn normal(&self) -> &[MatchedProperties<'a>] {
    &self.blocks[..self.important_start]
  }

  /// Blocks marked `!important`, in cascade order.
  pub(crate) fn important(&self) -> &[MatchedProperties<'a>] {
    &self.blocks[self.important_start..]
  }

  /// Each block's rule and whether it is `!important`, which name the same block on every element.
  pub(crate) fn rules(&self) -> impl ExactSizeIterator<Item = (RuleId, bool)> {
    self.blocks.iter().enumerate().map(|(index, matched)| {
      let id = match &matched.block {
        MatchedBlock::Sheet(_) => RuleId::Sheet(matched.position),
        MatchedBlock::Tw(rule) => RuleId::Tw(rule.id),
      };
      (id, index >= self.important_start)
    })
  }

  /// Whether a matched declaration may copy a non-inherited value from the parent.
  pub(crate) fn inherits_explicitly(&self) -> bool {
    self.blocks.iter().any(|block| block.inherits_explicitly())
  }
}

/// Per-node matching result: the element's own declarations plus declarations
/// for any matched `::before` / `::after` pseudo-elements.
#[derive(Debug, Default, Clone)]
pub(crate) struct NodeMatchedDeclarations<'a> {
  element: MatchedDeclarationsView<'a>,
  /// Boxed, as few elements have one and every node of the tree holds this.
  before: Option<Box<MatchedDeclarationsView<'a>>>,
  after: Option<Box<MatchedDeclarationsView<'a>>>,
  /// A radio button whose `checked` a later one of its group overrides or the node lacks.
  pub(crate) unchecked_radio: bool,
}

impl<'a> NodeMatchedDeclarations<'a> {
  /// Declarations matching the element itself.
  pub fn element(&self) -> &MatchedDeclarationsView<'a> {
    &self.element
  }

  /// Declarations matching the element's `::before`, if any rule targeted it.
  pub fn before(&self) -> Option<&MatchedDeclarationsView<'a>> {
    self.before.as_deref()
  }

  /// Declarations matching the element's `::after`, if any rule targeted it.
  pub fn after(&self) -> Option<&MatchedDeclarationsView<'a>> {
    self.after.as_deref()
  }
}

#[derive(Debug, Clone)]
struct MatchedRule<'a> {
  sort_key: u128,
  properties: MatchedProperties<'a>,
}

impl<'a> MatchedRule<'a> {
  const IMPORTANT: u128 = 1 << 112;

  /// Blink's `MatchedRule::SortKey` and position, with importance and 32-bit layer order.
  fn new(
    properties: MatchedProperties<'a>,
    important: bool,
    layers: usize,
    specificity: u32,
    proximity: u32,
  ) -> Self {
    let layer = if important {
      layers - properties.layer
    } else {
      properties.layer
    };
    let layer = u32::try_from(layer).unwrap_or(u32::MAX);
    let proximity = u16::MAX - u16::try_from(proximity).unwrap_or(u16::MAX);
    let position = u32::try_from(properties.position).unwrap_or(u32::MAX);
    let sort_key = (if important { Self::IMPORTANT } else { 0 })
      | (u128::from(layer) << 80)
      | (u128::from(specificity) << 48)
      | (u128::from(proximity) << 32)
      | u128::from(position);

    Self {
      sort_key,
      properties,
    }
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
  by_id: HashMap<String, Vec<usize>>,
  by_class: HashMap<String, Vec<usize>>,
  by_attribute: HashMap<String, Vec<usize>>,
  by_tag: HashMap<String, Vec<usize>>,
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
  fn candidates(&self, node: &Node, matching_media: &[bool], out: &mut Vec<usize>) {
    out.clear();
    out.extend_from_slice(&self.unindexed);

    if let Some(id) = node.id()
      && let Some(rules) = self.by_id.get(id)
    {
      out.extend_from_slice(rules);
    }

    let mut classes: SmallVec<[&str; 16]> = node.classes().collect();
    classes.sort_unstable();
    classes.dedup();

    for class in classes {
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

/// After this many elements the caches of `:has()` start over, since they keep a bloom filter of
/// 4 KB for each element one is asked of, and only its descendants and later siblings ask again.
const RELATIVE_SELECTOR_CACHE_ELEMENTS: usize = 512;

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
) -> Vec<NodeMatchedDeclarations<'a>> {
  match_stylesheets_in_containers(
    root,
    stylesheets,
    viewport,
    tailwind,
    None,
    None,
    MatchRoot::Element,
  )
}

/// The declaration blocks of `stylesheets` that apply to each node under `root`, in tree order, in a
/// document of `document_lang`, with the query containers `@container` rules read, by their place in
/// `root`, without which no container query holds.
/// Approximate: same-named layers of different sheets stay apart.
pub(crate) fn match_stylesheets_in_containers<'a>(
  root: &Node,
  stylesheets: &[&'a StyleSheet],
  viewport: Viewport,
  tailwind: &TailwindCache,
  containers: Option<&QueryContainers>,
  document_lang: Option<&str>,
  root_kind: MatchRoot,
) -> Vec<NodeMatchedDeclarations<'a>> {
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
  let mut per_node = vec![NodeMatchedDeclarations::default(); node_count];

  for (index, matched) in per_node.iter_mut().enumerate() {
    let element = ArenaElement {
      tree: &arena,
      index,
    };

    matched.unchecked_radio =
      InputType::of(element.node()) == Some(InputType::Radio) && !element.is_checked();
  }
  let (tw_order, reaching_tw_rules) = tw_rule_order(&arena, tailwind);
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

  // Every distinct media query list gates some rule, so none matching means no
  // stylesheet rule applies. Without utilities either, skip the matching walk.
  if placements
    .iter()
    .all(|placement| !placement.matching_media.contains(&true))
    && tw_order.is_empty()
  {
    return per_node;
  }

  // Indexed by `SelectorTarget`, each emptied into the node's view once it is matched.
  let mut node_rules: [Vec<MatchedRule<'a>>; 3] = Default::default();

  let mut ancestor_bloom_filter = BloomFilter::new();
  let mut ancestor_stack: Vec<usize> = Vec::new();

  let mut candidates = Vec::new();

  let mut element_caches = SelectorCaches::default();
  let mut pseudo_caches = SelectorCaches::default();
  let mut scope_roots = ScopeRoots::default();

  // In preorder, one counting filter along the ancestor chain stands in for a filter per node.
  for (i, matched) in per_node.iter_mut().enumerate() {
    if i % RELATIVE_SELECTOR_CACHE_ELEMENTS == 0 {
      for caches in [&mut element_caches, &mut pseudo_caches] {
        caches.relative_selector = Default::default();
        caches.relative_selector_filter_map = Default::default();
      }
    }

    while ancestor_stack.last().copied() != arena.nodes[i].parent {
      let Some(left) = ancestor_stack.pop() else {
        break;
      };
      remove_node_unique_hashes_from_filter(arena.nodes[left].node, &mut ancestor_bloom_filter);
    }

    let element = ArenaElement {
      tree: &arena,
      index: i,
    };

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

    let mut element_ctx = MatchingContext::new(
      MatchingMode::Normal,
      Some(&ancestor_bloom_filter),
      &mut element_caches,
      QuirksMode::NoQuirks,
      NeedsSelectorFlags::No,
      MatchingForInvalidation::No,
    );
    let mut pseudo_ctx = MatchingContext::new(
      MatchingMode::ForStatelessPseudoElement,
      Some(&ancestor_bloom_filter),
      &mut pseudo_caches,
      QuirksMode::NoQuirks,
      NeedsSelectorFlags::No,
      MatchingForInvalidation::No,
    );

    for placement in &placements {
      let rule_index = placement.sheet.rule_index();

      rule_index.candidates(
        arena.nodes[i].node,
        &placement.matching_media,
        &mut candidates,
      );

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

        let roots = match &rule.scope {
          Some(scope) => scope_roots.of(scope, element, &mut element_ctx),
          None => SmallVec::from_slice(&[(None, u32::MAX)]),
        };

        // The highest specificity a selector matches with under any root, the closest root's
        // proximity among equals, as each root's match is a declaration of its own in Blink.
        let mut best: [Option<(u32, u32)>; 3] = [None; 3];

        for (root, proximity) in roots {
          element_ctx.scope_element = root;
          pseudo_ctx.scope_element = root;

          for (selector_index, selector) in rule.selectors.slice().iter().enumerate() {
            let Some(target) = selector_target(selector) else {
              continue;
            };
            if !matches_pseudo && target != SelectorTarget::Element {
              continue;
            }
            let (holds, ctx) = if target == SelectorTarget::Element {
              (element_holds, &mut element_ctx)
            } else {
              (pseudo_holds, &mut pseudo_ctx)
            };

            if !holds {
              continue;
            }
            if early_reject_by_local_name(selector, 0, element) {
              continue;
            }

            if matches_selector(
              selector,
              0,
              Some(&ancestor_hashes[selector_index]),
              element,
              ctx,
            ) {
              let slot = &mut best[target as usize];
              let matched = (selector.specificity(), proximity);

              // Higher specificity first, then the closer root.
              if slot.is_none_or(|(specificity, closest)| {
                (matched.0, u32::MAX - matched.1) > (specificity, u32::MAX - closest)
              }) {
                *slot = Some(matched);
              }
            }
          }
        }
        element_ctx.scope_element = None;
        pseudo_ctx.scope_element = None;

        for (best, bucket) in best.into_iter().zip(node_rules.iter_mut()) {
          record_matches(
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
          .is_none_or(|condition| matches_selector(condition, 0, None, element, &mut element_ctx))
          .then(|| rule.specificity(None)),
        TwSelector::Nested { list, .. } => list
          .slice()
          .iter()
          .enumerate()
          .filter(|&(index, selector)| {
            !early_reject_by_local_name(selector, 0, element)
              && matches_selector(
                selector,
                0,
                ancestor_hashes.map(|hashes: &[AncestorHashes]| &hashes[index]),
                element,
                &mut element_ctx,
              )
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

    finalize_bucket(element_rules, &mut matched.element);
    matched.before = take_pseudo_bucket(before).map(Box::new);
    matched.after = take_pseudo_bucket(after).map(Box::new);
    ancestor_stack.push(i);
    add_node_unique_hashes_to_filter(arena.nodes[i].node, &mut ancestor_bloom_filter);
  }

  per_node
}

/// A query container as a layout left it: its `container-type`, its names, the size of its content
/// box, and the font sizes its relative lengths resolve in.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct QueryContainer {
  pub(crate) container_type: ContainerType,
  pub(crate) name: ContainerName,
  pub(crate) size: Size<f32>,
  /// What a relative length in a query reads: the container's own font and line height.
  pub(crate) font: QueryFont,
}

impl QueryContainer {
  /// The sizes container units read inside it: its own on the axes it contains, `outer`'s on the
  /// others.
  pub(crate) fn size_within(&self, outer: Size<Option<f32>>) -> Size<Option<f32>> {
    let contained = self.contained_size();

    Size {
      width: contained.width.or(outer.width),
      height: contained.height.or(outer.height),
    }
  }

  /// Its size on the axes its `container-type` contains, the others unknown.
  fn contained_size(&self) -> Size<Option<f32>> {
    Size {
      width: self
        .container_type
        .contains_inline_size()
        .then_some(self.size.width),
      height: self
        .container_type
        .contains_block_size()
        .then_some(self.size.height),
    }
  }
}

/// A container's font metrics, which the relative lengths in a query read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct QueryFont {
  pub(crate) font_size: f32,
  pub(crate) root_font_size: Option<f32>,
  pub(crate) line_height: f32,
  pub(crate) root_line_height: Option<f32>,
  pub(crate) root_cap: Option<f32>,
  pub(crate) units: FontUnits,
}

impl QueryFont {
  /// The metrics of a box sized in `sizing`.
  pub(crate) fn of(sizing: &SizingContext) -> Self {
    Self {
      font_size: sizing.font_size,
      root_font_size: sizing.root_font_size,
      line_height: sizing.line_height,
      root_line_height: sizing.root_line_height,
      root_cap: sizing.root_cap,
      units: FontUnits {
        ch: sizing.ch,
        ex: sizing.ex,
        cap: sizing.cap,
      },
    }
  }

  /// A query's sizing at `viewport` in these metrics.
  fn sizing(self, viewport: Viewport) -> SizingContext {
    let mut sizing = SizingContext::for_media(viewport).with_font_metrics(
      self.font_size,
      self.root_font_size,
      self.line_height,
      self.root_line_height,
      self.units,
    );

    sizing.root_cap = self.root_cap;
    sizing
  }
}

/// The query containers of a tree, by their place in its pre-order.
pub(crate) type QueryContainers = FxHashMap<usize, QueryContainer>;

/// Whether every one of `queries` holds, as [`container_query_holds`] decides.
fn container_queries_hold<Q: Borrow<ContainerQuery>>(
  queries: &[Q],
  start: Option<ArenaElement<'_>>,
  containers: Option<&QueryContainers>,
  viewport: Viewport,
) -> bool {
  queries
    .iter()
    .all(|query| container_query_holds(query.borrow(), start, containers, viewport))
}

/// Whether a condition of `query` holds of its query container: the nearest of `start` and its
/// ancestors that the condition names, if it names one, and whose `container-type` contains each
/// axis it reads, if it asks about a size. <https://drafts.csswg.org/css-conditional-5/#container-rule>
fn container_query_holds(
  query: &ContainerQuery,
  start: Option<ArenaElement<'_>>,
  containers: Option<&QueryContainers>,
  viewport: Viewport,
) -> bool {
  let Some(containers) = containers else {
    return false;
  };

  query.conditions().iter().any(|condition| {
    let reads_block_axis = condition.reads_block_axis();
    let found = successors(start, Element::parent_element).find_map(|ancestor| {
      containers
        .get(&ancestor.index)
        .filter(|container| {
          (!condition.queries_size()
            || if reads_block_axis {
              container.container_type.contains_block_size()
            } else {
              container.container_type.contains_inline_size()
            })
            && condition
              .name
              .as_deref()
              .is_none_or(|name| container.name.has(name))
        })
        .map(|container| (ancestor, container))
    });

    found.is_some_and(|(element, container)| {
      let mut sizing = container.font.sizing(viewport);

      // A container unit in the query reads the container's own query containers, as Blink's
      // `CSSContainerValues` starts from the container's parent and `FindSizeForContainerAxis`
      // looks for each axis on its own.
      let outer_size = |axis: fn(Size<Option<f32>>) -> Option<f32>| {
        successors(element.parent_element(), Element::parent_element).find_map(|ancestor| {
          containers
            .get(&ancestor.index)
            .and_then(|outer| axis(outer.contained_size()))
        })
      };

      sizing.container_size = Size {
        width: outer_size(|size| size.width),
        height: outer_size(|size| size.height),
      };
      condition.matches(container.contained_size(), viewport, &sizing)
    })
  })
}

/// The roots of each `@scope` rule along the ancestor chain of the element being matched, so that
/// an element reads what its parent found instead of walking its ancestors again.
#[derive(Default)]
struct ScopeRoots {
  chains: FxHashMap<*const Scope, Vec<ScopeFrame>>,
  /// How many elements were asked whether they start or end a scope.
  #[cfg(test)]
  steps: usize,
}

/// What one scope holds at one element, whose place in the chain is its depth in the tree.
#[derive(Clone)]
struct ScopeFrame {
  /// The element's place in the arena.
  index: usize,
  /// The roots the element is in scope of, outermost first.
  roots: SmallVec<[ScopeRoot; 2]>,
}

/// An element a scope is rooted at.
#[derive(Clone)]
struct ScopeRoot {
  element: OpaqueElement,
  /// How many ancestors the root has.
  depth: usize,
  /// The depths of the enclosing scope's roots it is a root under, outermost first. Empty without
  /// an enclosing scope.
  outer: Rc<[usize]>,
}

impl ScopeFrame {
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
  /// The roots `scope` puts `element` in scope of, closest first, each with how many generations up
  /// it is: an inclusive ancestor its start selectors match, or without them the parent of the
  /// `<style>` or `<link>` element holding the rule, the tree's root for a sheet no element holds,
  /// with no element its end selectors match from `element` up to and including it. Inside another
  /// `@scope`, a root must be in that scope from an outer root `element` is in scope of too.
  /// <https://drafts.csswg.org/css-cascade-6/#scope-limits>
  ///
  /// Approximate: a sheet no element holds, such as one a caller passes in, roots at the tree's
  /// root, where Blink's `ImplicitScopeTrigger` roots nothing for a sheet without an owner node.
  fn of(
    &mut self,
    scope: &Scope,
    element: ArenaElement<'_>,
    ctx: &mut MatchingContext<'_, SelectorImpl>,
  ) -> SmallVec<[(Option<OpaqueElement>, u32); 2]> {
    self.reach(scope, element, ctx);

    let Some((frame, ancestors)) = self
      .chains
      .get(&ptr::from_ref(scope))
      .and_then(|chain| chain.split_last())
    else {
      return SmallVec::new();
    };

    frame
      .roots
      .iter()
      .rev()
      .map(|root| (Some(root.element), (ancestors.len() - root.depth) as u32))
      .collect()
  }

  /// Leaves the chains of `scope` and the scopes around it ending at `element`.
  fn reach(
    &mut self,
    scope: &Scope,
    element: ArenaElement<'_>,
    ctx: &mut MatchingContext<'_, SelectorImpl>,
  ) {
    let mut chain = self
      .chains
      .remove(&ptr::from_ref(scope))
      .unwrap_or_default();
    let mut missing: SmallVec<[ArenaElement<'_>; 8]> = SmallVec::new();
    let mut current = Some(element);

    // An ancestor comes before what it holds in tree order, so a frame past `current` is on another
    // branch.
    while let Some(ancestor) = current {
      while chain
        .last()
        .is_some_and(|frame| frame.index > ancestor.index)
      {
        chain.pop();
      }
      if chain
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
        self.reach(parent, element, ctx);
      }

      let frame = self.enter(scope, element, chain.last(), chain.len(), ctx);

      chain.push(frame);
    }
    self.chains.insert(ptr::from_ref(scope), chain);
  }

  /// What `scope` holds at `element`, `depth` generations below the tree's root, from what it holds
  /// at the element's parent.
  fn enter(
    &mut self,
    scope: &Scope,
    element: ArenaElement<'_>,
    parent: Option<&ScopeFrame>,
    depth: usize,
    ctx: &mut MatchingContext<'_, SelectorImpl>,
  ) -> ScopeFrame {
    #[cfg(test)]
    let mut steps = 0;
    let mut matches = |selectors: &SelectorList<SelectorImpl>, root: Option<OpaqueElement>| {
      #[cfg(test)]
      {
        steps += 1;
      }
      ctx.nest_for_scope(root, |ctx| {
        selectors
          .slice()
          .iter()
          .any(|selector| matches_selector(selector, 0, None, element, ctx))
      })
    };
    let enclosing = scope
      .parent
      .as_deref()
      .and_then(|parent| self.chains.get(&ptr::from_ref(parent)))
      .and_then(|chain| chain.last());
    let is_owner = |element: ArenaElement<'_>| match scope.owner {
      Some(owner) => element.node().metadata.style_owner == Some(owner),
      None => depth == 0,
    };
    let is_root =
      |matches: &mut dyn FnMut(&SelectorList<SelectorImpl>, Option<OpaqueElement>) -> bool,
       outer: Option<OpaqueElement>| match &scope.start {
        Some(start) => matches(start, outer),
        None => is_owner(element),
      };
    let own = match enclosing {
      None => is_root(&mut matches, None).then(|| Rc::from([])),
      Some(enclosing) => {
        let outer: SmallVec<[usize; 8]> = enclosing
          .roots
          .iter()
          .filter(|outer| is_root(&mut matches, Some(outer.element)))
          .map(|outer| outer.depth)
          .collect();

        (!outer.is_empty()).then(|| Rc::from(&*outer))
      }
    }
    .map(|outer| ScopeRoot {
      element: element.opaque(),
      depth,
      outer,
    });
    let roots = parent
      .into_iter()
      .flat_map(|parent| &parent.roots)
      .filter(|root| enclosing.is_none_or(|enclosing| enclosing.holds_any(&root.outer)))
      .cloned()
      .chain(own)
      .filter(|root| {
        scope
          .end
          .as_ref()
          .is_none_or(|end| !matches(end, Some(root.element)))
      })
      .collect();

    #[cfg(test)]
    {
      self.steps += steps;
    }
    ScopeFrame {
      index: element.index,
      roots,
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
fn record_matches<'a>(
  rule: &'a StyleRule,
  source_order: usize,
  layer_offset: usize,
  layers: usize,
  best_specificity: Option<(u32, u32)>,
  bucket: &mut Vec<MatchedRule<'a>>,
) {
  let Some((specificity, proximity)) = best_specificity else {
    return;
  };
  let layer = rule.layer_order.map(|layer| layer_offset + layer);

  for warning in &rule.normal_declarations.warnings {
    warning.say();
  }

  for (important, declarations) in [
    (false, &rule.normal_declarations),
    (true, &rule.important_declarations),
  ] {
    if !declarations.is_empty() {
      bucket.push(MatchedRule::new(
        MatchedProperties {
          block: MatchedBlock::Sheet(declarations),
          layer: layer.unwrap_or(layers),
          position: source_order,
        },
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
fn record_tw_match<'a>(
  tw_rule: &Arc<TwRule>,
  specificity: u32,
  source_order: usize,
  layers: usize,
  bucket: &mut Vec<MatchedRule<'a>>,
) {
  bucket.push(MatchedRule::new(
    MatchedProperties {
      block: MatchedBlock::Tw(Arc::clone(tw_rule)),
      layer: layers - 1,
      position: source_order,
    },
    tw_rule.important,
    layers,
    specificity,
    u32::MAX,
  ));
}

fn finalize_bucket<'a>(
  rules: &mut Vec<MatchedRule<'a>>,
  matched: &mut MatchedDeclarationsView<'a>,
) {
  sort_by_key(rules, |rule| rule.sort_key);

  matched.blocks.reserve(rules.len());
  for rule in rules.drain(..) {
    if rule.sort_key < MatchedRule::IMPORTANT {
      matched.important_start += 1;
    }
    matched.blocks.push(rule.properties);
  }
}

fn take_pseudo_bucket<'a>(rules: &mut Vec<MatchedRule<'a>>) -> Option<MatchedDeclarationsView<'a>> {
  // `content` does not inherit, and its initial `normal` computes to `none` on these pseudo-elements.
  let sets_content = rules.iter().any(|rule| {
    rule
      .properties
      .iter()
      .any(|declaration| declaration.affects(LonghandId::Content))
  });

  if !sets_content {
    rules.clear();
    return None;
  }
  let mut view = MatchedDeclarationsView::default();
  finalize_bucket(rules, &mut view);
  Some(view)
}

/// The places of the rules `tw` utilities in `arena` compile to, in Tailwind's sort of them: the
/// stylesheet a render's utilities would compile to. With them, the rules whose selectors reach
/// past their owners.
fn tw_rule_order<'a>(
  arena: &StyleArena<'a>,
  tailwind: &TailwindCache,
) -> (FxHashMap<u64, usize>, Vec<ReachingTwRule<'a>>) {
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
  let order = sorted
    .into_iter()
    .enumerate()
    .map(|(place, rule)| (rule.id, place))
    .collect();

  (order, reaching)
}

/// A `tw` rule whose selector reaches past its owner, which every element is matched against, with
/// the bloom filter hashes of its selectors.
struct ReachingTwRule<'a> {
  rule: &'a Arc<TwRule>,
  ancestor_hashes: Box<[AncestorHashes]>,
}

/// Whether the language `lang` matches `range`, as stable Blink's `SelectorChecker` matches
/// `:lang()`: a malformed or empty `lang` never matches, and `range` matches it as a prefix that
/// ends at a subtag.
fn lang_matches(lang: &str, range: &str) -> bool {
  is_valid_language_tag(lang)
    && lang
      .get(..range.len())
      .is_some_and(|prefix| prefix.eq_ignore_ascii_case(range))
    && matches!(lang.as_bytes().get(range.len()), None | Some(b'-'))
}

/// Whether `tag` is a well-formed RFC 5646 language tag, as Blink's `IsValidBCP47Value` checks one:
/// hyphen-separated subtags of one to eight characters, the first alphabetic and the rest
/// alphanumeric.
fn is_valid_language_tag(tag: &str) -> bool {
  tag.split('-').enumerate().all(|(index, subtag)| {
    (1..=8).contains(&subtag.len())
      && subtag.bytes().all(|byte| {
        if index == 0 {
          byte.is_ascii_alphabetic()
        } else {
          byte.is_ascii_alphanumeric()
        }
      })
  })
}

#[cfg(test)]
mod tests {
  use std::{collections::BTreeMap, sync::Arc};

  use selectors::matching::{
    MatchingContext, MatchingForInvalidation, MatchingMode, NeedsSelectorFlags, QuirksMode,
    SelectorCaches,
  };

  use super::{ArenaElement, MatchRoot, ScopeRoots, StyleArena, lang_matches};
  use crate::{
    context::RenderContext,
    layout::{node::Node, tree::RenderNode},
    resources::{cache::Cache, font::Fonts},
    style::{Length, SizingContext, StyleSheet},
    viewport::Viewport,
  };

  fn context(css: &str) -> RenderContext {
    RenderContext::builder()
      .fonts(Fonts::default().snapshot())
      .sizing(
        SizingContext::builder()
          .viewport(Viewport::default())
          .build(),
      )
      .stylesheet(Arc::new(StyleSheet::parse(css).expect("stylesheet parses")))
      .build()
  }

  #[test]
  fn a_malformed_or_empty_lang_never_matches() {
    assert!(lang_matches("en-US", "en"));
    assert!(lang_matches("EN", "en"));
    assert!(!lang_matches("en-", "en"));
    assert!(!lang_matches("en_US", "en"));
    assert!(!lang_matches("english-x", "en"));
    assert!(!lang_matches("", "en"));
  }

  #[test]
  fn a_class_splits_on_ascii_whitespace_only() {
    let context = context(".a > .c { display: none }");
    let parent = |class_name: &str| {
      Node::container([Node::container([]).with_class_name("c")]).with_class_name(class_name)
    };
    let root = RenderNode::from_node(
      &context,
      Node::container([parent("x\ta\n"), parent("a\u{a0}x")]),
    );
    let kept: Vec<_> = root
      .children
      .as_deref()
      .expect("children")
      .iter()
      .map(|parent| parent.children.as_deref().map_or(0, <[_]>::len))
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
      RenderNode::from_initial_containing_block(&context, Node::container([html]));
    let html = &initial_containing_block.children.as_deref().expect("root")[0];
    let body = &html.children.as_deref().expect("body")[0];

    // The initial containing block is no element, so no selector reaches it or past it.
    assert_ne!(
      initial_containing_block.context.style.box_data.padding_left,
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
    let root = RenderNode::from_node(&context, Node::container(siblings));

    root.children.as_deref().map_or(0, <[_]>::len) == 3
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

    index.candidates(node, &index.matching_media(Viewport::default()), &mut out);
    out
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
    let mut caches = SelectorCaches::default();
    let mut ctx = MatchingContext::new(
      MatchingMode::Normal,
      None,
      &mut caches,
      QuirksMode::NoQuirks,
      NeedsSelectorFlags::No,
      MatchingForInvalidation::No,
    );
    let mut scope_roots = ScopeRoots::default();
    let scope = sheet.rules()[0].scope.as_deref().expect("a scope");

    for index in 0..depth {
      let element = ArenaElement {
        tree: &arena,
        index,
      };

      let roots = scope_roots.of(scope, element, &mut ctx);

      // Each nested start matches descendants of the enclosing root.
      assert_eq!(roots.len(), index.saturating_sub(2));
    }
    // One question for each scope, element and root around it, where walking the ancestors at every
    // level asks about their product.
    assert!(scope_roots.steps <= 4 * depth * depth);
  }
}
