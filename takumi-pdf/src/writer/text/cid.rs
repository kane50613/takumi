use std::{hash::Hash, ops::DerefMut};

use pdf_writer::{
  Finish, Name, Ref, Str,
  types::{CidFontType, FontFlags, SystemInfo, UnicodeCmap},
  writers::WMode,
};
use rustc_hash::FxHashMap;
use skrifa::{
  MetadataProvider,
  instance::{LocationRef, Size},
  raw::{TableProvider, TopLevelTable, tables::cff::Cff},
};
use takumi_core::geometry::Rect;

use super::{CIDIdentifier, FontIdentifier, PDF_UNITS_PER_EM};
use crate::{
  subsetter::{GlyphRemapper, Tag as SubsetTag, subset},
  writer::{
    chunk_container::ChunkContainer,
    configure::ValidationError,
    error::{WriterError, WriterResult},
    geom::{UNIT_RECT, pdf_rect},
    serialize::SerializeContext,
    stream::FilterStreamBuilder,
    surface::Location,
    text::{Font, GlyphId},
    util::{SliceExt, stable_hash128},
  },
};

const SUBSET_TAG_LEN: usize = 6;
pub(crate) const IDENTITY_H: &str = "Identity-H";
pub(crate) const CMAP_NAME: Name = Name(b"Custom");
pub(crate) const SYSTEM_INFO: SystemInfo = SystemInfo {
  registry: Str(b"Adobe"),
  ordering: Str(b"Identity"),
  supplement: 0,
};

pub(crate) type Cid = u16;

/// A shared function for CID fonts and Type3 fonts to write the cmap entries.
pub(crate) fn write_cmap_entry<G>(
  font: &Font,
  entry: Option<&(String, Option<Location>)>,
  sc: &mut SerializeContext,
  cmap: &mut UnicodeCmap<G>,
  g: G,
) where
  G: pdf_writer::types::GlyphId + Into<u32> + Copy,
{
  match entry {
    None => sc.register_validation_error(ValidationError::NoCodepointMapping(
      font.clone(),
      GlyphId::new(g.into()),
      None,
    )),
    Some((text, loc)) => {
      let mut invalid_codepoint = text.is_empty();
      let mut invalid_code = None;
      let mut private_unicode = None;

      for c in text.chars() {
        if matches!(c as u32, 0x0 | 0xFEFF | 0xFFFE) {
          invalid_code = Some(c);
          invalid_codepoint = true;
        }

        if matches!(c as u32, 0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x100000..=0x10FFFD) {
          private_unicode = Some(c);
        }
      }

      match invalid_code {
        Some(c) => sc.register_validation_error(ValidationError::InvalidCodepointMapping(
          font.clone(),
          GlyphId::new(g.into()),
          c,
          *loc,
        )),
        None if invalid_codepoint => sc.register_validation_error(
          ValidationError::NoCodepointMapping(font.clone(), GlyphId::new(g.into()), *loc),
        ),
        _ => {}
      }

      if let Some(code) = private_unicode {
        sc.register_validation_error(ValidationError::UnicodePrivateArea(
          font.clone(),
          GlyphId::new(g.into()),
          code,
          *loc,
        ));
      }

      if !text.is_empty() {
        cmap.pair_with_multiple(g, text.chars());
      }
    }
  }
}

