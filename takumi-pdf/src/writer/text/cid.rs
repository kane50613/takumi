use std::hash::Hash;

use pdf_writer::{
  Filter, Finish, Name, Ref, Str,
  types::{CidFontType, FontFlags, SystemInfo, UnicodeCmap},
  writers::{FontDescriptor, WMode},
};
use rustc_hash::FxHashMap;
use skrifa::raw::TableProvider;
use takumi_core::geometry::Rect;

use super::PDF_UNITS_PER_EM;
use crate::{
  subsetter::{GlyphRemapper, subset},
  writer::{
    configure::ValidationError,
    error::{WriterError, WriterResult},
    geom::{UNIT_RECT, pdf_rect},
    serialize::SerializeContext,
    text::{Font, GlyphId},
    util::stable_hash128,
  },
};

const SUBSET_TAG_LEN: usize = 6;
const IDENTITY_H: &str = "Identity-H";
const CMAP_NAME: Name = Name(b"Custom");
const SYSTEM_INFO: SystemInfo = SystemInfo {
  registry: Str(b"Adobe"),
  ordering: Str(b"Identity"),
  supplement: 0,
};

pub(crate) type Cid = u16;

pub(crate) fn font_flags(font: &Font) -> FontFlags {
  let mut flags = FontFlags::empty();
  flags.set(
    FontFlags::SERIF,
    font.postscript_name().is_some_and(|n| n.contains("Serif")),
  );
  flags.set(FontFlags::FIXED_PITCH, font.is_monospaced());
  flags.set(FontFlags::ITALIC, font.italic_angle() != 0.0);
  flags.insert(FontFlags::SYMBOLIC);
  flags.insert(FontFlags::SMALL_CAP);
  flags
}

/// Writes a deflated horizontal ToUnicode CMap stream from `(code, text)` pairs.
pub(crate) fn write_to_unicode_cmap<'a, G: pdf_writer::types::GlyphId>(
  sc: &mut SerializeContext,
  cmap_ref: Ref,
  entries: impl Iterator<Item = (G, &'a str)>,
) {
  let mut cmap = UnicodeCmap::new(CMAP_NAME, SYSTEM_INFO);

  for (g, text) in entries {
    let last = |matches: fn(u32) -> bool| text.chars().rfind(|&c| matches(c.into()));

    if let Some(c) = last(|c| matches!(c, 0x0 | 0xFEFF | 0xFFFE)) {
      sc.register_validation_error(ValidationError::InvalidCodepointMapping(c));
    }
    if let Some(c) =
      last(|c| matches!(c, 0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x100000..=0x10FFFD))
    {
      sc.register_validation_error(ValidationError::UnicodePrivateArea(c));
    }
    if text.is_empty() {
      sc.register_validation_error(ValidationError::NoCodepointMapping);
    } else {
      cmap.pair_with_multiple(g, text.chars());
    }
  }

  let cmap_stream = cmap.finish();
  let mut chunk = sc.new_chunk();
  let mut cmap = chunk.cmap(cmap_ref, &[]);
  cmap.filter(Filter::FlateDecode);
  cmap.writing_mode(WMode::Horizontal);
  cmap.finish();
  sc.deflated(chunk, cmap_stream.into_vec());
}

/// The font's PostScript name truncated so it fits PDF's 127-byte name limit with `extra_prefix` bytes.
pub(crate) fn trimmed_postscript_name(font: &Font, extra_prefix: usize) -> &str {
  let postscript_name = font.postscript_name().unwrap_or("unknown");
  let max_len = 127 - (extra_prefix + 1 + 1 + IDENTITY_H.len());
  &postscript_name[..postscript_name.len().min(max_len)]
}

/// Inline UTF-8 text for ToUnicode entries, avoiding a heap dereference per glyph.
enum CmapEntry {
  Empty,
  Inline { len: u8, bytes: [u8; 15] },
  Heap(Box<str>),
}

impl CmapEntry {
  fn from_str(text: &str) -> Self {
    let raw = text.as_bytes();
    if raw.len() <= 15 {
      let mut bytes = [0u8; 15];
      bytes[..raw.len()].copy_from_slice(raw);
      Self::Inline {
        len: raw.len() as u8,
        bytes,
      }
    } else {
      Self::Heap(text.into())
    }
  }

