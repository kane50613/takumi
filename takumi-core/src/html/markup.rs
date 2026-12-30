//! A parser for authored markup, which fills a [`Dom`].
//!
//! Approximate: it follows the HTML tokenizer for tags, attributes, comments, character references,
//! and raw text, but only a small part of the tree builder's error recovery
//! (<https://html.spec.whatwg.org/multipage/parsing.html#tree-construction>). Implied end tags
//! cover `p`, `li`, `dt`, `dd`, `option`, and table rows and cells, checked against the innermost
//! open element only. Misnested formatting elements are not reconstructed, table content is not
//! foster-parented, and HTML elements inside `<svg>` do not break out of it.

use std::{
  borrow::Cow,
  collections::{HashMap, HashSet},
};

use super::{
  dom::{
    Attribute, AttributeNamespace, Dom, ElementName, Namespace, NodeData, NodeId, VOID_ELEMENTS,
  },
  entities::{self, Declared},
};

/// Parses `source`, wrapping its content in `<html>`, `<head>`, and `<body>` as a browser does
/// when `document` is set.
pub(crate) fn parse(source: &str, document: bool) -> Dom {
  parse_with(source, document, false)
}

/// Parses an SVG image as [`parse`] parses a fragment, except that a self-closing tag closes any
/// element, which keeps `<s:rect/>` empty under a prefixed root the parser leaves in the HTML
/// namespace. Approximate: Blink's
/// [`IsolatedSVGDocumentHost`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/svg/graphics/isolated_svg_document_host.cc)
/// parses an SVG image as XML, so markup that is not well formed fails to load there where this
/// recovers, an `<svg>` inside `<html>` loads where XML finds an `html` root, and entities a DTD
/// declares stay unexpanded.
#[cfg(feature = "svg-sizing")]
pub(crate) fn parse_svg_image(source: &str) -> Dom {
  parse_with(source, false, true)
}

fn parse_with(source: &str, document: bool, xml_empty_elements: bool) -> Dom {
  let normalized;
  let rest = if source.contains('\r') {
    normalized = source.replace("\r\n", "\n").replace('\r', "\n");
    &normalized
  } else {
    source
  };
  let mut parser = Parser {
    rest,
    document,
    xml_empty_elements,
    quirks: document,
    ..Parser::default()
  };
  while !parser.rest.is_empty() {
    parser.step();
  }
  if document {
    parser.section(Section::Body);
  }
  parser.dom
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
  Html,
  Head,
  Body,
}

#[derive(Default)]
struct Parser<'a> {
  rest: &'a str,
  dom: Dom,
  // A template directs children to a detached document instead of the element itself.
  open: Vec<(NodeId, NodeId)>,
  /// How many open elements have each name, in lowercase, so an end tag without a start tag is
  /// known without a look at each of them.
  open_names: HashMap<Box<str>, usize>,
  document: bool,
  xml_empty_elements: bool,
  declared: Declared<'a>,
  quirks: bool,
  html: Option<NodeId>,
  head: Option<NodeId>,
  body: Option<NodeId>,
}

