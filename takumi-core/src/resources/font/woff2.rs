//! WOFF 2.0 decoding into the sfnt or collection it wraps, per <https://www.w3.org/TR/WOFF2/>.
//! Brotli output streams straight into each table's final place, and only transformed tables are
//! buffered. Without the `woff2` feature, the caller decompresses the brotli stream, as a
//! WebAssembly build's host does. A rebuilt `glyf` and its `loca` sit after every other table rather than in tag order,
//! so the output matches Google's decoder table by table but not byte for byte. Duplicate tags
//! within a font are rejected, where Google's decoder keeps them.

mod glyf;

use std::{mem, ops::Range};

#[cfg(feature = "woff2")]
use brotli_decompressor::{BrotliDecompressStream, BrotliResult, BrotliState, StandardAlloc};
use thiserror::Error;

use glyf::{GlyfWriter, Glyphs};

/// The most memory a WOFF2 file's sfnt and transformed tables take.
const MAX_DECODED_LEN: u64 = 128 << 20;
/// The largest decompressed-to-file size ratio, as Google's decoder allows.
const MAX_COMPRESSION_RATIO: u64 = 100;
/// A rebuilt `glyf` takes at most about 3.4 times its transformed data, 20 bytes for a one-point
/// glyph from 6.
const MAX_GLYF_EXPANSION: u64 = 4;
const SFNT_HEADER_LEN: usize = 12;
const SFNT_TABLE_RECORD_LEN: usize = 16;
const CHECKSUM_MAGIC: u32 = 0xB1B0_AFBA;
const TTC_VERSION_2: u32 = 0x0002_0000;

/// The tags a table directory entry names by index, from <https://www.w3.org/TR/WOFF2/#table_dir_format>.
#[rustfmt::skip]
const KNOWN_TAGS: [[u8; 4]; 63] = [
  *b"cmap", *b"head", *b"hhea", *b"hmtx", *b"maxp", *b"name", *b"OS/2", *b"post", *b"cvt ",
  *b"fpgm", *b"glyf", *b"loca", *b"prep", *b"CFF ", *b"VORG", *b"EBDT", *b"EBLC", *b"gasp",
  *b"hdmx", *b"kern", *b"LTSH", *b"PCLT", *b"VDMX", *b"vhea", *b"vmtx", *b"BASE", *b"GDEF",
  *b"GPOS", *b"GSUB", *b"EBSC", *b"JSTF", *b"MATH", *b"CBDT", *b"CBLC", *b"COLR", *b"CPAL",
  *b"SVG ", *b"sbix", *b"acnt", *b"avar", *b"bdat", *b"bloc", *b"bsln", *b"cvar", *b"fdsc",
  *b"feat", *b"fmtx", *b"fvar", *b"gvar", *b"hsty", *b"just", *b"lcar", *b"mort", *b"morx",
  *b"opbd", *b"prop", *b"trak", *b"Zapf", *b"Silf", *b"Glat", *b"Gloc", *b"Feat", *b"Sill",
];

/// Why a WOFF2 file failed to decode.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum Woff2Error {
  /// The header, a directory, or a transformed table breaks the WOFF 2.0 format.
  #[error("malformed WOFF2 header, table directory, or transformed table")]
  Malformed,
  /// The sfnt and transformed tables would take more than 100 times the file's size or 128 MiB.
  #[error("WOFF2 tables claim more decompressed bytes than their data allows")]
  TooLarge,
  /// The brotli stream is invalid or does not hold exactly the tables.
  #[error("WOFF2 data does not decompress to its tables")]
  Brotli,
}

use Woff2Error::{Brotli, Malformed, TooLarge};

#[cfg(feature = "rayon")]
use rayon::join;

/// Runs both closures in turn, standing in for `rayon::join` without the `rayon` feature.
#[cfg(not(feature = "rayon"))]
fn join<A, B>(a: impl FnOnce() -> A, b: impl FnOnce() -> B) -> (A, B) {
  (a(), b())
}

/// A WOFF 2.0 file whose sfnt and transformed tables take at most 100 times its size and 128 MiB.
pub struct Woff2<'a> {
  /// The TTC header version, for a collection.
  collection: Option<u32>,
  fonts: Vec<Font>,
  /// In stream order.
  tables: Vec<Table>,
  compressed: &'a [u8],
  /// The room left for the sfnt, including any rebuilt `glyf` that outgrows its original length.
  max_sfnt_len: usize,
}

impl<'a> Woff2<'a> {
  /// Reads the headers and table directory of the WOFF2 file `data`.
  pub fn parse(data: &'a [u8]) -> Result<Self, Woff2Error> {
    let mut cursor = Cursor { data };

    if cursor.bytes(4)? != b"wOF2" {
      return Err(Malformed);
    }

    let flavor = cursor.array()?;
    let length = cursor.u32()?;
    let num_tables = cursor.u16()?;
    let _reserved = cursor.u16()?;
    let total_sfnt_size = cursor.u32()?;
    let compressed_len = cursor.u32()? as usize;
    let _version = cursor.u32()?;
    let metadata = (cursor.u32()?, cursor.u32()?);
    let _metadata_original_len = cursor.u32()?;
    let private_data = (cursor.u32()?, cursor.u32()?);

    if length as usize != data.len() || num_tables == 0 || total_sfnt_size == 0 {
      return Err(Malformed);
    }

    let tables = (0..num_tables)
      .map(|_| Table::parse(&mut cursor))
      .collect::<Result<Vec<_>, _>>()?;
    let (collection, fonts) = if &flavor == b"ttcf" {
      let (version, fonts) = parse_collection(&mut cursor, &tables)?;

      (Some(version), fonts)
    } else {
      (
        None,
        vec![Font {
          flavor,
          tables: (0..num_tables).collect(),
        }],
      )
    };
    let compressed_offset = data.len() - cursor.data.len();
    let compressed = cursor.bytes(compressed_len)?;

    check_blocks(
      data.len(),
      compressed_offset + compressed_len,
      [metadata, private_data],
    )?;

    let mut woff2 = Self {
      collection,
      fonts,
      tables,
      compressed,
      max_sfnt_len: 0,
    };
    // Untransformed tables stream into the sfnt, so this also bounds the stream's length.
    let transformed_len: u64 = woff2
      .tables
      .iter()
      .filter(|table| table.transformed)
      .map(|table| u64::from(table.stream_len))
      .sum();
    let sfnt_len: u64 = woff2.headers_len()
      + woff2
        .tables
        .iter()
        .map(|table| u64::from(table.sfnt_len()).next_multiple_of(4))
        .sum::<u64>();
    let max_sfnt_len = MAX_DECODED_LEN
      .min(data.len() as u64 * MAX_COMPRESSION_RATIO)
      .checked_sub(transformed_len)
      .filter(|&max_sfnt_len| sfnt_len <= max_sfnt_len)
      .ok_or(TooLarge)?;

    woff2.max_sfnt_len = max_sfnt_len as usize;
    Ok(woff2)
  }

