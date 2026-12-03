//! WOFF 1.0 decoding into the sfnt it wraps, per <https://www.w3.org/TR/WOFF/>. Lenient where the
//! spec requires rejection: unaligned tables, duplicate tags, a wrong `totalSfntSize`, and
//! overlapping tables whose compressed lengths still fit in the file all decode, and the sfnt's
//! `checksumAdjustment` is left as the font had it.

use fdeflate::Decompressor;
use thiserror::Error;

/// The largest sfnt a WOFF file decodes to.
const MAX_SFNT_LEN: u64 = 128 << 20;
/// zlib's largest expansion of deflate data, from <https://zlib.net/zlib_tech.html>.
const MAX_DEFLATE_RATIO: u64 = 1032;
const HEADER_LEN: usize = 44;
const TABLE_ENTRY_LEN: usize = 20;
const SFNT_HEADER_LEN: usize = 12;
const SFNT_TABLE_RECORD_LEN: usize = 16;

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

/// A table directory entry.
struct WoffTable {
  tag: [u8; 4],
  offset: u32,
  compressed_len: u32,
  original_len: u32,
  checksum: u32,
}

impl WoffTable {
  fn parse(entry: &[u8; TABLE_ENTRY_LEN]) -> Result<Self, WoffError> {
    Ok(Self {
      tag: read(entry, 0)?,
      offset: read_u32(entry, 4)?,
      compressed_len: read_u32(entry, 8)?,
      original_len: read_u32(entry, 12)?,
      checksum: read_u32(entry, 16)?,
    })
  }

  fn is_compressed(&self) -> bool {
    self.compressed_len < self.original_len
  }

  fn padded_original_len(&self) -> u64 {
    u64::from(self.original_len).next_multiple_of(4)
  }

  fn check(&self, file_len: usize) -> Result<(), WoffError> {
    let end = u64::from(self.offset) + u64::from(self.compressed_len);

    if self.compressed_len > self.original_len || end > file_len as u64 {
      return Err(WoffError::Malformed);
    }

    if self.is_compressed()
      && u64::from(self.original_len) > u64::from(self.compressed_len) * MAX_DEFLATE_RATIO
    {
      return Err(WoffError::TooLarge);
    }

    Ok(())
  }
}

/// A WOFF 1.0 file whose tables fit its data and decode to at most 1032 times its size and 128 MiB.
pub(crate) struct Woff<'a> {
  data: &'a [u8],
  flavor: [u8; 4],
  /// Sorted by tag, the order the sfnt table directory takes.
  tables: Vec<WoffTable>,
  sfnt_len: usize,
}

impl<'a> Woff<'a> {
  pub(crate) fn parse(data: &'a [u8]) -> Result<Self, WoffError> {
    let num_tables = usize::from(read_u16(data, 12)?);

    if read::<4>(data, 0)? != *b"wOFF"
      || read_u32(data, 8)? as usize != data.len()
      || num_tables == 0
      || read_u16(data, 14)? != 0
    {
      return Err(WoffError::Malformed);
    }

    // The metadata and private blocks, which decoding drops but the spec still bounds.
    for at in [24, 36] {
      let offset = u64::from(read_u32(data, at)?);
      let len = u64::from(read_u32(data, at + 4)?);

      if len != 0 && offset + len > data.len() as u64 {
        return Err(WoffError::Malformed);
      }
    }

    let directory = data
      .get(HEADER_LEN..HEADER_LEN + TABLE_ENTRY_LEN * num_tables)
      .ok_or(WoffError::Malformed)?;
    let mut tables = directory
      .as_chunks::<TABLE_ENTRY_LEN>()
      .0
      .iter()
      .map(WoffTable::parse)
      .collect::<Result<Vec<_>, _>>()?;

    for table in &tables {
      table.check(data.len())?;
    }

    // Overlapping tables would otherwise each expand the same compressed bytes.
    if tables
      .iter()
      .map(|table| u64::from(table.compressed_len))
      .sum::<u64>()
      > data.len() as u64
    {
      return Err(WoffError::TooLarge);
    }

    tables.sort_unstable_by_key(|table| table.tag);

    let sfnt_len = (SFNT_HEADER_LEN + SFNT_TABLE_RECORD_LEN * num_tables) as u64
      + tables
        .iter()
        .map(WoffTable::padded_original_len)
        .sum::<u64>();

    if sfnt_len > MAX_SFNT_LEN {
      return Err(WoffError::TooLarge);
    }

    Ok(Self {
      data,
      flavor: read(data, 4)?,
      tables,
      sfnt_len: sfnt_len as usize,
    })
  }

