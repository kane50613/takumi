//! A utility compiled as Tailwind compiles it: one rule of the `tw` layer, which the cascade
//! orders among the others as Tailwind's [`compileCandidates`](https://github.com/tailwindlabs/tailwindcss/blob/main/packages/tailwindcss/src/compile.ts)
//! sorts them.

use crate::sort_key::sort_by_key;
use std::{
  cmp::{Ordering, Reverse},
  sync::{Arc, LazyLock},
};

use selectors::parser::{Selector, SelectorList};
use smallvec::SmallVec;
use xxhash_rust::xxh3::xxh3_64;

use super::{
  Breakpoint, BreakpointOverrides,
  builder::TailwindDeclarationBuilder,
  property_order::{property_index, property_indices},
  utility,
  variant::{VariantOrder, Variants},
};
use crate::{
  style::{
    ContentItem, ContentValue, LonghandId, PropertyMask, StyleDeclaration, StyleDeclarationBlock,
    rules::{
      media_query::{ContainerQuery, MediaQueryList},
      selector::{PseudoElement, SelectorImpl},
    },
  },
  viewport::Viewport,
};

/// Tailwind's sort key for a utility.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct TwOrder {
  variants: VariantOrder,
  /// The properties' indices, ascending, and then `u16::MAX`, so a list that runs out sorts after
  /// a longer one sharing its start, as Tailwind reads a missing index as infinite.
  properties: SmallVec<[u16; 4]>,
  count: Reverse<usize>,
  name: NaturalName,
}

impl TwOrder {
  /// The key of the utility `name` writing `declarations`, its properties read as Tailwind's
  /// [`getPropertySort`](https://github.com/tailwindlabs/tailwindcss/blob/main/packages/tailwindcss/src/compile.ts)
  /// reads them: a `--tw-sort` of `sort` naming a known property stands for every declaration.
  fn new<'d>(
    name: &str,
    declarations: impl ExactSizeIterator<Item = &'d StyleDeclaration>,
    sort: Option<&str>,
    variants: VariantOrder,
  ) -> Self {
    let mut properties = SmallVec::<[u16; 4]>::new();
    let count = declarations.len() + usize::from(sort.is_some());

    if let Some(index) = sort.and_then(property_index) {
      properties.push(index);
    } else {
      let mut longhands = PropertyMask::default();

      for declaration in declarations {
        match declaration {
          StyleDeclaration::CustomProperty(property, _) => {
            properties.extend(property_index(property));
          }
          _ => longhands.union(&declaration.affected_longhands()),
        }
      }

      properties.extend(property_indices(longhands));
    }

    sort_by_key(&mut properties, |&property| property);
    properties.dedup();
    properties.push(u16::MAX);

    Self {
      variants,
      properties,
      count: Reverse(count),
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
  /// The container queries `@` variants ask of the element's containers.
  pub(crate) container: Vec<ContainerQuery>,
  /// The media queries the late variants require of the viewport.
  pub(crate) media: Vec<MediaQueryList>,
  /// Tailwind's selector for the utility.
  pub(crate) selector: TwSelector,
  /// The pseudo-element the rule styles on each element its selector matches.
  pub(crate) pseudo_element: Option<PseudoElement>,
  pub(crate) order: TwOrder,
  /// A digest of the utility's token, which names the rule among the ones a box matched.
  pub(crate) id: u64,
}

impl TwRule {
  /// Whether the rule gives its pseudo-element `content`, without which the pseudo-element
  /// generates no box.
  pub(crate) fn sets_pseudo_content(&self) -> bool {
    self.pseudo_element.is_some() && self.declarations.sets(LonghandId::Content)
  }

  /// What Tailwind's [preflight](https://github.com/tailwindlabs/tailwindcss/blob/main/packages/tailwindcss/preflight.css)
  /// sets under a utility that gives every side a border style, `border: 0`, so that only a side
  /// with a width draws.
  pub(crate) fn preflight(&self) -> Option<&'static Arc<Self>> {
    static NO_BORDER: LazyLock<Option<Arc<TwRule>>> =
      LazyLock::new(|| TwRule::parse("border-0").map(Arc::new));

    let sets_style_only = self.declarations.sets(LonghandId::BorderTopStyle)
      && !self.declarations.sets(LonghandId::BorderTopWidth);

    NO_BORDER.as_ref().filter(|_| sets_style_only)
  }

  /// The rule a class compiles to: its variants, then the utility, `!` marking it important at
  /// either end, as Tailwind's `parseCandidate` reads one.
  pub(super) fn parse(source: &str) -> Option<Self> {
    let (mut variants, token) = Variants::parse(source)?;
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

    let variant_declarations = builder.declarations.len();

    utility::emit(token, &mut builder)?;

    if builder.between_children {
      variants.push_between_children()?;
    }

    let sort = builder.sort;

    Self::new(
      source,
      builder.finish(),
      variant_declarations,
      sort,
      important,
      variants,
    )
  }

  /// The rule `token` compiles to, its utility's declarations following the first
  /// `variant_declarations` and sorting as `sort`, or `None` when its variants form no selector.
  fn new(
    token: &str,
    declarations: StyleDeclarationBlock,
    variant_declarations: usize,
    sort: Option<&str>,
    important: bool,
    variants: Variants,
  ) -> Option<Self> {
    let id = xxh3_64(token.as_bytes());

    Some(Self {
      selector: variants.selector(id)?,
      order: TwOrder::new(
        token,
        declarations.iter().skip(variant_declarations),
        sort,
        variants.order(),
      ),
      declarations,
      important,
      breakpoint: variants.breakpoint,
      container: variants
        .container
        .into_iter()
        .map(|container| container.query)
        .collect(),
      media: variants.media,
      pseudo_element: variants.pseudo_element,
      id,
    })
  }

  /// The specificity of Tailwind's selector for the rule, given the one of a nested selector list
  /// that `matched`.
  pub(crate) fn specificity(&self, matched: Option<&Selector<SelectorImpl>>) -> u32 {
    const CLASS_SPECIFICITY: u32 = 1 << 10;

    let selector = match (&self.selector, matched) {
      (_, Some(matched)) => matched.specificity(),
      (TwSelector::Class(condition), None) => {
        CLASS_SPECIFICITY + condition.as_ref().map_or(0, Selector::specificity)
      }
      (TwSelector::Nested { .. }, None) => CLASS_SPECIFICITY,
    };

    selector + u32::from(self.pseudo_element.is_some())
  }

  /// Whether the rule's breakpoint and media queries, if any, admit the viewport.
  pub(crate) fn is_active(&self, viewport: Viewport, breakpoints: &BreakpointOverrides) -> bool {
    self
      .breakpoint
      .iter()
      .all(|breakpoint| breakpoint.matches(viewport, breakpoints))
      && self.media.iter().all(|media| media.matches(viewport))
  }
}

/// Tailwind's selector for a utility.
#[derive(Debug, PartialEq)]
pub(crate) enum TwSelector {
  /// The utility's class, with the pseudo-classes its variants require of the element.
  Class(Option<Selector<SelectorImpl>>),
  /// The nesting variants wrapped around the class, `owned` when every selector's subject is the
  /// class, so only the rule's owner can match.
  Nested {
    list: SelectorList<SelectorImpl>,
    owned: bool,
  },
}
