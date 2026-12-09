//! HTML's rendering of the widgets a static frame shows: a `<details>` as its summary, with the
//! rest of its content when it is open.
//! <https://html.spec.whatwg.org/multipage/rendering.html#widgets>
//!
//! Blink draws them from a shadow tree and its theme. takumi has neither, so it sets up the same
//! boxes on the node tree before the cascade, as presets the author's styles still override, and
//! the render tree leaves out what a closed `<details>` hides whatever the author's styles say.
//! Building them as ordinary boxes keeps them in reach of both the HTML and the JSX entry points,
//! and of every renderer, without a painter of its own.

use std::{
  mem::replace,
  sync::{Arc, OnceLock},
};

use crate::{
  form_control::{has_attribute, is_element},
  layout::node::{Node, NodeKind},
  style::{Style, StyleDeclarationBlock},
};

/// A preset parsed once from `html.css`-style declarations.
struct Preset {
  css: &'static str,
  style: OnceLock<Arc<Style>>,
}

impl Preset {
  const fn new(css: &'static str) -> Self {
    Self {
      css,
      style: OnceLock::new(),
    }
  }

  /// Adds the preset's declarations after those `node` already has, so they win over them.
  fn push_to(&self, node: &mut Node) {
    let style = self
      .style
      .get_or_init(|| Arc::new(Style::from(StyleDeclarationBlock::parse_loosy(self.css))));

    match &mut node.metadata.preset {
      Some(preset) => {
        let preset = Arc::make_mut(preset);

        for declaration in style.declarations.iter() {
          preset.push(declaration.clone(), false);
        }
      }
      None => node.metadata.preset = Some(Arc::clone(style)),
    }
  }
}

/// `html.css`'s `details > summary:first-of-type`, and `details[open] > summary:first-of-type`.
static CLOSED_SUMMARY: Preset = Preset::new(
  "display:list-item;counter-increment:list-item 0;list-style:disclosure-closed inside",
);
static OPEN_SUMMARY: Preset =
  Preset::new("display:list-item;counter-increment:list-item 0;list-style:disclosure-open inside");

/// The label of the summary Blink's `HTMLDetailsElement` shadow tree gives a `<details>` without
/// one.
const DEFAULT_SUMMARY: &str = "Details";

/// Sets up the widgets under `root` as HTML renders them, before the cascade reads its tree.
pub(crate) fn render_widgets(root: &mut Node) {
  let mut stack = vec![root];

  while let Some(node) = stack.pop() {
    if is_element(node, "details") {
      render_details(node);
    }

    if let NodeKind::Container { children } = &mut node.kind {
      stack.extend(children.iter_mut());
    }
  }
}

/// The index of a closed `<details>`'s summary among its children, the one child it shows, or
/// `None` when it is not a closed `<details>`.
pub(crate) fn closed_details_summary(node: &Node, children: &[Node]) -> Option<usize> {
  if !is_element(node, "details") || has_attribute(node, "open") {
    return None;
  }

  children
    .iter()
    .position(|child| is_element(child, "summary"))
}

/// Marks the first `<summary>` of `details` with its disclosure triangle, giving it the default
/// one when it has none.
fn render_details(details: &mut Node) {
  let open = has_attribute(details, "open");
  // A `<details>` holding only text is a text node, whose text becomes its content beside the
  // summary.
  let content = match replace(
    &mut details.kind,
    NodeKind::Container {
      children: Vec::new(),
    },
  ) {
    NodeKind::Container { children } => children,
    NodeKind::Text(text) => vec![Node::text(text.text)],
    NodeKind::Image(image) => vec![Node::image(image)],
  };

  details.kind = NodeKind::Container { children: content };

  let NodeKind::Container { children } = &mut details.kind else {
    return;
  };
  let index = match children
    .iter()
    .position(|child| is_element(child, "summary"))
  {
    Some(index) => index,
    None => {
      children.insert(0, default_summary());
      0
    }
  };

  if open {
    OPEN_SUMMARY.push_to(&mut children[index]);
  } else {
    CLOSED_SUMMARY.push_to(&mut children[index]);
  }
}

fn default_summary() -> Node {
  Node::text(DEFAULT_SUMMARY).with_tag_name("summary")
}
