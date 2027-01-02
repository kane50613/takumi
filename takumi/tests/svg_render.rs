//! End-to-end checks for the `takumi-svg` vector backend: render a node tree to
//! SVG, rasterize the emitted SVG with takumi's own SVG renderer, and assert the pixels match what
//! the box model should produce. This catches malformed SVG and gross
//! positioning/color regressions without requiring pixel-exact parity with the
//! raster backend.

use std::fs;

use takumi::prelude::{Length::*, *};
use takumi::{prelude::SvgOptions, render_svg as render};

use crate::test_utils::{generated_path, rasterize_svg, repo_base_path};

const W: u32 = 200;
const H: u32 = 100;

fn context() -> Fonts {
  let mut fonts = Fonts::default();
  let data = fs::read(repo_base_path(
    "assets/fonts/archivo/Archivo-VariableFont_wdth,wght.ttf",
  ))
  .expect("read test font");
  fonts
    .register(FontResource::new(data))
    .expect("load test font");
  fonts
}

fn rasterize(node: Node, fonts: &Fonts) -> Bitmap {
  let svg = render(
    SvgOptions::builder()
      .node(node)
      .viewport(Viewport::new((W, H)))
      .fonts(fonts)
      .build(),
  )
  .expect("render svg");

  rasterize_svg(svg, W, H)
}

/// Straight-alpha RGBA at a pixel.
fn pixel(bitmap: &Bitmap, x: u32, y: u32) -> [u8; 4] {
  bitmap.as_raw().as_chunks::<4>().0[(y * bitmap.width() + x) as usize]
}

#[track_caller]
fn assert_close(actual: [u8; 4], expected: [u8; 4], tol: i32) {
  let ok = actual
    .iter()
    .zip(expected.iter())
    .all(|(a, b)| (*a as i32 - *b as i32).abs() <= tol);
  assert!(ok, "pixel {actual:?} not within {tol} of {expected:?}");
}

/// A viewport-filling container carrying the given style declarations.
fn full_container(
  children: impl Into<Vec<Node>>,
  decls: impl IntoIterator<Item = StyleDeclaration>,
) -> Node {
  let mut style = Style::default()
    .with(StyleDeclaration::display(Display::Flex))
    .with(StyleDeclaration::width(Percentage(100.0)))
    .with(StyleDeclaration::height(Percentage(100.0)));
  for declaration in decls {
    style = style.with(declaration);
  }
  Node::container(children).with_style(style)
}

#[test]
fn solid_background_renders_as_fill() {
  let node = full_container(
    [],
    [StyleDeclaration::background_color(ColorInput::from(Color(
      [255, 0, 0, 255],
    )))],
  );
  let bitmap = rasterize(node, &context());
  assert_close(pixel(&bitmap, W / 2, H / 2), [255, 0, 0, 255], 2);
}

#[test]
fn linear_gradient_endpoints_match_stops() {
  let images = BackgroundImages::from_css_str("linear-gradient(to right, #ff0000, #0000ff)")
    .expect("parse gradient");
  let node = full_container([], [StyleDeclaration::background_image(Some(images))]);
  let bitmap = rasterize(node, &context());
  assert_close(pixel(&bitmap, 1, H / 2), [255, 0, 0, 255], 12);
  assert_close(pixel(&bitmap, W - 2, H / 2), [0, 0, 255, 255], 12);
}

#[test]
fn opacity_group_halves_alpha() {
  let node = full_container(
    [],
    [
      StyleDeclaration::background_color(ColorInput::from(Color([255, 0, 0, 255]))),
      StyleDeclaration::opacity(PercentageNumber(0.5)),
    ],
  );
  let bitmap = rasterize(node, &context());
  let [r, g, b, a] = pixel(&bitmap, W / 2, H / 2);
  assert!((120..=135).contains(&a), "alpha {a} not ~128");
  assert_close([r, g, b, 255], [255, 0, 0, 255], 4);
}

#[test]
fn text_renders_visible_glyphs() {
  let text = Node::text("Hello".to_string()).with_style(
    Style::default()
      .with(StyleDeclaration::color(ColorInput::from(Color([
        0, 0, 0, 255,
      ]))))
      .with(StyleDeclaration::font_size(FontSize::Length(Px(48.0)))),
  );
  let node = full_container(
    [text],
    [StyleDeclaration::background_color(ColorInput::from(Color(
      [255, 255, 255, 255],
    )))],
  );
  let bitmap = rasterize(node, &context());
  let dark = bitmap
    .as_raw()
    .as_chunks::<4>()
    .0
    .iter()
    .filter(|&&[red, _, _, alpha]| alpha > 0 && red < 100)
    .count();
  assert!(dark > 0, "expected dark glyph pixels, found none");
}

