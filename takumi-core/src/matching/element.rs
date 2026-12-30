//! The selector engine's element view, indexed in tree order.

use std::{cell::OnceCell, fmt, iter::successors};

use rustc_hash::FxHashMap;
use selectors::{
  Element, OpaqueElement, SelectorImpl as SelectorImplTrait,
  attr::{AttrSelectorOperation, CaseSensitivity, NamespaceConstraint},
  bloom::BloomFilter,
  matching::{ElementSelectorFlags, MatchingContext},
};
use smallvec::SmallVec;

use super::MatchRoot;
use crate::{
  form_control::{
    InputType, has_attribute, is_disableable_form_control, is_mutable_text_control,
    is_placeholder_shown, required_state, select_display_size, selected_option,
  },
  layout::node::{HtmlTag, Node, NodeKind},
  style::{
    Direction,
    rules::selector::{FormState, Ident, PseudoClass, SelectorImpl, hash_ascii_case_insensitive},
    tw::TailwindCache,
  },
};

pub(super) struct StyleArena<'a> {
  pub(super) nodes: Vec<StyleNode<'a>>,
  /// A memo for each node, made when a selector first asks for one.
  memos: OnceCell<Box<[Memo]>>,
  form_controls: FormControls,
  /// The language past the root, Blink's `Document::ContentLanguage`, or the inherited language of
  /// an inline `svg` element's host.
  document_lang: Option<&'a str>,
  /// What the root node is.
  root: MatchRoot,
  /// The compiled `tw` rules, which `:-takumi-utility` reads.
  tailwind: &'a TailwindCache,
}

/// Checkedness and selectedness the whole tree decides, by arena index. Empty in a tree without an
/// `<input>`, `<select>`, or `<legend>`.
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

    if !arena.nodes.iter().any(|style_node| {
      matches!(
        style_node.node.html_tag(),
        Some(HtmlTag::Input | HtmlTag::Select | HtmlTag::Legend)
      )
    }) {
      return controls;
    }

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
        let select = arena.element(index);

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
/// Where an element's language comes from.
#[derive(Clone, Copy)]
enum Language {
  /// The `lang` of the element at this arena index, the nearest that has one.
  Of(usize),
  /// The document's, as no element up to the root has a `lang`.
  Document,
  /// The nearest `lang` is malformed or empty, which `:lang()` never matches.
  Malformed,
}

/// What selectors have asked of one element, each filled at the first question.
#[derive(Default)]
struct Memo {
  /// The ids of the node's `tw` rules, ascending, for `:-takumi-utility` to search.
  utilities: OnceCell<Box<[u64]>>,
  language: OnceCell<Language>,
  /// Whether the nearest `contenteditable` makes the node editable.
  editable: OnceCell<bool>,
  placeholder_shown: OnceCell<bool>,
}

pub(super) struct StyleNode<'a> {
  pub(super) node: &'a Node,
  /// The element's directionality, kept on the node as Blink does.
  direction: Direction,
  /// The node's classes, split once for every selector that reads them.
  pub(super) classes: Box<[&'a str]>,
  pub(super) parent: Option<usize>,
  prev_sibling: Option<usize>,
  next_sibling: Option<usize>,
  first_child: Option<usize>,
}
#[derive(Clone, Copy)]
pub(super) struct ArenaElement<'a> {
  tree: &'a StyleArena<'a>,
  pub(super) index: usize,
}

impl fmt::Debug for ArenaElement<'_> {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.debug_struct("ArenaElement")
      .field("index", &self.index)
      .finish()
  }
}

impl<'a> StyleArena<'a> {
  pub(super) fn new(
    root: &'a Node,
    document_lang: Option<&'a str>,
    root_kind: MatchRoot,
    tailwind: &'a TailwindCache,
  ) -> Self {
    let mut arena = StyleArena {
      nodes: Vec::new(),
      memos: OnceCell::new(),
      form_controls: FormControls::default(),
      document_lang,
      root: root_kind,
      tailwind,
    };
    arena.add_tree(root);
    arena.form_controls = FormControls::new(&arena);
    arena
  }

  pub(super) fn element(&self, index: usize) -> ArenaElement<'_> {
    ArenaElement { tree: self, index }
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
    let direction = node.own_directionality().unwrap_or_else(|| match parent {
      Some(parent) if !node.keeps_ltr_directionality() => self.nodes[parent].direction,
      _ => Direction::Ltr,
    });

    self
      .nodes
      .push(StyleNode::new(node, direction, parent, prev_sibling));

    if let Some(prev) = prev_sibling {
      self.nodes[prev].next_sibling = Some(index);
    }

    index
  }
}

impl<'a> StyleNode<'a> {
  pub(super) fn new(
    node: &'a Node,
    direction: Direction,
    parent: Option<usize>,
    prev_sibling: Option<usize>,
  ) -> Self {
    let mut classes: Vec<_> = node.classes().collect();
    classes.sort_unstable();
    classes.dedup();

    Self {
      node,
      direction,
      classes: classes.into_boxed_slice(),
      parent,
      prev_sibling,
      next_sibling: None,
      first_child: None,
    }
  }