  pub(crate) fn into_sfnt(self) -> Result<Vec<u8>, WoffError> {
    let num_tables = self.tables.len() as u16;
    let entry_selector = num_tables.ilog2() as u16;
    let search_range = (1u16 << entry_selector).wrapping_mul(16);
    let mut sfnt = vec![0; self.sfnt_len];

    sfnt[0..4].copy_from_slice(&self.flavor);
    sfnt[4..6].copy_from_slice(&num_tables.to_be_bytes());
    sfnt[6..8].copy_from_slice(&search_range.to_be_bytes());
    sfnt[8..10].copy_from_slice(&entry_selector.to_be_bytes());
    sfnt[10..12].copy_from_slice(
      &num_tables
        .wrapping_mul(16)
        .wrapping_sub(search_range)
        .to_be_bytes(),
    );

    let mut offset = SFNT_HEADER_LEN + SFNT_TABLE_RECORD_LEN * self.tables.len();

    for (index, table) in self.tables.iter().enumerate() {
      let record =
        &mut sfnt[SFNT_HEADER_LEN + SFNT_TABLE_RECORD_LEN * index..][..SFNT_TABLE_RECORD_LEN];

      record[0..4].copy_from_slice(&table.tag);
      record[4..8].copy_from_slice(&table.checksum.to_be_bytes());
      record[8..12].copy_from_slice(&(offset as u32).to_be_bytes());
      record[12..16].copy_from_slice(&table.original_len.to_be_bytes());

      let data = &self.data[table.offset as usize..][..table.compressed_len as usize];
      let out = &mut sfnt[offset..][..table.original_len as usize];

      if table.is_compressed() {
        inflate(data, out)?;
      } else {
        out.copy_from_slice(data);
      }

      offset += table.padded_original_len() as usize;
    }

    Ok(sfnt)
  }
}

/// Decompresses the zlib stream `compressed` into exactly `out`.
fn inflate(compressed: &[u8], out: &mut [u8]) -> Result<(), WoffError> {
  let mut decompressor = Decompressor::new();
  let mut consumed = 0;
  let mut produced = 0;

  while !decompressor.is_done() {
    let (input_read, output_written) = decompressor
      .read(&compressed[consumed..], out, produced, true)
      .map_err(|_| WoffError::Deflate)?;

    if input_read == 0 && output_written == 0 {
      return Err(WoffError::Deflate);
    }

    consumed += input_read;
    produced += output_written;
  }

  if produced == out.len() {
    Ok(())
  } else {
    Err(WoffError::Deflate)
  }
}

fn read<const N: usize>(bytes: &[u8], at: usize) -> Result<[u8; N], WoffError> {
  bytes
    .get(at..at + N)
    .and_then(|value| value.try_into().ok())
    .ok_or(WoffError::Malformed)
}

fn read_u32(bytes: &[u8], at: usize) -> Result<u32, WoffError> {
  read(bytes, at).map(u32::from_be_bytes)
}

fn read_u16(bytes: &[u8], at: usize) -> Result<u16, WoffError> {
  read(bytes, at).map(u16::from_be_bytes)
}

#[cfg(test)]
mod tests {
  use std::{fs, io::Write, path::Path};

  use flate2::{Compression, write::ZlibEncoder};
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
      let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());

      encoder.write_all(original).unwrap();

      let compressed = encoder.finish().unwrap();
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

    assert_same_tables(&sfnt, &Woff::parse(&woff).unwrap().into_sfnt().unwrap());
  }

  #[test]
  fn copies_tables_stored_without_compression() {
    let sfnt = geist();
    let woff = encode(&sfnt, false);

    assert_same_tables(&sfnt, &Woff::parse(&woff).unwrap().into_sfnt().unwrap());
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

    assert!(matches!(Woff::parse(&woff), Err(WoffError::TooLarge)));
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

    assert!(matches!(Woff::parse(&woff), Err(WoffError::TooLarge)));
  }

  #[test]
  fn rejects_a_metadata_block_past_the_file() {
    let mut woff = encode(&geist(), true);
    let metadata_offset = (woff.len() - 4) as u32;

    woff[24..28].copy_from_slice(&metadata_offset.to_be_bytes());
    woff[28..32].copy_from_slice(&100u32.to_be_bytes());

    assert!(matches!(Woff::parse(&woff), Err(WoffError::Malformed)));
  }

  #[test]
  fn rejects_a_truncated_header() {
    let woff = encode(&geist(), true);

    assert!(matches!(
      Woff::parse(&woff[..HEADER_LEN - 1]),
      Err(WoffError::Malformed)
    ));
  }
}