#[test]
fn underline_decoration_renders() {
  let text = Node::text("Hello".to_string()).with_style(
    Style::default()
      .with(StyleDeclaration::color(ColorInput::from(Color([
        0, 0, 0, 255,
      ]))))
      .with(StyleDeclaration::font_size(FontSize::Length(Px(48.0))))
      .text_decoration(
        TextDecoration::builder()
          .line(TextDecorationLines::UNDERLINE)
          .color(ColorInput::from(Color([255, 0, 0, 255])))
          .build(),
      ),
  );
  let node = full_container(
    [text],
    [StyleDeclaration::background_color(ColorInput::from(Color(
      [255, 255, 255, 255],
    )))],
  );
  let bitmap = rasterize(node, &context());
  let red = bitmap
    .as_raw()
    .as_chunks::<4>()
    .0
    .iter()
    .filter(|&&[red, green, blue, _]| red > 150 && green < 90 && blue < 90)
    .count();
  assert!(red > 0, "expected red underline pixels, found none");
}

#[test]
fn a_filter_url_to_a_fragment_emits_no_filter() {
  let page = |filter: &str| {
    Node::from_html(
      &format!(
        r#"<div style="width:40px;height:40px;background-color:rgb(10,120,200);{filter}"></div>"#
      ),
      FromHtmlOptions::default(),
    )
    .expect("parses")
  };
  let emit = |node| {
    render(
      SvgOptions::builder()
        .node(node)
        .viewport(Viewport::new((60, 60)))
        .fonts(&context())
        .build(),
    )
    .expect("render svg")
  };

  assert_eq!(emit(page("")), emit(page("filter:url(#missing)")));
}

#[test]
fn a_text_clipped_background_that_paints_nothing_emits_no_mask() {
  let html = r#"<style>div { background-clip: text }</style><div><div><div>text</div></div></div>"#;
  let svg = render(
    SvgOptions::builder()
      .node(Node::from_html(html, FromHtmlOptions::default()).expect("parses"))
      .viewport(Viewport::new((60, 60)))
      .fonts(&context())
      .build(),
  )
  .expect("render svg");

  assert!(!svg.contains("<mask"), "{svg}");
}

/// Twice the mask layers must cost at most twice the bytes.
#[test]
fn mask_composite_grows_linearly_with_layers() {
  let fonts = context();

  for operator in ["intersect", "subtract"] {
    let size = |layers: usize| {
      let images = vec!["linear-gradient(#000, #0000)"; layers].join(", ");
      let html = format!(
        r#"<div style="width: 100px; height: 100px; background: #111; mask-image: {images}; mask-composite: {operator}"></div>"#
      );

      render(
        SvgOptions::builder()
          .node(Node::from_html(&html, FromHtmlOptions::default()).expect("parse masked box"))
          .viewport(Viewport::new((W, H)))
          .fonts(&fonts)
          .build(),
      )
      .expect("render svg")
      .len()
    };

    let (half, full) = (size(12), size(24));

    assert!(full * 4 <= half * 9, "{operator}: {half} then {full} bytes");
  }
}

fn base64_decode(text: &str) -> Vec<u8> {
  let (mut bits, mut count, mut bytes) = (0u32, 0, Vec::new());

  for digit in text.bytes().take_while(|&byte| byte != b'=') {
    let value = match digit {
      b'A'..=b'Z' => digit - b'A',
      b'a'..=b'z' => digit - b'a' + 26,
      b'0'..=b'9' => digit - b'0' + 52,
      b'+' => 62,
      _ => 63,
    };
    bits = (bits << 6) | u32::from(value);
    count += 6;
    if count >= 8 {
      count -= 8;
      bytes.push((bits >> count) as u8);
    }
  }
  bytes
}

