use std::{
  cell::RefCell,
  collections::HashMap,
  hash::{Hash, Hasher},
  mem::{discriminant, take},
  slice,
  sync::{Arc, LazyLock},
};

use cssparser::{Parser, StyleSheetParser};
use precomputed_hash::PrecomputedHash;
use selectors::parser::{Component, Selector, SelectorList};

#[cfg(feature = "font-face")]
use crate::style::rules::font_face_rule::FontFaceRule;
#[cfg(feature = "fragmentation")]
use crate::style::{
  PageName,
  rules::page_rule::{PageContext, PageDescriptors, PageKind, PageRule, PageStyles},
};
use crate::{
  Xxh3HashSet,
  diagnostics::{Warning, Warnings},
  error::StyleSheetParseError,
  matching::RuleIndex,
  resources::cache::{ARC_COUNTS, Allocation, HeapSize},
  style::{
    BreakpointOverrides, ContainerQuery, FromCssStr, IgnoredDeclaration, KeyframesRule,
    KeyframesRules, Length, LonghandId, RegistrationSet, Registrations, Stamped, StyleDeclaration,
    StyleDeclarationBlock,
    rules::{
      MAX_RULE_DEPTH,
      layer::{LayerName, LayerPath, LayerTree},
      media_query::MediaQueryList,
      media_query::is_media_length,
      parser::{NestingContext, StyleSheetFragment, log_ignored},
      preflight::PREFLIGHT_CSS,
      property_rule::PropertyRule,
      property_syntax::PropertySyntax,
      selector::{SelectorImpl, selector_list_bytes},
    },
  },
  viewport::Viewport,
};

/// The scope an `@scope` rule gives the style rules in it: the elements its `start` selectors
/// match, or without them its `<style>` element's parent or the tree's root, down to but not into the elements its `end` selectors
/// match. <https://drafts.csswg.org/css-cascade-6/#scoped-styles>
#[derive(Debug, Clone)]
pub(crate) struct Scope {
  pub(crate) start: Option<SelectorList<SelectorImpl>>,
  pub(crate) end: Option<SelectorList<SelectorImpl>>,
  /// The owner of the `<style>` element holding a rule without `start`, whose element is its root.
  pub(crate) owner: Option<u32>,
  /// The scope of an `@scope` rule this one is in, which its roots must be in.
  pub(crate) parent: Option<Arc<Scope>>,
}

impl Scope {
  // A parent is interned before its body is parsed. Its address stands for the whole
  // enclosing chain without serializing it again for every nested rule.
  fn parent_id(&self) -> Option<*const Scope> {
    self.parent.as_ref().map(Arc::as_ptr)
  }
}

impl PartialEq for Scope {
  fn eq(&self, other: &Self) -> bool {
    self.owner == other.owner
      && self.parent_id() == other.parent_id()
      && self.start == other.start
      && self.end == other.end
  }
}

impl Eq for Scope {}

impl Hash for Scope {
  fn hash<H: Hasher>(&self, state: &mut H) {
    self.owner.hash(state);
    self.parent_id().hash(state);
    for list in [&self.start, &self.end].into_iter().flatten() {
      hash_selectors(list.slice(), state);
    }
  }
}

/// Hashes the names and numbers in `selectors`, which tell the scopes of a stylesheet apart. `eq`
/// settles the rest.
fn hash_selectors<H: Hasher>(selectors: &[Selector<SelectorImpl>], state: &mut H) {
  for component in selectors.iter().flat_map(Selector::iter_raw_match_order) {
    discriminant(component).hash(state);
    match component {
      Component::ID(name)
      | Component::Class(name)
      | Component::AttributeInNoNamespace { value: name, .. } => {
        name.precomputed_hash().hash(state)
      }
      Component::LocalName(local) => local.name.precomputed_hash().hash(state),
      Component::AttributeInNoNamespaceExists { local_name, .. } => {
        local_name.precomputed_hash().hash(state)
      }
      Component::Nth(nth) => (nth.an_plus_b.0, nth.an_plus_b.1).hash(state),
      Component::NthOf(nth) => {
        let index = nth.nth_data().an_plus_b;

        (index.0, index.1).hash(state);
        hash_selectors(nth.selectors(), state);
      }
      Component::Is(list) | Component::Where(list) | Component::Negation(list) => {
        hash_selectors(list.slice(), state)
      }
      Component::Has(relative) => {
        for relative in relative {
          hash_selectors(slice::from_ref(&relative.selector), state);
        }
      }
      _ => {}
    }
  }
}

