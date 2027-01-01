//! Reading binary files and byte arrays.

#![cfg_attr(
  not(test),
  deny(
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic
  )
)]

use std::fmt::{self, Formatter};

use serde::de::{Deserializer, Error, SeqAccess, Visitor};

/// The field extends past the end of its input.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Truncated;

/// The bytes left in a file or in one of its tables. A failed read consumes nothing.
#[derive(Clone, Copy, Debug)]
pub struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
  /// Starts at the first byte.
  pub fn new(data: &'a [u8]) -> Self {
    Self(data)
  }

  /// The unread part of this input.
  pub fn rest(self) -> &'a [u8] {
    self.0
  }

  /// The number of unread bytes.
  pub fn len(self) -> usize {
    self.0.len()
  }

  /// Whether all bytes have been read.
  pub fn is_empty(self) -> bool {
    self.0.is_empty()
  }

  /// Reopens a range recorded while walking this input.
  pub fn range(self, range: std::ops::Range<usize>) -> Result<&'a [u8], Truncated> {
    self.0.get(range).ok_or(Truncated)
  }

  /// A new reader at an offset relative to this position.
  pub fn at(self, offset: u32) -> Result<Self, Truncated> {
    self.0.get(offset as usize..).map(Self).ok_or(Truncated)
  }

  /// Advances over a field.
  pub fn skip(&mut self, len: u32) -> Result<(), Truncated> {
    *self = self.at(len)?;
    Ok(())
  }

  /// Takes a field of the given length.
  pub fn take(&mut self, len: u32) -> Result<&'a [u8], Truncated> {
    self.0.split_off(..len as usize).ok_or(Truncated)
  }

  /// Takes a table or chunk. Its reader cannot pass its end.
  pub fn sub(&mut self, len: u32) -> Result<Self, Truncated> {
    self.take(len).map(Self)
  }

  /// Takes a complete list of fixed-size records before the caller allocates for them.
  pub fn list<const N: usize>(&mut self, count: u32) -> Result<&'a [[u8; N]], Truncated> {
    const { assert!(N > 0) };
    let len = (count as usize).checked_mul(N).ok_or(Truncated)?;
    Ok(self.0.split_off(..len).ok_or(Truncated)?.as_chunks().0)
  }

  /// Takes one fixed-size field.
  #[cfg_attr(target_arch = "wasm32", inline(always))]
  pub fn array<const N: usize>(&mut self) -> Result<[u8; N], Truncated> {
    let (field, rest) = self.0.split_first_chunk().ok_or(Truncated)?;
    self.0 = rest;
    Ok(*field)
  }

  /// Reads one byte.
  #[cfg_attr(target_arch = "wasm32", inline(always))]
  pub fn u8(&mut self) -> Result<u8, Truncated> {
    self.0.split_off_first().copied().ok_or(Truncated)
  }

  /// Reads a big-endian 16-bit integer.
  #[cfg_attr(target_arch = "wasm32", inline(always))]
  pub fn u16_be(&mut self) -> Result<u16, Truncated> {
    self.array().map(u16::from_be_bytes)
  }

  /// Reads a little-endian 16-bit integer.
  #[cfg_attr(target_arch = "wasm32", inline(always))]
  pub fn u16_le(&mut self) -> Result<u16, Truncated> {
    self.array().map(u16::from_le_bytes)
  }

  /// Reads a big-endian 24-bit integer.
  #[cfg_attr(target_arch = "wasm32", inline(always))]
  pub fn u24_be(&mut self) -> Result<u32, Truncated> {
    self
      .array()
      .map(|[a, b, c]| u32::from_be_bytes([0, a, b, c]))
  }

  /// Reads a little-endian 24-bit integer.
  #[cfg_attr(target_arch = "wasm32", inline(always))]
  pub fn u24_le(&mut self) -> Result<u32, Truncated> {
    self
      .array()
      .map(|[a, b, c]| u32::from_le_bytes([a, b, c, 0]))
  }

  /// Reads a big-endian 32-bit integer.
  #[cfg_attr(target_arch = "wasm32", inline(always))]
  pub fn u32_be(&mut self) -> Result<u32, Truncated> {
    self.array().map(u32::from_be_bytes)
  }

  /// Reads a big-endian 64-bit integer.
  #[cfg_attr(target_arch = "wasm32", inline(always))]
  pub fn u64_be(&mut self) -> Result<u64, Truncated> {
    self.array().map(u64::from_be_bytes)
  }

  /// Reads a little-endian 64-bit integer.
  #[cfg_attr(target_arch = "wasm32", inline(always))]
  pub fn u64_le(&mut self) -> Result<u64, Truncated> {
    self.array().map(u64::from_le_bytes)
  }

  /// Looks at the next word without advancing. Missing low bytes count as zero.
  #[cfg(feature = "woff2")]
  pub(crate) fn peek_be_padded(mut self) -> u32 {
    self.u32_be().unwrap_or_else(|_| {
      let mut bytes = [0; 4];
      for (byte, &value) in bytes.iter_mut().zip(self.rest()) {
        *byte = value;
      }
      u32::from_be_bytes(bytes)
    })
  }

  /// Reads a little-endian 32-bit integer.
  #[cfg_attr(target_arch = "wasm32", inline(always))]
  pub fn u32_le(&mut self) -> Result<u32, Truncated> {
    self.array().map(u32::from_le_bytes)
  }
}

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

#[cfg(test)]
mod tests {
  use super::{Bytes, Truncated};

  #[test]
  fn fields_use_their_byte_order_and_width() {
    let bytes = || Bytes::new(&[1, 2, 3, 4]);
    assert_eq!(bytes().u16_be(), Ok(0x0102));
    assert_eq!(bytes().u16_le(), Ok(0x0201));
    assert_eq!(bytes().u24_be(), Ok(0x010203));
    assert_eq!(bytes().u24_le(), Ok(0x030201));
    assert_eq!(bytes().u32_be(), Ok(0x01020304));
    assert_eq!(bytes().u32_le(), Ok(0x04030201));
    let mut cursor = bytes();
    assert_eq!(cursor.u24_be(), Ok(0x010203));
    assert_eq!(cursor.u8(), Ok(4));
    assert!(cursor.is_empty());
  }

  #[test]
  fn records_and_offsets_stay_in_their_table() {
    let mut file = Bytes::new(b"abcdefgh");
    let mut table = file.sub(5).unwrap();
    assert!(table.at(u32::MAX).is_err());
    assert_eq!(table.skip(6), Err(Truncated));
    assert_eq!(table.list::<4>(0x40000001), Err(Truncated));
    assert_eq!(table.list::<2>(3), Err(Truncated));
    assert_eq!(table.list::<2>(2), Ok([*b"ab", *b"cd"].as_slice()));
    assert_eq!(table.u16_be(), Err(Truncated));
    assert_eq!(table.u8(), Ok(b'e'));
    assert!(table.at(0).unwrap().is_empty());
    assert_eq!(file.rest(), b"fgh");
  }
}
