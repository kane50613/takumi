//! Subsets a font for embedding in a PDF. A font with `glyf` or `CFF2` outlines comes out as a
//! TrueType file at the given location, a font with `CFF` outlines as a bare CID-keyed `CFF`
//! table. Neither has a `cmap`: a glyph's place in the subset is its CID.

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
mod cff;
mod outline;

use std::{borrow::Cow, collections::hash_map::Entry, num::NonZeroU16};

use rustc_hash::{FxHashMap, FxHashSet};
use skrifa::{
  FontRef, GlyphId, Tag,
  instance::LocationRef,
  raw::{
    TableProvider,
    tables::{
      glyf::{CompositeGlyphFlags, Glyf},
      loca::Loca,
    },
  },
};
use takumi_core::bytes::Bytes;

/// Direct table size for low glyph IDs (covers ASCII and Latin without hashing).
const DIRECT_GIDS: usize = 256;

/// The glyphs a subset keeps, `.notdef` first.
#[derive(Debug)]
pub(crate) struct GlyphRemapper {
  direct: [Option<NonZeroU16>; DIRECT_GIDS],
  new_ids: FxHashMap<u16, u16>,
  old_ids: Vec<u16>,
}

impl GlyphRemapper {
  pub(crate) fn new() -> Self {
    Self {
      direct: [None; DIRECT_GIDS],
      new_ids: FxHashMap::default(),
      old_ids: vec![0],
    }
  }

  pub(crate) fn num_gids(&self) -> u16 {
    u16::try_from(self.old_ids.len()).unwrap_or(u16::MAX)
  }

  #[inline]
  pub(crate) fn get(&self, old: u16) -> Option<u16> {
    if old == 0 {
      return Some(0);
    }
    if let Some(&cid) = self.direct.get(usize::from(old)) {
      return cid.map(NonZeroU16::get);
    }
    self.new_ids.get(&old).copied()
  }

  pub(crate) fn remap(&mut self, old: u16) -> u16 {
    if let Some(new) = self.get(old) {
      return new;
    }

    let new = self.duplicate(old);
    if let Some(slot) = self.direct.get_mut(usize::from(old)) {
      *slot = NonZeroU16::new(new);
    } else {
      self.new_ids.insert(old, new);
    }

    new
  }

  /// Keeps the glyph a second time under an ID of its own.
  pub(crate) fn duplicate(&mut self, old: u16) -> u16 {
    let new = self.num_gids();
    self.old_ids.push(old);

    new
  }

  /// The original ID of each glyph in the subset.
  pub(crate) fn old_ids(&self) -> &[u16] {
    &self.old_ids
  }

  /// The original ID of each glyph in the subset, and the lowest new ID it is kept under, which is
  /// not always the one of [`Self::remap`].
  fn with_first(&self) -> impl Iterator<Item = (u16, u16)> {
    let mut first = FxHashMap::default();

    self
      .old_ids
      .iter()
      .zip(0..)
      .map(move |(&old, new)| (old, *first.entry(old).or_insert(new)))
  }
}

/// How many more bytes a subset may read, over all its glyphs, where the font can name the same
/// ones again. Real fonts read about twice what their outlines take.
struct Budget(usize);

impl Budget {
  fn new(outlines: usize) -> Self {
    /// 65,536 points of five bytes, each with a contour end of two. A small font may hold such a
    /// glyph too.
    const LARGEST_GLYPH: usize = 7 << 16;

    Self(outlines.saturating_mul(16).saturating_add(LARGEST_GLYPH))
  }

  fn read<'a>(&mut self, data: &'a [u8]) -> Option<&'a [u8]> {
    let left = self.0.checked_sub(data.len() + 1);
    // Nothing is read after what was too much.
    self.0 = left.unwrap_or_default();

    left.map(|_| data)
  }
}

