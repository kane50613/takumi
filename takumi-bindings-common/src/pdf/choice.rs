//! Pick the shape of a PDF option before reading its fields. Buffering an
//! untagged value first would follow even a field the option ignores.

use std::fmt;

use serde::{
  Deserialize,
  de::{
    Error, IgnoredAny, IntoDeserializer, MapAccess, SeqAccess, Unexpected, Visitor,
    value::{BytesDeserializer, MapAccessDeserializer, SeqAccessDeserializer},
  },
};

/// The other form of an option that also accepts a scalar.
pub(super) enum Shape {
  Fields,
  /// A unit enum accepts its name or a single key with a null value.
  Keyword,
  /// A size also accepts [width, height].
  Dimensions,
}

pub(super) struct Choice<T, S, O> {
  pub expected: &'static str,
  /// Formats the error when a string is rejected, given `(expected, value)`.
  pub invalid_str: Option<fn(&str, &str) -> String>,
  pub scalar: fn(S) -> T,
  pub object: fn(O) -> T,
  pub shape: Shape,
}

impl<'de, T, S: Deserialize<'de>, O: Deserialize<'de>> Visitor<'de> for Choice<T, S, O> {
  type Value = T;

  fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str(self.expected)
  }

  fn visit_bool<E: Error>(self, value: bool) -> Result<T, E> {
    S::deserialize(value.into_deserializer()).map(self.scalar)
  }

  fn visit_u64<E: Error>(self, value: u64) -> Result<T, E> {
    S::deserialize(value.into_deserializer()).map(self.scalar)
  }

  fn visit_i64<E: Error>(self, value: i64) -> Result<T, E> {
    S::deserialize(value.into_deserializer()).map(self.scalar)
  }

  fn visit_f64<E: Error>(self, value: f64) -> Result<T, E> {
    S::deserialize(value.into_deserializer()).map(self.scalar)
  }

  fn visit_str<E: Error>(self, value: &str) -> Result<T, E> {
    let result = if matches!(self.shape, Shape::Keyword) {
      O::deserialize(value.into_deserializer()).map(self.object)
    } else {
      S::deserialize(value.into_deserializer()).map(self.scalar)
    };
    match (result, self.invalid_str) {
      (Err(_), Some(message)) => Err(E::custom(message(self.expected, value))),
      (result, _) => result,
    }
  }

  fn visit_bytes<E: Error>(self, value: &[u8]) -> Result<T, E> {
    S::deserialize(BytesDeserializer::new(value)).map(self.scalar)
  }

  fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<T, A::Error> {
    let value = O::deserialize(MapAccessDeserializer::new(&mut map))?;
    if matches!(self.shape, Shape::Keyword) && map.next_key::<IgnoredAny>()?.is_some() {
      return Err(A::Error::invalid_value(Unexpected::Map, &self));
    }
    Ok((self.object)(value))
  }

  fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<T, A::Error> {
    if !matches!(self.shape, Shape::Dimensions) {
      return Err(A::Error::invalid_type(Unexpected::Seq, &self));
    }
    let value = O::deserialize(SeqAccessDeserializer::new(&mut seq))?;
    if seq.next_element::<IgnoredAny>()?.is_some() {
      return Err(A::Error::invalid_length(3, &self));
    }
    Ok((self.object)(value))
  }
}