impl<'a> Parser<'a> {
  fn step(&mut self) {
    let rest = self.rest;
    let end = rest
      .as_bytes()
      .windows(2)
      .position(|pair| matches!(pair, [b'<', b'a'..=b'z' | b'A'..=b'Z' | b'/' | b'!' | b'?']))
      .unwrap_or(rest.len());
    if end != 0 {
      let (text, tail) = rest.split_at(end);
      self.rest = tail;
      self.text(&entities::decode(text, &self.declared));
      return;
    }
    if let Some(comment) = rest.strip_prefix("<!--") {
      self.rest = comment
        .strip_prefix('>')
        .or_else(|| comment.strip_prefix("->"))
        .or_else(|| comment.split_once("-->").map(|(_, tail)| tail))
        .unwrap_or_default();
      self.comment();
    } else if let Some(data) = rest.strip_prefix("<![CDATA[")
      && self.namespace() != Namespace::Html
    {
      let (text, tail) = data.split_once("]]>").unwrap_or((data, ""));
      self.rest = tail;
      self.text(text);
    } else if let Some(declaration) = rest.strip_prefix("<!").or_else(|| rest.strip_prefix("<?")) {
      let (value, tail) = if self.xml_empty_elements
        && let Some((value, declared, tail)) = split_internal_subset(declaration)
      {
        self.declared = declared;
        (value, tail)
      } else {
        declaration.split_once('>').unwrap_or((declaration, ""))
      };
      self.rest = tail;
      if let Some((kind, name)) = value.split_at_checked(7)
        && kind.eq_ignore_ascii_case("doctype")
      {
        if self.html.is_none() {
          self.quirks = !name
            .split_ascii_whitespace()
            .next()
            .is_some_and(|s| s.eq_ignore_ascii_case("html"));
        }
        let id = self.dom.push(NodeData::Doctype);
        self.dom.append_node(Dom::DOCUMENT, id);
      } else {
        self.comment();
      }
    } else {
      let end_tag = rest.starts_with("</");
      self.rest = rest
        .strip_prefix("</")
        .or_else(|| rest.strip_prefix('<'))
        .unwrap_or_default();
      if end_tag && !self.rest.starts_with(|c: char| c.is_ascii_alphabetic()) {
        let (comment, tail) = self.rest.split_once('>').unwrap_or((self.rest, ""));
        self.rest = tail;
        if !comment.is_empty() {
          self.comment();
        }
        return;
      }
      let (name, tail) = split_before(self.rest, is_tag_delimiter);
      self.rest = tail;
      if end_tag {
        self.attributes(None);
        if name.eq_ignore_ascii_case("br") {
          self.start("br", false);
        } else if self
          .open_names
          .get(&*lowercase(name))
          .is_some_and(|&count| count > 0)
          && let Some(i) = self.open.iter().rposition(|&(id, _)| {
            self
              .dom
              .element_name(id)
              .is_some_and(|n| n.local.eq_ignore_ascii_case(name))
          })
        {
          self.close_to(i);
        }
      } else {
        if name.bytes().any(|b| b.is_ascii_uppercase()) {
          self.start(&name.to_ascii_lowercase(), true);
        } else {
          self.start(name, true);
        }
      }
    }
  }

  fn push_open(&mut self, id: NodeId, children: NodeId) {
    if let Some(name) = self.dom.element_name(id) {
      let name = lowercase(&name.local);

      match self.open_names.get_mut(&*name) {
        Some(count) => *count += 1,
        None => {
          self.open_names.insert(name.into(), 1);
        }
      }
    }
    self.open.push((id, children));
  }

  /// Closes the open elements from place `first` on.
  fn close_to(&mut self, first: usize) {
    for (id, _) in self.open.drain(first..) {
      let Some(name) = self.dom.element_name(id) else {
        continue;
      };
      let name = lowercase(&name.local);

      if let Some(count) = self.open_names.get_mut(&*name) {
        *count -= 1;
      }
    }
  }

  fn section_id(&self, kind: Section) -> Option<NodeId> {
    match kind {
      Section::Html => self.html,
      Section::Head => self.head,
      Section::Body => self.body,
    }
  }

  // A document creates its wrappers lazily so comments before the root stay outside it.
  fn section(&mut self, kind: Section) -> NodeId {
    if let Some(id) = self.section_id(kind) {
      return id;
    }
    let (parent, name) = match kind {
      Section::Html => (Dom::DOCUMENT, "html"),
      Section::Head => (self.section(Section::Html), "head"),
      Section::Body => {
        let head = self.section(Section::Head);
        if let Some(i) = self.open.iter().position(|&(id, _)| id == head) {
          self.close_to(i);
        }
        (self.section(Section::Html), "body")
      }
    };
    let id = self.element(parent, Namespace::Html, name);
    match kind {
      Section::Html => self.html = Some(id),
      Section::Head => self.head = Some(id),
      Section::Body => self.body = Some(id),
    }
    id
  }