  /// The brotli stream holding every table.
  pub fn compressed(&self) -> &'a [u8] {
    self.compressed
  }

  /// The length the brotli stream decompresses to, which [`Self::parse`] bounded.
  pub fn decompressed_len(&self) -> usize {
    self
      .tables
      .iter()
      .map(|table| table.stream_len as usize)
      .sum()
  }

  /// The sfnt or collection the file wraps, decompressing its brotli stream.
  #[cfg(feature = "woff2")]
  pub(crate) fn into_sfnt(self) -> Result<Vec<u8>, Woff2Error> {
    let compressed = self.compressed;

    self.rebuild(Stream::brotli(compressed))
  }

  /// The sfnt or collection the file wraps, from `stream`, its brotli stream decompressed.
  pub fn into_sfnt_from(self, stream: &[u8]) -> Result<Vec<u8>, Woff2Error> {
    self.rebuild(Stream::Decompressed(stream))
  }

  /// The sfnt or collection the file wraps, its tables read from `stream`.
  fn rebuild(self, mut stream: Stream<'_>) -> Result<Vec<u8>, Woff2Error> {
    let mut layout = self.layout(self.glyph_tables()?);
    let mut sfnt = vec![0; layout.total_len()?];
    let mut transformed = vec![Vec::new(); self.tables.len()];

    // Every `glyf` rebuilds while the tables after the last one decompress.
    let split = layout
      .pairs
      .iter()
      .map(|pair| pair.glyf + 1)
      .max()
      .unwrap_or(self.tables.len());
    let rebuilt = {
      let (fixed, rebuilt_tables) = sfnt.split_at_mut(layout.fixed_end);

      self.decode_tables(
        &mut stream,
        0..split,
        fixed,
        &layout.offsets,
        &mut transformed,
      )?;

      let (before, after) = transformed.split_at_mut(split);
      let (rebuilt, rest) = join(
        || layout.rebuild_glyph_tables(before, rebuilt_tables),
        || {
          self.decode_tables(
            &mut stream,
            split..self.tables.len(),
            fixed,
            &layout.offsets,
            after,
          )?;
          stream.finish()
        },
      );

      rest?;
      rebuilt
    };
    let rebuilt = match rebuilt {
      Err(TooLarge) => loop {
        // A rebuilt `glyf` outgrew its original length, so rebuild them all with more room.
        for capacity in &mut layout.capacities {
          *capacity = (*capacity * 2).max(1024);
        }

        let len = layout.total_len()?;

        sfnt.reserve_exact(len - sfnt.len());
        sfnt.resize(len, 0);

        match layout.rebuild_glyph_tables(&transformed, &mut sfnt[layout.fixed_end..]) {
          Err(TooLarge) => {}
          rebuilt => break rebuilt?,
        }
      },
      rebuilt => rebuilt?,
    };
    let x_mins = layout.close_gaps(&mut sfnt, rebuilt);

    let mut rebuilt_hmtx = vec![false; self.tables.len()];

    for font in &self.fonts {
      let Some(hmtx) = font
        .find(&self.tables, b"hmtx")
        .filter(|&hmtx| self.tables[hmtx].transformed)
      else {
        continue;
      };

      if mem::replace(&mut rebuilt_hmtx[hmtx], true) {
        continue;
      }

      let hhea = font.find(&self.tables, b"hhea").ok_or(Malformed)?;
      let glyf = font.find(&self.tables, b"glyf").ok_or(Malformed)?;
      let num_h_metrics = u16::from_be_bytes([
        sfnt[layout.offsets[hhea] + 34],
        sfnt[layout.offsets[hhea] + 35],
      ]);

      rebuild_hmtx(
        &transformed[hmtx],
        num_h_metrics,
        &x_mins[glyf],
        &mut sfnt[layout.offsets[hmtx]..][..layout.lengths[hmtx]],
      )?;
    }

    // A transformed `hmtx` no font uses has no `glyf` to rebuild it from.
    if (0..self.tables.len()).any(|index| {
      self.tables[index].transformed && &self.tables[index].tag == b"hmtx" && !rebuilt_hmtx[index]
    }) {
      return Err(Malformed);
    }

    self.write_directories(&mut sfnt, &layout);

    // Closing the gaps after a regrown `glyf` can leave the sfnt far smaller than its allocation.
    if sfnt.capacity() > sfnt.len() + sfnt.len() / 16 {
      sfnt.shrink_to_fit();
    }

    Ok(sfnt)
  }

  /// Checks each font's tables, and returns every transformed `glyf` with its `loca`, in stream
  /// order.
  fn glyph_tables(&self) -> Result<Vec<GlyphTables>, Woff2Error> {
    let mut pairs: Vec<GlyphTables> = Vec::new();
    // The `loca` of each paired `glyf`, and the `glyf` of each paired `loca`.
    let mut partners: Vec<Option<usize>> = vec![None; self.tables.len()];

    // Shorter `head` and `hhea` tables lack the fields this decoder writes and reads.
    let too_short = |table: &Table| match &table.tag {
      b"head" => table.original_len < 12,
      b"hhea" => table.original_len < 36,
      _ => false,
    };

    if self.tables.iter().any(too_short) {
      return Err(Malformed);
    }

    for font in &self.fonts {
      let mut tags: Vec<[u8; 4]> = font.indices().map(|index| self.tables[index].tag).collect();

      tags.sort_unstable();

      if tags.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(Malformed);
      }

      let (glyf, loca) = match (
        font.find(&self.tables, b"glyf"),
        font.find(&self.tables, b"loca"),
      ) {
        (Some(glyf), Some(loca)) => (glyf, loca),
        (None, None) => continue,
        _ => return Err(Malformed),
      };

      if self.tables[glyf].transformed != self.tables[loca].transformed {
        return Err(Malformed);
      }

      if !self.tables[glyf].transformed {
        continue;
      }

      match (partners[glyf], partners[loca]) {
        (None, None) => {
          partners[glyf] = Some(loca);
          partners[loca] = Some(glyf);
          pairs.push(GlyphTables { glyf, loca });
        }
        (Some(paired_loca), Some(paired_glyf)) if paired_loca == loca && paired_glyf == glyf => {}
        _ => return Err(Malformed),
      }
    }

    pairs.sort_unstable_by_key(|pair| pair.glyf);

    Ok(pairs)
  }

  /// The length of the TTC header, if any.
  fn collection_header_len(&self) -> usize {
    match self.collection {
      Some(version) => 12 + 4 * self.fonts.len() + if version == TTC_VERSION_2 { 12 } else { 0 },
      None => 0,
    }
  }

  /// The length of the TTC header and every font's table directory, which can pass `u32` in a
  /// collection.
  fn headers_len(&self) -> u64 {
    self.collection_header_len() as u64
      + self
        .fonts
        .iter()
        .map(|font| (SFNT_HEADER_LEN + SFNT_TABLE_RECORD_LEN * font.tables.len()) as u64)
        .sum::<u64>()
  }

  /// Places each table that keeps its original length after the headers, in tag order, then
  /// sets aside each rebuilt `loca` and `glyf`, `glyf` with room for its original length.
  fn layout(&self, pairs: Vec<GlyphTables>) -> Layout {
    let mut rebuilt = vec![false; self.tables.len()];

    for pair in &pairs {
      rebuilt[pair.glyf] = true;
      rebuilt[pair.loca] = true;
    }

    let mut offsets = vec![0; self.tables.len()];
    let lengths: Vec<usize> = self
      .tables
      .iter()
      .map(|table| table.sfnt_len() as usize)
      .collect();
    let mut order: Vec<usize> = (0..self.tables.len())
      .filter(|&index| !rebuilt[index])
      .collect();
    let mut end = self.headers_len() as usize;

    order.sort_unstable_by_key(|&index| self.tables[index].tag);

    for index in order {
      offsets[index] = end;
      end += lengths[index].next_multiple_of(4);
    }

    let capacities = pairs
      .iter()
      .map(|pair| lengths[pair.glyf].next_multiple_of(4))
      .collect();

    Layout {
      offsets,
      lengths,
      fixed_end: end,
      pairs,
      capacities,
      max_len: self.max_sfnt_len,
    }
  }

  /// Decompresses the tables in `range`, in stream order, into their places in `fixed`, or into
  /// `transformed`, which starts at `range.start`, for transformed tables.
  fn decode_tables(
    &self,
    stream: &mut Stream<'_>,
    range: Range<usize>,
    fixed: &mut [u8],
    offsets: &[usize],
    transformed: &mut [Vec<u8>],
  ) -> Result<(), Woff2Error> {
    let first = range.start;

    for index in range {
      let table = &self.tables[index];
      let len = table.stream_len as usize;

      if table.transformed {
        let buffer = &mut transformed[index - first];

        *buffer = vec![0; len];
        stream.fill(buffer)?;
      } else {
        stream.fill(&mut fixed[offsets[index]..][..len])?;
      }
    }

    Ok(())
  }

  /// Writes the TTC header for a collection, each font's table directory, and each `head`'s
  /// checksum adjustment.
  fn write_directories(&self, sfnt: &mut [u8], layout: &Layout) {
    let Layout {
      offsets, lengths, ..
    } = layout;
    let header_len = self.collection_header_len();
    let mut directory = header_len;

    if let Some(version) = self.collection {
      sfnt[0..4].copy_from_slice(b"ttcf");
      sfnt[4..8].copy_from_slice(&version.to_be_bytes());
      sfnt[8..12].copy_from_slice(&(self.fonts.len() as u32).to_be_bytes());

      for (index, font) in self.fonts.iter().enumerate() {
        sfnt[12 + 4 * index..][..4].copy_from_slice(&(directory as u32).to_be_bytes());
        directory += SFNT_HEADER_LEN + SFNT_TABLE_RECORD_LEN * font.tables.len();
      }
    }

    for head in (0..self.tables.len()).filter(|&index| &self.tables[index].tag == b"head") {
      sfnt[offsets[head] + 8..offsets[head] + 12].fill(0);
    }

    let checksums: Vec<u32> = (0..self.tables.len())
      .map(|index| checksum(&sfnt[offsets[index]..][..lengths[index]]))
      .collect();
    let header_checksum = checksum(&sfnt[..header_len]);
    let mut start = header_len;

    for font in &self.fonts {
      let mut order: Vec<usize> = font.indices().collect();

      order.sort_unstable_by_key(|&index| self.tables[index].tag);

      let end =
        start + self.write_directory(&mut sfnt[start..], font.flavor, &order, layout, &checksums);
      let font_checksum = order.iter().fold(
        header_checksum.wrapping_add(checksum(&sfnt[start..end])),
        |sum, &index| sum.wrapping_add(checksums[index]),
      );

      if let Some(head) = font.find(&self.tables, b"head") {
        sfnt[offsets[head] + 8..offsets[head] + 12]
          .copy_from_slice(&CHECKSUM_MAGIC.wrapping_sub(font_checksum).to_be_bytes());
      }

      start = end;
    }
  }

  /// Writes one font's table directory at the start of `out`, returning its length.
  fn write_directory(
    &self,
    out: &mut [u8],
    flavor: [u8; 4],
    order: &[usize],
    layout: &Layout,
    checksums: &[u32],
  ) -> usize {
    let num_tables = order.len() as u16;
    let entry_selector = num_tables.ilog2() as u16;
    let search_range = (1u16 << entry_selector).wrapping_mul(16);

    out[0..4].copy_from_slice(&flavor);
    out[4..6].copy_from_slice(&num_tables.to_be_bytes());
    out[6..8].copy_from_slice(&search_range.to_be_bytes());
    out[8..10].copy_from_slice(&entry_selector.to_be_bytes());
    out[10..12].copy_from_slice(
      &num_tables
        .wrapping_mul(16)
        .wrapping_sub(search_range)
        .to_be_bytes(),
    );

    for (position, &index) in order.iter().enumerate() {
      let record =
        &mut out[SFNT_HEADER_LEN + SFNT_TABLE_RECORD_LEN * position..][..SFNT_TABLE_RECORD_LEN];

      record[0..4].copy_from_slice(&self.tables[index].tag);
      record[4..8].copy_from_slice(&checksums[index].to_be_bytes());
      record[8..12].copy_from_slice(&(layout.offsets[index] as u32).to_be_bytes());
      record[12..16].copy_from_slice(&(layout.lengths[index] as u32).to_be_bytes());
    }

    SFNT_HEADER_LEN + SFNT_TABLE_RECORD_LEN * order.len()
  }
}

