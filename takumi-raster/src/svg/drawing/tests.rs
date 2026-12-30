use std::sync::Arc;

use crate::{int_rect::IntRect, pixmap::Pixmap};
use takumi_core::{
  geometry::{PathCommand, Point, Rect},
  style::Affine,
};

use super::{LayerRoom, PixelBudget, SvgPixmapRasterizer, Target};
use takumi_core::{
  Fonts,
  content_key::ContentKey,
  context::{BoxStyle, RenderResources},
  geometry::Size,
  resources::{
    cache::Cache,
    image::{ImageCacheMode, ImageError, ImageSource, SvgOp, SvgRaster, SvgSource, to_data_url},
    image_buffer::ImageBuffer,
  },
  style::{Color, ImageScalingAlgorithm, SizingContext},
  viewport::Viewport,
};

const NS: &str = r#"xmlns="http://www.w3.org/2000/svg""#;
const XLINK: &str = r#"xmlns:xlink="http://www.w3.org/1999/xlink""#;

fn context(current_color: Color) -> BoxStyle {
  BoxStyle::root(
    RenderResources::builder()
      .fonts(Fonts::default().snapshot())
      .build(),
    SizingContext::builder()
      .viewport(Viewport::new((800, 600)))
      .build(),
  )
  .with_color(current_color.into())
}

fn rasterize(svg: &str, size: u32, current_color: Color) -> Arc<ImageBuffer> {
  try_rasterize(svg, size, current_color).unwrap()
}

fn try_rasterize(
  svg: &str,
  size: u32,
  current_color: Color,
) -> Result<Arc<ImageBuffer>, ImageError> {
  let viewport = Size {
    width: size as f32,
    height: size as f32,
  };

  svg.parse::<SvgSource>().unwrap().rasterize_cached(
    SvgRaster::whole(viewport, size, size),
    ImageScalingAlgorithm::Auto,
    &context(current_color),
    &SvgPixmapRasterizer,
  )
}

