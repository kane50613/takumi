use std::{collections::HashMap, sync::Arc};

use super::*;
use crate::{
  Fonts, RenderOptions,
  layout::node::Node,
  render,
  resources::image::ImageSource,
  style::{
    BackgroundImages, BackgroundRepeats, BackgroundSizes, Color, ColorInput, FromCssStr,
    ImageScalingAlgorithm, Length::Percentage, Style, StyleDeclaration,
  },
  viewport::Viewport,
};

const BITMAP_URL: &str = "test://bitmap";

#[test]
fn a_failed_background_layer_stops_producing_tiles() {
  use takumi_core::{context::RenderResources, style::SizingContext};

  let context = BoxStyle::root(
    RenderResources::builder()
      .fonts(Fonts::default().snapshot())
      .build(),
    SizingContext::builder()
      .viewport(Viewport::new((1, 1)))
      .build(),
  );
  let size = Size::new(1, 1);
  let color = TileLayer::whole(
    BackgroundTile::Color([255, 0, 0, 255], size),
    Point::ZERO,
    BlendMode::Normal,
  );
  let layers = [Ok(color), Err(crate::Error::InvalidViewport)]
    .into_iter()
    .chain(std::iter::from_fn(|| panic!("tile requested after error")));

  let result = rasterize_layers(
    &PixelBudget::default(),
    layers,
    size,
    &context,
    BorderProperties::default(),
    Affine::IDENTITY,
  );

  assert!(matches!(result, Err(crate::Error::InvalidViewport)));
}

#[test]
fn a_repeated_background_spends_only_the_pixels_it_can_cover() {
  let mut layer = TileLayer::whole(
    BackgroundTile::Color([255; 4], Size::new(3, 2)),
    Point::ZERO,
    BlendMode::Normal,
  );
  let visible = Size::new(5, 4);
  assert_eq!(layer.pixels(visible), 6);
  layer.xs.push(3.0);
  assert_eq!(layer.pixels(visible), 10);
  layer.ys.push(2.0);
  assert_eq!(layer.pixels(visible), 20);
}

#[test]
fn a_device_origin_leaves_room_for_the_tile() {
  let near_the_end = Affine::translation(0.0, 2_147_483_520.0);

  assert_eq!(
    device_pixel(near_the_end, Size::new(1, 100)),
    Some(Point::new(0, 2_147_483_520))
  );
  assert_eq!(device_pixel(near_the_end, Size::new(1, 200)), None);
  assert_eq!(
    device_pixel(Affine::translation(0.0, 2_147_483_648.0), Size::new(1, 1)),
    None
  );
}

#[test]
fn bilinear_rows_match_the_per_pixel_sampler() {
  let (width, height) = (97u32, 61u32);
  let data: Vec<u8> = (0..width * height * 4)
    .map(|index| (index.wrapping_mul(2_654_435_761u32) >> 13) as u8)
    .collect();
  let source = ImageBuffer::from_rgba_bytes(data, width, height).unwrap();
  let source = PixmapRef::try_from(&source).unwrap();

  for (logical_width, logical_height) in [(40, 23), (40, 80), (130, 20), (3, 2)] {
    let view = SampledBitmapView::new(
      source,
      logical_width,
      logical_height,
      ImageScalingAlgorithm::Auto,
    );
    let mut rows = view.bilinear_rows(0, logical_width).unwrap();
    let mut row = vec![[0; 4]; logical_width as usize];

    for y in 0..logical_height {
      rows.fill(y, &mut row);
      for (x, &pixel) in row.iter().enumerate() {
        assert_eq!(
          pixel,
          view.sample(x as u32, y),
          "at {x},{y} drawn {logical_width}x{logical_height}"
        );
      }
    }
  }
}
/// Opaque so the premultiplied round-trip through the canvas is lossless and the rendered bytes
/// can be compared against the source directly.
fn opaque_source(width: u32, height: u32) -> (Vec<u8>, ImageSource) {
  let mut data = Vec::with_capacity((width as usize) * (height as usize) * 4);
  for y in 0..height {
    for x in 0..width {
      data.extend_from_slice(&[
        (x * 7 % 256) as u8,
        (y * 11 % 256) as u8,
        ((x + y) * 13 % 256) as u8,
        u8::MAX,
      ]);
    }
  }

  let source = ImageBuffer::from_rgba_bytes(data.clone(), width, height)
    .map(ImageSource::from)
    .expect("source buffer dimensions");
  (data, source)
}

