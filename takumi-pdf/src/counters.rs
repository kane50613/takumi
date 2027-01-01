//! `@counter-style` formatting and substitution of the page-counter class hooks.

use std::ops::Range;

use rustc_hash::FxHashMap;
use takumi_core::layout::node::{Node, NodeKind};

use crate::interactive::percent_decode;

/// Styles that write a decimal number in another script's contiguous Unicode digits, by zero digit.
const SCRIPT_DIGITS: [(&str, char); 19] = [
  ("arabic-indic", '٠'),
  ("bengali", '০'),
  ("cambodian", '០'),
  ("khmer", '០'),
  ("devanagari", '०'),
  ("gujarati", '૦'),
  ("gurmukhi", '੦'),
  ("kannada", '೦'),
  ("lao", '໐'),
  ("malayalam", '൦'),
  ("mongolian", '᠐'),
  ("myanmar", '၀'),
  ("oriya", '୦'),
  ("persian", '۰'),
  ("urdu", '۰'),
  ("tamil", '௦'),
  ("telugu", '౦'),
  ("thai", '๐'),
  ("tibetan", '༠'),
];

/// Styles that count through an alphabet: a, b, ..., z, aa, ab, and so on.
const ALPHABET_STYLES: [(&str, &str); 7] = [
  ("lower-alpha", "abcdefghijklmnopqrstuvwxyz"),
  ("lower-latin", "abcdefghijklmnopqrstuvwxyz"),
  ("upper-alpha", "ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
  ("upper-latin", "ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
  ("lower-greek", "αβγδεζηθικλμνξοπρστυφχψω"),
  (
    "hiragana",
    "あいうえおかきくけこさしすせそたちつてとなにぬねのはひふへほまみむめもやゆよらりるれろわゐゑをん",
  ),
  (
    "katakana",
    "アイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワヰヱヲン",
  ),
];

/// The class hook the current page number is requested through.
const PAGE_HOOK: &str = "pageNumber";

/// The class hook the page count is requested through.
const PAGES_HOOK: &str = "totalPages";

/// The class hook for another element's page, standing in for CSS `target-counter(attr(href), page)`.
const TARGET_HOOK: &str = "targetPageNumber";

/// A `@counter-style` this renderer formats.
#[derive(Clone, Copy)]
enum CounterStyle {
  Decimal,
  DecimalLeadingZero,
  LowerRoman,
  UpperRoman,
  /// Reading-style Chinese numerals. Blink defines `cjk-ideographic` as
  /// `extends trad-chinese-informal`.
  ChineseInformal,
  /// Positional Chinese digits (`cjk-decimal`).
  CjkDecimal,
  /// A decimal number in a script whose 0..=9 digits are contiguous Unicode code points.
  ScriptDigits(char),
  /// Counting through an alphabet: a, b, ..., z, aa, ab, and so on.
  Alphabet(&'static str),
}

impl CounterStyle {
  fn from_name(name: &str) -> Option<Self> {
    if let Some((_, zero)) = SCRIPT_DIGITS.iter().find(|(style, _)| *style == name) {
      return Some(Self::ScriptDigits(*zero));
    }
    if let Some((_, alphabet)) = ALPHABET_STYLES.iter().find(|(style, _)| *style == name) {
      return Some(Self::Alphabet(alphabet));
    }
    match name {
      "decimal" => Some(Self::Decimal),
      "decimal-leading-zero" => Some(Self::DecimalLeadingZero),
      "lower-roman" => Some(Self::LowerRoman),
      "upper-roman" => Some(Self::UpperRoman),
      "cjk-decimal" => Some(Self::CjkDecimal),
      "trad-chinese-informal" | "cjk-ideographic" => Some(Self::ChineseInformal),
      _ => None,
    }
  }

  /// The style a hook's class list names, `decimal` when none does.
  fn from_classes(classes: &str) -> Self {
    classes
      .split_ascii_whitespace()
      .find_map(Self::from_name)
      .unwrap_or(Self::Decimal)
  }

  fn format(self, value: usize) -> String {
    match self {
      Self::ScriptDigits(zero) => value
        .to_string()
        .bytes()
        .filter_map(|digit| char::from_u32(zero as u32 + u32::from(digit - b'0')))
        .collect(),
      Self::CjkDecimal => value
        .to_string()
        .bytes()
        .map(|digit| CHINESE_DIGITS[usize::from(digit - b'0')])
        .collect(),
      Self::Alphabet(alphabet) => alphabetic(value, alphabet),
      Self::ChineseInformal => chinese_informal(value),
      Self::LowerRoman => roman(value).to_ascii_lowercase(),
      Self::UpperRoman => roman(value),
      Self::DecimalLeadingZero => format!("{value:02}"),
      Self::Decimal => value.to_string(),
    }
  }

  /// Every character the style can produce.
  fn characters(self) -> String {
    match self {
      Self::ScriptDigits(zero) => (0..10)
        .filter_map(|offset| char::from_u32(zero as u32 + offset))
        .collect(),
      Self::CjkDecimal => CHINESE_DIGITS.iter().collect(),
      Self::Alphabet(alphabet) => alphabet.to_string(),
      Self::LowerRoman => "ivxlcdm".to_string(),
      Self::UpperRoman => "IVXLCDM".to_string(),
      Self::ChineseInformal => CHINESE_DIGITS.iter().collect::<String>() + "十百千",
      Self::Decimal | Self::DecimalLeadingZero => "0123456789".to_string(),
    }
  }
}

/// Counts through `alphabet` the way a spreadsheet names its columns, where the
/// last letter carries no zero and so `z` is followed by `aa`.
fn alphabetic(value: usize, alphabet: &str) -> String {
  let letters: Vec<char> = alphabet.chars().collect();

  if value == 0 || letters.is_empty() {
    return value.to_string();
  }
  let mut remaining = value;
  let mut out = Vec::new();

  while remaining > 0 {
    remaining -= 1;
    out.push(letters[remaining % letters.len()]);
    remaining /= letters.len();
  }
  out.reverse();
  out.into_iter().collect()
}

const CHINESE_DIGITS: [char; 10] = ['零', '一', '二', '三', '四', '五', '六', '七', '八', '九'];

/// Reading-style Chinese numerals (一, 十二, 一百零三) up to 9999; larger
/// values fall back to positional digits.
fn chinese_informal(value: usize) -> String {
  if value >= 10_000 {
    return CounterStyle::CjkDecimal.format(value);
  }
  if value == 0 {
    return CHINESE_DIGITS[0].to_string();
  }
  let mut out = String::new();
  let mut needs_zero = false;

  for (unit, name) in [
    (1000, Some('千')),
    (100, Some('百')),
    (10, Some('十')),
    (1, None),
  ] {
    let digit = value / unit % 10;

    if digit == 0 {
      needs_zero = !out.is_empty();
      continue;
    }
    if needs_zero {
      out.push(CHINESE_DIGITS[0]);
      needs_zero = false;
    }
    // 10-19 reads 十 not 一十.
    if !(unit == 10 && digit == 1 && value < 20) {
      out.push(CHINESE_DIGITS[digit]);
    }
    if let Some(name) = name {
      out.push(name);
    }
  }
  out
}

fn roman(value: usize) -> String {
  const NUMERALS: [(usize, &str); 13] = [
    (1000, "M"),
    (900, "CM"),
    (500, "D"),
    (400, "CD"),
    (100, "C"),
    (90, "XC"),
    (50, "L"),
    (40, "XL"),
    (10, "X"),
    (9, "IX"),
    (5, "V"),
    (4, "IV"),
    (1, "I"),
  ];
  let mut remaining = value;
  let mut out = String::new();

  for (unit, numeral) in NUMERALS {
    while remaining >= unit {
      out.push_str(numeral);
      remaining -= unit;
    }
  }
  out
}

/// The counter a node's class hooks request, as Chromium's print templates read them.
fn counter_text(node: &Node, page: usize, pages: usize) -> Option<String> {
  let classes = node.class_name()?;
  let value = if has_class(classes, PAGE_HOOK) {
    page
  } else if has_class(classes, PAGES_HOOK) {
    pages
  } else {
    return None;
  };

  Some(CounterStyle::from_classes(classes).format(value))
}

/// The formatted page of the enclosing `href`'s target, empty when it names no element.
fn target_counter_text(
  node: &Node,
  href: Option<&str>,
  page_of: &impl Fn(&str) -> Option<usize>,
) -> Option<String> {
  let classes = node.class_name()?;

  if !has_class(classes, TARGET_HOOK) {
    return None;
  }
  let style = CounterStyle::from_classes(classes);
  let page = href
    .and_then(|href| href.strip_prefix('#'))
    .filter(|fragment| !fragment.is_empty())
    .and_then(|fragment| page_of(&percent_decode(fragment)));

  Some(page.map_or_else(String::new, |page| style.format(page)))
}

/// Whether a tree asks for any target page counter. Only such a tree pays for
/// the extra pagination passes that resolve one.
pub(crate) fn has_target_counters(node: &Node) -> bool {
  any_node(node, &|node| {
    node
      .class_name()
      .is_some_and(|classes| has_class(classes, TARGET_HOOK))
  })
}

/// Fills `targetPageNumber` hooks with the page their target sits on, and
/// collects what it wrote so a caller can see whether the numbers moved.
pub(crate) fn substitute_target_counters(
  node: &mut Node,
  href: Option<&str>,
  page_of: &impl Fn(&str) -> Option<usize>,
  written: &mut Vec<String>,
) {
  let own = node.href().map(str::to_owned);
  let href = own.as_deref().or(href);

  if let Some(text) = target_counter_text(node, href, page_of) {
    written.push(text.clone());
    // An unresolved target empties the node rather than holding empty text,
    // which would still reach the page as a structure element.
    if text.is_empty()
      && let NodeKind::Container { children } = &mut node.kind
    {
      children.clear();
    } else {
      write_counter(node, text);
    }
    return;
  }
  if let NodeKind::Container { children } = &mut node.kind {
    for child in children {
      substitute_target_counters(child, href, page_of, written);
    }
  }
}

/// Whether a tree holds a page-counter hook. A band or repeated box without one
/// lays out identically on every page, so it is prepared once and reused.
pub(crate) fn has_page_counters(node: &Node) -> bool {
  any_node(node, &|node| counter_text(node, 1, 1).is_some())
}

/// Whether `matches` holds for a node of the tree, the root included.
pub(crate) fn any_node(node: &Node, matches: &impl Fn(&Node) -> bool) -> bool {
  if matches(node) {
    return true;
  }
  match &node.kind {
    NodeKind::Container { children } => children.iter().any(|child| any_node(child, matches)),
    _ => false,
  }
}

fn has_class(classes: &str, class: &str) -> bool {
  classes.split_ascii_whitespace().any(|name| name == class)
}

/// Walks `node` in preorder, replacing matching nodes without descending into their children.
fn replace_counters(node: &mut Node, text_of: &mut impl FnMut(&Node) -> Option<String>) {
  if let Some(text) = text_of(node) {
    write_counter(node, text);
    return;
  }
  if let NodeKind::Container { children } = &mut node.kind {
    for child in children {
      replace_counters(child, text_of);
    }
  }
}

/// Fills each page counter hook with every character its style draws, so a needs pass reads them.
pub(crate) fn substitute_counter_characters(node: &mut Node) {
  replace_counters(node, &mut |node| {
    node
      .class_name()
      .filter(|classes| {
        [PAGE_HOOK, PAGES_HOOK, TARGET_HOOK]
          .iter()
          .any(|hook| has_class(classes, hook))
      })
      .map(|classes| CounterStyle::from_classes(classes).characters())
  });
}

/// Fills `pageNumber` / `totalPages` class hooks with the formatted counter,
/// like Chromium assigning `textContent` in its header/footer template.
pub(crate) fn substitute_page_counters(node: &mut Node, page: usize, pages: usize) {
  replace_counters(node, &mut |node| counter_text(node, page, pages));
}

/// The pages a laid-out box covers: the one it starts on, and the one the flow
/// continues on after it.
pub(crate) struct BoxPages {
  pub(crate) start: usize,
  pub(crate) next: Option<usize>,
}

/// The state a content-counter walk carries: what the boxes resolved to, and
/// how far the flow has come.
pub(crate) struct FlowCounters<'c> {
  page_of: &'c FxHashMap<usize, BoxPages>,
  pages: usize,
  repeated: &'c [Range<usize>],
  cursor: usize,
  reached: Option<usize>,
}

impl<'c> FlowCounters<'c> {
  pub(crate) fn new(
    page_of: &'c FxHashMap<usize, BoxPages>,
    pages: usize,
    repeated: &'c [Range<usize>],
  ) -> Self {
    Self {
      page_of,
      pages,
      repeated,
      cursor: 0,
      reached: None,
    }
  }

  /// Fills the content's hooks with the page they land on, leaving repeated subtrees alone.
  pub(crate) fn substitute(
    &mut self,
    node: &mut Node,
    inherited: Option<usize>,
    written: &mut Vec<String>,
  ) {
    let index = self.cursor;
    let own = self.page_of.get(&index);
    let inherit = own.map_or(inherited, |pages| Some(pages.start));

    self.cursor += 1;
    if let NodeKind::Container { children } = &mut node.kind {
      for child in children {
        self.substitute(child, inherit, written);
      }
    }
    let page = match own {
      Some(pages) => Some(pages.start),
      None => inherit.map(|page| self.reached.map_or(page, |after| page.max(after))),
    };

    if let Some(page) = page
      && !self.repeated.iter().any(|range| range.contains(&index))
      && let Some(text) = counter_text(node, page, self.pages)
    {
      written.push(text.clone());
      write_counter(node, text);
    }
    if let Some(after) = self.page_of.get(&index).and_then(|pages| pages.next) {
      self.reached = Some(after);
    }
  }
}

fn write_counter(node: &mut Node, text: String) {
  match &mut node.kind {
    NodeKind::Text(data) => data.text = text,
    NodeKind::Container { children } => *children = vec![Node::text(text)],
    _ => {}
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn format_counter(value: usize, style: &str) -> String {
    CounterStyle::from_classes(style).format(value)
  }

  #[test]
  fn digit_styles_spell_the_number_in_their_own_script() {
    assert_eq!(format_counter(2026, "devanagari"), "२०२६");
    assert_eq!(format_counter(2026, "thai"), "๒๐๒๖");
    assert_eq!(format_counter(2026, "arabic-indic"), "٢٠٢٦");
    // `khmer` and `urdu` are the same digits under another name.
    assert_eq!(format_counter(7, "khmer"), format_counter(7, "cambodian"));
    assert_eq!(format_counter(7, "urdu"), format_counter(7, "persian"));
  }

  #[test]
  fn alphabet_styles_carry_past_their_last_letter() {
    assert_eq!(format_counter(1, "lower-alpha"), "a");
    assert_eq!(format_counter(26, "lower-alpha"), "z");
    assert_eq!(format_counter(27, "lower-alpha"), "aa");
    assert_eq!(format_counter(28, "upper-latin"), "AB");
    assert_eq!(format_counter(1, "lower-greek"), "α");
    assert_eq!(format_counter(1, "katakana"), "ア");
  }

  #[test]
  fn unknown_styles_count_in_decimal() {
    assert_eq!(format_counter(42, "no-such-style"), "42");
    assert!(CounterStyle::from_name("no-such-style").is_none());
    assert!(CounterStyle::from_name("tibetan").is_some());
  }
}