/// A style rule with its selectors and declaration blocks. Opaque: its
/// `selectors` crate innards stay out of takumi's public API.
#[derive(Debug, Clone)]
pub(crate) struct StyleRule {
  /// Selectors this rule applies to.
  pub(crate) selectors: SelectorList<SelectorImpl>,
  /// Declarations without `!important`.
  pub(crate) normal_declarations: StyleDeclarationBlock,
  /// Declarations marked `!important`.
  pub(crate) important_declarations: StyleDeclarationBlock,
  /// Media queries gating this rule.
  pub(crate) media_queries: Vec<MediaQueryList>,
  /// Cascade layer this rule belongs to.
  pub(crate) layer: Option<LayerPath>,
  /// Resolved ordinal of the rule's layer.
  pub(crate) layer_order: Option<usize>,
  /// The scope of the `@scope` rule it is in.
  pub(crate) scope: Option<Arc<Scope>>,
  /// The queries of the `@container` rules it is in, which must all hold.
  pub(crate) container_queries: Vec<Arc<ContainerQuery>>,
  /// Whether this rule was declared inside `@starting-style`.
  #[cfg(feature = "animation")]
  pub(crate) starting_style: bool,
}

impl StyleRule {
  /// Whether a declaration, `!important` or not, sets `longhand`.
  pub(crate) fn sets(&self, longhand: LonghandId) -> bool {
    self.normal_declarations.sets(longhand) || self.important_declarations.sets(longhand)
  }
}

/// The internal at-rule an HTML `<style>` element's CSS starts with to name its owner, which the
/// parser then gives each `@scope` rule without a start, and ends with as `none`.
pub(crate) const STYLE_OWNER_RULE: &str = "-takumi-style-owner";

/// Defines a stylesheet with rules, keyframes, and property rules.
#[derive(Debug, Clone, Default)]
pub struct StyleSheet {
  /// Style rules in source order, shared by clones.
  pub(super) rules: Arc<[StyleRule]>,
  /// Index over `rules`, built with them; `rules` never changes afterwards.
  pub(super) rule_index: Arc<RuleIndex>,
  /// `@keyframes` rules.
  pub(crate) keyframes: KeyframesRules,
  /// `@property` rules.
  pub(crate) property_rules: Vec<PropertyRule>,
  /// `@font-face` rules that make a face, in source order.
  #[cfg(feature = "font-face")]
  pub(crate) font_faces: Vec<FontFaceRule>,
  /// `@page` rules, in source order.
  #[cfg(feature = "fragmentation")]
  pub(crate) page_rules: Vec<PageRule>,
  /// Number of distinct cascade layers.
  pub(crate) layer_count: usize,
  /// Widths from unconditional `:root` `--breakpoint-*` declarations, which
  /// gate `tw` variants before the cascade runs and so resolve at parse time.
  pub(crate) breakpoints: BreakpointOverrides,
  /// The declarations and at-rules parsing dropped, each once.
  pub(super) ignored: Box<[IgnoredDeclaration]>,
  /// What parsing it warned of, which each render with it gives.
  warnings: Vec<Warning>,
  /// The length of the CSS it was read from.
  source_bytes: usize,
}

/// What the media queries and the layer of a rule retain, which each rule in them has a copy of.
fn gate_bytes(media_queries: &Vec<MediaQueryList>, layer: Option<&LayerPath>) -> usize {
  media_queries.allocated_bytes()
    + media_queries
      .iter()
      .map(MediaQueryList::heap_bytes)
      .sum::<usize>()
    + layer.map_or(0, |layer| {
      layer.allocated_bytes() + layer.iter().map(LayerName::heap_bytes).sum::<usize>()
    })
}

