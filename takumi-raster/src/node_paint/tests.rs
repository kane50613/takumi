use takumi_core::{
  Cache,
  geometry::{CoverageMask, PathCommand, Placement, Point, Rect, Size},
  layout::border::BorderProperties,
  painter::{BoxBorderPainter, FillShape, PaintDevice, StrokeStyle},
  path::Stroke,
  style::{AbsoluteColor, Affine, BorderStyle, Color, ImageScalingAlgorithm, Sides, SpacePair},
};

use super::{CanvasClip, CanvasDevice, MaskRegion};
use crate::{Bitmap, BlurType, Canvas, GlyphViewport, style::LineCap, union_alpha_masks};

fn paint_border(border: BorderProperties, side: u32) -> Bitmap {
  let mut canvas = Canvas::new(Size::new(side, side));
  let mut device = CanvasDevice::new(&mut canvas, ImageScalingAlgorithm::Auto);
  let size = Size::new(side as f32, side as f32);
  BoxBorderPainter::new(&border, size).paint(Point::ZERO, &mut device);
  canvas.into_inner().expect("read border pixels")
}

fn test_border(style: BorderStyle, width: f32) -> BorderProperties {
  BorderProperties {
    width: Rect {
      top: width,
      right: width,
      bottom: width,
      left: width,
    },
    color: Sides([AbsoluteColor::from(Color([255, 0, 0, 255])); 4]).into(),
    radius: Sides([SpacePair::from_single(0.0); 4]),
    style: Rect {
      top: style,
      right: style,
      bottom: style,
      left: style,
    },
    image_rendering: ImageScalingAlgorithm::Auto,
    collapsed: false,
    shape: Sides::default(),
  }
}

#[test]
fn an_aliased_clip_keeps_the_pixels_whose_centres_it_covers() {
  let mut canvas = Canvas::new(Size {
    width: 4,
    height: 1,
  });
  let mut device = CanvasDevice::new(&mut canvas, ImageScalingAlgorithm::Auto);

  device.push_aliased_clip(
    &FillShape::Rect(Size::new(1.0, 1.0)),
    Affine::translation(0.5, 0.0),
  );
  device.fill_shape(
    &FillShape::Rect(Size::new(4.0, 1.0)),
    Color::black(),
    Affine::IDENTITY,
  );
  device.pop_clip();

  let image = canvas
    .into_inner()
    .unwrap_or_else(|error| unreachable!("test canvas should be readable: {error}"));
  let alpha: Vec<u8> = (0..4).map(|x| image.get_pixel(x, 0)[3]).collect();

  assert_eq!(alpha, [0, 255, 0, 0]);
}

#[test]
fn solid_border_draws_continuous_edge() {
  let image = paint_border(test_border(BorderStyle::Solid, 4.0), 48);
  assert!((8..40).all(|x| image.get_pixel(x, 2)[3] > 0));
}

#[test]
fn a_fractional_rounded_rect_covers_its_last_partial_pixel() {
  let mut canvas = Canvas::new(Size {
    width: 16,
    height: 16,
  });
  let mut device = CanvasDevice::new(&mut canvas, ImageScalingAlgorithm::Auto);

  device.fill_shape(
    &FillShape::RoundedRect {
      border: BorderProperties::default(),
      size: Size {
        width: 10.5,
        height: 10.0,
      },
      offset: Point { x: 1.0, y: 1.0 },
    },
    Color([0, 0, 0, 255]),
    Affine::IDENTITY,
  );

  let image = canvas
    .into_inner()
    .unwrap_or_else(|error| unreachable!("test canvas should be readable: {error}"));
  let alpha = image.get_pixel(11, 5)[3];

  assert!((96..=160).contains(&alpha), "{alpha}");
}

#[test]
fn hidden_border_does_not_draw() {
  let image = paint_border(test_border(BorderStyle::Hidden, 4.0), 24);
  assert!(image.pixels().iter().all(|pixel| pixel[3] == 0));
}

#[test]
fn patterned_borders_leave_gaps() {
  for style in [BorderStyle::Dashed, BorderStyle::Dotted] {
    let image = paint_border(test_border(style, 4.0), 48);
    assert!((0..48).any(|x| image.get_pixel(x, 2)[3] > 0), "{style:?}");
    assert!((8..40).any(|x| image.get_pixel(x, 2)[3] == 0), "{style:?}");
  }
}

#[test]
fn thin_dotted_border_draws_square_dots() {
  let stroke = StrokeStyle::border(
    Color::black(),
    2.0,
    BorderStyle::Dotted.dash_pattern(2.0, 48.0, false),
  );
  let stroke = Stroke::from(&stroke);
  let Some(dash_pattern) = stroke.dash else {
    unreachable!("thin dotted stroke should produce a dash pattern");
  };

  assert_eq!(stroke.line_cap, LineCap::Butt);
  assert_eq!(dash_pattern.intervals(), [2.0, 2.0]);
}

