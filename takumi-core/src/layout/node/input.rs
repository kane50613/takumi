use std::{fmt, sync::Arc};

use serde::{
  Deserialize, Deserializer,
  de::{
    DeserializeSeed, Error, IgnoredAny, MapAccess, SeqAccess, Visitor, value::MapAccessDeserializer,
  },
};

use crate::{
  diagnostics::Warnings,
  layout::node::{
    ImageData, ImageSourceInput, MAXIMUM_DOM_TREE_DEPTH, Name, Names, Node, NodeKind, NodeMetadata,
    RgbaImage, Tag, TextData, sorted_attributes,
  },
  style::{Lang, ParsedValues, Style, StyleEntries},
};

impl<'de> Deserialize<'de> for Node {
  fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
    Warnings::logged(|warnings| Node::deserialize_with_warnings(deserializer, warnings))
  }
}

impl Node {
  /// Read a node tree and give its style diagnostics to this call.
  pub fn deserialize_with_warnings<'de, D: Deserializer<'de>>(
    deserializer: D,
    warnings: &Warnings,
  ) -> Result<Self, D::Error> {
    NodeSeed {
      depth: 0,
      tree: &mut TreeInput::new(warnings),
    }
    .deserialize(deserializer)
  }
}

impl<'de> Deserialize<'de> for ImageSourceInput {
  fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
    deserializer.deserialize_any(ImageSourceVisitor)
  }
}

/// An image source: a URL, the encoded bytes, or an object of raw RGBA pixels.
struct ImageSourceVisitor;

impl<'de> Visitor<'de> for ImageSourceVisitor {
  type Value = ImageSourceInput;

  fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
    formatter.write_str("a URL, image bytes, or raw RGBA pixels")
  }

  fn visit_str<E: Error>(self, url: &str) -> Result<Self::Value, E> {
    Ok(ImageSourceInput::from_src(url.into()))
  }

  fn visit_bytes<E: Error>(self, bytes: &[u8]) -> Result<Self::Value, E> {
    Ok(ImageSourceInput::Buffer(bytes.to_vec()))
  }

  fn visit_byte_buf<E: Error>(self, bytes: Vec<u8>) -> Result<Self::Value, E> {
    Ok(ImageSourceInput::Buffer(bytes))
  }

  fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
    let mut bytes = Vec::new();

    while let Some(byte) = seq.next_element()? {
      bytes.push(byte);
    }

    Ok(ImageSourceInput::Buffer(bytes))
  }

  fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
    RgbaImage::deserialize(MapAccessDeserializer::new(map)).map(ImageSourceInput::Rgba)
  }
}

impl<'de> Deserialize<'de> for NodeKind {
  fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
    Warnings::logged(|warnings| {
      deserializer
        .deserialize_map(NodeVisitor {
          reads_metadata: false,
          depth: 0,
          tree: &mut TreeInput::new(warnings),
        })
        .map(|(_, kind)| kind)
    })
  }
}

/// What a node tree's nodes share as they are read.
struct TreeInput<'w> {
  warnings: &'w Warnings,
  /// The element and attribute names read so far.
  names: Names,
  /// The CSS values its styles parsed so far.
  values: ParsedValues,
}

impl<'w> TreeInput<'w> {
  fn new(warnings: &'w Warnings) -> Self {
    Self {
      warnings,
      names: Names::default(),
      values: ParsedValues::default(),
    }
  }

  /// The style object `deserializer` holds, reporting what it drops.
  fn style<'de, D: Deserializer<'de>>(&mut self, deserializer: D) -> Result<Arc<Style>, D::Error> {
    let style = self.values.style(StyleEntries::deserialize(deserializer)?);

    self.warnings.replay(&style.declarations.warnings);
    Ok(style)
  }
}

/// A node `depth` levels below the root, refused past [`MAXIMUM_DOM_TREE_DEPTH`].
struct NodeSeed<'n, 'w> {
  depth: usize,
  tree: &'n mut TreeInput<'w>,
}

