use std::borrow::Cow;

use crate::Xxh3HashSet;
use smallvec::{SmallVec, smallvec};

use crate::style::{
  BaselineSource, CascadeOrigin, CascadeSource, ComputedStyle, CssWideKeyword, CustomProperties,
  DeferredDeclaration, Direction, LangAttribute, LonghandId, ParsedDeclarations, PropertyMask,
  StyleDeclaration, StyleDeclarationBlock, TextAlign, cascade::computed_style::INITIAL_STYLE,
  contains_var_references, resolve_declared_custom_properties,
};

use super::{custom_properties::parse_wide_keyword, origin::revert_target};

impl StyleDeclaration {
  fn wide_keyword(&self) -> Option<CssWideKeyword> {
    match self {
      Self::CssWideKeyword(_, keyword) | Self::All(keyword) => Some(*keyword),
      _ => None,
    }
  }

  /// Blink's `StyleCascade::ApplyWideOverlapping` for `vertical-align`.
  fn apply_wide_overlapping(&self, style: &mut ComputedStyle) {
    if matches!(
      self,
      Self::VerticalAlign(_) | Self::CssWideKeyword(LonghandId::VerticalAlign, _)
    ) {
      style.box_data_mut().baseline_source = BaselineSource::default();
    }
  }
}

/// Declares each custom property its winning declaration among `declarations` in cascade order,
/// a revert keyword rolling back to the weaker one it names, or the value `rolled_back` gives it,
/// and returns the names that still need `var()` substitution or the check of their syntax.
pub(in crate::style) fn declare_custom_properties(
  style: &mut ComputedStyle,
  parent: &ComputedStyle,
  declarations: &[(&str, &str, CascadeSource)],
  rolled_back: &[(String, String)],
) -> Vec<String> {
  let mut declared: Vec<String> = Vec::new();
  let mut seen: Xxh3HashSet<&str> =
    Xxh3HashSet::with_capacity_and_hasher(declarations.len(), Default::default());

  for (index, &(name, raw_value, _)) in declarations.iter().enumerate().rev() {
    if !seen.insert(name) {
      continue;
    }

    let rolled: Cow<'_, str> = match rolled_back.iter().find(|(rolled, _)| rolled == name) {
      Some((_, value)) => Cow::Borrowed(value.as_str()),
      None if parse_wide_keyword(raw_value).is_some_and(CssWideKeyword::reverts) => {
        Cow::Owned(rollback_value(declarations, index, None))
      }
      None => Cow::Borrowed(raw_value),
    };

    if style
      .custom_properties
      .declare_cascaded(name, &rolled, Some(&parent.custom_properties))
    {
      declared.push(name.to_owned());
    }
  }
  declared.reverse();
  declared
}

/// The value the custom property declaration at `index` among `declarations` cascades to: its
/// own, or for a revert keyword, `keyword` when substitution gave one, the weaker declaration's it
/// rolls back to, `unset` without one.
pub(in crate::style) fn rollback_value(
  declarations: &[(&str, &str, CascadeSource)],
  index: usize,
  keyword: Option<CssWideKeyword>,
) -> String {
  let (name, value, source) = declarations[index];
  let earlier = declarations[..index]
    .iter()
    .rev()
    .filter(|(other, ..)| *other == name)
    .map(|&(_, value, source)| ((value, None), source));

  revert_target(
    ((value, keyword), source),
    earlier,
    |(value, substituted)| substituted.or_else(|| parse_wide_keyword(value)),
  )
  .map_or_else(|| "unset".to_owned(), |((value, _), _)| value.to_owned())
}