#[test]
fn dashed_border_top_only_draws_pattern() {
  let mut border = test_border(BorderStyle::Dashed, 0.0);
  border.width.top = 4.0;
  let image = paint_border(border, 48);
  assert!((8..40).any(|x| image.get_pixel(x, 2)[3] > 0));
  assert!((8..40).any(|x| image.get_pixel(x, 2)[3] == 0));
  for (x, y) in [(24, 45), (2, 24), (45, 24)] {
    assert_eq!(image.get_pixel(x, y)[3], 0, "unexpected ink at ({x}, {y})");
  }
}

#[test]
fn dotted_border_left_only_draws_pattern() {
  let mut border = test_border(BorderStyle::Dotted, 0.0);
  border.width.left = 4.0;
  let image = paint_border(border, 48);
  assert!((8..40).any(|y| image.get_pixel(2, y)[3] > 0));
  assert!((8..40).any(|y| image.get_pixel(2, y)[3] == 0));
  for (x, y) in [(24, 2), (45, 24), (24, 45)] {
    assert_eq!(image.get_pixel(x, y)[3], 0, "unexpected ink at ({x}, {y})");
  }
}

#[test]
fn hidden_top_with_positive_width_leaves_the_right_border_visible() {
  for (style, width) in [(BorderStyle::Solid, 4), (BorderStyle::Double, 6)] {
    let mut border = test_border(style, width as f32);
    border.style.top = BorderStyle::Hidden;
    let image = paint_border(border, 48);
    assert_eq!(image.get_pixel(24, 2)[3], 0, "{style:?}");
    assert!(
      (48 - width..48).any(|x| image.get_pixel(x, 24)[3] > 0),
      "{style:?}"
    );
  }
}

#[test]
fn solid_fallback_ignores_hidden_neighbor_widths() {
  let mut border = test_border(BorderStyle::Hidden, 0.0);
  border.style.top = BorderStyle::Solid;
  border.width.top = 8.0;
  border.style.right = BorderStyle::Dashed;
  border.width.right = 8.0;
  border.width.left = 24.0;
  let image = paint_border(border, 64);
  assert!(image.get_pixel(4, 3)[3] > 0);
  assert_eq!(image.get_pixel(3, 32)[3], 0);
}

#[test]
fn oversized_solid_border_fills_without_panicking() {
  let image = paint_border(test_border(BorderStyle::Solid, 40.0), 20);
  assert!(image.get_pixel(10, 10)[3] > 0);
}

#[test]
fn clipping_a_wide_stroke_anchors_the_blur_to_the_clip() {
  let mut canvas = Canvas::new(Size::new(16, 16));
  let radius = 8.0;
  let paths = [
    PathCommand::MoveTo(Point::new(0.0, 0.0)),
    PathCommand::LineTo(Point::new(10.0, 0.0)),
  ];
  let stroke = Stroke {
    width: 5000.0,
    line_cap: LineCap::Round,
    ..Stroke::default()
  };
  let viewport = GlyphViewport::new(canvas.viewport(), BlurType::Shadow.extent(radius));
  let mask = viewport.glyph_mask(
    canvas.glyphs(),
    PathCommand::digest(&paths),
    &paths,
    16.0,
    Affine::IDENTITY,
    Some(&stroke),
  );
  let clip = CoverageMask {
    alpha: vec![255; 9 * 8],
    placement: Placement {
      left: 3,
      top: 5,
      width: 9,
      height: 8,
    },
  };
  let mut device = CanvasDevice::new(&mut canvas, ImageScalingAlgorithm::Auto);
  device.clips.push(CanvasClip {
    coverage: clip.clone(),
    out: false,
    casts_shadow: true,
  });
  device.draw_blurred_coverage(
    union_alpha_masks(vec![mask]).unwrap(),
    radius,
    Color::black(),
  );
  let mut expected = Canvas::new(Size::new(16, 16));
  CanvasDevice::new(&mut expected, ImageScalingAlgorithm::Auto).draw_blurred_coverage(
    clip,
    radius,
    Color::black(),
  );
  assert_eq!(
    canvas.into_inner().unwrap().as_raw(),
    expected.into_inner().unwrap().as_raw()
  );
}

#[test]
fn translated_shadows_share_a_blur_only_for_the_same_coverage_and_crop() {
  let cache = Cache::default();
  let mut canvas = Canvas::try_new(Size::new(48, 8), cache.clone()).unwrap();
  let mut shadow = |left, alpha, crop| {
    let mask = MaskRegion {
      coverage: CoverageMask {
        alpha: vec![alpha; 16],
        placement: Placement {
          left: left + 2,
          top: 2,
          width: 4,
          height: 4,
        },
      },
      extent: Placement {
        left,
        top: 0,
        width: 8,
        height: 8,
      },
    };
    let region = Placement {
      left: crop,
      top: 0,
      width: 6,
      height: 8,
    };
    mask.blurred(&mut canvas, region, 1.0)
  };

  let first = shadow(0, 255, 0);
  assert_eq!(first, shadow(32, 255, 0));
  assert_eq!(first, shadow(16, 255, 0));
  assert_ne!(first, shadow(32, 128, 0));
  assert_ne!(first, shadow(32, 255, 2));
  assert_eq!(cache.stats().glyphs.hits, 1);
  assert_eq!(cache.stats().glyphs.misses, 3);
}