/// Big-endian reads that advance through a byte slice.
struct Cursor<'a> {
  data: &'a [u8],
}

impl<'a> Cursor<'a> {
  fn bytes(&mut self, len: usize) -> Result<&'a [u8], Woff2Error> {
    let (head, rest) = self.data.split_at_checked(len).ok_or(Malformed)?;

    self.data = rest;
    Ok(head)
  }

  fn array<const N: usize>(&mut self) -> Result<[u8; N], Woff2Error> {
    let (head, rest) = self.data.split_first_chunk::<N>().ok_or(Malformed)?;

    self.data = rest;
    Ok(*head)
  }

  fn u8(&mut self) -> Result<u8, Woff2Error> {
    self.array().map(|[byte]| byte)
  }

  fn u16(&mut self) -> Result<u16, Woff2Error> {
    self.array().map(u16::from_be_bytes)
  }

  fn u32(&mut self) -> Result<u32, Woff2Error> {
    self.array().map(u32::from_be_bytes)
  }

  /// WOFF2's `UIntBase128`.
  fn base128(&mut self) -> Result<u32, Woff2Error> {
    let mut value: u32 = 0;

    for index in 0..5 {
      let byte = self.u8()?;

      if (index == 0 && byte == 0x80) || value & 0xFE00_0000 != 0 {
        return Err(Malformed);
      }

      value = (value << 7) | u32::from(byte & 0x7F);

      if byte & 0x80 == 0 {
        return Ok(value);
      }
    }

    Err(Malformed)
  }

  /// WOFF2's `255UInt16`.
  fn u255(&mut self) -> Result<u16, Woff2Error> {
    match self.u8()? {
      253 => self.u16(),
      254 => Ok(u16::from(self.u8()?) + 506),
      255 => Ok(u16::from(self.u8()?) + 253),
      code => Ok(u16::from(code)),
    }
  }
}

