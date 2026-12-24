//! Draws the COLR glyphs takumi-core records onto a writer surface.

use skrifa::{FontRef, GlyphId, MetadataProvider, instance::LocationRef};
use takumi_core::{
  resources::color_glyph::ColorGlyph,
  style::{Affine, Color},
};

use crate::{
  svg::SvgPainter,
  writer::{color::rgb, surface::Surface},
};

/// Draws the COLR drawing of `glyph` in the text color `foreground`, or returns `None` when the
/// font has none for it.
pub(crate) fn draw(
  font: &FontRef<'_>,
  location: LocationRef<'_>,
  glyph: GlyphId,
  foreground: rgb::Color,
  surface: &mut Surface,
) -> Option<()> {
  let rgb::Color(red, green, blue) = foreground;
  let ColorGlyph { ops, bounds } = ColorGlyph::record(
    font,
    location,
    &font.color_glyphs().get(glyph)?,
    Color([red, green, blue, u8::MAX]),
    Affine::IDENTITY,
  )?;

  if bounds.is_none_or(|bounds| bounds.is_empty()) {
    return Some(());
  }

  let fill = surface.get_fill().cloned();
  let stroke = surface.get_stroke().cloned();

  surface.push_transform(&Affine::scale(1.0, -1.0));
  SvgPainter::new(None).draw(surface, &ops);
  surface.pop();
  surface.set_fill(fill);
  surface.set_stroke(stroke);

  Some(())
}
