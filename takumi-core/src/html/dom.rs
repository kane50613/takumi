//! The DOM a parser fills: every node in one `Vec`, addressed by index.

use std::mem::take;

#[cfg(feature = "svg-sizing")]
use super::markup::svg_element_case;

#[cfg(feature = "svg-sizing")]
const SVG_NAMESPACE: &str = "http://www.w3.org/2000/svg";

/// A node's index in its [`Dom`].
pub(crate) type NodeId = usize;

/// The namespace of an element.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Namespace {
  Html,
  Svg,
  MathMl,
}

/// An element's namespace and local name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ElementName {
  pub(crate) ns: Namespace,
  pub(crate) local: Box<str>,
}

/// The namespace an attribute name carries, which serialization writes as its prefix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AttributeNamespace {
  None,
  Xlink,
  Xml,
  Xmlns,
}

impl AttributeNamespace {
  /// The prefix serialization writes before an attribute's `local` name in this namespace.
  /// <https://html.spec.whatwg.org/multipage/parsing.html#attribute's-serialized-name>
  pub(crate) fn prefix(self, local: &str) -> &'static str {
    match self {
      Self::Xlink => "xlink:",
      Self::Xml => "xml:",
      Self::Xmlns if local != "xmlns" => "xmlns:",
      Self::None | Self::Xmlns => "",
    }
  }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Attribute {
  pub(crate) ns: AttributeNamespace,
  pub(crate) local: Box<str>,
  pub(crate) value: Box<str>,
}

impl Attribute {
  /// The name as markup writes it, its namespace prefix included.
  pub(crate) fn qualified_name(&self) -> String {
    format!("{}{}", self.ns.prefix(&self.local), self.local)
  }
}

/// What a node is, and what it holds.
#[derive(Clone)]
pub(crate) enum NodeData {
  Document,
  Doctype {
    name: Box<str>,
  },
  Text(String),
  Comment(Box<str>),
  Element {
    name: ElementName,
    attrs: Vec<Attribute>,
  },
}

struct Node {
  data: NodeData,
  children: Vec<NodeId>,
}

/// A parsed document, its root at [`Dom::DOCUMENT`].
pub(crate) struct Dom {
  nodes: Vec<Node>,
}

impl Default for Dom {
  fn default() -> Self {
    let mut dom = Self { nodes: Vec::new() };

    dom.push(NodeData::Document);
    dom
  }
}

#[expect(
  clippy::indexing_slicing,
  reason = "every `NodeId` comes from `Dom::push`"
)]
impl Dom {
  pub(crate) const DOCUMENT: NodeId = 0;

