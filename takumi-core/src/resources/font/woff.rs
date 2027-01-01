//! WOFF 1.0 decoding into the sfnt it wraps, per <https://www.w3.org/TR/WOFF/>. Lenient where the
//! spec requires rejection: unaligned tables, duplicate tags, a wrong `totalSfntSize`, and
//! overlapping tables whose compressed lengths still fit in the file all decode, and the sfnt's
//! `checksumAdjustment` is left as the font had it.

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

use super::sfnt;
use crate::bytes::{Bytes, Truncated};
use fdeflate::Decompressor;
use thiserror::Error;

/// The largest sfnt a WOFF file decodes to.
const MAX_SFNT_LEN: u64 = 128 << 20;
/// zlib's largest expansion of deflate data, from <https://zlib.net/zlib_tech.html>.
const MAX_DEFLATE_RATIO: u64 = 1032;
const HEADER_LEN: usize = 44;
const TABLE_ENTRY_LEN: usize = 20;
/// Why a WOFF file failed to decode.
#[derive(Debug, Error)]
pub(crate) enum WoffError {
  /// The header or table directory breaks the WOFF 1.0 format.
  #[error("malformed WOFF header or table directory")]
  Malformed,
  /// A table claims more bytes than its compressed data can expand to, or the sfnt passes 128 MiB.
  #[error("WOFF tables claim more decompressed bytes than their data allows")]
  TooLarge,
  /// A table's zlib stream is invalid or does not decompress to its original length.
  #[error("WOFF table data does not decompress to its original length")]
  Deflate,
}

impl From<Truncated> for WoffError {
  fn from(_: Truncated) -> Self {
    Self::Malformed
  }
}

/// Validate every input span and the entire expansion before allocating the sfnt.
pub(super) fn decode(data: &[u8]) -> Result<Vec<u8>, WoffError> {
  let file = Bytes::new(data);
  let mut cursor = file;
  let mut header = cursor.sub(HEADER_LEN as u32)?;
  let signature = header.array()?;
  let flavor = header.array()?;
  let length = header.u32_be()?;
  let count = header.u16_be()?;
  if &signature != b"wOFF" || length as usize != file.len() || count == 0 || header.u16_be()? != 0 {
    return Err(WoffError::Malformed);
  }
  for offset in [24, 36] {
    let mut block = file.at(offset)?;
    let start = block.u32_be()?;
    let len = block.u32_be()?;
    if len != 0 {
      file.at(start)?.skip(len)?;
    }
  }
  let entries = cursor.list::<TABLE_ENTRY_LEN>(u32::from(count))?;
  let count = entries.len();
  let mut tables = Vec::with_capacity(count);
  let mut compressed = 0u64;
  let mut total = sfnt::directory_len(count) as u64;
  for entry in entries {
    let mut fields = Bytes::new(entry);
    let tag = fields.array()?;
    let offset = fields.u32_be()?;
    let stored = fields.u32_be()?;
    let len = fields.u32_be()?;
    let bytes = file.at(offset)?.take(stored)?;
    if stored > len {
      return Err(WoffError::Malformed);
    }
    if u64::from(len) > u64::from(stored) * MAX_DEFLATE_RATIO {
      return Err(WoffError::TooLarge);
    }
    compressed += u64::from(stored);
    total += u64::from(len).next_multiple_of(4);
    tables.push((tag, fields.u32_be()?, bytes, len as usize));
  }
  // Overlapping tables still count once per expansion.
  if compressed > data.len() as u64 || total > MAX_SFNT_LEN {
    return Err(WoffError::TooLarge);
  }
  tables.sort_unstable_by_key(|table| table.0);
  let mut output = vec![0; total as usize];
  let mut offset = sfnt::directory_len(count);
  let (header, mut payload) = output.split_at_mut(offset);
  for (record, (tag, checksum, bytes, len)) in sfnt::directory(header, flavor, count)?
    .iter_mut()
    .zip(tables)
  {
    sfnt::record(record, tag, checksum, offset, len);
    let padded = len.next_multiple_of(4);
    let (table, rest) = payload.split_at_mut(padded);
    let table = table.get_mut(..len).ok_or(WoffError::Malformed)?;
    if bytes.len() == len {
      table.copy_from_slice(bytes);
    } else {
      inflate(bytes, table)?;
    }
    payload = rest;
    offset += padded;
  }
  Ok(output)
}

/// Decompresses the zlib stream `compressed` into exactly `out`.
fn inflate(compressed: &[u8], out: &mut [u8]) -> Result<(), WoffError> {
  let mut decompressor = Decompressor::new();
  let mut input = Bytes::new(compressed);
  let mut produced = 0;

  while !decompressor.is_done() {
    let (input_read, output_written) = decompressor
      .read(input.rest(), out, produced, true)
      .map_err(|_| WoffError::Deflate)?;

    if input_read == 0 && output_written == 0 {
      return Err(WoffError::Deflate);
    }

    input.skip(u32::try_from(input_read).map_err(|_| WoffError::Deflate)?)?;
    produced += output_written;
  }

  if produced == out.len() {
    Ok(())
  } else {
    Err(WoffError::Deflate)
  }
}

#[cfg(test)]
mod tests {
  use std::{fs, path::Path};

  use fdeflate::compress_to_vec;
  use skrifa::FontRef;

