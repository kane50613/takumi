mod declaration;
mod keyframes;

pub(crate) use declaration::StyleDeclarationParser;

use std::{cell::RefCell, collections::HashSet, mem::take, sync::Arc};

use cssparser::{
  AtRuleParser, BasicParseErrorKind, CowRcStr, DeclarationParser, ParseError, Parser, ParserState,
  QualifiedRuleParser, RuleBodyItemParser, RuleBodyParser, SourceLocation, StyleSheetParser, Token,
  match_ignore_ascii_case,
};
use selectors::parser::{ParseRelative, SelectorList};

#[cfg(feature = "font-face")]
use crate::style::rules::font_face_rule::FontFaceRule;
#[cfg(feature = "fragmentation")]
use crate::style::rules::page_rule::{PageRule, PageSelector};
use crate::{
  diagnostics::Warnings,
  error::{StyleSheetParseError, StyleSheetParseErrorKind},
  style::{
    ContainerQuery, DeclarationOrigin, DroppedValues, IgnoredDeclaration, IgnoredReason,
    KeyframesRule, PropertyMask, StyleDeclarationBlock, expand_apply,
    rules::{
      layer::{
        LayerName, LayerPath, ensure_single_layer_name, extend_layer_name, parse_layer_name,
      },
      media_query::MediaQueryList,
      preflight::tailwind_entry_preflight,
      property_rule::{PropertyRule, parse_property_rule},
      selector::{
        SelectorImpl, TakumiSelectorParser, check_combinators, expand_nested_selector,
        parse_selectors, scope_root_selectors,
      },
      stylesheet::{STYLE_OWNER_RULE, Scope, StyleRule},
      supports::parse_supports_condition,
    },
  },
};

/// Logs the CSS a lossy parse dropped, `source` cut to its first line.
pub(crate) fn log_ignored(source: &str, location: SourceLocation) {
  log::debug!(
    target: "takumi::style",
    "ignored `{}` at line {}, column {} of its style sheet or `style` attribute",
    source.trim().lines().next().unwrap_or_default(),
    location.line + 1,
    location.column
  );
}

#[derive(Debug, Clone, Default)]
pub(super) struct StyleSheetFragment {
  pub(super) rules: Vec<StyleRule>,
  pub(super) keyframes: Vec<KeyframesRule>,
  pub(super) property_rules: Vec<PropertyRule>,
  #[cfg(feature = "font-face")]
  pub(super) font_faces: Vec<FontFaceRule>,
  #[cfg(feature = "fragmentation")]
  pub(super) page_rules: Vec<PageRule>,
  pub(super) declared_layers: Vec<LayerPath>,
  pub(super) preflight: bool,
  /// The declarations and at-rules parsing dropped.
  pub(super) ignored: Vec<IgnoredDeclaration>,
}

impl StyleSheetFragment {
  /// A fragment that holds only the at-rule parsing dropped.
  pub(super) fn ignoring(at_rule: IgnoredDeclaration) -> Self {
    Self {
      ignored: vec![at_rule],
      ..Self::default()
    }
  }

  pub(super) fn extend(&mut self, other: Self) {
    self.rules.extend(other.rules);
    self.keyframes.extend(other.keyframes);
    self.property_rules.extend(other.property_rules);
    #[cfg(feature = "font-face")]
    self.font_faces.extend(other.font_faces);
    #[cfg(feature = "fragmentation")]
    self.page_rules.extend(other.page_rules);
    self.declared_layers.extend(other.declared_layers);
    self.preflight |= other.preflight;
    self.ignored.extend(other.ignored);
  }
}

#[derive(Debug)]
pub(super) enum StyleRuleBodyItem {
  Declarations(Box<StyleDeclarationBlock>),
  Rules(StyleSheetFragment),
}

/// Declarations gathered for one rule, split at the importance boundary.
#[derive(Default)]
pub(super) struct RuleDeclarations {
  pub(super) normal: StyleDeclarationBlock,
  pub(super) important: StyleDeclarationBlock,
}

impl RuleDeclarations {
  /// Adds one parsed declaration, whose block is important as a whole or not at all.
  pub(super) fn push(&mut self, block: StyleDeclarationBlock) {
    if block.has_important() {
      self.important.append(block);
    } else {
      self.normal.append(block);
    }
  }

  pub(super) fn is_empty(&self) -> bool {
    self.normal.declarations.is_empty() && self.important.declarations.is_empty()
  }

