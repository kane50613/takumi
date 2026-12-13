use serde_json::{Value, json};

use super::*;
use crate::{
  html::parse_html,
  layout::node::{ImageData, NodeKind},
};

fn element(tree: Value) -> ParsedHtml {
  parse_element(tree, FromHtmlOptions::default()).unwrap()
}

fn html(source: &str) -> ParsedHtml {
  parse_html(source, FromHtmlOptions::default()).unwrap()
}

/// An element tree builds the nodes, presets, and style sheets its markup does.
#[test]
fn builds_what_the_same_markup_builds() {
  let cases = [
    (
      json!({ "tag": "div", "style": "color: red", "children": ["Hi ", { "tag": "b", "children": "there" }] }),
      r#"<div style="color: red">Hi <b>there</b></div>"#,
    ),
    (
      json!({ "tag": "ul", "attrs": { "class": "list", "id": "x", "dir": "rtl", "lang": "ja" }, "children": [{ "tag": "li", "children": [1, " ", 2.5] }] }),
      r#"<ul class="list" id="x" dir="rtl" lang="ja"><li>1 2.5</li></ul>"#,
    ),
    (
      json!({ "tag": "svg", "attrs": { "viewBox": "0 0 1 1", "width": 10 }, "children": [{ "tag": "foreignObject", "children": [{ "tag": "p", "children": "x" }] }] }),
      r#"<svg viewBox="0 0 1 1" width="10"><foreignObject><p>x</p></foreignObject></svg>"#,
    ),
    (
      json!([{ "tag": "style", "children": "p { color: blue }" }, { "tag": "p", "children": "a" }, { "tag": "p", "children": "b" }]),
      "<style>p { color: blue }</style><p>a</p><p>b</p>",
    ),
    (
      json!({ "tag": "input", "attrs": { "disabled": true, "hidden": false, "value": null, "type": "checkbox" } }),
      r#"<input disabled="" type="checkbox">"#,
    ),
  ];

  for (tree, markup) in cases {
    let from_element = element(tree.clone());
    let from_markup = html(markup);

    assert_eq!(
      from_element.node.to_html(),
      from_markup.node.to_html(),
      "{tree}"
    );
    assert_eq!(from_element.css, from_markup.css, "{tree}");
  }
}

/// `null`, booleans, and nested lists render as React renders them: nothing, and their items.
#[test]
fn skips_empty_children_and_flattens_lists() {
  let tree = element(json!({ "tag": "p", "children": [null, false, true, ["a", ["b"]], "c"] }));

  assert_eq!(tree.node.to_html(), html("<p>abc</p>").node.to_html());
}

/// An `<img>` `src` of image bytes or RGBA pixels reaches the image node, and a URL stays a URL.
#[test]
fn keeps_image_data_a_src_holds() {
  let bytes = element(json!({ "tag": "img", "attrs": { "src": [1, 2, 3], "width": 4 } }));
  let rgba = element(
    json!({ "tag": "img", "attrs": { "src": { "width": 1, "height": 1, "data": [0, 0, 0, 255] } } }),
  );
  let url = element(json!({ "tag": "img", "attrs": { "src": "a.png" } }));

  assert!(matches!(
    bytes.node.kind,
    NodeKind::Image(ImageData { src: ImageSourceInput::Buffer(ref data), width: Some(4.0), .. }) if data == &[1, 2, 3]
  ));
  assert!(matches!(
    rgba.node.kind,
    NodeKind::Image(ImageData {
      src: ImageSourceInput::Rgba(_),
      ..
    })
  ));
  assert!(matches!(
    url.node.kind,
    NodeKind::Image(ImageData { src: ImageSourceInput::Url(ref src), .. }) if &**src == "a.png"
  ));
}

