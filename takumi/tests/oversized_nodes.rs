use takumi::{prelude::*, render};

use crate::test_utils::CONTEXT;

/// Renders into a 200x200 viewport, so the declared style is the only thing
/// pushing buffer sizes past `u32`.
fn opaque_pixels(image: &Bitmap) -> usize {
  image
    .as_raw()
    .as_chunks::<4>()
    .0
    .iter()
    .filter(|p| p[3] != 0)
    .count()
}

fn render_with_css(css: &str) -> Result<Bitmap> {
  render(
    RenderOptions::builder()
      .viewport(Viewport::new((200, 200)))
      .node(Node::container([]).with_class_name("box"))
      .stylesheet(StyleSheet::parse_loosy(css).into())
      .fonts(&CONTEXT)
      .build(),
  )
}

#[test]
fn an_inset_shadow_on_an_oversized_node_renders() {
  assert!(
    render_with_css(".box { width: 100000px; height: 100000px; box-shadow: inset 0 0 4px black; }")
      .is_ok()
  );
}

/// An inset far outside the box clips nothing, so the paint has to match the
/// same node without a `clip-path`.
#[test]
fn an_oversized_clip_path_clips_nothing() {
  let clipped = render_with_css(
    ".box { width: 50px; height: 50px; background: red; clip-path: inset(-200000px); }",
  )
  .unwrap();
  let plain = render_with_css(".box { width: 50px; height: 50px; background: red; }").unwrap();

  assert_eq!(opaque_pixels(&clipped), opaque_pixels(&plain));
  assert_eq!(clipped.as_raw(), plain.as_raw());
}

/// Nested isolation groups give the inner subcanvas a non-zero viewport
/// origin, so the clip mask clamp must respect that origin, not `0..size`.
#[test]
fn a_clip_path_inside_nested_isolation_groups_still_paints() {
  let css = ".outer { display: flex; opacity: 0.9; overflow: hidden; width: 160px; height: 160px; margin: 20px; } \
     .inner { display: flex; opacity: 0.9; overflow: hidden; width: 50px; height: 50px; margin-left: 80px; margin-top: 80px; } \
     .box { width: 50px; height: 50px; background: red; clip-path: inset(0); }";
  let image = render(
    RenderOptions::builder()
      .viewport(Viewport::new((200, 200)))
      .node(
        Node::container([
          Node::container([Node::container([]).with_class_name("box")]).with_class_name("inner"),
        ])
        .with_class_name("outer"),
      )
      .stylesheet(StyleSheet::parse_loosy(css).into())
      .fonts(&CONTEXT)
      .build(),
  )
  .unwrap();

  assert_eq!(opaque_pixels(&image), 2500);
}

/// A mask too large to rasterize has to hide the node, not paint it unmasked.
#[test]
fn an_oversized_mask_hides_the_node() {
  let image = render_with_css(
    ".box { width: 16385px; height: 16384px; background: red; mask-image: linear-gradient(transparent, transparent); }",
  )
  .unwrap();

  assert_eq!(opaque_pixels(&image), 0);
}

/// A repeated tile on a box far larger than the viewport, under a half-pixel shift that keeps its
/// copies from blitting, still paints every pixel the viewport shows.
#[test]
fn a_shifted_tile_on_an_oversized_node_paints_the_viewport() {
  let image = render_with_css(
    ".box { width: 20000px; height: 14000px; transform: translateX(0.5px); \
     background: linear-gradient(red, blue) 0 0 / 512px 512px; }",
  )
  .unwrap();

  assert_eq!(opaque_pixels(&image), 200 * 200);
}

/// An image covering its box is cut to the part in view, however large the box is.
#[test]
fn a_cut_tile_on_an_oversized_node_paints_the_viewport() {
  let image = render_with_css(
    ".box { width: 1000000px; height: 4000000px; background-size: cover; background-image: url(data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAIAAAABCAIAAAB7QOjdAAAADUlEQVR4nGP4z8AARAAI/gH/xp559wAAAABJRU5ErkJggg==); }",
  )
  .unwrap();

  assert_eq!(opaque_pixels(&image), 200 * 200);
}

/// A box reaching past where floats hold every whole pixel still paints the edge of the viewport.
#[test]
fn a_cut_tile_far_along_an_oversized_node_reaches_the_viewport_edge() {
  for (left, size) in [(16_777_216, "512px"), (16_777_220, "100000000px")] {
    let image = render(
      RenderOptions::builder()
        .viewport(Viewport::new((201, 200)))
        .node(Node::container([]).with_class_name("box"))
        .stylesheet(
          StyleSheet::parse_loosy(&format!(
            ".box {{ width: {}px; height: 300px; transform: translateX(-{left}px); \
             background: linear-gradient(red, red) 0 0 / {size} 512px; }}",
            left + 204
          ))
          .into(),
        )
        .fonts(&CONTEXT)
        .build(),
    )
    .unwrap();

    assert_eq!(opaque_pixels(&image), 201 * 200, "at {left}");
  }
}

/// A slant too small to see on one tile still moves a tile far along the box by part of a pixel.
#[test]
fn a_tile_far_along_a_slanted_oversized_node_keeps_its_fractional_edge() {
  let image = render(
    RenderOptions::builder()
      .viewport(Viewport::new((201, 200)))
      .node(Node::container([]).with_class_name("box"))
      .stylesheet(
        StyleSheet::parse_loosy(
          ".box { width: 33554124px; height: 300px; transform-origin: 0 0; \
           transform: matrix(1, 0.000000009, 0, 1, -33553920, 0); \
           background: linear-gradient(red, red) 0 0 / 512px 512px; }",
        )
        .into(),
      )
      .fonts(&CONTEXT)
      .build(),
  )
  .unwrap();
  let alpha = |x: usize, y: usize| image.as_raw()[(y * 201 + x) * 4 + 3];

  assert!((150..200).contains(&alpha(100, 0)), "{}", alpha(100, 0));
  assert_eq!(alpha(100, 1), 255);
}
