//! The element tree: a DOM written as nested objects, read into the [`Dom`] the HTML parser fills,
//! so both build their nodes, presets, and style sheets the same way, and written from that DOM.

use std::{
  borrow::Cow,
  collections::{HashMap, HashSet},
  fmt,
};

use serde::{
  Serialize, Serializer,
  de::{DeserializeSeed, Deserializer, Error, IgnoredAny, MapAccess, SeqAccess, Visitor},
  ser::SerializeMap,
};

use super::{
  FromHtmlOptions, HtmlError, ParsedHtml,
  dom::{Attribute, AttributeNamespace, Dom, ElementName, Namespace, NodeData, NodeId, NodeRef},
  markup, parse_dom,
};
use crate::layout::node::{ImageSourceInput, ImageSourceVisitor};

const ELEMENT_FIELDS: &[&str] = &["tagName", "attributes", "style", "children", "html"];

/// Read an element tree into a node tree, its `<style>` elements, and the style sheets it links.
///
/// An element is `{ tagName, attributes?, style?, children? }`, its keys in any order, and
/// `{ children }` alone is a fragment whose children take its place. In an element, `style` is CSS
/// declarations and `children` is a child or a list of them. A string child is text, a number is
/// its decimal text, a list is its items in order, `{ html }` is the nodes its markup parses to,
/// and `null` or a boolean is nothing. An attribute value is a string, a number, `true` for an
/// empty value, or `false` or `null` for none, and an `<img>` `src` can also be encoded image bytes
/// or raw RGBA pixels.
pub fn parse_element<'de, D: Deserializer<'de>>(
  deserializer: D,
  options: FromHtmlOptions,
) -> Result<ParsedHtml, D::Error> {
  let mut tree = TreeReader {
    dom: Dom::default(),
    images: HashMap::new(),
    max_depth: options.max_depth,
  };

  ChildSeed {
    tree: &mut tree,
    parent: Dom::DOCUMENT,
    depth: 0,
    nesting: 0,
  }
  .deserialize(deserializer)?;

  tree.dom.resolve_namespaces(Dom::DOCUMENT, Namespace::Html);

  ParsedHtml::from_dom(&tree.dom, tree.images, &options).map_err(D::Error::custom)
}

/// HTML markup as the element tree [`parse_element`] reads back into the same DOM, so the tree
/// builds the nodes and style sheets the markup builds.
///
/// It serializes as one child, or a fragment `{ children }` when the markup has another number at
/// its top: an element is `{ tagName, attributes?, style?, children? }` with `children` always a
/// list, and text is a string. The doctype and comments, which build nothing, are left out, apart
/// from a comment between two texts, which stays as an `{ html }` child so the texts stay two text
/// nodes. White space before the first top-level child and after the last is dropped, as building
/// drops it.
pub struct ElementTree {
  dom: Dom,
}

impl ElementTree {
  /// Parse HTML markup as [`parse_html`](super::parse_html) parses it, as a document or a fragment
  /// as `options` pick. Fails when elements nest deeper than `options` allow, or when a tag or
  /// attribute name holds a character the tokenizer keeps but an element tree refuses.
  pub fn from_html(source: &str, options: FromHtmlOptions) -> Result<Self, HtmlError> {
    let dom = parse_dom(source, &options);
    let mut pending: Vec<_> = dom.document().children().map(|node| (node, 0)).collect();

    while let Some((node, depth)) = pending.pop() {
      let NodeData::Element { name, attrs } = node.data() else {
        continue;
      };

      if depth >= options.max_depth {
        return Err(HtmlError::MaxDepthExceeded(options.max_depth));
      }

      if !is_tag_name(&name.local) {
        return Err(HtmlError::UnrepresentableName(name.local.clone()));
      }

      if let Some(attr) = attrs
        .iter()
        .find(|attr| !is_attribute_name(&attr.qualified_name()))
      {
        return Err(HtmlError::UnrepresentableName(attr.qualified_name().into()));
      }

      pending.extend(node.children().map(|child| (child, depth + 1)));
    }

    Ok(Self { dom })
  }
}

impl Serialize for ElementTree {
  fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
    let mut nodes: Vec<_> = self.dom.document().children().collect();
    // Building drops the comments and white space text that start or end the top level.
    let builds_nothing = |node: &NodeRef<'_>| match node.data() {
      NodeData::Text(text) => text.trim().is_empty(),
      NodeData::Element { .. } => false,
      NodeData::Document | NodeData::Doctype { .. } | NodeData::Comment(_) => true,
    };

    while nodes.first().is_some_and(builds_nothing) {
      nodes.remove(0);
    }

    while nodes.last().is_some_and(builds_nothing) {
      nodes.pop();
    }

    match TreeChild::children_of(nodes).as_slice() {
      [root] => root.serialize(serializer),
      roots => {
        let mut fragment = serializer.serialize_map(Some(1))?;

        fragment.serialize_entry("children", roots)?;
        fragment.end()
      }
    }
  }
}