/// An element reads the same whatever order its keys come in, as JSON objects are unordered.
#[test]
fn reads_keys_in_any_order() {
  let tag_last = element(
    serde_json::from_str(
      r#"{ "children": [{ "attrs": { "viewbox": "0 0 1 1" }, "tag": "svg" }], "style": "color: red", "tag": "div" }"#,
    )
    .unwrap(),
  );

  assert_eq!(
    tag_last.node.to_html(),
    html(r#"<div style="color: red"><svg viewBox="0 0 1 1"></svg></div>"#)
      .node
      .to_html()
  );
}

/// An element needs a non-empty tag, and has no other keys.
#[test]
fn refuses_malformed_elements() {
  let errors = [
    json!({ "children": ["x"] }),
    json!({ "tag": "" }),
    json!({ "type": "container" }),
  ]
  .map(|tree| {
    parse_element(tree, FromHtmlOptions::default())
      .unwrap_err()
      .to_string()
  });

  assert!(errors[0].contains("missing field `tag`"), "{}", errors[0]);
  assert!(errors[1].contains("missing field `tag`"), "{}", errors[1]);
  assert!(errors[2].contains("unknown field `type`"), "{}", errors[2]);
}

/// Nesting past the limit is refused while reading, before the tree is built.
#[test]
fn refuses_trees_deeper_than_the_limit() {
  let mut tree = json!("leaf");

  for _ in 0..4 {
    tree = json!({ "tag": "div", "children": tree });
  }

  let options = FromHtmlOptions::builder().max_depth(3).build();
  let error = parse_element(tree, options).unwrap_err().to_string();

  assert!(error.contains("deeper than 3"), "{error}");
}

/// An `html` child builds what its markup builds in place, `<style>` elements included.
#[test]
fn an_html_child_builds_its_markup_in_place() {
  let tree = element(json!({
    "tag": "div",
    "children": ["a", { "html": "<b>b</b><style>b { color: red }</style>" }, "c"],
  }));
  let markup = html("<div>a<b>b</b><style>b { color: red }</style>c</div>");

  assert_eq!(tree.node.to_html(), markup.node.to_html());
  assert_eq!(tree.css, markup.css);
}

/// An `html` child stands alone in its object.
#[test]
fn refuses_an_html_child_with_element_keys() {
  let error = parse_element(
    json!({ "html": "<b></b>", "tag": "p" }),
    FromHtmlOptions::default(),
  )
  .unwrap_err()
  .to_string();

  assert!(error.contains("no other keys"), "{error}");
}

/// A prefixed attribute keeps its namespace through namespace resolution.
#[test]
fn keeps_prefixed_attributes() {
  let tree = element(json!({
    "tag": "svg",
    "attrs": { "xmlns:xlink": "http://www.w3.org/1999/xlink" },
    "children": { "tag": "use", "attrs": { "xlink:href": "#a" } },
  }));
  let markup =
    html(r##"<svg xmlns:xlink="http://www.w3.org/1999/xlink"><use xlink:href="#a"></use></svg>"##);

  assert_eq!(tree.node.to_html(), markup.node.to_html());
}

/// Lists nested in lists count toward the limit, so no input reads deeper than it.
#[test]
fn refuses_lists_nested_past_the_limit() {
  let mut tree = json!("leaf");

  for _ in 0..8 {
    tree = json!([tree]);
  }

  let options = FromHtmlOptions::builder().max_depth(3).build();
  let error = parse_element(tree, options).unwrap_err().to_string();

  assert!(error.contains("nest deeper than 6"), "{error}");
}

/// An element holding its children in a list reaches the element limit before the nesting one.
#[test]
fn reads_elements_in_lists_up_to_the_element_limit() {
  let mut tree = json!("leaf");

  for _ in 0..3 {
    tree = json!({ "tag": "div", "children": [tree] });
  }

  let options = FromHtmlOptions::builder().max_depth(3).build();

  assert!(parse_element(tree, options).is_ok());
}

/// A tag or attribute name holds no character that would end it in markup.
#[test]
fn refuses_names_markup_cannot_hold() {
  let errors = [
    json!({ "tag": "rect onload=x" }),
    json!({ "tag": "1div" }),
    json!({ "tag": "svg>" }),
    json!({ "tag": "p", "attrs": { "a b": "x" } }),
    json!({ "tag": "p", "attrs": { "x=\"y": "x" } }),
    json!({ "tag": "p", "attrs": { "": "x" } }),
  ]
  .map(|tree| {
    parse_element(tree, FromHtmlOptions::default())
      .unwrap_err()
      .to_string()
  });

  for error in &errors[..3] {
    assert!(error.contains("is not a tag name"), "{error}");
  }

  for error in &errors[3..] {
    assert!(error.contains("is not an attribute name"), "{error}");
  }
}

/// Markup nested far past the limit fails the limit instead of the stack.
#[test]
fn an_html_child_nested_past_the_limit_fails_the_limit() {
  let markup = "<div>".repeat(100_000);
  let error = parse_element(json!({ "html": markup }), FromHtmlOptions::default())
    .unwrap_err()
    .to_string();

  assert!(error.contains("512"), "{error}");
}
