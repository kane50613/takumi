//! Each source face supplies one CID subset and one ordered table of color glyphs.
use pdf_writer::Ref;

use crate::writer::text::{
  cid::{CIDFont, Cid},
  type3::ColorGlyphs,
};
pub(crate) mod cid;
pub(crate) mod font;
pub(crate) mod glyph;
pub(crate) mod group;
pub(crate) mod type3;

pub(crate) use font::Codepoints;
pub use font::*;
pub use glyph::*;

pub(crate) const PDF_UNITS_PER_EM: f32 = 1000.0;

/// The PDF font used by a glyph in this font container.
#[derive(Clone, Copy, Debug, Hash, Eq, PartialEq)]
pub(crate) enum FontSlot {
  Cid,
  Type3(usize),
}

/// A container that holds all PDF fonts belonging to an OTF font.
pub(crate) struct FontContainer {
  colors: ColorGlyphs,
  cid_font: CIDFont,
}

impl FontContainer {
  pub(crate) fn new(font: Font) -> Self {
    Self {
      colors: ColorGlyphs::default(),
      cid_font: CIDFont::new(font),
    }
  }

  pub(crate) fn serialize(
    self,
    sc: &mut crate::writer::serialize::SerializeContext,
  ) -> crate::writer::error::WriterResult<()> {
    self.colors.serialize(self.cid_font.font(), sc);
    if let Some(id) = self.cid_font.reference {
      self.cid_font.serialize(sc, id)?;
    }
    Ok(())
  }
  // The subset reserves .notdef even for fonts whose glyphs belong in Type 3.
  fn cached_cid(&self, glyph: GlyphId) -> Option<Cid> {
    self.cid_font.get_cid(glyph).filter(|&cid| cid != 0)
  }

  pub(crate) fn reference(&mut self, slot: FontSlot, next: &mut Ref) -> Ref {
    let reference = match slot {
      FontSlot::Cid => &mut self.cid_font.reference,
      FontSlot::Type3(id) => &mut self.colors.refs[id],
    };
    *reference.get_or_insert_with(|| next.bump())
  }
  /// The CID under which `glyph_id` reads as `text`, where its own CID does not: `None` when
  /// the glyph's own CID serves, or when the glyph is not in the CID font.
  pub(crate) fn alias(&mut self, glyph_id: GlyphId, text: &str) -> Option<Cid> {
    if glyph_id.to_u32() == 0 || !should_outline(self.cid_font.font(), glyph_id) {
      return None;
    }

    let own = self.cid_font.get_cid(glyph_id);

    match own.and_then(|cid| self.cid_font.get_codepoints(cid)) {
      Some(read) if read == text => return None,
      // Only the character the font's `cmap` gives the glyph may claim its own CID.
      None
        if self
          .cid_font
          .font()
          .codepoint(glyph_id)
          .is_some_and(|character| text.chars().eq([character])) =>
      {
        return None;
      }
      _ => {}
    }

    self.cid_font.alias(glyph_id, text)
  }
}
