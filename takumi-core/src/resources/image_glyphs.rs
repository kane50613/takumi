//! Images drawn as the glyphs of text, such as emoji from an image set, built into an OpenType
//! font.
//!
//! This is takumi's own design, not a port. Satori's `graphemeImages` draws an image in place of
//! a grapheme cluster outside its text layout, so the image takes no part in fallback, shaping, or
//! line breaking. takumi instead writes the images into a font: `sbix` holds each PNG, `cmap`
//! maps each codepoint, and a `ccmp` ligature in `GSUB` joins a cluster of several codepoints,
//! such as a ZWJ sequence or a character with `U+FE0F`, into its one glyph. Registered like any
//! other font, the images then go through the font fallback, shaping, and bitmap glyph drawing
//! every backend already has, with nothing in those paths aware of them. A visible codepoint that
//! only appears inside a cluster, left over when no ligature joins it, becomes `.notdef` in a
//! second `ccmp` lookup, so the shaper falls back to the next font for it.
//!
//! Each image is one em tall and as wide as its aspect ratio makes it, from `ASCENT` above the
//! baseline to `DESCENT` below. Images of one height share an `sbix` strike whose ppem is that
//! height, so every image scales to the same em.

use std::fmt;

use crate::layout::needs::{is_invisible, is_variation_selector};

/// The units per em the font is drawn in.
const UNITS_PER_EM: u16 = 1000;
/// How far an image reaches above the baseline, in font units.
const ASCENT: i16 = 880;
/// How far an image reaches below the baseline, in font units.
const DESCENT: i16 = 120;
/// The family the font registers under.
pub const IMAGE_GLYPHS_FAMILY: &str = "Takumi Image Glyphs";
/// The most images one font holds, which with [`MAX_CLUSTER_CHARS`] keeps its glyph count in a
/// `u16` and its `GSUB` within the 16-bit offsets it is written with.
pub const MAX_IMAGE_GLYPHS: usize = 1024;
/// The most codepoints a cluster holds; the longest emoji sequences hold ten.
pub const MAX_CLUSTER_CHARS: usize = 16;
/// The widest and tallest image, in pixels, which bounds what drawing one decodes.
pub const MAX_IMAGE_SIDE: u32 = 1024;
/// The most PNG bytes one font holds.
pub const MAX_IMAGE_BYTES: usize = 32 << 20;

/// PNG images that stand in for grapheme clusters.
#[derive(Clone, Debug, Default)]
pub struct ImageGlyphs {
  glyphs: Vec<ImageGlyph>,
}

#[derive(Clone, Debug)]
struct ImageGlyph {
  cluster: Vec<char>,
  png: Vec<u8>,
  width: u32,
  height: u32,
}

/// Why an image cannot stand in for a cluster.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImageGlyphError {
  /// The cluster is empty.
  EmptyCluster,
  /// The image is not a PNG with a nonzero size.
  NotPng,
  /// The cluster or the image is past [`MAX_CLUSTER_CHARS`] or [`MAX_IMAGE_SIDE`], or the image
  /// is too wide for its height to advance in one glyph.
  TooLarge,
  /// The font would hold more than [`MAX_IMAGE_GLYPHS`] images or [`MAX_IMAGE_BYTES`] bytes.
  TooMany,
}

impl fmt::Display for ImageGlyphError {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str(match self {
      Self::EmptyCluster => "an image glyph needs a nonempty cluster",
      Self::NotPng => "an image glyph must be a PNG with a nonzero size",
      Self::TooLarge => "an image glyph's cluster or image is too large",
      Self::TooMany => "too many image glyphs for one font",
    })
  }
}

impl std::error::Error for ImageGlyphError {}