/// A filtered inline `<svg>` leaves as a `data:` image, which a browser reads as XML.
#[test]
fn filtered_inline_svg_embeds_as_a_standalone_document() {
  let html = r##"<svg width="160" height="80" viewBox="0 0 160 80" style="display: block"><filter id="soft"><feGaussianBlur stdDeviation="2"/></filter><!-- a -- comment --><rect id="box" x="16" y="16" width="48" height="48" fill="#d9480f" filter="url(#soft)"/><use xlink:href="#box" x="72"/></svg>"##;
  let fonts = context();
  let svg = render(
    SvgOptions::builder()
      .node(Node::from_html(html, FromHtmlOptions::default()).expect("parse html"))
      .viewport(Viewport::new((160, 80)))
      .fonts(&fonts)
      .build(),
  )
  .expect("render svg");

  fs::write(generated_path("svg_export_filtered_inline_svg.svg"), &svg).expect("write golden");

  let (_, data) = svg
    .split_once("data:image/svg+xml;base64,")
    .expect("an embedded svg");
  let embedded = String::from_utf8(base64_decode(
    &data[..data.find('"').expect("closing quote")],
  ))
  .expect("utf-8 markup");

  assert!(embedded.starts_with("<svg "));
  assert!(embedded.contains(r#" xmlns="http://www.w3.org/2000/svg""#));
  assert!(embedded.contains(r#" xmlns:xlink="http://www.w3.org/1999/xlink""#));
}

/// `cc::ImageAnimationController` shows a frame until its duration has passed, then the next one.
#[test]
fn animated_image_uses_the_frame_at_the_svg_time() {
  let mut gif = b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff".to_vec();
  // One black pixel for 100 ms, then a white one for 100 ms.
  for pixel in [0x44, 0x4c] {
    gif.extend_from_slice(b"\x21\xf9\x04\0\x0a\0\0\0\x2c\0\0\0\0\x01\0\x01\0\0\x02\x02");
    gif.extend_from_slice(&[pixel, 1, 0]);
  }
  gif.push(0x3b);
  let fonts = Fonts::default();
  let image = ImageSource::from_bytes(&gif).expect("two valid frames");
  let draw = |node: Node, time_ms: u64| {
    render(
      SvgOptions::builder()
        .node(node)
        .images([("a.gif".into(), image.clone())].into())
        .viewport(Viewport::new((1, 1)))
        .time_ms(time_ms)
        .fonts(&fonts)
        .build(),
    )
    .expect("render svg")
  };

  for node in [Node::image("a.gif"), Node::image(gif)] {
    for (time_ms, color) in [(99, 0), (100, 255)] {
      let svg = draw(node.clone(), time_ms);

      assert_eq!(
        pixel(&rasterize_svg(svg, 1, 1), 0, 0),
        [color, color, color, 255]
      );
    }
  }
  fs::write(
    generated_path("svg_export_animation.svg"),
    draw(Node::image("a.gif"), 100),
  )
  .expect("write golden");
}

#[cfg(feature = "timeline")]
#[test]
fn animated_image_in_timed_scenes_uses_local_clock_and_distinct_frames() {
  let mut gif = b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff".to_vec();
  // One black pixel for 100 ms, then a white one for 100 ms.
  for pixel in [0x44, 0x4c] {
    gif.extend_from_slice(b"\x21\xf9\x04\0\x0a\0\0\0\x2c\0\0\0\0\x01\0\x01\0\0\x02\x02");
    gif.extend_from_slice(&[pixel, 1, 0]);
  }
  gif.push(0x3b);

  let fonts = Fonts::default();
  let image = ImageSource::from_bytes(&gif).expect("two valid frames");
  let html = r#"<div style="display:flex;width:2px;height:1px">
    <div data-start="0" data-duration="300ms" style="width:1px;height:1px"><img src="a.gif" style="width:1px;height:1px" /></div>
    <div data-start="100ms" data-duration="300ms" style="width:1px;height:1px"><img src="a.gif" style="width:1px;height:1px" /></div>
  </div>"#;
  let root = Node::from_html(html, FromHtmlOptions::default()).expect("parse html");

  // At document t=150ms, scene 1 is at local 150ms (white) and scene 2 is at local 50ms (black).
  let svg = render(
    SvgOptions::builder()
      .node(root)
      .images([("a.gif".into(), image)].into())
      .viewport(Viewport::new((2, 1)))
      .time_ms(150)
      .fonts(&fonts)
      .build(),
  )
  .expect("render svg");
  let bitmap = rasterize_svg(svg, 2, 1);

  assert_eq!(pixel(&bitmap, 0, 0), [255, 255, 255, 255]);
  assert_eq!(pixel(&bitmap, 1, 0), [0, 0, 0, 255]);
}

#[test]
fn an_image_of_raw_pixels_is_drawn() {
  let fonts = Fonts::default();
  let red = RgbaImage::new(vec![255, 0, 0, 255], 1, 1, false).expect("one pixel");
  let svg = render(
    SvgOptions::builder()
      .node(Node::image(ImageData {
        src: ImageSourceInput::Rgba(red),
        width: None,
        height: None,
      }))
      .viewport(Viewport::new((1, 1)))
      .fonts(&fonts)
      .build(),
  )
  .expect("render svg");

  assert_eq!(pixel(&rasterize_svg(svg, 1, 1), 0, 0), [255, 0, 0, 255]);
}