fn render_background(
  source: ImageSource,
  viewport: (u32, u32),
  algorithm: ImageScalingAlgorithm,
) -> Vec<u8> {
  let fonts = Fonts::default();
  let node = Node::container([]).with_style(
    Style::default()
      .with(StyleDeclaration::width(Percentage(100.0)))
      .with(StyleDeclaration::height(Percentage(100.0)))
      .with(StyleDeclaration::background_image(Some(
        BackgroundImages::from_css_str(&format!("url({BITMAP_URL})")).expect("background url"),
      )))
      .with(StyleDeclaration::background_size(
        BackgroundSizes::from_css_str("100% 100%").expect("background size"),
      ))
      .with(StyleDeclaration::background_repeat(
        BackgroundRepeats::from_css_str("no-repeat").expect("background repeat"),
      ))
      .with(StyleDeclaration::image_rendering(algorithm)),
  );

  let options = RenderOptions::builder()
    .fonts(&fonts)
    .viewport(Viewport::new(viewport))
    .node(node)
    .images(HashMap::from([(Arc::from(BITMAP_URL), source)]))
    .build();

  render(options).expect("render background").into_raw()
}

/// A background drawn at the source's own size is a copy of the source, so every
/// `image-rendering` value has to agree with it and with each other.
#[test]
fn one_to_one_background_copies_the_source_for_every_algorithm() {
  let (expected, source) = opaque_source(64, 48);

  let auto = render_background(source.clone(), (64, 48), ImageScalingAlgorithm::Auto);
  let smooth = render_background(source.clone(), (64, 48), ImageScalingAlgorithm::Smooth);
  let pixelated = render_background(source, (64, 48), ImageScalingAlgorithm::Pixelated);

  assert_eq!(auto, expected);
  assert_eq!(smooth, expected);
  assert_eq!(pixelated, expected);
}

/// A tile on whole pixels and one off them both draw the kept scaled photo the second time.
#[test]
fn a_minified_background_is_scaled_once() {
  let (_, source) = opaque_source(101, 61);
  let fonts = Fonts::default();

  for size in ["40px 20px", "40.5px 20px"] {
    let cache = Cache::default();
    let draw = || {
      let node = Node::container([]).with_style(
        Style::default()
          .with(StyleDeclaration::width(Percentage(100.0)))
          .with(StyleDeclaration::height(Percentage(100.0)))
          .with(StyleDeclaration::background_image(Some(
            BackgroundImages::from_css_str(&format!("url({BITMAP_URL})")).expect("background url"),
          )))
          .with(StyleDeclaration::background_size(
            BackgroundSizes::from_css_str(size).expect("background size"),
          )),
      );
      let options = RenderOptions::builder()
        .fonts(&fonts)
        .viewport(Viewport::new((40, 20)))
        .node(node)
        .images(HashMap::from([(Arc::from(BITMAP_URL), source.clone())]))
        .cache(cache.clone())
        .build();

      render(options).expect("render background").into_raw()
    };
    let first = draw();
    let hits = cache.stats().images.hits;

    assert_eq!(draw(), first);
    assert!(cache.stats().images.hits > hits, "{size}");
  }
}

/// The pixels of a `viewport` box with `css` as its background image.
fn render_gradient(css: &str, viewport: (u32, u32)) -> Vec<[u8; 4]> {
  let fonts = Fonts::default();
  let node = Node::container([]).with_style(
    Style::default()
      .with(StyleDeclaration::width(Percentage(100.0)))
      .with(StyleDeclaration::height(Percentage(100.0)))
      .with(StyleDeclaration::background_image(Some(
        BackgroundImages::from_css_str(css).expect("background gradient"),
      ))),
  );
  let options = RenderOptions::builder()
    .fonts(&fonts)
    .viewport(Viewport::new(viewport))
    .node(node)
    .build();

  render(options)
    .expect("render gradient")
    .into_raw()
    .as_chunks()
    .0
    .to_vec()
}