/// Subsets `font` to `glyphs`, or returns `None` if one of them cannot be read.
pub(crate) fn subset(
  font: &FontRef<'_>,
  location: LocationRef<'_>,
  mut glyphs: GlyphRemapper,
) -> Option<Vec<u8>> {
  let source = match (font.glyf(), font.loca(None)) {
    (Ok(glyf), Ok(loca)) => Some(GlyphSource { glyf, loca }),
    _ => None,
  };

  if source.is_none()
    && let Ok(cff) = font.cff()
  {
    return cff::subset(font, &cff, &glyphs);
  }

  let copied = source.filter(|_| location.is_default());
  let is_copied = copied.is_some();
  let mut outlines = match copied {
    Some(source) => {
      source.add_components(&mut glyphs)?;
      source.copy(font, &glyphs)?
    }
    None => outline::instance(font, location, &glyphs)?,
  };
  outlines.refer_to_repeated(&glyphs)?;

  let table = |tag| Some(font.table_data(Tag::new(tag))?.as_bytes());
  let (glyf, loca, is_long) = write_glyphs(&outlines.glyphs);
  let (hmtx, long_metrics) = write_metrics(&outlines.metrics);

  let mut head = table(b"head")?.to_vec();
  head.get_mut(8..12)?.fill(0);
  head
    .get_mut(50..52)?
    .copy_from_slice(&[0, u8::from(is_long)]);

  let mut hhea = table(b"hhea")?.to_vec();
  hhea.resize(hhea.len().max(36), 0);
  hhea
    .get_mut(34..36)?
    .copy_from_slice(&long_metrics.to_be_bytes());

  let mut maxp = vec![0, 1, 0, 0];
  maxp.extend(glyphs.num_gids().to_be_bytes());
  maxp.extend_from_slice(&outlines.limits);

  let mut tables: Vec<([u8; 4], Cow<'_, [u8]>)> = vec![
    (*b"glyf", glyf.into()),
    (*b"head", head.into()),
    (*b"hhea", hhea.into()),
    (*b"hmtx", hmtx.into()),
    (*b"loca", loca.into()),
    (*b"maxp", maxp.into()),
  ];

  if is_copied {
    for tag in [b"cvt ", b"fpgm", b"prep"] {
      tables.extend(table(tag).map(|data| (*tag, data.into())));
    }
  }

  // A viewer draws the glyphs without these.
  if let Some(name) = table(b"name").and_then(subset_names) {
    tables.push((*b"name", name));
  }

  if let Some(post) = table(b"post").and_then(|post| subset_glyph_names(post, &glyphs)) {
    tables.push((*b"post", post));
  }

  Some(write_font(tables))
}

/// What the subset holds for each glyph, in the order of the new IDs.
struct Outlines<'a> {
  /// Empty for a glyph kept before.
  glyphs: Vec<Cow<'a, [u8]>>,
  /// Advance and left side bearing.
  metrics: Vec<(u16, i16)>,
  /// The `maxp` table after its glyph count.
  limits: Cow<'a, [u8]>,
}

impl Outlines<'_> {
  /// Makes each glyph that was kept before a composite of the first one.
  fn refer_to_repeated(&mut self, glyphs: &GlyphRemapper) -> Option<()> {
    let mut has_repeated = false;

    for (new, (_, first)) in glyphs.with_first().enumerate() {
      let Some(bounds) = self
        .glyphs
        .get(usize::from(first))
        .filter(|_| new != usize::from(first))
        .and_then(|glyph| Bytes::new(glyph).at(2).ok()?.take(8).ok())
      else {
        continue;
      };
      let flags = CompositeGlyphFlags::ARGS_ARE_XY_VALUES | CompositeGlyphFlags::USE_MY_METRICS;
      let mut composite = vec![0xff, 0xff];

      composite.extend(bounds);
      composite.extend(flags.bits().to_be_bytes());
      composite.extend(first.to_be_bytes());
      // No offset.
      composite.extend([0, 0]);
      *self.glyphs.get_mut(new)? = composite.into();
      has_repeated = true;
    }

    if has_repeated {
      // `maxPoints` to `maxCompositeContours`, `maxComponentElements` and `maxComponentDepth`
      let [points, contours, composite_points, composite_contours] =
        [0, 2, 4, 6].map(|at| read_u16(&self.limits, at));
      let limits = self.limits.to_mut();

      for (at, limit) in [
        (4, composite_points?.max(points?)),
        (6, composite_contours?.max(contours?)),
        (22, read_u16(limits, 22)?.max(1)),
        (24, read_u16(limits, 24)?.saturating_add(1)),
      ] {
        limits
          .get_mut(at..at + 2)?
          .copy_from_slice(&limit.to_be_bytes());
      }
    }

    Some(())
  }
}

struct GlyphSource<'a> {
  glyf: Glyf<'a>,
  loca: Loca<'a>,
}

impl<'a> GlyphSource<'a> {
  /// The data of a glyph, empty where `loca` gives it none or a range that is not in the table.
  fn glyph(&self, id: u16) -> &'a [u8] {
    let offset = |at| Some(self.loca.get_raw(at)? as usize);
    let at = usize::from(id);

