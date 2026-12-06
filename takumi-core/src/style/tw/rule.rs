//! A utility compiled as Tailwind compiles it: one rule of the `tw` layer, which the cascade
//! orders among the others as Tailwind's [`compileCandidates`](https://github.com/tailwindlabs/tailwindcss/blob/main/packages/tailwindcss/src/compile.ts)
//! sorts them.

use crate::sort_key::sort_by_key;
use std::{
  cmp::{Ordering, Reverse},
  slice,
};

use selectors::parser::{Component, Selector, SelectorList};
use smallvec::SmallVec;
use xxhash_rust::xxh3::xxh3_64;

use super::{
  Breakpoint, ThemeWidths,
  builder::TailwindDeclarationBuilder,
  property_order::{property_index, property_indices},
  utility,
  variant::{ContainerVariant, VariantKeys, VariantOrder, Variants},
};
use crate::{
  style::{
    ContentItem, ContentValue, PropertyMask, StyleDeclaration, StyleDeclarationBlock,
    media_query::MediaQueryList,
    selector::{PseudoClass, PseudoElement, SelectorImpl, TakumiSelectorParser},
  },
  viewport::Viewport,
};

/// Tailwind's sort key for a utility: its variants', then its own.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct TwOrder<'r> {
  variants: VariantOrder,
  utility: &'r UtilityOrder,
}

/// Tailwind's sort key for a utility's declarations and name. Approximate: it ignores
/// `--tw-sort`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct UtilityOrder {
  /// The properties' indices, ascending, and then `u16::MAX`, so a list that runs out sorts after
  /// a longer one sharing its start, as Tailwind reads a missing index as infinite.
  properties: SmallVec<[u16; 4]>,
  count: Reverse<usize>,
  name: NaturalName,
}

impl UtilityOrder {
  fn new(name: &str, declarations: &StyleDeclarationBlock) -> Self {
    let mut properties = SmallVec::<[u16; 4]>::new();
    let mut longhands = PropertyMask::default();

    for declaration in declarations.iter() {
      match declaration {
        StyleDeclaration::CustomProperty(name, _) => properties.extend(property_index(name)),
        _ => longhands.union(&declaration.affected_longhands()),
      }
    }

    properties.extend(property_indices(longhands));
    sort_by_key(&mut properties, |&property| property);
    properties.dedup();
    properties.push(u16::MAX);

    Self {
      properties,
      count: Reverse(declarations.iter().count()),
      name: NaturalName(name.into()),
    }
  }
}

/// A utility's name, ordered as Tailwind's [`compare`](https://github.com/tailwindlabs/tailwindcss/blob/main/packages/tailwindcss/src/utils/compare.ts)
/// does, with digit runs by value.
#[derive(Debug, Clone, PartialEq, Eq)]
struct NaturalName(Box<str>);

impl Ord for NaturalName {
  fn cmp(&self, other: &Self) -> Ordering {
    let (mut left, mut right) = (self.0.as_bytes(), other.0.as_bytes());

    while let (Some(&a), Some(&z)) = (left.first(), right.first()) {
      if a.is_ascii_digit() && z.is_ascii_digit() {
        let (a_run, a_rest) = split_digits(left);
        let (z_run, z_rest) = split_digits(right);
        let order = compare_digits(a_run, z_run);

        if order != Ordering::Equal {
          return order;
        }

        (left, right) = (a_rest, z_rest);
      } else if a == z {
        (left, right) = (&left[1..], &right[1..]);
      } else {
        return a.cmp(&z);
      }
    }

    left.len().cmp(&right.len())
  }
}

/// Digit runs by value, then by text when only leading zeros differ.
fn compare_digits(a: &[u8], z: &[u8]) -> Ordering {
  let value = |run: &[u8]| {
    run
      .iter()
      .position(|&byte| byte != b'0')
      .map_or(0, |zeros| run.len() - zeros)
  };
  let (a_value, z_value) = (&a[a.len() - value(a)..], &z[z.len() - value(z)..]);

  a_value
    .len()
    .cmp(&z_value.len())
    .then_with(|| a_value.cmp(z_value))
    .then_with(|| a.cmp(z))
}

/// The leading digits of `bytes` and what follows them.
fn split_digits(bytes: &[u8]) -> (&[u8], &[u8]) {
  bytes.split_at(
    bytes
      .iter()
      .take_while(|byte| byte.is_ascii_digit())
      .count(),
  )
}

impl PartialOrd for NaturalName {
  fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
    Some(self.cmp(other))
  }
}

/// One utility's declarations, all `!important` or none, applying to the box or pseudo-element
/// its variants name while they hold.
#[derive(Debug, PartialEq)]
pub(crate) struct TwRule {
  pub(crate) declarations: StyleDeclarationBlock,
  pub(crate) important: bool,
  pub(crate) breakpoint: Vec<Breakpoint>,
  /// The `@` variants, which query the element's containers.
  pub(crate) container: Vec<ContainerVariant>,
  /// The media queries the late variants require of the viewport.
  pub(crate) media: Vec<MediaQueryList>,
  /// Tailwind's selector for the utility, `None` for its class alone, which matches the rule's
  /// owner.
  pub(crate) selector: Option<TwSelector>,
  /// The pseudo-element the rule styles on each element its selector matches.
  pub(crate) pseudo_element: Option<PseudoElement>,
  variant_keys: VariantKeys,
  utility_order: UtilityOrder,
  /// A digest of the utility's token, which names the rule among the ones a box matched.
  pub(crate) id: u64,
}

