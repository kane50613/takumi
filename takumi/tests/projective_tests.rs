use takumi::{prelude::*, unstable::raster};
use takumi_core::{diagnostics::Warnings, html::parse_html};

use crate::test_utils::CONTEXT;

fn render_html_at(
  html: &str,
  css: &str,
  width: u32,
  height: u32,
  time_ms: u64,
  dpr: f32,
) -> (Bitmap, Vec<String>) {
  let warnings = Warnings::default();
  let parsed = parse_html(html, FromHtmlOptions::default(), &warnings).expect("parse html");
  let mut viewport = Viewport::new((width, height));
  viewport.device_pixel_ratio = dpr;
  let mut options = RenderOptions::builder()
    .viewport(viewport)
    .node(parsed.node)
    .fonts(&CONTEXT)
    .stylesheet(StyleSheet::parse_loosy(css).into())
    .time_ms(time_ms)
    .build();
  options.warnings = warnings.clone();
  let bitmap = raster::render(options).expect("render");
  let list = warnings.take().into_iter().map(|w| w.to_string()).collect();
  (bitmap, list)
}

fn pixel(bitmap: &Bitmap, x: u32, y: u32) -> [u8; 4] {
  bitmap.as_raw().as_chunks::<4>().0[(y * bitmap.width() + x) as usize]
}

#[test]
fn translate3d_and_translate_z_accept_calculated_zero() {
  let html = r#"
    <div style="position:relative;width:120px;height:80px;background:#ffffff">
      <div style="position:absolute;left:10px;top:10px;width:20px;height:20px;background:#ff0000;transform:translate3d(20px, 0, calc(0px))"></div>
      <div style="position:absolute;left:10px;top:40px;width:20px;height:20px;background:#0000ff;transform:translateZ(calc(0px))"></div>
    </div>
  "#;
  let (bmp, warnings) = render_html_at(html, "", 120, 80, 0, 1.0);
  assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
  assert_eq!(pixel(&bmp, 15, 20), [255, 255, 255, 255]);
  assert_eq!(pixel(&bmp, 40, 20), [255, 0, 0, 255]);
  assert_eq!(pixel(&bmp, 20, 50), [0, 0, 255, 255]);
}

#[test]
fn scale3d_preserves_z_through_interpolation() {
  let css = r#"
    @keyframes grow-fn {
      from { transform: scale3d(2, 3, 0); }
      to   { transform: scale3d(2, 3, 1); }
    }
    .b {
      position: absolute; left: 80px; top: 40px; width: 20px; height: 20px;
      background: #0000ff;
      animation: grow-fn 1000ms linear both;
    }
  "#;
  let html = r#"<div style="position:relative;width:180px;height:120px;background:#ffffff"><div class="b"></div></div>"#;

  let (bmp0, _) = render_html_at(html, css, 180, 120, 0, 1.0);
  assert_eq!(pixel(&bmp0, 90, 50), [255, 255, 255, 255]);

  let (bmp50, _) = render_html_at(html, css, 180, 120, 500, 1.0);
  assert_eq!(pixel(&bmp50, 75, 25), [0, 0, 255, 255]);
  assert_eq!(pixel(&bmp50, 105, 75), [0, 0, 255, 255]);
  assert_eq!(pixel(&bmp50, 65, 50), [255, 255, 255, 255]);

  let (bmp100, _) = render_html_at(html, css, 180, 120, 1000, 1.0);
  assert_eq!(pixel(&bmp100, 90, 50), [0, 0, 255, 255]);
}

