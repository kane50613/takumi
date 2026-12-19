use skrifa::raw::TableProvider;

use crate::writer::text::{Font, GlyphId};

pub(crate) fn has_svg_data(font: &Font, glyph: GlyphId) -> bool {
  font
    .font_ref()
    .svg()
    .is_ok_and(|svg_table| svg_table.glyph_data(glyph.to_skrifa()).is_some())
}
