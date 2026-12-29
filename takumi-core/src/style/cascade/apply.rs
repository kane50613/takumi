use std::sync::LazyLock;

use crate::Xxh3HashSet;
use smallvec::{SmallVec, smallvec};

use crate::style::{
  BaselineSource, CascadeOrigin, CascadeSource, ComputedStyle, CssWideKeyword, DeferredDeclaration,
  Direction, FromCssStr, LangAttribute, LonghandId, PropertyMask, Style, StyleDeclaration,
  TextAlign, cascade::computed_style::INITIAL_STYLE, contains_var_references,
  resolve_declared_custom_properties, revert_target,
};

impl StyleDeclaration {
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
/// and returns their names.
pub(in crate::style) fn declare_custom_properties(
  style: &mut ComputedStyle,
  parent: &ComputedStyle,
  declarations: &[(String, String, CascadeSource)],
  rolled_back: &[(String, String)],
) -> Vec<String> {
  let mut declared: Vec<String> = Vec::new();
  let mut seen: Xxh3HashSet<&str> = Xxh3HashSet::default();

  for (index, (name, ..)) in declarations.iter().enumerate().rev() {
    if !seen.insert(name) {
      continue;
    }
    declared.push(name.clone());

    let value = match rolled_back.iter().find(|(rolled, _)| rolled == name) {
      Some((_, value)) => value.clone(),
      None => rollback_value(declarations, index, None),
    };

    style
      .custom_properties
      .declare(name.clone(), value, Some(&parent.custom_properties));
  }
  declared.reverse();
  declared
}

/// The value the custom property declaration at `index` among `declarations` cascades to: its
/// own, or for a revert keyword, `keyword` when substitution gave one, the weaker declaration's it
/// rolls back to, `unset` without one.
pub(in crate::style) fn rollback_value(
  declarations: &[(String, String, CascadeSource)],
  index: usize,
  keyword: Option<CssWideKeyword>,
) -> String {
  let name = &declarations[index].0;
  let keyword_of =
    |(_, value, _): &(String, String, CascadeSource)| CssWideKeyword::from_css_str(value).ok();
  let start = match keyword {
    // Roll back once by hand, as the declaration holds `var()` rather than the keyword.
    Some(keyword) => {
      let from = declarations[index].2;
      let Some(earlier) = (0..index).rev().find(|&earlier| {
        declarations[earlier].0 == *name && from.reverts_to(keyword, declarations[earlier].2)
      }) else {
        return "unset".to_owned();
      };

      earlier
    }
    None => index,
  };

  revert_target(
    declarations,
    start,
    |(.., source)| *source,
    keyword_of,
    |(other, ..)| other == name,
  )
  .map_or_else(
    || "unset".to_owned(),
    |target| declarations[target].1.clone(),
  )
}

/// The custom properties whose winning declaration's `var()` substituted a revert keyword, each
/// with the value it rolls back to. Another CSS-wide keyword resolves with the property.
/// Approximate: each rolls back once after every property
/// resolves, so a property whose `var()` reads a reverting one keeps the keyword, where Blink's
/// `ResolveRevertTo` resolves each target as it reaches it.
pub(in crate::style) fn substituted_rollbacks(
  style: &ComputedStyle,
  declarations: &[(String, String, CascadeSource)],
) -> Vec<(String, String)> {
  let mut seen: Xxh3HashSet<&str> = Xxh3HashSet::default();
  let mut rolled_back = Vec::new();

  for (index, (name, value, _)) in declarations.iter().enumerate().rev() {
    if !seen.insert(name) || !contains_var_references(value) {
      continue;
    }
    let Some(keyword) = style
      .custom_properties
      .get(name)
      .and_then(|resolved| CssWideKeyword::from_css_str(resolved).ok())
      .filter(|keyword| keyword.reverts())
    else {
      continue;
    };

    rolled_back.push((
      name.clone(),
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
  /// [`apply_winning_declarations`]: 0 and 1 the high-priority groups, 2 the rest.
  fn apply(&self, style: &mut ComputedStyle, longhands: &PropertyMask, phase: usize);
}

/// Applies each longhand's winning declaration, the last of `declarations` in cascade order, or
/// the animation of a longhand no important declaration sets, as Blink's `StyleCascade::Apply`
/// does. `direction` applies first, since it decides the physical longhand a logical one sets, then
/// the high-priority longhands, then `vertical-align` ahead of the `baseline-source` it overlaps,
/// then the rest. Each phase applies its animations after its declarations, which they take as
/// their underlying values.
pub(in crate::style) fn apply_winning_declarations(
  style: &mut ComputedStyle,
  parent: &ComputedStyle,
  mut declarations: SmallVec<[(StyleDeclaration, CascadeSource); 8]>,
  animations: Option<&dyn AnimationOrigin>,
) {
  static HIGH_PRIORITY: LazyLock<[PropertyMask; 2]> = LazyLock::new(LonghandId::high_priority);

  let custom_properties = style.custom_properties.clone();
  // A rollback can reach a declaration hidden by the winner, including a shorthand with `var()`.
  let expand = |&(ref declaration, source): &(StyleDeclaration, CascadeSource), rtl: bool| {
    declaration
      .clone()
      .substituted(&custom_properties)
      .into_iter()
      .rev()
      .map(move |declaration| {
        let longhand = declaration.longhand_id().physical(rtl);

        (declaration, source, longhand)
      })
  };
  let resolve = |mut declaration: StyleDeclaration,
                 mut source: CascadeSource,
                 earlier: &[(StyleDeclaration, CascadeSource)],
                 target: LonghandId,
                 rtl: bool| {
    let mut before = earlier.len();

    while let StyleDeclaration::CssWideKeyword(_, keyword) = declaration
      && keyword.reverts()
    {
      let rollback = (0..before).rev().find_map(|i| {
        let (candidate, candidate_source) = match earlier[i] {
          (ref all @ StyleDeclaration::All(keyword), source) => all
            .affects(target)
            .then_some((StyleDeclaration::CssWideKeyword(target, keyword), source)),
          ref declared => expand(declared, rtl)
            .find(|(_, _, longhand)| *longhand == target)
            .map(|(candidate, source, _)| (candidate, source)),
        }?;

        source
          .reverts_to(keyword, candidate_source)
          .then_some((i, candidate, candidate_source))
      });
      let Some((index, candidate, candidate_source)) = rollback else {
        return (
          StyleDeclaration::CssWideKeyword(target, CssWideKeyword::Unset),
          None,
        );
      };

      (before, declaration, source) = (index, candidate, candidate_source);
    }
    (declaration, Some(source))
  };
  if let Some((index, (declaration, source, _))) = (0..declarations.len())
    .rev()
    .filter(|&index| declarations[index].0.affects(LonghandId::Direction))
    .find_map(|index| {
      expand(&declarations[index], false)
        .find(|(_, _, longhand)| *longhand == LonghandId::Direction)
        .map(|expanded| (index, expanded))
    })
  {
    resolve(
      declaration,
      source,
      &declarations[..index],
      LonghandId::Direction,
      false,
    )
    .0
    .apply(style, Some(parent));
  }

  // Approximate: the declared `direction` maps the logical longhands, where Blink applies an
  // animated `direction` first and maps them with it.
  let rtl = style.inherited_data.direction == Direction::Rtl;
  let phase = |longhand: LonghandId| match longhand {
    longhand if HIGH_PRIORITY[0].contains(&longhand) => 0,
    longhand if HIGH_PRIORITY[1].contains(&longhand) => 1,
    LonghandId::VerticalAlign => 2,
    _ => 3,
  };
  let mut seen: PropertyMask = [LonghandId::Direction].into_iter().collect();
  let mut important = PropertyMask::new();
  let mut animated = animations.map_or_else(PropertyMask::new, AnimationOrigin::longhands);
  // Each phase's winners, from the last declaration to the first.
  let mut winners: [SmallVec<[(usize, LonghandId, StyleDeclaration); 8]>; 4] = Default::default();

  while let Some((declaration, source)) = declarations.pop() {
    let index = declarations.len();

    if declaration.stands_for_others()
      && declaration
        .affected_longhands()
        .iter()
        .all(|longhand| seen.contains(&longhand.physical(rtl)))
    {
      continue;
    }

    let mut accept = |declaration: StyleDeclaration| {
      let longhand = declaration.longhand_id().physical(rtl);

      if !seen.insert(longhand) {
        return;
      }
      let (resolved, landed) = resolve(declaration, source, &declarations, longhand, rtl);

      // An important declaration hides the animation origin below it, unless its revert keyword
      // rolls back past it to a normal declaration or to none, as Blink's `FindRevertRule` then
      // finds the interpolation.
      if landed.is_some_and(|landed| landed.origin.is_important()) {
        important.insert(longhand);
      }
      winners[phase(longhand)].push((index, longhand, resolved));
    };

    if declaration.stands_for_others() {
      for expanded in declaration
        .substituted(&custom_properties)
        .into_iter()
        .rev()
      {
        accept(expanded);
      }
    } else {
      accept(declaration);
    }
  }

  // The position of the declaration that won `vertical-align`, whatever it rolled back to.
  let vertical_align = winners[2].first().map(|&(index, ..)| index);
  let parent_font_weight = parent.inherited_data.font_weight.value();
  animated.difference(&important);

  for (phase, winners) in winners.into_iter().enumerate() {
    for (index, longhand, mut declaration) in winners.into_iter().rev() {
      // `vertical-align` resets `baseline-source`, which keeps a value only from a later declaration.
      if longhand == LonghandId::BaselineSource && vertical_align > Some(index) {
        continue;
      }

      if let StyleDeclaration::FontWeight(weight) = &mut declaration {
        *weight = weight.resolve_against(parent_font_weight);
      }
      declaration.apply(style, Some(parent));
    }

    let Some(animations) = animations else {
      continue;
    };
    let mut longhands = animated;
    let animation_phase = match phase {
      0 | 1 => {
        longhands.intersect(&HIGH_PRIORITY[phase]);
        phase
      }
      2 => continue,
      _ => {
        longhands.difference(&HIGH_PRIORITY[0]);
        longhands.difference(&HIGH_PRIORITY[1]);
        2
      }
    };

    if !longhands.is_empty() {
      animations.apply(style, &longhands, animation_phase);
    }
  }
}

impl Style {
  /// Resolves an element's style against its parent, each declaration cascading from its
  /// place in `sources`, or from an author rule beyond it.
  pub(crate) fn inherit_element(
    self,
    parent: &ComputedStyle,
    lang: Option<&LangAttribute>,
    is_document_root: bool,
    sources: &[CascadeSource],
    animations: Option<&dyn AnimationOrigin>,
  ) -> ComputedStyle {
    let mut style = self.cascade(parent, is_document_root, sources, animations);

    if let Some(LangAttribute { lang, text }) = lang {
      style.lang = *lang;
      style.lang_text = text.clone();
    }
    style
  }

  /// Resolves this style against a parent into a computed style.
  #[cfg(test)]
  pub(crate) fn inherit(self, parent: &ComputedStyle) -> ComputedStyle {
    self.cascade(parent, false, &[], None)
  }

  /// The longhands a declaration important in `sources` sets.
  pub(crate) fn important_longhands(&self, sources: &[CascadeSource]) -> PropertyMask {
    let mut longhands = PropertyMask::new();

    for (declaration, source) in self.declarations.iter().zip(sources) {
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
      .any(|declaration| declaration.affects(LonghandId::AnimationName))
  }

  /// Blink's `StyleCascade::Apply`, with `animations` cascading as the animation origin: above
  /// the normal declarations and below the important ones.
  pub(in crate::style) fn cascade(
    self,
    parent: &ComputedStyle,
    is_document_root: bool,
    sources: &[CascadeSource],
    animations: Option<&dyn AnimationOrigin>,
  ) -> ComputedStyle {
    let mut style = ComputedStyle::from_parent(parent);
    let mut declarations: SmallVec<[(StyleDeclaration, CascadeSource); 8]> = SmallVec::new();
    let mut custom_properties: SmallVec<[(String, String, CascadeSource); 4]> = SmallVec::new();

    for name in &self.declarations.element_state {
      style.custom_properties.register_element_state(name);
    }

    let mut animated_custom_properties = animations
      .map_or(&[][..], AnimationOrigin::custom_properties)
      .iter();
    let animation = CascadeSource {
      origin: CascadeOrigin::Animation,
      layer: 0,
      rule: usize::MAX,
    };

    for (index, declaration) in self.declarations.declarations.into_iter().enumerate() {
      let source = sources.get(index).copied().unwrap_or(CascadeSource::AUTHOR);

      if source.origin > CascadeOrigin::Animation {
        for (name, value) in animated_custom_properties.by_ref() {
          custom_properties.push((name.clone(), value.clone(), animation));
        }
      }
      match declaration {
        StyleDeclaration::CustomProperty(name, value) => {
          custom_properties.push((name, value, source));
        }
        declaration => declarations.push((declaration, source)),
      }
    }
    for (name, value) in animated_custom_properties {
      custom_properties.push((name.clone(), value.clone(), animation));
    }

    if !custom_properties.is_empty() || style.custom_properties.has_registrations() {
      let declared_custom_properties =
        declare_custom_properties(&mut style, parent, &custom_properties, &[]);
      // The `var()` values of `font-size` and `line-height`, which a registered custom property
      // reads through its font-relative units, a revert keyword's taken from what it rolls back
      // to.
      let fonts = [LonghandId::FontSize, LonghandId::LineHeight].map(|longhand| {
        let sets =
          |(declaration, _): &(StyleDeclaration, CascadeSource)| declaration.affects(longhand);
        let winner = declarations.iter().rposition(sets)?;
        let target = revert_target(
          &declarations,
          winner,
          |(_, source)| *source,
          |(declaration, _)| match declaration {
            StyleDeclaration::CssWideKeyword(_, keyword) | StyleDeclaration::All(keyword) => {
              Some(*keyword)
            }
            _ => None,
          },
          sets,
        )?;

        declarations[target].0.deferred()
      });
      let font_values =
        fonts.map(|deferred| deferred.map(|deferred| deferred.specified_value.as_str()));
      let mut cycles = resolve_declared_custom_properties(
        &mut style,
        &declared_custom_properties,
        parent,
        font_values,
        is_document_root,
      );
      // A CSS-wide keyword `var()` substitutes applies as one written out does, as Blink reads
      // it after substitution, so the element's custom properties resolve again with the
      // values it gives them.
      let rolled_back = substituted_rollbacks(&style, &custom_properties);

      if !rolled_back.is_empty() {
        declare_custom_properties(&mut style, parent, &custom_properties, &rolled_back);
        cycles = resolve_declared_custom_properties(
          &mut style,
          &declared_custom_properties,
          parent,
          font_values,
          is_document_root,
        );
      }

      if cycles.contains(&true) {
        let invalid: SmallVec<[DeferredDeclaration; 2]> = fonts
          .into_iter()
          .zip(cycles)
          .filter_map(|(deferred, cycle)| deferred.filter(|_| cycle).cloned())
          .collect();

        declarations = declarations
          .into_iter()
          .flat_map(
            |(declaration, source)| -> SmallVec<[(StyleDeclaration, CascadeSource); 8]> {
              let unset = declaration
                .deferred()
                .filter(|deferred| invalid.contains(deferred))
                .map(|deferred| deferred.property.expand_keyword(CssWideKeyword::Unset));

              match unset {
                Some(unset) => unset
                  .into_iter()
                  .map(|declaration| (declaration, source))
                  .collect(),
                None => smallvec![(declaration, source)],
              }
            },
          )
          .collect();
      }
    }

    apply_winning_declarations(&mut style, parent, declarations, animations);
    style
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
  pub(crate) fn apply(self, style: &mut ComputedStyle, parent: Option<&ComputedStyle>) {
    self.apply_wide_overlapping(style);

    let is_rtl = style.inherited_data.direction == Direction::Rtl;
    match self {
      Self::CssWideKeyword(property, keyword) => {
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

        style.custom_properties.declare(name.clone(), value, parent);
        if let Some(parent) = parent {
          style.custom_properties.enforce_syntax(&[name], parent);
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
      mut declaration => {
        let property = declaration.longhand_id().physical(is_rtl);

        if let (Some(value), Some(declared)) = (style.value_mut(property), declaration.value_mut())
        {
          value.swap_with(declared);
        }
      }
    }
  }
}
