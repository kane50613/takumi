use takumi::prelude::*;

use crate::test_utils::run_fixture_test;

fn run_document(name: &str, html: &str, body: &str) {
  let node = Node::from_html(
    &format!(
      r#"<!doctype html><html style="{html}"><body style="{body}"><div style="width: 300px; height: 120px; background-color: white"></div></body></html>"#
    ),
    FromHtmlOptions::default(),
  )
  .unwrap();

  run_fixture_test(node, name);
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