/// A table directory entry.
struct Table {
  tag: [u8; 4],
  transformed: bool,
  original_len: u32,
  /// The table's length in the decompressed stream: `transformLength` when transformed.
  stream_len: u32,
}

impl Table {
  fn parse(cursor: &mut Cursor<'_>) -> Result<Self, Woff2Error> {
    let flags = cursor.u8()?;
    let tag = match KNOWN_TAGS.get(usize::from(flags & 0x3F)) {
      Some(tag) => *tag,
      None => cursor.array()?,
    };
    let version = flags >> 6;
    // Versions 1 and 2 of `glyf` and `loca` read as untransformed, as in Google's decoder.
    let transformed = match &tag {
      b"glyf" | b"loca" => version == 0,
      _ => version != 0,
    };
    let original_len = cursor.base128()?;
    let stream_len = if transformed {
      cursor.base128()?
    } else {
      original_len
    };
    let known_transform = match &tag {
      b"glyf" => true,
      b"loca" => stream_len == 0,
      b"hmtx" => version == 1,
      _ => false,
    };

    if transformed && !known_transform {
      return Err(Malformed);
    }

    Ok(Self {
      tag,
      transformed,
      original_len,
      stream_len,
    })
  }

  /// The room the table takes in the sfnt. A transformed `glyf`'s `origLength` is advisory, so
  /// its room never passes what its transformed data can rebuild to.
  fn sfnt_len(&self) -> u32 {
    if self.transformed && &self.tag == b"glyf" {
      let rebuilt = u64::from(self.stream_len) * MAX_GLYF_EXPANSION;

      self
        .original_len
        .min(u32::try_from(rebuilt).unwrap_or(u32::MAX))
    } else {
      self.original_len
    }
  }
}

/// One font of the file: its sfnt version and the tables it uses.
struct Font {
  flavor: [u8; 4],
  /// Indices into the table directory, kept narrow since a collection can list millions.
  tables: Vec<u16>,
}

impl Font {
  fn indices(&self) -> impl Iterator<Item = usize> {
    self.tables.iter().map(|&index| usize::from(index))
  }

  fn find(&self, tables: &[Table], tag: &[u8; 4]) -> Option<usize> {
    self.indices().find(|&index| &tables[index].tag == tag)
  }
}

/// A transformed `glyf` and the `loca` rebuilt with it, as table directory indices.
#[derive(Clone, Copy)]
struct GlyphTables {
  glyf: usize,
  loca: usize,
}

/// The place of each table in the sfnt, by table directory index.
struct Layout {
  offsets: Vec<usize>,
  lengths: Vec<usize>,
  /// Where the tables that keep their original length end and rebuilt `glyf` and `loca` start.
  fixed_end: usize,
  /// Every transformed `glyf` with its `loca`, in stream order.
  pairs: Vec<GlyphTables>,
  /// The room set aside for each rebuilt `glyf`.
  capacities: Vec<usize>,
  max_len: usize,
}

impl Layout {
  /// The room a rebuilt `loca` takes, padded to four bytes.
  fn loca_room(&self, pair: &GlyphTables) -> usize {
    self.lengths[pair.loca].next_multiple_of(4)
  }

  fn total_len(&self) -> Result<usize, Woff2Error> {
    let rebuilt: usize = self
      .pairs
      .iter()
      .zip(&self.capacities)
      .map(|(pair, capacity)| self.loca_room(pair) + capacity)
      .sum();
    let len = self.fixed_end + rebuilt;

    if len > self.max_len {
      return Err(TooLarge);
    }

    Ok(len)
  }

  /// Rebuilds each `glyf` and its `loca` into consecutive regions of `out`, returning each
  /// `glyf`'s `xMin`s and length. Fails with `TooLarge` when a `glyf` outgrows its room.
  fn rebuild_glyph_tables(
    &self,
    transformed: &[Vec<u8>],
    mut out: &mut [u8],
  ) -> Result<Vec<(Vec<i16>, usize)>, Woff2Error> {
    self
      .pairs
      .iter()
      .zip(&self.capacities)
      .map(|(pair, capacity)| {
        let loca_room = self.loca_room(pair);
        let (region, rest) = mem::take(&mut out).split_at_mut(loca_room + capacity);
        let (loca, glyf) = region.split_at_mut(loca_room);
        let (loca, padding) = loca.split_at_mut(self.lengths[pair.loca]);

        out = rest;
        padding.fill(0);
        Glyphs::parse(&transformed[pair.glyf])?.rebuild(GlyfWriter::new(glyf), loca)
      })
      .collect()
  }

