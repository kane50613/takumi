//! Tailwind's variants, such as `md:`, `first:`, and `before:`: the conditions a utility applies
//! under, and where they sort it.

use std::{borrow::Cow, cmp::Ordering, collections::HashMap, sync::Arc};

use cssparser::Parser;
use selectors::parser::{ParseRelative, SelectorList};

use super::{decode_arbitrary_value, extract_arbitrary_value, is_ident};
use crate::{
  style::{
    FromCssStr, Length, ToCss,
    media_query::{ContainerQuery, MediaQueryList},
    selector::{PseudoElement, SelectorImpl, TakumiSelectorParser},
    supports::parse_supports_condition,
  },
  viewport::Viewport,
};

/// The widths a stylesheet's theme variables give Tailwind's width variants, by token.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct ThemeWidths {
  /// From `--breakpoint-*`, which `md:`, `min-*`, and `max-*` read.
  pub(crate) breakpoints: HashMap<String, ThemeWidth>,
  /// From `--container-*`, which `@md:`, `@min-*`, and `@max-*` read.
  pub(crate) containers: HashMap<String, ThemeWidth>,
}

/// A theme variable's width, with the text Tailwind's `compareBreakpoints` reads.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ThemeWidth {
  pub(crate) length: Length,
  pub(crate) text: Box<str>,
}

impl ThemeWidth {
  /// The width `value` writes, or `None` when it is not a length.
  pub(crate) fn parse(value: &str) -> Option<Self> {
    let text = value.trim();

    Some(Self {
      length: Length::from_css_str(text).ok()?,
      text: text.into(),
    })
  }
}

/// A breakpoint variant, `md:`, `min-md:`, or `max-[600px]:`, which applies from a viewport width
/// on, or below one.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Breakpoint {
  /// The arbitrary or built-in width; `None` for a token only a `--breakpoint-*` variable defines.
  pub width: Option<Length>,
  /// The variant token, which a `--breakpoint-<token>` variable re-sizes.
  pub token: Arc<str>,
  /// Whether the variant applies below its width, as `max-*` does.
  below: bool,
}

impl Breakpoint {
  /// Parse a breakpoint from a token, `max-` and `min-` prefixed or not.
  pub fn parse(token: &str) -> Option<Self> {
    match token.strip_prefix("max-") {
      Some(value) => Self::with_width(value, true),
      None => Self::with_width(token.strip_prefix("min-").unwrap_or(token), false),
    }
  }

  fn with_width(value: &str, below: bool) -> Option<Self> {
    if let Some(arbitrary) = extract_arbitrary_value(value) {
      let width = Length::from_css_str(&arbitrary).ok().filter(|width| {
        matches!(
          width,
          Length::Rem(_) | Length::Em(_) | Length::Px(_) | Length::Vw(_)
        )
      })?;

      return Some(Breakpoint {
        width: Some(width),
        token: value.into(),
        below,
      });
    }

    let width = match value {
      "sm" => Some(Length::Rem(40.0)),
      "md" => Some(Length::Rem(48.0)),
      "lg" => Some(Length::Rem(64.0)),
      "xl" => Some(Length::Rem(80.0)),
      "2xl" => Some(Length::Rem(96.0)),
      _ => None,
    };

    if width.is_none() && !is_ident(value) {
      return None;
    }

    Some(Breakpoint {
      width,
      token: value.into(),
      below,
    })
  }

  /// The width the theme gives the breakpoint's token, if it gives one.
  fn theme_width<'t>(&self, theme: &'t ThemeWidths) -> Option<&'t ThemeWidth> {
    theme.breakpoints.get(&*self.token)
  }

  /// Check if the breakpoint matches the viewport width.
  pub fn matches(&self, viewport: Viewport, theme: &ThemeWidths) -> bool {
    let Some(viewport_width) = viewport.size.width else {
      return false;
    };
    let Some(width) = self
      .theme_width(theme)
      .map(|width| width.length)
      .or(self.width)
    else {
      return false;
    };

    let breakpoint_width = match width {
      Length::Rem(value) | Length::Em(value) => viewport.to_device(value * viewport.font_size),
      Length::Px(value) => viewport.to_device(value),
      Length::Vw(value) => (value / 100.0) * viewport_width as f32,
      _ => return false,
    };

    if self.below {
      return (viewport_width as f32) < breakpoint_width;
    }

    viewport_width as f32 >= breakpoint_width
  }

  /// The width Tailwind's `compareBreakpoints` sorts the breakpoint by: an arbitrary one's text,
  /// or the width the theme, else Tailwind's default theme, gives its token.
  fn width_order(&self, theme: &ThemeWidths) -> WidthOrder {
    let value = match extract_arbitrary_value(&self.token) {
      Some(arbitrary) => Some(arbitrary.into()),
      None => match self.theme_width(theme) {
        Some(width) => Some(width.text.clone()),
        None => self.width.map(|width| width.to_css_string().into()),
      },
    };

    WidthOrder {
      ascending: !self.below,
      value,
    }
  }
}