/// The custom properties whose winning declaration's `var()` substituted a revert keyword, each
/// with the value it rolls back to. Another CSS-wide keyword resolves with the property.
/// Approximate: each rolls back once after every property
/// resolves, so a property whose `var()` reads a reverting one keeps the keyword, where Blink's
/// `ResolveRevertTo` resolves each target as it reaches it.
pub(in crate::style) fn substituted_rollbacks(
  style: &ComputedStyle,
  declarations: &[(&str, &str, CascadeSource)],
) -> Vec<(String, String)> {
  let mut seen: Xxh3HashSet<&str> = Xxh3HashSet::default();
  let mut rolled_back = Vec::new();

  for (index, &(name, value, _)) in declarations.iter().enumerate().rev() {
    if !seen.insert(name) || !contains_var_references(value) {
      continue;
    }
    let Some(keyword) = style
      .custom_properties
      .value(name)
      .and_then(|resolved| resolved.wide_keyword())
      .filter(|keyword| keyword.reverts())
    else {
      continue;
    };

    rolled_back.push((
      name.to_owned(),
      rollback_value(declarations, index, Some(keyword)),
    ));
  }
  rolled_back
}

/// The animation origin of a cascade, as Blink's `CascadeOrigin::kAnimation`: what an element's
/// animations set, above its normal declarations and below its important ones.
pub(crate) trait AnimationOrigin {
  /// The longhands the animations set.
  fn longhands(&self) -> PropertyMask;

  /// The custom properties the animations set.
  fn custom_properties(&self) -> &[(String, String)];

  /// Applies the animations of `longhands` to `style` in `phase` of
  /// [`MatchResult::cascade`]: 0 and 1 the high-priority groups, 2 the rest.
  fn apply(&self, style: &mut ComputedStyle, longhands: &PropertyMask, phase: usize);
}