  /// Moves each rebuilt `loca` and `glyf` up against the one before, records their places, and
  /// returns each `glyf`'s `xMin`s by table directory index.
  fn close_gaps(&mut self, sfnt: &mut Vec<u8>, rebuilt: Vec<(Vec<i16>, usize)>) -> Vec<Vec<i16>> {
    let mut x_mins = vec![Vec::new(); self.offsets.len()];
    let mut region = self.fixed_end;
    let mut end = self.fixed_end;

    for ((&pair, &capacity), (glyph_x_mins, glyf_len)) in
      self.pairs.iter().zip(&self.capacities).zip(rebuilt)
    {
      let loca_room = self.loca_room(&pair);

      sfnt.copy_within(region..region + loca_room + glyf_len, end);
      self.offsets[pair.loca] = end;
      self.offsets[pair.glyf] = end + loca_room;
      self.lengths[pair.glyf] = glyf_len;
      x_mins[pair.glyf] = glyph_x_mins;
      region += loca_room + capacity;
      end += loca_room + glyf_len;
    }

    sfnt.truncate(end);
    x_mins
  }
}

/// Reads the collection directory: its version, then each font's flavor and table indices.
fn parse_collection(
  cursor: &mut Cursor<'_>,
  tables: &[Table],
) -> Result<(u32, Vec<Font>), Woff2Error> {
  let version = cursor.u32()?;
  let num_fonts = cursor.u255()?;

  if (version != 0x0001_0000 && version != TTC_VERSION_2) || num_fonts == 0 {
    return Err(Malformed);
  }

  let fonts = (0..num_fonts)
    .map(|_| {
      let num_tables = cursor.u255()?;
      let flavor = cursor.array()?;

      if num_tables == 0 {
        return Err(Malformed);
      }

      let indices = (0..num_tables)
        .map(|_| {
          let index = cursor.u255()?;

          if usize::from(index) < tables.len() {
            Ok(index)
          } else {
            Err(Malformed)
          }
        })
        .collect::<Result<Vec<_>, _>>()?;
      let font = Font {
        flavor,
        tables: indices,
      };

      // A collection's `loca` must directly follow its `glyf`.
      match (font.find(tables, b"glyf"), font.find(tables, b"loca")) {
        (Some(glyf), Some(loca)) if loca != glyf + 1 => Err(Malformed),
        _ => Ok(font),
      }
    })
    .collect::<Result<Vec<_>, _>>()?;

  Ok((version, fonts))
}

/// Checks that the compressed data, then the metadata and private data blocks if present, each
/// start 4-byte aligned, fit in the file, and end it, as Google's decoder requires.
fn check_blocks(
  file_len: usize,
  compressed_end: usize,
  blocks: [(u32, u32); 2],
) -> Result<(), Woff2Error> {
  let mut end = compressed_end.next_multiple_of(4);

  if end > file_len {
    return Err(Malformed);
  }

  for (offset, len) in blocks {
    if offset == 0 {
      continue;
    }

    if offset as usize != end || end >= file_len || file_len - end < len as usize {
      return Err(Malformed);
    }

    end = (offset as usize + len as usize).next_multiple_of(4);
  }

  if end != file_len.next_multiple_of(4) {
    return Err(Malformed);
  }

  Ok(())
}

/// Rebuilds a transformed `hmtx` into `out`, taking omitted left side bearings from `x_mins`.
fn rebuild_hmtx(
  data: &[u8],
  num_h_metrics: u16,
  x_mins: &[i16],
  out: &mut [u8],
) -> Result<(), Woff2Error> {
  let mut cursor = Cursor { data };
  let flags = cursor.u8()?;
  let num_glyphs = x_mins.len();
  let num_h_metrics = usize::from(num_h_metrics);
  let proportional_lsbs = flags & 1 == 0;
  let monospace_lsbs = flags & 2 == 0;

  if flags & 0xFC != 0
    || (proportional_lsbs && monospace_lsbs)
    || num_h_metrics == 0
    || num_h_metrics > num_glyphs
    || out.len() != 2 * num_glyphs + 2 * num_h_metrics
  {
    return Err(Malformed);
  }

  let advances = cursor.bytes(2 * num_h_metrics)?;
  let mut at = 0;

  for (glyph, &x_min) in x_mins.iter().enumerate() {
    if glyph < num_h_metrics {
      out[at..at + 2].copy_from_slice(&advances[2 * glyph..2 * glyph + 2]);
      at += 2;
    }

    let stored = if glyph < num_h_metrics {
      proportional_lsbs
    } else {
      monospace_lsbs
    };
    let lsb = if stored {
      cursor.u16()?.to_be_bytes()
    } else {
      x_min.to_be_bytes()
    };

    out[at..at + 2].copy_from_slice(&lsb);
    at += 2;
  }

  Ok(())
}

/// The sum of `data` as big-endian `u32`s, zero-padding the tail.
fn checksum(data: &[u8]) -> u32 {
  let (words, tail) = data.as_chunks::<4>();
  let mut padded = [0; 4];

  padded[..tail.len()].copy_from_slice(tail);
  words.iter().chain([&padded]).fold(0u32, |sum, word| {
    sum.wrapping_add(u32::from_be_bytes(*word))
  })
}

/// The tables' stream, read into one destination slice at a time.
enum Stream<'a> {
  /// The brotli stream, decompressed as it is read.
  #[cfg(feature = "woff2")]
  Brotli {
    input: &'a [u8],
    input_offset: usize,
    state: Box<BrotliState<StandardAlloc, StandardAlloc, StandardAlloc>>,
  },
  /// What is left of the stream the caller decompressed.
  Decompressed(&'a [u8]),
}

impl<'a> Stream<'a> {
  #[cfg(feature = "woff2")]
  fn brotli(input: &'a [u8]) -> Self {
    Self::Brotli {
      input,
      input_offset: 0,
      state: Box::new(BrotliState::new(
        StandardAlloc::default(),
        StandardAlloc::default(),
        StandardAlloc::default(),
      )),
    }
  }

  /// Fills `out` exactly from the stream.
  fn fill(&mut self, out: &mut [u8]) -> Result<(), Woff2Error> {
    match self {
      #[cfg(feature = "woff2")]
      Self::Brotli {
        input,
        input_offset,
        state,
      } => {
        let mut output_offset = 0;

        while output_offset < out.len() {
          match brotli_step(input, input_offset, state, out, &mut output_offset) {
            BrotliResult::NeedsMoreOutput => {}
            BrotliResult::ResultSuccess if output_offset == out.len() => {}
            _ => return Err(Brotli),
          }
        }

        Ok(())
      }
      Self::Decompressed(rest) => {
        let (head, tail) = rest.split_at_checked(out.len()).ok_or(Brotli)?;

        out.copy_from_slice(head);
        *rest = tail;

        Ok(())
      }
    }
  }