/// A container query variant, which applies while its query holds of the element's containers.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ContainerVariant {
  /// `@md:` or `@max-[400px]/sidebar:`, which asks the nearest inline-size container, or the one
  /// it names, for a width.
  Width {
    /// The container the `/name` modifier names, empty for the nearest.
    name: Box<str>,
    /// Whether the variant applies from its width on, rather than below it as `@max-*` does.
    at_least: bool,
    width: ContainerWidth,
  },
  /// An arbitrary `[@container(…)]` variant's query.
  Query(ContainerQuery),
}

/// A container variant's width: an arbitrary one, or a token a `--container-*` variable sizes.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ContainerWidth {
  Arbitrary(Box<str>),
  Named(Box<str>),
}

/// Where a breakpoint or container variant sorts among its group, as Tailwind's
/// `compareBreakpointVariants` compares them: one without a width first in an ascending group and
/// last in a descending one, then by width.
#[derive(Debug, Clone)]
struct WidthOrder {
  ascending: bool,
  value: Option<Box<str>>,
}

impl Ord for WidthOrder {
  fn cmp(&self, other: &Self) -> Ordering {
    let missing = if self.ascending {
      Ordering::Less
    } else {
      Ordering::Greater
    };

    match (&self.value, &other.value) {
      (None, None) => Ordering::Equal,
      (None, Some(_)) => missing,
      (Some(_), None) => missing.reverse(),
      (Some(a), Some(z)) => compare_breakpoints(a, z, self.ascending),
    }
  }
}

impl PartialOrd for WidthOrder {
  fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
    Some(self.cmp(other))
  }
}

impl PartialEq for WidthOrder {
  fn eq(&self, other: &Self) -> bool {
    self.cmp(other) == Ordering::Equal
  }
}

impl Eq for WidthOrder {}

/// Tailwind's `compareBreakpoints`: by unit, or by function name for a CSS function, then by the
/// number the width starts with, then by text when no number decides.
fn compare_breakpoints(a: &str, z: &str, ascending: bool) -> Ordering {
  if a == z {
    return Ordering::Equal;
  }

  let bucket = |width: &str| match width.find('(') {
    Some(function) => width[..function].to_owned(),
    None => width
      .chars()
      .filter(|character| !character.is_ascii_digit() && *character != '.')
      .collect(),
  };

  bucket(a)
    .cmp(&bucket(z))
    .then_with(|| match leading_number(a).partial_cmp(&leading_number(z)) {
      Some(order) if ascending => order,
      Some(order) => order.reverse(),
      None => js_cmp(a, z),
    })
}

/// JavaScript's `parseFloat`: the number `text` starts with, `NaN` without one.
fn leading_number(text: &str) -> f64 {
  let bytes = text.as_bytes();
  let digits = |from: usize| {
    bytes[from..]
      .iter()
      .take_while(|byte| byte.is_ascii_digit())
      .count()
  };
  let mut end = usize::from(matches!(bytes.first(), Some(b'-' | b'+')));
  let integer = digits(end);
  end += integer;

  let mut fraction = 0;
  if bytes.get(end) == Some(&b'.') {
    fraction = digits(end + 1);
    if integer > 0 || fraction > 0 {
      end += 1 + fraction;
    }
  }

  if integer == 0 && fraction == 0 {
    return f64::NAN;
  }

  if matches!(bytes.get(end), Some(b'e' | b'E')) {
    let sign = usize::from(matches!(bytes.get(end + 1), Some(b'-' | b'+')));
    let exponent = digits(end + 1 + sign);
    if exponent > 0 {
      end += 1 + sign + exponent;
    }
  }

  text[..end].parse().unwrap_or(f64::NAN)
}

/// JavaScript's string order, by UTF-16 code unit.
fn js_cmp(a: &str, z: &str) -> Ordering {
  a.encode_utf16().cmp(z.encode_utf16())
}

impl ContainerVariant {
  /// The container variant `token` names, `@` then an optional `min-` or `max-`, a width, and an
  /// optional `/name`.
  fn parse(token: &str) -> Option<Self> {
    let rest = token.strip_prefix('@')?;
    let (rest, name) = match split_top_level(rest, b'/') {
      Some((_, name)) if split_top_level(name, b'/').is_some() => return None,
      Some(split) => split,
      None => (rest, ""),
    };
    let (at_least, value) = match rest.strip_prefix("max-") {
      Some(value) => (false, value),
      None => (true, rest.strip_prefix("min-").unwrap_or(rest)),
    };
    let width = match extract_arbitrary_value(value) {
      Some(arbitrary) if arbitrary.contains("var(") => return None,
      Some(arbitrary) => ContainerWidth::Arbitrary(arbitrary.into()),
      None if is_ident(value) => ContainerWidth::Named(value.into()),
      None => return None,
    };
    let arbitrary = matches!(width, ContainerWidth::Arbitrary(_));
    let variant = Self::Width {
      name: name.into(),
      at_least,
      width,
    };

    if arbitrary {
      variant.query(&ThemeWidths::default())?;
    }

    Some(variant)
  }

