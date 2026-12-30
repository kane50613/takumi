//! The DOM a parser fills: every node in one `Vec`, addressed by index.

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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum AttributeNamespace {
  None,
  Xlink,
  Xml,
  Xmlns,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Attribute {
  pub(crate) ns: AttributeNamespace,
  pub(crate) local: Box<str>,
  pub(crate) value: Box<str>,
}

impl Attribute {
  /// The namespace prefix its name is written with, with the colon.
  pub(crate) fn prefix(&self) -> &'static str {
    match self.ns {
      AttributeNamespace::None => "",
      AttributeNamespace::Xlink => "xlink:",
      AttributeNamespace::Xml => "xml:",
      AttributeNamespace::Xmlns if &*self.local == "xmlns" => "",
      AttributeNamespace::Xmlns => "xmlns:",
    }
  }
}

/// What a node is, and what it holds.
pub(crate) enum NodeData {
  Document,
  Doctype,
  Text(String),
  Comment,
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

  /// Whether this element or a descendant has an attribute in the XLink namespace.
  fn uses_xlink(self) -> bool {
    let mut nodes = vec![self];

    while let Some(node) = nodes.pop() {
      if let NodeData::Element { attrs, .. } = node.data()
        && attrs
          .iter()
          .any(|attr| matches!(attr.ns, AttributeNamespace::Xlink))
      {
        return true;
      }
      nodes.extend(node.children());
    }
    false
  }

  /// This element and its subtree as a standalone XML document, as `XMLSerializer` writes one: each
  /// namespace declared where the document enters it, and `xlink` on the root when used.
  /// <https://w3c.github.io/DOM-Parsing/#xml-serialization>
  pub(crate) fn outer_xml(self, max_depth: usize) -> Option<Vec<u8>> {
    enum Step<'a> {
      Open(NodeRef<'a>, Option<&'a ElementName>, usize),
      Close(&'a ElementName),
    }

    let mut out = Vec::new();
    let mut steps = vec![Step::Open(self, None, 0)];

    while let Some(step) = steps.pop() {
      match step {
        Step::Open(_, _, depth) if depth >= max_depth => return None,
        Step::Open(node, parent, depth) => match node.data() {
          NodeData::Element { name, attrs, .. } => {
            out.push(b'<');
            out.extend_from_slice(name.local.as_bytes());

            let declares = |local: &str| {
              attrs
                .iter()
                .any(|attr| matches!(attr.ns, AttributeNamespace::Xmlns) && &*attr.local == local)
            };

            if parent.is_none_or(|parent| parent.ns != name.ns) && !declares("xmlns") {
              out.extend_from_slice(b" xmlns=\"");
              out.extend_from_slice(namespace_uri(name.ns).as_bytes());
              out.push(b'"');
            }
            if parent.is_none() && !declares("xlink") && node.uses_xlink() {
              out.extend_from_slice(b" xmlns:xlink=\"http://www.w3.org/1999/xlink\"");
            }

            for attr in attrs {
              out.push(b' ');
              out.extend_from_slice(attr.prefix().as_bytes());
              out.extend_from_slice(attr.local.as_bytes());
              out.extend_from_slice(b"=\"");
              escape_into(&mut out, &attr.value, true);
              out.push(b'"');
            }

            out.push(b'>');

            steps.push(Step::Close(name));
            steps.extend(
              node
                .children()
                .rev()
                .map(|child| Step::Open(child, Some(name), depth + 1)),
            );
          }
          NodeData::Text(contents) => escape_into(&mut out, contents, false),
          // A comment may hold `--`, which XML rejects, and draws nothing.
          NodeData::Document | NodeData::Doctype | NodeData::Comment => {}
        },
        Step::Close(name) => {
          out.extend_from_slice(b"</");
          out.extend_from_slice(name.local.as_bytes());
          out.push(b'>');
        }
      }
    }

    Some(out)
  }
}

fn namespace_uri(namespace: Namespace) -> &'static str {
  match namespace {
    Namespace::Html => "http://www.w3.org/1999/xhtml",
    Namespace::Svg => "http://www.w3.org/2000/svg",
    Namespace::MathMl => "http://www.w3.org/1998/Math/MathML",
  }
}

/// HTML elements that have no end tag and no children.
pub(crate) const VOID_ELEMENTS: [&str; 18] = [
  "area", "base", "basefont", "bgsound", "br", "col", "embed", "frame", "hr", "img", "input",
  "keygen", "link", "meta", "param", "source", "track", "wbr",
];

fn escape_into(out: &mut Vec<u8>, text: &str, attribute: bool) {
  for character in text.chars() {
    match character {
      '&' => out.extend_from_slice(b"&amp;"),
      '"' if attribute => out.extend_from_slice(b"&quot;"),
      '<' => out.extend_from_slice(b"&lt;"),
      '>' => out.extend_from_slice(b"&gt;"),
      _ => {
        let mut buffer = [0; 4];

        out.extend_from_slice(character.encode_utf8(&mut buffer).as_bytes());
      }
    }
  }
}
