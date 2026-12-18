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
      json!({ "tagName": "div", "style": "color: red", "children": ["Hi ", { "tagName": "b", "children": "there" }] }),
      r#"<div style="color: red">Hi <b>there</b></div>"#,
    ),
    (
      json!({ "tagName": "ul", "attributes": { "class": "list", "id": "x", "dir": "rtl", "lang": "ja" }, "children": [{ "tagName": "li", "children": [1, " ", 2.5] }] }),
      r#"<ul class="list" id="x" dir="rtl" lang="ja"><li>1 2.5</li></ul>"#,
    ),
    (
      json!({ "tagName": "svg", "attributes": { "viewBox": "0 0 1 1", "width": 10 }, "children": [{ "tagName": "foreignObject", "children": [{ "tagName": "p", "children": "x" }] }] }),
      r#"<svg viewBox="0 0 1 1" width="10"><foreignObject><p>x</p></foreignObject></svg>"#,
    ),
    (
      json!([{ "tagName": "style", "children": "p { color: blue }" }, { "tagName": "p", "children": "a" }, { "tagName": "p", "children": "b" }]),
      "<style>p { color: blue }</style><p>a</p><p>b</p>",
    ),
    (
      json!({ "tagName": "input", "attributes": { "disabled": true, "hidden": false, "value": null, "type": "checkbox" } }),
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
  let tree = element(json!({ "tagName": "p", "children": [null, false, true, ["a", ["b"]], "c"] }));

  assert_eq!(tree.node.to_html(), html("<p>abc</p>").node.to_html());
}

/// An `<img>` `src` of image bytes or RGBA pixels reaches the image node, and a URL stays a URL.
#[test]
fn keeps_image_data_a_src_holds() {
  let bytes = element(json!({ "tagName": "img", "attributes": { "src": [1, 2, 3], "width": 4 } }));
  let rgba = element(
    json!({ "tagName": "img", "attributes": { "src": { "width": 1, "height": 1, "data": [0, 0, 0, 255] } } }),
  );
  let url = element(json!({ "tagName": "img", "attributes": { "src": "a.png" } }));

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
      r#"{ "children": [{ "attributes": { "viewbox": "0 0 1 1" }, "tagName": "svg" }], "style": "color: red", "tagName": "div" }"#,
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
    json!({ "style": "color: red", "children": ["x"] }),
    json!({ "tagName": "" }),
    json!({ "type": "container" }),
  ]
  .map(|tree| {
    parse_element(tree, FromHtmlOptions::default())
      .unwrap_err()
      .to_string()
  });

  assert!(
    errors[0].contains("missing field `tagName`"),
    "{}",
    errors[0]
  );
  assert!(
    errors[1].contains("missing field `tagName`"),
    "{}",
    errors[1]
  );
  assert!(errors[2].contains("unknown field `type`"), "{}", errors[2]);
}

/// Nesting past the limit is refused while reading, before the tree is built.
#[test]
fn refuses_trees_deeper_than_the_limit() {
  let mut tree = json!("leaf");

  for _ in 0..4 {
    tree = json!({ "tagName": "div", "children": tree });
  }

  let options = FromHtmlOptions::builder().max_depth(3).build();
  let error = parse_element(tree, options).unwrap_err().to_string();

  assert!(error.contains("deeper than 3"), "{error}");
}