  /// Whether a rule of these would neither set nor warn of anything.
  pub(super) fn is_blank(&self) -> bool {
    self.is_empty() && self.normal.warnings.is_empty()
  }

  /// The longhands either block sets.
  pub(super) fn longhands(&self) -> PropertyMask {
    let mut longhands = self.normal.longhands();

    longhands.union(&self.important.longhands());
    longhands
  }

  /// Moves out the declarations parsing dropped from both blocks.
  pub(super) fn take_ignored(&mut self) -> impl Iterator<Item = IgnoredDeclaration> {
    take(&mut self.normal.ignored)
      .into_iter()
      .chain(take(&mut self.important.ignored))
  }
}

/// A group borrows its enclosing conditions. Only a rule that survives parsing
/// needs an owned list, even when many groups surround it.
struct Condition<'a, T> {
  query: T,
  outer: Option<&'a Self>,
  in_style_rule: bool,
}

impl<T: Clone> Condition<'_, T> {
  fn list(mut condition: Option<&Self>) -> Vec<T> {
    let mut queries = Vec::new();
    // Inside a style rule, conditional blocks follow source order. Enclosing
    // stylesheet groups follow them from the innermost to the outermost.
    while let Some(inner) = condition.filter(|inner| inner.in_style_rule) {
      queries.push(inner.query.clone());
      condition = inner.outer;
    }
    queries.reverse();
    while let Some(group) = condition {
      queries.push(group.query.clone());
      condition = group.outer;
    }
    queries
  }
}

/// What a nested rule inherits from the rules around it: the media queries, layer, scope, and
/// container queries gating it, and whether invalid items are dropped.
#[derive(Clone, Copy)]
pub(super) struct NestingContext<'a> {
  top_level: bool,
  pub(super) warnings: &'a Warnings,
  media_queries: Option<&'a Condition<'a, MediaQueryList>>,
  pub(super) layer: Option<&'a LayerPath>,
  /// The scope of an `@scope` rule nested in a style rule around it.
  pub(super) scope: Option<&'a Arc<Scope>>,
  scopes: &'a RefCell<HashSet<Arc<Scope>>>,
  /// The queries of `@container` rules nested in style rules around it.
  container_queries: Option<&'a Condition<'a, Arc<ContainerQuery>>>,
  /// In the direct body of a nested `@scope`, where a selector is relative to the scope's root.
  pub(super) scope_body: bool,
  /// The owner the sheet's [`STYLE_OWNER_RULE`] names.
  pub(super) style_owner: Option<u32>,
  pub(super) lossy: bool,
}

/// The items a rule or declaration list yields, with the invalid ones dropped
/// when `lossy`, each dropped declaration held in `dropped`, and their errors
/// kept otherwise.
pub(super) fn recover<'i, T>(
  items: impl Iterator<Item = Result<T, (ParseError<StyleSheetParseError>, &'i str, SourceLocation)>>,
  lossy: bool,
  dropped: &mut DroppedValues,
) -> impl Iterator<Item = Result<T, ParseError<StyleSheetParseError>>> {
  items.filter_map(move |item| match item {
    Ok(item) => Some(Ok(item)),
    Err((_, source, location)) if lossy => {
      log_ignored(source, location);
      dropped.push(source, DeclarationOrigin::StyleSheet, location);
      None
    }
    Err((error, ..)) => Some(Err(error)),
  })
}

pub(super) struct NestedStyleRuleParser<'a> {
  parent_selectors: Option<&'a SelectorList<SelectorImpl>>,
  pub(super) context: NestingContext<'a>,
  /// Whether the body takes declarations as well as rules.
  pub(super) declarations: bool,
}

impl<'i> DeclarationParser<'i> for NestedStyleRuleParser<'_> {
  type Declaration = StyleRuleBodyItem;
  type Error = StyleSheetParseError;

  fn parse_value(
    &mut self,
    name: CowRcStr<'i>,
    input: &mut Parser<'i>,
    state: &ParserState,
  ) -> Result<Self::Declaration, ParseError<Self::Error>> {
    self.context.parse_body_declaration(name, input, state)
  }
}