    offset(at)
      .zip(offset(at + 1))
      .and_then(|(start, end)| {
        Bytes::new(self.glyf.offset_data().as_bytes())
          .range(start..end)
          .ok()
      })
      .unwrap_or_default()
  }

  /// Adds the glyphs that composite glyphs are made of. `None` if the glyphs share so much data that
  /// they are over the budget.
  fn add_components(&self, glyphs: &mut GlyphRemapper) -> Option<()> {
    let mut budget = Budget::new(self.glyf.offset_data().len());
    let mut pending = glyphs.old_ids.clone();
    let mut walked = FxHashSet::default();

    while let Some(id) = pending.pop() {
      if !walked.insert(id) {
        continue;
      }

      glyphs.remap(id);

      let glyph = budget.read(self.glyph(id))?;

      if !is_composite(glyph) {
        continue;
      }

      pending.extend(
        components(glyph)
          .0
          .into_iter()
          .filter_map(|at| read_u16(glyph, at))
          .filter(|&component| glyphs.get(component).is_none()),
      );
    }

    Some(())
  }

  fn copy(&self, font: &FontRef<'a>, glyphs: &GlyphRemapper) -> Option<Outlines<'a>> {
    let metrics = font.h_glyph_metric_records().ok();
    // A component is the copy that holds the outline, so that it adds no level.
    let new_ids: FxHashMap<_, _> = glyphs.with_first().collect();
    let mut outlines = Outlines {
      glyphs: Vec::with_capacity(glyphs.old_ids.len()),
      metrics: Vec::with_capacity(glyphs.old_ids.len()),
      limits: Bytes::new(font.table_data(Tag::new(b"maxp"))?.as_bytes())
        .at(6)
        .ok()?
        .rest()
        .into(),
    };

    for (new, (id, first)) in glyphs.with_first().enumerate() {
      let glyph = self.glyph(id);

      outlines.glyphs.push(if new != usize::from(first) {
        Cow::default()
      } else if is_composite(glyph) {
        // A glyph that is cut short is empty.
        remap_components(glyph, &new_ids).unwrap_or_default().into()
      } else {
        glyph.into()
      });

      let id = GlyphId::from(id);
      let advance = metrics.as_ref().and_then(|metrics| metrics.advance(id));
      let bearing = metrics
        .as_ref()
        .and_then(|metrics| metrics.side_bearing(id));

      // What is missing is 0 to skrifa too, which moves the glyph by its bearing.
      outlines
        .metrics
        .push((advance.unwrap_or_default(), bearing.unwrap_or_default()));
    }

    Some(outlines)
  }
}

fn is_composite(glyph: &[u8]) -> bool {
  glyph.first().is_some_and(|&byte| byte & 0x80 != 0)
}

/// The places of the component IDs in a composite glyph, and the end of its data, which is `None`
/// if the glyph is cut short.
fn components(glyph: &[u8]) -> (Vec<usize>, Option<usize>) {
  let mut places = Vec::new();
  let mut at = 10;

  while let Some(flags) = read_u16(glyph, at) {
    let flags = CompositeGlyphFlags::from_bits_truncate(flags);
    places.push(at + 2);

    at += if flags.contains(CompositeGlyphFlags::ARG_1_AND_2_ARE_WORDS) {
      8
    } else {
      6
    };
    at += if flags.contains(CompositeGlyphFlags::WE_HAVE_A_SCALE) {
      2
    } else if flags.contains(CompositeGlyphFlags::WE_HAVE_AN_X_AND_Y_SCALE) {
      4
    } else if flags.contains(CompositeGlyphFlags::WE_HAVE_A_TWO_BY_TWO) {
      8
    } else {
      0
    };

    if !flags.contains(CompositeGlyphFlags::MORE_COMPONENTS) {
      let end = if flags.contains(CompositeGlyphFlags::WE_HAVE_INSTRUCTIONS) {
        glyph.len()
      } else {
        at
      };

      return (places, (at <= glyph.len()).then_some(end));
    }
  }

  (places, None)
}

fn remap_components(glyph: &[u8], new_ids: &FxHashMap<u16, u16>) -> Option<Vec<u8>> {
  let (places, end) = components(glyph);
  let mut remapped = Bytes::new(glyph).range(0..end?).ok()?.to_vec();

  for at in places {
    let new = new_ids.get(&read_u16(glyph, at)?)?;
    remapped
      .get_mut(at..at + 2)?
      .copy_from_slice(&new.to_be_bytes());
  }

  Some(remapped)
}