/// Pixels of Skia's gradient shaders, as Chrome paints these backgrounds.
#[test]
fn css_gradients_paint_as_chrome_does() {
  let cases = [
    (
      "linear-gradient(33deg, red, blue)",
      (37, 23),
      (6, 0),
      [110, 0, 145, 255],
    ),
    (
      "radial-gradient(circle, red, lime 30%, blue)",
      (41, 29),
      (3, 0),
      [0, 45, 210, 255],
    ),
    (
      "linear-gradient(to right, red 37%, blue 37%, lime)",
      (10, 1),
      (3, 0),
      [255, 0, 0, 255],
    ),
    (
      "linear-gradient(to right, red 37%, blue 37%, lime)",
      (10, 1),
      (4, 0),
      [0, 32, 223, 255],
    ),
    (
      "radial-gradient(ellipse 10px 40px at 0 0, red 5px, blue)",
      (12, 12),
      (4, 0),
      [255, 0, 0, 255],
    ),
    (
      "conic-gradient(from 90deg, red, lime, blue)",
      (32, 32),
      (31, 15),
      [0, 3, 252, 255],
    ),
    (
      "linear-gradient(to right in oklch, red, blue)",
      (16, 1),
      (8, 0),
      [179, 0, 202, 255],
    ),
  ];

  let mismatches: Vec<String> = cases
    .into_iter()
    .filter_map(|(css, viewport, (x, y), expected)| {
      let actual = render_gradient(css, viewport)[(y * viewport.0 + x) as usize];

      (actual != expected).then(|| format!("{css} at ({x}, {y}): {actual:?}"))
    })
    .collect();

  assert!(mismatches.is_empty(), "{mismatches:#?}");
}

/// Blink drops a color hint midway between its stops, which leaves the stops' own interpolation.
#[test]
fn a_centered_color_hint_changes_nothing() {
  for space in ["", " in srgb-linear", " in oklch"] {
    assert_eq!(
      render_gradient(
        &format!("linear-gradient(to right{space}, black, 50%, white)"),
        (64, 1)
      ),
      render_gradient(
        &format!("linear-gradient(to right{space}, black, white)"),
        (64, 1)
      ),
      "{space}"
    );
  }
}

/// Pixels of the nine stops Blink's `ReplaceColorHintsWithColorStops` puts in place of a hint.
#[test]
fn an_off_center_color_hint_curves_through_nine_stops() {
  let cases = [
    ("25%", [49, 115, 162, 198, 227, 249]),
    ("75%", [4, 15, 29, 76, 152, 229]),
  ];

  for (hint, expected) in cases {
    let pixels = render_gradient(
      &format!("linear-gradient(to right, black, {hint}, white)"),
      (100, 1),
    );
    let actual = [5, 20, 40, 60, 80, 95].map(|x| pixels[x][0]);

    assert_eq!(actual, expected, "{hint}");
  }
}

/// A gradient tile too large to rasterize whole is still sampled where the box shows it.
#[test]
fn an_opaque_gradient_mask_larger_than_a_raster_keeps_the_box() {
  let fonts = Fonts::default();
  let node = Node::container([]).with_style(
    Style::default()
      .with(StyleDeclaration::width(Percentage(100.0)))
      .with(StyleDeclaration::height(Percentage(100.0)))
      .with(StyleDeclaration::background_color(ColorInput::Value(
        Color::from_rgb(0xff0000).into(),
      )))
      .with(StyleDeclaration::mask_image(Some(
        BackgroundImages::from_css_str("linear-gradient(to right, red, blue)")
          .expect("mask gradient"),
      )))
      .with(StyleDeclaration::mask_size(
        BackgroundSizes::from_css_str("20000.5px 20000px").expect("mask size"),
      )),
  );
  let options = RenderOptions::builder()
    .fonts(&fonts)
    .viewport(Viewport::new((64, 64)))
    .node(node)
    .build();
  let pixels = render(options).expect("render masked box").into_raw();

  assert!(
    pixels
      .as_chunks::<4>()
      .0
      .iter()
      .all(|&pixel| pixel == [255, 0, 0, 255]),
    "{:?}",
    &pixels[..4]
  );
}