impl<'i> QualifiedRuleParser<'i> for NestedStyleRuleParser<'_> {
  type Prelude = SelectorList<SelectorImpl>;
  type QualifiedRule = StyleRuleBodyItem;
  type Error = StyleSheetParseError;

  fn parse_prelude(
    &mut self,
    input: &mut Parser<'i>,
  ) -> Result<Self::Prelude, ParseError<Self::Error>> {
    let relative = if self.parent_selectors.is_none() || self.context.scope_body {
      ParseRelative::ForScope
    } else {
      ParseRelative::ForNesting
    };

    parse_selectors(input, relative)
  }

  fn parse_block(
    &mut self,
    nested_selectors: Self::Prelude,
    _location: &ParserState,
    input: &mut Parser<'i>,
  ) -> Result<Self::QualifiedRule, ParseError<Self::Error>> {
    let selectors = match self.parent_selectors {
      Some(parent) => expand_nested_selector(&nested_selectors, parent, self.context.warnings)?,
      None => nested_selectors,
    };

    NestingContext {
      scope_body: false,
      ..self.context
    }
    .parse_style_rule_block(selectors, input)
    .map(StyleRuleBodyItem::Rules)
  }
}

impl<'i> AtRuleParser<'i> for NestedStyleRuleParser<'_> {
  type Prelude = AtRulePrelude;
  type AtRule = StyleRuleBodyItem;
  type Error = StyleSheetParseError;

  fn parse_prelude(
    &mut self,
    name: CowRcStr<'i>,
    input: &mut Parser<'i>,
  ) -> Result<Self::Prelude, ParseError<Self::Error>> {
    let relative = if self.parent_selectors.is_some() {
      ParseRelative::ForNesting
    } else {
      self.context.relative()
    };
    parse_at_rule_prelude(name, input, relative)
  }

  fn parse_block(
    &mut self,
    prelude: Self::Prelude,
    _location: &ParserState,
    input: &mut Parser<'i>,
  ) -> Result<Self::AtRule, ParseError<Self::Error>> {
    self
      .context
      .parse_at_rule_block(self.parent_selectors, prelude, input)
      .map(StyleRuleBodyItem::Rules)
  }

  fn rule_without_block(
    &mut self,
    prelude: Self::Prelude,
    start: &ParserState,
  ) -> Result<Self::AtRule, ()> {
    let Some(parent) = self.parent_selectors else {
      return self
        .context
        .rule_without_block(prelude, start)
        .map(StyleRuleBodyItem::Rules);
    };
    match prelude {
      // A rule on the parent's selectors, so declarations around `@apply` keep their order.
      AtRulePrelude::Apply(block) => {
        let (normal, important) = block.split_importance();

        Ok(StyleRuleBodyItem::Rules(StyleSheetFragment {
          rules: vec![
            self
              .context
              .rule(parent.clone(), RuleDeclarations { normal, important }),
          ],
          ..StyleSheetFragment::default()
        }))
      }
      AtRulePrelude::Unknown(at_rule) => Ok(StyleRuleBodyItem::Rules(
        StyleSheetFragment::ignoring(*at_rule),
      )),
      _ => Err(()),
    }
  }
}

impl<'i> RuleBodyItemParser<'i, StyleRuleBodyItem, StyleSheetParseError>
  for NestedStyleRuleParser<'_>
{
  fn parse_qualified(&self) -> bool {
    true
  }

  fn parse_declarations(&self) -> bool {
    self.declarations
  }
}

impl<'a> NestingContext<'a> {
  /// One declaration of a rule body, which a style sheet wrote.
  fn parse_body_declaration<'i>(
    &self,
    name: CowRcStr<'i>,
    input: &mut Parser<'i>,
    state: &ParserState,
  ) -> Result<StyleRuleBodyItem, ParseError<StyleSheetParseError>> {
    let mut parser = StyleDeclarationParser {
      warnings: self.warnings,
      origin: DeclarationOrigin::StyleSheet,
      takes_important: true,
    };
    parser
      .parse_value(name, input, state)
      .map(Box::new)
      .map(StyleRuleBodyItem::Declarations)
  }

  pub(super) fn root(
    warnings: &'a Warnings,
    scopes: &'a RefCell<HashSet<Arc<Scope>>>,
    lossy: bool,
  ) -> Self {
    Self {
      top_level: true,
      warnings,
      media_queries: None,
      layer: None,
      scope: None,
      scopes,
      container_queries: None,
      scope_body: false,
      style_owner: None,
      lossy,
    }
  }

  /// The layers `layer_names` declare, as paths under the current layer.
  pub(super) fn declared_layers(
    &self,
    layer_names: &[LayerPath],
  ) -> Result<Vec<LayerPath>, ParseError<StyleSheetParseError>> {
    layer_names
      .iter()
      .map(|layer_name| extend_layer_name(self.layer, layer_name))
      .collect()
  }

  pub(super) fn parse_fragment<'i>(
    &mut self,
    input: &mut Parser<'i>,
  ) -> Result<StyleSheetFragment, ParseError<StyleSheetParseError>> {
    let lossy = self.lossy;
    let mut fragment = StyleSheetFragment::default();
    let mut dropped = DroppedValues::default();

    for nested in recover(StyleSheetParser::new(input, self), lossy, &mut dropped) {
      fragment.extend(nested?);
    }
    self
      .warnings
      .replay(&dropped.report(&PropertyMask::new(), &mut fragment.ignored));

    Ok(fragment)
  }
}