  /// The query the variant asks of its container, or `None` when no width is known for its
  /// token.
  pub(crate) fn query(&self, theme: &ThemeWidths) -> Option<ContainerQuery> {
    match self {
      Self::Width {
        name,
        at_least,
        width,
      } => {
        let operator = if *at_least { ">=" } else { "<" };
        let text = format!("{name} (width {operator} {})", width.value(theme)?);

        ContainerQuery::parse(&mut Parser::new(&text)).ok()
      }
      Self::Query(query) => Some(query.clone()),
    }
  }

  /// Where a width variant sorts among its group, `None` for an arbitrary query, which sorts by
  /// its text.
  fn width_order(&self, theme: &ThemeWidths) -> Option<WidthOrder> {
    match self {
      Self::Width {
        at_least, width, ..
      } => Some(WidthOrder {
        ascending: *at_least,
        value: width.value(theme).map(Box::from),
      }),
      Self::Query(_) => None,
    }
  }
}

impl ContainerWidth {
  /// The width a variant queries: an arbitrary one's text, or the width the theme, else
  /// Tailwind's default theme, gives its token.
  fn value<'v>(&'v self, theme: &'v ThemeWidths) -> Option<Cow<'v, str>> {
    match self {
      Self::Arbitrary(text) => Some(Cow::Borrowed(text)),
      Self::Named(token) => match theme.containers.get(&**token) {
        Some(width) => Some(Cow::Borrowed(&width.text)),
        None => Some(Cow::Owned(Length::container_width(token)?.to_css_string())),
      },
    }
  }
}

/// A variant Tailwind registers after its container queries: a media query the viewport meets,
/// or a selector, which names the element as `&`.
#[derive(Debug, Clone, Copy, PartialEq)]
enum LateCondition {
  Media(&'static str),
  Selector(&'static str),
}

/// The variant roots takumi supports, in the order Tailwind's `createVariants` registers them.
/// Roots Tailwind registers as one group share one: `sm:` through `2xl:` with `min-*`, and `@*`
/// with `@min-*`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Root {
  Not,
  Before,
  After,
  First,
  Last,
  Only,
  Odd,
  Even,
  FirstOfType,
  LastOfType,
  OnlyOfType,
  Visited,
  Target,
  Empty,
  FocusWithin,
  Hover,
  Focus,
  FocusVisible,
  Active,
  Nth,
  NthLast,
  NthOfType,
  NthLastOfType,
  MotionSafe,
  MotionReduce,
  ContrastMore,
  ContrastLess,
  Max,
  Min,
  ContainerMax,
  ContainerMin,
  Portrait,
  Landscape,
  Ltr,
  Rtl,
  Dark,
  Print,
  ForcedColors,
  InvertedColors,
}

/// The variants Tailwind registers after its container queries.
const LATE: [(&str, Root, LateCondition); 8] = [
  (
    "portrait",
    Root::Portrait,
    LateCondition::Media("(orientation: portrait)"),
  ),
  (
    "landscape",
    Root::Landscape,
    LateCondition::Media("(orientation: landscape)"),
  ),
  (
    "ltr",
    Root::Ltr,
    LateCondition::Selector(r#"&:where(:dir(ltr), [dir="ltr"], [dir="ltr"] *)"#),
  ),
  (
    "rtl",
    Root::Rtl,
    LateCondition::Selector(r#"&:where(:dir(rtl), [dir="rtl"], [dir="rtl"] *)"#),
  ),
  (
    "dark",
    Root::Dark,
    LateCondition::Media("(prefers-color-scheme: dark)"),
  ),
  ("print", Root::Print, LateCondition::Media("print")),
  (
    "forced-colors",
    Root::ForcedColors,
    LateCondition::Media("(forced-colors: active)"),
  ),
  (
    "inverted-colors",
    Root::InvertedColors,
    LateCondition::Media("(inverted-colors: inverted)"),
  ),
];

/// The preference variants, which Tailwind registers ahead of its breakpoints.
const PREFERENCES: [(&str, Root, &str); 4] = [
  (
    "motion-safe",
    Root::MotionSafe,
    "(prefers-reduced-motion: no-preference)",
  ),
  (
    "motion-reduce",
    Root::MotionReduce,
    "(prefers-reduced-motion: reduce)",
  ),
  (
    "contrast-more",
    Root::ContrastMore,
    "(prefers-contrast: more)",
  ),
  (
    "contrast-less",
    Root::ContrastLess,
    "(prefers-contrast: less)",
  ),
];

/// The structural variants with no value, each with the selector it compiles to.
const STRUCTURAL: [(&str, Root, &str); 9] = [
  ("first", Root::First, "&:first-child"),
  ("last", Root::Last, "&:last-child"),
  ("only", Root::Only, "&:only-child"),
  ("odd", Root::Odd, "&:nth-child(odd)"),
  ("even", Root::Even, "&:nth-child(even)"),
  ("first-of-type", Root::FirstOfType, "&:first-of-type"),
  ("last-of-type", Root::LastOfType, "&:last-of-type"),
  ("only-of-type", Root::OnlyOfType, "&:only-of-type"),
  ("empty", Root::Empty, "&:empty"),
];

/// The structural variants with a value, each with the pseudo-class function it compiles to,
/// the longest prefix first.
const FUNCTIONAL: [(&str, Root, &str); 4] = [
  ("nth-last-of-type-", Root::NthLastOfType, "nth-last-of-type"),
  ("nth-of-type-", Root::NthOfType, "nth-of-type"),
  ("nth-last-", Root::NthLast, "nth-last-child"),
  ("nth-", Root::Nth, "nth-child"),
];

/// The states of an element no static render is in, whose `not-` variants always apply.
const UNREACHED_STATES: [(&str, Root); 7] = [
  ("focus-within", Root::FocusWithin),
  ("hover", Root::Hover),
  ("focus", Root::Focus),
  ("focus-visible", Root::FocusVisible),
  ("active", Root::Active),
  ("visited", Root::Visited),
  ("target", Root::Target),
];

/// A variant as Tailwind's `Variants.compare` orders it: an arbitrary one after every registered
/// one, by its selector, and a registered one by its root, then by what tells apart the variants
/// of one root.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum VariantKey {
  Registered(Root, Detail),
  Arbitrary(JsString),
}

/// What tells apart the variants of one root.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Detail {
  /// A static variant, the only one of its root.
  Static,
  /// The variant `not-*` negates.
  Not(Box<VariantKey>),
  /// A functional variant's value: a named one before an arbitrary one, then by text.
  Value { arbitrary: bool, text: JsString },
  /// A breakpoint or container variant's width.
  Width(WidthOrder),
}

/// Text ordered as JavaScript compares strings, by UTF-16 code unit.
#[derive(Debug, Clone, PartialEq, Eq)]
struct JsString(Box<str>);

impl Ord for JsString {
  fn cmp(&self, other: &Self) -> Ordering {
    js_cmp(&self.0, &other.0)
  }
}

impl PartialOrd for JsString {
  fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
    Some(self.cmp(other))
  }
}

