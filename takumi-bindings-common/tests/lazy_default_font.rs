//! A render whose default font arrives late draws what an embedded one draws.

use std::{fs, sync::Arc};

use takumi_bindings_common::{default_fonts, job::falls_back_to_default_font};
use takumi_core::{
  Fonts,
  layout::node::Node,
  resources::font::{FontOverride, FontResource, FontSource},
  style::StyleSheet,
  viewport::Viewport,
};
use takumi_raster::{RenderOptions, needs, render};

const DEFAULT_FONT: &str = "../assets/fonts/geist/geist-latin-wght-300-800.ttf";
const OWN_FONT: &str = "../assets/fonts/plus-jakarta-sans/PlusJakartaSans-VariableFont_wght.woff2";

fn options<'a>(fonts: &'a Fonts, node: &Node, css: &str) -> RenderOptions<'a> {
  RenderOptions::builder()
    .fonts(fonts)
    .viewport(Viewport::new((240, 120)))
    .node(node.clone())
    .stylesheet(Arc::new(StyleSheet::parse(css).unwrap()))
    .build()
}

fn pixels(fonts: &Fonts, node: &Node, css: &str) -> Vec<u8> {
  render(options(fonts, node, css)).unwrap().into_raw()
}

/// Renders `node` as a lazy renderer does, installing the default font when the read asks, and
/// as an embedded one does, and returns whether the lazy one asked.
fn renders_alike(own_font: bool, node: Node, css: &str) -> bool {
  let embedded = {
    let mut fonts = default_fonts().unwrap();

    if own_font {
      register_own_font(&mut fonts);
    }

    fonts
  };
  let mut lazy = Fonts::default();

  if own_font {
    register_own_font(&mut lazy);
  }

  let asks = falls_back_to_default_font(&needs(options(&lazy, &node, css)));

  if asks {
    lazy
      .install_system_fonts([
        FontResource::new(FontSource::from(fs::read(DEFAULT_FONT).unwrap())).override_info(
          FontOverride {
            family_name: Some("Geist".into()),
            ..Default::default()
          },
        ),
      ])
      .unwrap();
  }

  assert_eq!(
    pixels(&lazy, &node, css),
    pixels(&embedded, &node, css),
    "asked for the default font: {asks}"
  );

  asks
}

fn register_own_font(fonts: &mut Fonts) {
  fonts
    .register(FontResource::new(FontSource::from(
      fs::read(OWN_FONT).unwrap(),
    )))
    .unwrap();
}

fn text(content: &str) -> Node {
  Node::container([Node::text(content)]).with_class_name("container")
}

#[test]
fn text_no_registered_font_draws_waits_for_the_default_font() {
  assert!(renders_alike(false, text("Hello, world"), ""));
  assert!(renders_alike(
    false,
    text("Hello"),
    ".container { font-family: Geist; font-weight: 700 }"
  ));
}

#[test]
fn text_a_registered_font_draws_never_asks() {
  assert!(!renders_alike(true, text("Hello, world"), ""));
}

#[test]
fn a_registered_font_without_a_glyph_asks_for_the_default_font() {
  assert!(renders_alike(true, text("Hello 中"), ""));
}

#[test]
fn a_family_the_text_names_that_no_font_has_asks_only_for_geist() {
  assert!(renders_alike(
    true,
    text("Hello"),
    ".container { font-family: Geist }"
  ));
  assert!(!renders_alike(
    true,
    text("Hello"),
    ".container { font-family: Inter }"
  ));
}

#[test]
fn a_render_without_drawn_text_never_asks() {
  assert!(!renders_alike(
    false,
    Node::container([]).with_class_name("container"),
    ".container { width: 40px; height: 20px; background: red }"
  ));
  assert!(!renders_alike(false, text(" "), ""));
  assert!(!renders_alike(
    false,
    Node::container([Node::container([]).with_class_name("box")]),
    ".box { display: inline-block; width: 30px; height: 30px; background: blue }"
  ));
}
