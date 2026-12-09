use std::{collections::HashMap, fs, sync::Arc};

use takumi::{measure, prelude::*, uncovered_characters};

use crate::test_utils::{
  CONTEXT, TEST_IMAGES, create_test_viewport, render_node, repo_base_path, write_goldens,
};

const SMILE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 36 36"><circle cx="18" cy="18" r="18" fill="#ffcc4d"/><circle cx="12" cy="14" r="3" fill="#664500"/><circle cx="24" cy="14" r="3" fill="#664500"/><path d="M9 22q9 8 18 0" stroke="#664500" stroke-width="3" fill="none"/></svg>"##;
const WIDE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 72 36"><rect width="72" height="36" rx="8" fill="currentColor"/></svg>"##;

/// Inline SVG markup and an `images` key, each resolved as an `<img>`'s `src` is.
fn glyph_images() -> HashMap<Arc<str>, Arc<str>> {
  HashMap::from([
    (Arc::from("😀"), Arc::from(SMILE)),
    (Arc::from("👨‍👩‍👧"), Arc::from(WIDE)),
    (Arc::from("👍🏽"), Arc::from("assets/images/yeecord.png")),
  ])
}

fn page() -> Node {
  Node::from_html(
    r#"<div style="display: flex; flex-direction: column; gap: 24px; width: 1200px; height: 630px; padding: 48px; background-color: white; font-size: 64px; color: rgb(37, 99, 235)">
      <div>Hi 😀 there 👍🏽!</div>
      <div>Family 👨‍👩‍👧 wide</div>
      <div style="text-shadow: 6px 6px 0 rgb(239, 68, 68)">Shadow 😀👍🏽</div>
      <div style="text-shadow: 0 0 8px black">Blur 😀👍🏽</div>
      <div style="background-image: linear-gradient(90deg, rgb(16, 185, 129), rgb(168, 85, 247)); background-clip: text; color: transparent">Clip 😀👍🏽 text</div>
    </div>"#,
    FromHtmlOptions::default(),
  )
  .unwrap()
}

/// A grapheme cluster the render maps to an image draws the image over its em box in place of its
/// glyphs, a ZWJ sequence as one cluster, under shadows and `background-clip: text` as a colour
/// glyph does.
#[test]
fn image_glyphs() {
  let options = RenderOptions::builder()
    .viewport(create_test_viewport())
    .node(page())
    .fonts(&CONTEXT)
    .images(TEST_IMAGES.clone())
    .glyph_images(glyph_images())
    .build();

  write_goldens(options, "image_glyphs").unwrap();

  let without = render_node(page(), create_test_viewport());
  let with = takumi::render(
    RenderOptions::builder()
      .viewport(create_test_viewport())
      .node(page())
      .fonts(&CONTEXT)
      .images(TEST_IMAGES.clone())
      .glyph_images(glyph_images())
      .build(),
  )
  .unwrap();

  assert_ne!(without.as_raw(), with.as_raw());
}

/// Options rendering `html` with [`glyph_images`] and only `fonts`.
fn options<'g>(html: &str, fonts: &'g Fonts) -> RenderOptions<'g> {
  RenderOptions::builder()
    .viewport(create_test_viewport())
    .node(Node::from_html(html, FromHtmlOptions::default()).unwrap())
    .fonts(fonts)
    .images(TEST_IMAGES.clone())
    .glyph_images(glyph_images())
    .build()
}

/// Geist alone, which draws neither emoji nor `é` from a combining mark.
fn latin_fonts() -> Fonts {
  let mut fonts = Fonts::default();

  fonts
    .register(FontResource::new(
      fs::read(repo_base_path("assets/fonts/geist/Geist[wght].woff2")).unwrap(),
    ))
    .unwrap();
  fonts
}

/// An image glyph advances by the image's aspect ratio at the font size, so a 2:1 image takes two
/// ems.
#[test]
fn image_glyph_advances_by_its_aspect_ratio() {
  let measured = measure(options(
    r#"<div style="display: flex"><span style="font-size: 50px; line-height: 1">👨‍👩‍👧</span></div>"#,
    &CONTEXT,
  ))
  .unwrap();
  assert_eq!(measured.children[0].width, 100.0);
}

/// A cluster drawn as an image needs no font, so it is not uncovered, while a sequence the
/// images do not hold whole is left to the fonts.
#[test]
fn image_glyphs_are_not_uncovered() {
  let fonts = latin_fonts();
  let uncovered = |html: &str| uncovered_characters(options(html, &fonts)).unwrap();

  assert_eq!(uncovered("<p>Hi 😀 👍🏽 👨‍👩‍👧</p>"), Vec::<char>::new());
  assert!(uncovered("<p>👨‍👩</p>").contains(&'👨'));
}

/// A cluster split across two elements is not one text item, so it falls back to the fonts
/// instead of drawing part of an image.
#[test]
fn split_cluster_is_left_to_fonts() {
  let fonts = latin_fonts();
  let uncovered = uncovered_characters(options(
    "<p><span>👨\u{200d}👩</span>\u{200d}👧</p>",
    &fonts,
  ))
  .unwrap();

  assert!(uncovered.contains(&'👨'));
}

/// Letter spacing follows an image glyph as it follows any character, outside the image's width.
#[test]
fn letter_spacing_follows_each_image_glyph() {
  let measured = measure(options(
    r#"<div style="display: flex"><span style="font-size: 20px; line-height: 1; letter-spacing: 5px">😀😀</span></div>"#,
    &CONTEXT,
  ))
  .unwrap();

  assert_eq!(measured.children[0].width, 50.0);

  // A ZWJ sequence is one typographic character, which letter spacing follows once.
  let measured = measure(options(
    r#"<div style="display: flex"><span style="font-size: 20px; line-height: 1; letter-spacing: 5px">😀👨‍👩‍👧</span></div>"#,
    &CONTEXT,
  ))
  .unwrap();

  assert_eq!(measured.children[0].width, 70.0);
}