impl From<Vec<KeyframesRule>> for StyleSheet {
  fn from(keyframes: Vec<KeyframesRule>) -> Self {
    Self {
      keyframes: keyframes.into(),
      ..Default::default()
    }
  }
}

impl From<Vec<PropertyRule>> for StyleSheet {
  fn from(property_rules: Vec<PropertyRule>) -> Self {
    Self {
      property_rules,
      ..Default::default()
    }
  }
}

impl HeapSize for StyleSheet {
  /// The bytes the parsed sheet and its index retain. The text of its names, strings and values is
  /// a part of the CSS it was read from, so that counts for all of it, and each list it was read
  /// into adds its own storage.
  fn heap_bytes(&self) -> usize {
    let Self {
      rules,
      rule_index,
      keyframes,
      property_rules,
      #[cfg(feature = "font-face")]
      font_faces,
      #[cfg(feature = "fragmentation")]
      page_rules,
      layer_count: _,
      breakpoints,
      ignored,
      warnings,
      source_bytes,
    } = self;
    let mut bytes = source_bytes
      + size_of_val(rules.as_ref())
      + rule_index.estimated_bytes()
      + keyframes.index_bytes()
      + property_rules.allocated_bytes()
      + breakpoints.capacity() * size_of::<(String, Length)>()
      + size_of_val(ignored.as_ref())
      + Warning::list_bytes(warnings);

    for rule in rules.iter() {
      bytes += rule.normal_declarations.list_bytes()
        + rule.important_declarations.list_bytes()
        + gate_bytes(&rule.media_queries, rule.layer.as_ref())
        + rule.container_queries.allocated_bytes()
        + rule
          .container_queries
          .iter()
          .map(|query| ARC_COUNTS + size_of::<ContainerQuery>() + query.heap_bytes())
          .sum::<usize>();
      bytes += selector_list_bytes(rule.selectors.slice());
    }
    for rule in keyframes.iter() {
      bytes += ARC_COUNTS
        + size_of_val(rule)
        + rule.keyframes.allocated_bytes()
        + gate_bytes(&rule.media_queries, None);
      for frame in &rule.keyframes {
        bytes +=
          frame.offsets.allocated_bytes() + frame.declarations.list_bytes() + frame.point_bytes();
      }
    }
    for rule in property_rules {
      bytes += gate_bytes(&rule.media_queries, None);
      if let PropertySyntax::Components(components) = &rule.syntax {
        bytes += size_of_val(components.as_ref());
      }
    }
    #[cfg(feature = "font-face")]
    {
      bytes += font_faces.allocated_bytes();
      for face in font_faces {
        bytes += face.sources.allocated_bytes()
          + face.sources.len() * ARC_COUNTS
          + face.descriptors.unicode_range.heap_bytes()
          + face.descriptors.variation_settings.allocated_bytes()
          + face.descriptors.feature_settings.allocated_bytes()
          + gate_bytes(&face.media_queries, face.layer.as_ref());
      }
    }
    #[cfg(feature = "fragmentation")]
    {
      bytes += page_rules.allocated_bytes();
      for rule in page_rules {
        bytes += rule.list_bytes() + gate_bytes(&rule.media_queries, rule.layer.as_ref());
      }
    }

    bytes
  }
}

impl StyleSheet {
  /// Style rules in source order.
  pub(crate) fn rules(&self) -> &[StyleRule] {
    &self.rules
  }

  /// Whether a rule is in an `@container` rule.
  pub(crate) fn has_container_queries(&self) -> bool {
    self
      .rules
      .iter()
      .any(|rule| !rule.container_queries.is_empty())
  }

  /// Whether a rule is in an `@container` rule or may make a query container.
  pub(crate) fn may_query_containers(&self) -> bool {
    self
      .rules
      .iter()
      .any(|rule| !rule.container_queries.is_empty() || rule.sets(LonghandId::ContainerType))
  }