impl VariantKey {
  fn fixed(root: Root) -> Self {
    Self::Registered(root, Detail::Static)
  }

  fn arbitrary(selector: &str) -> Self {
    Self::Arbitrary(JsString(selector.into()))
  }

  /// A breakpoint or container variant's key, in the `max-*` group or the ascending one.
  fn width(descending: Root, ascending: Root, order: WidthOrder) -> Self {
    let root = if order.ascending {
      ascending
    } else {
      descending
    };

    Self::Registered(root, Detail::Width(order))
  }
}

/// One variant of a utility, as Tailwind's `parseVariant` reads it.
#[derive(Debug, Clone, PartialEq)]
enum Variant {
  Breakpoint(Breakpoint),
  Container(ContainerVariant),
  Late {
    condition: LateCondition,
    root: Root,
  },
  /// A preference media query, `motion-safe:` or `contrast-more:`.
  Preference {
    query: &'static str,
    root: Root,
  },
  /// A structural variant's selector, such as `&:first-child` for `first:`.
  Structural {
    selector: String,
    key: VariantKey,
  },
  /// An arbitrary variant's selector, `&:nth-child(4)` for `[&:nth-child(4)]` and `& p` for
  /// `[&_p]`.
  Arbitrary(String),
  /// An arbitrary at-rule variant, such as `[@media(print)]`: its text and what it asks.
  AtRule {
    text: String,
    condition: AtRuleCondition,
  },
  PseudoElement(PseudoElement),
}

/// What an arbitrary at-rule variant asks.
#[derive(Debug, Clone, PartialEq)]
enum AtRuleCondition {
  Media(MediaQueryList),
  Container(ContainerQuery),
  /// An `@supports` condition that holds, which asks nothing more.
  Supports,
}

impl Variant {
  /// The variant `token` names, or `None` for one takumi does not support.
  pub(super) fn parse(token: &str) -> Option<Self> {
    match token {
      "before" => return Some(Self::PseudoElement(PseudoElement::Before)),
      "after" => return Some(Self::PseudoElement(PseudoElement::After)),
      _ => {}
    }

    if let Some(&(_, root, condition)) = LATE.iter().find(|(name, ..)| *name == token) {
      return Some(Self::Late { condition, root });
    }

    if let Some(&(_, root, query)) = PREFERENCES.iter().find(|(name, ..)| *name == token) {
      return Some(Self::Preference { query, root });
    }

    if token.starts_with('@') {
      return ContainerVariant::parse(token).map(Self::Container);
    }

    if let Some(rule) = token
      .strip_prefix("[@")
      .and_then(|rule| rule.strip_suffix(']'))
    {
      return Self::at_rule(rule);
    }

    if let Some(selector) = arbitrary_selector(token) {
      return Some(Self::Arbitrary(selector));
    }

    if let Some((selector, key)) = structural(token) {
      return Some(Self::Structural { selector, key });
    }

    Breakpoint::parse(token).map(Self::Breakpoint)
  }