#[derive(Debug, Clone)]
pub(super) enum AtRulePrelude {
  Keyframes(String),
  Layer(Vec<LayerPath>),
  Media(MediaQueryList),
  Property(String),
  #[cfg(feature = "font-face")]
  FontFace,
  #[cfg(feature = "fragmentation")]
  Page(PageSelector),
  Supports(bool),
  /// Tailwind's `@theme`, read as the `:root` rule it compiles to, whatever its modifiers.
  Theme,
  /// A Tailwind entry point such as `@import "tailwindcss"`, which only turns Preflight on.
  TailwindImport {
    preflight: bool,
  },
  /// `@apply`, already expanded into the declarations its utilities stand for.
  Apply(Box<StyleDeclarationBlock>),
  /// `@scope`, its root and limit selectors.
  Scope(Scope),
  /// `@container`, its query.
  Container(ContainerQuery),
  /// The owner [`STYLE_OWNER_RULE`] names, none for `none`.
  StyleOwner(Option<u32>),
  /// An at-rule takumi does not implement, such as `@counter-style`, dropped
  /// without failing the sheet: <https://drafts.csswg.org/css-syntax-3/#consume-at-rule>.
  Unknown(Box<IgnoredDeclaration>),
}

/// Parses a `@theme` body into `:root` declarations and the `@keyframes` it carries.
pub(super) struct ThemeBlockParser<'a> {
  pub(super) context: NestingContext<'a>,
}

impl<'i> DeclarationParser<'i> for ThemeBlockParser<'_> {
  type Declaration = StyleRuleBodyItem;
  type Error = StyleSheetParseError;

  fn parse_value(
    &mut self,
    name: CowRcStr<'i>,
    input: &mut Parser<'i>,
    state: &ParserState,
  ) -> Result<Self::Declaration, ParseError<Self::Error>> {
    self.context.parse_body_declaration(name, input, state)
  }
}

impl<'i> AtRuleParser<'i> for ThemeBlockParser<'_> {
  type Prelude = AtRulePrelude;
  type AtRule = StyleRuleBodyItem;
  type Error = StyleSheetParseError;

  fn parse_prelude(
    &mut self,
    name: CowRcStr<'i>,
    input: &mut Parser<'i>,
  ) -> Result<Self::Prelude, ParseError<Self::Error>> {
    parse_at_rule_prelude(name, input, ParseRelative::No)
  }

  fn parse_block(
    &mut self,
    prelude: Self::Prelude,
    _location: &ParserState,
    input: &mut Parser<'i>,
  ) -> Result<Self::AtRule, ParseError<Self::Error>> {
    match prelude {
      AtRulePrelude::Keyframes(name) => self
        .context
        .parse_keyframes_block(name, input)
        .map(StyleRuleBodyItem::Rules),
      _ => Err(ParseError::custom(
        StyleSheetParseErrorKind::UnsupportedNestedAtRule,
      )),
    }
  }
}

impl<'i> QualifiedRuleParser<'i> for ThemeBlockParser<'_> {
  type Prelude = ();
  type QualifiedRule = StyleRuleBodyItem;
  type Error = StyleSheetParseError;

  fn parse_prelude(
    &mut self,
    _input: &mut Parser<'i>,
  ) -> Result<Self::Prelude, ParseError<Self::Error>> {
    Err(ParseError::custom(
      StyleSheetParseErrorKind::UnsupportedNestedAtRule,
    ))
  }
}

impl<'i> RuleBodyItemParser<'i, StyleRuleBodyItem, StyleSheetParseError> for ThemeBlockParser<'_> {
  fn parse_qualified(&self) -> bool {
    false
  }

  fn parse_declarations(&self) -> bool {
    true
  }
}

