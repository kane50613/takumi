//! Subsets a font for embedding in a PDF. A font with `glyf` or `CFF2` outlines comes out as a
//! TrueType file at the given location, a font with `CFF` outlines as a bare CID-keyed `CFF`
//! table. Neither has a `cmap`: a glyph's place in the subset is its CID.

mod cff;
mod outline;

use std::borrow::Cow;

use rustc_hash::FxHashMap;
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

/// The glyphs a subset keeps, `.notdef` first.
#[derive(Debug)]
pub(crate) struct GlyphRemapper {
  new_ids: FxHashMap<u16, u16>,
  old_ids: Vec<u16>,
}

impl GlyphRemapper {
  pub(crate) fn new() -> Self {
    Self {
      new_ids: FxHashMap::from_iter([(0, 0)]),
      old_ids: vec![0],
    }
  }

  pub(crate) fn num_gids(&self) -> u16 {
    u16::try_from(self.old_ids.len()).unwrap_or(u16::MAX)
  }

  pub(crate) fn get(&self, old: u16) -> Option<u16> {
    self.new_ids.get(&old).copied()
  }

  pub(crate) fn remap(&mut self, old: u16) -> u16 {
    if let Some(new) = self.get(old) {
      return new;
    }

    let new = self.duplicate(old);
    self.new_ids.insert(old, new);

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
}

/// Subsets `font` to `glyphs`, or returns `None` if one of them cannot be read.
pub(crate) fn subset(
  font: &FontRef<'_>,
  location: LocationRef<'_>,
  mut glyphs: GlyphRemapper,
) -> Option<Vec<u8>> {
  let source = GlyphSource::new(font);

  if let Some(source) = &source {
    source.add_components(&mut glyphs);
  } else if let Ok(cff) = font.cff() {
    return cff::subset(&cff, &glyphs);
  }

  let copied = source.filter(|_| location.is_default());
  let is_copied = copied.is_some();
  let outlines = match copied {
    Some(source) => source.copy(font, &glyphs)?,
    None => outline::instance(font, location, &glyphs)?,
  };

  let table = |tag| Some(font.table_data(Tag::new(tag))?.as_bytes());
  let (glyf, loca, is_long) = write_glyphs(&outlines.glyphs);
  let (hmtx, long_metrics) = write_metrics(&outlines.metrics);

  let mut head = table(b"head")?.to_vec();
  head.get_mut(8..12)?.fill(0);
  head
    .get_mut(50..52)?
    .copy_from_slice(&[0, u8::from(is_long)]);

  let mut hhea = table(b"hhea")?.to_vec();
  *hhea.last_chunk_mut()? = long_metrics.to_be_bytes();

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

  if let Some(name) = table(b"name") {
    tables.push((*b"name", subset_names(name)?));
  }

  if let Some(post) = table(b"post") {
    tables.push((*b"post", subset_glyph_names(post, &glyphs)?));
  }

  Some(write_font(tables))
}

/// What the subset holds for each glyph, in the order of the new IDs.
struct Outlines<'a> {
  glyphs: Vec<Cow<'a, [u8]>>,
  /// Advance and left side bearing.
  metrics: Vec<(u16, i16)>,
  /// The `maxp` table after its glyph count.
  limits: Cow<'a, [u8]>,
}

struct GlyphSource<'a> {
  glyf: Glyf<'a>,
  loca: Loca<'a>,
}

impl<'a> GlyphSource<'a> {
  fn new(font: &FontRef<'a>) -> Option<Self> {
    Some(Self {
      glyf: font.glyf().ok()?,
      loca: font.loca(None).ok()?,
    })
  }

  fn glyph(&self, id: u16) -> Option<&'a [u8]> {
    let start = self.loca.get_raw(id.into())? as usize;
    let end = self.loca.get_raw(usize::from(id) + 1)? as usize;