  /// Collects unique resource URLs referenced by the declarations of its rules, keyframes, and
  /// page-margin rules.
  pub fn image_urls(&self) -> impl Iterator<Item = &str> {
    let rules = self
      .rules
      .iter()
      .flat_map(|rule| [&rule.normal_declarations, &rule.important_declarations]);
    let keyframes = self
      .keyframes
      .iter()
      .flat_map(|rule| &rule.keyframes)
      .map(|keyframe| &keyframe.declarations);
    let urls = rules
      .chain(keyframes)
      .flat_map(StyleDeclarationBlock::image_urls);
    #[cfg(feature = "fragmentation")]
    let urls = urls.chain(self.page_rules.iter().flat_map(PageRule::image_urls));
    let urls: Xxh3HashSet<&str> = urls.collect();

    urls.into_iter()
  }

  /// The index over [`Self::rules`].
  pub(crate) fn rule_index(&self) -> &RuleIndex {
    &self.rule_index
  }

  /// The `@property` rules in force at `viewport`, a later rule for a name replacing an earlier one.
  pub(crate) fn active_registrations(&self, viewport: Viewport) -> Registrations {
    Arc::new(Stamped::new(RegistrationSet::from_rules(
      self
        .property_rules
        .iter()
        .filter(|rule| {
          rule
            .media_queries
            .iter()
            .all(|media_query| media_query.matches(viewport))
        })
        .map(|rule| (rule.name.clone(), rule.clone()))
        .collect(),
    )))
  }

  /// The `@property` registrations declared by this stylesheet.
  pub(crate) fn property_rules(&self) -> &[PropertyRule] {
    &self.property_rules
  }

  /// The `@font-face` rules that make a face, in source order.
  #[cfg(feature = "font-face")]
  pub(crate) fn font_faces(&self) -> &[FontFaceRule] {
    &self.font_faces
  }

  /// The declarations and at-rules parsing dropped, each once.
  pub fn ignored_declarations(&self) -> &[IgnoredDeclaration] {
    &self.ignored
  }

  /// Whether a rule's selector names `class`.
  pub(crate) fn names_class(&self, class: &str) -> bool {
    self
      .rules
      .iter()
      .flat_map(|rule| rule.selectors.slice())
      .any(|selector| {
        selector.iter_raw_match_order().any(
          |component| matches!(component, Component::Class(name) if name.as_ref() as &str == class),
        )
      })
  }

  /// Whether a rule or `@property` declares the custom property `name`.
  pub(crate) fn declares_custom_property(&self, name: &str) -> bool {
    self.property_rules.iter().any(|rule| rule.name == name)
      || self.rules.iter().any(|rule| {
        rule
          .normal_declarations
          .iter()
          .chain(rule.important_declarations.iter())
          .any(|declaration| {
            matches!(declaration, StyleDeclaration::CustomProperty(declared, _) if declared == name)
          })
      })
  }

  /// Extends the stylesheet with keyframes.
  pub fn extend_keyframes(&mut self, mut keyframes: Vec<KeyframesRule>) {
    for keyframe in keyframes.iter_mut().flat_map(|rule| &mut rule.keyframes) {
      self
        .warnings
        .extend(take(&mut keyframe.declarations.warnings));
    }
    self.keyframes.extend(keyframes);
  }

  /// Parses a list of stylesheets, each on its own, into one sheet in their order.
  pub fn parse_list<I, S>(stylesheets: I) -> Result<Self, StyleSheetParseError>
  where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
  {
    Self::parse_with_mode(stylesheets, false).inspect(Self::log_warnings)
  }

  /// Parses a list of stylesheets while discarding invalid rules.
  pub fn parse_list_loosy<I, S>(stylesheets: I) -> Self
  where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
  {
    let sheet = Self::parse_with_mode(stylesheets, true).unwrap_or_default();

    sheet.log_warnings();
    sheet
  }