impl ImageGlyphs {
  /// Draws `png` in place of `cluster`, replacing an image it had.
  pub fn insert(&mut self, cluster: &str, png: Vec<u8>) -> Result<(), ImageGlyphError> {
    let cluster: Vec<char> = cluster.chars().collect();

    if cluster.is_empty() {
      return Err(ImageGlyphError::EmptyCluster);
    }

    let (width, height) = png_size(&png).ok_or(ImageGlyphError::NotPng)?;

    if cluster.len() > MAX_CLUSTER_CHARS
      || width > MAX_IMAGE_SIDE
      || height > MAX_IMAGE_SIDE
      || advance(width, height).is_none()
    {
      return Err(ImageGlyphError::TooLarge);
    }

    let held = self
      .glyphs
      .iter()
      .position(|glyph| glyph.cluster == cluster);
    let others = || {
      self
        .glyphs
        .iter()
        .enumerate()
        .filter(|&(index, _)| Some(index) != held)
        .map(|(_, glyph)| glyph)
    };
    let bytes: usize = others().map(|glyph| glyph.png.len()).sum();

    if others().count() >= MAX_IMAGE_GLYPHS || bytes + png.len() > MAX_IMAGE_BYTES {
      return Err(ImageGlyphError::TooMany);
    }

    let glyph = ImageGlyph {
      cluster,
      png,
      width,
      height,
    };

    match held {
      Some(index) => self.glyphs[index] = glyph,
      None => self.glyphs.push(glyph),
    }
    Ok(())
  }

  /// Whether no image is held.
  pub fn is_empty(&self) -> bool {
    self.glyphs.is_empty()
  }

  /// The OpenType font that draws each image as its cluster's glyph, under
  /// [`IMAGE_GLYPHS_FAMILY`].
  pub fn to_font(&self) -> Vec<u8> {
    let glyphs = GlyphOrder::of(&self.glyphs);

    FontWriter::default()
      .table(*b"GSUB", gsub(&glyphs))
      .table(*b"OS/2", os2())
      .table(*b"cmap", cmap(&glyphs))
      .table(*b"head", head())
      .table(*b"hhea", hhea(glyphs.len()))
      .table(*b"hmtx", hmtx(&self.glyphs, &glyphs))
      .table(*b"maxp", maxp(glyphs.len()))
      .table(*b"name", name())
      .table(*b"post", post())
      .table(*b"sbix", sbix(&self.glyphs, &glyphs))
      .finish()
  }
}

/// The width and height a PNG's `IHDR` gives.
fn png_size(png: &[u8]) -> Option<(u32, u32)> {
  const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

  if !png.starts_with(SIGNATURE) || png.get(12..16)? != b"IHDR" {
    return None;
  }

  let read = |at: usize| Some(u32::from_be_bytes(png.get(at..at + 4)?.try_into().ok()?));
  let (width, height) = (read(16)?, read(20)?);

  (width > 0 && height > 0).then_some((width, height))
}

/// The advance of an image one em tall, in font units, or `None` when it is too wide for a glyph's.
fn advance(width: u32, height: u32) -> Option<u16> {
  u16::try_from(u64::from(width) * u64::from(UNITS_PER_EM) / u64::from(height)).ok()
}

/// The font's glyphs: `.notdef`, an image glyph per cluster, then an empty glyph for each other
/// codepoint a cluster holds.
struct GlyphOrder {
  /// The codepoints the font maps, each to its glyph, ascending.
  codepoints: Vec<(char, u16)>,
  /// Each cluster of several codepoints, as glyphs, with its image glyph.
  ligatures: Vec<(Vec<u16>, u16)>,
  /// The empty glyphs of visible codepoints with no image of their own, ascending, which become
  /// `.notdef` when no ligature joins them, so the text falls back to another font for them.
  unjoined: Vec<u16>,
  count: u16,
}