  #[inline]
  fn is_set(&self) -> bool {
    !matches!(self, Self::Empty)
  }

  #[inline]
  fn eq_str(&self, text: &str) -> bool {
    match self {
      Self::Empty => false,
      Self::Inline { len, bytes } => &bytes[..usize::from(*len)] == text.as_bytes(),
      Self::Heap(s) => s.as_ref() == text,
    }
  }

  fn as_str(&self) -> Option<&str> {
    match self {
      Self::Empty => None,
      Self::Inline { len, bytes } => std::str::from_utf8(&bytes[..usize::from(*len)]).ok(),
      Self::Heap(s) => Some(s.as_ref()),
    }
  }
}

/// A CID-keyed font.
pub(crate) struct CIDFont {
  /// The _actual_ underlying OTF font of the CID-keyed font.
  font: Font,
  /// A mapper that maps GIDs from the original font to CIDs, i.e. the corresponding GID in the font
  /// subset. The subsetter will ensure that for CID-keyed CFF fonts, the CID-to-GID mapping
  /// will be the identity mapping, regardless of what the mapping was in the original font. This
  /// allows us to index both, CFF and glyf-based fonts, transparently using GIDs,
  /// instead of having to distinguish according to the underlying font. See section
  /// 9.7.4.2 for more information on how glyphs are indexed in a CID-keyed font.
  glyph_remapper: GlyphRemapper,
  /// A mapping from CIDs to their string in the original text, indexed directly by CID.
  cmap_entries: Vec<CmapEntry>,
  /// The widths of the glyphs, _indexed by their CID_.
  widths: Vec<f32>,
  /// The further CIDs of a glyph, by the glyph and the text each reads as.
  aliases: FxHashMap<(u16, String), Cid>,
  pub(crate) reference: Option<Ref>,
}

impl CIDFont {
  /// Create a new CID-keyed font.
  pub(crate) fn new(font: Font) -> CIDFont {
    // Always include the .notdef glyph. Will also always be included by the subsetter in
    // the glyph remapper.
    let widths = vec![font.advance_width(GlyphId::new(0)).unwrap_or(0.0)];

    Self {
      glyph_remapper: GlyphRemapper::new(),
      cmap_entries: Vec::new(),
      widths,
      aliases: FxHashMap::default(),
      font,
      reference: None,
    }
  }

  pub(crate) fn font(&self) -> &Font {
    &self.font
  }

  #[inline]
  pub(crate) fn get_cid(&self, glyph_id: GlyphId) -> Option<u16> {
    self
      .glyph_remapper
      .get(u16::try_from(glyph_id.to_u32()).unwrap_or(0))
  }

  /// Add a new glyph (if it has not already been added) and return its CID.
  #[inline]
  pub(crate) fn add_glyph(&mut self, glyph_id: GlyphId) -> Cid {
    let new_id = self
      .glyph_remapper
      // OpenType glyph ids fit in a `u16`, so a larger one can only be `.notdef`.
      .remap(u16::try_from(glyph_id.to_u32()).unwrap_or(0));

    self.add_width(new_id, glyph_id);

    new_id
  }

  pub(super) fn width(&self, cid: Cid) -> f32 {
    self.widths[usize::from(cid)]
  }

  /// Records the width of `cid`, if it has just been assigned.
  fn add_width(&mut self, cid: Cid, glyph_id: GlyphId) {
    if cid as usize >= self.widths.len() {
      self
        .widths
        .push(self.font.advance_width(glyph_id).unwrap_or(0.0));
    }
  }

  /// The CID that draws `glyph_id` again and reads as `text`, `None` when the subset has no room.
  pub(crate) fn alias(&mut self, glyph_id: GlyphId, text: &str) -> Option<Cid> {
    let old = u16::try_from(glyph_id.to_u32()).unwrap_or(0);

    if let Some(&cid) = self.aliases.get(&(old, text.to_string())) {
      return Some(cid);
    }

    // Every glyph of the font may still join the subset, those only a composite uses included.
    if self.font.num_glyphs() as usize + self.aliases.len() >= usize::from(u16::MAX) {
      return None;
    }

    let cid = self.glyph_remapper.duplicate(old);

    self.add_width(cid, glyph_id);

    self.aliases.insert((old, text.to_string()), cid);
    self.set_codepoints(cid, text);

    Some(cid)
  }