  /// The arbitrary at-rule variant `@rule` writes, split into a name and its parameters as
  /// Tailwind's `parseAtRule` splits it, or `None` for one with a selector, an at-rule takumi does
  /// not evaluate, or an `@supports` condition that fails, which never applies.
  fn at_rule(rule: &str) -> Option<Self> {
    if rule.contains('&') {
      return None;
    }

    let text = format!("@{}", decode_arbitrary_value(rule));
    let split = text
      .char_indices()
      .skip("@page".len())
      .find(|&(_, character)| matches!(character, ' ' | '\t' | '('))
      .map_or(text.len(), |(index, _)| index);
    let condition = {
      let (name, params) = (text[..split].trim(), text[split..].trim());
      let mut params = Parser::new(params);
      let condition = if name.eq_ignore_ascii_case("@media") {
        AtRuleCondition::Media(MediaQueryList::parse(&mut params).ok()?)
      } else if name.eq_ignore_ascii_case("@container") {
        AtRuleCondition::Container(ContainerQuery::parse(&mut params).ok()?)
      } else if name.eq_ignore_ascii_case("@supports") {
        parse_supports_condition(&mut params)
          .ok()?
          .then_some(AtRuleCondition::Supports)?
      } else {
        return None;
      };

      params.expect_exhausted().ok()?;
      condition
    };

    Some(Self::AtRule { text, condition })
  }

  /// Where the variant sorts among the others, or `None` for a breakpoint or container variant,
  /// whose width a theme decides.
  fn key(&self) -> Option<VariantKey> {
    match self {
      Self::Breakpoint(_) | Self::Container(_) => None,
      Self::Late { root, .. } | Self::Preference { root, .. } => Some(VariantKey::fixed(*root)),
      Self::Structural { key, .. } => Some(key.clone()),
      Self::Arbitrary(selector) | Self::AtRule { text: selector, .. } => {
        Some(VariantKey::arbitrary(selector))
      }
      Self::PseudoElement(PseudoElement::Before) => Some(VariantKey::fixed(Root::Before)),
      Self::PseudoElement(_) => Some(VariantKey::fixed(Root::After)),
    }
  }
}

/// The variants of one utility: its breakpoints, at most one pseudo-element, and the selectors
/// Tailwind nests the utility's rule in.
#[derive(Debug, Default)]
pub(super) struct Variants {
  /// The breakpoints, every one of which must hold.
  pub(super) breakpoint: Vec<Breakpoint>,
  /// The container queries `@` variants ask, every one of which must hold.
  pub(super) container: Vec<ContainerVariant>,
  /// The media queries the late and preference variants require of the viewport.
  pub(super) media: Vec<MediaQueryList>,
  pub(super) pseudo_element: Option<PseudoElement>,
  /// Each variant's selector, which names the element its rule matches as `&`, in the order the
  /// variants were written.
  pub(super) selectors: Vec<SelectorList<SelectorImpl>>,
  /// The keys of the variants other than the breakpoints and containers.
  pub(super) keys: VariantKeys,
}

impl Variants {
  /// The variants a token opens with and the utility after them, or `None` when a variant is
  /// unknown or repeats a pseudo-element.
  pub(super) fn parse(mut token: &str) -> Option<(Self, &str)> {
    let mut variants = Self::default();

    while let Some((variant, rest)) = split_variant(token) {
      variants.push(Variant::parse(variant)?)?;
      token = rest;
    }

    Some((variants, token))
  }

  /// Adds `variant`, or `None` for a second pseudo-element or a selector that cannot nest.
  fn push(&mut self, variant: Variant) -> Option<()> {
    self.keys.0.extend(variant.key());

    match variant {
      Variant::Breakpoint(breakpoint) => self.breakpoint.push(breakpoint),
      Variant::Container(container) => self.container.push(container),
      Variant::Late { condition, .. } => match condition {
        LateCondition::Media(query) => self
          .media
          .push(MediaQueryList::parse(&mut Parser::new(query)).ok()?),
        LateCondition::Selector(selector) => self.push_selector(selector)?,
      },
      Variant::Preference { query, .. } => self
        .media
        .push(MediaQueryList::parse(&mut Parser::new(query)).ok()?),
      Variant::Structural { selector, .. } | Variant::Arbitrary(selector) => {
        self.push_selector(&selector)?;
      }
      Variant::AtRule { condition, .. } => match condition {
        AtRuleCondition::Media(query) => self.media.push(query),
        AtRuleCondition::Container(query) => self.container.push(ContainerVariant::Query(query)),
        AtRuleCondition::Supports => {}
      },
      Variant::PseudoElement(pseudo_element) => {
        if self.pseudo_element.replace(pseudo_element).is_some() {
          return None;
        }
      }
    }

    Some(())
  }

  /// Nests `selector`, a CSS nesting rule's selector, inside the variants before it, or `None`
  /// when it does not parse or follows a pseudo-element, which `&` cannot stand for.
  fn push_selector(&mut self, selector: &str) -> Option<()> {
    if self.pseudo_element.is_some() {
      return None;
    }

    self.selectors.push(
      SelectorList::parse(
        &TakumiSelectorParser::default(),
        &mut Parser::new(selector),
        ParseRelative::ForNesting,
      )
      .ok()?,
    );
    Some(())
  }
}

/// The keys of a utility's variants other than its breakpoints and containers.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct VariantKeys(Vec<VariantKey>);

/// Tailwind's variant order for one utility. Its variant bit set gives each group of equal
/// variants one bit, by their place in `Variants.compare`, so comparing two sets compares their
/// greatest variants first.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct VariantOrder(Vec<VariantKey>);

