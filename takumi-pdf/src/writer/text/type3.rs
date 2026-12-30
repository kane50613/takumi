use std::hash::Hash;

use pdf_writer::{
  Filter, Finish, Name, Ref, Str,
  types::{FontFlags, UnicodeCmap},
  writers::WMode,
};
use takumi_core::style::Affine;

use crate::interner::Interner;
use crate::writer::{
  color::Color,
  geom::{UNIT_RECT, expand, pdf_rect},
  graphics::{
    paint::{Fill, Paint},
    xobject::XObject,
  },
  resource::{Resource, ResourceDictionaryBuilder, ResourceName},
  serialize::SerializeContext,
  stream::Stream,
  text::{
    self, Font, GlyphId,
    cid::{CMAP_NAME, IDENTITY_H, SYSTEM_INFO, write_cmap_entry},
    outline::glyph_path,
  },
  util::NameExt,
};

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq)]
pub(crate) struct ColoredGlyph {
  pub(crate) glyph_id: GlyphId,
  // Some formats like COLR and SVG allow drawing the same glyph
  // with a different context color, so we need to store that as well.
  pub(crate) context_color: Color,
}

impl ColoredGlyph {
  pub(crate) fn new(glyph_id: GlyphId, context_color: Color) -> ColoredGlyph {
    Self {
      glyph_id,
      context_color,
    }
  }
}