  pub(crate) fn document(&self) -> NodeRef<'_> {
    NodeRef {
      dom: self,
      id: Self::DOCUMENT,
    }
  }

  pub(crate) fn data(&self, id: NodeId) -> &NodeData {
    &self.nodes[id].data
  }

  /// The name of `id` when it is an element.
  pub(crate) fn element_name(&self, id: NodeId) -> Option<&ElementName> {
    match self.data(id) {
      NodeData::Element { name, .. } => Some(name),
      _ => None,
    }
  }

  pub(crate) fn data_mut(&mut self, id: NodeId) -> &mut NodeData {
    &mut self.nodes[id].data
  }

  pub(crate) fn push(&mut self, data: NodeData) -> NodeId {
    self.nodes.push(Node {
      data,
      children: Vec::new(),
    });

    self.nodes.len() - 1
  }

  pub(crate) fn append_node(&mut self, parent: NodeId, child: NodeId) {
    self.nodes[parent].children.push(child);
  }

  /// Appends `text` to `parent`, merging it into a text node that ends it.
  pub(crate) fn append_text(&mut self, parent: NodeId, text: &str) {
    if let Some(&last) = self.nodes[parent].children.last()
      && let NodeData::Text(contents) = &mut self.nodes[last].data
    {
      contents.push_str(text);
      return;
    }

    let child = self.push(NodeData::Text(text.into()));

    self.append_node(parent, child);
  }

  /// Detaches the last child of `parent`.
  pub(crate) fn remove_last_child(&mut self, parent: NodeId) {
    self.nodes[parent].children.pop();
  }

  /// Replaces the last child of `parent` with its own children, merging text as
  /// [`Dom::append_text`] does.
  pub(crate) fn unwrap_last_child(&mut self, parent: NodeId) {
    let Some(id) = self.nodes[parent].children.pop() else {
      return;
    };

    for child in take(&mut self.nodes[id].children) {
      if let NodeData::Text(text) = &self.nodes[child].data {
        let text = text.clone();

        self.append_text(parent, &text);
        continue;
      }

      self.append_node(parent, child);
    }
  }

  /// Appends a copy of each child of `id` in `from`, and their descendants, to `parent`.
  pub(crate) fn graft(&mut self, parent: NodeId, from: &Self, id: NodeId) {
    let mut pending = vec![(id, parent)];

    while let Some((source, target)) = pending.pop() {
      for &child in &from.nodes[source].children {
        if let NodeData::Text(text) = &from.nodes[child].data {
          self.append_text(target, text);
          continue;
        }

        let copy = self.push(from.nodes[child].data.clone());

        self.append_node(target, copy);
        pending.push((child, copy));
      }
    }
  }

  /// Gives the element `id` the local name `tag`.
  pub(crate) fn rename_element(&mut self, id: NodeId, tag: String) {
    if let NodeData::Element { name, .. } = &mut self.nodes[id].data {
      name.local = tag.into();
    }
  }

  /// Appends `attrs` to the element `id` as written, for [`Dom::resolve_namespaces`] to adjust.
  pub(crate) fn add_attributes(&mut self, id: NodeId, attrs: Vec<(String, String)>) {
    if let NodeData::Element {
      attrs: existing, ..
    } = &mut self.nodes[id].data
    {
      existing.extend(attrs.into_iter().map(|(local, value)| Attribute {
        ns: AttributeNamespace::None,
        local: local.into(),
        value: value.into(),
      }));
    }
  }

  /// Puts each element under `id` in the namespace its tag and ancestors give it, `ns` being the
  /// one `id`'s children start in, and cases its names as the tree builder does in foreign
  /// content. Expects every element as [`Dom::rename_element`] and [`Dom::add_attributes`] left it.
  pub(crate) fn resolve_namespaces(&mut self, id: NodeId, ns: Namespace) {
    let mut pending = vec![(id, ns)];

    while let Some((parent, ns)) = pending.pop() {
      for child in self.nodes[parent].children.clone() {
        let NodeData::Element { name, attrs } = &mut self.nodes[child].data else {
          continue;
        };
        // The tokenizer lowercases names before the tree builder cases foreign ones again.
        let local = take(&mut name.local).to_ascii_lowercase();
        let mut lowered: Vec<(String, String)> = Vec::with_capacity(attrs.len());

        // A name that repeats once lowercased keeps its first value, as the tokenizer keeps it.
        for attribute in take(attrs) {
          let name = attribute.qualified_name().to_ascii_lowercase();

          if !lowered.iter().any(|(existing, _)| *existing == name) {
            lowered.push((name, attribute.value.into()));
          }
        }

        self.nodes[child].data = NodeData::element(ns.of_element(&local), local, lowered);
        pending.push((child, Namespace::of_children(self.element_name(child))));
      }
    }
  }
}

/// One node of a [`Dom`].
#[derive(Clone, Copy)]
pub(crate) struct NodeRef<'a> {
  dom: &'a Dom,
  id: NodeId,
}

impl<'a> NodeRef<'a> {
  pub(crate) fn id(self) -> NodeId {
    self.id
  }

