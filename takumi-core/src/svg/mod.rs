//! SVG documents styled through takumi's cascade and laid out to drawing ops, after Blink's
//! `SVGImage`.

pub(crate) mod element;
#[cfg(feature = "svg-raster")]
pub(crate) mod filter;
mod layout;
mod length;

mod style;
#[cfg(test)]
mod tests;

use std::{collections::HashMap, sync::Arc};

use self::element::SvgElementKind;
#[cfg(feature = "svg-raster")]
use self::filter::SvgFilter;
use crate::{
  context::BoxStyle,
  diagnostics::{WarningKind, Warnings},
  geometry::Size,
  html::{
    dom::{AttributeNamespace as Ns, NodeData, NodeRef},
    markup::{parse_svg_image, svg_attribute_case},
  },
  input::Nesting,
  layout::node::{MAXIMUM_DOM_TREE_DEPTH, Names, Node, NodeKind},
  resources::{
    cache::{Allocation, Cache, HeapSize},
    font::FontsSnapshot,
    image::{ImageError, SvgOp},
    svg_size::{SvgSize, SvgSizeError},
  },
  style::{
    AbsoluteColor, Display, HostReads, IntrinsicSizing, Lang, Style, StyleDeclarationBlock,
    StyleSheet,
  },
};

const XLINK_NAMESPACE: &str = "http://www.w3.org/1999/xlink";
const XML_NAMESPACE: &str = "http://www.w3.org/XML/1998/namespace";

/// The box an SVG document draws in, which its root element inherits from.
#[derive(Clone, Copy)]
pub(crate) enum SvgHost<'a> {
  /// An image, whose root inherits at most the `color` of the box.
  Image {
    /// The box's `color`, none for a document isolated from it as Blink's `SVGImage` is, whose
    /// root starts from black.
    current_color: Option<AbsoluteColor>,
    fonts: Option<&'a FontsSnapshot>,
    /// What the layout keeps, [`Cache::shared`] when none is given.
    cache: Option<&'a Cache>,
    warnings: &'a Warnings,
  },
  /// An inline `svg` element. Approximate: selectors do not match across its HTML ancestors.
  Inline(&'a BoxStyle),
}

impl<'a> SvgHost<'a> {
  /// An image in a box whose `color` is black.
  fn black(warnings: &'a Warnings) -> Self {
    Self::Image {
      current_color: Some(AbsoluteColor::BLACK),
      fonts: None,
      cache: None,
      warnings,
    }
  }

  /// The fonts the document's text draws with.
  fn fonts(self) -> Option<&'a FontsSnapshot> {
    match self {
      Self::Image { fonts, .. } => fonts,
      Self::Inline(context) => Some(context.resources.fonts()),
    }
  }
}

/// Where an element sits in the document, in the preorder the selector matcher numbers nodes by.
#[derive(Debug)]
pub(super) struct ElementEntry {
  pub(super) kind: SvgElementKind,
  pub(super) parent: Option<usize>,
  /// First index after this subtree in selector order.
  end: usize,
}

/// An SVG document parsed into takumi nodes, ready to resolve styles and lay out.
#[derive(Debug)]
pub(crate) struct SvgDocument {
  pub(super) root: Node,
  pub(super) elements: Vec<ElementEntry>,
  pub(super) stylesheet: Arc<StyleSheet>,
  /// The use element resolves duplicate IDs to the first element. Other references take the last.
  ids: HashMap<Box<str>, Targets>,
  pub(super) size: SvgSize,
  /// The size of the canvas, which the extent of the content gives when the root sets none.
  canvas: Size<f32>,
  /// Whether the root has a `color` attribute.
  has_color: bool,
}

/// Image references have a separate stack from the elements within each image.
const IMAGES: Nesting = Nesting::new("SVG images", 8);

fn descend(parent: Nesting, warnings: &Warnings) -> Option<Nesting> {
  parent
    .descend()
    .inspect_err(|limit| {
      warnings.push_once(limit.to_string(), || WarningKind::DroppedValue {
        message: limit.to_string(),
      });
    })
    .ok()
}

impl SvgDocument {
  /// Parses SVG markup, whose root must be an `svg` element.
  pub(crate) fn parse(markup: &str, warnings: &Warnings) -> Result<Self, ImageError> {
    Self::parse_nested(markup, IMAGES, warnings)
  }

  /// Parses an image at its depth in the enclosing documents.
  fn parse_nested(
    markup: &str,
    image_depth: Nesting,
    warnings: &Warnings,
  ) -> Result<Self, ImageError> {
    let dom = parse_svg_image(markup);
    let root = dom
      .document()
      .children()
      .find(|node| matches!(node.data(), NodeData::Element { .. }))
      .ok_or_else(|| ImageError::svg_parse(SvgSizeError::InvalidRoot))?;

    Self::build(root, Markup::Image, image_depth, warnings)
  }

