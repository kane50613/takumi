use std::fmt;

use serde::{
  Deserialize, Deserializer,
  de::{Error, MapAccess, SeqAccess, Visitor, value::MapAccessDeserializer},
};

use crate::layout::node::{ImageSourceInput, RgbaImage};

impl<'de> Deserialize<'de> for ImageSourceInput {
  fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
    deserializer.deserialize_any(ImageSourceVisitor)
  }
}

/// An image source: a URL, the encoded bytes, or an object of raw RGBA pixels.
pub(crate) struct ImageSourceVisitor;

impl<'de> Visitor<'de> for ImageSourceVisitor {
  type Value = ImageSourceInput;

  fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
    formatter.write_str("a URL, image bytes, or raw RGBA pixels")
  }

  fn visit_str<E: Error>(self, url: &str) -> Result<Self::Value, E> {
    Ok(ImageSourceInput::Url(url.into()))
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