impl GlyphOrder {
  fn of(images: &[ImageGlyph]) -> Self {
    let mut codepoints: Vec<(char, u16)> = images
      .iter()
      .enumerate()
      .filter_map(|(index, image)| match image.cluster[..] {
        [single] => Some((single, index as u16 + 1)),
        _ => None,
      })
      .collect();
    let mut components: Vec<char> = images
      .iter()
      .flat_map(|image| image.cluster.iter().copied())
      .collect();

    codepoints.sort_unstable();
    components.sort_unstable();
    components.dedup();
    components.retain(|character| {
      codepoints
        .binary_search_by_key(character, |&(mapped, _)| mapped)
        .is_err()
    });

    let first = images.len() as u16 + 1;
    let count = first + components.len() as u16;
    let unjoined: Vec<u16> = components
      .iter()
      .zip(first..)
      .filter(|&(&character, _)| draws(character))
      .map(|(_, glyph)| glyph)
      .collect();

    codepoints.extend(components.into_iter().zip(first..));
    codepoints.sort_unstable();

    let glyph_of = |character: char| {
      codepoints
        .binary_search_by_key(&character, |&(mapped, _)| mapped)
        .map_or(0, |at| codepoints[at].1)
    };
    let mut ligatures: Vec<(Vec<u16>, u16)> = images
      .iter()
      .enumerate()
      .filter(|(_, image)| image.cluster.len() > 1)
      .map(|(index, image)| {
        (
          image
            .cluster
            .iter()
            .map(|&character| glyph_of(character))
            .collect(),
          index as u16 + 1,
        )
      })
      .collect();

    // A longer cluster sharing a start with a shorter one has to match first.
    ligatures.sort_by(|(a, _), (b, _)| a[0].cmp(&b[0]).then(b.len().cmp(&a.len())));

    Self {
      codepoints,
      ligatures,
      unjoined,
      count,
    }
  }

  fn len(&self) -> u16 {
    self.count
  }
}

/// Whether `character` draws something on its own, unlike a joiner, a variation selector, or a tag.
fn draws(character: char) -> bool {
  !is_invisible(character)
    && !is_variation_selector(character)
    && !matches!(character, '\u{E0020}'..='\u{E007F}')
}

/// Big-endian table bytes.
#[derive(Default)]
struct Bytes(Vec<u8>);

impl Bytes {
  fn u16(mut self, value: u16) -> Self {
    self.0.extend_from_slice(&value.to_be_bytes());
    self
  }

  fn i16(self, value: i16) -> Self {
    self.u16(value as u16)
  }

  fn u32(mut self, value: u32) -> Self {
    self.0.extend_from_slice(&value.to_be_bytes());
    self
  }

  fn raw(mut self, bytes: &[u8]) -> Self {
    self.0.extend_from_slice(bytes);
    self
  }

  fn zeros(mut self, len: usize) -> Self {
    self.0.resize(self.0.len() + len, 0);
    self
  }
}

/// An sfnt assembled from its tables, which must come in tag order.
#[derive(Default)]
struct FontWriter {
  tables: Vec<([u8; 4], Vec<u8>)>,
}

impl FontWriter {
  fn table(mut self, tag: [u8; 4], table: Bytes) -> Self {
    debug_assert!(self.tables.last().is_none_or(|(last, _)| *last < tag));
    self.tables.push((tag, table.0));
    self
  }

  fn finish(self) -> Vec<u8> {
    let count = self.tables.len() as u16;
    let entry_selector = 15 - count.leading_zeros() as u16;
    let search_range = 16 << entry_selector;
    let mut offset = 12 + 16 * self.tables.len() as u32;
    let mut directory = Bytes::default()
      .u32(0x0001_0000)
      .u16(count)
      .u16(search_range)
      .u16(entry_selector)
      .u16(count * 16 - search_range);
    let mut data = Vec::new();
    let mut head = None;

    for (tag, table) in &self.tables {
      if tag == b"head" {
        head = Some(offset as usize);
      }

      directory = directory
        .raw(tag)
        .u32(checksum(table))
        .u32(offset)
        .u32(table.len() as u32);
      data.extend_from_slice(table);
      data.resize(data.len().next_multiple_of(4), 0);
      offset = 12 + 16 * u32::from(count) + data.len() as u32;
    }

    directory.0.extend(data);

    let mut font = directory.0;

    // The OpenType whole-font checksum: `head.checkSumAdjustment` makes the font's sum the magic.
    if let Some(head) = head {
      let adjustment = 0xB1B0_AFBAu32.wrapping_sub(checksum(&font));

      font[head + 8..head + 12].copy_from_slice(&adjustment.to_be_bytes());
    }

    font
  }
}

