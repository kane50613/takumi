//! An inline `<svg>` in HTML styled by the page, as Blink styles the SVG elements of an HTML
//! document.

use serde_json::json;
use takumi::{
  prelude::{FromHtml, FromHtmlOptions, Node, RenderOptions, StyleSheet, Viewport},
  render,
};

use crate::test_utils::CONTEXT;

/// The straight-alpha pixel at the center of a 10×10 render of `html` under `css`.
fn center(html: &str, css: &str) -> [u8; 4] {
  let node = Node::from_html(html, FromHtmlOptions::default()).unwrap();
  let bitmap = render(
    RenderOptions::builder()
      .viewport(Viewport::new((10, 10)))
      .node(node)
      .fonts(&CONTEXT)
      .stylesheet(StyleSheet::parse(css).unwrap().into())
      .build(),
  )
  .unwrap();
  let offset = (5 * bitmap.width() as usize + 5) * 4;

  bitmap.as_raw()[offset..offset + 4].try_into().unwrap()
}

const RECT: &str =
  r#"<svg width="10" height="10" style="display:block"><rect width="10" height="10"/></svg>"#;

#[test]
fn page_rules_style_the_elements_of_an_inline_svg() {
  assert_eq!(
    center(RECT, "rect { fill: rgb(0, 128, 0) }"),
    [0, 128, 0, 255]
  );
}