impl<'de> DeserializeSeed<'de> for NodeSeed<'_, '_> {
  type Value = Node;

  fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Node, D::Error> {
    if self.depth >= MAXIMUM_DOM_TREE_DEPTH {
      return Err(Error::custom(format_args!(
        "nodes nest deeper than {MAXIMUM_DOM_TREE_DEPTH} levels"
      )));
    }

    let (metadata, kind) = deserializer.deserialize_map(NodeVisitor {
      reads_metadata: true,
      depth: self.depth,
      tree: &mut *self.tree,
    })?;

    Ok(Node { metadata, kind })
  }
}

/// A container's children, one level below it: absent, `null`, or a list.
struct Children<'n, 'w> {
  depth: usize,
  tree: &'n mut TreeInput<'w>,
}

impl<'de> DeserializeSeed<'de> for Children<'_, '_> {
  type Value = Option<Vec<Node>>;

  fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
    deserializer.deserialize_option(self)
  }
}

impl<'de> Visitor<'de> for Children<'_, '_> {
  type Value = Option<Vec<Node>>;

  fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
    formatter.write_str("a sequence")
  }

  fn visit_none<E: Error>(self) -> Result<Self::Value, E> {
    Ok(None)
  }

  fn visit_unit<E: Error>(self) -> Result<Self::Value, E> {
    Ok(None)
  }

  fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
    deserializer.deserialize_seq(self)
  }

  fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
    let mut children = Vec::new();

    while let Some(child) = seq.next_element_seed(NodeSeed {
      depth: self.depth,
      tree: self.tree,
    })? {
      children.push(child);
    }

    Ok(Some(children))
  }
}

struct PresetSeed<'n, 'w>(&'n mut TreeInput<'w>);

impl<'de> DeserializeSeed<'de> for PresetSeed<'_, '_> {
  type Value = Option<Arc<Style>>;

  fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
    deserializer.deserialize_any(self)
  }
}

impl<'de> Visitor<'de> for PresetSeed<'_, '_> {
  type Value = Option<Arc<Style>>;

  fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
    formatter.write_str("a preset name or style object")
  }

  fn visit_unit<E: Error>(self) -> Result<Self::Value, E> {
    Ok(None)
  }

  fn visit_none<E: Error>(self) -> Result<Self::Value, E> {
    Ok(None)
  }

  #[cfg(feature = "html")]
  fn visit_str<E: Error>(self, tag: &str) -> Result<Self::Value, E> {
    crate::html::jsx_preset(tag)
      .cloned()
      .map(Some)
      .ok_or_else(|| E::custom("unknown preset"))
  }

  fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
    self.0.style(MapAccessDeserializer::new(map)).map(Some)
  }
}

/// A node's `style`: absent, `null`, or a style object.
struct OptionalStyle<'n, 'w>(&'n mut TreeInput<'w>);

impl<'de> DeserializeSeed<'de> for OptionalStyle<'_, '_> {
  type Value = Option<Arc<Style>>;

  fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
    deserializer.deserialize_option(self)
  }
}

impl<'de> Visitor<'de> for OptionalStyle<'_, '_> {
  type Value = Option<Arc<Style>>;

  fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
    formatter.write_str("a style object")
  }

  fn visit_none<E: Error>(self) -> Result<Self::Value, E> {
    Ok(None)
  }

  fn visit_unit<E: Error>(self) -> Result<Self::Value, E> {
    Ok(None)
  }

  fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
    self.0.style(deserializer).map(Some)
  }
}

/// A node's `attributes`: absent, `null`, or a string-to-string map.
struct OptionalAttributes<'n>(&'n mut Names);

impl<'de> DeserializeSeed<'de> for OptionalAttributes<'_> {
  type Value = Option<Box<[(Name, Box<str>)]>>;

  fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
    deserializer.deserialize_option(self)
  }
}

