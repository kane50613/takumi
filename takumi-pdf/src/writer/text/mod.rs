//! Text and font support.
//!
//! The writer has extensive support for OpenType fonts. It supports CFF-based as well
//! as TTF-based OpenType fonts. In addition to that, the writer also supports
//! all major tables used in color fonts, including the `SVG`, `COLR`, `sbix` and
//! `CBDT`/`EBDT` (only PNG) tables, something that, to the best of my knowledge, no other
//! Rust crates provides.
//!
//! Even better is the fact that you do not need to take care of choosing the right
//! table for drawing glyphs: All you need to do is to provide the [`Font`] object with
//! an appropriate index.

use std::{fmt::Debug, hash::Hash};

use rustc_hash::FxHashMap;

use crate::writer::text::{
  cid::{CIDFont, Cid},
  type3::{ColoredGlyph, Gid, Type3Font, Type3FontMapper, Type3ID},
};
pub(crate) mod cid;
pub(crate) mod font;
pub(crate) mod glyph;
pub(crate) mod group;
pub(crate) mod type3;

pub use font::*;
pub use glyph::*;

pub(crate) const PDF_UNITS_PER_EM: f32 = 1000.0;

/// A unique CID identifier.
#[derive(Clone, Debug, Hash, Eq, PartialEq)]
pub(crate) struct CIDIdentifier(pub Font);

/// A unique Type3 font identifier. Type3 fonts can only hold 256 glyphs, which
/// means that we might have to create more than one Type3 font. This is why we
/// additionally store an index that indicates which specific Type3Font we are
/// referring to.
#[derive(Clone, Debug, Hash, Eq, PartialEq)]
pub(crate) struct Type3Identifier(pub Font, pub Type3ID);

/// A font identifier for a PDF font.
#[derive(Clone, Debug, Hash, Eq, PartialEq)]
pub(crate) enum FontIdentifier {
  Cid(CIDIdentifier),
  Type3(Type3Identifier),
}

/// Cheap `Copy` handle identifying which PDF font inside a [`FontContainer`] a glyph belongs to,
/// avoiding [`FontIdentifier`] (`Arc<Font>`) clones on every glyph.
#[derive(Clone, Copy, Debug, Hash, Eq, PartialEq)]
pub(crate) enum FontSlot {
  Cid,
  Type3(Type3ID),
}

/// A container that holds all PDF fonts belonging to an OTF font.
pub(crate) struct FontContainer {
  font: Font,
  type3_mapper: Type3FontMapper,
  cid_font: CIDFont,
  cid_cache: FxHashMap<u32, Cid>,
  type3_cache: FxHashMap<ColoredGlyph, (Type3ID, Gid)>,
}

impl FontContainer {
  pub(crate) fn new(font: Font) -> Self {
    Self {
      font: font.clone(),
      type3_mapper: Type3FontMapper::new(font.clone()),
      cid_font: CIDFont::new(font),
      cid_cache: FxHashMap::default(),
      type3_cache: FxHashMap::default(),
    }
  }

  pub(crate) fn type3_mapper(&self) -> &Type3FontMapper {
    &self.type3_mapper
  }

  pub(crate) fn cid_font(&self) -> &CIDFont {
    &self.cid_font
  }

  #[inline]
  pub(crate) fn get_slot_mut(&mut self, slot: FontSlot) -> Option<&mut dyn PdfFont> {
    match slot {
      FontSlot::Cid => Some(&mut self.cid_font),
      FontSlot::Type3(id) => self
        .type3_mapper
        .get_slot_mut(id)
        .map(|f| f as &mut dyn PdfFont),
    }
  }

  #[inline]
  pub(crate) fn get_slot(&self, slot: FontSlot) -> Option<&dyn PdfFont> {
    match slot {
      FontSlot::Cid => Some(&self.cid_font),
      FontSlot::Type3(id) => self.type3_mapper.get_slot(id).map(|f| f as &dyn PdfFont),
    }
  }

