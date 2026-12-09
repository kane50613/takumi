use std::mem::take;

use napi::bindgen_prelude::*;
use takumi_bindings_common::image_glyphs::image_glyph_font;

use crate::pool::install;

/// Redraws the images a render's `loadFallbackFonts` gave into an image glyph font.
pub struct ImageGlyphFontTask {
  pub(crate) glyphs: Vec<(String, Vec<u8>)>,
}

impl Task for ImageGlyphFontTask {
  type Output = Option<Vec<u8>>;
  type JsValue = Option<Buffer>;

  /// Redraws each image off the JS thread, the costly part of building the font.
  fn compute(&mut self) -> Result<Self::Output> {
    let glyphs = take(&mut self.glyphs);

    Ok(install(move || image_glyph_font(glyphs)))
  }

  fn resolve(&mut self, _env: Env, font: Self::Output) -> Result<Self::JsValue> {
    Ok(font.map(Buffer::from))
  }
}