/// A Type 3 code occupies one byte. The high bytes of the insertion index
/// select a PDF font, and its low byte is the character code in that font.
#[derive(Default)]
pub(super) struct ColorGlyphs {
  glyphs: Interner<ColoredGlyph>,
  /// What each glyph reads as.
  texts: Vec<String>,
  pub(super) refs: Vec<Option<Ref>>,
}
impl ColorGlyphs {
  pub(super) fn lookup(&self, glyph: &ColoredGlyph) -> Option<usize> {
    self.glyphs.get(glyph)
  }
  pub(super) fn insert(&mut self, glyph: ColoredGlyph, text: &str) -> usize {
    let index = self.glyphs.insert(glyph);
    if index.is_multiple_of(256) {
      self.refs.push(None);
    }
    self.texts.push(text.to_owned());
    index
  }
  pub(super) fn text(&self, index: usize) -> &str {
    &self.texts[index]
  }
  pub(super) fn serialize(&self, font: &Font, sc: &mut SerializeContext) {
    let fonts = self.glyphs.values().chunks(256).zip(self.texts.chunks(256));
    for (reference, (glyphs, texts)) in self.refs.iter().zip(fonts) {
      if let Some(id) = reference {
        write_font(font, glyphs, texts, sc, *id);
      }
    }
  }
}
fn write_font(
  font: &Font,
  glyphs: &[ColoredGlyph],
  texts: &[String],
  sc: &mut SerializeContext,
  root_ref: Ref,
) {
  let widths = || {
    glyphs
      .iter()
      .map(|g| font.advance_width(g.glyph_id).unwrap_or_default())
  };
  let mut rd_builder = ResourceDictionaryBuilder::default();
  let mut font_bbox = UNIT_RECT;

  let glyph_streams = glyphs
    .iter()
    .zip(widths())
    .map(|(glyph, width)| {
      let stream = Stream::draw(sc, |surface| {
        if text::draw_color_glyph(
          font,
          glyph.context_color,
          glyph.glyph_id,
          Affine::IDENTITY,
          surface,
        )
        .is_none()
          && let Some(path) = glyph_path(font, glyph.glyph_id)
        {
          // Viewers disagree on the paint inherited by uncolored Type 3 glyphs.
          surface.set_fill(Some(if font.has_damaged_picture(glyph.glyph_id) {
            // The outline of a picture that does not decode takes the color of the text.
            Fill {
              paint: Paint::Color(glyph.context_color),
              ..Fill::default()
            }
          } else {
            Fill::default()
          }));
          surface.set_stroke(None);
          surface.draw_path(&path);
        }
      });
      let mut content = sc.new_content();

      // I considered writing into the stream directly instead of creating an XObject
      // and showing that, but it seems like many viewers don't like that, and emojis
      // look messed up. Using XObjects seems like the best choice here.
      content.start_color_glyph(width);
      if !stream.is_empty() {
        let x_object = XObject::new(&stream, false, false, None);
        expand(&mut font_bbox, &x_object.bbox());
        let x_name = rd_builder.register(Resource::XObject, sc.register_cacheable(x_object));
        content.x_object(x_name.to_pdf_name());
      }

      let stream = content.finish();

      let font_stream = sc.compress(stream.as_slice());

      let stream_ref = sc.new_ref();
      let mut chunk = sc.new_chunk();
      let mut stream = chunk.stream(stream_ref, &[]);
      stream.filter(Filter::FlateDecode);

      stream.finish();
      sc.output.stream(chunk, &font_stream);
      stream_ref
    })
    .collect::<Vec<Ref>>();

  let resource_dictionary = rd_builder.finish();
  let mut chunk = sc.new_chunk();

  let descriptor_ref = sc.new_ref();
  let cmap_ref = sc.new_ref();

  let mut flags = FontFlags::empty();
  flags.set(
    FontFlags::SERIF,
    font.postscript_name().is_some_and(|n| n.contains("Serif")),
  );
  flags.set(FontFlags::FIXED_PITCH, font.is_monospaced());
  flags.set(FontFlags::ITALIC, font.italic_angle() != 0.0);
  flags.insert(FontFlags::SYMBOLIC);
  flags.insert(FontFlags::SMALL_CAP);

  let italic_angle = font.italic_angle();
  let ascender = font_bbox.bottom;
  let descender = font_bbox.top;
  let base_font = base_font_name(font);

  // Write the font descriptor (contains metrics about the font).
  let mut font_descriptor = chunk.font_descriptor(descriptor_ref);
  font_descriptor
    .name(Name(base_font.as_bytes()))
    .flags(flags)
    .bbox(pdf_rect(font_bbox))
    .italic_angle(italic_angle)
    .ascent(ascender)
    .descent(descender)
    // Adobe recommends these for tagged PDF for 1.5+ (descriptors for Type3 fonts
    // are only written for 1.5+ in the first place, so no additional checks needed)
    // so we write them as well.
    // Unfortunately we have no way of determining the actual family name, so we just
    // take the next best thing
    .family(Str(base_font.as_bytes()))
    .stretch(match skrifa::attribute::Stretch::new(font.stretch()) {
      skrifa::attribute::Stretch::ULTRA_CONDENSED => pdf_writer::types::FontStretch::UltraCondensed,
      skrifa::attribute::Stretch::EXTRA_CONDENSED => pdf_writer::types::FontStretch::ExtraCondensed,
      skrifa::attribute::Stretch::CONDENSED => pdf_writer::types::FontStretch::Condensed,
      skrifa::attribute::Stretch::SEMI_CONDENSED => pdf_writer::types::FontStretch::SemiCondensed,
      skrifa::attribute::Stretch::NORMAL => pdf_writer::types::FontStretch::Normal,
      skrifa::attribute::Stretch::SEMI_EXPANDED => pdf_writer::types::FontStretch::SemiExpanded,
      skrifa::attribute::Stretch::EXPANDED => pdf_writer::types::FontStretch::Expanded,
      skrifa::attribute::Stretch::EXTRA_EXPANDED => pdf_writer::types::FontStretch::ExtraExpanded,
      skrifa::attribute::Stretch::ULTRA_EXPANDED => pdf_writer::types::FontStretch::UltraExpanded,
      // Fallback
      _ => pdf_writer::types::FontStretch::Normal,
    })
    .weight(((font.weight() as u16).clamp(100, 900) + 50) / 100 * 100);

  font_descriptor.finish();
  sc.output.object(chunk);

  let mut chunk = sc.new_chunk();
  let mut type3_font = chunk.type3_font(root_ref);
  resource_dictionary.to_pdf_resources(&mut type3_font, sc, false);

  // See https://github.com/typst/typst/issues/5067 as to why we write this.
  type3_font.name(Name(base_font.as_bytes()));
  type3_font.bbox(pdf_rect(font_bbox));
  type3_font.to_unicode(cmap_ref);
  type3_font.matrix(
    Affine::scale(1.0 / (font.units_per_em()), 1.0 / (font.units_per_em())).to_cols_array(),
  );
  type3_font.first_char(0);
  type3_font.last_char(u8::try_from(glyphs.len().saturating_sub(1)).unwrap_or(u8::MAX));
  type3_font.widths(widths());
  type3_font.font_descriptor(descriptor_ref);

  let mut char_procs = type3_font.char_procs();
  for (gid, ref_) in glyph_streams.iter().enumerate() {
    let name = ResourceName::from_prefix_and_number("g", gid as u32);
    char_procs.pair(name.to_pdf_name(), *ref_);
  }
  char_procs.finish();

  let names: Vec<ResourceName> = (0..glyphs.len() as u32)
    .map(|gid| ResourceName::from_prefix_and_number("g", gid))
    .collect();

  type3_font
    .encoding_custom()
    .differences()
    .consecutive(0, names.iter().map(NameExt::to_pdf_name));

  type3_font.finish();
  sc.output.object(chunk);

  let cmap = {
    let mut cmap = UnicodeCmap::new(CMAP_NAME, SYSTEM_INFO);

    for (g, text) in (0..=u8::MAX).zip(texts) {
      write_cmap_entry(text, sc, &mut cmap, g);
    }

    cmap
  };

  let cmap_stream = cmap.finish();
  let cmap_stream = sc.compress(&cmap_stream);
  let mut chunk = sc.new_chunk();
  let mut cmap = chunk.cmap(cmap_ref, &[]);
  cmap.filter(Filter::FlateDecode);
  cmap.writing_mode(WMode::Horizontal);
  cmap.finish();
  sc.output.stream(chunk, &cmap_stream);
}
pub(crate) fn base_font_name(font: &Font) -> String {
  const REST_LEN: usize = 1 + 1 + IDENTITY_H.len();
  let postscript_name = font.postscript_name().unwrap_or("unknown");

  let max_len = 127 - REST_LEN;

  let trimmed = &postscript_name[..postscript_name.len().min(max_len)];

  trimmed.to_string()
}

#[cfg(test)]
mod tests {
  use super::*;
  #[test]
  fn type3_more_than_256_glyphs() {
    let mut colors = ColorGlyphs::default();
    let glyph = |i| ColoredGlyph::new(GlyphId::new(i), Color::default());
    for i in 2..258 {
      colors.insert(glyph(i), "x");
    }
    assert_eq!(colors.refs.len(), 1);
    assert_eq!(colors.lookup(&glyph(20)), Some(18));
    assert_eq!(colors.insert(glyph(512), "y"), 256);
    assert_eq!(colors.refs.len(), 2);
  }
}