  /// The document of an inline `svg` element, every attribute of it and of its descendants kept in
  /// their attribute maps.
  #[cfg(feature = "html-svg-nodes")]
  pub(crate) fn from_element(root: NodeRef<'_>, warnings: &Warnings) -> Result<Self, ImageError> {
    Self::build(root, Markup::Inline, IMAGES, warnings)
  }

  /// The document of the root element `root`, which must be an `svg` element.
  fn build(
    root: NodeRef<'_>,
    markup: Markup,
    image_depth: Nesting,
    warnings: &Warnings,
  ) -> Result<Self, ImageError> {
    if markup.element(root) != Some(("svg", true)) {
      return Err(ImageError::svg_parse(SvgSizeError::InvalidRoot));
    }
    let size =
      SvgSize::from_root(|name| markup.attribute(root, name)).map_err(ImageError::svg_parse)?;
    let mut builder = TreeBuilder {
      markup,
      warnings,
      elements: Vec::new(),
      ids: HashMap::new(),
      names: Names::default(),
    };
    let root_node = builder
      .node(
        root,
        None,
        Nesting::new("SVG elements", MAXIMUM_DOM_TREE_DEPTH),
      )
      .ok_or_else(|| ImageError::svg_parse(SvgSizeError::InvalidRoot))?;
    let stylesheet = StyleSheet::parse_with_mode(markup.sheets(root), true).unwrap_or_default();

    warnings.replay(stylesheet.warnings());

    let mut document = Self {
      stylesheet: Arc::new(stylesheet),
      has_color: markup.attribute(root, "color").is_some(),
      root: root_node,
      elements: builder.elements,
      ids: builder.ids,
      canvas: Size::new(size.width, size.height),
      size,
    };

    document.canvas =
      layout::SvgLayout::canvas_size(&document, SvgHost::black(warnings), image_depth);

    Ok(document)
  }

  /// The size of the canvas in pixels.
  pub(crate) fn canvas_size(&self) -> (f32, f32) {
    (self.canvas.width, self.canvas.height)
  }

  pub(crate) fn intrinsic_sizing(&self) -> IntrinsicSizing {
    self.size.intrinsic
  }

  /// The displayed text of the `text` elements, each with its styled context; approximate, ignoring `use`.
  pub(crate) fn text_runs(&self, host: SvgHost<'_>) -> Vec<(BoxStyle, &str)> {
    let mut styles = style::StyleResolver::new(self, host, self.canvas);
    self
      .elements
      .iter()
      .enumerate()
      .filter_map(|(index, entry)| {
        if entry.kind != SvgElementKind::CharacterData {
          return None;
        }
        let parent = entry.parent?;
        let ancestors = || std::iter::successors(Some(parent), |&i| self.elements[i].parent);
        if !ancestors().any(|i| self.elements[i].kind == SvgElementKind::Text)
          || ancestors().any(|i| styles.in_place(i).style.base_data.display == Display::None)
        {
          return None;
        }
        let NodeKind::Text(data) = &styles.node(index).kind else {
          return None;
        };
        Some((styles.in_place(parent), data.text.as_str()))
      })
      .collect()
  }

  /// Every node in the preorder the selector matcher numbers them by.
  fn nodes(&self) -> Vec<&Node> {
    let mut nodes = Vec::with_capacity(self.elements.len());
    let mut stack = vec![&self.root];

    while let Some(node) = stack.pop() {
      nodes.push(node);

      if let Some(children) = node.children() {
        stack.extend(children.iter().rev());
      }
    }

    nodes
  }

