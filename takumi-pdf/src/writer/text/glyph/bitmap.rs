use skrifa::{
  MetadataProvider,
  bitmap::{BitmapData, BitmapFormat, Origin},
  instance,
};
use takumi_core::{
  geometry::Size, layout::inline::TextFragment, resources::glyph::FontPicture, style::Affine,
};

use crate::writer::{
  graphics::image::Image,
  surface::Surface,
  text::{Font, GlyphId},
};

pub(crate) fn has_bitmap_data(font: &Font, glyph: GlyphId) -> bool {
  if !font.has_bitmap_strikes() {
    return false;
  }
  // We only support PNG. A damaged one keeps its glyph here too, where its outline draws as a path
  // and no subset has to hold it.
  font.has_damaged_picture(glyph)
    || font_picture(font, glyph)
      .is_some_and(|picture| matches!(picture.glyph.data, BitmapData::Png(_)))
}

/// Notes in `font` which glyphs of `run` have a picture that does not decode.
pub(crate) fn check_pictures(font: &Font, run: &TextFragment<'_>) {
  if !font.has_bitmap_strikes() {
    return;
  }

  let strikes = font.font_ref().bitmap_strikes();

  let cache = run.node.context.resources.cache().glyphs();

  for glyph in run.glyphs() {
    let id = GlyphId::new(glyph.id);

    if font.has_noted_picture(id) {
      continue;
    }

    let has_picture = strikes
      .glyph_for_size(instance::Size::unscaled(), id.to_skrifa())
      .is_some_and(|picture| matches!(picture.data, BitmapData::Png(_)));
    let is_sound = || {
      font_picture(font, id).is_some_and(|picture| {
        picture.is_sound(run.font_data(), run.font_id(), run.font_size, cache)
      })
    };

    font.note_picture(id, has_picture && !is_sound());
  }
}

/// The largest picture `font` holds for `glyph`, `None` for a damaged one.
fn font_picture(font: &Font, glyph: GlyphId) -> Option<FontPicture<'_>> {
  if font.has_damaged_picture(glyph) {
    return None;
  }

  FontPicture::of(
    &font.font_ref().bitmap_strikes(),
    instance::Size::unscaled(),
    glyph.to_skrifa(),
  )
}

/// Draw a bitmap-based glyph on a surface.
pub(crate) fn draw_glyph(font: &Font, glyph: GlyphId, surface: &mut Surface) -> Option<()> {
  let metrics = font
    .font_ref()
    .metrics(instance::Size::unscaled(), font.location_ref());
  let FontPicture {
    glyph: bitmap_glyph,
    size: Size { width, height },
  } = font_picture(font, glyph)?;

  let upem = metrics.units_per_em as f32;

  match bitmap_glyph.data {
    BitmapData::Png(data) => {
      let image = Image::from_png_glyph(data.to_vec().into()).ok()?;
      let size = Size::positive(width as f32, height as f32)?;

      // Adapted from vello.
      let scale_factor = upem / (bitmap_glyph.ppem_y);
      let mut transform = Affine::translation(-bitmap_glyph.bearing_x, bitmap_glyph.bearing_y)
        * Affine::scale(scale_factor, scale_factor)
        * Affine::translation(-bitmap_glyph.inner_bearing_x, -bitmap_glyph.inner_bearing_y);

      transform = match bitmap_glyph.placement_origin {
        Origin::TopLeft => transform,
        Origin::BottomLeft => transform * Affine::translation(0.0, -(height as f32)),
      };

      transform = if let Some(format) = font.font_ref().bitmap_strikes().format() {
        if format == BitmapFormat::Sbix {
          // For unknown reasons, using Apple Color Emoji will lead to a vertical shift on MacOS, but this shift
          // doesn't seem to be coming from the font and most likely is somehow hardcoded. On Windows,
          // this shift will not be applied. However, if this shift is not applied the emojis are a bit
          // too high up when being together with other text, so we try to imitate this.
          // See also https://github.com/harfbuzz/harfbuzz/issues/2679#issuecomment-1345595425
          // We approximate this vertical shift that seems to be produced by it.
          // This value seems to be pretty close to what is happening on MacOS.
          transform * Affine::translation(0.0, 0.128 * upem / scale_factor)
        } else {
          transform
        }
      } else {
        transform
      };

      surface.push_transform(&transform);
      surface.draw_image(image, size);
      surface.pop();

      Some(())
    }
    BitmapData::Bgra(_) => None,
    BitmapData::Mask(_) => None,
  }
}