#[test]
fn transform_origin_3d_z_applies_and_resets_on_2d_override() {
  let css = r#"
    .a {
      position: absolute; left: 20px; top: 10px; width: 50px; height: 40px;
      background: #2563eb;
      transform-origin: 0 0 -100px;
      transform: perspective(200px) rotateY(45deg);
    }
    .b {
      position: absolute; left: 20px; top: 70px; width: 50px; height: 40px;
      background: #dc2626;
      transform-origin: 0 0 -100px;
      transform-origin: 0 0;
      transform: perspective(200px) rotateY(45deg);
    }
  "#;
  let html = r#"<div style="position:relative;width:220px;height:120px;background:#ffffff"><div class="a"></div><div class="b"></div></div>"#;
  let (bmp, warnings) = render_html_at(html, css, 220, 120, 0, 1.0);
  assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
  // A is rotated around z=-100px (shifted far right compared to B, whose 2-arg override reset Z to 0px).
  let avg_x_in = |y0: u32, y1: u32, is_blue: bool| -> usize {
    let mut sum_x = 0usize;
    let mut n = 0usize;
    for y in y0..y1 {
      for x in 0..220 {
        let p = pixel(&bmp, x, y);
        let hit = if is_blue {
          p[2] > 150 && p[0] < 100
        } else {
          p[0] > 150 && p[2] < 100
        };
        if hit {
          sum_x += x as usize;
          n += 1;
        }
      }
    }
    assert!(
      n > 100,
      "expected visible pixels in band {y0}..{y1}, got {n}"
    );
    sum_x / n
  };
  let avg_a = avg_x_in(0, 60, true);
  let avg_b = avg_x_in(60, 120, false);
  assert!(
    avg_a > avg_b + 50,
    "expected 3D transform-origin Z to shift right: avg_a={avg_a} avg_b={avg_b}"
  );
}

#[test]
fn backface_visibility_hidden_flips_back_to_back_without_preserve_3d() {
  let html = r#"
    <div style="position:relative;width:240px;height:120px;background:#ffffff">
      <div style="position:absolute;left:20px;top:20px;width:60px;height:60px;background:#0000ff;backface-visibility:hidden;transform:perspective(400px) rotateY(35deg)"></div>
      <div style="position:absolute;left:20px;top:20px;width:60px;height:60px;background:#ff0000;backface-visibility:hidden;transform:perspective(400px) rotateY(215deg)"></div>
      <div style="position:absolute;left:100px;top:20px;width:60px;height:60px;background:#0000ff;backface-visibility:hidden;transform:perspective(400px) rotateY(145deg)"></div>
      <div style="position:absolute;left:100px;top:20px;width:60px;height:60px;background:#ff0000;backface-visibility:hidden;transform:perspective(400px) rotateY(325deg)"></div>
      <div style="position:absolute;left:180px;top:20px;width:40px;height:60px;background:#00aa00;backface-visibility:hidden;transform:scaleX(-1)"></div>
    </div>
  "#;
  let (bmp, warnings) = render_html_at(html, "", 240, 120, 0, 1.0);
  assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
  assert_eq!(pixel(&bmp, 50, 50), [0, 0, 255, 255]);
  assert_eq!(pixel(&bmp, 130, 50), [255, 0, 0, 255]);
  assert_eq!(pixel(&bmp, 200, 50), [0, 170, 0, 255]);
}

#[test]
fn preserve_3d_emits_one_warning_and_flattens() {
  let html = r#"
    <div style="width:120px;height:80px;background:#ffffff;transform-style:preserve-3d;perspective:400px">
      <div style="width:40px;height:40px;background:#2563eb;transform-style:preserve-3d;transform:rotateY(30deg)"></div>
    </div>
  "#;
  let (_bmp, warnings) = render_html_at(html, "", 120, 80, 0, 1.0);
  assert_eq!(
    warnings.len(),
    1,
    "expected 1 deduplicated warning: {warnings:?}"
  );
  assert!(warnings[0].contains("preserve-3d"), "{warnings:?}");
}

