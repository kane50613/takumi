//! A text SVG shared through the resource cache re-resolves fonts per
//! snapshot instead of keeping the first snapshot's glyphs.

use std::{collections::HashMap, fs};

use takumi::{needs, prelude::*};
use takumi_core::{
  context::{BoxStyle, RenderResources},
  diagnostics::Warnings,
  geometry::Size,
  resources::{
    cache::Cache,
    image::{ImageSource, SvgRaster},
  },
};
use takumi_raster::SvgPixmapRasterizer;

use crate::test_utils::{repo_base_path, write_goldens};

const GEIST: &str = "assets/fonts/geist/Geist[wght].woff2";

const SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="80"><text x="10" y="55" font-family="Swap" font-size="48" fill="black">Hgo</text></svg>"#;

fn fonts_with(path: &str) -> Fonts {
  let bytes = fs::read(repo_base_path(path)).unwrap();
  let mut fonts = Fonts::default();

  fonts
    .register(FontResource::new(bytes).override_info(FontOverride {
      family_name: Some("Swap".into()),
      ..Default::default()
    }))
    .unwrap();
  fonts
}

fn decode(cache: &Cache, svg: &str) -> ImageSource {
  cache
    .decode_image(svg.as_bytes(), ImageCacheMode::Auto)
    .unwrap()
}

fn raster(source: &ImageSource, fonts: &Fonts) -> Vec<u8> {
  let host = BoxStyle::root(
    RenderResources::builder().fonts(fonts.snapshot()).build(),
    SizingContext::builder()
      .viewport(Viewport::new((200, 80)))
      .build(),
  );
  let ImageSource::Svg(svg) = source else {
    panic!("expected an svg");
  };
  let viewport = Size {
    width: 200.0,
    height: 80.0,
  };
  let buffer = svg
    .rasterize_cached(
      SvgRaster::whole(viewport, 200, 80),
      ImageScalingAlgorithm::Auto,
      &host,
      &SvgPixmapRasterizer,
    )
    .unwrap();

  buffer.data().to_vec()
}

#[test]
fn shared_text_svg_follows_the_font_snapshot() {
  let cache = Cache::default();
  let source = decode(&cache, SVG);

  let geist = fonts_with(GEIST);
  let mono = fonts_with("assets/fonts/geist/GeistMono[wght].woff2");

  let with_geist = raster(&source, &geist);
  let with_mono = raster(&source, &mono);

  assert_ne!(with_geist, with_mono);
  assert_eq!(with_geist, raster(&source, &geist));
}

#[test]
fn an_image_follows_the_file_its_font_face_loads() {
  let cache = Cache::default();
  let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="80"><style>@font-face{font-family:Own;src:url(own.woff2)}</style><text x="10" y="55" font-family="Own" font-size="48" fill="black">Hgo</text></svg>"#;
  let source = decode(&cache, svg);
  let with_file = |path: &str| {
    let mut fonts = Fonts::default();

    fonts
      .load_font_file(
        "own.woff2",
        FontSource::from(fs::read(repo_base_path(path)).unwrap()),
      )
      .unwrap();

    raster(&source, &fonts)
  };

  assert_ne!(
    with_file(GEIST),
    with_file("assets/fonts/geist/GeistMono[wght].woff2")
  );
}

#[test]
fn an_image_without_a_response_url_keeps_relative_font_addresses() {
  let cache = Cache::default();
  let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="80"><style>@font-face{font-family:Own;src:url(own.woff2)}</style><text x="10" y="55" font-family="Own" font-size="48" fill="black">Hgo</text></svg>"#;
  let files = |src: &str| {
    let image = cache
      .decode_image_with_warnings(
        svg.as_bytes(),
        ImageCacheMode::Auto,
        Some(src),
        &Warnings::empty(),
      )
      .unwrap();
    let node = Node::image(ImageData {
      src: ImageSourceInput::Url(src.into()),
      width: None,
      height: None,
    });

    needs(
      RenderOptions::builder()
        .viewport(Viewport::new((200, 80)))
        .node(node)
        .fonts(&Fonts::default())
        .images(HashMap::from([(src.into(), image)]))
        .build(),
    )
    .font_files
    .into_iter()
    .collect::<Vec<_>>()
  };

  assert_eq!(files("https://one.test/a/b.svg"), ["own.woff2"]);
  assert_eq!(files("b.svg"), ["own.woff2"]);
}

fn has_ink(rgba: &[u8]) -> bool {
  rgba.as_chunks::<4>().0.iter().any(|pixel| pixel[3] > 0)
}

#[test]
fn text_without_font_family_falls_back_to_a_registered_face() {
  let cache = Cache::default();
  let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="80"><text x="10" y="55" font-size="48" fill="black">Hgo</text></svg>"#;
  let source = decode(&cache, svg);
  let fonts = fonts_with(GEIST);

  assert!(has_ink(&raster(&source, &fonts)));
}

#[test]
fn namespace_prefixed_text_is_rendered() {
  let cache = Cache::default();
  let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:s="http://www.w3.org/2000/svg" width="200" height="80"><s:text x="10" y="55" font-family="Swap" font-size="48" fill="black">Hgo</s:text></svg>"#;
  let source = decode(&cache, svg);
  let fonts = fonts_with(GEIST);

  assert!(has_ink(&raster(&source, &fonts)));
}

#[test]
fn empty_and_paragraph_separator_text_do_not_panic() {
  let cache = Cache::default();
  let fonts = fonts_with(GEIST);

  for svg in [
    r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><text></text></svg>"#,
    r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="40"><text x="0" y="20" font-size="16">A&#x2029;B</text></svg>"#,
    r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><text> </text></svg>"#,
  ] {
    let source = decode(&cache, svg);

    raster(&source, &fonts);
  }
}

/// SVG `<text>` draws a bitmap glyph in its own colors and its fill's opacity, and leaves it out
/// without a fill, as Skia draws color glyphs.
#[test]
fn bitmap_glyphs_draw_in_svg_text() {
  let mut fonts = Fonts::default();

  for path in [GEIST, "assets/fonts/noto-sans/NotoColorEmoji.ttf"] {
    fonts
      .register(FontResource::new(fs::read(repo_base_path(path)).unwrap()))
      .unwrap();
  }

  let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='360' height='120'>\
    <rect width='360' height='120' fill='white'/>\
    <text x='12' y='50' font-family='Geist' font-size='36' fill='black'>Aa \u{1F600}\u{1F389}</text>\
    <text x='12' y='100' font-family='Geist' font-size='36' fill='black' fill-opacity='0.4'>Aa \u{1F600}</text>\
    <text x='220' y='100' font-family='Geist' font-size='36' fill='none' stroke='black'>B\u{1F600}</text>\
    </svg>";
  let node = Node::image((
    format!("data:image/svg+xml;utf8,{svg}").as_str(),
    360.0,
    120.0,
  ));

  write_goldens(
    RenderOptions::builder()
      .viewport(Viewport::new((360, 120)))
      .node(node)
      .fonts(&fonts)
      .build(),
    "svg_text_bitmap_glyphs",
  )
  .unwrap();
}