  pub(crate) fn data(self) -> &'a NodeData {
    self.dom.data(self.id)
  }

  pub(crate) fn children(self) -> impl DoubleEndedIterator<Item = NodeRef<'a>> {
    let dom = self.dom;

    let children = dom
      .nodes
      .get(self.id)
      .map_or(&[][..], |node| &node.children);

    children.iter().map(move |&id| NodeRef { dom, id })
  }

  /// The local name of an SVG element: one in the SVG namespace that its own `xmlns` keeps there,
  /// or whose prefix the element or the root element declares as SVG, the prefix stripped.
  /// Approximate: XML also resolves the default namespace or a prefix any other ancestor declares.
  #[cfg(feature = "svg-sizing")]
  pub(crate) fn svg_element_name(self) -> Option<&'a str> {
    let NodeData::Element { name, .. } = self.data() else {
      return None;
    };

    // The HTML parser leaves a prefixed root such as `<s:svg>` in the HTML namespace.
    if let Some((prefix, local)) = name.local.split_once(':') {
      return (self.prefix_namespace(prefix) == Some(SVG_NAMESPACE))
        .then(|| svg_element_case(local));
    }

    (name.ns == Namespace::Svg
      && self
        .declared("xmlns")
        .is_none_or(|namespace| namespace == SVG_NAMESPACE))
    .then_some(&*name.local)
  }

  /// The namespace `prefix` names, as this element or the root element declares it.
  #[cfg(feature = "svg-sizing")]
  pub(crate) fn prefix_namespace(self, prefix: &str) -> Option<&'a str> {
    let declaration = format!("xmlns:{prefix}");

    self.declared(&declaration).or_else(|| {
      self
        .dom
        .document()
        .children()
        .find(|node| matches!(node.data(), NodeData::Element { .. }))
        .and_then(|root| root.declared(&declaration))
    })
  }

  /// The namespace this element's `xmlns` or `xmlns:prefix` attribute `declaration` declares.
  #[cfg(feature = "svg-sizing")]
  fn declared(self, declaration: &str) -> Option<&'a str> {
    let NodeData::Element { attrs, .. } = self.data() else {
      return None;
    };

    attrs
      .iter()
      .find(|attr| match attr.ns {
        AttributeNamespace::Xmlns if &*attr.local == "xmlns" => declaration == "xmlns",
        AttributeNamespace::Xmlns => declaration.strip_prefix("xmlns:") == Some(&*attr.local),
        _ => &*attr.local == declaration,
      })
      .map(|attr| &*attr.value)
  }

  /// The value of the attribute `name`, when this is an element that has it. An HTML element's
  /// attribute names match ASCII case-insensitively, as the parser lowercased them.
  pub(crate) fn attribute(self, name: &str) -> Option<&'a str> {
    let NodeData::Element {
      name: element,
      attrs,
    } = self.data()
    else {
      return None;
    };

    attrs
      .iter()
      .find(|attr| {
        &*attr.local == name
          || (element.ns == Namespace::Html && attr.local.eq_ignore_ascii_case(name))
      })
      .map(|attr| &*attr.value)
  }

  /// Whether the parser put this element in the HTML namespace.
  #[cfg(feature = "svg")]
  pub(crate) fn is_html_element(self) -> bool {
    matches!(self.data(), NodeData::Element { name, .. } if name.ns == Namespace::Html)
  }

  /// This node and its subtree as HTML, escaped as the fragment serialization algorithm escapes them.
  /// <https://html.spec.whatwg.org/multipage/parsing.html#serialising-html-fragments>
  pub(crate) fn outer_html(self) -> Vec<u8> {
    enum Step<'a> {
      Open(NodeRef<'a>, Option<&'a ElementName>),
      Close(&'a ElementName),
    }

    let mut out = Vec::new();
    let mut steps = vec![Step::Open(self, None)];

    while let Some(step) = steps.pop() {
      match step {
        Step::Open(node, parent) => match node.data() {
          NodeData::Element { name, attrs, .. } => {
            out.push(b'<');
            out.extend_from_slice(name.local.as_bytes());

            for attr in attrs {
              out.push(b' ');
              out.extend_from_slice(attr.ns.prefix(&attr.local).as_bytes());
              out.extend_from_slice(attr.local.as_bytes());
              out.extend_from_slice(b"=\"");
              escape_into(&mut out, &attr.value, true);
              out.push(b'"');
            }

            out.push(b'>');

            if name.ns == Namespace::Html && VOID_ELEMENTS.contains(&&*name.local) {
              continue;
            }

            steps.push(Step::Close(name));
            steps.extend(
              node
                .children()
                .rev()
                .map(|child| Step::Open(child, Some(name))),
            );
          }
          NodeData::Document => {
            steps.extend(node.children().rev().map(|child| Step::Open(child, None)))
          }
          NodeData::Doctype { name } => {
            out.extend_from_slice(b"<!DOCTYPE ");
            out.extend_from_slice(name.as_bytes());
            out.push(b'>');
          }
          NodeData::Text(contents) => {
            if parent.is_some_and(|parent| {
              parent.ns == Namespace::Html && UNESCAPED_TEXT_ELEMENTS.contains(&&*parent.local)
            }) {
              out.extend_from_slice(contents.as_bytes());
            } else {
              escape_into(&mut out, contents, false);
            }
          }
          NodeData::Comment(contents) => {
            out.extend_from_slice(b"<!--");
            out.extend_from_slice(contents.as_bytes());
            out.extend_from_slice(b"-->");
          }
        },
        Step::Close(name) => {
          out.extend_from_slice(b"</");
          out.extend_from_slice(name.local.as_bytes());
          out.push(b'>');
        }
      }
    }

    out
  }
}

/// HTML elements serialization writes without an end tag or children.
pub(crate) const VOID_ELEMENTS: [&str; 18] = [
  "area", "base", "basefont", "bgsound", "br", "col", "embed", "frame", "hr", "img", "input",
  "keygen", "link", "meta", "param", "source", "track", "wbr",
];

/// HTML elements whose text serialization writes unescaped, with scripting disabled.
const UNESCAPED_TEXT_ELEMENTS: [&str; 8] = [
  "style",
  "script",
  "xmp",
  "iframe",
  "noembed",
  "noframes",
  "plaintext",
  "noscript",
];

fn escape_into(out: &mut Vec<u8>, text: &str, attribute: bool) {
  for character in text.chars() {
    match character {
      '&' => out.extend_from_slice(b"&amp;"),
      '"' if attribute => out.extend_from_slice(b"&quot;"),
      '<' => out.extend_from_slice(b"&lt;"),
      '>' => out.extend_from_slice(b"&gt;"),
      '\u{a0}' => out.extend_from_slice(b"&nbsp;"),
      _ => {
        let mut buffer = [0; 4];

        out.extend_from_slice(character.encode_utf8(&mut buffer).as_bytes());
      }
    }
  }
}