/// The declarations that apply to one element in cascade order, each with where it cascades from,
/// as Blink's `MatchResult`.
#[derive(Default)]
pub(crate) struct MatchResult<'a> {
  declarations: SmallVec<[(&'a StyleDeclaration, CascadeSource); 16]>,
  /// The custom properties a utility engine wrote as the element's own composition state.
  element_state: SmallVec<[&'a str; 2]>,
  lang: Option<&'a LangAttribute>,
}

/// The declaration that sets a longhand, whatever it rolled back to.
struct Winner<'a> {
  /// The position of the declaration that won.
  index: usize,
  phase: usize,
  longhand: LonghandId,
  declaration: Cow<'a, StyleDeclaration>,
}

impl<'a> MatchResult<'a> {
  /// The matches of an element whose `lang` attribute is `lang`.
  pub(crate) fn new(lang: Option<&'a LangAttribute>) -> Self {
    Self {
      lang,
      ..Self::default()
    }
  }

  /// Adds the weakest declarations still to come, all from `source`.
  pub(crate) fn extend(
    &mut self,
    declarations: impl IntoIterator<Item = &'a StyleDeclaration>,
    source: CascadeSource,
  ) {
    self.declarations.extend(
      declarations
        .into_iter()
        .map(|declaration| (declaration, source)),
    );
  }

  /// [`Self::extend`] with every declaration of `block`.
  pub(crate) fn extend_block(&mut self, block: &'a StyleDeclarationBlock, source: CascadeSource) {
    self.take_element_state(block);
    self.extend(block.iter(), source);
  }

  /// Takes the names `block` wrote as the element's own state.
  pub(crate) fn take_element_state(&mut self, block: &'a StyleDeclarationBlock) {
    self
      .element_state
      .extend(block.element_state.iter().map(Box::as_ref));
  }

  /// The longhands an important declaration sets.
  pub(crate) fn important_longhands(&self) -> PropertyMask {
    let mut longhands = PropertyMask::new();

    for (declaration, source) in &self.declarations {
      if source.origin.is_important() {
        longhands.union(&declaration.affected_longhands());
      }
    }
    longhands
  }

  /// Whether a declaration sets `animation-name`, which no element inherits.
  pub(crate) fn may_animate(&self) -> bool {
    self
      .declarations
      .iter()
      .any(|(declaration, _)| declaration.affects(LonghandId::AnimationName))
  }

  /// Whether a declaration may copy a non-inherited value from the parent.
  pub(crate) fn inherits_explicitly(&self) -> bool {
    self
      .declarations
      .iter()
      .any(|(declaration, _)| declaration.inherits_explicitly())
  }

  /// Blink's `StyleCascade::Apply`, with `animations` cascading as the animation origin: above
  /// the normal declarations and below the important ones. Returns the style under `parent` and
  /// the longhands it set.
  pub(crate) fn cascade(
    &self,
    parent: &ComputedStyle,
    is_document_root: bool,
    animations: Option<&dyn AnimationOrigin>,
  ) -> (ComputedStyle, PropertyMask) {
    let mut style = ComputedStyle::from_parent(parent);

    if let Some(LangAttribute { lang, text }) = self.lang {
      style.lang = *lang;
      style.lang_text = text.clone();
    }
    for name in &self.element_state {
      style.custom_properties.register_element_state(name);
    }

    let invalid = self.resolve_custom_properties(&mut style, parent, is_document_root, animations);
    let set = self.apply_winners(&mut style, parent, &invalid, animations);

    (style, set)
  }

  /// The custom property declarations in cascade order, those of `animations` in their origin's
  /// place.
  fn custom_properties<'b>(
    &'b self,
    animations: Option<&'b dyn AnimationOrigin>,
  ) -> SmallVec<[(&'b str, &'b str, CascadeSource); 4]> {
    let animation = CascadeSource {
      origin: CascadeOrigin::Animation,
      layer: 0,
      rule: usize::MAX,
    };
    let mut animated = animations
      .map_or(&[][..], AnimationOrigin::custom_properties)
      .iter()
      .map(|(name, value)| (name.as_str(), value.as_str(), animation));
    let mut custom_properties = SmallVec::new();

    for &(declaration, source) in &self.declarations {
      if source.origin > CascadeOrigin::Animation {
        custom_properties.extend(animated.by_ref());
      }
      if let StyleDeclaration::CustomProperty(name, value) = declaration {
        custom_properties.push((name.as_str(), value.as_str(), source));
      }
    }
    custom_properties.extend(animated);
    custom_properties
  }

  /// Declares the custom properties on `style` and resolves their `var()`, returning the
  /// `font-size` and `line-height` a cycle through them makes invalid.
  fn resolve_custom_properties(
    &self,
    style: &mut ComputedStyle,
    parent: &ComputedStyle,
    is_document_root: bool,
    animations: Option<&dyn AnimationOrigin>,
  ) -> SmallVec<[&'a DeferredDeclaration; 2]> {
    let custom_properties = self.custom_properties(animations);

    if custom_properties.is_empty() && !style.custom_properties.has_registrations() {
      return SmallVec::new();
    }

    let declared = declare_custom_properties(style, parent, &custom_properties, &[]);
    if declared.is_empty() {
      return SmallVec::new();
    }
    // The `var()` values of `font-size` and `line-height`, which a registered custom property
    // reads through its font-relative units, a revert keyword's taken from what it rolls back to.
    let fonts = [LonghandId::FontSize, LonghandId::LineHeight].map(|longhand| {
      let mut candidates = self
        .declarations
        .iter()
        .rev()
        .copied()
        .filter(|(declaration, _)| declaration.affects(longhand));
      let (target, _) =
        revert_target(candidates.next()?, candidates, |value| value.wide_keyword())?;

      target.deferred()
    });
    let font_values =
      fonts.map(|deferred| deferred.map(|deferred| deferred.specified_value.as_str()));
    let resolve = |style: &mut ComputedStyle| {
      resolve_declared_custom_properties(style, &declared, parent, font_values, is_document_root)
    };
    let mut cycles = resolve(style);
    // A CSS-wide keyword `var()` substitutes applies as one written out does, as Blink reads it
    // after substitution, so the element's custom properties resolve again with the values it gives
    // them.
    let rolled_back = substituted_rollbacks(style, &custom_properties);

    if !rolled_back.is_empty() {
      declare_custom_properties(style, parent, &custom_properties, &rolled_back);
      cycles = resolve(style);
    }

    fonts
      .into_iter()
      .zip(cycles)
      .filter_map(|(deferred, cycle)| deferred.filter(|_| cycle))
      .collect()
  }

  /// Applies each longhand's winning declaration, the last in cascade order, or the animation of a
  /// longhand no important declaration sets, and returns the longhands set. `direction` applies
  /// first, since it decides the physical longhand a logical one sets, then the high-priority
  /// longhands, then `vertical-align` ahead of the `baseline-source` it overlaps, then the rest.
  /// Each phase applies its animations after its declarations, which they take as their underlying
  /// values. A declaration in `invalid` counts as `unset`.
  fn apply_winners(
    &self,
    style: &mut ComputedStyle,
    parent: &ComputedStyle,
    invalid: &[&'a DeferredDeclaration],
    animations: Option<&dyn AnimationOrigin>,
  ) -> PropertyMask {
    let cascade = Rollback {
      declarations: &self.declarations,
      custom_properties: &style.custom_properties.clone(),
      invalid,
    };

    if let Some(direction) = cascade.direction() {
      direction.apply(style, Some(parent));
    }

    // Approximate: the declared `direction` maps the logical longhands, where Blink applies an
    // animated `direction` first and maps them with it.
    let rtl = style.inherited_data.direction == Direction::Rtl;
    let phase = |longhand: LonghandId| match longhand {
      longhand if LonghandId::HIGH_PRIORITY[0].contains(&longhand) => 0,
      longhand if LonghandId::HIGH_PRIORITY[1].contains(&longhand) => 1,
      LonghandId::VerticalAlign => 2,
      _ => 3,
    };
    let parent_font_weight = parent.inherited_data.font_weight.value();
    let mut set: PropertyMask = [LonghandId::Direction].into_iter().collect();
    let mut important = PropertyMask::new();
    // From the last declaration to the first.
    let mut winners: SmallVec<[Winner<'a>; 16]> = SmallVec::new();

    for (index, &(declaration, _)) in self.declarations.iter().enumerate().rev() {
      let declared: SmallVec<[Cow<'a, StyleDeclaration>; 1]> = match declaration {
        StyleDeclaration::CustomProperty(..) => continue,
        _ if !declaration.stands_for_others() => smallvec![Cow::Borrowed(declaration)],
        _ if declaration
          .affected_longhands()
          .iter()
          .all(|longhand| set.contains(&longhand.physical(rtl))) =>
        {
          continue;
        }
        _ => cascade
          .substituted(declaration)
          .into_iter()
          .rev()
          .map(Cow::Owned)
          .collect(),
      };

      for declaration in declared {
        let longhand = declaration.longhand_id().physical(rtl);

        if !set.insert(longhand) {
          continue;
        }
        let (mut declaration, landed) = cascade.resolve(declaration, index, longhand, rtl);

        // An important declaration hides the animation origin below it, unless its revert keyword
        // rolls back past it to a normal declaration or to none, as Blink's `FindRevertRule` then
        // finds the interpolation.
        if landed.is_some_and(|landed| landed.origin.is_important()) {
          important.insert(longhand);
        }
        match &*declaration {
          StyleDeclaration::FontWeight(weight) => {
            declaration = Cow::Owned(StyleDeclaration::FontWeight(
              weight.resolve_against(parent_font_weight),
            ));
          }
          StyleDeclaration::FontFamily(family)
            if landed.is_some_and(|landed| landed.origin == CascadeOrigin::UserAgent) =>
          {
            let mut family = family.clone();

            family.mark_preset();
            declaration = Cow::Owned(StyleDeclaration::FontFamily(family));
          }
          _ => {}
        }
        winners.push(Winner {
          index,
          phase: phase(longhand),
          longhand,
          declaration,
        });
      }
    }

    let mut animated = animations.map_or_else(PropertyMask::new, AnimationOrigin::longhands);

    animated.difference(&important);
    set.union(&animated);

    // The position of the declaration that won `vertical-align`, whatever it rolled back to.
    let vertical_align = winners
      .iter()
      .find(|winner| winner.phase == 2)
      .map(|winner| winner.index);

    for phase in 0..4 {
      for winner in winners.iter().rev().filter(|winner| winner.phase == phase) {
        // `vertical-align` resets `baseline-source`, which keeps a value only from a later
        // declaration.
        if winner.longhand != LonghandId::BaselineSource || vertical_align <= Some(winner.index) {
          winner.declaration.apply(style, Some(parent));
        }
      }

      let Some(animations) = animations else {
        continue;
      };
      let mut longhands = animated;
      let animation_phase = match phase {
        0 | 1 => {
          longhands.intersect(&LonghandId::HIGH_PRIORITY[phase]);
          phase
        }
        2 => continue,
        _ => {
          longhands.difference(&LonghandId::HIGH_PRIORITY[0]);
          longhands.difference(&LonghandId::HIGH_PRIORITY[1]);
          2
        }
      };

      if !longhands.is_empty() {
        animations.apply(style, &longhands, animation_phase);
      }
    }
    set
  }
}

/// What a revert keyword rolls back through: the declarations of a cascade and what their `var()`
/// substitutes. A rollback can reach a declaration hidden by the winner, including a shorthand with
/// `var()`.
struct Rollback<'a, 'b> {
  declarations: &'b [(&'a StyleDeclaration, CascadeSource)],
  custom_properties: &'b CustomProperties,
  invalid: &'b [&'a DeferredDeclaration],
}