#[test]
fn parent_perspective_warps_trapezoid_and_near_plane_clips_cleanly() {
  let html = r#"
    <div style="width:200px;height:160px;background:#ffffff;perspective:300px;perspective-origin:50% 50%;display:flex;align-items:center;justify-content:center">
      <div style="width:100px;height:80px;background:#1d4ed8;transform:rotateY(45deg)"></div>
    </div>
  "#;
  let (bmp, _) = render_html_at(html, "", 200, 160, 0, 1.0);
  let col_height =
    |x: u32| -> u32 { (0..160).filter(|&y| pixel(&bmp, x, y)[0] < 100).count() as u32 };
  let left_h = col_height(70);
  let right_h = col_height(130);
  assert!(
    left_h > right_h + 10,
    "expected trapezoidal foreshortening: left={left_h} right={right_h}"
  );

  let behind = r#"
    <div style="width:120px;height:120px;background:#ffffff">
      <div style="width:80px;height:80px;background:#ff0000;transform:perspective(100px) translateZ(150px)"></div>
    </div>
  "#;
  let (bmp_behind, _) = render_html_at(behind, "", 120, 120, 0, 1.0);
  assert_eq!(pixel(&bmp_behind, 60, 60), [255, 255, 255, 255]);
}

#[test]
fn projective_svg_emits_one_warning_and_affine_fallback_and_dpr2_renders() {
  let html = r#"
    <div style="width:200px;height:120px;background:#ffffff;perspective:500px;display:flex;gap:12px;align-items:center;justify-content:center">
      <div style="width:60px;height:60px;background:#2563eb;transform:rotateY(35deg)"></div>
      <div style="width:60px;height:60px;background:#dc2626;transform:rotateX(35deg)"></div>
    </div>
  "#;
  let warnings = Warnings::default();
  let parsed = parse_html(html, FromHtmlOptions::default(), &warnings).expect("parse html");
  let mut options = SvgOptions::builder()
    .viewport(Viewport::new((200, 120)))
    .node(parsed.node)
    .fonts(&CONTEXT)
    .build();
  options.warnings = warnings.clone();
  let svg = takumi_svg::render(options).expect("render svg");
  let list: Vec<String> = warnings.take().into_iter().map(|w| w.to_string()).collect();
  assert_eq!(list.len(), 1, "expected 1 svg warning: {list:?}");
  assert!(list[0].contains("SVG"), "{list:?}");
  assert!(svg.contains("matrix("), "expected affine fallback in svg");

  let (bmp2, w2) = render_html_at(html, "", 400, 240, 0, 2.0);
  assert!(w2.is_empty(), "unexpected warnings: {w2:?}");
  assert_eq!((bmp2.width(), bmp2.height()), (400, 240));
  assert_ne!(pixel(&bmp2, 130, 120), [255, 255, 255, 255]);
}

#[test]
fn starting_style_interpolates_3d_transform_like_keyframes() {
  let html = r#"
    <div style="width:200px;height:160px;background:#ffffff;display:flex;align-items:center;justify-content:center">
      <div class="card"></div>
    </div>
  "#;
  let transition_css = r#"
    .card {
      width: 100px;
      height: 80px;
      background: #1d4ed8;
      transform: perspective(400px) rotateY(0deg);
      transition: transform 1000ms linear;
    }
    @starting-style {
      .card {
        transform: perspective(400px) rotateY(60deg);
      }
    }
  "#;
  let keyframes_css = r#"
    @keyframes swing {
      from { transform: perspective(400px) rotateY(60deg); }
      to { transform: perspective(400px) rotateY(0deg); }
    }
    .card {
      width: 100px;
      height: 80px;
      background: #1d4ed8;
      animation: swing 1000ms linear both;
    }
  "#;
  let (t0, w0) = render_html_at(html, transition_css, 200, 160, 0, 1.0);
  let (t_mid, w_mid) = render_html_at(html, transition_css, 200, 160, 500, 1.0);
  let (t_end, w_end) = render_html_at(html, transition_css, 200, 160, 1000, 1.0);
  let (kf_mid, w_kf) = render_html_at(html, keyframes_css, 200, 160, 500, 1.0);
  assert!(w0.is_empty() && w_mid.is_empty() && w_end.is_empty() && w_kf.is_empty());
  assert_ne!(t0.as_raw(), t_mid.as_raw());
  assert_ne!(t_mid.as_raw(), t_end.as_raw());
  assert_eq!(t_mid.as_raw(), kf_mid.as_raw());
}