  use super::*;
  use crate::resources::font::{FontResource, Fonts};

  fn geist() -> Vec<u8> {
    fs::read(
      Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../assets/fonts/geist/geist-latin-wght-300-800.ttf"),
    )
    .unwrap()
  }

  /// `sfnt` as WOFF 1.0, zlib-compressing each table that compression shrinks when `compress` is set.
  fn encode(sfnt: &[u8], compress: bool) -> Vec<u8> {
    let font = FontRef::new(sfnt).unwrap();
    let records = font.table_directory.table_records();
    let data_start = HEADER_LEN + TABLE_ENTRY_LEN * records.len();
    let mut directory = Vec::new();
    let mut data = Vec::new();

    for record in records {
      let original = font.table_data(record.tag()).unwrap().as_bytes();
      let compressed = compress_to_vec(original);
      let stored = if compress && compressed.len() < original.len() {
        compressed.as_slice()
      } else {
        original
      };

      directory.extend(record.tag().to_be_bytes());
      directory.extend(((data_start + data.len()) as u32).to_be_bytes());
      directory.extend((stored.len() as u32).to_be_bytes());
      directory.extend((original.len() as u32).to_be_bytes());
      directory.extend(record.checksum().to_be_bytes());
      data.extend_from_slice(stored);
      data.resize(data.len().next_multiple_of(4), 0);
    }

    let mut woff = Vec::new();

    woff.extend(b"wOFF");
    woff.extend(&sfnt[..4]);
    woff.extend(((data_start + data.len()) as u32).to_be_bytes());
    woff.extend((records.len() as u16).to_be_bytes());
    // reserved, totalSfntSize, version, and the metadata and private blocks
    woff.extend([0; 30]);
    woff.extend(directory);
    woff.extend(data);

    woff
  }

  fn assert_same_tables(sfnt: &[u8], decoded: &[u8]) {
    let original = FontRef::new(sfnt).unwrap();
    let decoded = FontRef::new(decoded).unwrap();
    let records = original.table_directory.table_records();

    assert_eq!(decoded.table_directory.table_records().len(), records.len());

    for record in records {
      let tag = record.tag();

      assert_eq!(
        decoded.table_data(tag).map(|data| data.as_bytes()),
        original.table_data(tag).map(|data| data.as_bytes()),
        "{tag}"
      );
    }
  }

  #[test]
  fn decodes_every_table_of_a_zlib_compressed_font() {
    let sfnt = geist();
    let woff = encode(&sfnt, true);

    assert_same_tables(&sfnt, &decode(&woff).unwrap());
  }

  #[test]
  fn copies_tables_stored_without_compression() {
    let sfnt = geist();
    let woff = encode(&sfnt, false);

    assert_same_tables(&sfnt, &decode(&woff).unwrap());
  }

  #[test]
  fn registers_a_woff_font() {
    let mut fonts = Fonts::default();

    assert!(
      fonts
        .register(FontResource::new(encode(&geist(), true)))
        .is_ok()
    );
  }

  /// A table claiming 2.49 GB from no compressed bytes, found by fuzzing.
  #[test]
  fn rejects_a_table_claiming_more_than_its_data_can_expand_to() {
    let woff = [
      0x77, 0x4f, 0x46, 0x46, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x5c, 0x00, 0x02, 0x00,
      0x00, 0x01, 0x00, 0x00, 0x5c, 0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
      0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
      0x66, 0x75, 0x72, 0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
      0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
      0x00, 0x94, 0x8a, 0x8d, 0xff, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x77, 0x4f, 0x46, 0x34,
      0x00, 0x00,
    ];

    assert!(matches!(decode(&woff), Err(WoffError::TooLarge)));
  }

  #[test]
  fn rejects_tables_that_expand_the_same_compressed_bytes() {
    let tables = 3;
    let data_start = HEADER_LEN + TABLE_ENTRY_LEN * tables;
    let compressed_len = 100;
    let len = data_start + compressed_len;
    let mut woff = Vec::new();

    woff.extend(b"wOFF\0\x01\0\0");
    woff.extend((len as u32).to_be_bytes());
    woff.extend((tables as u16).to_be_bytes());
    woff.extend([0; 30]);

    for tag in [*b"cmap", *b"glyf", *b"head"] {
      woff.extend(tag);
      woff.extend((data_start as u32).to_be_bytes());
      woff.extend((compressed_len as u32).to_be_bytes());
      woff.extend((compressed_len as u32 * 1032).to_be_bytes());
      woff.extend([0; 4]);
    }

    woff.resize(len, 0);

    assert!(matches!(decode(&woff), Err(WoffError::TooLarge)));
  }

  #[test]
  fn rejects_a_metadata_block_past_the_file() {
    let mut woff = encode(&geist(), true);
    let metadata_offset = (woff.len() - 4) as u32;

    woff[24..28].copy_from_slice(&metadata_offset.to_be_bytes());
    woff[28..32].copy_from_slice(&100u32.to_be_bytes());

    assert!(matches!(decode(&woff), Err(WoffError::Malformed)));
  }

  #[test]
  fn rejects_a_truncated_header() {
    let woff = encode(&geist(), true);

    assert!(matches!(
      decode(&woff[..HEADER_LEN - 1]),
      Err(WoffError::Malformed)
    ));
  }
}