impl NestingContext<'_> {
  /// A rule for `selectors` gated the way this context gates it.
  pub(super) fn rule(
    self,
    selectors: SelectorList<SelectorImpl>,
    declarations: RuleDeclarations,
  ) -> StyleRule {
    StyleRule {
      selectors,
      normal_declarations: declarations.normal,
      important_declarations: declarations.important,
      media_queries: Condition::list(self.media_queries),
      layer: self.layer.cloned(),
      layer_order: None,
      scope: self.scope.cloned(),
      container_queries: Condition::list(self.container_queries),
    }
  }

  pub(super) fn parse_theme_block<'i>(
    self,
    input: &mut Parser<'i>,
  ) -> Result<StyleSheetFragment, ParseError<StyleSheetParseError>> {
    let selectors = SelectorList::parse(
      &TakumiSelectorParser,
      &mut Parser::new(":root"),
      ParseRelative::No,
    )
    .map_err(|_| ParseError::custom(StyleSheetParseErrorKind::UnsupportedNestedAtRule))?;

    let mut declarations = RuleDeclarations::default();
    let mut fragment = StyleSheetFragment::default();
    let mut parser = ThemeBlockParser { context: self };
    let mut dropped = DroppedValues::default();

    for item in recover(
      RuleBodyParser::new(input, &mut parser),
      self.lossy,
      &mut dropped,
    ) {
      match item? {
        StyleRuleBodyItem::Declarations(block) => declarations.push(*block),
        StyleRuleBodyItem::Rules(keyframes) => fragment.extend(keyframes),
      }
    }
    if !dropped.is_empty() {
      let warnings = dropped.report(&declarations.longhands(), &mut fragment.ignored);
      declarations.normal.warnings.extend(warnings);
    }
    fragment.ignored.extend(declarations.take_ignored());

    if !declarations.is_blank() {
      fragment.rules.push(self.rule(selectors, declarations));
    }

    Ok(fragment)
  }

  pub(super) fn parse_style_rule_block<'i>(
    self,
    selectors: SelectorList<SelectorImpl>,
    input: &mut Parser<'i>,
  ) -> Result<StyleSheetFragment, ParseError<StyleSheetParseError>> {
    let selectors = check_combinators(selectors, self.warnings)?;
    self.parse_nested_body(&selectors, input, true)
  }

  /// The body of a conditional group rule or `@layer` nested in a rule on `parent_selectors`,
  /// which takes rules only in a nested `@scope`'s body, as Blink's
  /// `ConsumeRuleListOrNestedDeclarationList` reads declarations only under a style rule.
  pub(super) fn parse_group_rule_block<'i>(
    mut self,
    parent: Option<&SelectorList<SelectorImpl>>,
    input: &mut Parser<'i>,
  ) -> Result<StyleSheetFragment, ParseError<StyleSheetParseError>> {
    match parent {
      Some(selectors) => self.parse_nested_body(selectors, input, !self.scope_body),
      None => self.parse_fragment(input),
    }
  }

  pub(super) fn parse_nested_body<'i>(
    self,
    selectors: &SelectorList<SelectorImpl>,
    input: &mut Parser<'i>,
    declarations: bool,
  ) -> Result<StyleSheetFragment, ParseError<StyleSheetParseError>> {
    let mut parser = NestedStyleRuleParser {
      parent_selectors: Some(selectors),
      context: self,
      declarations,
    };

    self.parse_rule_body(selectors, input, &mut parser)
  }

  /// The rules a body `parser` reads gives: each run of its declarations a rule on `selectors`, in
  /// order with the rules nested in it.
  pub(super) fn parse_rule_body<'i>(
    self,
    selectors: &SelectorList<SelectorImpl>,
    input: &mut Parser<'i>,
    parser: &mut impl RuleBodyItemParser<'i, StyleRuleBodyItem, StyleSheetParseError>,
  ) -> Result<StyleSheetFragment, ParseError<StyleSheetParseError>> {
    let mut declarations = RuleDeclarations::default();
    let mut fragment = StyleSheetFragment::default();
    let mut dropped = DroppedValues::default();
    let mut set = PropertyMask::new();

    for item in recover(RuleBodyParser::new(input, parser), self.lossy, &mut dropped) {
      match item? {
        StyleRuleBodyItem::Declarations(block) => {
          declarations.push(*block);
        }
        StyleRuleBodyItem::Rules(nested_rules) => {
          fragment.ignored.extend(declarations.take_ignored());
          if !declarations.is_empty() {
            set.union(&declarations.longhands());
            fragment
              .rules
              .push(self.rule(selectors.clone(), take(&mut declarations)));
          }
          fragment.extend(nested_rules);
        }
      }
    }
    fragment.ignored.extend(declarations.take_ignored());
    if !dropped.is_empty() {
      set.union(&declarations.longhands());
      let warnings = dropped.report(&set, &mut fragment.ignored);
      declarations.normal.warnings.extend(warnings);
    }

    if !declarations.is_blank() {
      fragment
        .rules
        .push(self.rule(selectors.clone(), declarations));
    }

    Ok(fragment)
  }

  fn parse_at_rule_block<'i>(
    mut self,
    parent: Option<&SelectorList<SelectorImpl>>,
    prelude: AtRulePrelude,
    input: &mut Parser<'i>,
  ) -> Result<StyleSheetFragment, ParseError<StyleSheetParseError>> {
    self.top_level = false;
    match prelude {
      AtRulePrelude::Layer(layer_names) => {
        ensure_single_layer_name(&layer_names)?;
        let Some(layer_name) = layer_names.first() else {
          return Ok(StyleSheetFragment::default());
        };
        let nested_layer = extend_layer_name(self.layer, layer_name)?;
        let mut fragment = NestingContext {
          layer: Some(&nested_layer),
          ..self
        }
        .parse_group_rule_block(parent, input)?;

        fragment.declared_layers.insert(0, nested_layer);
        Ok(fragment)
      }
      AtRulePrelude::Media(query) => NestingContext {
        media_queries: Some(&Condition {
          query,
          outer: self.media_queries,
          in_style_rule: parent.is_some(),
        }),
        ..self
      }
      .parse_group_rule_block(parent, input),
      AtRulePrelude::Supports(true) => self.parse_group_rule_block(parent, input),
      AtRulePrelude::Supports(false) => Ok(skip_block(input)),
      AtRulePrelude::Container(query) => NestingContext {
        container_queries: Some(&Condition {
          query: Arc::new(query),
          outer: self.container_queries,
          in_style_rule: parent.is_some(),
        }),
        ..self
      }
      .parse_group_rule_block(parent, input),
      // A nested `@scope` roots at the elements its start selects relative to the rule around it,
      // or without a start at its `<style>` element's parent as Blink's `ConsumeScopeRule` makes an
      // implicit scope at any nesting, and its declarations apply to the root itself.
      // <https://drafts.csswg.org/css-cascade-6/#nested-scope>
      AtRulePrelude::Scope(scope) => {
        let owner = scope.start.is_none().then_some(self.style_owner).flatten();
        let start = match (scope.start, parent) {
          (Some(start), Some(parent)) => {
            Some(expand_nested_selector(&start, parent, self.warnings)?)
          }
          (start, _) => start,
        };
        let check = |selectors| check_combinators(selectors, self.warnings);
        let scope = Arc::new(Scope {
          start: start.map(check).transpose()?,
          end: scope.end.map(check).transpose()?,
          owner,
          parent: self.scope.cloned(),
        });
        let scope = {
          let mut scopes = self.scopes.borrow_mut();
          if let Some(shared) = scopes.get(&scope) {
            shared.clone()
          } else {
            scopes.insert(scope.clone());
            scope
          }
        };
        let context = NestingContext {
          scope: Some(&scope),
          scope_body: parent.is_some(),
          ..self
        };
        let selectors = scope_root_selectors()?;
        if parent.is_some() {
          context.parse_style_rule_block(selectors, input)
        } else {
          let mut body = NestedStyleRuleParser {
            parent_selectors: None,
            context,
            declarations: true,
          };
          context.parse_rule_body(&selectors, input, &mut body)
        }
      }
      AtRulePrelude::Unknown(at_rule) => {
        skip_block(input);
        Ok(StyleSheetFragment::ignoring(*at_rule))
      }
      AtRulePrelude::Theme => self.parse_theme_block(input),
      _ if parent.is_some() => Err(ParseError::custom(
        StyleSheetParseErrorKind::UnsupportedNestedAtRule,
      )),
      AtRulePrelude::Keyframes(name) => self.parse_keyframes_block(name, input),
      AtRulePrelude::Property(name) => Ok(StyleSheetFragment {
        property_rules: vec![PropertyRule {
          media_queries: Condition::list(self.media_queries),
          ..parse_property_rule(name, input)?
        }],
        ..StyleSheetFragment::default()
      }),
      #[cfg(feature = "font-face")]
      AtRulePrelude::FontFace => Ok(StyleSheetFragment {
        font_faces: FontFaceRule::parse(input)
          .map(|rule| FontFaceRule {
            layer: self.layer.cloned(),
            media_queries: Condition::list(self.media_queries),
            ..rule
          })
          .into_iter()
          .collect(),
        ..StyleSheetFragment::default()
      }),
      #[cfg(feature = "fragmentation")]
      AtRulePrelude::Page(selector) => Ok(StyleSheetFragment {
        page_rules: vec![PageRule {
          layer: self.layer.cloned(),
          media_queries: Condition::list(self.media_queries),
          ..PageRule::parse(selector, input, self.warnings)
        }],
        ..StyleSheetFragment::default()
      }),
      _ => Err(ParseError::custom(
        StyleSheetParseErrorKind::UnsupportedNestedAtRule,
      )),
    }
  }
}