impl<'de> Visitor<'de> for OptionalAttributes<'_> {
  type Value = Option<Box<[(Name, Box<str>)]>>;

  fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
    formatter.write_str("an attributes map")
  }

  fn visit_none<E: Error>(self) -> Result<Self::Value, E> {
    Ok(None)
  }

  fn visit_unit<E: Error>(self) -> Result<Self::Value, E> {
    Ok(None)
  }

  fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
    deserializer.deserialize_map(self)
  }

  fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
    let mut attributes = Vec::new();

    while let Some((name, value)) = map.next_entry::<Box<str>, Box<str>>()? {
      attributes.push((self.0.get(&name), value));
    }

    Ok(Some(sorted_attributes(attributes)))
  }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(field_identifier, rename_all = "camelCase")]
enum NodeField {
  Type,
  Children,
  Text,
  Src,
  Width,
  Height,
  TagName,
  ClassName,
  Id,
  Attributes,
  Preset,
  Style,
  Tw,
  Dir,
  Lang,
  #[serde(other)]
  Other,
}

impl NodeField {
  /// Whether the key belongs to [`NodeMetadata`] rather than to a node type.
  fn is_metadata(self) -> bool {
    matches!(
      self,
      Self::TagName
        | Self::ClassName
        | Self::Id
        | Self::Attributes
        | Self::Preset
        | Self::Style
        | Self::Tw
        | Self::Dir
        | Self::Lang
    )
  }
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
enum NodeType {
  Container,
  Image,
  Text,
}

struct NodeVisitor<'n, 'w> {
  /// Whether metadata keys are read, or skipped unread as a bare [`NodeKind`] ignores them.
  reads_metadata: bool,
  /// How many levels below the root the node sits.
  depth: usize,
  /// The tree's element and attribute names read so far.
  tree: &'n mut TreeInput<'w>,
}

impl<'de> Visitor<'de> for NodeVisitor<'_, '_> {
  type Value = (NodeMetadata, NodeKind);

  fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
    formatter.write_str("a node")
  }

  fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
    let mut fields = NodeFields::default();

    while let Some(field) = map.next_key::<NodeField>()? {
      // Once `type` is read, a key another node type owns is skipped unread.
      let owns = |kind: NodeType| fields.node_type.is_none_or(|known| known == kind);

      match field {
        _ if field.is_metadata() && !self.reads_metadata => {
          map.next_value::<IgnoredAny>()?;
        }
        NodeField::Type => fields.node_type = Some(map.next_value()?),
        NodeField::Children if owns(NodeType::Container) => {
          fields.children = map.next_value_seed(Children {
            depth: self.depth + 1,
            tree: &mut *self.tree,
          })?;
        }
        NodeField::Text if owns(NodeType::Text) => fields.text = Some(map.next_value()?),
        NodeField::Src if owns(NodeType::Image) => fields.src = Some(map.next_value()?),
        NodeField::Width if owns(NodeType::Image) => fields.width = map.next_value()?,
        NodeField::Height if owns(NodeType::Image) => fields.height = map.next_value()?,
        NodeField::TagName => {
          fields.metadata.tag = map
            .next_value::<Option<Box<str>>>()?
            .map(|name| Tag::new(self.tree.names.get(&name)));
        }
        NodeField::ClassName => fields.metadata.class_name = map.next_value()?,
        NodeField::Id => fields.metadata.id = map.next_value()?,
        NodeField::Attributes => {
          fields.metadata.attributes =
            map.next_value_seed(OptionalAttributes(&mut self.tree.names))?;
        }
        NodeField::Preset => {
          fields.metadata.preset = map.next_value_seed(PresetSeed(self.tree))?;
        }
        NodeField::Style => {
          fields.metadata.style = map.next_value_seed(OptionalStyle(self.tree))?;
        }
        NodeField::Tw => fields.metadata.tw = map.next_value()?,
        NodeField::Dir => fields.metadata.dir = map.next_value()?,
        NodeField::Lang => fields.lang = map.next_value::<Option<Box<str>>>()?,
        _ => {
          map.next_value::<IgnoredAny>()?;
        }
      }
    }