impl<'a> Rollback<'a, '_> {
  /// The declarations `declaration` stands for.
  fn substituted(&self, declaration: &StyleDeclaration) -> ParsedDeclarations {
    match declaration.deferred() {
      Some(deferred) if self.invalid.contains(&deferred) => {
        deferred.property.expand_keyword(CssWideKeyword::Unset)
      }
      _ => declaration.substituted(self.custom_properties),
    }
  }

  /// What `declaration` gives `target`, a physical longhand.
  fn value_for(
    &self,
    declaration: &'a StyleDeclaration,
    target: LonghandId,
    rtl: bool,
  ) -> Option<Cow<'a, StyleDeclaration>> {
    match declaration {
      StyleDeclaration::CustomProperty(..) => None,
      StyleDeclaration::All(keyword) => {
        declaration
          .affects(target)
          .then_some(Cow::Owned(StyleDeclaration::CssWideKeyword(
            target, *keyword,
          )))
      }
      _ if declaration.stands_for_others() => declaration
        .affected_longhands()
        .iter()
        .any(|longhand| longhand.physical(rtl) == target)
        .then(|| self.substituted(declaration))?
        .into_iter()
        .rev()
        .find(|declaration| declaration.longhand_id().physical(rtl) == target)
        .map(Cow::Owned),
      _ => {
        (declaration.longhand_id().physical(rtl) == target).then_some(Cow::Borrowed(declaration))
      }
    }
  }

  /// What `declaration`, the one at `index`, sets `target` to once its revert keywords roll back,
  /// and where that cascades from, `unset` when nothing weaker sets it.
  fn resolve(
    &self,
    declaration: Cow<'a, StyleDeclaration>,
    index: usize,
    target: LonghandId,
    rtl: bool,
  ) -> (Cow<'a, StyleDeclaration>, Option<CascadeSource>) {
    let earlier = self.declarations[..index]
      .iter()
      .rev()
      .filter_map(|&(declaration, source)| {
        Some((self.value_for(declaration, target, rtl)?, source))
      });

    match revert_target(
      (declaration, self.declarations[index].1),
      earlier,
      |declaration| declaration.wide_keyword(),
    ) {
      Some((declaration, landed)) => (declaration, Some(landed)),
      None => (
        Cow::Owned(StyleDeclaration::CssWideKeyword(
          target,
          CssWideKeyword::Unset,
        )),
        None,
      ),
    }
  }

  /// The winning `direction`.
  fn direction(&self) -> Option<Cow<'a, StyleDeclaration>> {
    self
      .declarations
      .iter()
      .enumerate()
      .rev()
      .find_map(|(index, &(declaration, _))| {
        let declaration = self.value_for(declaration, LonghandId::Direction, false)?;

        Some(
          self
            .resolve(declaration, index, LonghandId::Direction, false)
            .0,
        )
      })
  }
}