/// Parses an at-rule's prelude, an `@scope` start `scope_start` relative to the rule around it.
pub(super) fn parse_at_rule_prelude<'i>(
  name: CowRcStr<'i>,
  input: &mut Parser<'i>,
  scope_start: ParseRelative,
) -> Result<AtRulePrelude, ParseError<StyleSheetParseError>> {
  if name.eq_ignore_ascii_case("layer") {
    if input.is_exhausted() {
      return Ok(AtRulePrelude::Layer(vec![vec![LayerName::anonymous()]]));
    }
    return Ok(AtRulePrelude::Layer(
      input.parse_comma_separated(parse_layer_name)?,
    ));
  }

  if name.eq_ignore_ascii_case("keyframes") {
    return Ok(AtRulePrelude::Keyframes(
      input.expect_ident_or_string()?.to_string(),
    ));
  }

  if name.eq_ignore_ascii_case("media") {
    return MediaQueryList::parse(input).map(AtRulePrelude::Media);
  }

  if name.eq_ignore_ascii_case("container") {
    return ContainerQuery::parse(input).map(AtRulePrelude::Container);
  }

  if name.eq_ignore_ascii_case("scope") {
    let selectors = |input: &mut Parser<'i>, relative| {
      // Pseudo-elements are invalid in a scope's root and limit selectors.
      input.parse_nested_block(|input| {
        SelectorList::parse_disallow_pseudo(&TakumiSelectorParser, input, relative)
      })
    };
    let start = input
      .try_parse(|input| {
        input.expect_parenthesis_block()?;
        selectors(input, scope_start)
      })
      .ok();
    let end = input
      .try_parse(|input| {
        input.expect_ident_matching("to")?;
        input.expect_parenthesis_block()?;
        selectors(input, ParseRelative::ForScope)
      })
      .ok();

    input.expect_exhausted()?;
    return Ok(AtRulePrelude::Scope(Scope {
      start,
      end,
      owner: None,
      parent: None,
    }));
  }

  if name.eq_ignore_ascii_case(STYLE_OWNER_RULE) {
    if input
      .try_parse(|input| input.expect_ident_matching("none"))
      .is_ok()
    {
      input.expect_exhausted()?;
      return Ok(AtRulePrelude::StyleOwner(None));
    }

    let owner = input.expect_integer()?;

    input.expect_exhausted()?;
    return u32::try_from(owner)
      .map(|owner| AtRulePrelude::StyleOwner(Some(owner)))
      .map_err(|_| ParseError::unexpected_token());
  }

  if name.eq_ignore_ascii_case("supports") {
    return parse_supports_condition(input).map(AtRulePrelude::Supports);
  }

  if name.eq_ignore_ascii_case("import") {
    let Token::QuotedString(target) = input.next()? else {
      return Err(ParseError::unexpected_token());
    };
    let Some(preflight) = tailwind_entry_preflight(target) else {
      return Err(ParseError::from_basic_kind(
        BasicParseErrorKind::AtRuleInvalid,
      ));
    };

    // Modifiers such as `layer(base)`, `source(none)` and `important` change nothing here.
    while input.next().is_ok() {}

    return Ok(AtRulePrelude::TailwindImport { preflight });
  }

  if name.eq_ignore_ascii_case("apply") {
    let mut source = String::new();
    let mut start = input.position();
    loop {
      let before = input.position();
      match input.next_including_whitespace_and_comments() {
        Ok(Token::Comment(_)) => {
          source.push_str(input.slice(start..before));
          source.push(' ');
          start = input.position();
        }
        Ok(_) => {}
        Err(_) => break,
      }
    }
    source.push_str(input.slice_from(start));

    let block = expand_apply(&source)
      .ok_or_else(|| ParseError::custom(StyleSheetParseErrorKind::InvalidApplyUtility))?;

    return Ok(AtRulePrelude::Apply(Box::new(block)));
  }

  if name.eq_ignore_ascii_case("theme") {
    while !input.is_exhausted() {
      let modifier = input.expect_ident()?;
      match_ignore_ascii_case! {modifier,
        "reference" | "default" | "static" | "inline" => {},
        _ => return Err(ParseError::unexpected_token()),
      }
    }
    return Ok(AtRulePrelude::Theme);
  }

  #[cfg(feature = "font-face")]
  if name.eq_ignore_ascii_case("font-face") {
    input.expect_exhausted()?;

    return Ok(AtRulePrelude::FontFace);
  }

  // Blink's `ConsumePageRule` drops a rule whose selector `ParsePageSelector` rejects.
  #[cfg(feature = "fragmentation")]
  if name.eq_ignore_ascii_case("page")
    && let Ok(selector) = input.try_parse(|input| PageSelector::parse(input).ok_or(()))
  {
    return Ok(AtRulePrelude::Page(selector));
  }

  if name.eq_ignore_ascii_case("property") {
    let property_name = input.expect_ident_or_string()?.to_string();
    if !property_name.starts_with("--") {
      return Err(ParseError::custom(
        StyleSheetParseErrorKind::PropertyNameMustBeCustomProperty,
      ));
    }
    return Ok(AtRulePrelude::Property(property_name));
  }

  let start = input.position();

  while input.next().is_ok() {}

  Ok(AtRulePrelude::Unknown(Box::new(IgnoredDeclaration::new(
    format!("@{name}"),
    input.slice_from(start),
    IgnoredReason::UnknownAtRule,
    DeclarationOrigin::StyleSheet,
  ))))
}

