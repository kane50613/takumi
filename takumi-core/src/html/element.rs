//! The element tree: a DOM written as nested objects, read into the [`Dom`] the HTML parser fills,
//! so both build their nodes, presets, and style sheets the same way.

use std::fmt;

use serde::de::{DeserializeSeed, Deserializer, Error, MapAccess, SeqAccess, Visitor};

use super::{
  FromHtmlOptions, ParsedHtml,
  dom::{Dom, Namespace, NodeData, NodeId},
  markup,
};
use crate::layout::node::{ImageSourceInput, ImageSourceVisitor};

/// The `src` prefix of an image an element tree holds the source of, before its index.
pub(crate) const IMAGE_REFERENCE: &str = "takumi-image:";

const ELEMENT_FIELDS: &[&str] = &["tag", "attrs", "style", "children", "html"];

/// Read an element tree into a node tree, its `<style>` elements, and the style sheets it links.
///
/// An element is `{ tag, attrs?, style?, children? }`, its keys in any order, where `style` is CSS
/// declarations and `children` is a child or a list of them. A string child is text, a number is its
/// decimal text, a list is its items in order, `{ html }` is the nodes its markup parses to, and
/// `null` or a boolean is nothing. An attribute value is a string, a number, `true` for an empty
/// value, or `false` or `null` for none, and an `<img>` `src` can also be encoded image bytes or raw
/// RGBA pixels.
pub fn parse_element<'de, D: Deserializer<'de>>(
  deserializer: D,
  options: FromHtmlOptions,
) -> Result<ParsedHtml, D::Error> {
  let mut tree = ElementTree {
    dom: Dom::default(),
    images: Vec::new(),
    max_depth: options.max_depth,
  };

  ChildSeed {
    tree: &mut tree,
    parent: Dom::DOCUMENT,
    depth: 0,
  }
  .deserialize(deserializer)?;

  tree.dom.resolve_namespaces(Dom::DOCUMENT, Namespace::Html);

  ParsedHtml::from_dom(&tree.dom, tree.images, &options).map_err(D::Error::custom)
}

/// The DOM an element tree fills, and the image sources its `src` attributes held.
struct ElementTree {
  dom: Dom,
  images: Vec<ImageSourceInput>,
  max_depth: usize,
}

/// The children of `parent`, `depth` elements below the root.
struct ChildSeed<'t> {
  tree: &'t mut ElementTree,
  parent: NodeId,
  depth: usize,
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
    while seq
      .next_element_seed(ChildSeed {
        tree: &mut *self.tree,
        parent: self.parent,
        depth: self.depth,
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

    while let Some(key) = map.next_key::<Box<str>>()? {
      element_keys |= &*key != "html";

      match &*key {
        "html" => html = Some(map.next_value::<String>()?),
        "tag" => {
          let tag: String = map.next_value()?;

          self.tree.dom.rename_element(id, tag);
        }
        "attrs" => {
          let attrs = map.next_value_seed(AttributesSeed(&mut self.tree.images))?;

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
      return Err(Error::missing_field("tag"));
    }

    Ok(())
  }
}

/// An element's `attrs`, keeping each image source it holds in the list as a reference.
struct AttributesSeed<'i>(&'i mut Vec<ImageSourceInput>);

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

    while let Some(name) = map.next_key::<String>()? {
      if let Some(value) = map.next_value_seed(AttributeValueSeed(&mut *self.0))? {
        attrs.push((name, value));
      }
    }

    Ok(attrs)
  }
}

/// One attribute value as text, or none when the attribute is absent.
struct AttributeValueSeed<'i>(&'i mut Vec<ImageSourceInput>);

impl AttributeValueSeed<'_> {
  /// A reference to `image`, kept in the list.
  fn reference(self, image: ImageSourceInput) -> Option<String> {
    self.0.push(image);

    Some(format!("{IMAGE_REFERENCE}{}", self.0.len() - 1))
  }
}

impl<'de> DeserializeSeed<'de> for AttributeValueSeed<'_> {
  type Value = Option<String>;

  fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
    deserializer.deserialize_any(self)
  }
}

impl<'de> Visitor<'de> for AttributeValueSeed<'_> {
  type Value = Option<String>;

  fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
    formatter.write_str("a string, a number, a boolean, or image data")
  }

  fn visit_str<E: Error>(self, value: &str) -> Result<Self::Value, E> {
    Ok(Some(value.into()))
  }

  fn visit_string<E: Error>(self, value: String) -> Result<Self::Value, E> {
    Ok(Some(value))
  }

  fn visit_i64<E: Error>(self, number: i64) -> Result<Self::Value, E> {
    Ok(Some(number.to_string()))
  }

  fn visit_u64<E: Error>(self, number: u64) -> Result<Self::Value, E> {
    Ok(Some(number.to_string()))
  }

  fn visit_f64<E: Error>(self, number: f64) -> Result<Self::Value, E> {
    Ok(Some(number.to_string()))
  }

  fn visit_bool<E: Error>(self, present: bool) -> Result<Self::Value, E> {
    Ok(present.then(String::new))
  }

  fn visit_none<E: Error>(self) -> Result<Self::Value, E> {
    Ok(None)
  }

  fn visit_unit<E: Error>(self) -> Result<Self::Value, E> {
    Ok(None)
  }

  fn visit_bytes<E: Error>(self, bytes: &[u8]) -> Result<Self::Value, E> {
    let image = ImageSourceVisitor.visit_bytes(bytes)?;

    Ok(self.reference(image))
  }

  fn visit_byte_buf<E: Error>(self, bytes: Vec<u8>) -> Result<Self::Value, E> {
    let image = ImageSourceVisitor.visit_byte_buf(bytes)?;

    Ok(self.reference(image))
  }

  fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
    let image = ImageSourceVisitor.visit_seq(seq)?;

    Ok(self.reference(image))
  }

  fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
    let image = ImageSourceVisitor.visit_map(map)?;

    Ok(self.reference(image))
  }
}

#[cfg(test)]
#[path = "element_tests.rs"]
mod tests;