#[cfg(test)]
impl crate::style::Style {
  /// Resolves this style against a parent into a computed style.
  pub(crate) fn inherit(self, parent: &ComputedStyle) -> ComputedStyle {
    let mut matched = MatchResult::default();

    matched.extend_block(&self.declarations, CascadeSource::AUTHOR);
    matched.cascade(parent, false, None).0
  }
}

impl StyleDeclaration {
  /// Whether applying it may copy a non-inherited value from the parent, which Blink's
  /// `HasExplicitInheritance` tracks.
  pub(crate) fn inherits_explicitly(&self) -> bool {
    match self {
      Self::CssWideKeyword(property, CssWideKeyword::Inherit) => {
        !LonghandId::INHERITED[property.index()]
      }
      Self::Deferred(..) | Self::VarRef(..) | Self::All(CssWideKeyword::Inherit) => true,
      _ => false,
    }
  }

  /// Applies this declaration against `parent`, or as the root's when there is none, where a
  /// CSS-wide keyword other than `initial` keeps the current value.
  pub(crate) fn apply(&self, style: &mut ComputedStyle, parent: Option<&ComputedStyle>) {
    self.apply_wide_overlapping(style);

    let is_rtl = style.inherited_data.direction == Direction::Rtl;
    match self {
      &Self::CssWideKeyword(property, keyword) => {
        let inherited_from = match (keyword, parent) {
          (CssWideKeyword::Initial, _) => None,
          (_, None) => return,
          (CssWideKeyword::Inherit, parent) => parent,
          (_, parent) => parent.filter(|_| LonghandId::INHERITED[property.index()]),
        };

        let target = property.physical(is_rtl);

        match inherited_from {
          Some(parent) => {
            let is_rtl = parent.inherited_data.direction == Direction::Rtl;

            style.copy_value(target, parent.value(property.physical(is_rtl)));
          }
          None => INITIAL_STYLE.with(|initial| style.copy_longhand(target, initial)),
        }
      }
      Self::CustomProperty(name, value) => {
        let parent = parent.map(|parent| &parent.custom_properties);

        style.custom_properties.declare(name, value.clone(), parent);
        if let Some(parent) = parent {
          style.custom_properties.enforce_syntax([name], parent);
        }
      }
      Self::Deferred(..) | Self::VarRef(..) | Self::All(..) => {
        debug_assert!(false, "`substituted` comes before `apply`");
      }
      // Blink's `TextAlign::ApplyValue`: `th`'s `-internal-center` gives way to a parent's
      // non-initial alignment. <https://html.spec.whatwg.org/multipage/rendering.html#tables-2>
      Self::TextAlign(TextAlign::InternalCenter) => {
        let parent_align = parent.map_or_else(TextAlign::default, |parent| {
          parent.inherited_data.text_align
        });

        style.inherited_data_mut().text_align = if parent_align == TextAlign::default() {
          TextAlign::Center
        } else {
          parent_align
        };
      }
      declaration => style.copy_value(
        declaration.longhand_id().physical(is_rtl),
        declaration.value(),
      ),
    }
  }
}