  fn parent(&mut self, metadata: bool) -> NodeId {
    if let Some(&(id, parent)) = self.open.last()
      && Some(id) != self.head
    {
      return parent;
    }
    if !self.document {
      return Dom::DOCUMENT;
    }
    self.section(if metadata && self.body.is_none() {
      Section::Head
    } else {
      Section::Body
    })
  }

  fn text(&mut self, text: &str) {
    if text.is_empty()
      || (self.document
        && self.body.is_none()
        && self
          .open
          .last()
          .is_none_or(|&(id, _)| Some(id) == self.head)
        && text.bytes().all(|b| b.is_ascii_whitespace()))
    {
      return;
    }
    let parent = self.parent(false);
    self.dom.append_text(parent, text);
  }

  fn comment(&mut self) {
    let parent = self
      .open
      .last()
      .map(|p| p.0)
      .or(self.body)
      .unwrap_or(Dom::DOCUMENT);
    let id = self.dom.push(NodeData::Comment);
    self.dom.append_node(parent, id);
  }

  fn top(&self) -> Option<&ElementName> {
    self
      .open
      .last()
      .and_then(|&(id, _)| self.dom.element_name(id))
  }

  fn namespace(&self) -> Namespace {
    match self.top() {
      Some(n) => match (n.ns, &*n.local) {
        (Namespace::Svg, "foreignObject" | "desc" | "title")
        | (Namespace::MathMl, "mi" | "mo" | "mn" | "ms" | "mtext") => Namespace::Html,
        _ => n.ns,
      },
      None => Namespace::Html,
    }
  }

  fn element(&mut self, parent: NodeId, ns: Namespace, local: &str) -> NodeId {
    let id = self.dom.push(NodeData::Element {
      name: ElementName {
        ns,
        local: local.into(),
      },
      attrs: Vec::new(),
    });
    self.dom.append_node(parent, id);
    id
  }

  fn start(&mut self, name: &str, written: bool) {
    let ns = match (self.namespace(), name) {
      (Namespace::Html, "svg") => Namespace::Svg,
      (Namespace::Html, "math") => Namespace::MathMl,
      (ns, _) => ns,
    };
    let html = ns == Namespace::Html;
    if html {
      let section = match name {
        "html" => Some(Section::Html),
        "head" => Some(Section::Head),
        "body" => Some(Section::Body),
        _ => None,
      };
      if let Some(kind) = section {
        let exists = self.section_id(kind).is_some();
        if !self.document || (kind == Section::Head && exists) {
          self.attributes(None);
          return;
        }
        let id = self.section(kind);
        self.attributes(Some(id));
        if !exists && kind != Section::Html {
          self.push_open(id, id);
        }
        return;
      }
      while let Some(top) = self.top().filter(|n| n.ns == Namespace::Html) {
        match (&*top.local, name) {
          ("p", _) if ENDS_P.contains(&name) || (name == "table" && !self.quirks) => {}
          ("li", "li")
          | ("dt" | "dd", "dt" | "dd")
          | ("option", "option" | "optgroup")
          | ("td" | "th", "td" | "th" | "tr")
          | ("tr", "tr") => {}
          ("table", "td" | "th" | "tr") => {
            self.start("tbody", false);
            continue;
          }
          ("tbody" | "thead" | "tfoot", "td" | "th") => {
            self.start("tr", false);
            continue;
          }
          _ => break,
        }
        self.close_to(self.open.len() - 1);
      }
    }
    let parent = self.parent(HEAD_ELEMENTS.contains(&name));
    let local = if ns == Namespace::Svg {
      svg_element_case(name)
    } else {
      name
    };
    let id = self.element(parent, ns, local);
    let closed = written && self.attributes(Some(id));
    if html && matches!(name, "pre" | "listing" | "textarea") {
      self.rest = self.rest.strip_prefix('\n').unwrap_or(self.rest);
    }
    if html && (RAW_TEXT_ELEMENTS.contains(&name) || matches!(name, "textarea" | "title")) {
      let text = self.raw_text(name);
      if !text.is_empty() {
        if matches!(name, "textarea" | "title") {
          self
            .dom
            .append_text(id, &entities::decode(text, &self.declared));
        } else {
          self.dom.append_text(id, text);
        }
      }
    } else if !(html && VOID_ELEMENTS.contains(&name)
      || closed && (!html || self.xml_empty_elements))
    {
      let children = if html && name == "template" {
        self.dom.push(NodeData::Document)
      } else {
        id
      };
      self.push_open(id, children);
    }
  }

