use skrifa::{MetadataProvider, raw::TableProvider};
use takumi_core::style::Affine;

use crate::writer::{color::Color, surface::Surface, text::Font};

#[cfg(feature = "images")]
pub(crate) mod bitmap;
pub(crate) mod outline;

/// A glyph ID.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash, PartialOrd, Ord)]
pub struct GlyphId(u32);

impl GlyphId {
  /// Create a new glyph ID.
  pub fn new(id: u32) -> Self {
    Self(id)
  }

  /// Get the glyph ID as a u32.
  pub fn to_u32(&self) -> u32 {
    self.0
  }

  pub(crate) fn to_skrifa(self) -> skrifa::GlyphId {
    skrifa::GlyphId::new(self.0)
  }
}

/// Draw a color glyph to a surface.
pub(crate) fn draw_color_glyph(
  font: &Font,
  context_color: Color,
  glyph: GlyphId,
  base_transform: Affine,
  surface: &mut Surface,
) -> Option<()> {
  surface.push_transform(&base_transform);
  surface.push_transform(&Affine::scale(1.0, -1.0));

  // COLR is tried before SVG because drawing SVG glyphs is slow, notably Noto Color Emoji's.
  let drawn = crate::color_glyph::draw(
    font.font_ref(),
    font.location_ref(),
    glyph.to_skrifa(),
    context_color,
    surface,
  )
  .or_else(|| {
    #[cfg(feature = "images")]
    let res = bitmap::draw_glyph(font, glyph, surface);

    #[cfg(not(feature = "images"))]
    let res = None;

    res
  });

  surface.pop();
  surface.pop();

  drawn
}

pub(crate) fn should_outline(font: &Font, glyph: GlyphId) -> bool {
  let info = font.font_info();
  if !info.can_be_cid_font() {
    return false;
  }
  // SVG glyphs are not drawn, yet they keep a font out of the CID path.
  let has_svg = info.has_svg()
    && font
      .font_ref()
      .svg()
      .is_ok_and(|table| table.glyph_data(glyph.to_skrifa()).is_some());
  let has_colr = info.has_colr()
    && font
      .font_ref()
      .color_glyphs()
      .get(glyph.to_skrifa())
      .is_some();
  #[cfg(feature = "images")]
  let has_bitmap = font.has_bitmap_strikes() && bitmap::has_bitmap_data(font, glyph);
  #[cfg(not(feature = "images"))]
  let has_bitmap = false;
  !has_svg && !has_colr && !has_bitmap
}

/// Draw a color glyph or outline glyph to a surface.
pub(crate) fn draw_glyph(
  font: &Font,
  context_color: Color,
  glyph: GlyphId,
  base_transform: Affine,
  surface: &mut Surface,
) -> Option<()> {
  draw_color_glyph(font, context_color, glyph, base_transform, surface)
    .or_else(|| outline::draw_glyph(font, glyph, base_transform, surface))
}

/// A glyph that belongs either to a CID font or a Type 3 font.
#[derive(Clone, Copy)]
pub(crate) enum PDFGlyph {
  Type3(usize),
  Cid(u16),
}

impl PDFGlyph {
  pub(crate) fn slot(self) -> super::FontSlot {
    match self {
      Self::Cid(_) => super::FontSlot::Cid,
      Self::Type3(index) => super::FontSlot::Type3(index / 256),
    }
  }
  /// Encode the glyph into a content stream.
  #[inline(always)]
  pub(crate) fn encode_into(&self, slice: &mut Vec<u8>) {
    match self {
      PDFGlyph::Type3(index) => slice.push(index.to_le_bytes()[0]),
      PDFGlyph::Cid(cid) => {
        slice.push((cid >> 8) as u8);
        slice.push((cid & 0xff) as u8);
      }
    }
  }
}
