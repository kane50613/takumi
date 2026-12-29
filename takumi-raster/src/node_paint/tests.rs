use takumi_core::{
  geometry::{Point, Rect, Size},
  layout::border::BorderProperties,
  painter::{BoxBorderPainter, FillShape, PaintDevice, StrokeStyle},
  path::Stroke,
  style::{AbsoluteColor, Affine, BorderStyle, Color, ImageScalingAlgorithm, Sides, SpacePair},
};

use super::CanvasDevice;
use crate::{Canvas, style::LineCap};

fn paint_border(border: BorderProperties, canvas: &mut Canvas, size: Size<f32>, transform: Affine) {
  let mut device = CanvasDevice::new(canvas, transform, ImageScalingAlgorithm::Auto);

  BoxBorderPainter::new(&border, size).paint(Point::ZERO, &mut device);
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
  let mut device = CanvasDevice::new(&mut canvas, Affine::IDENTITY, ImageScalingAlgorithm::Auto);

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
  let mut canvas = Canvas::new(Size {
    width: 48,
    height: 48,
  });

  paint_border(
    test_border(BorderStyle::Solid, 4.0),
    &mut canvas,
    Size {
      width: 48.0,
      height: 48.0,
    },
    Affine::IDENTITY,
  );

  let image = canvas
    .into_inner()
    .unwrap_or_else(|error| unreachable!("test canvas should be readable: {error}"));
  assert!((8..40).all(|x| image.get_pixel(x, 2)[3] > 0));
}

#[test]
fn a_fractional_rounded_rect_covers_its_last_partial_pixel() {
  let mut canvas = Canvas::new(Size {
    width: 16,
    height: 16,
  });
  let mut device = CanvasDevice::new(&mut canvas, Affine::IDENTITY, ImageScalingAlgorithm::Auto);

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
  let mut canvas = Canvas::new(Size {
    width: 24,
    height: 24,
  });

  paint_border(
    test_border(BorderStyle::Hidden, 4.0),
    &mut canvas,
    Size {
      width: 24.0,
      height: 24.0,
    },
    Affine::IDENTITY,
  );

  let image = canvas
    .into_inner()
    .unwrap_or_else(|error| unreachable!("test canvas should be readable: {error}"));
  assert!(image.pixels().iter().all(|pixel| pixel[3] == 0));
}

#[test]
fn dashed_border_draws_pattern() {
  let mut canvas = Canvas::new(Size {
    width: 48,
    height: 48,
  });

  paint_border(
    test_border(BorderStyle::Dashed, 4.0),
    &mut canvas,
    Size {
      width: 48.0,
      height: 48.0,
    },
    Affine::IDENTITY,
  );

  let image = canvas
    .into_inner()
    .unwrap_or_else(|error| unreachable!("test canvas should be readable: {error}"));

  let row: Vec<u8> = (0..48).map(|x| image.get_pixel(x, 2)[3]).collect();
  let has_opaque = row.iter().any(|&a| a > 0);
  let has_transparent = row.iter().skip(8).take(32).any(|&a| a == 0);

  assert!(has_opaque, "Dashed border should have opaque pixels");
  assert!(
    has_transparent,
    "Dashed border should have transparent gaps"
  );
}

#[test]
fn dotted_border_draws_pattern() {
  let mut canvas = Canvas::new(Size {
    width: 48,
    height: 48,
  });

  paint_border(
    test_border(BorderStyle::Dotted, 4.0),
    &mut canvas,
    Size {
      width: 48.0,
      height: 48.0,
    },
    Affine::IDENTITY,
  );

  let image = canvas
    .into_inner()
    .unwrap_or_else(|error| unreachable!("test canvas should be readable: {error}"));

  let row: Vec<u8> = (0..48).map(|x| image.get_pixel(x, 2)[3]).collect();
  let has_opaque = row.iter().any(|&a| a > 0);
  let has_transparent = row.iter().skip(8).take(32).any(|&a| a == 0);

  assert!(has_opaque, "Dotted border should have opaque pixels");
  assert!(
    has_transparent,
    "Dotted border should have transparent gaps"
  );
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
  let mut canvas = Canvas::new(Size {
    width: 48,
    height: 48,
  });
  let mut border = test_border(BorderStyle::Dashed, 0.0);
  border.width.top = 4.0;

  paint_border(
    border,
    &mut canvas,
    Size {
      width: 48.0,
      height: 48.0,
    },
    Affine::IDENTITY,
  );

  let image = canvas
    .into_inner()
    .unwrap_or_else(|error| unreachable!("test canvas should be readable: {error}"));
  let top_row: Vec<u8> = (8..40).map(|x| image.get_pixel(x, 2)[3]).collect();

  assert!(
    top_row.iter().any(|&alpha| alpha > 0),
    "Top dashed side should contain opaque pixels"
  );
  assert!(
    top_row.contains(&0),
    "Top dashed side should contain transparent gaps"
  );
  assert_eq!(
    image.get_pixel(24, 45)[3],
    0,
    "Bottom side should stay transparent for top-only dashed border"
  );
  assert_eq!(
    image.get_pixel(2, 24)[3],
    0,
    "Left side should stay transparent for top-only dashed border"
  );
  assert_eq!(
    image.get_pixel(45, 24)[3],
    0,
    "Right side should stay transparent for top-only dashed border"
  );
}