impl TwRule {
  /// The rule a class compiles to: its variants, then the utility, `!` marking it important at
  /// either end, as Tailwind's `parseCandidate` reads one.
  pub(super) fn parse(source: &str) -> Option<Self> {
    let (variants, token) = Variants::parse(source)?;
    let (token, important) = match token.strip_prefix('!').or_else(|| token.strip_suffix('!')) {
      Some(stripped) => (stripped, true),
      None => (token, false),
    };
    let mut builder = TailwindDeclarationBuilder::with_capacity(1);

    // Tailwind's `before:` and `after:` open each rule with `content: var(--tw-content)`, which
    // `@property` starts as the empty string, so the box exists without a `content-*` utility.
    if variants.pseudo_element.is_some() {
      builder.push(StyleDeclaration::content(ContentValue::Items(
        [ContentItem::Text("".into())].into(),
      )));
    }

    utility::emit(token, &mut builder)?;

    Self::new(source, builder.finish(), important, variants)
  }

  /// The rule `token` compiles to.
  fn new(
    token: &str,
    declarations: StyleDeclarationBlock,
    important: bool,
    variants: Variants,
  ) -> Option<Self> {
    let id = xxh3_64(token.as_bytes());
    let selector = match variants.selectors.as_slice() {
      [] => None,
      selectors => Some(TwSelector::new(id, selectors)?),
    };

    Some(Self {
      utility_order: UtilityOrder::new(token, &declarations),
      declarations,
      important,
      breakpoint: variants.breakpoint,
      container: variants.container,
      variant_keys: variants.keys,
      media: variants.media,
      selector,
      pseudo_element: variants.pseudo_element,
      id,
    })
  }

  /// The specificity of Tailwind's selector for the rule, given the one of `self.selector` that
  /// matched, or `None` for the utility's class alone.
  pub(crate) fn specificity(&self, matched: Option<&Selector<SelectorImpl>>) -> u32 {
    const CLASS_SPECIFICITY: u32 = 1 << 10;

    matched.map_or(CLASS_SPECIFICITY, Selector::specificity)
      + u32::from(self.pseudo_element.is_some())
  }

  /// Where Tailwind sorts the rule, its variants' widths read from `theme`.
  pub(crate) fn order(&self, theme: &ThemeWidths) -> TwOrder<'_> {
    TwOrder {
      variants: VariantOrder::new(&self.variant_keys, &self.breakpoint, &self.container, theme),
      utility: &self.utility_order,
    }
  }

  /// Whether the rule's breakpoint and media queries, if any, admit the viewport.
  pub(crate) fn is_active(&self, viewport: Viewport, theme: &ThemeWidths) -> bool {
    self
      .breakpoint
      .iter()
      .all(|breakpoint| breakpoint.matches(viewport, theme))
      && self.media.iter().all(|media| media.matches(viewport))
  }
}

/// The selector Tailwind builds for a utility with selector variants, `:-takumi-utility` standing
/// for its class.
#[derive(Debug, PartialEq)]
pub(crate) struct TwSelector {
  pub(crate) list: SelectorList<SelectorImpl>,
  /// Whether every selector's subject is the utility's class, so only the rule's owner can match.
  pub(crate) owned: bool,
}

/// The most components a utility's selector may expand to, `&` written out as the selector it
/// stands for, past which the utility is dropped. A resource bound: each variant with two `&`s
/// doubles the expansion, and matching a selector walks it.
const MAX_SELECTOR_COMPONENTS: usize = 256;

impl TwSelector {
  /// The variants' `selectors`, each nested inside the ones before it around the class of the
  /// `tw` rule `id`, as Tailwind's `applyVariant` wraps the rule in each variant in turn, or
  /// `None` past [`MAX_SELECTOR_COMPONENTS`].
  fn new(id: u64, selectors: &[SelectorList<SelectorImpl>]) -> Option<Self> {
    let mut list = TakumiSelectorParser::utility(id)?;
    let mut components = 1;

    for selector in selectors {
      components = expanded_components(selector.slice(), components);

      if components > MAX_SELECTOR_COMPONENTS {
        return None;
      }

      list = selector.replace_parent_selector(&list);
    }

    let owned = list.slice().iter().all(is_utility_subject);

    Some(Self { list, owned })
  }
}

/// How many components `selectors` hold with each `&` written out as `parent` components.
fn expanded_components(selectors: &[Selector<SelectorImpl>], parent: usize) -> usize {
  selectors
    .iter()
    .flat_map(Selector::iter_raw_match_order)
    .map(|component| match component {
      Component::ParentSelector => parent,
      Component::Is(list) | Component::Where(list) | Component::Negation(list) => {
        expanded_components(list.slice(), parent)
      }
      Component::NthOf(nth) => expanded_components(nth.selectors(), parent),
      Component::Has(relative) => relative
        .iter()
        .map(|relative| expanded_components(slice::from_ref(&relative.selector), parent))
        .fold(0, usize::saturating_add),
      _ => 1,
    })
    .fold(0, usize::saturating_add)
}

/// Whether `selector`'s subject compound requires the utility's class.
fn is_utility_subject(selector: &Selector<SelectorImpl>) -> bool {
  selector.iter().any(|component| match component {
    Component::NonTSPseudoClass(PseudoClass::Utility(_)) => true,
    Component::Is(list) | Component::Where(list) => list.slice().iter().all(is_utility_subject),
    _ => false,
  })
}
