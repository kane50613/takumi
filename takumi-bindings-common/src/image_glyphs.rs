//! The font a binding builds from the images a render's `loadFallbackFonts` hook gives for
//! grapheme clusters.

use takumi_core::{
  Fonts,
  layout::node::Node,
  resources::{
    image::ImageSource,
    image_glyphs::{ImageGlyphError, ImageGlyphs, MAX_IMAGE_SIDE},
  },
  style::{Style, StyleDeclarationBlock},
  viewport::Viewport,
};
use takumi_raster::{OutputFormat, RenderOptions, render, write_image};

/// The height, in pixels, every image is redrawn at, which with [`MAX_IMAGE_SIDE`] bounds what
/// drawing a glyph decodes whatever the image a hook returned.
const GLYPH_HEIGHT: u32 = 128;

/// The font drawing each of `glyphs`, a cluster and its image's bytes in any format an image
/// element takes, redrawn as a `GLYPH_HEIGHT` PNG as wide as its aspect ratio. An image that does not draw is left out, and the
/// clusters past the font's limits are too.
pub fn image_glyph_font(glyphs: impl IntoIterator<Item = (String, Vec<u8>)>) -> Option<Vec<u8>> {
  let fonts = Fonts::default();
  let mut font = ImageGlyphs::default();

  for (cluster, bytes) in glyphs {
    let Some(png) = redraw(&fonts, bytes) else {
      log::warn!("the image for \"{cluster}\" does not draw, so it is left out");
      continue;
    };

    match font.insert(&cluster, png) {
      Ok(()) => {}
      Err(ImageGlyphError::TooMany) => {
        log::warn!("too many image glyphs for one font, so the rest are left out");
        break;
      }
      Err(error) => log::warn!("the image for \"{cluster}\" is left out: {error}"),
    }
  }

  (!font.is_empty()).then(|| font.to_font())
}

/// `bytes` drawn `GLYPH_HEIGHT` tall and as wide as their aspect ratio, up to [`MAX_IMAGE_SIDE`],
/// as a PNG.
fn redraw(fonts: &Fonts, bytes: Vec<u8>) -> Option<Vec<u8>> {
  let source = ImageSource::from_bytes(&bytes).ok()?;
  let (width, height) = source.dimensions();

  if !(width > 0.0 && height > 0.0) {
    return None;
  }

  let side = (GLYPH_HEIGHT as f32 * width / height)
    .round()
    .clamp(1.0, MAX_IMAGE_SIDE as f32) as u32;
  let node = Node::image(source).with_style(Style::from(StyleDeclarationBlock::parse_loosy(
    "width: 100%; height: 100%",
  )));
  let image = render(
    RenderOptions::builder()
      .viewport(Viewport::new((side, GLYPH_HEIGHT)))
      .node(node)
      .fonts(fonts)
      .build(),
  )
  .ok()?;

  // An image that fails to load draws nothing, which is no glyph either.
  if image
    .as_raw()
    .as_chunks::<4>()
    .0
    .iter()
    .all(|pixel| pixel[3] == 0)
  {
    return None;
  }

  let mut png = Vec::new();

  write_image(&image, &mut png, OutputFormat::Png).ok()?;
  Some(png)
}

#[cfg(test)]
mod tests {
  use std::time::Instant;

  use skrifa::{
    FontRef, MetadataProvider,
    instance::{LocationRef, Size},
  };
  use takumi_core::resources::image_glyphs::MAX_IMAGE_GLYPHS;

  use super::image_glyph_font;

  const SQUARE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect width="10" height="10" fill="red"/></svg>"#;

  fn font_of(images: &[(&str, &[u8])]) -> Option<Vec<u8>> {
    image_glyph_font(
      images
        .iter()
        .map(|(cluster, image)| ((*cluster).to_owned(), image.to_vec())),
    )
  }

  #[test]
  fn draws_an_svg_and_leaves_out_bytes_that_draw_nothing() {
    assert!(font_of(&[("★", SQUARE.as_bytes())]).is_some());
    assert!(font_of(&[("★", b"not an image")]).is_none());
    assert!(font_of(&[("★", b"")]).is_none());
  }

  /// An SVG that refers to itself or to a remote image draws what it can without fetching or
  /// looping.
  #[test]
  fn an_svg_that_recurses_or_reaches_out_draws_without_hanging() {
    let recursive = r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 10 10"><g id="a"><use href="#a"/><use xlink:href="#b"/></g><g id="b"><use href="#a"/></g><rect width="10" height="10" fill="red"/></svg>"##;
    let remote = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><image href="http://127.0.0.1:9/x.png" width="10" height="10"/><rect width="5" height="5" fill="red"/></svg>"#;
    let started = Instant::now();

    assert!(font_of(&[("★", recursive.as_bytes()), ("☆", remote.as_bytes())]).is_some());
    assert!(started.elapsed().as_secs() < 10);
  }

  /// A wide image keeps its aspect ratio, so its glyph advances as far across as the image is wide.
  #[test]
  fn keeps_a_wide_image_wide() {
    let wide = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 10"><rect width="20" height="10" fill="red"/></svg>"#;
    let font = font_of(&[("★", wide.as_bytes())]).expect("draws");
    let font = FontRef::new(&font).expect("parses");
    let glyph = font.charmap().map('★').expect("mapped");
    let advance = font
      .glyph_metrics(Size::new(1000.0), LocationRef::default())
      .advance_width(glyph);

    assert_eq!(advance, Some(2000.0));
  }

  /// A PNG whose header claims a huge image draws nothing rather than decoding it.
  #[test]
  fn a_png_claiming_a_huge_size_draws_nothing() {
    let mut bomb = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();

    bomb.extend_from_slice(&100_000u32.to_be_bytes());
    bomb.extend_from_slice(&100_000u32.to_be_bytes());
    bomb.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);

    assert!(font_of(&[("★", &bomb)]).is_none());
  }

  /// More images than a font holds keep the first ones.
  #[test]
  fn keeps_the_images_one_font_holds() {
    let clusters: Vec<String> = (0..MAX_IMAGE_GLYPHS as u32 + 20)
      .map(|index| char::from_u32(0xE000 + index).unwrap().to_string())
      .collect();
    let font = image_glyph_font(
      clusters
        .into_iter()
        .map(|cluster| (cluster, SQUARE.as_bytes().to_vec())),
    );

    assert!(font.is_some());
  }
}