#[test]
fn dotted_border_left_only_draws_pattern() {
  let mut canvas = Canvas::new(Size {
    width: 48,
    height: 48,
  });
  let mut border = test_border(BorderStyle::Dotted, 0.0);
  border.width.left = 4.0;

  paint_border(
    border,
    &mut canvas,
    Size {
      width: 48.0,
      height: 48.0,
    },
    Affine::IDENTITY,
  );

  let image = canvas
    .into_inner()
    .unwrap_or_else(|error| unreachable!("test canvas should be readable: {error}"));
  let left_column: Vec<u8> = (8..40).map(|y| image.get_pixel(2, y)[3]).collect();

  assert!(
    left_column.iter().any(|&alpha| alpha > 0),
    "Left dotted side should contain opaque pixels"
  );
  assert!(
    left_column.contains(&0),
    "Left dotted side should contain transparent gaps"
  );
  assert_eq!(
    image.get_pixel(24, 2)[3],
    0,
    "Top side should stay transparent for left-only dotted border"
  );
  assert_eq!(
    image.get_pixel(45, 24)[3],
    0,
    "Right side should stay transparent for left-only dotted border"
  );
  assert_eq!(
    image.get_pixel(24, 45)[3],
    0,
    "Bottom side should stay transparent for left-only dotted border"
  );
}

#[test]
fn solid_fast_path_skips_hidden_side_with_positive_width() {
  let mut canvas = Canvas::new(Size {
    width: 48,
    height: 48,
  });
  let mut border = test_border(BorderStyle::Solid, 4.0);
  border.style.top = BorderStyle::Hidden;

  paint_border(
    border,
    &mut canvas,
    Size {
      width: 48.0,
      height: 48.0,
    },
    Affine::IDENTITY,
  );

  let image = canvas
    .into_inner()
    .unwrap_or_else(|error| unreachable!("test canvas should be readable: {error}"));

  assert_eq!(
    image.get_pixel(24, 2)[3],
    0,
    "Hidden top side should stay transparent"
  );
  let right_band_has_ink = (44..48).any(|x| image.get_pixel(x, 24)[3] > 0);
  assert!(
    right_band_has_ink,
    "Visible right side should still be painted"
  );
}

#[test]
fn double_fast_path_skips_hidden_side_with_positive_width() {
  let mut canvas = Canvas::new(Size {
    width: 48,
    height: 48,
  });
  let mut border = test_border(BorderStyle::Double, 6.0);
  border.style.top = BorderStyle::Hidden;

  paint_border(
    border,
    &mut canvas,
    Size {
      width: 48.0,
      height: 48.0,
    },
    Affine::IDENTITY,
  );

  let image = canvas
    .into_inner()
    .unwrap_or_else(|error| unreachable!("test canvas should be readable: {error}"));

  assert_eq!(
    image.get_pixel(24, 2)[3],
    0,
    "Hidden top side should stay transparent"
  );
  let right_band_has_ink = (42..48).any(|x| image.get_pixel(x, 24)[3] > 0);
  assert!(
    right_band_has_ink,
    "Visible right side should still be painted"
  );
}

#[test]
fn solid_fallback_ignores_hidden_neighbor_widths() {
  let mut canvas = Canvas::new(Size {
    width: 64,
    height: 64,
  });
  let mut border = test_border(BorderStyle::Hidden, 0.0);
  border.style.top = BorderStyle::Solid;
  border.width.top = 8.0;
  border.style.right = BorderStyle::Dashed;
  border.width.right = 8.0;
  border.width.left = 24.0;

  paint_border(
    border,
    &mut canvas,
    Size {
      width: 64.0,
      height: 64.0,
    },
    Affine::IDENTITY,
  );

  let image = canvas
    .into_inner()
    .unwrap_or_else(|error| unreachable!("test canvas should be readable: {error}"));

  assert!(
    image.get_pixel(4, 3)[3] > 0,
    "Visible top side should not be clipped by hidden left width"
  );
  assert_eq!(
    image.get_pixel(3, 32)[3],
    0,
    "Hidden left side should stay transparent"
  );
}

#[test]
fn oversized_solid_border_fills_without_panicking() {
  let mut canvas = Canvas::new(Size {
    width: 20,
    height: 20,
  });
  let border = test_border(BorderStyle::Solid, 40.0);

  paint_border(
    border,
    &mut canvas,
    Size {
      width: 20.0,
      height: 20.0,
    },
    Affine::IDENTITY,
  );

  let image = canvas
    .into_inner()
    .unwrap_or_else(|error| unreachable!("test canvas should be readable: {error}"));

  assert!(
    image.get_pixel(10, 10)[3] > 0,
    "Oversized border should still render a valid filled mask"
  );
}