  // Consume even ignored attributes: quoted values can contain '>'.
  fn attributes(&mut self, id: Option<NodeId>) -> bool {
    /// How many attributes are compared one by one before their names go into a set.
    const COMPARED: usize = 16;

    let mut names = HashSet::new();

    loop {
      self.rest = self
        .rest
        .trim_start_matches(|c: char| c.is_ascii_whitespace());
      if let Some(tail) = self.rest.strip_prefix("/>") {
        self.rest = tail;
        return true;
      }
      if let Some(tail) = self.rest.strip_prefix('>') {
        self.rest = tail;
        return false;
      }
      if let Some(tail) = self.rest.strip_prefix('/') {
        self.rest = tail;
        continue;
      }
      let Some(first) = self.rest.chars().next() else {
        return false;
      };
      // An initial '=' belongs to the attribute name.
      let after_first = self.rest.strip_prefix(first).unwrap_or_default();
      let (_, tail) = split_before(after_first, |c| is_tag_delimiter(c) || c == '=');
      let key = split_or_whole(self.rest, self.rest.len() - tail.len()).0;
      self.rest = tail.trim_start_matches(|c: char| c.is_ascii_whitespace());
      let value = if let Some(value) = self.rest.strip_prefix('=') {
        let (value, tail) = split_attribute_value(value);
        self.rest = tail;
        value
      } else {
        ""
      };
      if let Some(id) = id
        && let NodeData::Element { name, attrs } = self.dom.data_mut(id)
      {
        let attr = foreign_attribute(
          name.ns,
          key.to_ascii_lowercase(),
          entities::decode_attribute(value, &self.declared).into_owned(),
        );
        let is_new = if attrs.len() < COMPARED {
          !attrs
            .iter()
            .any(|a| a.ns == attr.ns && a.local == attr.local)
        } else {
          if names.is_empty() {
            names.extend(attrs.iter().map(|a| (a.ns, a.local.clone())));
          }
          names.insert((attr.ns, attr.local.clone()))
        };

        if is_new {
          attrs.push(attr);
        }
      }
    }
  }

  fn raw_text(&mut self, name: &str) -> &'a str {
    let rest = self.rest;
    for (i, _) in rest.match_indices("</") {
      if let Some((candidate, tail)) = rest
        .get(i + 2..)
        .and_then(|s| s.split_at_checked(name.len()))
        && candidate.eq_ignore_ascii_case(name)
        && tail.chars().next().is_none_or(is_tag_delimiter)
      {
        self.rest = tail.split_once('>').map_or("", |(_, after)| after);
        return split_or_whole(rest, i).0;
      }
    }
    self.rest = "";
    rest
  }
}

fn lowercase(name: &str) -> Cow<'_, str> {
  if name.bytes().any(|byte| byte.is_ascii_uppercase()) {
    Cow::Owned(name.to_ascii_lowercase())
  } else {
    Cow::Borrowed(name)
  }
}