/// A child an element tree writes: text, an element of the DOM, or a comment.
enum TreeChild<'a> {
  Text(Cow<'a, str>),
  Element {
    node: NodeRef<'a>,
    name: &'a ElementName,
    attrs: &'a [Attribute],
  },
  Comment(&'a str),
}

impl<'a> TreeChild<'a> {
  /// The texts and elements among `nodes`, adjacent text merged as reading merges it. A comment
  /// stays only between two texts, which build two text nodes, as an `html` child that keeps them
  /// apart when read.
  fn children_of(nodes: impl IntoIterator<Item = NodeRef<'a>>) -> Vec<Self> {
    let mut children: Vec<Self> = Vec::new();
    let mut comment = None;

    for node in nodes {
      match node.data() {
        NodeData::Text(text) => {
          let separated = comment.take();

          match children.last_mut() {
            Some(Self::Text(last)) if separated.is_none() => last.to_mut().push_str(text),
            Some(Self::Text(_)) => {
              children.extend(separated.map(Self::Comment));
              children.push(Self::Text(Cow::Borrowed(text)));
            }
            _ => children.push(Self::Text(Cow::Borrowed(text))),
          }
        }
        NodeData::Element { name, attrs } => {
          comment = None;
          children.push(Self::Element { node, name, attrs });
        }
        NodeData::Comment(data) => comment = comment.or(Some(&**data)),
        NodeData::Document | NodeData::Doctype { .. } => {}
      }
    }

    children
  }
}

impl Serialize for TreeChild<'_> {
  fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
    let (node, name, attrs) = match self {
      Self::Text(text) => return serializer.serialize_str(text),
      Self::Comment(data) => {
        let mut map = serializer.serialize_map(Some(1))?;

        map.serialize_entry("html", &format!("<!--{data}-->"))?;

        return map.end();
      }
      Self::Element { node, name, attrs } => (*node, *name, *attrs),
    };
    let style = attrs.iter().find(|attr| is_style(attr));
    let children = Self::children_of(node.children());
    let mut map = serializer.serialize_map(None)?;

    map.serialize_entry("tagName", &*name.local)?;

    if attrs.iter().any(|attr| !is_style(attr)) {
      map.serialize_entry("attributes", &TreeAttributes(attrs))?;
    }

    if let Some(style) = style {
      map.serialize_entry("style", &*style.value)?;
    }

    if !children.is_empty() {
      map.serialize_entry("children", &children)?;
    }

    map.end()
  }
}

/// An element's attributes but `style`, under the names markup writes.
struct TreeAttributes<'a>(&'a [Attribute]);

impl Serialize for TreeAttributes<'_> {
  fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_map(
      self
        .0
        .iter()
        .filter(|attr| !is_style(attr))
        .map(|attr| (attr.qualified_name(), &*attr.value)),
    )
  }
}

/// Whether `attr` is the `style` attribute, which an element tree holds in its own key.
fn is_style(attr: &Attribute) -> bool {
  attr.ns == AttributeNamespace::None && &*attr.local == "style"
}

/// The DOM an element tree fills, and the image data its elements' `src` attributes held.
struct TreeReader {
  dom: Dom,
  images: HashMap<NodeId, ImageSourceInput>,
  max_depth: usize,
}

/// The children of `parent`, `depth` elements below the root.
/// The children of `parent`, `depth` elements below the root and inside `nesting` elements and
/// lists, which bounds how deep reading recurses.
struct ChildSeed<'t> {
  tree: &'t mut TreeReader,
  parent: NodeId,
  depth: usize,
  nesting: usize,
}

impl ChildSeed<'_> {
  /// Fails once elements and lists together nest deeper than twice the element limit, which an
  /// element holding its children in a list reaches only with elements past the limit too.
  fn enter<E: Error>(&self) -> Result<usize, E> {
    let limit = self.tree.max_depth.saturating_mul(2);

    if self.nesting >= limit {
      return Err(E::custom(format_args!(
        "elements and lists nest deeper than {limit} levels"
      )));
    }

    Ok(self.nesting + 1)
  }
}

impl<'de> DeserializeSeed<'de> for ChildSeed<'_> {
  type Value = ();

  fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
    deserializer.deserialize_any(self)
  }
}