/// The `glyf` and `loca` tables, and whether `loca` has long offsets.
fn write_glyphs(glyphs: &[Cow<'_, [u8]>]) -> (Vec<u8>, Vec<u8>, bool) {
  let size: usize = glyphs
    .iter()
    .map(|glyph| glyph.len().next_multiple_of(2))
    .sum();
  let is_long = size > 2 * usize::from(u16::MAX);
  let mut glyf = Vec::with_capacity(size);
  let mut loca = Vec::with_capacity(4 * (glyphs.len() + 1));
  let mut write_offset = |offset: usize| {
    if is_long {
      loca.extend((offset as u32).to_be_bytes());
    } else {
      loca.extend(((offset / 2) as u16).to_be_bytes());
    }
  };

  write_offset(0);

  for glyph in glyphs {
    glyf.extend_from_slice(glyph);

    if !is_long && glyf.len() % 2 != 0 {
      glyf.push(0);
    }

    write_offset(glyf.len());
  }

  (glyf, loca, is_long)
}

/// The `hmtx` table and the number of advances in it. The last one stands for all that follow.
fn write_metrics(metrics: &[(u16, i16)]) -> (Vec<u8>, u16) {
  let repeated = metrics
    .iter()
    .rev()
    .zip(metrics.iter().rev().skip(1))
    .take_while(|(after, before)| after.0 == before.0)
    .count();
  let advances = metrics.len() - repeated;
  let mut hmtx = Vec::with_capacity(4 * metrics.len());

  for (index, (advance, bearing)) in metrics.iter().enumerate() {
    if index < advances {
      hmtx.extend(advance.to_be_bytes());
    }

    hmtx.extend(bearing.to_be_bytes());
  }

  (hmtx, advances as u16)
}

/// Keeps the Unicode names that tell where the font comes from and what its license is.
fn subset_names(name: &[u8]) -> Option<Cow<'_, [u8]>> {
  const RECORD_LEN: usize = 12;

  if read_u16(name, 0)? != 0 {
    return Some(name.into());
  }

  let count = usize::from(read_u16(name, 2)?);
  let strings = Bytes::new(name).at(read_u16(name, 4)?.into()).ok()?;
  let mut budget = Budget::new(strings.len());
  let mut records = Vec::new();
  let mut storage = Vec::new();
  let mut offsets = FxHashMap::default();

  for record in Bytes::new(name)
    .at(6)
    .ok()?
    .rest()
    .chunks_exact(RECORD_LEN)
    .take(count)
  {
    let platform = read_u16(record, 0)?;
    let is_unicode = platform == 0 || platform == 3 && matches!(read_u16(record, 2)?, 0 | 1 | 10);

    if !is_unicode || !matches!(read_u16(record, 6)?, 0..=9 | 11..=14) {
      continue;
    }

    let start = usize::from(read_u16(record, 10)?);
    // A string that is not there goes without its record.
    let Some(string) = strings
      .range(start..start + usize::from(read_u16(record, 8)?))
      .ok()
      .and_then(|string| budget.read(string))
    else {
      continue;
    };
    let offset = match offsets.entry(string) {
      Entry::Occupied(offset) => *offset.get(),
      Entry::Vacant(entry) => {
        let Ok(offset) = u16::try_from(storage.len()) else {
          continue;
        };

        storage.extend_from_slice(string);
        *entry.insert(offset)
      }
    };

    records.push((Bytes::new(record).take(10).ok()?, offset));
  }

  let mut subset = vec![0, 0];
  subset.extend((records.len() as u16).to_be_bytes());
  subset.extend(
    u16::try_from(6 + records.len() * RECORD_LEN)
      .ok()?
      .to_be_bytes(),
  );

  for (record, offset) in records {
    subset.extend_from_slice(record);
    subset.extend(offset.to_be_bytes());
  }

  subset.extend(storage);

  Some(subset.into())
}

fn subset_glyph_names<'a>(post: &'a [u8], glyphs: &GlyphRemapper) -> Option<Cow<'a, [u8]>> {
  const HEADER_LEN: usize = 32;
  /// How many names every font shares and leaves out.
  const STANDARD_NAMES: u16 = 258;

  let mut strings = Bytes::new(post);
  if strings.u32_be().ok()? != 0x0002_0000 {
    return Some(post.into());
  }
  let header = Bytes::new(post).take(HEADER_LEN as u32).ok()?;
  strings = Bytes::new(post).at(HEADER_LEN as u32).ok()?;
  let count = strings.u16_be().ok()?;
  let indexes = strings.list::<2>(count.into()).ok()?;
  let mut names = Vec::new();
  while names.len() < usize::from(count)
    && let Ok(len) = strings.u8()
    && len != 0
    && let Ok(name) = strings.take(len.into())
  {
    names.push(name);
  }
  let mut subset = header.to_vec();
  subset.extend(glyphs.num_gids().to_be_bytes());

  let mut storage = Vec::new();
  let mut new_indexes = FxHashMap::default();

  for &id in &glyphs.old_ids {
    // The table may name fewer glyphs than there are.
    let mut index = indexes
      .get(usize::from(id))
      .and_then(|word| Bytes::new(word).u16_be().ok())
      .unwrap_or(0);

    if let Some(custom) = index.checked_sub(STANDARD_NAMES) {
      let next = STANDARD_NAMES.checked_add(new_indexes.len() as u16)?;

      index = *new_indexes.entry(custom).or_insert_with(|| {
        let name = names.get(usize::from(custom)).copied().unwrap_or_default();

        storage.push(name.len() as u8);
        storage.extend_from_slice(name);
        next
      });
    }

    subset.extend(index.to_be_bytes());
  }

  subset.extend(storage);

  Some(subset.into())
}

