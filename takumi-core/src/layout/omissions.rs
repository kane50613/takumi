//! What a render leaves out without failing, said once each.

use xxhash_rust::xxh3::xxh3_64;

use crate::{
  context::{BoxStyle, RenderResources},
  diagnostics::{WarningKind, Warnings},
  layout::{
    needs::for_each_style_image,
    node::{ImageSourceInput, Node, NodeKind, is_image_reference},
    tree::RenderNode,
  },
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

/// Reports omissions to the render that owns the tree.
#[doc(hidden)]
pub fn report(tree: &RenderNode) {
  report_to(tree, tree.context.resources.warnings());
}

fn report_to(tree: &RenderNode, warnings: &Warnings) {
  let mut stack = vec![tree];

  while let Some(node) = stack.pop() {
    unknown_classes(node, warnings);
    missing_images(node, warnings);
    if let Some(canvas) = &node.canvas_background {
      missing_images(canvas, warnings);
    }
    stack.extend(
      node
        .children
        .iter()
        .flat_map(|children| children.iter())
        .rev(),
    );
  }
}

fn unknown_classes(tree_node: &RenderNode, warnings: &Warnings) {
  let Some(node) = tree_node.node.as_ref() else {
    return;
  };
  let Some(tw) = node.metadata.tw.as_ref() else {
    return;
  };
  let context = &tree_node.context;
  let rules = tw.rules(Some(context.resources.cache().tailwind()));

  for (index, class) in tw.source().split_whitespace().enumerate() {
    let id = xxh3_64(class.as_bytes());

    if rules
      .iter()
      .find(|rule| rule.id == id)
      .is_some_and(|rule| takes_effect(rule, context))
      || is_no_mistake(class, context.resources.stylesheet())
    {
      continue;
    }

    warnings.push_once(("class", class), || WarningKind::UnknownUtility {
      tw: tw.source().clone(),
      index,
      tag: tag(node),
    });
  }
}

/// The images the box names that nothing provides, so they never draw.
fn missing_images(tree_node: &RenderNode, warnings: &Warnings) {
  let context = &tree_node.context;
  let node = tree_node.node.as_ref();
  let missing = |src: &str, property| {
    if is_unprovided(src, &context.resources) {
      warnings.push_once(("image", src), || WarningKind::MissingImage {
        src: src.into(),
        property,
        tag: node.and_then(tag),
      });
    }
  };

  if let Some(NodeKind::Image(image)) = node.map(|node| &node.kind)
    && let ImageSourceInput::Url(src) = &image.src
  {
    if src.is_empty() {
      warnings.push_once("empty src", || WarningKind::EmptyImageSource {
        tag: node.and_then(tag),
      });
    } else {
      missing(src, None);
    }
  }

  for_each_style_image(context, |property, url| missing(url, Some(property)));
}

fn tag(node: &Node) -> Option<Box<str>> {
  node.tag_name().map(Into::into)
}

/// Whether the names `rule` reads exist: its breakpoints, and the theme variables of a utility
/// that has no value without them.
fn takes_effect(rule: &TwRule, context: &BoxStyle) -> bool {
  let stylesheet = context.resources.stylesheet();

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

/// Whether the render looks `url` up in its images, finds none, and no host would fetch it.
fn is_unprovided(url: &str, resources: &RenderResources) -> bool {
  let is_full = ["http://", "https://"].iter().any(|scheme| {
    url
      .get(..scheme.len())
      .is_some_and(|start| start.eq_ignore_ascii_case(scheme))
  });

  is_image_reference(url) && !is_full && !resources.images().contains_key(url)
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
pub(crate) fn shortened(text: &str) -> String {
  match text.char_indices().nth(80) {
    Some((end, _)) => format!("{}…", &text[..end]),
    None => text.to_owned(),
  }
}

/// `source` as written, or the class at `index` between its neighbors when it is long.
pub(crate) fn excerpt(source: &str, index: usize) -> String {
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

/// The element of `tag`, as a warning names it: `a <span>`, `an <img>`.
pub(crate) fn element(tag: Option<&str>) -> String {
  match tag {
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

  use super::report_to;
  #[cfg(feature = "html")]
  use crate::html::{FromHtmlOptions, from_html};
  use crate::{
    diagnostics::Warnings,
    fonts::shaping::testing::GEIST_MONO,
    layout::{
      inline::testing::{render_root, render_tree},
      node::Node,
      tree::RenderNode,
    },
    style::TailwindValues,
  };

  fn span(tw: &str) -> Node {
    Node::container([])
      .with_tag_name("span")
      .with_tw(TailwindValues::from_str(tw).expect("a class list parses"))
  }

  fn warnings(tree: &RenderNode) -> Vec<String> {
    let ((), warnings) = Warnings::collect(|warnings| report_to(tree, warnings));

    warnings.iter().map(ToString::to_string).collect()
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

    assert_eq!(
      warnings(&tree),
      [
        message("bg-bleu-600", "bg-bleu-600 text-white"),
        message("flxe", "flxe"),
      ]
    );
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

  #[test]
  fn names_a_missing_background_moved_to_the_canvas() {
    let tree = render_root(
      GEIST_MONO,
      "Geist Mono",
      Node::container([]).with_tag_name("body"),
      "body { background-image: url(/canvas.png) }",
    );
    assert!(tree.canvas_background.is_some());
    let messages = warnings(&tree);
    assert_eq!(messages.len(), 1);
    assert!(messages[0].contains("/canvas.png"));
  }

  #[test]
  fn names_each_image_nothing_provides_once() {
    let image = |src: &str| Node::image(src).with_tag_name("img");
    let tree = render_tree(
      [
        image("covers/friday.png"),
        image("covers/friday.png"),
        image(""),
        Node::container([])
          .with_tag_name("div")
          .with_class_name("logo"),
      ],
      ".logo { width: 10px; height: 10px; background-image: url(/logo.png) }",
    );

    assert_eq!(
      warnings(&tree),
      [
        "left out the image \"covers/friday.png\" of an <img>, since nothing provides it and it is not a full URL.",
        "left out the image of an <img>, since its `src` is empty.",
        "left out the image \"/logo.png\" of the `background-image` of a <div>, since nothing provides it and it is not a full URL.",
      ]
    );
  }

  #[cfg(feature = "html")]
  #[test]
  fn names_an_empty_src_of_an_html_string() {
    let image = |source| from_html(source, FromHtmlOptions::default()).expect("the markup parses");

    assert_eq!(
      warnings(&render_tree([image(r#"<img src="">"#)], "")),
      ["left out the image of an <img>, since its `src` is empty."]
    );
    assert!(warnings(&render_tree([image("<img>")], "")).is_empty());
  }

  #[test]
  fn stays_silent_about_an_image_a_host_or_the_source_provides() {
    let tree = render_tree(
      [
        Node::image("https://example.com/a.png"),
        Node::image("HTTP://example.com/a.png"),
        Node::image("data:image/png;base64,AA"),
        Node::image("<svg xmlns='http://www.w3.org/2000/svg'/>"),
        Node::container([]).with_class_name("hidden"),
        Node::container([]).with_class_name("plain"),
      ],
      ".hidden { display: none; background-image: url(/hidden.png) } \
       .plain { list-style-image: url(/marker.png); background-image: linear-gradient(red, blue) }",
    );

    assert!(warnings(&tree).is_empty(), "{:?}", warnings(&tree));
  }
}