  #[inline]
  pub(crate) fn get_codepoints(&self, cid: Cid) -> Option<&str> {
    self
      .cmap_entries
      .get(cid as usize)
      .and_then(CmapEntry::as_str)
  }

  #[inline]
  pub(super) fn map(&mut self, cid: Cid, text: &str) -> (super::PDFGlyph, bool) {
    let actual = match self.cmap_entries.get(cid as usize) {
      Some(entry) if entry.is_set() => !entry.eq_str(text),
      _ => {
        self.set_codepoints(cid, text);
        false
      }
    };
    (super::PDFGlyph::Cid(cid), actual)
  }
  fn set_codepoints(&mut self, cid: Cid, text: &str) {
    let idx = cid as usize;
    if idx >= self.cmap_entries.len() {
      self.cmap_entries.resize_with(idx + 1, || CmapEntry::Empty);
    }
    self.cmap_entries[idx] = CmapEntry::from_str(text);
  }

  pub(crate) fn serialize(self, sc: &mut SerializeContext, root_ref: Ref) -> WriterResult<()> {
    let mut chunk = sc.new_chunk();

    let cid_ref = sc.new_ref();
    let descriptor_ref = sc.new_ref();
    let cmap_ref = sc.new_ref();
    let data_ref = sc.new_ref();

    let is_glyf = self.font.font_ref().glyf().is_ok();
    let is_cff = self.font.font_ref().cff().is_ok();
    let is_cff2 = self.font.font_ref().cff2().is_ok();

    if !is_glyf && !is_cff && !is_cff2 {
      return Err(WriterError::Font(
        "font is missing an outline table".to_string(),
      ));
    }

    // OS/2 fsType has a few bits that describe which kind of license the font has. Of
    // particular interest is bit 2 "Restricted License embedding", which places restrictions on
    // font embedding that are incompatible with some PDF standards.
    //
    // The OpenType spec intended for the different bits to be mutually exclusive. However, some
    // fonts have multiple of the bits sets. The OpenType spec was thus adjusted to require
    // mutual exclusion, allowing applications to assume the least-restrictive specified
    // variant. Specifically, it also clarifies that "For Restricted License embedding to take
    // effect, the Embedding permissions sub-field must have the value 2 (that is, only bit 1 is
    // set)."
    //
    // Hence, we are not checking `fsType & 2 != 0` (as would be usual for bit flags),
    // but rather `fsType & 0xF == 2`.
    if self
      .font
      .font_ref()
      .os2()
      .is_ok_and(|os2| os2.fs_type() & 0xF == 2)
    {
      sc.register_validation_error(ValidationError::RestrictedLicense);
    }

    let base_font = base_font_name(&self.font, &self.glyph_remapper.old_ids());
    let count = self.glyph_remapper.num_gids();
    let subsetted_data = subset(
      self.font.font_ref(),
      self.font.location_ref(),
      self.glyph_remapper,
    )
    .ok_or_else(|| {
      let name = self.font.postscript_name().unwrap_or("unknown");

      WriterError::Font(format!("failed to subset font {name}"))
    })?;

    let cff_name;
    let base_font_type0 = if is_cff {
      cff_name = format!("{base_font}-{IDENTITY_H}");
      &cff_name
    } else {
      &base_font
    };

    chunk
      .type0_font(root_ref)
      .base_font(Name(base_font_type0.as_bytes()))
      .encoding_predefined(Name(IDENTITY_H.as_bytes()))
      .descendant_font(cid_ref)
      .to_unicode(cmap_ref);
    sc.output.object(chunk);
    let mut chunk = sc.new_chunk();

    // IN CID fonts, a upem value of 1000 is assumed for all fonts, so we need to convert.
    let to_pdf_units = |v: f32| v / self.font.units_per_em() * PDF_UNITS_PER_EM;
    // `/DW` states one width for the whole font, so the width most glyphs share costs
    // nothing to write. Rounding it moves those glyphs into `/W`, so a face whose widths
    // convert to fractions no longer leaves `/W` short.
    //
    // PDF 32000-1 9.7.4.3 types `/DW` as an integer. Poppler ignores a real one and falls
    // back to the spec default of 1000 for every glyph the entry covers.
    let default_width = to_pdf_units(most_common_width(&self.widths)).round();

    let mut cid = chunk.cid_font(cid_ref);
    cid.subtype(if is_cff {
      CidFontType::Type0
    } else {
      CidFontType::Type2
    });
    cid.base_font(Name(base_font.as_bytes()));
    cid.system_info(SYSTEM_INFO);
    cid.font_descriptor(descriptor_ref);
    cid.default_width(default_width);

    if !is_cff {
      cid.cid_to_gid_map_predefined(Name(b"Identity"));
    }

    let mut first = 0;
    let mut width_writer = cid.widths();
    for group in self.widths.chunk_by(PartialEq::eq) {
      let end = first + group.len();
      let width = to_pdf_units(group[0]);
      if width != default_width {
        let last = end - 1;
        width_writer.same(first as u16, last as u16, width);
      }
      first = end;
    }

    width_writer.finish();
    cid.finish();
    sc.output.object(chunk);

    let flags = font_flags(&self.font);

    // `/FontBBox` has to enclose every glyph, which the font's own box already does.
    let global_bbox = self.font.bbox();
    let bbox = pdf_rect(
      Rect::from_ltrb(
        to_pdf_units(global_bbox.left),
        to_pdf_units(global_bbox.top),
        to_pdf_units(global_bbox.right),
        to_pdf_units(global_bbox.bottom),
      )
      .unwrap_or(UNIT_RECT),
    );

    let italic_angle = self.font.italic_angle();
    let ascender = to_pdf_units(self.font.ascent());
    let descender = to_pdf_units(self.font.descent());
    let cap_height = self.font.cap_height().map(to_pdf_units).unwrap_or(ascender);
    let stem_v = (10.0 + 0.244 * (self.font.weight() - 50.0)).max(0.0);

    let mut font_descriptor = sc.shared.indirect(descriptor_ref).start::<FontDescriptor>();
    font_descriptor
      .name(Name(base_font.as_bytes()))
      .flags(flags)
      .bbox(bbox)
      .italic_angle(italic_angle)
      .ascent(ascender)
      .descent(descender)
      .cap_height(cap_height)
      .stem_v(stem_v);

    if is_cff {
      font_descriptor.font_file3(data_ref);
    } else {
      font_descriptor.font_file2(data_ref);
    }

    font_descriptor.finish();

    // The subset holds .notdef even when no text uses it.
    let first = u16::from(!self.cmap_entries.first().is_some_and(CmapEntry::is_set));
    write_to_unicode_cmap(
      sc,
      cmap_ref,
      (first..count).map(|g| {
        let text = self
          .cmap_entries
          .get(g as usize)
          .and_then(CmapEntry::as_str)
          .unwrap_or_default();
        (g, text)
      }),
    );

    let mut chunk = sc.new_chunk();
    let mut stream = chunk.stream(data_ref, &[]);
    stream.filter(Filter::FlateDecode);
    if is_cff {
      stream.pair(Name(b"Subtype"), Name(b"CIDFontType0C"));
    }

    stream.finish();
    sc.deflated(chunk, subsetted_data);

    Ok(())
  }
}

/// Create a tag for a font subset.
fn subset_tag<T: Hash>(data: &T) -> String {
  const BASE: u128 = 26;
  let mut hash = stable_hash128(data);
  let mut letter = [b'A'; SUBSET_TAG_LEN];
  for l in letter.iter_mut() {
    *l = b'A' + (hash % BASE) as u8;
    hash /= BASE;
  }
  letter.iter().copied().map(char::from).collect()
}

/// The width the most glyphs share, which `/DW` then states once.
fn most_common_width(widths: &[f32]) -> f32 {
  let mut counts: FxHashMap<u32, usize> = FxHashMap::default();

  for width in widths {
    *counts.entry(width.to_bits()).or_default() += 1;
  }

  widths
    .iter()
    .copied()
    .max_by_key(|width| counts.get(&width.to_bits()).copied().unwrap_or_default())
    .unwrap_or_default()
}

fn base_font_name<T: Hash>(font: &Font, data: &T) -> String {
  let trimmed = trimmed_postscript_name(font, SUBSET_TAG_LEN);
  let subset_tag = subset_tag(&data);

  format!("{subset_tag}+{trimmed}")
}