/// The parts of a document type declaration at the start of `source` that has an internal subset:
/// what stands before it, its entity declarations, and the source after the declaration.
/// <https://www.w3.org/TR/xml/#NT-doctypedecl>
fn split_internal_subset(source: &str) -> Option<(&str, Declared<'_>, &str)> {
  let (before, subset) = source.split_once('[')?;

  if before.contains('>') {
    return None;
  }

  let mut declared = Declared::default();
  let mut rest = subset;

  loop {
    let index = rest.find(['"', '\'', ']', '<'])?;
    let (_, found) = split_or_whole(rest, index);

    rest = if let Some(comment) = found.strip_prefix("<!--") {
      comment.split_once("-->")?.1
    } else if let Some(tail) = found.strip_prefix(']') {
      return Some((
        before,
        declared,
        tail.split_once('>').map_or("", |(_, tail)| tail),
      ));
    } else if let Some(tail) = found.strip_prefix("<!ENTITY") {
      declared.declare(tail);
      tail
    } else if let Some(tail) = found.strip_prefix('<') {
      tail
    } else {
      let quote = found.chars().next()?;

      found.strip_prefix(quote)?.split_once(quote)?.1
    };
  }
}

fn is_tag_delimiter(character: char) -> bool {
  character.is_ascii_whitespace() || matches!(character, '/' | '>')
}

/// A quoted or unquoted attribute value at the start of `source`, and the source after it.
/// <https://html.spec.whatwg.org/multipage/parsing.html#before-attribute-value-state>
fn split_attribute_value(source: &str) -> (&str, &str) {
  let source = source.trim_start_matches(|character: char| character.is_ascii_whitespace());

  match source.chars().next() {
    Some(quote @ ('"' | '\'')) => {
      let quoted = source.strip_prefix(quote).unwrap_or(source);

      quoted.split_once(quote).unwrap_or((quoted, ""))
    }
    _ => split_before(source, |character| {
      character.is_ascii_whitespace() || character == '>'
    }),
  }
}

/// `text` split before the first character `delimiter` matches, or whole when none does.
fn split_before(text: &str, delimiter: impl Fn(char) -> bool) -> (&str, &str) {
  split_or_whole(text, text.find(delimiter).unwrap_or(text.len()))
}

/// `text` split at byte `index`, or whole when `index` is past its end or inside a character.
fn split_or_whole(text: &str, index: usize) -> (&str, &str) {
  text.split_at_checked(index).unwrap_or((text, ""))
}

/// An attribute of an element in `ns`, with the namespace and casing the tree builder gives it.
/// <https://html.spec.whatwg.org/multipage/parsing.html#adjust-foreign-attributes>
fn foreign_attribute(ns: Namespace, name: String, value: String) -> Attribute {
  let (attribute_ns, local) = if ns == Namespace::Html {
    (AttributeNamespace::None, name)
  } else if let Some(local) = name
    .strip_prefix("xlink:")
    .filter(|local| XLINK_ATTRIBUTES.contains(local))
  {
    (AttributeNamespace::Xlink, local.into())
  } else if let Some(local) = name
    .strip_prefix("xml:")
    .filter(|local| matches!(*local, "lang" | "space"))
  {
    (AttributeNamespace::Xml, local.into())
  } else if name == "xmlns:xlink" {
    (AttributeNamespace::Xmlns, "xlink".into())
  } else if name == "xmlns" {
    (AttributeNamespace::Xmlns, name)
  } else if ns == Namespace::Svg {
    (AttributeNamespace::None, adjust_case(&SVG_ATTRIBUTES, name))
  } else if name == "definitionurl" {
    (AttributeNamespace::None, "definitionURL".into())
  } else {
    (AttributeNamespace::None, name)
  };

  Attribute {
    ns: attribute_ns,
    local: local.into(),
    value: value.into(),
  }
}

/// An SVG element's `name` in the casing the SVG spec gives it, or as is.
pub(super) fn svg_element_case(name: &str) -> &str {
  SVG_ELEMENTS
    .iter()
    .copied()
    .find(|cased| cased.eq_ignore_ascii_case(name))
    .unwrap_or(name)
}

/// An SVG attribute's `name` in the casing the SVG spec gives it, or as is.
#[cfg(feature = "svg")]
pub(crate) fn svg_attribute_case(name: &str) -> &str {
  SVG_ATTRIBUTES
    .iter()
    .copied()
    .find(|cased| cased.eq_ignore_ascii_case(name))
    .unwrap_or(name)
}

