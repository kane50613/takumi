//! Reading nested objects from a caller.

use std::fmt;

use serde::{
  Deserializer,
  de::{DeserializeSeed, Error, Visitor},
};

/// The depth of a branch. Siblings start at the same depth.
#[derive(Debug, Clone, Copy)]
#[must_use]
pub(crate) struct Nesting {
  depth: usize,
  limit: NestingLimit,
}

#[derive(Debug, Clone, Copy, thiserror::Error)]
#[error("{subject} nest deeper than {maximum} levels")]
pub(crate) struct NestingLimit {
  subject: &'static str,
  maximum: usize,
}

impl Nesting {
  /// Starts outside the root, which counts as the first level.
  pub(crate) const fn new(subject: &'static str, maximum: usize) -> Self {
    Self {
      depth: 0,
      limit: NestingLimit { subject, maximum },
    }
  }

  /// Enters one object before reading any of its fields.
  pub(crate) fn descend(self) -> Result<Self, NestingLimit> {
    if self.depth >= self.limit.maximum {
      return Err(self.limit);
    }
    Ok(Self {
      depth: self.depth + 1,
      ..self
    })
  }
}

/// Read a nullable field with the same seed as its non-null value.
pub(crate) struct Optional<S>(pub(crate) S);

impl<'de, S: DeserializeSeed<'de>> DeserializeSeed<'de> for Optional<S> {
  type Value = Option<S::Value>;

  fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
    deserializer.deserialize_option(self)
  }
}

impl<'de, S: DeserializeSeed<'de>> Visitor<'de> for Optional<S> {
  type Value = Option<S::Value>;

  fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
    formatter.write_str("an optional field")
  }

  fn visit_none<E: Error>(self) -> Result<Self::Value, E> {
    Ok(None)
  }

  fn visit_unit<E: Error>(self) -> Result<Self::Value, E> {
    Ok(None)
  }

  fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
    self.0.deserialize(deserializer).map(Some)
  }
}