fn checksum(table: &[u8]) -> u32 {
  table.chunks(4).fold(0u32, |sum, chunk| {
    let mut word = [0; 4];

    word[..chunk.len()].copy_from_slice(chunk);
    sum.wrapping_add(u32::from_be_bytes(word))
  })
}

fn head() -> Bytes {
  Bytes::default()
    .u32(0x0001_0000)
    .u32(0x0001_0000)
    .u32(0)
    .u32(0x5F0F_3CF5)
    .u16(0b1011)
    .u16(UNITS_PER_EM)
    .zeros(16)
    .i16(0)
    .i16(-DESCENT)
    .i16(i16::MAX)
    .i16(ASCENT)
    .u16(0)
    .u16(8)
    .i16(2)
    .i16(0)
    .i16(0)
}

fn hhea(glyphs: u16) -> Bytes {
  Bytes::default()
    .u32(0x0001_0000)
    .i16(ASCENT)
    .i16(-DESCENT)
    .i16(0)
    .u16(u16::MAX)
    .i16(0)
    .i16(0)
    .i16(i16::MAX)
    .i16(1)
    .i16(0)
    .i16(0)
    .zeros(8)
    .i16(0)
    .u16(glyphs)
}

fn maxp(glyphs: u16) -> Bytes {
  Bytes::default().u32(0x0000_5000).u16(glyphs)
}

fn post() -> Bytes {
  Bytes::default()
    .u32(0x0003_0000)
    .u32(0)
    .i16(-100)
    .i16(50)
    .zeros(20)
}

fn os2() -> Bytes {
  Bytes::default()
    .u16(4)
    .i16(UNITS_PER_EM as i16)
    .u16(400)
    .u16(5)
    .u16(0)
    .zeros(20)
    .i16(0)
    .zeros(10)
    .zeros(16)
    .raw(b"TKMI")
    .u16(0b100_0000)
    .u16(0x20)
    .u16(0xFFFF)
    .i16(ASCENT)
    .i16(-DESCENT)
    .i16(0)
    .u16(ASCENT as u16)
    .u16(DESCENT as u16)
    .zeros(8)
    .i16(0)
    .i16(0)
    .u16(0)
    .u16(0x20)
    .u16(4)
}

fn name() -> Bytes {
  let strings = [
    (1, IMAGE_GLYPHS_FAMILY),
    (2, "Regular"),
    (4, IMAGE_GLYPHS_FAMILY),
    (6, "TakumiImageGlyphs-Regular"),
  ];
  let encoded: Vec<Vec<u8>> = strings
    .iter()
    .map(|(_, text)| text.encode_utf16().flat_map(u16::to_be_bytes).collect())
    .collect();
  let mut table = Bytes::default()
    .u16(0)
    .u16(strings.len() as u16)
    .u16(6 + 12 * strings.len() as u16);
  let mut offset = 0u16;

  for ((id, _), bytes) in strings.iter().zip(&encoded) {
    table = table
      .u16(3)
      .u16(1)
      .u16(0x0409)
      .u16(*id)
      .u16(bytes.len() as u16)
      .u16(offset);
    offset += bytes.len() as u16;
  }

  encoded.iter().fold(table, |table, bytes| table.raw(bytes))
}

/// A format 12 `cmap` of every codepoint the font maps, one group each.
fn cmap(glyphs: &GlyphOrder) -> Bytes {
  let groups = glyphs.codepoints.len() as u32;
  let table = Bytes::default()
    .u16(0)
    .u16(1)
    .u16(3)
    .u16(10)
    .u32(12)
    .u16(12)
    .u16(0)
    .u32(16 + 12 * groups)
    .u32(0)
    .u32(groups);

  glyphs
    .codepoints
    .iter()
    .fold(table, |table, &(character, glyph)| {
      table
        .u32(character as u32)
        .u32(character as u32)
        .u32(u32::from(glyph))
    })
}

/// Each image glyph as wide as its image is for its height, every other glyph empty.
fn hmtx(images: &[ImageGlyph], glyphs: &GlyphOrder) -> Bytes {
  let table = Bytes::default().u16(0).i16(0);
  let table = images.iter().fold(table, |table, image| {
    table
      .u16(advance(image.width, image.height).unwrap_or(u16::MAX))
      .i16(0)
  });

  (images.len() as u16 + 1..glyphs.len()).fold(table, |table, _| table.u16(0).i16(0))
}