impl<'de> Visitor<'de> for ChildSeed<'_> {
  type Value = ();

  fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
    formatter.write_str("an element, a string, or a list of them")
  }

  fn visit_str<E: Error>(self, text: &str) -> Result<(), E> {
    self.tree.dom.append_text(self.parent, text);
    Ok(())
  }

  fn visit_i64<E: Error>(self, number: i64) -> Result<(), E> {
    self.visit_str(&number.to_string())
  }

  fn visit_u64<E: Error>(self, number: u64) -> Result<(), E> {
    self.visit_str(&number.to_string())
  }

  fn visit_f64<E: Error>(self, number: f64) -> Result<(), E> {
    self.visit_str(&number.to_string())
  }

  fn visit_bool<E: Error>(self, _: bool) -> Result<(), E> {
    Ok(())
  }

  fn visit_none<E: Error>(self) -> Result<(), E> {
    Ok(())
  }

  fn visit_unit<E: Error>(self) -> Result<(), E> {
    Ok(())
  }

  fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
    let nesting = self.enter()?;

    while seq
      .next_element_seed(ChildSeed {
        tree: &mut *self.tree,
        parent: self.parent,
        depth: self.depth,
        nesting,
      })?
      .is_some()
    {}

    Ok(())
  }

  fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
    if self.depth >= self.tree.max_depth {
      return Err(Error::custom(format_args!(
        "elements nest deeper than {} levels",
        self.tree.max_depth
      )));
    }

    let nesting = self.enter()?;

    // The tag and namespace are unknown until read, so the element opens untagged in HTML and
    // `Dom::resolve_namespaces` names it once the whole tree is read.
    let id = self.tree.dom.push(NodeData::element(
      Namespace::Html,
      String::new(),
      Vec::new(),
    ));

    self.tree.dom.append_node(self.parent, id);

    let mut html = None;
    let mut element_keys = false;
    let mut children = false;
    let mut element_only_keys = false;

    while let Some(key) = map.next_key::<Box<str>>()? {
      element_keys |= &*key != "html";
      children |= &*key == "children";
      element_only_keys |= matches!(&*key, "attributes" | "style");

      match &*key {
        "html" => html = Some(map.next_value::<String>()?),
        "tagName" => {
          let tag: String = map.next_value()?;

          if tag.is_empty() {
            return Err(Error::missing_field("tagName"));
          }

          if !is_tag_name(&tag) {
            return Err(Error::custom(format_args!("`{tag}` is not a tag name")));
          }

          self.tree.dom.rename_element(id, tag);
        }
        "attributes" => {
          let attrs = map.next_value_seed(AttributesSeed {
            images: &mut self.tree.images,
            element: id,
          })?;

          self.tree.dom.add_attributes(id, attrs);
        }
        "style" => {
          if let Some(style) = map.next_value::<Option<String>>()? {
            self
              .tree
              .dom
              .add_attributes(id, vec![("style".into(), style)]);
          }
        }
        "children" => {
          map.next_value_seed(ChildSeed {
            tree: &mut *self.tree,
            parent: id,
            depth: self.depth + 1,
            nesting,
          })?;
        }
        _ => return Err(Error::unknown_field(&key, ELEMENT_FIELDS)),
      }
    }

    if let Some(html) = html {
      if element_keys {
        return Err(Error::custom("an `html` child has no other keys"));
      }

      // The element opened for the object was never one, so the markup's nodes take its place.
      self.tree.dom.remove_last_child(self.parent);
      self
        .tree
        .dom
        .graft(self.parent, &markup::parse(&html, false), Dom::DOCUMENT);

      return Ok(());
    }

    if self
      .tree
      .dom
      .element_name(id)
      .is_none_or(|name| name.local.is_empty())
    {
      if children && !element_only_keys {
        self.tree.dom.unwrap_last_child(self.parent);

        return Ok(());
      }

      return Err(Error::missing_field("tagName"));
    }

    Ok(())
  }
}

/// An element's `attributes`, keeping the image data its `src` holds with the element instead of as
/// text, so no attribute value can name it.
struct AttributesSeed<'i> {
  images: &'i mut HashMap<NodeId, ImageSourceInput>,
  element: NodeId,
}

impl<'de> DeserializeSeed<'de> for AttributesSeed<'_> {
  type Value = Vec<(String, String)>;

  fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
    deserializer.deserialize_option(self)
  }
}