impl VariantOrder {
  /// The order of a utility's variants: `keys` and the keys of its breakpoints and containers,
  /// their widths read from `theme`, the greatest first and each once.
  pub(crate) fn new(
    keys: &VariantKeys,
    breakpoints: &[Breakpoint],
    containers: &[ContainerVariant],
    theme: &ThemeWidths,
  ) -> Self {
    let widths = breakpoints
      .iter()
      .map(|breakpoint| VariantKey::width(Root::Max, Root::Min, breakpoint.width_order(theme)))
      .chain(containers.iter().filter_map(|container| {
        let order = container.width_order(theme)?;

        Some(VariantKey::width(
          Root::ContainerMax,
          Root::ContainerMin,
          order,
        ))
      }));
    let mut keys: Vec<VariantKey> = keys.0.iter().cloned().chain(widths).collect();

    keys.sort_unstable_by(|left, right| right.cmp(left));
    keys.dedup();
    Self(keys)
  }
}

/// The selector a structural variant compiles to and where it sorts, or `None` for any other
/// variant.
fn structural(variant: &str) -> Option<(String, VariantKey)> {
  if let Some(&(_, root, selector)) = STRUCTURAL.iter().find(|(name, ..)| *name == variant) {
    return Some((selector.to_owned(), VariantKey::fixed(root)));
  }

  if let Some(negated) = variant.strip_prefix("not-") {
    let (selector, key) = match UNREACHED_STATES.iter().find(|(name, _)| *name == negated) {
      Some(&(name, root)) => (format!("&:{name}"), VariantKey::fixed(root)),
      None => structural(negated)?,
    };

    return Some((
      negate_selector(&selector)?,
      VariantKey::Registered(Root::Not, Detail::Not(Box::new(key))),
    ));
  }

  if let Some(selector) = arbitrary_selector(variant) {
    let key = VariantKey::arbitrary(&selector);

    return Some((selector, key));
  }

  for &(prefix, root, function) in &FUNCTIONAL {
    let Some(argument) = variant.strip_prefix(prefix) else {
      continue;
    };
    let (argument, arbitrary) = match extract_arbitrary_value(argument) {
      Some(decoded) => (decoded.into_owned(), true),
      None => (
        argument
          .parse::<u32>()
          .ok()
          .filter(|number| number.to_string() == argument)?
          .to_string(),
        false,
      ),
    };
    let selector = format!("&:{function}({argument})");
    let text = JsString(argument.into());

    return Some((
      selector,
      VariantKey::Registered(root, Detail::Value { arbitrary, text }),
    ));
  }

  None
}

/// The selector of an arbitrary variant, such as `&:nth-child(3)` for `[&:nth-child(3)]` and
/// `&:is(p)` for `[p]`, as Tailwind's `parseVariant` reads it, or `None` for an at-rule, which
/// [`Variant::at_rule`] reads, or a relative selector, which Tailwind takes only inside a compound
/// variant such as `has-`.
fn arbitrary_selector(variant: &str) -> Option<String> {
  let selector = decode_arbitrary_value(variant.strip_prefix('[')?.strip_suffix(']')?);

  if selector.trim().is_empty() || selector.starts_with(['>', '+', '~', '@']) {
    return None;
  }

  if selector.contains('&') {
    return Some(selector.into_owned());
  }

  Some(format!("&:is({selector})"))
}

/// Tailwind's `negateSelector`: the selector `not-` makes of the one it negates, or `None` for one
/// with a pseudo-element.
fn negate_selector(selector: &str) -> Option<String> {
  if selector.contains("::") {
    return None;
  }

  Some(format!("&:not({})", selector.replace('&', "*")))
}

/// Splits a token at the first top-level variant `:`.
fn split_variant(token: &str) -> Option<(&str, &str)> {
  split_top_level(token, b':')
}

/// Splits `token` at the first top-level `separator`, mirroring Tailwind's `segment`: one nested
/// in brackets, quotes, or escaped by `\` is not a separator, so `url('https://…')` stays intact.
fn split_top_level(token: &str, separator: u8) -> Option<(&str, &str)> {
  let bytes = token.as_bytes();
  let mut stack: Vec<u8> = Vec::new();
  let mut index = 0;
  while index < bytes.len() {
    match bytes[index] {
      b'\\' => index += 1, // skip the escaped character
      quote @ (b'\'' | b'"') => {
        index += 1;
        while index < bytes.len() && bytes[index] != quote {
          index += if bytes[index] == b'\\' { 2 } else { 1 };
        }
      }
      b'(' => stack.push(b')'),
      b'[' => stack.push(b']'),
      b'{' => stack.push(b'}'),
      closing @ (b')' | b']' | b'}') => {
        if stack.last() == Some(&closing) {
          stack.pop();
        }
      }
      byte if byte == separator && stack.is_empty() => {
        return Some((&token[..index], &token[index + 1..]));
      }
      _ => {}
    }
    index += 1;
  }
  None
}

#[cfg(test)]
mod tests {
  use std::{cmp::Ordering, collections::HashMap};