/// An `html` child builds what its markup builds in place, `<style>` elements included.
#[test]
fn an_html_child_builds_its_markup_in_place() {
  let tree = element(json!({
    "tagName": "div",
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
    json!({ "html": "<b></b>", "tagName": "p" }),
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
    "tagName": "svg",
    "attributes": { "xmlns:xlink": "http://www.w3.org/1999/xlink" },
    "children": { "tagName": "use", "attributes": { "xlink:href": "#a" } },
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
    tree = json!({ "tagName": "div", "children": [tree] });
  }

  let options = FromHtmlOptions::builder().max_depth(3).build();

  assert!(parse_element(tree, options).is_ok());
}

/// A tag or attribute name holds no character that would end it in markup.
#[test]
fn refuses_names_markup_cannot_hold() {
  let errors = [
    json!({ "tagName": "rect onload=x" }),
    json!({ "tagName": "1div" }),
    json!({ "tagName": "svg>" }),
    json!({ "tagName": "p", "attributes": { "a b": "x" } }),
    json!({ "tagName": "p", "attributes": { "x=\"y": "x" } }),
    json!({ "tagName": "p", "attributes": { "": "x" } }),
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

/// A literal `src` that spells an internal name stays a URL, and image data stays with its element.
#[test]
fn image_data_belongs_to_its_element() {
  let tree = element(json!([
    { "tagName": "img", "attributes": { "src": "takumi-image:0" } },
    { "tagName": "img", "attributes": { "src": [1, 2, 3] } },
  ]));
  let NodeKind::Container { children } = &tree.node.kind else {
    panic!("two roots make a container");
  };

  assert!(matches!(
    &children[0].kind,
    NodeKind::Image(ImageData { src: ImageSourceInput::Url(src), .. }) if &**src == "takumi-image:0"
  ));
  assert!(matches!(
    &children[1].kind,
    NodeKind::Image(ImageData { src: ImageSourceInput::Buffer(data), .. }) if data == &[1, 2, 3]
  ));
}

/// Only `src` takes image data, and the inline style has one place.
#[test]
fn refuses_image_data_and_styles_where_they_do_not_go() {
  let image_data = parse_element(
    json!({ "tagName": "div", "attributes": { "data-x": [1, 2] } }),
    FromHtmlOptions::default(),
  )
  .unwrap_err()
  .to_string();
  let style_attr = parse_element(
    json!({ "tagName": "div", "attributes": { "style": "color: red" } }),
    FromHtmlOptions::default(),
  )
  .unwrap_err()
  .to_string();

  assert!(image_data.contains("only `src` takes"), "{image_data}");
  assert!(style_attr.contains("its `style` key"), "{style_attr}");
}

/// HTML names read case-insensitively, as the tokenizer lowercases them, and SVG names keep
/// their SVG casing.
#[test]
fn lowercases_html_names_and_cases_svg_ones() {
  let tree = element(json!({
    "tagName": "DIV",
    "attributes": { "ID": "x" },
    "children": { "tagName": "svg", "attributes": { "VIEWBOX": "0 0 1 1" } },
  }));

  assert_eq!(
    tree.node.to_html(),
    html(r#"<div id="x"><svg viewBox="0 0 1 1"></svg></div>"#)
      .node
      .to_html()
  );
}

/// A limit at the top of `usize` still reads a shallow tree.
#[test]
fn reads_a_shallow_tree_under_the_largest_limit() {
  let options = FromHtmlOptions::builder().max_depth(usize::MAX).build();

  assert!(parse_element(json!({ "tagName": "div" }), options).is_ok());
}

/// Attribute names that match once lowercased keep the first value, as HTML keeps it, and image
/// data follows `src` in any case.
#[test]
fn repeated_names_keep_the_first_value_and_src_reads_in_any_case() {
  let tree = element(json!({ "tagName": "p", "attributes": { "ID": "first", "id": "second" } }));
  let image = element(json!({ "tagName": "img", "attributes": { "SRC": [1, 2, 3] } }));

  assert_eq!(
    tree.node.to_html(),
    html(r#"<p ID="first" id="second"></p>"#).node.to_html()
  );
  assert!(matches!(
    image.node.kind,
    NodeKind::Image(ImageData { src: ImageSourceInput::Buffer(ref data), .. }) if data == &[1, 2, 3]
  ));
}

/// A later `src` in another case neither replaces the first one nor brings image data.
#[test]
fn a_repeated_src_keeps_the_first() {
  // JSON text keeps its key order, which a `Value` map would sort.
  let mut source = serde_json::Deserializer::from_str(
    r#"{ "tagName": "img", "attributes": { "src": "first.png", "SRC": [1, 2, 3] } }"#,
  );
  let tree = parse_element(&mut source, FromHtmlOptions::default()).unwrap();

  assert!(matches!(
    tree.node.kind,
    NodeKind::Image(ImageData { src: ImageSourceInput::Url(ref src), .. }) if &**src == "first.png"
  ));
}

fn tree_of(source: &str) -> Value {
  serde_json::to_value(ElementTree::from_html(source, FromHtmlOptions::default()).unwrap()).unwrap()
}

/// Markup read back from its element tree builds the nodes and style sheets the markup builds.
#[test]
fn an_element_tree_of_markup_builds_what_the_markup_builds() {
  let cases = [
    r#"<div class="a" id="b" style="color: red" data-x="1">Hi <b>there</b></div>"#,
    "<style>p:nth-child(2) { color: blue }</style><p>a</p><p>b</p>",
    r#"<link rel="stylesheet" href="a.css"><meta charset="utf-8"><p>a</p>"#,
    "<div>  a\n\t<span> b </span>  </div>",
    "<p>&amp; &lt;b&gt; &nbsp;&copy; &#x1F600;</p>",
    r##"<svg viewBox="0 0 10 10" style="width: 10px"><defs><linearGradient id="g"><stop offset="0"/></linearGradient></defs><use xlink:href="#g" xml:lang="en"/><foreignObject><p style="color: red">x</p></foreignObject></svg>"##,
    "<textarea>a <b>b</b> &amp;</textarea><title>a <b></title><script>if (a < b) {}</script><xmp><i></xmp>",
    "<template><img src=a.png></template><p>b</p>",
    "<div>a<!-- b -->c <b>d</b><!-- e --> f<!---->g</div>",
    "<!-- a -->x<!-- b -->y<!-- c -->",
    "<math><mi>x</mi><annotation-xml><div>y</div></annotation-xml></math>",
    "<!doctype html><html lang=en><head><style>body { margin: 0 }</style></head><body><p>a</p></body></html>",
    "\u{feff}<html><body>a<!-- b -->c</body></html>",
    "<ul><li>a<li>b</ul><table><tr><td>c</table>",
    r#"<input disabled type=checkbox value=""><img src="a.png" width="4">"#,
    "",
    "  text only  ",
  ];

  for markup in cases {
    // Text keeps the attributes in order, as a JavaScript object does, where a `Value` sorts them.
    let tree =
      serde_json::to_string(&ElementTree::from_html(markup, FromHtmlOptions::default()).unwrap())
        .unwrap();
    let from_tree = parse_element(
      &mut serde_json::Deserializer::from_str(&tree),
      FromHtmlOptions::default(),
    )
    .unwrap();
    let from_markup = html(markup);

    assert_eq!(
      from_tree.node.to_html(),
      from_markup.node.to_html(),
      "{markup:?} as {tree}"
    );
    assert_eq!(from_tree.css, from_markup.css, "{markup:?} as {tree}");
    assert_eq!(from_tree.links, from_markup.links, "{markup:?} as {tree}");
  }
}

/// An element holds its `style` in its own key and its children in a list, comments are left out,
/// and white space around the top level is dropped.
#[test]
fn writes_elements_as_the_element_tree_reads_them() {
  assert_eq!(
    tree_of("\n<div class=\"a\" style=\"color: red\" hidden>Hi <!-- x --><b>there</b></div>\n"),
    json!({
      "tagName": "div",
      "attributes": { "class": "a", "hidden": "" },
      "style": "color: red",
      "children": ["Hi ", { "tagName": "b", "children": ["there"] }],
    })
  );
  assert_eq!(
    tree_of("<p>a</p> <p>b</p>"),
    json!({
      "children": [{ "tagName": "p", "children": ["a"] }, " ", { "tagName": "p", "children": ["b"] }],
    })
  );
  assert_eq!(
    tree_of("a<!-- b --><!-- c -->d<!-- e --><i></i><!-- f -->"),
    json!({ "children": ["a", { "html": "<!-- b -->" }, "d", { "tagName": "i" }] })
  );
  assert_eq!(
    tree_of("<!-- only a comment -->"),
    json!({ "children": [] })
  );
  assert_eq!(
    tree_of(r##"<svg viewBox="0 0 1 1"><use xlink:href="#a"/></svg>"##),
    json!({
      "tagName": "svg",
      "attributes": { "viewBox": "0 0 1 1" },
      "children": [{ "tagName": "use", "attributes": { "xlink:href": "#a" } }],
    })
  );
}

/// A document keeps the `html`, `head`, and `body` elements the parser builds, and a fragment
/// gains none.
#[test]
fn a_document_keeps_its_html_element() {
  assert_eq!(
    tree_of("<!doctype html><title>a</title><p>b"),
    json!({
      "tagName": "html",
      "children": [
        { "tagName": "head", "children": [{ "tagName": "title", "children": ["a"] }] },
        { "tagName": "body", "children": [{ "tagName": "p", "children": ["b"] }] },
      ],
    })
  );
  assert_eq!(
    tree_of("<title>a</title><p>b"),
    json!({
      "children": [
        { "tagName": "title", "children": ["a"] },
        { "tagName": "p", "children": ["b"] },
      ],
    })
  );
}

/// `{ children }` alone is a fragment: its children take its place, and text on either side of it
/// joins its text, as it does across the items of a list.
#[test]
fn reads_a_fragment_as_its_children() {
  let markup = |tree| element(tree).node.to_html();

  assert_eq!(
    markup(json!({ "children": [{ "tagName": "p", "children": "a" }, "b"] })),
    markup(json!([{ "tagName": "p", "children": "a" }, "b"]))
  );
  assert_eq!(
    markup(
      json!({ "tagName": "div", "children": ["a", { "children": ["b", { "children": "c" }] }] })
    ),
    markup(json!({ "tagName": "div", "children": "abc" }))
  );
  assert_eq!(markup(json!({ "children": [] })), markup(json!([])));
}

/// A name the tokenizer keeps but an element tree refuses fails instead of changing the tree.
#[test]
fn refuses_markup_with_names_an_element_tree_cannot_hold() {
  for markup in [r#"<div a"b="1"></div>"#, "<p<q>x</p<q>"] {
    let error = ElementTree::from_html(markup, FromHtmlOptions::default());

    assert!(
      matches!(error, Err(HtmlError::UnrepresentableName(_))),
      "{markup}"
    );
  }
}

/// Markup nested past the limit fails as building it fails, before it is written.
#[test]
fn refuses_markup_deeper_than_the_limit() {
  let options = FromHtmlOptions::builder().max_depth(3).build();

  assert!(matches!(
    ElementTree::from_html(
      "<div><div><div><div></div></div></div></div>",
      options.clone()
    ),
    Err(HtmlError::MaxDepthExceeded(3))
  ));
  assert!(ElementTree::from_html("<div><div><div>a</div></div></div>", options).is_ok());
  assert!(matches!(
    ElementTree::from_html(&"<div>".repeat(100_000), FromHtmlOptions::default()),
    Err(HtmlError::MaxDepthExceeded(_))
  ));
}