/// A strike per image height, each holding the images of that height.
fn sbix(images: &[ImageGlyph], glyphs: &GlyphOrder) -> Bytes {
  let mut heights: Vec<u32> = images.iter().map(|image| image.height).collect();

  heights.sort_unstable();
  heights.dedup();

  let strikes: Vec<Vec<u8>> = heights
    .iter()
    .map(|&height| strike(images, glyphs.len(), height).0)
    .collect();
  let mut offset = 8 + 4 * strikes.len() as u32;
  let mut table = Bytes::default().u16(1).u16(1).u32(strikes.len() as u32);

  for strike in &strikes {
    table = table.u32(offset);
    offset += strike.len() as u32;
  }

  strikes
    .iter()
    .fold(table, |table, strike| table.raw(strike))
}

fn strike(images: &[ImageGlyph], glyph_count: u16, height: u32) -> Bytes {
  let descent = (u64::from(height) * DESCENT as u64 / u64::from(UNITS_PER_EM)) as i16;
  let data: Vec<Option<Vec<u8>>> = (0..glyph_count)
    .map(|glyph| {
      let image = images.get(usize::from(glyph).checked_sub(1)?)?;

      (image.height == height).then(|| {
        Bytes::default()
          .i16(0)
          .i16(-descent)
          .raw(b"png ")
          .raw(&image.png)
          .0
      })
    })
    .collect();
  let mut offset = 4 + 4 * (u32::from(glyph_count) + 1);
  let mut table = Bytes::default().u16(height as u16).u16(72).u32(offset);

  for glyph in &data {
    offset += glyph.as_ref().map_or(0, |glyph| glyph.len() as u32);
    table = table.u32(offset);
  }

  data
    .iter()
    .flatten()
    .fold(table, |table, glyph| table.raw(glyph))
}

/// A `GSUB` whose `ccmp` feature joins each cluster of several codepoints into its glyph.
fn gsub(glyphs: &GlyphOrder) -> Bytes {
  let lookups = [
    ligature_lookup(&glyphs.ligatures).0,
    notdef_lookup(&glyphs.unjoined).0,
  ];
  let script_list = Bytes::default()
    .u16(1)
    .raw(b"DFLT")
    .u16(8)
    .u16(4)
    .u16(0)
    .u16(0)
    .u16(0xFFFF)
    .u16(1)
    .u16(0);
  let feature_list = Bytes::default()
    .u16(1)
    .raw(b"ccmp")
    .u16(8)
    .u16(0)
    .u16(2)
    .u16(0)
    .u16(1);
  let lookup_list = Bytes::default()
    .u16(2)
    .u16(6)
    .u16(6 + lookups[0].len() as u16)
    .raw(&lookups[0])
    .raw(&lookups[1]);
  let script_at = 10u16;
  let feature_at = script_at + script_list.0.len() as u16;
  let lookup_at = feature_at + feature_list.0.len() as u16;

  Bytes::default()
    .u16(1)
    .u16(0)
    .u16(script_at)
    .u16(feature_at)
    .u16(lookup_at)
    .raw(&script_list.0)
    .raw(&feature_list.0)
    .raw(&lookup_list.0)
}

/// A type 1 lookup that turns each of `glyphs`, ascending, into `.notdef`.
fn notdef_lookup(glyphs: &[u16]) -> Bytes {
  let count = glyphs.len() as u16;
  let substitutes = (0..count).fold(
    Bytes::default().u16(2).u16(6 + 2 * count).u16(count),
    |table, _| table.u16(0),
  );
  let subtable = glyphs
    .iter()
    .fold(substitutes.u16(1).u16(count), |table, &glyph| {
      table.u16(glyph)
    });

  Bytes::default()
    .u16(1)
    .u16(0)
    .u16(1)
    .u16(8)
    .raw(&subtable.0)
}

