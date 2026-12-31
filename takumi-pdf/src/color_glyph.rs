//! Draws the COLR glyphs takumi-core records onto a writer surface.

use skrifa::{FontRef, GlyphId, instance::LocationRef};
use takumi_core::{resources::color_glyph::ColorGlyph, style::Color as CoreColor};

use crate::{
  svg::SvgPainter,
  writer::{color::Color, surface::Surface},
};

/// Draws the COLR drawing of `glyph` in the text color `foreground`, or returns `None` when the
/// font has none for it. Nothing is drawn unless the whole drawing converts.
pub(crate) fn draw(
  font: &FontRef<'_>,
  location: LocationRef<'_>,
  glyph: GlyphId,
  foreground: Color,
  surface: &mut Surface,
) -> Option<()> {
  let [red, green, blue] = foreground.0;
  let color_glyph = ColorGlyph::record(
    font,
    location,
    glyph,
    CoreColor([red, green, blue, u8::MAX]),
    &surface.sc.color_budget,
    &surface.sc.serialize_settings().warnings,
  )?;

  SvgPainter::new(None).draw(surface, &color_glyph.ops);
  Some(())
}
