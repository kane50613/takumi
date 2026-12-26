//! What a render leaves out without failing, said once each.

use std::{cell::RefCell, rc::Rc};

use log::Level;
use rustc_hash::FxHashSet;
use xxhash_rust::xxh3::xxh3_64;

use crate::{
  context::RenderContext,
  layout::{node::Node, tree::RenderNode},
  style::{IgnoredReason, StyleDeclaration, StyleSheet, TwRule, waits_for_interaction},
};

/// Classes that only name an element for other classes to select.
const MARKERS: [&str; 5] = ["group", "peer", "dark", "light", "not-prose"];

/// Utilities that only change how a page responds to a user, so an image loses nothing without them.
const INTERACTION_PREFIXES: [&str; 9] = [
  "cursor-",
  "transition",
  "duration-",
  "ease-",
  "delay-",
  "select-",
  "pointer-events-",
  "scroll-",
  "will-change-",
];

/// What a render has already said it left out. Clones share it, so one render says each once.
#[doc(hidden)]
#[derive(Debug, Clone, Default)]
pub struct Omissions(Rc<RefCell<FxHashSet<String>>>);

impl Omissions {
  /// Warns about what `tree` leaves out.
  pub fn report(&self, tree: &RenderNode) {
    if !log::log_enabled!(target: "takumi::style", Level::Warn) {
      return;
    }

    for message in self.unsaid(tree) {
      log::warn!(target: "takumi::style", "{message}");
    }
  }

  /// The warnings `tree` raises that this render has not said.
  fn unsaid(&self, tree: &RenderNode) -> Vec<String> {
    let mut messages = Vec::new();
    let mut stack = vec![tree];

    while let Some(node) = stack.pop() {
      self.unknown_classes(node, &mut messages);
      stack.extend(
        node
          .children
          .iter()
          .flat_map(|children| children.iter())
          .rev(),
      );
    }

    messages
  }

  fn unknown_classes(&self, tree_node: &RenderNode, messages: &mut Vec<String>) {
    let Some(node) = tree_node.node.as_ref() else {
      return;
    };
    let Some(tw) = node.metadata.tw.as_ref() else {
      return;
    };
    let context = &tree_node.context;
    let rules = tw.rules(Some(context.cache().tailwind()));

    for (index, class) in tw.source().split_whitespace().enumerate() {
      let id = xxh3_64(class.as_bytes());

      if rules
        .iter()
        .find(|rule| rule.id == id)
        .is_some_and(|rule| takes_effect(rule, context))
        || is_no_mistake(class, context.stylesheet())
        || !self.0.borrow_mut().insert(class.to_owned())
      {
        continue;
      }

      messages.push(format!(
        "ignored the class `{}` in `tw=\"{}\"` of {}, since takumi does not know it. Check its spelling.",
        shortened(class),
        excerpt(tw.source(), index),
        element(node)
      ));
    }
  }
}

/// Whether the names `rule` reads exist: its breakpoints, and the theme variables of a utility
/// that has no value without them.
fn takes_effect(rule: &TwRule, context: &RenderContext) -> bool {
  let stylesheet = context.stylesheet();

  if rule.breakpoint.iter().any(|breakpoint| {
    breakpoint.width.is_none() && !stylesheet.breakpoints.contains_key(&*breakpoint.token)
  }) {
    return false;
  }

  let mut reads_a_variable = false;

  for declaration in rule.declarations.iter() {
    match declaration {
      StyleDeclaration::VarRef(var_ref) if var_ref.fallback.is_none() => {
        if context.style.custom_properties.contains(&var_ref.name)
          || stylesheet.declares_custom_property(&var_ref.name)
        {
          return true;
        }

        reads_a_variable = true;
      }
      // What `before:` and `after:` add to every utility.
      StyleDeclaration::Content(_) if rule.pseudo_element.is_some() => {}
      _ => return true,
    }
  }

  !reads_a_variable
}

/// Whether dropping `class` is what its author expects.
fn is_no_mistake(class: &str, stylesheet: &StyleSheet) -> bool {
  let (utility, interactive) = waits_for_interaction(class);
  let marker = utility.split_once('/').map_or(utility, |(name, _)| name);

  interactive
    || MARKERS.contains(&marker)
    || INTERACTION_PREFIXES
      .iter()
      .any(|prefix| utility.starts_with(prefix))
    || utility == "antialiased"
    || utility == "subpixel-antialiased"
    || stylesheet.names_class(utility)
    // Takumi drops `@utility`, but the class is not a misspelling.
    || stylesheet.ignored_declarations().iter().any(|ignored| {
      ignored.reason == IgnoredReason::UnknownAtRule
        && ignored.property == "@utility"
        && match ignored.value.strip_suffix('*') {
          Some(prefix) => utility.starts_with(prefix),
          None => ignored.value == utility,
        }
    })
}