  /// Checks that the stream ends after the last table.
  fn finish(&mut self) -> Result<(), Woff2Error> {
    let ended = match self {
      #[cfg(feature = "woff2")]
      Self::Brotli {
        input,
        input_offset,
        state,
      } => matches!(
        brotli_step(input, input_offset, state, &mut [], &mut 0),
        BrotliResult::ResultSuccess
      ),
      Self::Decompressed(rest) => rest.is_empty(),
    };

    if ended { Ok(()) } else { Err(Brotli) }
  }
}

/// Decompresses from `input` at `input_offset` into `out` at `output_offset` until either runs out.
#[cfg(feature = "woff2")]
fn brotli_step(
  input: &[u8],
  input_offset: &mut usize,
  state: &mut BrotliState<StandardAlloc, StandardAlloc, StandardAlloc>,
  out: &mut [u8],
  output_offset: &mut usize,
) -> BrotliResult {
  let mut available_in = input.len() - *input_offset;
  let mut available_out = out.len() - *output_offset;
  let mut total_out = 0;

  BrotliDecompressStream(
    &mut available_in,
    input_offset,
    input,
    &mut available_out,
    output_offset,
    out,
    &mut total_out,
    state,
  )
}

#[cfg(all(test, feature = "woff2"))]
mod tests {
  use std::{fs, path::Path};

  use brotli_decompressor::BrotliDecompress;
  use skrifa::{FontRef, Tag};

  use super::*;

  fn asset(path: &str) -> Vec<u8> {
    fs::read(
      Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../assets/fonts")
        .join(path),
    )
    .unwrap()
  }

  fn decode(woff2: &[u8]) -> Result<Vec<u8>, Woff2Error> {
    Woff2::parse(woff2).and_then(Woff2::into_sfnt)
  }

  /// Each font's tables, by tag, with `head`'s checksum adjustment zeroed.
  fn tables(sfnt: &[u8]) -> Vec<Vec<([u8; 4], Vec<u8>)>> {
    (0..)
      .map_while(|index| FontRef::from_index(sfnt, index).ok())
      .map(|font| {
        font
          .table_directory
          .table_records()
          .iter()
          .map(|record| {
            let mut data = font.table_data(record.tag()).unwrap().as_bytes().to_vec();

            if record.tag() == Tag::new(b"head") {
              data[8..12].fill(0);
            }

            (record.tag().to_be_bytes(), data)
          })
          .collect()
      })
      .collect()
  }

  fn assert_matches_google_decoder(woff2: &[u8]) {
    let ours = decode(woff2).unwrap();
    let theirs = wuff::decompress_woff2(woff2).unwrap();

    assert_eq!(tables(&ours), tables(&theirs));
    assert!(!tables(&ours).is_empty());
  }

  /// A WOFF2 file taken apart: its directory entries, collection directory, and decompressed
  /// stream.
  struct Parts {
    flavor: [u8; 4],
    tables: Vec<Table>,
    collection: Vec<u8>,
    stream: Vec<u8>,
  }

  impl Parts {
    fn of(woff2: &[u8]) -> Self {
      let woff = Woff2::parse(woff2).unwrap();
      let mut stream = Vec::new();

      BrotliDecompress(&mut &woff.compressed[..], &mut stream).unwrap();

      Self {
        flavor: woff2[4..8].try_into().unwrap(),
        tables: woff.tables,
        collection: Vec::new(),
        stream,
      }
    }

    /// The index of the table tagged `tag`, and its range in the stream.
    fn table(&self, tag: &[u8; 4]) -> (usize, Range<usize>) {
      let index = self
        .tables
        .iter()
        .position(|table| &table.tag == tag)
        .unwrap();
      let start: usize = self.tables[..index]
        .iter()
        .map(|table| table.stream_len as usize)
        .sum();

      (index, start..start + self.tables[index].stream_len as usize)
    }

    /// Moves `loca`, and its part of the stream, to directly after `glyf`, as a collection needs.
    fn move_loca_after_glyf(mut self) -> Self {
      let position = |tables: &[Table], tag: &[u8; 4]| {
        tables.iter().position(|table| &table.tag == tag).unwrap()
      };
      let starts: Vec<usize> = self
        .tables
        .iter()
        .scan(0, |start, table| {
          let current = *start;

          *start += table.stream_len as usize;
          Some(current)
        })
        .collect();
      let loca = position(&self.tables, b"loca");
      let loca_stream = starts[loca]..starts[loca] + self.tables[loca].stream_len as usize;
      let loca_data: Vec<u8> = self.stream.drain(loca_stream).collect();
      let table = self.tables.remove(loca);
      let glyf = position(&self.tables, b"glyf");
      let glyf_end = starts[glyf] + self.tables[glyf].stream_len as usize;
      let glyf_end = if loca < glyf {
        glyf_end - loca_data.len()
      } else {
        glyf_end
      };

      self.stream.splice(glyf_end..glyf_end, loca_data);
      self.tables.insert(glyf + 1, table);
      self
    }

    /// Shares every table between `num_fonts` fonts of a collection.
    fn into_collection(mut self, num_fonts: u8) -> Self {
      self.collection = [0x0001_0000u32.to_be_bytes().as_slice(), &[num_fonts]].concat();

      for _ in 0..num_fonts {
        self.collection.push(self.tables.len() as u8);
        self.collection.extend_from_slice(&self.flavor);
        self.collection.extend(0..self.tables.len() as u8);
      }

      self.flavor = *b"ttcf";
      self
    }