  fn hashes(&self) -> impl Iterator<Item = u32> {
    self
      .node
      .tag_name()
      .into_iter()
      .chain(self.node.id())
      .chain(self.classes.iter().copied())
      .map(hash_ascii_case_insensitive)
  }

  pub(super) fn add_hashes(&self, filter: &mut BloomFilter) -> bool {
    let mut added = false;
    for hash in self.hashes() {
      filter.insert_hash(hash);
      added = true;
    }
    added
  }

  pub(super) fn remove_hashes(&self, filter: &mut BloomFilter) {
    for hash in self.hashes() {
      filter.remove_hash(hash);
    }
  }
}

impl<'a> ArenaElement<'a> {
  fn style_node(&self) -> &'a StyleNode<'a> {
    &self.tree.nodes[self.index]
  }

  pub(super) fn is_initial_containing_block(&self) -> bool {
    self.tree.root == MatchRoot::InitialContainingBlock && self.index == 0
  }

  pub(super) fn node(&self) -> &'a Node {
    self.style_node().node
  }

  fn memo(&self) -> &'a Memo {
    let nodes = &self.tree.nodes;
    let memos = self
      .tree
      .memos
      .get_or_init(|| nodes.iter().map(|_| Memo::default()).collect());

    &memos[self.index]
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
      FormState::PlaceholderShown => *self
        .memo()
        .placeholder_shown
        .get_or_init(|| is_placeholder_shown(node)),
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
  pub(super) fn is_checked(&self) -> bool {
    let node = self.node();

    match InputType::of(node) {
      Some(InputType::Checkbox) => has_attribute(node, "checked"),
      Some(InputType::Radio) => self.form_controls().checked_radio(self.index) == Some(self.index),
      _ => node.is_element(HtmlTag::Option) && self.is_selected_option(),
    }
  }

  fn form_controls(&self) -> &'a FormControls {
    &self.tree.form_controls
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

    self.inherited(
      |memo| &memo.editable,
      |element| {
        let value = element.node().attribute("contenteditable")?;

        if value.is_empty()
          || value.eq_ignore_ascii_case("true")
          || value.eq_ignore_ascii_case("plaintext-only")
        {
          Some(true)
        } else {
          value.eq_ignore_ascii_case("false").then_some(false)
        }
      },
      || false,
    )
  }

  /// The value `own` reads from the element or from the nearest ancestor it reads one from, else
  /// `outermost`, kept in the `cell` of each element on the way there.
  fn inherited<T: Copy>(
    &self,
    cell: fn(&'a Memo) -> &'a OnceCell<T>,
    own: impl Fn(Self) -> Option<T>,
    outermost: impl FnOnce() -> T,
  ) -> T {
    let mut unfilled: SmallVec<[&OnceCell<T>; 16]> = SmallVec::new();
    let mut current = Some(*self);
    let value = loop {
      let Some(element) = current else {
        break outermost();
      };
      let cell = cell(element.memo());

      if let Some(&value) = cell.get() {
        break value;
      }
      unfilled.push(cell);

      if let Some(value) = own(element) {
        break value;
      }
      current = element.parent_element();
    };

    for cell in unfilled {
      cell.get_or_init(|| value);
    }

    value
  }

  /// HTML's [directionality](https://html.spec.whatwg.org/multipage/dom.html#the-directionality).
  fn directionality(&self) -> Direction {
    self.style_node().direction
  }

  fn at(&self, index: Option<usize>) -> Option<Self> {
    index.map(|index| self.tree.element(index))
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
pub(super) fn text_of(node: &Node) -> Option<&str> {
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
    self.style_node().classes.contains(&name.as_ref())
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
    operation: &AttrSelectorOperation<&Ident>,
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
        let utilities = self.memo().utilities.get_or_init(|| {
          let rules = self.node().tw_rules(self.tree.tailwind);
          let mut ids: Vec<u64> = rules.map(|rule| rule.id).collect();
          ids.sort_unstable();
          ids.into_boxed_slice()
        });

        return utilities.binary_search(id).is_ok();
      }
      PseudoClass::Other(_) => return false,
    };

    // The nearest `lang`, then the document's, as Blink's `Element::ComputeInheritedLanguage` reads
    // them. With none, `:lang()` never matches.
    let language = self.inherited(
      |memo| &memo.language,
      |element| {
        let tag = element.node().attribute("lang")?;

        Some(match language_tag(tag) {
          Some(_) => Language::Of(element.index),
          None => Language::Malformed,
        })
      },
      || Language::Document,
    );
    let lang = match language {
      Language::Of(index) => self.tree.nodes[index].node.attribute("lang"),
      Language::Document => self.tree.document_lang.and_then(language_tag),
      Language::Malformed => None,
    };

    lang.is_some_and(|lang| lang_matches(lang, range))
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
    self.style_node().add_hashes(filter)
  }
}

/// `tag` if `:lang()` can match it: stable Blink's `SelectorChecker` never matches a malformed or
/// empty `lang`.
pub(super) fn language_tag(tag: &str) -> Option<&str> {
  is_valid_language_tag(tag).then_some(tag)
}

/// Whether the [`language_tag`] `lang` matches `range`, which it does as a prefix that ends at a
/// subtag.
pub(super) fn lang_matches(lang: &str, range: &str) -> bool {
  lang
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