/// `text` cut to a length a warning can quote.
fn shortened(text: &str) -> String {
  match text.char_indices().nth(80) {
    Some((end, _)) => format!("{}…", &text[..end]),
    None => text.to_owned(),
  }
}

/// `source` as written, or the class at `index` between its neighbors when it is long.
fn excerpt(source: &str, index: usize) -> String {
  if source.chars().count() <= 60 {
    return source.to_owned();
  }

  let classes: Vec<&str> = source.split_whitespace().collect();
  let from = index.saturating_sub(1);
  let to = (index + 2).min(classes.len());
  let before = if from > 0 { "… " } else { "" };
  let after = if to < classes.len() { " …" } else { "" };

  format!("{before}{}{after}", shortened(&classes[from..to].join(" ")))
}

/// The element `node` is, as a warning names it: `a <span>`, `an <img>`.
fn element(node: &Node) -> String {
  match node.tag_name() {
    Some(tag) => {
      let article = if tag.starts_with(['a', 'e', 'i', 'o']) {
        "an"
      } else {
        "a"
      };

      format!("{article} <{tag}>")
    }
    None => "an element".to_owned(),
  }
}

#[cfg(test)]
mod tests {
  use std::str::FromStr;

  use super::Omissions;
  use crate::{
    layout::{inline::testing::render_tree, node::Node, tree::RenderNode},
    style::TailwindValues,
  };

  fn span(tw: &str) -> Node {
    Node::container([])
      .with_tag_name("span")
      .with_tw(TailwindValues::from_str(tw).expect("a class list parses"))
  }

  fn warnings(tree: &RenderNode) -> Vec<String> {
    Omissions::default().unsaid(tree)
  }

  fn message(class: &str, tw: &str) -> String {
    format!(
      "ignored the class `{class}` in `tw=\"{tw}\"` of a <span>, since takumi does not know it. Check its spelling."
    )
  }

  #[test]
  fn names_a_class_takumi_does_not_know_once_per_render() {
    let tree = render_tree(
      [
        span("bg-bleu-600 text-white"),
        span("bg-bleu-600"),
        span("flxe"),
      ],
      "",
    );
    let omissions = Omissions::default();

    assert_eq!(
      omissions.unsaid(&tree),
      [
        message("bg-bleu-600", "bg-bleu-600 text-white"),
        message("flxe", "flxe"),
      ]
    );
    assert!(omissions.clone().unsaid(&tree).is_empty());
  }

  #[test]
  fn names_a_misspelled_theme_value_and_breakpoint() {
    let tree = render_tree(
      [span(
        "text-bleu-600 font-brnd w-huge before:bg-bleu-600 tablte:flex",
      )],
      "",
    );

    assert_eq!(warnings(&tree).len(), 5, "{:?}", warnings(&tree));
  }

  #[test]
  fn shortens_a_long_tw() {
    let tree = render_tree(
      [span(
        "flex flex-col items-center justify-center w-full h-full bg-bleu-600 text-white p-8 gap-4",
      )],
      "",
    );

    assert_eq!(
      warnings(&tree),
      [message("bg-bleu-600", "… h-full bg-bleu-600 text-white …")]
    );
  }

  #[test]
  fn stays_silent_about_what_is_no_mistake() {
    let tree = render_tree(
      [span(
        "bg-blue-600 bg-blue-600/50 text-white text-lg w-4 w-1/2 shadow-lg md:flex before:content-['x'] \
         group peer group/item dark hover:underline group-hover:flex focus:bg-red-500 cursor-pointer \
         transition-colors duration-300 antialiased card md:card headline tab-4 bg-brand text-brand \
         font-display tablet:flex",
      )],
      "@theme { --color-brand: red; --font-display: serif; --breakpoint-tablet: 600px } \
       .card { color: red } div > .headline:first-child { color: red } @utility tab-* { tab-size: 4 }",
    );

    assert!(warnings(&tree).is_empty(), "{:?}", warnings(&tree));
  }

  #[test]
  fn does_not_read_class() {
    let tree = render_tree([Node::container([]).with_class_name("bg-bleu-600")], "");

    assert!(warnings(&tree).is_empty());
  }
}