  #[inline]
  pub(crate) fn slot_identifier(&self, slot: FontSlot) -> FontIdentifier {
    match slot {
      FontSlot::Cid => self.cid_font.identifier(),
      FontSlot::Type3(id) => FontIdentifier::Type3(Type3Identifier(self.font.clone(), id)),
    }
  }

  #[inline]
  pub(crate) fn add_glyph_slot(&mut self, glyph: ColoredGlyph) -> (FontSlot, PDFGlyph) {
    let raw_id = glyph.glyph_id.to_u32();
    if let Some(&cid) = self.cid_cache.get(&raw_id) {
      return (FontSlot::Cid, PDFGlyph::Cid(cid));
    }
    if let Some(&(type3_id, gid)) = self.type3_cache.get(&glyph) {
      return (FontSlot::Type3(type3_id), PDFGlyph::Type3(gid));
    }

    if should_outline(&self.font, glyph.glyph_id) {
      let cid = self.cid_font.add_glyph(glyph.glyph_id);
      self.cid_cache.insert(raw_id, cid);
      (FontSlot::Cid, PDFGlyph::Cid(cid))
    } else {
      let (type3_id, gid) = self.type3_mapper.add_glyph_slot(glyph);
      self.type3_cache.insert(glyph, (type3_id, gid));
      (FontSlot::Type3(type3_id), PDFGlyph::Type3(gid))
    }
  }
}

pub(crate) trait PdfFont {
  fn units_per_em(&self) -> f32;
  fn font(&self) -> Font;
  fn font_borrow(&self) -> &Font;
  fn get_codepoints(&self, pdf_glyph: PDFGlyph) -> Option<&str>;
  fn set_codepoints(
    &mut self,
    pdf_glyph: PDFGlyph,
    text: String,
    location: Option<crate::writer::surface::Location>,
  );
  fn get_gid(&self, glyph: ColoredGlyph) -> Option<PDFGlyph>;
  fn force_fill(&self) -> bool;
}

impl PdfFont for Type3Font {
  fn units_per_em(&self) -> f32 {
    self.unit_per_em()
  }

  fn font(&self) -> Font {
    Type3Font::font(self)
  }

  fn font_borrow(&self) -> &Font {
    Type3Font::font_borrow(self)
  }

  fn get_codepoints(&self, pdf_glyph: PDFGlyph) -> Option<&str> {
    match pdf_glyph {
      PDFGlyph::Type3(t3) => self.get_codepoints(t3),
      PDFGlyph::Cid(_) => None,
    }
  }

  fn set_codepoints(
    &mut self,
    pdf_glyph: PDFGlyph,
    text: String,
    location: Option<crate::writer::surface::Location>,
  ) {
    match pdf_glyph {
      PDFGlyph::Type3(t3) => self.set_codepoints(t3, text, location),
      PDFGlyph::Cid(_) => {}
    }
  }

  fn get_gid(&self, glyph: ColoredGlyph) -> Option<PDFGlyph> {
    self.get_gid(&glyph).map(PDFGlyph::Type3)
  }

  fn force_fill(&self) -> bool {
    true
  }
}

impl PdfFont for CIDFont {
  fn units_per_em(&self) -> f32 {
    self.units_per_em()
  }

  fn font(&self) -> Font {
    CIDFont::font(self)
  }

  fn font_borrow(&self) -> &Font {
    CIDFont::font_borrow(self)
  }

  fn get_codepoints(&self, pdf_glyph: PDFGlyph) -> Option<&str> {
    match pdf_glyph {
      PDFGlyph::Type3(_) => None,
      PDFGlyph::Cid(cid) => self.get_codepoints(cid),
    }
  }

  fn set_codepoints(
    &mut self,
    pdf_glyph: PDFGlyph,
    text: String,
    location: Option<crate::writer::surface::Location>,
  ) {
    match pdf_glyph {
      PDFGlyph::Type3(_) => {}
      PDFGlyph::Cid(cid) => self.set_codepoints(cid, text, location),
    }
  }

  fn get_gid(&self, glyph: ColoredGlyph) -> Option<PDFGlyph> {
    self.get_cid(glyph.glyph_id).map(PDFGlyph::Cid)
  }

  fn force_fill(&self) -> bool {
    false
  }
}
