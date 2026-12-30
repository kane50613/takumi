//! Reading a byte array with serde, which reads a `Vec<u8>` one number at a time.

use std::fmt::{self, Formatter};

use serde::de::{Deserializer, Error, SeqAccess, Visitor};

/// Takes bytes however the input holds them: a buffer, a list of numbers or text.
#[doc(hidden)]
pub struct BytesVisitor;

impl<'de> Visitor<'de> for BytesVisitor {
  type Value = Vec<u8>;

  fn expecting(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
    formatter.write_str("byte array")
  }

  fn visit_bytes<E: Error>(self, bytes: &[u8]) -> Result<Vec<u8>, E> {
    Ok(bytes.to_vec())
  }

  fn visit_byte_buf<E: Error>(self, bytes: Vec<u8>) -> Result<Vec<u8>, E> {
    Ok(bytes)
  }

  fn visit_str<E: Error>(self, text: &str) -> Result<Vec<u8>, E> {
    Ok(text.as_bytes().to_vec())
  }

  fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Vec<u8>, A::Error> {
    let mut bytes = Vec::new();

    while let Some(byte) = items.next_element()? {
      bytes.push(byte);
    }
    Ok(bytes)
  }
}

/// For `#[serde(deserialize_with)]` on a `Vec<u8>`.
#[doc(hidden)]
pub fn deserialize_bytes<'de, D: Deserializer<'de>>(input: D) -> Result<Vec<u8>, D::Error> {
  input.deserialize_byte_buf(BytesVisitor)
}