fn draw(body: &str, size: u32) -> Arc<ImageBuffer> {
  rasterize(
    &format!(r#"<svg {NS} {XLINK} width="{size}" height="{size}">{body}</svg>"#),
    size,
    Color::black(),
  )
}

fn draws_too_much(body: &str, size: u32) -> bool {
  matches!(
    try_rasterize(
      &format!(r#"<svg {NS} width="{size}" height="{size}">{body}</svg>"#),
      size,
      Color::black(),
    ),
    Err(ImageError::TooManyPixels)
  )
}

#[test]
fn nested_layers_hold_a_bounded_number_of_pixels() {
  let nested = |levels: usize| {
    format!(
      "{}{}",
      r#"<g opacity=".9">"#.repeat(levels),
      r#"<rect width="100%" height="100%"/></g>"#.repeat(levels)
    )
  };

  assert!(draws_too_much(&nested(8), 8000));
  assert!(!draws_too_much(&nested(100), 200));
}

#[test]
fn pattern_tiles_draw_a_bounded_number_of_pixels() {
  let source: SvgSource = format!(
    r##"<svg {NS} width="2" height="1">
      <pattern id="p" patternUnits="userSpaceOnUse" width="8" height="8"><path d="M0 0h1v1z"/></pattern>
      <rect width="1" height="1" fill="url(#p)"/>
      <rect x="1" width="1" height="1" fill="url(#p)"/>
    </svg>"##
  )
  .parse()
  .unwrap();
  let picture = source.picture(&context(Color::black()), Size::new(2.0, 1.0));
  let fits = |pixels| {
    super::draw(
      picture.ops(),
      Affine::IDENTITY,
      Pixmap::new(Size::new(2, 1)).unwrap(),
      LayerRoom::new(&PixelBudget::new(pixels), &Cache::for_svg()),
    )
    .is_some()
  };

  let pixels = 2 * 8 * 8;
  assert!(fits(pixels));
  assert!(!fits(pixels - 1));
}

/// A drawing of some size and its color at some pixels.
type Case = (&'static str, u32, &'static [((u32, u32), [u8; 4])]);

#[test]
fn drawings_paint_their_pixels() {
  let cases: &[Case] = &[
    // A fill past the i32 range still covers the target.
    (
      r#"<g opacity="0.5"><path d="M-3e9 -3e9 H3e9 V3e9 H-3e9 Z" fill="red"/></g>"#,
      10,
      &[((5, 5), [128, 0, 0, 128])],
    ),
    // An SVG in an `image` lays out at the image's rectangle, which its viewport units measure, as
    // Blink's `SVGImagePainter::ComputeImageViewportSize` gives it.
    (
      r#"<image width="80" height="40" href="data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg'%3E%3Crect width='50vw' height='50vh' fill='red'/%3E%3C/svg%3E"/>"#,
      100,
      &[
        ((38, 18), [255, 0, 0, 255]),
        ((42, 18), [0, 0, 0, 0]),
        ((38, 22), [0, 0, 0, 0]),
      ],
    ),
    // A non-scaling stroke keeps its width in the host's units under a transform that scales.
    (
      r#"<line x2="10" y1="5" y2="5" stroke="red" stroke-width="2" vector-effect="non-scaling-stroke" transform="scale(5)"/>"#,
      100,
      &[((20, 25), [255, 0, 0, 255]), ((20, 22), [0, 0, 0, 0])],
    ),
    // A non-scaling stroke is as wide on both axes under a transform that scales them apart.
    (
      r#"<line x1="2" x2="2" y2="10" stroke="red" stroke-width="4" vector-effect="non-scaling-stroke" transform="scale(10 1)"/>"#,
      100,
      &[((21, 5), [255, 0, 0, 255]), ((22, 5), [0, 0, 0, 0])],
    ),
    // A transform that scales far down still has an inverse a non-scaling stroke draws through.
    (
      r#"<line x2="100000" y1="10000" y2="10000" stroke="red" stroke-width="4" vector-effect="non-scaling-stroke" transform="scale(0.0003)"/>"#,
      100,
      &[((10, 3), [255, 0, 0, 255])],
    ),
    // A clip and an opacity apply to a group.
    (
      r##"<defs><clipPath id="c"><rect width="4" height="8"/></clipPath></defs>
      <g opacity="0.5"><g opacity="0.5"><rect x="16" width="8" height="8"/></g></g>
      <g clip-path="url(#c)" opacity="0.5"><rect width="8" height="8" fill="#0000ff"/></g>"##,
      8,
      &[((6, 4), [0, 0, 0, 0]), ((2, 4), [0, 0, 128, 128])],
    ),
    // A clip alone applies to a group.
    (
      r##"<defs><clipPath id="c"><rect width="4" height="8"/></clipPath></defs>
      <g clip-path="url(#c)"><rect width="8" height="8" fill="#0000ff"/></g>"##,
      8,
      &[((6, 4), [0, 0, 0, 0]), ((2, 4), [0, 0, 255, 255])],
    ),
    // A clipped blend uses its backdrop.
    (
      r##"<defs><clipPath id="c"><rect width="4" height="8"/></clipPath></defs>
      <rect width="8" height="8" fill="#ff0000"/>
      <g clip-path="url(#c)"><rect width="8" height="8" fill="#0000ff" style="mix-blend-mode:multiply"/></g>"##,
      8,
      &[((2, 4), [0, 0, 0, 255]), ((6, 4), [255, 0, 0, 255])],
    ),
    // Isolation applies to a solid group.
    (
      r##"<g style="isolation:isolate"><rect x="2" y="3" width="4" height="2" fill="#0000ff"/></g>"##,
      8,
      &[((1, 4), [0, 0, 0, 0]), ((3, 4), [0, 0, 255, 255])],
    ),
    // A luminance mask cuts by brightness.
    (
      r##"<defs><mask id="m"><rect width="4" height="8" fill="#fff"/><rect x="4" width="4" height="8" fill="#000"/></mask></defs>
      <rect width="8" height="8" fill="#ff0000" mask="url(#m)"/>"##,
      8,
      &[((2, 4), [255, 0, 0, 255]), ((6, 4), [0, 0, 0, 0])],
    ),
    // A pattern fill tiles its content.
    (
      r##"<defs><pattern id="p" width="4" height="4" patternUnits="userSpaceOnUse"><rect width="2" height="4" fill="#00ff00"/></pattern></defs>
      <rect width="8" height="8" fill="url(#p)"/>"##,
      8,
      &[
        ((1, 1), [0, 255, 0, 255]),
        ((3, 1), [0, 0, 0, 0]),
        ((5, 1), [0, 255, 0, 255]),
      ],
    ),
    // A pattern tile over the raster budget paints nothing.
    (
      r##"<defs><pattern id="p" width="9000" height="9000" patternUnits="userSpaceOnUse"><rect width="9000" height="9000" fill="#00ff00"/></pattern></defs>
      <rect width="8" height="8" fill="url(#p)"/>"##,
      8,
      &[((4, 4), [0, 0, 0, 0])],
    ),
  ];

  for &(body, size, pixels) in cases {
    let image = draw(body, size);

    for &((x, y), color) in pixels {
      assert_eq!(image.pixel(x, y), color, "{body} at {x},{y}");
    }
  }
}

#[test]
fn nested_filter_layer_stays_within_the_root_limit() {
  let source: SvgSource = format!(
      r##"<svg {NS} width="10" height="10"><filter id="f" filterUnits="userSpaceOnUse" x="-1000" y="-1000" width="5000" height="5000"><feOffset/></filter><rect width="10" height="10" filter="url(#f)"/></svg>"##
    )
    .parse()
    .unwrap();
  let picture = source.picture(
    &context(Color::black()),
    Size {
      width: 10.0,
      height: 10.0,
    },
  );
  let Some(SvgOp::PushFilter(filters)) = picture
    .ops()
    .iter()
    .find(|op| matches!(op, SvgOp::PushFilter(_)))
  else {
    panic!("expected a filter op");
  };
  let root = Pixmap::new(Size::new(10, 10)).unwrap();
  let budget = PixelBudget::default();
  let images = Cache::for_svg();
  let root_target = Target::root(root, Affine::IDENTITY, LayerRoom::new(&budget, &images)).unwrap();
  let bounds = root_target.layer_bounds(None, Some(filters)).unwrap();

  assert_eq!(
    bounds,
    IntRect::checked_from_size(-20, -20, 50, 50).unwrap()
  );

  let nested = Target {
    pixmap: Pixmap::new(bounds.size()).unwrap(),
    transform: Affine::translation(20.0, 20.0),
    clip: None,
    limit: root_target.limit.checked_translated(20, 20).unwrap(),
    room: LayerRoom::new(&budget, &images),
  };

  assert_eq!(
    nested.layer_bounds(None, Some(filters)),
    IntRect::checked_from_size(0, 0, 50, 50)
  );
}

#[test]
fn scopes_open_one_inside_the_other_without_a_limit() {
  let source: SvgSource =
    format!(r#"<svg {NS} width="8" height="8"><rect width="8" height="8"/></svg>"#)
      .parse()
      .unwrap();
  let picture = source.picture(
    &context(Color::black()),
    Size {
      width: 8.0,
      height: 8.0,
    },
  );
  let left_half = [(0.0, 0.0), (4.0, 0.0), (4.0, 8.0), (0.0, 8.0)]
    .into_iter()
    .map(|(x, y)| PathCommand::LineTo(Point::new(x, y)))
    .collect::<Vec<_>>();
  let levels = 20_000;
  let mut ops = vec![
    SvgOp::PushClip {
      path: left_half,
      evenodd: false,
      bounds: None,
    };
    levels
  ];

  ops.extend_from_slice(picture.ops());
  ops.extend(vec![SvgOp::Pop; levels]);

  let budget = PixelBudget::default();
  let images = Cache::for_svg();
  let drawn = super::draw(
    &ops,
    Affine::IDENTITY,
    Pixmap::new(Size::new(8, 8)).unwrap(),
    LayerRoom::new(&budget, &images),
  )
  .unwrap();

  assert_eq!(drawn.pixels()[4 * 8 + 1][3], 255);
  assert_eq!(drawn.pixels()[4 * 8 + 6][3], 0);
}

#[test]
fn an_isolation_layer_covers_its_paint_bounds() {
  let pixmap = Pixmap::new(Size::new(100, 100)).unwrap();
  let budget = PixelBudget::default();
  let images = Cache::for_svg();
  let target = Target::root(pixmap, Affine::IDENTITY, LayerRoom::new(&budget, &images)).unwrap();

  assert_eq!(
    target.scope_bounds(Rect {
      left: 20.0,
      top: 30.0,
      right: 30.0,
      bottom: 50.0,
    }),
    IntRect::checked_from_size(18, 28, 14, 24)
  );
}

#[test]
fn a_displacement_map_moves_pixels_by_its_scale_once() {
  // A red map displaces by half the scale, so the square at 10..14 reads from 5 pixels on.
  let image = draw(
    r##"<defs><filter id="d" filterUnits="userSpaceOnUse" x="0" y="0" width="30" height="30">
        <feFlood flood-color="#ff0000" result="map"/>
        <feDisplacementMap in="SourceGraphic" in2="map" scale="10" xChannelSelector="R" yChannelSelector="R"/>
      </filter></defs>
      <rect x="10" y="10" width="4" height="4" fill="#000" filter="url(#d)"/>"##,
    30,
  );

  assert_eq!(image.pixel(7, 7)[3], 255);
  assert_eq!(image.pixel(12, 12)[3], 0);
}

#[test]
fn a_result_nothing_reads_again_is_not_kept() {
  let image = draw(
    r##"<defs><filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="20" height="20">
        <feFlood flood-color="#00ff00" result="unused"/>
        <feOffset in="SourceGraphic" dx="3"/>
      </filter></defs>
      <rect x="2" y="2" width="4" height="4" fill="#000" filter="url(#f)"/>"##,
    20,
  );

  assert_eq!(image.pixel(6, 3)[3], 255);
  assert_eq!(image.pixel(3, 3)[3], 0);
}

#[test]
fn filter_blurs_its_group() {
  let sharp = draw(
    r##"<rect x="2" y="2" width="4" height="4" fill="#000"/>"##,
    8,
  );
  let blurred = draw(
    r##"<defs><filter id="b"><feGaussianBlur stdDeviation="1"/></filter></defs>
      <rect x="2" y="2" width="4" height="4" fill="#000" filter="url(#b)"/>"##,
    8,
  );

  assert_eq!(sharp.pixel(1, 4)[3], 0);
  assert!(blurred.pixel(1, 4)[3] > 0);
  assert!(blurred.pixel(3, 4)[3] < 255);
}

#[test]
fn embedded_bitmap_draws_and_a_pixelated_one_keeps_its_edges() {
  let png = ImageBuffer::from_rgba_bytes(
    [
      255, 0, 0, 255, 0, 0, 255, 255, 0, 0, 255, 255, 255, 0, 0, 255,
    ]
    .to_vec(),
    2,
    2,
  )
  .unwrap()
  .encode_png()
  .unwrap();
  let href = to_data_url("image/png", &png);
  let image = |style: &str| {
    draw(
      &format!(r#"<image xlink:href="{href}" width="8" height="8" style="{style}"/>"#),
      8,
    )
  };
  let pixelated = image("image-rendering:pixelated");

  assert_eq!(image("").pixel(0, 0), [255, 0, 0, 255]);
  assert_eq!(pixelated.pixel(3, 0), [255, 0, 0, 255]);
  assert_eq!(pixelated.pixel(4, 0), [0, 0, 255, 255]);
}

// An `<image>` whose href is a local file path must not be read from disk.
#[test]
fn image_href_local_path_is_not_read() {
  let opaque_red = ImageBuffer::from_rgba_bytes([255, 0, 0, 255].repeat(4 * 4), 4, 4)
    .unwrap()
    .encode_png()
    .unwrap();
  let path =
    std::env::temp_dir().join(format!("takumi_lfi_svg_drawing_{}.png", std::process::id()));

  std::fs::write(&path, &opaque_red).unwrap();

  let image = draw(
    &format!(
      r#"<image xlink:href="{}" width="8" height="8"/>"#,
      path.display()
    ),
    8,
  );

  std::fs::remove_file(&path).ok();

  assert!(
    image.data().iter().all(|&byte| byte == 0),
    "local file was read and composited into the SVG output"
  );
}

#[test]
fn a_spotlight_clamps_its_exponent_as_blink_does() {
  let spot = |exponent: &str| {
    draw(
      &format!(
        r#"<filter id="f" x="0" y="0" width="1" height="1"><feSpecularLighting specularExponent="4"><feSpotLight x="20" y="0" z="30" pointsAtX="20" pointsAtY="40" specularExponent="{exponent}"/></feSpecularLighting></filter><rect width="40" height="40" filter="url(#f)"/>"#
      ),
      40,
    )
  };

  assert_eq!(spot("0.5").data(), spot("1").data());
  assert_eq!(spot("500").data(), spot("128").data());
  assert_ne!(spot("2").data(), spot("1").data());
}

/// `image`, an SVG, rasterized at `width` by `height` for `host`.
fn rasterized_at(
  image: &ImageSource,
  width: u32,
  height: u32,
  host: &BoxStyle,
) -> Result<Arc<ImageBuffer>, ImageError> {
  let ImageSource::Svg(svg) = image else {
    panic!("expected an svg");
  };
  let viewport = Size {
    width: width as f32,
    height: height as f32,
  };

  svg.rasterize_cached(
    SvgRaster::whole(viewport, width, height),
    ImageScalingAlgorithm::Auto,
    host,
    &SvgPixmapRasterizer,
  )
}

/// `image`, an SVG, rasterized at `size` by `size` for `host`.
fn rasterized(
  image: &ImageSource,
  size: u32,
  host: &BoxStyle,
) -> Result<Arc<ImageBuffer>, ImageError> {
  rasterized_at(image, size, size, host)
}

/// A namespace-less root is accepted, so markup without `xmlns` is still detected as SVG.
///
/// `currentColor` resolves against the host color in an `svg` element, as an inline `svg` inherits
/// `color`, and to black in an image, a document isolated from its host. The dependency on it is
/// detected on decoded attribute values, and a `color` the SVG defines itself wins.
#[test]
fn an_svg_takes_the_host_color_only_in_an_svg_element() -> Result<(), ImageError> {
  const RED: [u8; 4] = [255, 0, 0, 255];
  let host = context(Color(RED));

  for (attributes, fill, in_element, in_image) in [
    ("", "#ff0000", RED, RED),
    (NS, "currentColor", RED, [0, 0, 0, 255]),
    (NS, "current&#67;olor", RED, [0, 0, 0, 255]),
    (
      r##"color="#00ff00""##,
      "currentColor",
      [0, 255, 0, 255],
      [0, 255, 0, 255],
    ),
  ] {
    let svg = format!(
      r#"<svg width="4" height="4" {attributes}><rect width="4" height="4" fill="{fill}"/></svg>"#
    );
    let image = ImageSource::from_bytes(svg.as_bytes())?;

    assert_eq!(
      rasterized(&image, 4, &host.for_svg_element())?.pixel(2, 2),
      in_element,
      "{svg}"
    );
    assert_eq!(rasterized(&image, 4, &host)?.pixel(2, 2), in_image, "{svg}");
  }

  Ok(())
}

// Two hosts of different colors drawing one source through one cache each get their own color.
#[test]
fn a_cached_raster_keeps_each_host_color() -> Result<(), ImageError> {
  let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4" color="currentColor"><rect width="4" height="4" fill="currentColor"/></svg>"#;
  let cache = Cache::default();
  let image = cache.decode_image(svg, ImageCacheMode::Auto)?;
  let draw = |color: Color| {
    let host = BoxStyle::root(
      RenderResources::builder()
        .fonts(Fonts::default().snapshot())
        .cache(cache.clone())
        .build(),
      SizingContext::builder()
        .viewport(Viewport::new((4, 4)))
        .build(),
    )
    .with_color(color.into())
    .for_svg_element();

    rasterized(&image, 4, &host)
  };

  draw(Color([255, 0, 0, 255]))?;

  assert_eq!(draw(Color([0, 0, 255, 255]))?.pixel(2, 2), [0, 0, 255, 255]);
  Ok(())
}

#[test]
fn svg_rasterization_rejects_oversized_target() {
  let source: ImageSource = "<svg width=\"1\" height=\"1\"/>"
    .parse::<SvgSource>()
    .unwrap()
    .into();

  let result = rasterized_at(&source, 8193, 8192, &context(Color::black()));

  assert!(matches!(result, Err(ImageError::InvalidPixmapSize)));
}

#[test]
fn a_target_named_twice_by_a_filter_is_drawn_once() {
  // Each level's filter reads the level below through `g` and through `second`, which is `g`
  // itself or `h`, a copy of it that is drawn on its own.
  let graph = |levels: usize, second: &str| {
    let filters: String = (1..=levels)
      .map(|level| {
        let below = level - 1;

        format!(
          r##"<filter id="f{level}"><feImage href="#g{below}" result="a"/><feImage href="#{second}{below}" result="b"/><feMerge><feMergeNode in="a"/><feMergeNode in="b"/></feMerge></filter><rect id="g{level}" width="4" height="4" filter="url(#f{level})"/><rect id="h{level}" width="4" height="4" filter="url(#f{level})"/>"##
        )
      })
      .collect();

    draw(
      &format!(
        r##"<defs><rect id="g0" width="4" height="4" fill="red"/><rect id="h0" width="4" height="4" fill="red"/>{filters}</defs><use href="#g{levels}"/>"##
      ),
      4,
    )
  };

  assert_eq!(graph(3, "g").data(), graph(3, "h").data());
  assert_ne!(graph(3, "g").data()[3], 0);
  // Past the depth that draws anything, so only the time it takes tells the levels apart.
  assert_eq!(graph(24, "g").data(), graph(8, "g").data());
}

#[test]
fn a_shared_target_reads_the_same_in_either_color_space() {
  let graph = |second: &str| {
    draw(
      &format!(
        r##"<defs><rect id="g" width="4" height="4" fill="#c86432"/><rect id="h" width="4" height="4" fill="#c86432"/><filter id="f"><feImage href="#g" result="linear" color-interpolation-filters="linearRGB"/><feImage href="#{second}" result="srgb" color-interpolation-filters="sRGB"/><feComponentTransfer in="linear" result="a" color-interpolation-filters="linearRGB"><feFuncR type="linear" slope=".5"/></feComponentTransfer><feComponentTransfer in="srgb" result="b" color-interpolation-filters="sRGB"><feFuncG type="linear" slope=".5"/></feComponentTransfer><feComposite operator="arithmetic" k2=".5" k3=".5" in="a" in2="b"/></filter></defs><rect width="4" height="4" filter="url(#f)"/>"##
      ),
      4,
    )
  };

  // `h` is a second element like `g`, which is drawn on its own.
  assert_eq!(graph("g").data(), graph("h").data());
  assert_ne!(graph("g").data()[3], 0);
}

#[test]
fn an_unsampled_bitmap_keeps_only_its_validity() {
  let cache = Cache::for_svg();
  let key = ContentKey::exact(1);
  let decode = || ImageBuffer::from_rgba_bytes(vec![0; 256 * 256 * 4], 256, 256);

  assert!(
    cache
      .svg_bitmap(key, None, decode, || Some(()), Some)
      .is_none()
  );
  assert!(cache.stats().memory.current < 256 * 256 * 4);
  assert!(
    cache
      .svg_bitmap(key, None, || panic!("decoded twice"), || Some(()), Some)
      .is_none()
  );
}

#[test]
fn a_second_size_checks_the_area_before_decoding_again() {
  let cache = Cache::for_svg();
  let key = ContentKey::exact(2);
  let budget = PixelBudget::new(4);
  let charge = || budget.spend(4).ok();

  assert!(
    cache
      .svg_bitmap(
        key,
        Some(Size::new(2, 2)),
        || ImageBuffer::from_rgba_bytes(vec![0; 16], 2, 2),
        charge,
        Some
      )
      .is_some()
  );
  assert!(
    cache
      .svg_bitmap(
        key,
        Some(Size::new(1, 1)),
        || panic!("decoded before charging"),
        charge,
        Some
      )
      .is_none()
  );
}