/// The fast path must not swallow `image-rendering` for a genuinely scaled background: nearest
/// and the smooth samplers disagree there.
#[test]
fn scaled_background_still_honours_image_rendering() {
  let (_, source) = opaque_source(64, 48);

  let auto = render_background(source.clone(), (32, 24), ImageScalingAlgorithm::Auto);
  let pixelated = render_background(source, (32, 24), ImageScalingAlgorithm::Pixelated);

  assert_ne!(auto, pixelated);
}

#[test]
fn a_blended_background_starts_inside_the_padding() {
  let fonts = Fonts::default();
  let style = Style::default()
    .with(StyleDeclaration::width(Length::Px(8.0)))
    .with(StyleDeclaration::height(Length::Px(4.0)))
    .with(StyleDeclaration::padding_left(Length::Px(2.0)))
    .with(StyleDeclaration::background_clip(
      BackgroundClip::ContentBox,
    ))
    .with(StyleDeclaration::background_blend_mode(
      [BlendMode::Multiply].into(),
    ))
    .with(StyleDeclaration::background_image(Some(
      BackgroundImages::from_css_str("linear-gradient(red,red), linear-gradient(blue,blue)")
        .unwrap(),
    )));
  let node = Node::container([]).with_style(style);
  let options = RenderOptions::builder()
    .fonts(&fonts)
    .viewport(Viewport::new((8, 4)))
    .node(node)
    .build();
  let image = render(options).unwrap();
  let pixels = image.into_raw();
  assert_eq!(pixels.len(), 8 * 4 * 4);
  for row in pixels.as_chunks::<32>().0 {
    assert_eq!(&row[..8], &[0; 8]);
    assert_eq!(&row[8..], [0, 0, 0, 255].repeat(6));
  }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn fractional_bitmap_background_rows_match_individual_samples() {
  let fonts = Fonts::default();
  let image = BackgroundImage::Url(Arc::from(BITMAP_URL));

  // Fractional cover and contain tiles, then repeated tiles and tiles with gaps.
  let cases = [
    ("cover", (11, 8), (40.0, 320.0 / 11.0), (40, 20), (0.0, 0.0)),
    ("contain", (11, 8), (27.5, 20.0), (27, 20), (0.0, 0.0)),
    ("repeat", (11, 8), (14.5, 10.5), (40, 20), (0.0, 0.0)),
    ("row spacing", (11, 8), (14.5, 10.5), (40, 25), (0.0, 2.5)),
    (
      "column spacing",
      (11, 8),
      (14.5, 10.5),
      (40, 25),
      (2.5, 0.0),
    ),
    ("one pixel", (1, 1), (9.5, 9.5), (29, 19), (0.0, 0.0)),
  ];
  for (name, (width, height), tile, dest, spacing) in cases {
    let (_, source) = opaque_source(width, height);
    let viewport = Viewport::new(dest);
    let context = RenderOptions::builder()
      .fonts(&fonts)
      .node(Node::container([]))
      .images(HashMap::from([(Arc::from(BITMAP_URL), source)]))
      .viewport(viewport)
      .build()
      .root_style(viewport);
    let tile = Size::new(tile.0, tile.1);
    let tiling = ImageTiling {
      dest: Rect::from_xywh(0.0, 0.0, dest.0 as f32, dest.1 as f32).unwrap(),
      phase: Point::new(-0.25, -0.25),
      tile,
      image_size: tile,
      spacing: Size::new(spacing.0, spacing.1),
    };
    assert!(!lands_on_pixels(&tiling));
    let placement = Placement {
      left: 0,
      top: 0,
      width: dest.0,
      height: dest.1,
    };
    let rows = rasterize_pattern::<true>(&image, &tiling, placement, &context)
      .unwrap()
      .unwrap();
    let pixels = rasterize_pattern::<false>(&image, &tiling, placement, &context)
      .unwrap()
      .unwrap();
    assert!(pixels.as_ref().pixels().iter().any(|pixel| pixel[3] > 0));
    assert_eq!(rows.as_ref().pixels(), pixels.as_ref().pixels(), "{name}");
  }
}

#[test]
fn huge_gradient_tiles_render_within_visible_area() {
  let fonts = Fonts::default();
  let viewport = Viewport::new((64, 64));

  // Huge repeating gradient tiles (both > MAX_RASTER_PIXELS and sub-budget fractional tiles)
  // in a 64x64 viewport.
  for size in ["20000px 20000px", "5550.5px 5550.5px"] {
    let grad_node = Node::container([]).with_style(
      Style::default()
        .with(StyleDeclaration::width(Length::Px(20_000.0)))
        .with(StyleDeclaration::height(Length::Px(20_000.0)))
        .with(StyleDeclaration::background_image(Some(
          BackgroundImages::from_css_str("linear-gradient(to right, red, blue)").unwrap(),
        )))
        .with(StyleDeclaration::background_size(
          BackgroundSizes::from_css_str(size).unwrap(),
        )),
    );
    let grad_pixels = render(
      RenderOptions::builder()
        .fonts(&fonts)
        .viewport(viewport)
        .node(grad_node)
        .build(),
    )
    .expect("huge gradient tile")
    .into_raw();
    assert_eq!(grad_pixels.len(), 64 * 64 * 4, "{size}");
    assert!(
      grad_pixels[0] > 240 && grad_pixels[2] < 15 && grad_pixels[3] == 255,
      "{size}"
    );
  }
}

#[test]
fn tiny_tile_repeated_a_million_times_matches_pattern() {
  let fonts = Fonts::default();
  // 2x2 checkerboard repeated 500x500 = 250,000 times and 1x1 repeated 1,000,000 times on 1000x1000.
  let one_px =
    ImageSource::from(ImageBuffer::from_rgba_bytes(vec![10, 20, 30, 255], 1, 1).unwrap());
  let node = Node::container([]).with_style(
    Style::default()
      .with(StyleDeclaration::width(Percentage(100.0)))
      .with(StyleDeclaration::height(Percentage(100.0)))
      .with(StyleDeclaration::background_image(Some(
        BackgroundImages::from_css_str("url(test://1px)").unwrap(),
      ))),
  );
  let pixels = render(
    RenderOptions::builder()
      .fonts(&fonts)
      .viewport(Viewport::new((1000, 1000)))
      .node(node)
      .images(HashMap::from([(Arc::from("test://1px"), one_px)]))
      .build(),
  )
  .expect("1x1 repeated 1M times")
  .into_raw();
  assert!(
    pixels
      .as_chunks::<4>()
      .0
      .iter()
      .all(|&p| p == [10, 20, 30, 255])
  );

  let two_px = ImageSource::from(
    ImageBuffer::from_rgba_bytes(
      vec![
        255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255,
      ],
      2,
      2,
    )
    .unwrap(),
  );
  let node = Node::container([]).with_style(
    Style::default()
      .with(StyleDeclaration::width(Percentage(100.0)))
      .with(StyleDeclaration::height(Percentage(100.0)))
      .with(StyleDeclaration::background_image(Some(
        BackgroundImages::from_css_str("url(test://2px)").unwrap(),
      ))),
  );
  let pixels = render(
    RenderOptions::builder()
      .fonts(&fonts)
      .viewport(Viewport::new((1000, 1000)))
      .node(node)
      .images(HashMap::from([(Arc::from("test://2px"), two_px)]))
      .build(),
  )
  .expect("2x2 repeated 250k times")
  .into_raw();
  let expected = [
    [255, 0, 0, 255],
    [0, 255, 0, 255],
    [0, 0, 255, 255],
    [255, 255, 0, 255],
  ];
  let chunks = pixels.as_chunks::<4>().0;
  for y in [0usize, 1, 63, 64, 511, 998, 999] {
    for x in [0usize, 1, 63, 64, 511, 998, 999] {
      assert_eq!(
        chunks[y * 1000 + x],
        expected[(y & 1) * 2 + (x & 1)],
        "{x},{y}"
      );
    }
  }
}

#[cfg(feature = "svg")]
#[test]
fn cropped_svg_background_under_rotated_and_filtered_parent() {
  let fonts = Fonts::default();
  let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><rect width="100" height="100" fill="#204080"/><rect x="10" y="10" width="30" height="30" fill="#e06020"/><rect x="50" y="50" width="40" height="40" fill="#40c060"/></svg>"##;
  let source = ImageSource::from_bytes(svg.as_bytes()).expect("parse svg");

  for (name, extra_parent_decl) in [
    (
      "rotated",
      StyleDeclaration::transform(Some(Transforms::from_css_str("rotate(30deg)").unwrap())),
    ),
    (
      "filtered",
      StyleDeclaration::filter(Filters::from_css_str("blur(2px)").unwrap()),
    ),
  ] {
    // 200x200 SVG tile inside a 64x64 viewport (tile_area = 40,000 > visible_area <= 4,096)
    // must match the same scene with an uncropped bitmap of the exact same SVG.
    let render_with = |img: ImageSource| {
      let child = Node::container([]).with_style(
        Style::default()
          .with(StyleDeclaration::width(Length::Px(200.0)))
          .with(StyleDeclaration::height(Length::Px(200.0)))
          .with(StyleDeclaration::background_image(Some(
            BackgroundImages::from_css_str("url(test://bg)").unwrap(),
          )))
          .with(StyleDeclaration::background_size(
            BackgroundSizes::from_css_str("200px 200px").unwrap(),
          )),
      );
      let parent = Node::container([child]).with_style(
        Style::default()
          .with(StyleDeclaration::width(Length::Px(64.0)))
          .with(StyleDeclaration::height(Length::Px(64.0)))
          .with(extra_parent_decl.clone()),
      );
      render(
        RenderOptions::builder()
          .fonts(&fonts)
          .viewport(Viewport::new((64, 64)))
          .node(parent)
          .images(HashMap::from([(Arc::from("test://bg"), img)]))
          .build(),
      )
      .expect(name)
      .into_raw()
    };

    let full_svg_bitmap = render(
      RenderOptions::builder()
        .fonts(&fonts)
        .viewport(Viewport::new((200, 200)))
        .node(
          Node::container([]).with_style(
            Style::default()
              .with(StyleDeclaration::width(Length::Px(200.0)))
              .with(StyleDeclaration::height(Length::Px(200.0)))
              .with(StyleDeclaration::background_image(Some(
                BackgroundImages::from_css_str("url(test://bg)").unwrap(),
              )))
              .with(StyleDeclaration::background_size(
                BackgroundSizes::from_css_str("200px 200px").unwrap(),
              )),
          ),
        )
        .images(HashMap::from([(Arc::from("test://bg"), source.clone())]))
        .build(),
    )
    .expect("reference full svg")
    .into_raw();
    let reference =
      ImageSource::from(ImageBuffer::from_rgba_bytes(full_svg_bitmap, 200, 200).unwrap());

    let actual = render_with(source.clone());
    let expected = render_with(reference);
    assert_eq!(actual, expected, "{name}");
  }
}

#[cfg(feature = "svg")]
#[test]
fn fractional_svg_tile_seam_stays_opaque() {
  let fonts = Fonts::default();
  let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" preserveAspectRatio="none"><rect width="100" height="100" fill="#ff0000"/></svg>"##;
  let source = ImageSource::from_bytes(svg.as_bytes()).expect("parse svg");
  let node = Node::container([]).with_style(
    Style::default()
      .with(StyleDeclaration::width(Length::Px(64.0)))
      .with(StyleDeclaration::height(Length::Px(64.0)))
      .with(StyleDeclaration::background_image(Some(
        BackgroundImages::from_css_str("url(test://opaque-svg)").unwrap(),
      )))
      .with(StyleDeclaration::background_size(
        BackgroundSizes::from_css_str("100.5px 100px").unwrap(),
      ))
      .with(StyleDeclaration::background_position(
        FromCssStr::from_css_str("-70px 0px").unwrap(),
      )),
  );
  let pixels = render(
    RenderOptions::builder()
      .fonts(&fonts)
      .viewport(Viewport::new((64, 64)))
      .node(node)
      .images(HashMap::from([(Arc::from("test://opaque-svg"), source)]))
      .build(),
  )
  .expect("fractional svg seam")
  .into_raw();

  for (i, px) in pixels.as_chunks::<4>().0.iter().enumerate() {
    assert_eq!(*px, [255, 0, 0, 255], "pixel {i}");
  }
}

#[test]
fn super_tile_does_not_explode_for_tall_narrow_tile() {
  let fonts = Fonts::default();
  let node = Node::container([]).with_style(
    Style::default()
      .with(StyleDeclaration::width(Length::Px(1000.0)))
      .with(StyleDeclaration::height(Length::Px(64.0)))
      .with(StyleDeclaration::background_image(Some(
        BackgroundImages::from_css_str("linear-gradient(red, blue)").unwrap(),
      )))
      .with(StyleDeclaration::background_size(
        BackgroundSizes::from_css_str("1px 20000000px").unwrap(),
      )),
  );
  let pixels = render(
    RenderOptions::builder()
      .fonts(&fonts)
      .viewport(Viewport::new((1000, 64)))
      .node(node)
      .build(),
  )
  .expect("1px x 20,000,000px repeated tile")
  .into_raw();

  assert_eq!(pixels.len(), 1000 * 64 * 4);
  assert!(pixels[0] > 240 && pixels[2] < 15 && pixels[3] == 255);
}

#[test]
fn rounded_blended_background_at_fractional_position_keeps_single_edge_coverage() {
  let fonts = Fonts::default();
  let base_style = || {
    Style::default()
      .with(StyleDeclaration::width(Length::Px(40.0)))
      .with(StyleDeclaration::height(Length::Px(40.0)))
      .with(StyleDeclaration::border_top_left_radius(
        SpacePair::from_single(Length::Px(10.0)),
      ))
      .with(StyleDeclaration::border_top_right_radius(
        SpacePair::from_single(Length::Px(10.0)),
      ))
      .with(StyleDeclaration::border_bottom_left_radius(
        SpacePair::from_single(Length::Px(10.0)),
      ))
      .with(StyleDeclaration::border_bottom_right_radius(
        SpacePair::from_single(Length::Px(10.0)),
      ))
      .with(StyleDeclaration::background_color(ColorInput::Value(
        Color([255, 0, 0, 255]).into(),
      )))
      .with(StyleDeclaration::transform(Some(
        Transforms::from_css_str("translate(10.25px, 10.25px)").unwrap(),
      )))
  };
  let solid = render(
    RenderOptions::builder()
      .fonts(&fonts)
      .viewport(Viewport::new((64, 64)))
      .node(Node::container([]).with_style(base_style()))
      .build(),
  )
  .expect("solid")
  .into_raw();
  let blended = render(
    RenderOptions::builder()
      .fonts(&fonts)
      .viewport(Viewport::new((64, 64)))
      .node(
        Node::container([]).with_style(
          base_style()
            .with(StyleDeclaration::background_image(Some(
              BackgroundImages::from_css_str("linear-gradient(#ff0000, #ff0000)").unwrap(),
            )))
            .with(StyleDeclaration::background_blend_mode(
              FromCssStr::from_css_str("multiply").unwrap(),
            )),
        ),
      )
      .build(),
  )
  .expect("blended")
  .into_raw();

  let idx = (10 * 64 + 30) * 4;
  assert_eq!(
    &blended[idx..idx + 4],
    &solid[idx..idx + 4],
    "straight edge coverage at fractional offset must not be double-applied"
  );
}