  /// Parses a list of owned stylesheets while discarding invalid rules.
  pub fn parse_owned_list_loosy(stylesheets: Vec<String>) -> Self {
    Self::parse_list_loosy(stylesheets)
  }

  /// What parsing it warned of.
  pub(crate) fn warnings(&self) -> &[Warning] {
    &self.warnings
  }

  /// Logs what parsing it warned of. A render with it does not log that again.
  pub(crate) fn log_warnings(&self) {
    Warnings::logged(|warnings| warnings.replay(&self.warnings));
  }

  /// Parses a stylesheet.
  pub fn parse(css: &str) -> Result<Self, StyleSheetParseError> {
    Self::parse_list([css])
  }

  /// Parses a stylesheet while discarding invalid rules.
  pub fn parse_loosy(css: &str) -> Self {
    Self::parse_list_loosy([css])
  }

  /// Parses each of `stylesheets` on its own, as Blink's `CSSParserImpl::ParseStyleSheet` parses
  /// each `StyleSheetContents`, so an unclosed block or comment ends with its sheet.
  pub(crate) fn parse_with_mode<S: AsRef<str>>(
    stylesheets: impl IntoIterator<Item = S>,
    lossy: bool,
  ) -> Result<Self, StyleSheetParseError> {
    let warnings = Warnings::default();
    let mut fragment = StyleSheetFragment::default();
    let mut source_bytes = 0;

    let scopes = RefCell::new(Xxh3HashSet::default());
    for css in stylesheets {
      source_bytes += css.as_ref().len();

      let mut parser = Parser::new(css.as_ref());
      parser.set_nested_block_limit(MAX_RULE_DEPTH);
      let mut rule_parser = NestingContext::root(&warnings, &scopes, lossy);

      for parsed in StyleSheetParser::new(&mut parser, &mut rule_parser) {
        match parsed {
          Ok(parsed) => fragment.extend(parsed),
          Err((_, source, location)) if lossy => log_ignored(source, location),
          Err((error, context, _)) => {
            return Err(StyleSheetParseError::from_parse_error(context, error));
          }
        }
      }
    }

    let StyleSheetFragment {
      mut rules,
      keyframes,
      property_rules,
      #[cfg(feature = "font-face")]
      mut font_faces,
      #[cfg(feature = "fragmentation")]
      mut page_rules,
      mut declared_layers,
      preflight,
      ignored,
    } = fragment;

    if preflight {
      static PREFLIGHT_RULES: LazyLock<Arc<[StyleRule]>> =
        LazyLock::new(|| StyleSheet::parse_loosy(PREFLIGHT_CSS).rules);

      let mut preflight_rules = PREFLIGHT_RULES.to_vec();
      declared_layers.splice(
        0..0,
        preflight_rules.iter().filter_map(|rule| rule.layer.clone()),
      );
      preflight_rules.append(&mut rules);
      rules = preflight_rules;
    }

    let mut layers = LayerTree::default();

    for path in &declared_layers {
      layers.insert(path);
    }

    let mut place = |path: &Option<LayerPath>| path.as_ref().map(|path| layers.insert(path));

    for rule in &mut rules {
      rule.layer_order = place(&rule.layer);
    }
    #[cfg(feature = "font-face")]
    for font_face in &mut font_faces {
      font_face.layer_order = place(&font_face.layer);
    }
    #[cfg(feature = "fragmentation")]
    for page_rule in &mut page_rules {
      page_rule.layer_order = place(&page_rule.layer);
    }

    // Every layer is known now, which numbers them.
    let orders = layers.orders();
    let number = |layer: &mut Option<usize>| *layer = layer.map(|layer| orders[layer]);

    for rule in &mut rules {
      number(&mut rule.layer_order);
    }
    #[cfg(feature = "font-face")]
    for font_face in &mut font_faces {
      number(&mut font_face.layer_order);
    }
    #[cfg(feature = "fragmentation")]
    for page_rule in &mut page_rules {
      number(&mut page_rule.layer_order);
    }

    rules.retain(|rule| {
      !rule.normal_declarations.declarations.is_empty()
        || !rule.important_declarations.declarations.is_empty()
        || !rule.normal_declarations.warnings.is_empty()
    });

    Ok(Self {
      breakpoints: collect_breakpoints(&rules),
      rule_index: Arc::new(RuleIndex::build(&rules)),
      rules: rules.into(),
      keyframes: keyframes.into(),
      property_rules,
      #[cfg(feature = "font-face")]
      font_faces,
      #[cfg(feature = "fragmentation")]
      page_rules,
      layer_count: orders.len() - 1,
      ignored: IgnoredDeclaration::unique(&ignored).into(),
      warnings: warnings.take(),
      source_bytes,
    })
  }
}