/// A type 4 lookup of one format 1 ligature subtable, its ligatures sorted by first glyph.
fn ligature_lookup(ligatures: &[(Vec<u16>, u16)]) -> Bytes {
  let mut firsts: Vec<u16> = ligatures.iter().map(|(sequence, _)| sequence[0]).collect();

  firsts.dedup();

  let sets: Vec<Vec<u8>> = firsts
    .iter()
    .map(|&first| {
      let members: Vec<Vec<u8>> = ligatures
        .iter()
        .filter(|(sequence, _)| sequence[0] == first)
        .map(|(sequence, glyph)| {
          sequence[1..]
            .iter()
            .fold(
              Bytes::default().u16(*glyph).u16(sequence.len() as u16),
              |table, &component| table.u16(component),
            )
            .0
        })
        .collect();
      let mut offset = 2 + 2 * members.len() as u16;
      let mut set = Bytes::default().u16(members.len() as u16);

      for member in &members {
        set = set.u16(offset);
        offset += member.len() as u16;
      }

      members.iter().fold(set, |set, member| set.raw(member)).0
    })
    .collect();
  let coverage = firsts
    .iter()
    .fold(
      Bytes::default().u16(1).u16(firsts.len() as u16),
      |table, &glyph| table.u16(glyph),
    )
    .0;
  let header = 6 + 2 * sets.len() as u16;
  let mut offset = header + coverage.len() as u16;
  let mut subtable = Bytes::default().u16(1).u16(header).u16(sets.len() as u16);

  for set in &sets {
    subtable = subtable.u16(offset);
    offset += set.len() as u16;
  }

  let subtable = sets
    .iter()
    .fold(subtable.raw(&coverage), |table, set| table.raw(set));

  Bytes::default()
    .u16(4)
    .u16(0)
    .u16(1)
    .u16(8)
    .raw(&subtable.0)
}

#[cfg(test)]
mod tests {
  use skrifa::{
    FontRef, GlyphId, MetadataProvider,
    instance::{LocationRef, Size},
    string::StringId,
  };

  use super::*;

  /// A PNG header of `width` × `height`, enough for the size `sbix` and `hmtx` read.
  fn png(width: u32, height: u32) -> Vec<u8> {
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();

    png.extend_from_slice(&width.to_be_bytes());
    png.extend_from_slice(&height.to_be_bytes());
    png.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
    png
  }

  #[test]
  fn rejects_an_empty_cluster_and_a_non_png() {
    let mut glyphs = ImageGlyphs::default();

    assert_eq!(
      glyphs.insert("", png(1, 1)),
      Err(ImageGlyphError::EmptyCluster)
    );
    assert_eq!(
      glyphs.insert("a", b"GIF89a".to_vec()),
      Err(ImageGlyphError::NotPng)
    );
  }

  #[test]
  fn rejects_hostile_clusters_and_images() {
    let mut glyphs = ImageGlyphs::default();
    let marks = format!("a{}", "\u{0301}".repeat(1000));

    assert_eq!(
      glyphs.insert(&marks, png(8, 8)),
      Err(ImageGlyphError::TooLarge)
    );
    assert_eq!(
      glyphs.insert(&"\u{1F468}\u{200D}".repeat(9), png(8, 8)),
      Err(ImageGlyphError::TooLarge)
    );
    assert_eq!(
      glyphs.insert("a", png(u32::MAX, 8)),
      Err(ImageGlyphError::TooLarge)
    );
    assert_eq!(
      glyphs.insert("a", png(8, MAX_IMAGE_SIDE + 1)),
      Err(ImageGlyphError::TooLarge)
    );
    assert_eq!(glyphs.insert("a", png(8, 0)), Err(ImageGlyphError::NotPng));
    assert!(glyphs.is_empty());
  }

  #[test]
  fn keeps_the_held_image_when_its_replacement_is_refused() {
    let mut glyphs = ImageGlyphs::default();
    let mut huge = png(8, 8);

    glyphs.insert("a", png(8, 8)).unwrap();
    huge.resize(MAX_IMAGE_BYTES + 1, 0);

    assert_eq!(glyphs.insert("a", huge), Err(ImageGlyphError::TooMany));
    assert_eq!(
      glyphs.insert("a", png(1024, 1)),
      Err(ImageGlyphError::TooLarge)
    );
    assert_eq!(glyphs.glyphs.len(), 1);
    assert_eq!(glyphs.glyphs[0].width, 8);
  }