  fn children(&self, index: usize) -> impl Iterator<Item = usize> + '_ {
    let end = self.elements[index].end;
    let mut next = index + 1;
    std::iter::from_fn(move || {
      if next >= end {
        return None;
      }
      let child = next;
      next = self.elements[child].end;
      Some(child)
    })
  }

  fn element_children(&self, index: usize) -> impl Iterator<Item = usize> + '_ {
    self
      .children(index)
      .filter(|&i| self.elements[i].kind != SvgElementKind::CharacterData)
  }

  /// Whether the root has a `color` attribute.
  pub(crate) fn has_color(&self) -> bool {
    self.has_color
  }

  /// The retained markup tree, its presentation declarations and the element index.
  pub(crate) fn estimated_bytes(&self) -> usize {
    let mut bytes =
      size_of::<Self>() + self.elements.allocated_bytes() + self.stylesheet.heap_bytes();
    bytes += self.ids.capacity() * size_of::<(Box<str>, Targets)>()
      + self.ids.keys().map(|id| id.len()).sum::<usize>();
    for node in self.nodes() {
      match &node.kind {
        NodeKind::Container { children } => bytes += children.allocated_bytes(),
        NodeKind::Text(text) => bytes += text.text.capacity(),
        NodeKind::Image(_) => {}
      }
      let metadata = &node.metadata;
      bytes += metadata.id.as_deref().map_or(0, str::len)
        + metadata.class_name.as_deref().map_or(0, str::len);
      if let Some(attributes) = &metadata.attributes {
        bytes += size_of_val(attributes.as_ref())
          + attributes
            .iter()
            .map(|(_, value)| value.len())
            .sum::<usize>();
      }
      for style in [metadata.style.as_deref(), metadata.presentation.as_deref()]
        .into_iter()
        .flatten()
      {
        bytes += size_of::<Style>() + style.declarations.heap_bytes();
      }
    }
    bytes
  }

  /// The filter the element `id` names, laid out for content of `width` by `height`.
  #[cfg(feature = "svg-raster")]
  pub(crate) fn filter(
    &self,
    id: &str,
    width: f32,
    height: f32,
    warnings: &Warnings,
    cache: Option<&Cache>,
  ) -> Option<Arc<SvgFilter>> {
    let host = SvgHost::Image {
      current_color: Some(AbsoluteColor::BLACK),
      fonts: None,
      cache,
      warnings,
    };

    layout::SvgLayout::new(self, host, self.declared_size()).filter_by_id(
      id,
      width,
      height,
      cache.is_some(),
    )
  }

  /// The drawing ops of the document drawn in `host` at `viewport`, in its coordinates, and what
  /// they read from `host`.
  pub(crate) fn ops(
    &self,
    host: SvgHost<'_>,
    viewport: Size<f32>,
  ) -> Option<(Vec<SvgOp>, HostReads, u64)> {
    layout::SvgLayout::new(self, host, viewport).layout()
  }

  /// The size the root's `width`, `height`, and `viewBox` give, without a container.
  fn declared_size(&self) -> Size<f32> {
    Size::new(self.size.width, self.size.height)
  }
}

#[derive(Debug)]
struct Targets {
  first: usize,
  last: usize,
}

#[derive(Clone, Copy)]
enum Markup {
  Image,
  #[cfg(feature = "html-svg-nodes")]
  Inline,
}

impl Markup {
  fn element(self, node: NodeRef<'_>) -> Option<(&str, bool)> {
    let NodeData::Element { name, .. } = node.data() else {
      return None;
    };
    match self {
      Self::Image => Some(
        node
          .svg_element_name()
          .map_or((&*name.local, false), |name| (name, true)),
      ),
      #[cfg(feature = "html-svg-nodes")]
      Self::Inline => Some((&name.local, true)),
    }
  }

  fn attributes(self, node: NodeRef<'_>) -> impl Iterator<Item = (Ns, &str, &str)> {
    let attrs = match node.data() {
      NodeData::Element { attrs, .. } => attrs.as_slice(),
      _ => &[],
    };
    attrs.iter().filter_map(move |attr| {
      let mut local = &*attr.local;
      let mut ns = attr.ns;
      if matches!(self, Self::Image) && node.is_html_element() {
        local = svg_attribute_case(local);
      }
      if ns == Ns::None
        && let Some((prefix, name)) = local.split_once(':')
      {
        let namespace = match self {
          Self::Image => node.prefix_namespace(prefix),
          #[cfg(feature = "html-svg-nodes")]
          Self::Inline => match prefix {
            "xml" => Some(XML_NAMESPACE),
            "xlink" => Some(XLINK_NAMESPACE),
            _ => None,
          },
        };
        if let Some(namespace) = namespace {
          ns = match namespace {
            XML_NAMESPACE => Ns::Xml,
            XLINK_NAMESPACE => Ns::Xlink,
            _ => return None,
          };
          local = name;
        }
      }
      Some((ns, local, &*attr.value))
    })
  }

  fn attribute<'a>(self, node: NodeRef<'a>, name: &str) -> Option<&'a str> {
    self
      .attributes(node)
      .find(|&(ns, local, _)| ns == Ns::None && local == name)
      .map(|(_, _, value)| value)
  }

  fn sheets(self, root: NodeRef<'_>) -> Vec<&str> {
    let mut sheets = Vec::new();
    let mut stack: Vec<_> = root.children().rev().collect();
    while let Some(node) = stack.pop() {
      if self.element(node).is_some_and(|(tag, _)| tag == "style")
        && matches!(self.attribute(node, "type"), None | Some("text/css"))
        && let Some(text) = node.children().find_map(|c| match c.data() {
          NodeData::Text(t) => Some(t.as_str()),
          _ => None,
        })
      {
        sheets.push(text);
      }
      stack.extend(node.children().rev());
    }
    sheets
  }
}