#[allow(
  clippy::expect_used,
  reason = "the head checksum slot is reserved when writing the table directory"
)]
fn write_font(mut tables: Vec<([u8; 4], Cow<'_, [u8]>)>) -> Vec<u8> {
  tables.sort_unstable_by_key(|&(tag, _)| tag);

  let count = tables.len() as u16;
  let entry_selector = count.ilog2() as u16;
  let search_range = 16 << entry_selector;
  let mut offset = 12 + tables.len() * 16;
  let mut checksum_adjustment = 0;
  let mut font = vec![0, 1, 0, 0];

  for field in [
    count,
    search_range,
    entry_selector,
    count * 16 - search_range,
  ] {
    font.extend(field.to_be_bytes());
  }

  for (tag, data) in &tables {
    if tag == b"head" {
      checksum_adjustment = offset + 8;
    }

    font.extend(tag);

    for field in [checksum(data), offset as u32, data.len() as u32] {
      font.extend(field.to_be_bytes());
    }

    offset += data.len().next_multiple_of(4);
  }

  for (_, data) in &tables {
    font.extend_from_slice(data);
    font.resize(font.len().next_multiple_of(4), 0);
  }

  let adjustment = 0xB1B0_AFBA_u32.wrapping_sub(checksum(&font));
  font
    .get_mut(checksum_adjustment..checksum_adjustment + 4)
    .expect("reserved checksum slot")
    .copy_from_slice(&adjustment.to_be_bytes());

  font
}

/// The sum of the big-endian words in `data`, with the last one filled up with zeros.
fn checksum(data: &[u8]) -> u32 {
  let mut input = Bytes::new(data);
  let mut sum = 0u32;
  while let Ok(word) = input.u32_be() {
    sum = sum.wrapping_add(word);
  }
  for (byte, shift) in input.rest().iter().zip([24, 16, 8]) {
    sum = sum.wrapping_add(u32::from(*byte) << shift);
  }
  sum
}

fn read_u16(data: &[u8], at: usize) -> Option<u16> {
  Bytes::new(data).at(at.try_into().ok()?).ok()?.u16_be().ok()
}

#[cfg(test)]
mod tests {
  use std::fmt::Write;

  use skrifa::{
    MetadataProvider,
    outline::{DrawSettings, OutlinePen},
    prelude::Size,
    raw::types::F2Dot14,
  };

  use super::*;

  /// The outline of a glyph in words.
  #[derive(Default)]
  struct Words(String);

  impl OutlinePen for Words {
    fn move_to(&mut self, x: f32, y: f32) {
      write!(self.0, "M{x} {y}").unwrap();
    }

    fn line_to(&mut self, x: f32, y: f32) {
      write!(self.0, "L{x} {y}").unwrap();
    }

    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
      write!(self.0, "Q{cx} {cy} {x} {y}").unwrap();
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
      write!(self.0, "C{cx0} {cy0} {cx1} {cy1} {x} {y}").unwrap();
    }

    fn close(&mut self) {
      self.0.push('Z');
    }
  }

  pub(super) fn outline(font: &FontRef<'_>, id: u16) -> String {
    let mut words = Words::default();

    font
      .outline_glyphs()
      .get(id.into())
      .expect("a glyph")
      .draw(
        DrawSettings::unhinted(Size::unscaled(), LocationRef::default()),
        &mut words,
      )
      .expect("an outline");
    words.0
  }

  pub(super) fn words(words: &[i16]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_be_bytes()).collect()
  }

  /// A font of `count` glyphs 500 units wide, 1,000 to the em, with the `outlines` tables.
  pub(super) fn font(count: u16, outlines: Vec<([u8; 4], Cow<'_, [u8]>)>) -> Vec<u8> {
    let mut head = words(&[1, 0, 1, 0, 0, 0, 0x5f0f, 0x3cf5, 0, 1000]);
    head.resize(54, 0);
    head[51] = 1;

    let mut hhea = words(&[1, 0, 800, -200]);
    hhea.resize(34, 0);
    hhea.extend(count.to_be_bytes());

    let mut maxp = words(&[1, 0]);
    maxp.extend(count.to_be_bytes());
    maxp.extend(words(&[4, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0]));

    let mut tables = vec![
      (*b"head", head.into()),
      (*b"hhea", hhea.into()),
      (*b"hmtx", words(&[500, 0]).repeat(usize::from(count)).into()),
      (*b"maxp", maxp.into()),
    ];
    tables.extend(outlines);

    write_font(tables)
  }

  /// A square with sides of `size`.
  fn square(size: i16) -> Vec<u8> {
    words(&[1, 0, 0, size, size, 3, 0])
      .into_iter()
      .chain([1; 4])
      .chain(words(&[0, size, 0, -size, 0, 0, size, 0]))
      .collect()
  }

  /// A glyph made of others, each moved to the right.
  fn composite(components: &[(i16, i8)]) -> Vec<u8> {
    let mut glyph = words(&[-1, 0, 0, 500, 500]);

    for (index, &(id, x)) in components.iter().enumerate() {
      let more = if index + 1 < components.len() {
        0x20
      } else {
        0
      };

      glyph.extend(words(&[0x2 | more, id]));
      glyph.extend([x as u8, 0]);
    }
    glyph
  }

  fn glyf_font(glyphs: &[Vec<u8>], extra: Vec<([u8; 4], Cow<'_, [u8]>)>) -> Vec<u8> {
    let mut loca = vec![0; 4];
    let mut end = 0_u32;

    for glyph in glyphs {
      end += glyph.len() as u32;
      loca.extend(end.to_be_bytes());
    }

    let mut tables = vec![(*b"glyf", glyphs.concat().into()), (*b"loca", loca.into())];
    tables.extend(extra);
    font(glyphs.len() as u16, tables)
  }

  /// A letter, two marks, and two letters that have both marks.
  fn accented_letters() -> Vec<Vec<u8>> {
    vec![
      Vec::new(),
      square(400),
      square(50),
      square(60),
      composite(&[(1, 0), (2, 10), (3, 20)]),
      composite(&[(1, 0), (3, 30), (2, 40)]),
      composite(&[(4, 0), (5, 5)]),
    ]
  }

  #[test]
  fn composites_share_the_glyphs_they_are_made_of() {
    let data = glyf_font(&accented_letters(), Vec::new());
    let font = FontRef::new(&data).unwrap();
    let mut glyphs = GlyphRemapper::new();

    for id in [4, 5, 6] {
      glyphs.remap(id);
    }

    let subset = subset(&font, LocationRef::default(), glyphs).unwrap();
    let subset = FontRef::new(&subset).unwrap();

    assert_eq!(subset.maxp().unwrap().num_glyphs(), 7);
    for (new, old) in [(1, 4), (2, 5), (3, 6)] {
      assert_eq!(outline(&subset, new), outline(&font, old));
    }
  }

  #[test]
  fn a_glyph_kept_twice_is_stored_once() {
    let data = glyf_font(&accented_letters(), Vec::new());
    let font = FontRef::new(&data).unwrap();
    let mut glyphs = GlyphRemapper::new();

    for id in [1, 4] {
      glyphs.remap(id);
      glyphs.duplicate(id);
    }

    let subset = subset(&font, LocationRef::default(), glyphs).unwrap();
    let subset = FontRef::new(&subset).unwrap();
    let maxp = subset.maxp().unwrap();
    let source = GlyphSource {
      glyf: subset.glyf().unwrap(),
      loca: subset.loca(None).unwrap(),
    };

    for (new, old) in [(1, 1), (2, 1), (3, 4), (4, 4)] {
      assert_eq!(outline(&subset, new), outline(&font, old));
    }
    assert_eq!(source.glyph(2).len(), 16);
    assert_eq!(maxp.max_component_elements(), Some(1));
    assert_eq!(maxp.max_component_depth(), Some(1));
  }

  #[test]
  fn only_a_glyph_that_ends_before_it_starts_is_empty() {
    let mut data = glyf_font(&accented_letters(), Vec::new());
    let loca = FontRef::new(&data)
      .unwrap()
      .table_directory
      .table_records()
      .iter()
      .find(|record| record.tag() == Tag::new(b"loca"))
      .unwrap()
      .offset() as usize;
    // The second glyph then ends at the start of the first, where the third one starts.
    data.copy_within(loca + 4..loca + 8, loca + 12);

    let font = FontRef::new(&data).unwrap();
    let mut glyphs = GlyphRemapper::new();

    for id in [1, 2, 3] {
      glyphs.remap(id);
    }

    let subset = subset(&font, LocationRef::default(), glyphs).unwrap();
    let subset = FontRef::new(&subset).unwrap();
    let source = GlyphSource {
      glyf: subset.glyf().unwrap(),
      loca: subset.loca(None).unwrap(),
    };

    assert_eq!(outline(&subset, 1), outline(&font, 1));
    assert!(source.glyph(2).is_empty());
    assert_eq!(outline(&subset, 3), outline(&font, 1));
  }

  #[test]
  fn a_font_with_too_few_metrics_keeps_its_glyphs_in_place() {
    let mut glyph = square(400);
    // The left edge is 50 units in.
    glyph[3] = 50;
    glyph[19] = 50;
    let mut data = glyf_font(&[Vec::new(), glyph], Vec::new());
    let hhea = FontRef::new(&data)
      .unwrap()
      .table_directory
      .table_records()
      .iter()
      .find(|record| record.tag() == Tag::new(b"hhea"))
      .unwrap()
      .offset() as usize;

    // No advances, and more than the table has.
    for count in [0u16, 258] {
      data[hhea + 34..hhea + 36].copy_from_slice(&count.to_be_bytes());

      let font = FontRef::new(&data).unwrap();
      let mut glyphs = GlyphRemapper::new();
      glyphs.remap(1);
      let subset = subset(&font, LocationRef::default(), glyphs).unwrap();

      assert_eq!(
        outline(&FontRef::new(&subset).unwrap(), 1),
        outline(&font, 1),
        "{count} advances"
      );
    }
  }

  #[test]
  fn a_small_font_can_hold_a_glyph_of_many_points() {
    // 200 points from corner to corner and back, 16 times 16 times.
    let mut line = words(&[1, 0, 0, 400, 400, 199, 0]);
    line.extend([1; 200]);
    line.extend(words(&[400, -400].repeat(200)));
    let outlines = [
      Vec::new(),
      line,
      composite(&[1; 16].map(|part| (part, 0))),
      composite(&[2; 16].map(|part| (part, 0))),
    ];
    let data = glyf_font(&outlines, Vec::new());
    let font = FontRef::new(&data).unwrap();
    let mut glyphs = GlyphRemapper::new();
    glyphs.remap(3);
    let subset = subset(&font, LocationRef::new(&[F2Dot14::from_f32(0.5)]), glyphs).unwrap();

    assert!(subset.len() > 1 << 16);
    assert_eq!(
      outline(&FontRef::new(&subset).unwrap(), 1),
      outline(&font, 3)
    );
  }

  #[test]
  fn glyphs_can_share_their_data() {
    let mut data = glyf_font(&[square(400), Vec::new(), Vec::new()], Vec::new());
    let loca = FontRef::new(&data)
      .unwrap()
      .table_directory
      .table_records()
      .iter()
      .find(|record| record.tag() == Tag::new(b"loca"))
      .unwrap()
      .offset() as usize;
    // The last glyph starts at the first one.
    data[loca + 8..loca + 12].fill(0);

    let font = FontRef::new(&data).unwrap();
    let mut glyphs = GlyphRemapper::new();
    glyphs.remap(2);
    let subset = subset(&font, LocationRef::default(), glyphs).unwrap();

    assert_ne!(outline(&font, 2), "");
    assert_eq!(
      outline(&FontRef::new(&subset).unwrap(), 1),
      outline(&font, 2)
    );
  }

  #[test]
  fn a_glyph_can_be_kept_again_before_it_is_kept() {
    let data = glyf_font(&[Vec::new(), square(400)], Vec::new());
    let font = FontRef::new(&data).unwrap();

    for location in [0.0, 0.5] {
      let mut glyphs = GlyphRemapper::new();
      let ids = [glyphs.duplicate(1), glyphs.remap(1), glyphs.duplicate(1)];
      let coords = [F2Dot14::from_f32(location)];
      let subset = subset(&font, LocationRef::new(&coords), glyphs).unwrap();
      let subset = FontRef::new(&subset).unwrap();

      assert_eq!(ids, [1, 2, 3]);
      for id in ids {
        assert_eq!(
          outline(&subset, id),
          outline(&font, 1),
          "{id} at {location}"
        );
      }
    }
  }

  #[test]
  fn a_damaged_glyph_is_empty_away_from_the_default() {
    let mut data = glyf_font(&accented_letters(), Vec::new());
    let loca = FontRef::new(&data)
      .unwrap()
      .table_directory
      .table_records()
      .iter()
      .find(|record| record.tag() == Tag::new(b"loca"))
      .unwrap()
      .offset() as usize;
    // The second glyph then ends before it starts.
    data.copy_within(loca + 4..loca + 8, loca + 12);

    let mut glyphs = GlyphRemapper::new();
    glyphs.remap(1);
    glyphs.remap(2);

    assert!(
      subset(
        &FontRef::new(&data).unwrap(),
        LocationRef::new(&[F2Dot14::from_f32(0.5)]),
        glyphs
      )
      .is_some()
    );
  }

  #[test]
  fn a_small_font_can_hold_many_glyphs_of_many_parts() {
    // 200 points from corner to corner and back.
    let mut line = words(&[1, 0, 0, 400, 400, 199, 0]);
    line.extend([1; 200]);
    line.extend(words(&[400, -400].repeat(200)));

    let mut outlines = vec![Vec::new(), line];
    outlines.extend((0..100).map(|_| composite(&[1; 16].map(|part| (part, 0)))));
    let data = glyf_font(&outlines, Vec::new());
    let font = FontRef::new(&data).unwrap();
    let mut glyphs = GlyphRemapper::new();
    for id in 2..102 {
      glyphs.remap(id);
    }
    let subset = subset(&font, LocationRef::new(&[F2Dot14::from_f32(0.5)]), glyphs).unwrap();

    assert!(subset.len() > 16 * data.len() + (7 << 16));
    assert_eq!(
      outline(&FontRef::new(&subset).unwrap(), 100),
      outline(&font, 101)
    );
  }

  #[test]
  fn a_component_kept_again_adds_no_level() {
    let outlines = [Vec::new(), square(400), composite(&[(1, 0)])];
    let data = glyf_font(&outlines, Vec::new());
    let font = FontRef::new(&data).unwrap();
    let mut glyphs = GlyphRemapper::new();
    let first = glyphs.duplicate(1);
    let parent = glyphs.remap(2);
    glyphs.remap(1);
    let subset = subset(&font, LocationRef::default(), glyphs).unwrap();
    let subset = FontRef::new(&subset).unwrap();
    let source = GlyphSource {
      glyf: subset.glyf().unwrap(),
      loca: subset.loca(None).unwrap(),
    };

    assert_eq!(read_u16(source.glyph(parent), 12), Some(first));
    assert!(!is_composite(source.glyph(first)));
    assert_eq!(outline(&subset, parent), outline(&font, 2));
  }

  #[test]
  fn a_header_that_is_cut_short_is_filled_up() {
    let mut data = glyf_font(&[Vec::new(), square(400)], Vec::new());
    let place = FontRef::new(&data)
      .unwrap()
      .table_directory
      .table_records()
      .iter()
      .position(|record| record.tag() == Tag::new(b"hhea"))
      .unwrap();
    // The length in its record.
    data[12 + 16 * place + 15] = 4;

    let mut glyphs = GlyphRemapper::new();
    glyphs.remap(1);
    let subset = subset(
      &FontRef::new(&data).unwrap(),
      LocationRef::default(),
      glyphs,
    )
    .unwrap();

    assert_eq!(
      FontRef::new(&subset)
        .unwrap()
        .hhea()
        .unwrap()
        .number_of_h_metrics(),
      1
    );
  }

  #[test]
  fn a_font_of_pictures_alone_has_empty_glyphs() {
    let data = font(2, Vec::new());
    let mut glyphs = GlyphRemapper::new();
    glyphs.remap(1);
    let subset = subset(
      &FontRef::new(&data).unwrap(),
      LocationRef::default(),
      glyphs,
    )
    .unwrap();

    assert_eq!(outline(&FontRef::new(&subset).unwrap(), 1), "");
  }

  #[test]
  fn a_name_that_is_not_there_is_left_out() {
    let mut name = words(&[0, 3, 42]);

    // The family, a style past the end, and the family again as the full name.
    for (id, len, offset) in [(1, 8, 0), (2, 8, 500), (4, 8, 0)] {
      name.extend(words(&[3, 1, 0x409, id, len, offset]));
    }
    name.extend(b"\0N\0a\0m\0e");

    let mut expected = words(&[0, 2, 30]);
    expected.extend(words(&[3, 1, 0x409, 1, 8, 0]));
    expected.extend(words(&[3, 1, 0x409, 4, 8, 0]));
    expected.extend(b"\0N\0a\0m\0e");

    assert_eq!(subset_names(&name).as_deref(), Some(&expected[..]));
  }

  #[test]
  fn a_glyph_without_a_name_reads_as_notdef() {
    let mut post = words(&[2, 0]);
    post.resize(32, 0);
    post.extend(words(&[2, 0, 258]));
    post.extend(b"\x03one");

    let mut glyphs = GlyphRemapper::new();
    glyphs.remap(1);
    glyphs.remap(2);
    glyphs.duplicate(1);

    let mut expected = post[..32].to_vec();
    expected.extend(words(&[4, 0, 258, 0, 258]));
    expected.extend(b"\x03one");

    assert_eq!(
      subset_glyph_names(&post, &glyphs).as_deref(),
      Some(&expected[..])
    );
  }
}
