use std::fs;
use takumi::prelude::*;
use takumi_core::{
  context::{BoxStyle, RenderResources},
  layout::tree::RenderNode,
  scene::Scene,
  style::SizingContext,
};
use takumi_raster::render_scene;

use crate::test_utils::{CONTEXT, generated_path, render_node, run_fixture_test};

fn run_document(name: &str, html: &str, body: &str) {
  let node = Node::from_html(
    &format!(
      r#"<!doctype html><html style="{html}"><body style="{body}"><div style="width: 300px; height: 120px; background-color: white"></div></body></html>"#
    ),
    FromHtmlOptions::default(),
  )
  .unwrap();

  run_fixture_test(node, name);
  let reference = fs::read_to_string(generated_path(&format!("{name}.html"))).unwrap();
  assert_eq!(reference.matches("<html").count(), 1);
  assert_eq!(reference.matches("<body").count(), 1);
}

/// The canvas takes the background of `<body>`, whatever the margin and corners of its box.
#[test]
fn canvas_background_body_color() {
  run_document(
    "canvas_background_body_color",
    "",
    "margin: 60px; padding: 20px; border: 6px solid navy; border-radius: 40px; background-color: rgb(253, 186, 116)",
  );
}

/// A gradient takes the size of the root element's box and repeats over the canvas from there.
#[test]
fn canvas_background_body_gradient() {
  run_document(
    "canvas_background_body_gradient",
    "margin: 30px 50px",
    "margin: 40px; background-image: linear-gradient(135deg, rgb(99, 102, 241), rgb(236, 72, 153))",
  );
}

/// `background-size` and `background-position` read the padding box of the root element.
#[test]
fn canvas_background_position() {
  run_document(
    "canvas_background_position",
    "margin: 40px; padding: 30px; border: 10px solid rgb(15, 118, 110)",
    "margin: 0; background: linear-gradient(90deg, rgb(250, 204, 21) 50%, rgb(37, 99, 235) 50%) 25% 100% / 20% 50px no-repeat rgb(224, 242, 254)",
  );
}

/// With a background on the root element, `<body>` keeps its own in its box.
#[test]
fn canvas_background_root_and_body() {
  run_document(
    "canvas_background_root_and_body",
    "background-color: rgb(187, 247, 208)",
    "margin: 60px; border-radius: 40px; padding: 20px; background-color: rgb(21, 128, 61)",
  );
}

/// The root element's opacity fades the canvas, and its transform leaves the canvas in place.
#[test]
fn canvas_background_root_effects() {
  run_document(
    "canvas_background_root_effects",
    "opacity: 0.5; transform: translateX(200px) rotate(10deg)",
    "margin: 60px; background-color: rgb(190, 24, 93)",
  );
}

#[test]
fn canvas_background_and_content_share_root_opacity() {
  let html = Node::from_html(
    r#"<html style="opacity: .5; background: red"><body style="margin: 0; width: 10px; height: 10px; background: white"></body></html>"#,
    FromHtmlOptions::default(),
  ).unwrap();
  let viewport = Viewport::new((20, 20));
  let context = BoxStyle::root(
    RenderResources::builder().fonts(CONTEXT.snapshot()).build(),
    SizingContext::builder().viewport(viewport).build(),
  );
  let root = RenderNode::from_initial_containing_block(&context, Node::container([html]));
  let scene = Scene::lay_out(root, viewport, true).unwrap();
  let image = render_scene(&scene).unwrap();
  let pixels = image.as_raw().as_chunks::<4>().0;
  assert_eq!(pixels[0][3], pixels[19][3]);
  assert_eq!(pixels[0][1], pixels[0][0]);
  assert_ne!(pixels[0][1], 0);
  assert_eq!(pixels[19][1], 0);
}

#[test]
fn canvas_background_survives_a_singular_root_transform() {
  run_document(
    "canvas_background_singular_transform",
    "background: red; transform: scale(0)",
    "margin: 0; background: blue",
  );
}

#[test]
fn canvas_background_stays_on_the_body_with_containment() {
  for (html, body) in [
    ("container-type: inline-size", ""),
    ("", "container-type: size"),
    ("contain: style", ""),
    ("", "contain: paint"),
  ] {
    let node = Node::from_html(
      &format!(r#"<html style="{html}"><body style="{body}; margin: 5px; width: 10px; height: 10px; background: red"></body></html>"#),
      FromHtmlOptions::default(),
    ).unwrap();
    let image = render_node(node, Viewport::new((20, 20)));
    let pixels = image.as_raw().as_chunks::<4>().0;
    assert_eq!(pixels[0][3], 0, "{html} {body}");
    assert_eq!(pixels[210], [255, 0, 0, 255], "{html} {body}");
  }
}