impl<'de> Visitor<'de> for AttributesSeed<'_> {
  type Value = Vec<(String, String)>;

  fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
    formatter.write_str("an attributes map")
  }

  fn visit_none<E: Error>(self) -> Result<Self::Value, E> {
    Ok(Vec::new())
  }

  fn visit_unit<E: Error>(self) -> Result<Self::Value, E> {
    Ok(Vec::new())
  }

  fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
    deserializer.deserialize_map(self)
  }

  fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
    let mut attrs = Vec::with_capacity(map.size_hint().unwrap_or(0));
    let mut seen = HashSet::new();

    while let Some(name) = map.next_key::<String>()? {
      // A name that repeats in any case keeps its first value, as the tokenizer keeps it.
      if !seen.insert(name.to_ascii_lowercase()) {
        map.next_value::<IgnoredAny>()?;
        continue;
      }

      if !is_attribute_name(&name) {
        return Err(Error::custom(format_args!(
          "`{name}` is not an attribute name"
        )));
      }

      if name.eq_ignore_ascii_case("style") {
        return Err(Error::custom(
          "an element's inline style goes in its `style` key, not in `attributes`",
        ));
      }

      match map.next_value_seed(AttributeValueSeed)? {
        AttributeValue::Text(value) => attrs.push((name, value)),
        AttributeValue::Absent => {}
        AttributeValue::Image(image) if name.eq_ignore_ascii_case("src") => {
          self.images.insert(self.element, image);
        }
        AttributeValue::Image(_) => {
          return Err(Error::custom(format_args!(
            "`{name}` holds image data, which only `src` takes"
          )));
        }
      }
    }

    Ok(attrs)
  }
}

/// What an attribute value reads as.
enum AttributeValue {
  Text(String),
  Image(ImageSourceInput),
  Absent,
}

/// One attribute value: text, image data, or absent.
struct AttributeValueSeed;

impl<'de> DeserializeSeed<'de> for AttributeValueSeed {
  type Value = AttributeValue;

  fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
    deserializer.deserialize_any(self)
  }
}

impl<'de> Visitor<'de> for AttributeValueSeed {
  type Value = AttributeValue;

  fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
    formatter.write_str("a string, a number, a boolean, or image data")
  }

  fn visit_str<E: Error>(self, value: &str) -> Result<Self::Value, E> {
    Ok(AttributeValue::Text(value.into()))
  }

  fn visit_string<E: Error>(self, value: String) -> Result<Self::Value, E> {
    Ok(AttributeValue::Text(value))
  }

  fn visit_i64<E: Error>(self, number: i64) -> Result<Self::Value, E> {
    Ok(AttributeValue::Text(number.to_string()))
  }

  fn visit_u64<E: Error>(self, number: u64) -> Result<Self::Value, E> {
    Ok(AttributeValue::Text(number.to_string()))
  }

  fn visit_f64<E: Error>(self, number: f64) -> Result<Self::Value, E> {
    Ok(AttributeValue::Text(number.to_string()))
  }

  fn visit_bool<E: Error>(self, present: bool) -> Result<Self::Value, E> {
    Ok(if present {
      AttributeValue::Text(String::new())
    } else {
      AttributeValue::Absent
    })
  }

  fn visit_none<E: Error>(self) -> Result<Self::Value, E> {
    Ok(AttributeValue::Absent)
  }

  fn visit_unit<E: Error>(self) -> Result<Self::Value, E> {
    Ok(AttributeValue::Absent)
  }

  fn visit_bytes<E: Error>(self, bytes: &[u8]) -> Result<Self::Value, E> {
    ImageSourceVisitor
      .visit_bytes(bytes)
      .map(AttributeValue::Image)
  }

  fn visit_byte_buf<E: Error>(self, bytes: Vec<u8>) -> Result<Self::Value, E> {
    ImageSourceVisitor
      .visit_byte_buf(bytes)
      .map(AttributeValue::Image)
  }

  fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
    ImageSourceVisitor.visit_seq(seq).map(AttributeValue::Image)
  }

  fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
    ImageSourceVisitor.visit_map(map).map(AttributeValue::Image)
  }
}

/// Whether `name` is a name an HTML tag can have: an ASCII letter, then no character that ends a
/// tag name in the tokenizer. <https://html.spec.whatwg.org/multipage/parsing.html#tag-open-state>
fn is_tag_name(name: &str) -> bool {
  name.starts_with(|first: char| first.is_ascii_alphabetic()) && !name.contains(ends_a_name)
}

/// Whether `name` is a name an HTML attribute can have: not empty, and no character that ends an
/// attribute name in the tokenizer.
/// <https://html.spec.whatwg.org/multipage/parsing.html#attribute-name-state>
fn is_attribute_name(name: &str) -> bool {
  !name.is_empty() && !name.contains(ends_a_name)
}

/// Whether the tokenizer ends a tag or attribute name at `character`, or never reads it in one.
fn ends_a_name(character: char) -> bool {
  character.is_ascii_whitespace()
    || character.is_control()
    || matches!(character, '/' | '>' | '<' | '=' | '"' | '\'')
}

#[cfg(test)]
#[path = "element_tests.rs"]
mod tests;