/// A CID-keyed font.
#[derive(Debug)]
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
  cmap_entries: Vec<Option<(String, Option<Location>)>>,
  /// The widths of the glyphs, _indexed by their CID_.
  widths: Vec<f32>,
  /// The further CIDs of a glyph, by the glyph and the text each reads as.
  aliases: FxHashMap<(u16, String), Cid>,
  is_empty: bool,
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
      is_empty: true,
    }
  }

  pub(crate) fn is_empty(&self) -> bool {
    self.is_empty
  }

  pub(crate) fn font(&self) -> &Font {
    &self.font
  }

  // Note that this refers to the units per em in PDF (which is always 1000), and not the
  // units per em of the underlying font.
  pub(crate) fn units_per_em(&self) -> f32 {
    PDF_UNITS_PER_EM
  }

  #[inline]
  pub(crate) fn get_cid(&self, glyph_id: GlyphId) -> Option<u16> {
    self.glyph_remapper.get(glyph_id.to_u32() as u16)
  }

  /// Add a new glyph (if it has not already been added) and return its CID.
  #[inline]
  pub(crate) fn add_glyph(&mut self, glyph_id: GlyphId) -> Cid {
    self.is_empty = false;

    let new_id = self
      .glyph_remapper
      // OpenType glyph ids fit in a `u16`, so a larger one can only be `.notdef`.
      .remap(u16::try_from(glyph_id.to_u32()).unwrap_or(0));

    self.add_width(new_id, glyph_id);

    new_id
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
  pub(crate) fn alias(
    &mut self,
    glyph_id: GlyphId,
    text: &str,
    location: Option<Location>,
  ) -> Option<Cid> {
    self.is_empty = false;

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
    self.set_codepoints(cid, text.to_string(), location);

    Some(cid)
  }

  #[inline]
  pub(crate) fn get_codepoints(&self, cid: Cid) -> Option<&str> {
    self
      .cmap_entries
      .get(cid as usize)
      .and_then(|entry| entry.as_ref())
      .map(|s| s.0.as_str())
  }

  #[inline]
  pub(crate) fn set_codepoints(&mut self, cid: Cid, text: String, location: Option<Location>) {
    let idx = cid as usize;
    if idx >= self.cmap_entries.len() {
      self.cmap_entries.resize_with(idx + 1, || None);
    }
    self.cmap_entries[idx] = Some((text, location));
  }

  #[inline]
  pub(crate) fn identifier(&self) -> FontIdentifier {
    FontIdentifier::Cid(CIDIdentifier(self.font.clone()))
  }

  pub(crate) fn serialize(
    &self,
    sc: &mut SerializeContext,
    chunk_container: &mut ChunkContainer,
    root_ref: Ref,
  ) -> WriterResult<()> {
    let chunk = &mut chunk_container.non_stream.fonts;
    let mut stream_chunk = sc.new_chunk();

    let cid_ref = sc.new_ref();
    let descriptor_ref = sc.new_ref();
    let cmap_ref = sc.new_ref();
    let data_ref = sc.new_ref();

    let glyph_remapper = &self.glyph_remapper;

    let is_glyf = self.font.font_ref().glyf().is_ok();
    let is_cff = self.font.font_ref().cff().is_ok();
    let is_cff2 = self.font.font_ref().cff2().is_ok();

    if !is_glyf && !is_cff && !is_cff2 {
      return Err(WriterError::Font(
        self.font.clone(),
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
      sc.register_validation_error(ValidationError::RestrictedLicense(self.font.clone()));
    }

    let (subsetted_data, global_bbox, cff_range) = subset_font(&self.font, glyph_remapper)?;

    let font_stream = {
      let data = match cff_range {
        Some((start, end)) => &subsetted_data[start..end],
        None => subsetted_data.as_slice(),
      };

      FilterStreamBuilder::new_from_binary_data(data).finish(&sc.serialize_settings())
    };

    let base_font = base_font_name(&self.font, &self.glyph_remapper);
    let base_font_type0 = if is_cff {
      format!("{base_font}-{IDENTITY_H}")
    } else {
      base_font.clone()
    };

    chunk
      .type0_font(root_ref)
      .base_font(Name(base_font_type0.as_bytes()))
      .encoding_predefined(Name(IDENTITY_H.as_bytes()))
      .descendant_font(cid_ref)
      .to_unicode(cmap_ref);

    // IN CID fonts, a upem value of 1000 is assumed for all fonts, so we need to convert.
    let to_pdf_units = |v: f32| v / self.font.units_per_em() * self.units_per_em();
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
    for (w, group) in self.widths.group_by_key(|&w| w) {
      let end = first + group.len();
      let width = to_pdf_units(w);
      if width != default_width {
        let last = end - 1;
        width_writer.same(first as u16, last as u16, width);
      }
      first = end;
    }

    width_writer.finish();
    cid.finish();

    let mut flags = FontFlags::empty();
    flags.set(
      FontFlags::SERIF,
      self
        .font
        .postscript_name()
        .is_some_and(|n| n.contains("Serif")),
    );
    flags.set(FontFlags::FIXED_PITCH, self.font.is_monospaced());
    flags.set(FontFlags::ITALIC, self.font.italic_angle() != 0.0);
    flags.insert(FontFlags::SYMBOLIC);
    flags.insert(FontFlags::SMALL_CAP);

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

    let mut font_descriptor = chunk.font_descriptor(descriptor_ref);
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

    let cmap = {
      let mut cmap = UnicodeCmap::new(CMAP_NAME, SYSTEM_INFO);

      // The subset holds .notdef even when no text uses it.
      let first = u16::from(!matches!(self.cmap_entries.first(), Some(Some(_))));

      for g in first..self.glyph_remapper.num_gids() {
        let entry = self.cmap_entries.get(g as usize).and_then(Option::as_ref);
        write_cmap_entry(&self.font, entry, sc, &mut cmap, g);
      }

      cmap
    };

    let cmap_stream = cmap.finish();
    let cmap_stream =
      FilterStreamBuilder::new_from_content_stream(&cmap_stream, &sc.serialize_settings())
        .finish(&sc.serialize_settings());
    let mut cmap = stream_chunk.cmap(cmap_ref, cmap_stream.encoded_data());
    cmap_stream.write_filters(cmap.deref_mut().deref_mut());
    cmap.writing_mode(WMode::Horizontal);
    cmap.finish();

    let mut stream = stream_chunk.stream(data_ref, font_stream.encoded_data());
    font_stream.write_filters(stream.deref_mut());
    if is_cff {
      stream.pair(Name(b"Subtype"), Name(b"CIDFontType0C"));
    }

    stream.finish();
    chunk_container.streams.fonts.push(stream_chunk);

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

pub(crate) fn base_font_name<T: Hash>(font: &Font, data: &T) -> String {
  const REST_LEN: usize = SUBSET_TAG_LEN + 1 + 1 + IDENTITY_H.len();

  let postscript_name = font.postscript_name().unwrap_or("unknown");
  let max_len = 127 - REST_LEN;
  let trimmed = &postscript_name[..postscript_name.len().min(max_len)];
  let subset_tag = subset_tag(&data);

  format!("{subset_tag}+{trimmed}")
}

fn subset_font(
  font: &Font,
  glyph_remapper: &GlyphRemapper,
) -> WriterResult<(Vec<u8>, Rect<f32>, Option<(usize, usize)>)> {
  let variation_coordinates = font
    .variation_coordinates()
    .iter()
    .map(|v| (SubsetTag::new(v.0.get()), v.1.get()))
    .collect::<Vec<_>>();
  let data = subset(
    font.font_data().as_ref(),
    font.index(),
    &variation_coordinates,
    glyph_remapper,
  )
  .map_err(|e| WriterError::Font(font.clone(), format!("failed to subset font: {e}")))?;

  let subsetted_ref = skrifa::FontRef::new(&data)
    .map_err(|_| WriterError::Font(font.clone(), "failed to subset font".to_string()))?;
  let metrics = subsetted_ref.metrics(Size::unscaled(), LocationRef::default());
  let units_per_em = metrics.units_per_em as f32;
  // `/FontBBox` has to enclose every glyph in the font, which the font's own
  // box already does. Tracing each outline to tighten it costs a full pass over
  // the subset per render and buys nothing a reader looks at.
  let bbox = metrics
    .bounds
    .and_then(|b| Rect::from_ltrb(b.x_min, b.y_min, b.x_max, b.y_max))
    .or_else(|| Rect::from_xywh(0.0, 0.0, units_per_em, units_per_em))
    .ok_or_else(|| WriterError::Font(font.clone(), "failed to subset font".to_string()))?;

  // If we have a CFF font, locate the standalone CFF table byte range inside `data`
  // without re-parsing the subsetted font a second time.
  let cff_range = subsetted_ref.data_for_tag(Cff::TAG).map(|cff| {
    let slice = cff.as_bytes();
    let offset = slice.as_ptr() as usize - data.as_ptr() as usize;
    (offset, offset + slice.len())
  });

  Ok((data, bbox, cff_range))
}