    /// Encodes the parts back into a WOFF2 file, storing the stream uncompressed in brotli.
    fn encode(&self) -> Vec<u8> {
      let mut directory = Vec::new();

      for table in &self.tables {
        let known = KNOWN_TAGS.iter().position(|tag| *tag == table.tag);
        let version = match (&table.tag, table.transformed) {
          (b"glyf" | b"loca", true) => 0,
          (b"glyf" | b"loca", false) => 3,
          (_, true) => 1,
          (_, false) => 0,
        };

        directory.push(version << 6 | known.unwrap_or(63) as u8);

        if known.is_none() {
          directory.extend_from_slice(&table.tag);
        }

        push_base128(&mut directory, table.original_len);

        if table.transformed {
          push_base128(&mut directory, table.stream_len);
        }
      }

      let compressed = stored_brotli(&self.stream);
      let mut woff2 = [b"wOF2".as_slice(), &self.flavor, &[0; 40]].concat();

      woff2[12..14].copy_from_slice(&(self.tables.len() as u16).to_be_bytes());
      woff2[16..20].copy_from_slice(&1u32.to_be_bytes());
      woff2[20..24].copy_from_slice(&(compressed.len() as u32).to_be_bytes());
      woff2.extend_from_slice(&directory);
      woff2.extend_from_slice(&self.collection);
      woff2.extend_from_slice(&compressed);
      woff2.resize(woff2.len().next_multiple_of(4), 0);

      let len = woff2.len() as u32;

      woff2[8..12].copy_from_slice(&len.to_be_bytes());
      woff2
    }
  }

  fn push_base128(out: &mut Vec<u8>, value: u32) {
    let groups = (0..5)
      .rev()
      .find(|&group| value >> (7 * group) != 0)
      .unwrap_or(0);

    for group in (0..=groups).rev() {
      let continues = if group > 0 { 0x80 } else { 0 };

      out.push(continues | (value >> (7 * group)) as u8 & 0x7F);
    }
  }

  /// `data` as brotli stored meta-blocks, from <https://www.rfc-editor.org/rfc/rfc7932#section-9.2>.
  fn stored_brotli(data: &[u8]) -> Vec<u8> {
    // The stream opens with a zero bit for WBITS = 16. Each meta-block header then holds ISLAST = 0,
    // MNIBBLES = 4, MLEN - 1 in 16 bits, and ISUNCOMPRESSED = 1, padded to the byte, and the
    // stream closes with ISLAST = 1 and ISLASTEMPTY = 1.
    let mut out = Vec::new();
    let mut first = true;

    for chunk in data.chunks(1 << 16) {
      let header = ((chunk.len() as u32 - 1) << 3) | (1 << 19);

      out.extend_from_slice(&(header << u32::from(first)).to_le_bytes()[..3]);
      out.extend_from_slice(chunk);
      first = false;
    }

    out.push(if first { 0b0110 } else { 0b0011 });
    out
  }

  #[test]
  fn matches_google_decoder_on_asset_fonts() {
    for path in [
      "geist/geist-latin-wght-300-800.woff2",
      "cjk-locl-test/CJKLoclTest.woff2",
      "sil/scheherazade-new-v17-arabic-regular.woff2",
      "twemoji/TwemojiMozilla-colr.woff2",
    ] {
      let woff2 = asset(path);

      assert_matches_google_decoder(&woff2);
      assert_eq!(checksum(&decode(&woff2).unwrap()), CHECKSUM_MAGIC, "{path}");
    }
  }

  #[test]
  fn a_stream_decompressed_by_the_caller_decodes_like_the_brotli_one() {
    for path in [
      "geist/geist-latin-wght-300-800.woff2",
      "twemoji/TwemojiMozilla-colr.woff2",
    ] {
      let woff2 = asset(path);
      let parsed = Woff2::parse(&woff2).unwrap();
      let mut stream = Vec::new();

      BrotliDecompress(&mut parsed.compressed(), &mut stream).unwrap();

      assert_eq!(stream.len(), parsed.decompressed_len(), "{path}");
      assert_eq!(
        parsed.into_sfnt_from(&stream).unwrap(),
        decode(&woff2).unwrap(),
        "{path}"
      );
    }
  }

  #[test]
  fn a_short_or_long_decompressed_stream_fails() {
    let woff2 = asset("geist/geist-latin-wght-300-800.woff2");
    let mut stream = Vec::new();

    BrotliDecompress(&mut Woff2::parse(&woff2).unwrap().compressed(), &mut stream).unwrap();

    let short = Woff2::parse(&woff2)
      .unwrap()
      .into_sfnt_from(&stream[..stream.len() - 1]);

    stream.push(0);

    let long = Woff2::parse(&woff2).unwrap().into_sfnt_from(&stream);

    assert!(matches!(short, Err(Brotli)));
    assert!(matches!(long, Err(Brotli)));
  }

  #[test]
  fn stored_streams_decode_like_compressed_ones() {
    let woff2 = asset("geist/geist-latin-wght-300-800.woff2");

    assert_eq!(
      decode(&Parts::of(&woff2).encode()).unwrap(),
      decode(&woff2).unwrap()
    );
  }

  #[test]
  fn decodes_a_collection() {
    let geist = Parts::of(&asset("geist/geist-latin-wght-300-800.woff2"));
    let cff = Parts::of(&asset("cjk-locl-test/CJKLoclTest.woff2"));

    for collection in [
      geist.move_loca_after_glyf().into_collection(2),
      cff.into_collection(3),
    ] {
      let collection = collection.encode();

      assert_matches_google_decoder(&collection);
      assert!(tables(&decode(&collection).unwrap()).len() > 1);
    }
  }

  #[test]
  fn rejects_a_collection_whose_loca_does_not_follow_glyf() {
    let collection = Parts::of(&asset("geist/geist-latin-wght-300-800.woff2"))
      .into_collection(2)
      .encode();

    assert!(matches!(Woff2::parse(&collection), Err(Malformed)));
  }

  #[test]
  fn rebuilds_a_glyf_that_outgrows_its_original_length() {
    let mut parts = Parts::of(&asset("geist/geist-latin-wght-300-800.woff2"));

    parts
      .tables
      .iter_mut()
      .find(|table| &table.tag == b"glyf")
      .unwrap()
      .original_len = 4;
    assert_matches_google_decoder(&parts.encode());
  }

  #[test]
  fn takes_omitted_bearings_from_composite_glyphs_too() {
    let mut parts = Parts::of(&asset("geist/geist-latin-wght-300-800.woff2"));
    let (_, hhea) = parts.table(b"hhea");
    let num_h_metrics = usize::from(u16::from_be_bytes([
      parts.stream[hhea.start + 34],
      parts.stream[hhea.start + 35],
    ]));
    let (hmtx_index, hmtx) = parts.table(b"hmtx");

    // Flags 3 omit every left side bearing, leaving only the advance widths.
    let transformed: Vec<u8> = [3]
      .into_iter()
      .chain(
        parts.stream[hmtx.clone()]
          .chunks(4)
          .take(num_h_metrics)
          .flat_map(|metric| [metric[0], metric[1]]),
      )
      .collect();

    parts.tables[hmtx_index].transformed = true;
    parts.tables[hmtx_index].stream_len = transformed.len() as u32;
    parts.stream.splice(hmtx, transformed);
    assert_matches_google_decoder(&parts.encode());
  }

