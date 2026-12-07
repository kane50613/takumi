use super::{ImageBlur, LineBlur, MaskBlur, TripleBox, reach};
use crate::geometry::{Point, Rect};

// Expected values come from a literal transcription of Skia's `ThreeBoxApproxPass` with its
// circular buffers, `eval_blur_passes`, `FilterResult::rescale` with lowp `bilerp_clamp_8888`, and
// `FilterResult::Builder::blur`, in Python with single-precision floats.

fn blurred_alpha(alpha: &[u8], width: usize, sigma: Point<f32>) -> Vec<u8> {
  let mut pixels: Vec<[u8; 1]> = alpha.iter().map(|&value| [value]).collect();
  let blur = ImageBlur::new(sigma).unwrap_or_else(|| unreachable!("the test sigmas blur"));

  blur.blur(&mut pixels, width, alpha.len() / width);
  pixels.into_iter().map(|[value]| value).collect()
}

#[test]
fn an_even_window_blurs_premultiplied_pixels_with_skias_three_boxes() {
  let mut pixels = [
    [0, 0, 0, 0],
    [37, 37, 37, 37],
    [74, 74, 74, 74],
    [111, 111, 111, 111],
    [148, 148, 34, 148],
    [185, 0, 71, 185],
    [222, 37, 108, 222],
    [3, 3, 3, 3],
    [40, 40, 40, 40],
    [77, 77, 77, 77],
    [114, 114, 0, 114],
    [151, 151, 37, 151],
    [188, 3, 74, 188],
    [225, 40, 111, 225],
    [6, 6, 6, 6],
  ];

  ImageBlur::new(Point { x: 1.0, y: 1.0 })
    .unwrap_or_else(|| unreachable!("1 blurs"))
    .blur(&mut pixels, 5, 3);

  assert_eq!(
    pixels,
    [
      [42, 14, 19, 42],
      [56, 24, 31, 56],
      [61, 36, 39, 61],
      [56, 43, 38, 56],
      [43, 38, 27, 43],
      [65, 26, 24, 65],
      [88, 36, 39, 88],
      [90, 42, 48, 90],
      [75, 43, 46, 75],
      [51, 36, 32, 51],
      [61, 29, 19, 61],
      [83, 35, 31, 83],
      [84, 33, 38, 84],
      [66, 26, 36, 66],
      [41, 20, 25, 41],
    ]
  );
}

#[test]
fn a_window_of_one_leaves_its_axis_alone() {
  let alpha: Vec<u8> = (0..18u32).map(|index| (index * 53 % 256) as u8).collect();

  assert_eq!(
    blurred_alpha(&alpha, 9, Point { x: 3.0, y: 0.2 }),
    [
      47, 60, 72, 81, 86, 87, 83, 74, 62, 68, 82, 93, 100, 101, 99, 91, 80, 65
    ]
  );
}

#[test]
fn a_sigma_past_135_blurs_a_downscaled_copy() {
  let strip: Vec<u8> = (0..1200)
    .map(|x| if (200..1000).contains(&x) { 255 } else { 0 })
    .collect();
  let blurred = blurred_alpha(&strip, 1200, Point { x: 400.0, y: 0.0 });

  assert_eq!(
    blurred.iter().step_by(100).copied().collect::<Vec<_>>(),
    [78, 101, 124, 145, 162, 173, 178, 173, 162, 145, 124, 101]
  );
  assert_eq!(
    blurred.iter().map(|&value| u32::from(value)).sum::<u32>(),
    166_928
  );

  let pattern: Vec<u8> = (0..1400u32).map(|index| (index * 91 % 256) as u8).collect();
  let blurred = blurred_alpha(&pattern, 700, Point { x: 150.0, y: 0.5 });

  assert_eq!(
    blurred.iter().step_by(50).copied().collect::<Vec<_>>(),
    [
      64, 81, 96, 108, 117, 123, 126, 127, 126, 123, 117, 108, 96, 80, 64, 81, 96, 108, 117, 123,
      126, 127, 126, 123, 117, 108, 96, 81
    ]
  );
  assert_eq!(
    blurred.iter().map(|&value| u32::from(value)).sum::<u32>(),
    149_349
  );
}

#[test]
fn a_large_sigma_on_both_axes_downscales_each() {
  let (width, height) = (300, 200);
  let rect: Vec<u8> = (0..width * height)
    .map(|index| {
      if (60..240).contains(&(index % width)) && (50..150).contains(&(index / width)) {
        255
      } else {
        0
      }
    })
    .collect();
  let blurred = blurred_alpha(&rect, width, Point { x: 180.0, y: 160.0 });

  assert_eq!(
    blurred[100 * width..101 * width]
      .iter()
      .step_by(25)
      .copied()
      .collect::<Vec<_>>(),
    [18, 20, 21, 23, 23, 24, 24, 24, 23, 23, 21, 20]
  );
  assert_eq!(
    blurred[150..]
      .iter()
      .step_by(width * 20)
      .copied()
      .collect::<Vec<_>>(),
    [21, 22, 23, 23, 24, 24, 24, 23, 23, 22]
  );
  assert_eq!(
    blurred.iter().map(|&value| u32::from(value)).sum::<u32>(),
    1_254_596
  );
}

#[test]
fn a_sigma_past_the_image_filter_cap_blurs_as_the_cap_does() {
  assert_eq!(
    ImageBlur::new(Point { x: 1000.0, y: 2.0 }),
    ImageBlur::new(Point { x: 532.0, y: 2.0 })
  );
  assert_eq!(
    ImageBlur::new(Point {
      x: 0.03,
      y: f32::NAN
    }),
    None
  );
}

#[test]
fn a_region_past_the_image_holds_the_blur_that_spills_there() {
  let blur = ImageBlur::new(Point { x: 2.0, y: 2.0 }).unwrap_or_else(|| unreachable!("2 blurs"));
  let source = [[255u8]; 4];
  let whole = blur
    .blur_region(
      &source,
      2,
      2,
      Rect {
        left: -6,
        right: 8,
        top: -6,
        bottom: 8,
      },
    )
    .unwrap_or_else(|| unreachable!("the source is 2 × 2"));

  assert!(whole[0][0] == 0 && whole[6 * 14 + 2][0] > 0);
  assert_eq!(reach(2.0), 6.0);
}

#[test]
fn a_mask_sigma_is_pinned_as_skia_pins_it() {
  assert_eq!(MaskBlur::new(1e9), MaskBlur::new(135.0));
}

#[test]
fn a_line_blurs_the_same_at_the_ends_of_the_coordinate_range() {
  let kernel = TripleBox::of_mask(2.0);
  let source = [0, 255, 255, 0, 128, 0].map(|alpha| [alpha]);
  let blur_at = |start: i64| {
    let mut out = [[0]; 10];

    kernel.blur_line(&source, start, &mut out, start - 2, &mut Vec::new());
    out
  };
  let near_origin = blur_at(0);

  assert!(near_origin.iter().any(|&[alpha]| alpha > 0));
  assert_eq!(blur_at(i64::MIN + 2), near_origin);
  assert_eq!(blur_at(i64::MAX), near_origin);
}