  use super::{
    Breakpoint, ThemeWidth, ThemeWidths, Variant, VariantOrder, Variants, compare_breakpoints,
    split_variant, structural,
  };
  use crate::{style::selector::PseudoElement, viewport::Viewport};

  #[test]
  fn theme_widths_compare_by_their_exponent_form_number() {
    assert_eq!(
      compare_breakpoints("9e1rem", "1e2rem", true),
      Ordering::Less
    );
  }

  /// Tailwind's selector for each variant, with `&` for the element its rule matches.
  #[test]
  fn structural_variants_compile_to_tailwind_selectors() {
    for (variant, expected) in [
      ("first", Some("&:first-child")),
      ("odd", Some("&:nth-child(odd)")),
      ("nth-3", Some("&:nth-child(3)")),
      ("nth-last-of-type-2", Some("&:nth-last-of-type(2)")),
      ("nth-[2n_+_1]", Some("&:nth-child(2n + 1)")),
      ("not-first", Some("&:not(*:first-child)")),
      ("not-hover", Some("&:not(*:hover)")),
      ("not-focus-within", Some("&:not(*:focus-within)")),
      ("not-enabled", None),
      ("[&:nth-child(4)]", Some("&:nth-child(4)")),
      ("[&.active]", Some("&.active")),
      ("[&[data-x]]", Some("&[data-x]")),
      ("[&_p]", Some("& p")),
      ("[.dark_&]", Some(".dark &")),
      ("[p]", Some("&:is(p)")),
      ("[>img]", None),
      ("[_]", None),
      ("not-[&_p]", Some("&:not(* p)")),
      ("not-[p]", Some("&:not(*:is(p))")),
      ("not-[&::before]", None),
      ("not-[>img]", None),
      (
        "[&:is([data-state=foo\\_bar])]",
        Some("&:is([data-state=foo_bar])"),
      ),
      ("nth-x", None),
      ("nth-007", None),
      ("nth-last-of-type-01", None),
      ("hover", None),
      ("md", None),
    ] {
      assert_eq!(
        structural(variant).map(|(selector, _)| selector).as_deref(),
        expected,
        "{variant}"
      );
    }
  }

  /// Tailwind compiles an arbitrary at-rule variant to that at-rule around the utility.
  #[test]
  fn arbitrary_at_rules_parse_by_name() {
    for (token, parses) in [
      ("[@media(print)]", true),
      ("[@media_(min-width:_900px)]", true),
      ("[@MEDIA(print)]", true),
      ("[@container(width>=300px)]", true),
      ("[@container_sidebar_(width>=300px)]", true),
      ("[@supports(display:grid)]", true),
      ("[@supports(display:no-such-value)]", false),
      ("[@supports_not_(display:no-such-value)]", true),
      (
        "[@supports_(display:no-such-value)_or_(display:grid)]",
        true,
      ),
      ("[@supports_selector(p)]", true),
      ("[@supports_selector(p,_a)]", false),
      ("[@supports_not_selector(>_p)]", true),
      ("[@supports(display:grid_!important)]", true),
      ("[@supports_not_(display:grid_!important)]", false),
      ("[@supports_selector(:is(p,_>_p))]", false),
      ("[@supports_not_selector(:is(p,_>_p))]", true),
      ("[@media(print){&:hover}]", false),
      ("[@scope(.card)]", false),
      ("[@starting-style]", false),
    ] {
      assert_eq!(Variant::parse(token).is_some(), parses, "{token}");
    }
  }

  #[test]
  fn variant_names_and_theme_keys_are_case_sensitive() {
    assert_eq!(
      Breakpoint::parse("SM").map(|breakpoint| breakpoint.width),
      Some(None)
    );
    let theme = ThemeWidths::default();
    let unsized_container = |token: &str| match Variant::parse(token) {
      Some(Variant::Container(container)) => container.query(&theme).is_none(),
      _ => false,
    };

    assert!(unsized_container("@MD"));
    assert!(unsized_container("@max-LG"));
  }

  /// `&` cannot stand for a pseudo-element, so no selector variant follows one.
  #[test]
  fn a_selector_cannot_follow_a_pseudo_element() {
    assert!(Variants::parse("first:before:flex").is_some());
    assert!(Variants::parse("before:first:flex").is_none());
    assert!(Variants::parse("after:[&_p]:flex").is_none());
    assert!(Variants::parse("before:md:flex").is_some());
  }

  #[test]
  fn variants_parse_by_kind() {
    assert_eq!(
      Variant::parse("before"),
      Some(Variant::PseudoElement(PseudoElement::Before))
    );
    assert!(matches!(
      Variant::parse("first"),
      Some(Variant::Structural { .. })
    ));
    assert!(matches!(Variant::parse("md"), Some(Variant::Breakpoint(_))));
  }

  #[test]
  fn a_utility_takes_several_breakpoints_and_one_pseudo_element() {
    let mut variants = Variants::default();

    assert!(variants.push(Variant::parse("md").unwrap()).is_some());
    assert!(variants.push(Variant::parse("max-lg").unwrap()).is_some());

    let mut variants = Variants::default();

    assert!(variants.push(Variant::parse("before").unwrap()).is_some());
    assert!(variants.push(Variant::parse("after").unwrap()).is_none());
  }