  #[test]
  fn zeroes_the_padding_after_a_rebuilt_loca() {
    let mut parts = Parts::of(&asset("geist/geist-latin-wght-300-800.woff2"));
    let glyf_start = parts.table(b"glyf").1.start;
    let num_glyphs =
      u16::from_be_bytes([parts.stream[glyf_start + 4], parts.stream[glyf_start + 5]]) - 1;

    // A short `loca` for an even number of glyphs leaves two bytes of padding.
    parts.stream[glyf_start + 4..glyf_start + 6].copy_from_slice(&num_glyphs.to_be_bytes());
    parts.stream[glyf_start + 6..glyf_start + 8].fill(0);
    parts
      .tables
      .iter_mut()
      .find(|table| &table.tag == b"loca")
      .unwrap()
      .original_len = (u32::from(num_glyphs) + 1) * 2;

    let woff2 = parts.encode();
    let parsed = Woff2::parse(&woff2).unwrap();
    let layout = parsed.layout(parsed.glyph_tables().unwrap());
    let mut transformed = vec![Vec::new(); parsed.tables.len()];
    let mut fixed = vec![0; layout.fixed_end];

    parsed
      .decode_tables(
        &mut Stream::brotli(parsed.compressed),
        0..parsed.tables.len(),
        &mut fixed,
        &layout.offsets,
        &mut transformed,
      )
      .unwrap();

    let mut out = vec![0xFF; layout.total_len().unwrap() - layout.fixed_end];
    let pair = layout.pairs[0];
    let loca_len = layout.lengths[pair.loca];

    layout.rebuild_glyph_tables(&transformed, &mut out).unwrap();
    assert_ne!(loca_len % 4, 0);
    assert!(
      out[loca_len..layout.loca_room(&pair)]
        .iter()
        .all(|&byte| byte == 0)
    );
  }

  #[test]
  fn rejects_bytes_past_the_last_block() {
    let mut woff2 = Parts::of(&asset("geist/geist-latin-wght-300-800.woff2")).encode();
    let compressed_len = u32::from_be_bytes(woff2[20..24].try_into().unwrap()) + 1;

    woff2[20..24].copy_from_slice(&compressed_len.to_be_bytes());
    woff2.push(0);

    let len = woff2.len() as u32;

    woff2[8..12].copy_from_slice(&len.to_be_bytes());
    assert!(matches!(Woff2::parse(&woff2), Err(Malformed)));
  }

  #[test]
  fn rejects_a_private_block_past_the_end_of_the_file() {
    let mut woff2 = Parts::of(&asset("geist/geist-latin-wght-300-800.woff2")).encode();
    let private_offset = woff2.len() as u32;

    woff2.push(0);

    let len = woff2.len() as u32;

    woff2[8..12].copy_from_slice(&len.to_be_bytes());
    woff2[40..44].copy_from_slice(&private_offset.to_be_bytes());
    woff2[44..48].copy_from_slice(&2u32.to_be_bytes());
    assert!(matches!(Woff2::parse(&woff2), Err(Malformed)));
  }

  #[test]
  fn rejects_tables_claiming_more_than_a_hundred_times_the_file() {
    let mut parts = Parts::of(&asset("cjk-locl-test/CJKLoclTest.woff2"));
    let woff2_len = parts.encode().len() as u32;

    parts.tables[0].original_len = woff2_len * 100;
    parts.tables[0].stream_len = woff2_len * 100;
    assert!(matches!(Woff2::parse(&parts.encode()), Err(TooLarge)));
  }

  #[test]
  fn decodes_a_transformed_glyf_claiming_more_than_a_hundred_times_the_file() {
    let mut parts = Parts::of(&asset("geist/geist-latin-wght-300-800.woff2"));
    let woff2_len = parts.encode().len() as u32;

    parts
      .tables
      .iter_mut()
      .find(|table| &table.tag == b"glyf")
      .unwrap()
      .original_len = woff2_len * 100;
    assert_matches_google_decoder(&parts.encode());
  }

  #[test]
  fn counts_transformed_tables_against_the_hundred_times_limit() {
    let mut parts = Parts::of(&asset("geist/geist-latin-wght-300-800.woff2"));
    let loca = parts
      .tables
      .iter()
      .position(|table| &table.tag == b"loca")
      .unwrap();

    // Any value from 2^21 to 2^28 encodes in four base128 bytes, so the file keeps its length.
    parts.tables[loca].original_len = 1 << 21;

    let limit = parts.encode().len() as u64 * MAX_COMPRESSION_RATIO;
    let others: u64 = (SFNT_HEADER_LEN + SFNT_TABLE_RECORD_LEN * parts.tables.len()) as u64
      + parts
        .tables
        .iter()
        .enumerate()
        .filter(|&(index, _)| index != loca)
        .map(|(_, table)| u64::from(table.sfnt_len()).next_multiple_of(4))
        .sum::<u64>();

    parts.tables[loca].original_len = ((limit - others) / 4 * 4) as u32;
    assert!(matches!(Woff2::parse(&parts.encode()), Err(TooLarge)));
  }

  #[test]
  fn stops_a_regrown_glyf_at_the_size_limit() {
    let mut parts = Parts::of(&asset("geist/geist-latin-wght-300-800.woff2"));

    parts
      .tables
      .iter_mut()
      .find(|table| &table.tag == b"glyf")
      .unwrap()
      .original_len = 4;

    let woff2 = parts.encode();
    let sfnt_len = decode(&woff2).unwrap().len();
    let mut parsed = Woff2::parse(&woff2).unwrap();

    parsed.max_sfnt_len = sfnt_len - 1;
    assert!(matches!(parsed.into_sfnt(), Err(TooLarge)));
  }

  #[test]
  fn rejects_a_stream_shorter_than_its_tables() {
    let mut parts = Parts::of(&asset("geist/geist-latin-wght-300-800.woff2"));

    parts.stream.pop();
    assert!(matches!(decode(&parts.encode()), Err(Brotli)));
  }

  #[test]
  fn rejects_a_truncated_header() {
    let woff2 = asset("geist/geist-latin-wght-300-800.woff2");

    assert!(matches!(Woff2::parse(&woff2[..40]), Err(Malformed)));
  }
}