/// Reads a block whose rules do not apply to its end, which the parser needs
/// before it accepts the block.
pub(super) fn skip_block(input: &mut Parser<'_>) -> StyleSheetFragment {
  while input.next_including_whitespace_and_comments().is_ok() {}

  StyleSheetFragment::default()
}

impl NestingContext<'_> {
  /// How a selector at this level reads: relative to the scope root inside an `@scope`.
  pub(super) fn relative(&self) -> ParseRelative {
    if self.scope.is_some() {
      ParseRelative::ForScope
    } else {
      ParseRelative::No
    }
  }
}

impl<'i> QualifiedRuleParser<'i> for NestingContext<'_> {
  type Prelude = SelectorList<SelectorImpl>;
  type QualifiedRule = StyleSheetFragment;
  type Error = StyleSheetParseError;

  fn parse_prelude(
    &mut self,
    input: &mut Parser<'i>,
  ) -> Result<Self::Prelude, ParseError<Self::Error>> {
    parse_selectors(input, self.relative())
  }

  fn parse_block(
    &mut self,
    selectors: Self::Prelude,
    _location: &ParserState,
    input: &mut Parser<'i>,
  ) -> Result<Self::QualifiedRule, ParseError<Self::Error>> {
    self.parse_style_rule_block(selectors, input)
  }
}

