use std::{
  borrow::Cow,
  fmt::{Display, Formatter},
};

use serde::de::{self, DeserializeSeed, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};

/// A value of a style object.
#[derive(Clone)]
pub(crate) enum CssInput<'a> {
  Text(Cow<'a, str>),
  Number(f64),
  Bool(bool),
  /// `undefined` or `null`, how a JS caller writes no declaration.
  Nothing,
  /// Any other type, by the name a message gives it.
  Other(&'static str),
}

/// The value as text, empty for a type CSS has no text for.
impl Display for CssInput<'_> {
  fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
    match self {
      Self::Text(value) => f.write_str(value),
      Self::Number(number) => number.fmt(f),
      Self::Bool(_) | Self::Nothing | Self::Other(_) => Ok(()),
    }
  }
}

pub(crate) struct CssValueSeed;

impl<'de> DeserializeSeed<'de> for CssValueSeed {
  type Value = CssInput<'de>;

  fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<CssInput<'de>, D::Error> {
    deserializer.deserialize_any(self)
  }
}

impl<'de> Visitor<'de> for CssValueSeed {
  type Value = CssInput<'de>;

  fn expecting(&self, formatter: &mut Formatter) -> std::fmt::Result {
    formatter.write_str("a CSS string or number")
  }

  fn visit_borrowed_str<E: de::Error>(self, value: &'de str) -> Result<CssInput<'de>, E> {
    Ok(CssInput::Text(Cow::Borrowed(value)))
  }

  fn visit_str<E: de::Error>(self, value: &str) -> Result<CssInput<'de>, E> {
    self.visit_string(value.to_owned())
  }

  fn visit_string<E: de::Error>(self, value: String) -> Result<CssInput<'de>, E> {
    Ok(CssInput::Text(Cow::Owned(value)))
  }

  fn visit_i64<E: de::Error>(self, value: i64) -> Result<CssInput<'de>, E> {
    self.visit_f64(value as f64)
  }

  fn visit_u64<E: de::Error>(self, value: u64) -> Result<CssInput<'de>, E> {
    self.visit_f64(value as f64)
  }

  fn visit_f64<E: de::Error>(self, value: f64) -> Result<CssInput<'de>, E> {
    Ok(CssInput::Number(value))
  }

  fn visit_bool<E: de::Error>(self, value: bool) -> Result<CssInput<'de>, E> {
    Ok(CssInput::Bool(value))
  }

  fn visit_bytes<E: de::Error>(self, _value: &[u8]) -> Result<CssInput<'de>, E> {
    Ok(CssInput::Other("bytes"))
  }

  fn visit_unit<E: de::Error>(self) -> Result<CssInput<'de>, E> {
    Ok(CssInput::Nothing)
  }

  fn visit_none<E: de::Error>(self) -> Result<CssInput<'de>, E> {
    self.visit_unit()
  }

  fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<CssInput<'de>, A::Error> {
    while seq.next_element::<IgnoredAny>()?.is_some() {}

    Ok(CssInput::Other("sequence"))
  }

  fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<CssInput<'de>, A::Error> {
    while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}

    Ok(CssInput::Other("map"))
  }
}