    self.glyf.offset_data().as_bytes().get(start..end)
  }

  /// Adds the glyphs that composite glyphs are made of.
  fn add_components(&self, glyphs: &mut GlyphRemapper) {
    let mut pending = glyphs.old_ids.clone();

    while let Some(id) = pending.pop() {
      glyphs.remap(id);

      let Some(glyph) = self.glyph(id).filter(|glyph| is_composite(glyph)) else {
        continue;
      };

      pending.extend(
        components(glyph)
          .0
          .into_iter()
          .filter_map(|at| read_u16(glyph, at))
          .filter(|&component| glyphs.get(component).is_none()),
      );
    }
  }

  fn copy(&self, font: &FontRef<'a>, glyphs: &GlyphRemapper) -> Option<Outlines<'a>> {
    let hmtx = font.hmtx().ok()?;
    let mut outlines = Outlines {
      glyphs: Vec::with_capacity(glyphs.old_ids.len()),
      metrics: Vec::with_capacity(glyphs.old_ids.len()),
      limits: font
        .table_data(Tag::new(b"maxp"))?
        .as_bytes()
        .get(6..)?
        .into(),
    };

    for &id in &glyphs.old_ids {
      let glyph = self.glyph(id)?;

      outlines.glyphs.push(if is_composite(glyph) {
        remap_components(glyph, glyphs)?.into()
      } else {
        glyph.into()
      });

      let id = GlyphId::from(id);
      outlines
        .metrics
        .push((hmtx.advance(id)?, hmtx.side_bearing(id)?));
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

fn remap_components(glyph: &[u8], glyphs: &GlyphRemapper) -> Option<Vec<u8>> {
  let (places, end) = components(glyph);
  let mut remapped = glyph.get(..end?)?.to_vec();

  for at in places {
    let new = glyphs.get(read_u16(glyph, at)?)?;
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
  let strings = name.get(usize::from(read_u16(name, 4)?)..)?;
  let mut records = Vec::new();

  for record in name.get(6..6 + count * RECORD_LEN)?.chunks(RECORD_LEN) {
    let platform = read_u16(record, 0)?;
    let is_unicode = platform == 0 || platform == 3 && matches!(read_u16(record, 2)?, 0 | 1 | 10);

    if is_unicode && matches!(read_u16(record, 6)?, 0..=9 | 11..=14) {
      records.push(record);
    }
  }

  let mut subset = vec![0, 0];
  subset.extend((records.len() as u16).to_be_bytes());
  subset.extend(((6 + records.len() * RECORD_LEN) as u16).to_be_bytes());

  let mut storage = Vec::new();
  let mut offsets = FxHashMap::default();

  for record in records {
    let start = usize::from(read_u16(record, 10)?);
    let string = strings.get(start..start + usize::from(read_u16(record, 8)?))?;
    let offset = *offsets.entry(string).or_insert_with(|| {
      let offset = storage.len() as u16;
      storage.extend_from_slice(string);
      offset
    });

    subset.extend_from_slice(&record[..10]);
    subset.extend(offset.to_be_bytes());
  }

  subset.extend(storage);

  Some(subset.into())
}

fn subset_glyph_names<'a>(post: &'a [u8], glyphs: &GlyphRemapper) -> Option<Cow<'a, [u8]>> {
  const HEADER_LEN: usize = 32;
  /// How many names every font shares and leaves out.
  const STANDARD_NAMES: u16 = 258;

  if post.first_chunk()? != &[0, 2, 0, 0] {
    return Some(post.into());
  }

  let count = usize::from(read_u16(post, HEADER_LEN)?);
  let (indexes, mut strings) = post.get(HEADER_LEN + 2..)?.split_at_checked(2 * count)?;
  let mut names = Vec::new();

  while let Some((&len, rest)) = strings.split_first()
    && len != 0
    && let Some((name, rest)) = rest.split_at_checked(len.into())
  {
    names.push(name);
    strings = rest;
  }

  let mut subset = post[..HEADER_LEN].to_vec();
  subset.extend(glyphs.num_gids().to_be_bytes());

  let mut storage = Vec::new();
  let mut next = STANDARD_NAMES;

  for &id in &glyphs.old_ids {
    let index = read_u16(indexes, 2 * usize::from(id))?;

    let Some(custom) = index.checked_sub(STANDARD_NAMES) else {
      subset.extend(index.to_be_bytes());
      continue;
    };

    let name = names.get(usize::from(custom)).copied().unwrap_or_default();
    subset.extend(next.to_be_bytes());
    storage.push(name.len() as u8);
    storage.extend_from_slice(name);
    next = next.checked_add(1)?;
  }

  subset.extend(storage);

  Some(subset.into())
}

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
  font[checksum_adjustment..checksum_adjustment + 4].copy_from_slice(&adjustment.to_be_bytes());

  font
}

/// The sum of the big-endian words in `data`, with the last one filled up with zeros.
fn checksum(data: &[u8]) -> u32 {
  let (words, rest) = data.as_chunks();
  let mut last = [0; 4];
  last[..rest.len()].copy_from_slice(rest);

  words.iter().fold(u32::from_be_bytes(last), |sum, word| {
    sum.wrapping_add(u32::from_be_bytes(*word))
  })
}

fn read_u16(data: &[u8], at: usize) -> Option<u16> {
  Some(u16::from_be_bytes(*data.get(at..)?.first_chunk()?))
}