impl<'i> AtRuleParser<'i> for NestingContext<'_> {
  type Prelude = AtRulePrelude;
  type AtRule = StyleSheetFragment;
  type Error = StyleSheetParseError;

  fn parse_prelude(
    &mut self,
    name: CowRcStr<'i>,
    input: &mut Parser<'i>,
  ) -> Result<Self::Prelude, ParseError<Self::Error>> {
    parse_at_rule_prelude(name, input, self.relative())
  }

  fn parse_block(
    &mut self,
    prelude: Self::Prelude,
    _location: &ParserState,
    input: &mut Parser<'i>,
  ) -> Result<Self::AtRule, ParseError<Self::Error>> {
    self.parse_at_rule_block(None, prelude, input)
  }

  fn rule_without_block(
    &mut self,
    prelude: Self::Prelude,
    _start: &ParserState,
  ) -> Result<Self::AtRule, ()> {
    match prelude {
      AtRulePrelude::Layer(layer_names) => Ok(StyleSheetFragment {
        declared_layers: self.declared_layers(&layer_names).map_err(|_| ())?,
        ..StyleSheetFragment::default()
      }),
      AtRulePrelude::StyleOwner(owner) if self.top_level => {
        self.style_owner = owner;
        Ok(StyleSheetFragment::default())
      }
      AtRulePrelude::TailwindImport { preflight } => {
        if !self.top_level {
          return Err(());
        }

        Ok(StyleSheetFragment {
          preflight,
          ..StyleSheetFragment::default()
        })
      }
      AtRulePrelude::Unknown(at_rule) => Ok(StyleSheetFragment::ignoring(*at_rule)),
      _ => Err(()),
    }
  }
}