    fields
      .into_node(&mut self.tree.names)
      .map_err(Error::missing_field)
  }
}

/// What the keys of a node object set.
#[derive(Default)]
struct NodeFields {
  node_type: Option<NodeType>,
  metadata: NodeMetadata,
  children: Option<Vec<Node>>,
  text: Option<String>,
  src: Option<ImageSourceInput>,
  width: Option<f32>,
  height: Option<f32>,
  lang: Option<Box<str>>,
}

impl NodeFields {
  /// The node they make, or the key it lacks.
  fn into_node(mut self, names: &mut Names) -> Result<(NodeMetadata, NodeKind), &'static str> {
    if let Some(text) = self.lang {
      let (lang, keeps_text) = Lang::from_attribute(&text);
      let has_lang_attribute = self
        .metadata
        .attributes
        .iter()
        .flatten()
        .any(|(name, _)| name.as_ref() == "lang");

      self.metadata.lang = lang;
      if keeps_text && !has_lang_attribute {
        self.metadata.attributes = Some(
          self
            .metadata
            .attributes
            .take()
            .into_iter()
            .flatten()
            .chain([(names.get("lang"), text)])
            .collect(),
        );
      }
    }

    let kind = match self.node_type.ok_or("type")? {
      NodeType::Container => NodeKind::Container {
        children: self.children.unwrap_or_default(),
      },
      NodeType::Image => NodeKind::Image(ImageData {
        src: self.src.ok_or("src")?,
        width: self.width,
        height: self.height,
      }),
      NodeType::Text => NodeKind::Text(TextData {
        text: self.text.ok_or("text")?,
      }),
    };

    Ok((self.metadata, kind))
  }
}

#[cfg(test)]
mod tests {
  use std::{sync::Arc, thread};

  use serde_json::{from_str, from_value, json};

  use crate::{
    layout::node::{MAXIMUM_DOM_TREE_DEPTH, Node, NodeKind},
    style::{Lang, Style},
  };