  /// The sort key of the variants `variants` names, colon-separated, with `theme`'s widths.
  fn order_in(variants: &str, theme: &ThemeWidths) -> VariantOrder {
    let (variants, _) = Variants::parse(&format!("{variants}:flex")).unwrap();

    VariantOrder::new(
      &variants.keys,
      &variants.breakpoint,
      &variants.container,
      theme,
    )
  }

  /// The sort key of the variants `variants` names, colon-separated.
  fn order(variants: &str) -> VariantOrder {
    order_in(variants, &ThemeWidths::default())
  }

  /// Tailwind sorts a breakpoint or container variant by the width its theme gives it.
  #[test]
  fn width_variants_order_by_the_theme() {
    let theme = ThemeWidths {
      breakpoints: HashMap::from([("md".to_owned(), ThemeWidth::parse("70rem").unwrap())]),
      containers: HashMap::from([
        ("sm".to_owned(), ThemeWidth::parse("40rem").unwrap()),
        ("8xl".to_owned(), ThemeWidth::parse("10rem").unwrap()),
      ]),
    };

    assert!(order_in("lg", &theme) < order_in("md", &theme));
    assert!(order_in("max-md", &theme) < order_in("max-lg", &theme));
    assert_eq!(order_in("min-[70rem]", &theme), order_in("md", &theme));
    assert!(order_in("@lg", &theme) < order_in("@sm", &theme));
    assert!(order_in("@8xl", &theme) < order_in("@xs", &theme));
  }

  #[test]
  fn variants_order_as_tailwind_registers_them() {
    let ordered = [
      "not-first",
      "not-last",
      "not-only",
      "not-odd",
      "not-nth-3",
      "not-[&.a]",
      "before",
      "after",
      "first",
      "odd",
      "empty",
      "nth-10",
      "nth-3",
      "nth-[2n_+_1]",
      "nth-last-of-type-2",
      "motion-safe",
      "motion-reduce",
      "contrast-more",
      "contrast-less",
      "sm",
      "md",
      "@max-[100px]",
      "@max-lg",
      "@max-sm",
      "@[10em]",
      "@[400px]",
      "@sm",
      "@min-md",
      "portrait",
      "ltr",
      "rtl",
      "dark",
      "print",
      "forced-colors",
      "inverted-colors",
      "[&:nth-child(4)]",
      "[&:nth-child(5)]",
      "[&[data-x=😀]]",
      "[&[data-x=～]]",
      "[@container(width>=1px)]",
      "[@media(print)]",
      "[@supports(display:grid)]",
    ];

    for pair in ordered.windows(2) {
      assert!(order(pair[0]) < order(pair[1]), "{pair:?}");
    }
    assert_eq!(order("@md/sidebar"), order("@min-md"));
  }

  /// Tailwind gives variants that compare equal one bit, so a utility's set holds each once.
  #[test]
  fn equal_variants_share_a_place() {
    assert_eq!(order("@md:@min-md"), order("@md"));
    assert_eq!(order("@[28rem]"), order("@md"));
    assert_eq!(order("min-[48rem]"), order("md"));
    assert_eq!(order("[&.a]:[&.a]"), order("[&.a]"));
    assert!(order("first:sm") < order("md"));
    assert!(order("md:first") < order("md:last"));
  }

  #[test]
  fn breakpoints_order_max_widest_first_then_min_narrowest_first() {
    for pair in [
      "max-[600px]",
      "max-lg",
      "max-md",
      "min-[900px]",
      "min-[1000px]",
      "sm",
      "min-md",
      "lg",
    ]
    .windows(2)
    {
      assert!(order(pair[0]) < order(pair[1]), "{pair:?}");
    }
    assert_eq!(order("min-md"), order("md"));
  }

  #[test]
  fn min_and_max_never_both_match() {
    let viewport = Viewport::new((600, 400));
    let matches = |token: &str| {
      Breakpoint::parse(token)
        .unwrap()
        .matches(viewport, &Default::default())
    };

    assert!(!matches("min-[600.5px]"));
    assert!(matches("max-[600.5px]"));
  }

  #[test]
  fn test_split_variant_ignores_colons_in_arbitrary_values() {
    assert_eq!(split_variant("sm:mt-0"), Some(("sm", "mt-0")));
    assert_eq!(split_variant("sm:hover:mt-0"), Some(("sm", "hover:mt-0")));
    assert_eq!(split_variant("mt-0"), None);
    assert_eq!(
      split_variant("mask-[url('https://example.com/a.svg')]"),
      None
    );
    assert_eq!(split_variant("grid-cols-[repeat(2,minmax(0,1fr))]"), None);
    assert_eq!(split_variant("[mask:foo]"), None);
    assert_eq!(
      split_variant("md:mask-[url('https://example.com/a.svg')]"),
      Some(("md", "mask-[url('https://example.com/a.svg')]"))
    );
    assert_eq!(split_variant(r#"content-['a:b]']"#), None);
    assert_eq!(split_variant(r#"content-["a\":b"]"#), None);
  }
}