struct TreeBuilder<'w> {
  markup: Markup,
  warnings: &'w Warnings,
  elements: Vec<ElementEntry>,
  ids: HashMap<Box<str>, Targets>,
  names: Names,
}

impl TreeBuilder<'_> {
  /// The node for `markup` and its subtree, none for a comment or an instruction, or a subtree
  /// that nests too deep.
  fn node<'a>(
    &mut self,
    markup: NodeRef<'a>,
    parent: Option<usize>,
    depth: Nesting,
  ) -> Option<Node> {
    let depth = descend(depth, self.warnings)?;

    if let Some((name, is_svg)) = self.markup.element(markup) {
      return Some(self.element(markup, name, is_svg, parent, depth));
    }

    let NodeData::Text(text) = markup.data() else {
      return None;
    };

    self.push_entry(SvgElementKind::CharacterData, parent);
    Some(Node::text(text.as_str()))
  }

  fn push_entry(&mut self, kind: SvgElementKind, parent: Option<usize>) -> usize {
    let index = self.elements.len();

    self.elements.push(ElementEntry {
      kind,
      parent,
      end: index + 1,
    });

    index
  }

  fn element<'a>(
    &mut self,
    markup: NodeRef<'a>,
    name: &str,
    is_svg: bool,
    parent: Option<usize>,
    depth: Nesting,
  ) -> Node {
    let kind = if is_svg {
      SvgElementKind::from_tag(name)
    } else {
      SvgElementKind::Unknown
    };
    let index = self.push_entry(kind, parent);
    let mut node = Node::container([]).with_tag_name(self.names.get(name));
    let mut attributes = Vec::new();
    let mut href = None;
    let (mut xml_lang, mut lang) = (None, None);

    for (namespace, name, value) in self.markup.attributes(markup) {
      match (namespace, name) {
        (Ns::None, "class") => {
          node = node.with_class_name(value);
        }
        (Ns::None, "id") => {
          node = node.with_id(value);
          self
            .ids
            .entry(value.into())
            .and_modify(|targets| targets.last = index)
            .or_insert(Targets {
              first: index,
              last: index,
            });
        }
        (Ns::None, "style") => {
          node = node.with_style(Style::from(StyleDeclarationBlock::parse_attribute(
            value,
            self.warnings,
          )));
        }
        (Ns::Xlink, "href") => {
          href.get_or_insert(value);
        }
        (Ns::None, "href") => {
          href = Some(value);
        }
        (Ns::Xml, "space") => {
          attributes.push((self.names.get("xml:space"), value.into()));
        }
        (Ns::Xml, "lang") => {
          xml_lang = Some(value);
        }
        (Ns::None, "lang") => {
          lang = Some(value);
        }
        (Ns::None, name) => {
          attributes.push((self.names.get(name), value.into()));
        }
        #[cfg(feature = "html-svg-nodes")]
        (Ns::Xmlns, local) if matches!(self.markup, Markup::Inline) => {
          let name = if local == "xmlns" {
            self.names.get(local)
          } else {
            self.names.get(&format!("xmlns:{local}"))
          };
          attributes.push((name, value.into()));
        }
        _ => {}
      }
    }

    if let Some(href) = href {
      attributes.push((self.names.get("href"), href.into()));
    }

    // Blink's `Element::ComputeInheritedLanguage` reads `xml:lang` before `lang`.
    // Approximate: the element keeps only the one it reads, so `[lang]` sees an `xml:lang` too.
    if let Some(text) = xml_lang.or(lang) {
      let (lang, keeps_text) = Lang::from_attribute(text);

      if let Some(lang) = lang {
        node = node.with_lang(lang);
      }
      if keeps_text {
        attributes.push((self.names.get("lang"), text.into()));
      }
    }

    if let Some(preset) = kind.preset(parent.is_none()) {
      node = node.with_preset(preset);
    }

    node.metadata.presentation = kind.presentation(&attributes);

    if !attributes.is_empty() {
      node = node.with_named_attributes(attributes);
    }

    let children = markup
      .children()
      .filter_map(|child| self.node(child, Some(index), depth))
      .collect();

    self.elements[index].end = self.elements.len();
    node.kind = NodeKind::Container { children };
    node
  }
}