  #[test]
  fn sums_the_whole_font_to_the_checksum_magic() {
    let mut glyphs = ImageGlyphs::default();

    glyphs.insert("😀", png(8, 8)).unwrap();

    assert_eq!(checksum(&glyphs.to_font()), 0xB1B0_AFBA);
  }

  #[test]
  fn caps_the_images_and_bytes_one_font_holds() {
    let mut glyphs = ImageGlyphs::default();

    for index in 0..MAX_IMAGE_GLYPHS as u32 {
      let cluster = char::from_u32(0xE000 + index).unwrap().to_string();

      glyphs.insert(&cluster, png(8, 8)).unwrap();
    }

    assert_eq!(glyphs.insert("a", png(8, 8)), Err(ImageGlyphError::TooMany));
    // Replacing a held cluster's image keeps the count.
    assert_eq!(glyphs.insert("\u{E000}", png(4, 4)), Ok(()));

    let mut big = ImageGlyphs::default();
    let mut huge = png(8, 8);

    huge.resize(MAX_IMAGE_BYTES, 0);

    assert_eq!(big.insert("a", huge), Ok(()));
    assert_eq!(big.insert("b", png(8, 8)), Err(ImageGlyphError::TooMany));
  }

  /// The most images of the longest clusters, every codepoint distinct, still fit the glyph count
  /// and every 16-bit `GSUB` offset.
  #[test]
  fn the_largest_font_keeps_its_tables_in_range() {
    let mut glyphs = ImageGlyphs::default();
    let mut next = 0xF0000u32;

    for _ in 0..MAX_IMAGE_GLYPHS {
      let cluster: String = (0..MAX_CLUSTER_CHARS)
        .map(|_| {
          next += 1;
          char::from_u32(next).unwrap()
        })
        .collect();

      glyphs.insert(&cluster, png(8, 8)).unwrap();
    }

    let order = GlyphOrder::of(&glyphs.glyphs);
    let ligatures = ligature_lookup(&order.ligatures).0;
    // The furthest offsets: the notdef lookup past the ligature one in the lookup list, and its
    // coverage past its substitutes.
    let furthest = [6 + ligatures.len(), 6 + 2 * order.unjoined.len()];

    assert!(order.len() as usize == 1 + MAX_IMAGE_GLYPHS * (1 + MAX_CLUSTER_CHARS));
    assert!(
      furthest
        .iter()
        .all(|&offset| offset <= usize::from(u16::MAX)),
      "offsets {furthest:?}"
    );
    assert!(FontRef::new(&glyphs.to_font()).is_ok());
  }

  #[test]
  fn maps_each_cluster_and_sizes_its_glyph_by_aspect() {
    let mut glyphs = ImageGlyphs::default();

    glyphs.insert("😀", png(64, 64)).unwrap();
    glyphs.insert("👨‍👩‍👧", png(128, 64)).unwrap();

    let bytes = glyphs.to_font();
    let font = FontRef::new(&bytes).expect("parses");
    let charmap = font.charmap();
    let smile = charmap.map('😀').expect("mapped");
    let metrics = font.glyph_metrics(Size::new(1000.0), LocationRef::default());

    assert_eq!(smile, GlyphId::new(1));
    assert_eq!(metrics.advance_width(smile), Some(1000.0));
    assert_eq!(metrics.advance_width(GlyphId::new(2)), Some(2000.0));
    assert!(charmap.map('\u{200D}').is_some());

    let strikes = skrifa::bitmap::BitmapStrikes::new(&font);

    assert_eq!(strikes.len(), 1);
    assert!(
      strikes
        .glyph_for_size(Size::new(64.0), GlyphId::new(2))
        .is_some()
    );
    assert_eq!(
      font
        .localized_strings(StringId::FAMILY_NAME)
        .english_or_first()
        .map(|name| name.to_string()),
      Some(IMAGE_GLYPHS_FAMILY.to_owned())
    );
  }
}