/// `name` in the casing `table` lists it in, or as is.
fn adjust_case(table: &[&str], name: String) -> String {
  table
    .iter()
    .find(|cased| cased.eq_ignore_ascii_case(&name))
    .map_or(name, |cased| (*cased).into())
}

/// Elements whose text runs to their end tag without markup or character references.
const RAW_TEXT_ELEMENTS: [&str; 7] = [
  "script", "style", "xmp", "iframe", "noembed", "noframes", "noscript",
];

/// Metadata the tree builder keeps in `<head>` until body content starts.
const HEAD_ELEMENTS: [&str; 7] = [
  "base", "link", "meta", "noscript", "script", "style", "title",
];

/// Start tags that end an open `<p>`, except `table`, which ends it only outside quirks mode.
/// <https://html.spec.whatwg.org/multipage/parsing.html#parsing-main-inbody>
const ENDS_P: [&str; 40] = [
  "address",
  "article",
  "aside",
  "blockquote",
  "center",
  "dd",
  "details",
  "dialog",
  "dir",
  "div",
  "dl",
  "dt",
  "fieldset",
  "figcaption",
  "figure",
  "footer",
  "form",
  "h1",
  "h2",
  "h3",
  "h4",
  "h5",
  "h6",
  "header",
  "hgroup",
  "hr",
  "li",
  "listing",
  "main",
  "menu",
  "nav",
  "ol",
  "p",
  "plaintext",
  "pre",
  "search",
  "section",
  "summary",
  "ul",
  "xmp",
];

const XLINK_ATTRIBUTES: [&str; 7] = [
  "actuate", "arcrole", "href", "role", "show", "title", "type",
];

/// <https://html.spec.whatwg.org/multipage/parsing.html#parsing-main-inforeign>
const SVG_ELEMENTS: [&str; 37] = [
  "altGlyph",
  "altGlyphDef",
  "altGlyphItem",
  "animateColor",
  "animateMotion",
  "animateTransform",
  "clipPath",
  "feBlend",
  "feColorMatrix",
  "feComponentTransfer",
  "feComposite",
  "feConvolveMatrix",
  "feDiffuseLighting",
  "feDisplacementMap",
  "feDistantLight",
  "feDropShadow",
  "feFlood",
  "feFuncA",
  "feFuncB",
  "feFuncG",
  "feFuncR",
  "feGaussianBlur",
  "feImage",
  "feMerge",
  "feMergeNode",
  "feMorphology",
  "feOffset",
  "fePointLight",
  "feSpecularLighting",
  "feSpotLight",
  "feTile",
  "feTurbulence",
  "foreignObject",
  "glyphRef",
  "linearGradient",
  "radialGradient",
  "textPath",
];

/// <https://html.spec.whatwg.org/multipage/parsing.html#adjust-svg-attributes>
const SVG_ATTRIBUTES: [&str; 58] = [
  "attributeName",
  "attributeType",
  "baseFrequency",
  "baseProfile",
  "calcMode",
  "clipPathUnits",
  "diffuseConstant",
  "edgeMode",
  "filterUnits",
  "glyphRef",
  "gradientTransform",
  "gradientUnits",
  "kernelMatrix",
  "kernelUnitLength",
  "keyPoints",
  "keySplines",
  "keyTimes",
  "lengthAdjust",
  "limitingConeAngle",
  "markerHeight",
  "markerUnits",
  "markerWidth",
  "maskContentUnits",
  "maskUnits",
  "numOctaves",
  "pathLength",
  "patternContentUnits",
  "patternTransform",
  "patternUnits",
  "pointsAtX",
  "pointsAtY",
  "pointsAtZ",
  "preserveAlpha",
  "preserveAspectRatio",
  "primitiveUnits",
  "refX",
  "refY",
  "repeatCount",
  "repeatDur",
  "requiredExtensions",
  "requiredFeatures",
  "specularConstant",
  "specularExponent",
  "spreadMethod",
  "startOffset",
  "stdDeviation",
  "stitchTiles",
  "surfaceScale",
  "systemLanguage",
  "tableValues",
  "targetX",
  "targetY",
  "textLength",
  "viewBox",
  "viewTarget",
  "xChannelSelector",
  "yChannelSelector",
  "zoomAndPan",
];