  #[cfg(feature = "html")]
  #[test]
  fn only_an_explicit_preset_styles_a_tag() {
    let node = |preset| {
      from_value::<Node>(json!({"type":"container", "tagName":"div", "preset":preset})).unwrap()
    };
    assert!(node(json!(null)).metadata.preset.is_none());
    let bare: Node = from_str(r#"{"type":"container","tagName":"div"}"#).unwrap();
    assert!(bare.metadata.preset.is_none());
    assert_eq!(
      node(json!("div")).metadata.preset,
      node(json!({"display":"block"})).metadata.preset
    );
    assert!(from_str::<Node>(r#"{"type":"container","style":"div"}"#).is_err());
  }

  fn error(value: serde_json::Value) -> String {
    from_value::<Node>(value).unwrap_err().to_string()
  }

  #[test]
  fn a_repeated_style_value_reads_as_it_does_alone() {
    let styles = [
      json!({ "fontSize": 13, "margin": "1px 2px", "color": "red" }),
      json!({ "fontSize": 13.0, "padding": "1px 2px", "color": "red" }),
      json!({ "fontSize": 13, "margin": "1px 2px", "padding": "1px 2px" }),
    ];
    let node: Node = from_value(json!({
      "type": "container",
      "children": styles
        .iter()
        .map(|style| json!({ "type": "text", "text": "a", "style": style }))
        .collect::<Vec<_>>(),
    }))
    .unwrap();
    let NodeKind::Container { children } = &node.kind else {
      panic!("expected a container");
    };

    for (child, style) in children.iter().zip(styles) {
      assert_eq!(
        child.metadata.style,
        Some(Arc::new(from_value::<Style>(style).unwrap()))
      );
    }
  }

  #[test]
  fn equal_style_objects_share_one_style() {
    let text = |style| json!({ "type": "text", "text": "a", "style": style });
    let node: Node = from_value(json!({
      "type": "container",
      "children": [
        text(json!({ "fontSize": 13, "color": "red" })),
        text(json!({ "fontSize": 13, "color": "red" })),
        text(json!({ "fontSize": "13", "color": "red" })),
      ],
    }))
    .unwrap();
    let NodeKind::Container { children } = &node.kind else {
      panic!("expected a container");
    };
    let [first, equal, other] =
      [0, 1, 2].map(|index| children[index].metadata.style.as_ref().unwrap());

    assert!(Arc::ptr_eq(first, equal));
    assert!(!Arc::ptr_eq(first, other));
  }

  #[test]
  fn reads_the_type_after_other_keys() {
    let node: Node = from_value(json!({
      "children": [{ "text": "a", "type": "text" }],
      "className": "card",
      "type": "container",
    }))
    .unwrap();

    assert_eq!(node.metadata.class_name.as_deref(), Some("card"));
    assert!(matches!(&node.kind, NodeKind::Container { children } if children.len() == 1));
  }

  #[test]
  fn skips_keys_another_type_owns_after_the_type() {
    let node: Node = from_str(
      r#"{ "type": "text", "text": "a", "children": "not a list", "src": 1, "width": "wide" }"#,
    )
    .unwrap();

    assert!(matches!(&node.kind, NodeKind::Text(data) if data.text == "a"));
  }

  #[test]
  fn reads_keys_another_type_owns_before_the_type() {
    let error = from_str::<Node>(r#"{ "children": "not a list", "type": "text", "text": "a" }"#)
      .unwrap_err()
      .to_string();

    assert!(error.contains("expected a sequence"), "{error}");
  }

  #[test]
  fn defaults_missing_and_null_children_to_empty() {
    for node in [
      json!({ "type": "container" }),
      json!({ "type": "container", "children": null }),
    ] {
      let node: Node = from_value(node).unwrap();

      assert!(matches!(&node.kind, NodeKind::Container { children } if children.is_empty()));
    }
  }

  #[test]
  fn reads_a_kind_on_its_own_past_metadata() {
    let input = json!({ "className": 1, "type": "text", "text": "a" });
    let kind: NodeKind = from_value(input.clone()).unwrap();

    assert!(matches!(&kind, NodeKind::Text(data) if data.text == "a"));
    assert!(error(input).contains("invalid type"));
  }

  #[test]
  fn refuses_nodes_nested_past_the_limit() {
    let nested = |levels: usize| {
      (1..levels).fold(
        json!({ "type": "text", "text": "a" }),
        |child, _| json!({ "type": "container", "children": [child] }),
      )
    };

    // A debug build's test thread is too shallow for `serde_json`'s own recursion that deep.
    thread::Builder::new()
      .stack_size(64 << 20)
      .spawn(move || {
        assert!(from_value::<Node>(nested(MAXIMUM_DOM_TREE_DEPTH)).is_ok());
        assert!(error(nested(MAXIMUM_DOM_TREE_DEPTH + 1)).contains("nest deeper than"));
      })
      .unwrap()
      .join()
      .unwrap();
  }

  #[test]
  fn names_a_missing_or_unknown_type() {
    assert!(error(json!({ "text": "a" })).contains("missing field `type`"));
    assert!(error(json!({ "type": "video" })).contains("unknown variant `video`"));
    assert!(error(json!({ "type": "text" })).contains("missing field `text`"));
    assert!(error(json!({ "type": "image" })).contains("missing field `src`"));
  }

  #[test]
  fn keeps_the_text_of_a_lang_it_does_not_spell() {
    for (text, lang) in [("EN_us", Some("en-US")), ("", None), ("i-klingon", None)] {
      let node: Node = from_value(json!({ "type": "text", "text": "a", "lang": text })).unwrap();

      assert_eq!(node.metadata.lang.as_ref().map(Lang::as_str), lang);
      assert_eq!(node.attribute("lang"), Some(text));
    }

    let node: Node = from_value(json!({ "type": "text", "text": "a", "lang": "en-US" })).unwrap();

    assert_eq!(node.metadata.attributes, None);
  }
}