#[test]
fn an_inline_svg_inherits_the_style_of_its_box() {
  let html = format!(r#"<div style="fill: rgb(0, 0, 255)">{RECT}</div>"#);

  assert_eq!(center(&html, ""), [0, 0, 255, 255]);
}

#[test]
fn the_svg_style_element_wins_over_the_page_at_equal_specificity() {
  let html = r#"<svg width="10" height="10" style="display:block"><style>rect { fill: rgb(0, 255, 0) }</style><rect width="10" height="10"/></svg>"#;

  assert_eq!(
    center(html, "rect { fill: rgb(255, 0, 0) }"),
    [0, 255, 0, 255]
  );
}

/// Blink's `Element::ComputeInheritedLanguage` keeps an ancestor's `lang` text, which `:lang()`
/// matches as written, so a malformed one matches nothing.
#[test]
fn lang_matches_an_ancestors_lang_as_written() {
  let css = "rect { fill: rgb(0, 0, 255) } rect:lang(en) { fill: rgb(255, 0, 0) }";

  assert_eq!(
    center(&format!(r#"<div lang="en-US">{RECT}</div>"#), css),
    [255, 0, 0, 255]
  );
  assert_eq!(
    center(&format!(r#"<div lang="en_US">{RECT}</div>"#), css),
    [0, 0, 255, 255]
  );
}

#[test]
fn the_root_opacity_applies_once() {
  let html = format!(r#"<div style="background: white">{RECT}</div>"#);

  // Skia's 8-bit pipeline scales by `from_float(0.5)`, 128, so white keeps 255 * 127 / 255.
  assert_eq!(center(&html, "svg { opacity: 0.5 }"), [127, 127, 127, 255]);
}

/// The columns of a 120×40 render of `html` that hold ink.
fn inked_columns(html: &str) -> Vec<usize> {
  let node = Node::from_html(html, FromHtmlOptions::default()).unwrap();
  let bitmap = render(
    RenderOptions::builder()
      .viewport(Viewport::new((120, 40)))
      .node(node)
      .fonts(&CONTEXT)
      .build(),
  )
  .unwrap();
  let pixels = bitmap.as_raw();

  (0..120)
    .filter(|x| (0..40).any(|y| pixels[(y * 120 + x) * 4 + 3] > 0))
    .collect()
}

/// The inked pixels of a 20×10 render of `node`.
fn inked_pixels(node: Node) -> usize {
  let bitmap = render(
    RenderOptions::builder()
      .viewport(Viewport::new((20, 10)))
      .node(node)
      .fonts(&CONTEXT)
      .build(),
  )
  .unwrap();

  bitmap
    .as_raw()
    .as_chunks::<4>()
    .0
    .iter()
    .filter(|pixel| pixel[3] > 0)
    .count()
}

/// An `<svg>` with `width` and `height` attributes filling a 20×10 flex box with ink as its
/// markup does and as `fromJsx` hands it over: the markup as an image's source, a number of
/// pixels as the image's size, and the attributes beside it.
fn sized_svgs(width: &str, height: &str) -> (Node, Node) {
  let markup = format!(
    r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 20 10" preserveAspectRatio="none"><rect width="20" height="10"/></svg>"#
  );
  let html = Node::from_html(
    &format!(r#"<div style="display:flex; width:20px; height:10px">{markup}</div>"#),
    FromHtmlOptions::default(),
  )
  .unwrap();
  let pixels = |value: &str| value.parse::<f32>().ok();
  let jsx = serde_json::from_value(json!({
    "type": "container",
    "style": { "display": "flex", "width": "20px", "height": "10px" },
    "children": [{
      "type": "image",
      "tagName": "svg",
      "src": markup,
      "width": pixels(width),
      "height": pixels(height),
      "attributes": { "width": width, "height": height },
    }],
  }))
  .unwrap();

  (html, jsx)
}

/// An outermost `<svg>`'s `width` and `height` style it as CSS lengths, a percentage resolving
/// against its containing block, as Blink's `SVGSVGElement::CollectStyleForPresentationAttribute`.
#[test]
fn an_svg_size_attribute_in_other_units_than_pixels_styles_its_box() {
  for (width, height, inked) in [
    ("20", "10", 200),
    ("50%", "10", 100),
    ("20", "50%", 100),
    ("50%", "50%", 50),
    ("0.5em", "10", 80),
  ] {
    let (html, jsx) = sized_svgs(width, height);

    assert_eq!(inked_pixels(html), inked, "HTML {width} × {height}");
    assert_eq!(inked_pixels(jsx), inked, "JSX {width} × {height}");
  }
}

/// A `tspan` opens the bidi controls its `unicode-bidi` and `direction` call for, as an inline
/// box does in Blink, so an override reverses its characters. Shaping right to left places a
/// glyph up to a pixel apart.
#[test]
fn a_tspan_override_reorders_its_characters() {
  let text = |body: &str| {
    inked_columns(&format!(
      r#"<svg width="120" height="40" style="display:block"><text x="10" y="30" font-size="24">{body}</text></svg>"#
    ))
  };
  let overridden =
    text(r#"a<tspan style="unicode-bidi: bidi-override; direction: rtl">bc</tspan>"#);
  let reversed = text("a<tspan>cb</tspan>");
  let apart = overridden
    .iter()
    .filter(|column| !reversed.contains(column))
    .chain(
      reversed
        .iter()
        .filter(|column| !overridden.contains(column)),
    )
    .count();

  assert_ne!(overridden, text("a<tspan>bc</tspan>"));
  assert!(apart <= 2, "{overridden:?} {reversed:?}");
}

/// The straight-alpha pixels of a `width` by `height` CSS pixel render of `html` at
/// `device_pixel_ratio`, row by row.
fn render_at(html: &str, width: u32, height: u32, device_pixel_ratio: u32) -> Vec<[u8; 4]> {
  let node = Node::from_html(html, FromHtmlOptions::default()).unwrap();
  let bitmap = render(
    RenderOptions::builder()
      .viewport(
        Viewport::new((width * device_pixel_ratio, height * device_pixel_ratio))
          .with_device_pixel_ratio(device_pixel_ratio as f32),
      )
      .node(node)
      .fonts(&CONTEXT)
      .build(),
  )
  .unwrap();

  bitmap.as_raw().as_chunks::<4>().0.to_vec()
}

/// User units are CSS pixels whatever the device pixel ratio, as Blink's `LayoutSVGRoot` fits the
/// `viewBox` to the unzoomed content box and then scales by the zoom.
#[test]
fn an_inline_svg_scales_with_the_device_pixel_ratio() {
  let html = r#"<div style="display:flex">
    <svg width="20" height="10" viewBox="0 0 10 5" style="display:block"><rect x="1" y="1" width="8" height="3" fill="rgb(0, 128, 0)"/></svg>
    <svg width="20" height="10" style="display:block; font-size: 4px"><rect x="2" y="2" width="1em" height="1em" fill="rgb(0, 0, 255)" stroke="rgb(255, 0, 0)" stroke-width="2"/></svg>
    <svg width="20" height="10" viewBox="0 0 10 5" style="display:block"><rect x="2" y="1" width="6" height="3" fill="none" stroke="rgb(0, 128, 0)" stroke-width="2" vector-effect="non-scaling-stroke"/></svg>
    <svg width="20" height="10" viewBox="0 0 10 5" style="display:block"><marker id="m" markerWidth="1" markerHeight="1" viewBox="0 0 1 1"><rect width="1" height="1" fill="rgb(0, 0, 255)"/></marker><path d="M2 2H8" stroke="rgb(255, 0, 0)" stroke-width="2" vector-effect="non-scaling-stroke" marker-start="url(#m)"/></svg>
  </div>"#;
  let once = render_at(html, 80, 10, 1);
  let twice = render_at(html, 80, 10, 2);

  for y in 0..10 {
    for x in 0..80 {
      assert_eq!(twice[(2 * y * 160) + 2 * x], once[y * 80 + x], "({x}, {y})");
    }
  }
}

/// Chrome sizes and places an inner `svg` by its attributes, whatever the page's CSS says.
#[test]
fn page_css_leaves_an_inner_svg_at_its_attributes() {
  let html = r#"<svg width="10" height="10" style="display:block"><svg width="4" height="4" style="width:10px;height:10px"><rect width="10" height="10"/></svg></svg>"#;

  assert_eq!(
    center(
      html,
      "svg { width: 10px; height: 10px; x: 5px; y: 5px } rect { fill: red }"
    ),
    [0, 0, 0, 0]
  );
}