#[cfg(test)]
mod tests {
  use super::{super::dom::NodeRef, ElementName, Namespace, NodeData, VOID_ELEMENTS, parse};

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

  /// `node` and its subtree, as the fragment serialization algorithm writes them.
  /// <https://html.spec.whatwg.org/multipage/parsing.html#serialising-html-fragments>
  fn write_html(out: &mut String, node: NodeRef<'_>, parent: Option<&ElementName>) {
    let is_html = |name: &ElementName, names: &[&str]| {
      name.ns == Namespace::Html && names.contains(&&*name.local)
    };
    let escape = |text: &str| {
      text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\u{a0}', "&nbsp;")
    };
    let mut inside = None;

    match node.data() {
      NodeData::Element { name, attrs, .. } => {
        out.push_str(&format!("<{}", name.local));
        for attr in attrs {
          let value = escape(&attr.value).replace('"', "&quot;");
          out.push_str(&format!(" {}{}=\"{value}\"", attr.prefix(), attr.local));
        }
        out.push('>');
        if is_html(name, &VOID_ELEMENTS) {
          return;
        }
        inside = Some(name);
      }
      NodeData::Text(text) => {
        if parent.is_some_and(|parent| is_html(parent, &UNESCAPED_TEXT_ELEMENTS)) {
          out.push_str(text);
        } else {
          out.push_str(&escape(text));
        }
      }
      NodeData::Doctype => out.push_str("<!DOCTYPE html>"),
      NodeData::Comment => out.push_str("<!---->"),
      NodeData::Document => {}
    }
    for child in node.children() {
      write_html(out, child, inside);
    }
    if let Some(name) = inside {
      out.push_str(&format!("</{}>", name.local));
    }
  }

  fn html(node: NodeRef<'_>) -> String {
    let mut out = String::new();

    write_html(&mut out, node, None);
    out
  }

  fn fragment(source: &str) -> String {
    html(parse(source, false).document())
  }

  fn document(source: &str) -> String {
    html(parse(source, true).document())
  }