#[cfg(feature = "fragmentation")]
impl StyleSheet {
  /// The `@page` descriptors that win for a `kind` page named `name` in `context`, with `@media`
  /// read at `viewport`.
  pub fn page_descriptors(
    &self,
    viewport: Viewport,
    kind: PageKind,
    name: &PageName,
    context: &PageContext,
  ) -> PageDescriptors {
    PageRule::cascade(
      &self.page_rules,
      self.layer_count,
      viewport,
      kind,
      name,
      context,
    )
  }

  /// The declarations that style the boxes of a `kind` page named `name` in `context`, with
  /// `@media` read at `viewport`.
  pub fn page_styles(
    &self,
    viewport: Viewport,
    kind: PageKind,
    name: &PageName,
    context: &PageContext,
  ) -> PageStyles {
    PageRule::styles(
      &self.page_rules,
      self.layer_count,
      viewport,
      kind,
      name,
      context,
    )
  }

  /// Whether an `@page` rule nests a page-margin rule.
  #[deprecated(note = "unused by takumi; removed in v3")]
  pub fn has_page_margin_rules(&self) -> bool {
    self.page_rules.iter().any(|rule| !rule.margins.is_empty())
  }

  /// Whether a page-margin rule's `content` reads `counter(pages)`, the document's page count.
  pub fn page_margins_count_pages(&self) -> bool {
    self.page_rules.iter().any(PageRule::counts_pages)
  }

  /// The page names the `@page` rules select, each once, in the order they first appear.
  pub fn page_names(&self) -> Vec<PageName> {
    let mut names: Vec<PageName> = Vec::new();

    for name in self.page_rules.iter().map(|rule| rule.selector.name()) {
      if name.is_named() && !names.contains(name) {
        names.push(name.clone());
      }
    }
    names
  }
}

fn is_root_selector(selectors: &SelectorList<SelectorImpl>) -> bool {
  matches!(
    selectors.slice(),
    [selector] if matches!(selector.iter_raw_match_order().as_slice(), [Component::Root])
  )
}

/// `--breakpoint-*` widths from unconditional `:root` rules. Variants gate at
/// parse time, so only statically-known declarations can re-size them.
pub(super) fn collect_breakpoints(rules: &[StyleRule]) -> BreakpointOverrides {
  let mut breakpoints = BreakpointOverrides::default();
  let mut winners = HashMap::<String, usize>::new();

  for rule in rules {
    if !rule.media_queries.is_empty() || !is_root_selector(&rule.selectors) {
      continue;
    }

    // Unlayered declarations outrank every layer, so they sort above the
    // highest ordinal rather than below the lowest.
    let precedence = rule.layer_order.unwrap_or(usize::MAX);

    for declaration in rule.normal_declarations.declarations.iter() {
      if let StyleDeclaration::CustomProperty(name, value) = declaration
        && let Some(token) = name.strip_prefix("--breakpoint-")
        && let Ok(width) = Length::from_css_str(value)
        // Only a width a media query takes; anything else would shadow the
        // built-in width with a dead one.
        && is_media_length(&width)
        && winners.get(token).is_none_or(|winner| precedence >= *winner)
      {
        winners.insert(token.to_owned(), precedence);
        breakpoints.insert(token.to_owned(), width);
      }
    }
  }

  breakpoints
}