  #[test]
  fn decodes_references_as_the_tokenizer_does() {
    assert_eq!(
      fragment("<p>&lt;a&gt; &amp; &#169;&#xA9; &unknown; &amp</p>"),
      "<p>&lt;a&gt; &amp; ©© &amp;unknown; &amp;</p>"
    );
    assert_eq!(
      fragment("<p>a&Tab;b&NewLine;c&nbspd&notit; &#65&#x42 &#0; &#x110000; &#128;</p>"),
      "<p>a\tb\nc&nbsp;d¬it; AB \u{fffd} \u{fffd} €</p>"
    );
    assert_eq!(
      fragment(r#"<a title="&amp=&ampx&amp;x&amp">"#),
      r#"<a title="&amp;amp=&amp;ampx&amp;x&amp;"></a>"#
    );
  }

  #[test]
  fn a_table_ends_a_paragraph_outside_quirks_mode() {
    assert_eq!(fragment("<p>a<table></table>"), "<p>a</p><table></table>");
    assert_eq!(
      document("<!DOCTYPE html><p>a<table></table>"),
      "<!DOCTYPE html><html><head></head><body><p>a</p><table></table></body></html>"
    );
    assert_eq!(
      document("<html><p>a<table></table>"),
      "<html><head></head><body><p>a<table></table></p></body></html>"
    );
  }

  #[test]
  fn a_document_without_content_has_a_body() {
    assert_eq!(
      document("<!DOCTYPE html><title>t</title>"),
      "<!DOCTYPE html><html><head><title>t</title></head><body></body></html>"
    );
  }

  #[test]
  fn reads_every_attribute_syntax() {
    assert_eq!(
      fragment(r#"<div a="1 &quot;2&quot;" b='3' c=4 d data-é=5 a="dup"></div>"#),
      r#"<div a="1 &quot;2&quot;" b="3" c="4" d="" data-é="5"></div>"#
    );
  }

  #[test]
  fn restores_svg_casing_and_xlink() {
    assert_eq!(
      fragment(r##"<svg viewbox="0 0 1 1"><lineargradient id="g"/><use xlink:href="#g"/></svg>"##),
      r##"<svg viewBox="0 0 1 1"><linearGradient id="g"></linearGradient><use xlink:href="#g"></use></svg>"##
    );
  }

  #[test]
  fn foreign_object_returns_to_html() {
    assert_eq!(
      fragment("<svg><foreignObject><div/>x</foreignObject><g/></svg>"),
      "<svg><foreignObject><div>x</div></foreignObject><g></g></svg>"
    );
  }

  #[test]
  fn raw_text_runs_to_its_end_tag() {
    assert_eq!(
      fragment("<script>if (a < b) '</div>'</SCRIPT ><textarea>\n&lt;b&gt;</textarea>"),
      "<script>if (a < b) '</div>'</script><textarea>&lt;b&gt;</textarea>"
    );
  }

  #[test]
  fn start_tags_end_paragraphs_and_list_items() {
    assert_eq!(
      fragment("<p>a<div>b</div><ul><li>c<li>d</ul>"),
      "<p>a</p><div>b</div><ul><li>c</li><li>d</li></ul>"
    );
    assert_eq!(
      fragment("<ul><li><p>a<li>b</ul><dl><dt><p>c<dd>d</dl><details><p>e<summary>f</details>"),
      "<ul><li><p>a</p></li><li>b</li></ul><dl><dt><p>c</p></dt><dd>d</dd></dl><details><p>e</p><summary>f</summary></details>"
    );
  }

  #[test]
  fn rows_imply_a_table_body() {
    assert_eq!(
      fragment("<table><tr><td>a<td>b<tr><td>c</table>"),
      "<table><tbody><tr><td>a</td><td>b</td></tr><tr><td>c</td></tr></tbody></table>"
    );
  }

  #[test]
  fn template_contents_stay_out_of_the_tree() {
    assert_eq!(
      fragment("<template><img src=a></template><p>b</p>"),
      "<template></template><p>b</p>"
    );
  }

  #[test]
  fn a_document_gains_head_and_body() {
    assert_eq!(
      document("<!doctype html>\n<title>t</title>\n<div>a</div>"),
      "<!DOCTYPE html><html><head><title>t</title></head><body><div>a</div></body></html>"
    );
    assert_eq!(
      document("<html lang=en><head><meta charset=utf-8><div>a</div>"),
      r#"<html lang="en"><head><meta charset="utf-8"></head><body><div>a</div></body></html>"#
    );
  }

  #[test]
  fn reads_comments_cdata_and_newlines() {
    assert_eq!(
      fragment("<!---->a<!-->b<svg><![CDATA[<c>]]></svg>\r\nd</br>"),
      "<!---->a<!---->b<svg>&lt;c&gt;</svg>\nd<br>"
    );
  }

  #[test]
  fn closes_what_is_still_open_at_the_end() {
    assert_eq!(fragment("<div><span>a"), "<div><span>a</span></div>");
    assert_eq!(fragment("a < b <3"), "a &lt; b &lt;3");
  }

  #[test]
  fn the_first_of_two_attributes_counts_in_a_long_list() {
    let names: String = (0..40).map(|i| format!(" a{i}=1")).collect();

    assert_eq!(
      fragment(&format!("<p{names} a3=2 a39=2 b=3 b=4>x")),
      fragment(&format!("<p{names} b=3>x"))
    );
  }

  #[test]
  fn an_end_tag_closes_its_element_whatever_the_case() {
    assert_eq!(
      fragment("<svg><linearGradient><stop></lineargradient></b><g></SVG>x"),
      fragment("<svg><linearGradient><stop></stop></linearGradient><g></g></svg>x")
    );
  }
}
