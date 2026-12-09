//! Shadows and blurs checked against the pixels Chrome draws. Each expected line is the red channel of a
//! row or column of Chrome's screenshot of the same page, black shadows on white, taken with
//! `--headless=new --disable-gpu --force-device-scale-factor=1`.

use takumi::{prelude::*, render};

use crate::test_utils::CONTEXT;

/// A line of pixels: `Row(y, x)` reads along row `y` from column `x`, `Column(x, y)` down
/// column `x` from row `y`.
#[derive(Debug, Clone, Copy)]
enum Line {
  Row(u32, u32),
  Column(u32, u32),
}

/// Renders `html` on a white page of `width` × `height` and returns the red channel along `line`,
/// `len` pixels long.
fn red_along(image: &Bitmap, line: Line, len: u32) -> Vec<u8> {
  let width = image.width();
  let pixels = image.as_raw().as_chunks::<4>().0;

  (0..len)
    .map(|step| {
      let (x, y) = match line {
        Line::Row(y, x) => (x + step, y),
        Line::Column(x, y) => (x, y + step),
      };
      let [red, _, _, alpha] = pixels[(y * width + x) as usize].map(u32::from);

      // The page is white under the transparent canvas, as Chrome composites it.
      ((red * alpha + 255 * (255 - alpha) + 127) / 255) as u8
    })
    .collect()
}

fn render_page(body: &str, width: u32, height: u32) -> Bitmap {
  // One root, so a lone element keeps its own position, transform, and filter.
  let page = format!(r#"<div style="width:100%;height:100%">{body}</div>"#);
  let node = Node::from_html(
    &page,
    FromHtmlOptions::builder()
      .presets(StylePresets::empty())
      .build(),
  )
  .unwrap();

  render(
    RenderOptions::builder()
      .viewport(Viewport::new((width, height)))
      .node(node)
      .fonts(&CONTEXT)
      .build(),
  )
  .unwrap()
}

fn assert_lines(image: &Bitmap, expected: &[(Line, &[u8])]) {
  for &(line, pixels) in expected {
    assert_eq!(
      red_along(image, line, pixels.len() as u32),
      pixels,
      "{line:?}"
    );
  }
}

/// A rect with fractional edges stretches a nine-patch one pixel wider on each side
/// (`filterRectsToNine`), and a rounded rect with fractional radii keeps whole pixels of each
/// corner unstretched (`filterRRectToNine`).
#[test]
fn a_fractional_rect_or_radius_shadow_matches_chrome() {
  let image = render_page(
    r#"<div style="position:absolute;left:20.5px;top:20.25px;width:100.5px;height:60.75px;box-shadow:0 0 10px #000"></div>
    <div style="position:absolute;left:180.25px;top:20.5px;width:100.75px;height:60.5px;border-radius:7.5px 3.25px 9.75px 5.5px;box-shadow:0 0 12px #000"></div>"#,
    320,
    120,
  );

  assert_lines(
    &image,
    &[
      (
        Line::Row(50, 0),
        &[
          255, 255, 255, 255, 255, 255, 254, 254, 254, 253, 251, 247, 243, 237, 228, 218, 205, 190,
          173, 155, 137,
        ],
      ),
      (
        Line::Row(50, 121),
        &[
          137, 155, 173, 190, 205, 218, 228, 237, 243, 247, 251, 253, 254, 254, 254, 255, 255,
        ],
      ),
      (
        Line::Column(70, 0),
        &[
          255, 255, 255, 255, 255, 254, 254, 254, 253, 251, 247, 243, 237, 228, 218, 205, 190, 173,
          155, 137,
        ],
      ),
      (
        Line::Column(70, 81),
        &[
          137, 155, 173, 190, 205, 218, 228, 237, 243, 247, 251, 253, 254, 254, 254, 255, 255,
        ],
      ),
      (
        Line::Row(50, 160),
        &[
          255, 255, 255, 255, 255, 255, 254, 253, 251, 248, 244, 239, 232, 223, 213, 200, 186, 170,
          153, 136,
        ],
      ),
      (
        Line::Row(50, 281),
        &[
          136, 153, 170, 186, 200, 213, 223, 232, 239, 244, 248, 251, 253, 254, 255, 255,
        ],
      ),
      (
        Line::Column(230, 0),
        &[
          255, 255, 255, 255, 255, 255, 255, 254, 253, 251, 248, 244, 239, 232, 223, 213, 200, 186,
          170, 153, 136,
        ],
      ),
      (
        Line::Column(230, 81),
        &[
          136, 153, 170, 186, 200, 213, 223, 232, 239, 244, 248, 251, 253, 254, 255, 255,
        ],
      ),
    ],
  );
}

/// Skia blurs the mask instead of a nine-patch where an inset shadow's hole is narrower than the
/// patch (`dx < 0 || dy < 0` in `filterRectsToNine`) or a rect reaches past 32767 px
/// (`rect_exceeds`).
#[test]
fn a_shadow_too_small_or_too_large_for_a_nine_patch_matches_chrome() {
  let image = render_page(
    r#"<div style="position:absolute;left:20.5px;top:10.25px;width:100.5px;height:80.75px;box-shadow:inset 0 0 10px #000"></div>
    <div style="position:absolute;left:180.5px;top:10.75px;width:30.5px;height:24.25px;box-shadow:inset 0 0 18px #000"></div>
    <div style="position:absolute;left:-40000.5px;top:130.25px;width:40300.5px;height:40.75px;box-shadow:0 0 10px #000"></div>"#,
    320,
    200,
  );

  assert_lines(
    &image,
    &[
      (
        Line::Row(50, 21),
        &[
          140, 160, 179, 197, 213, 226, 235, 243, 248, 252, 254, 255, 255,
        ],
      ),
      (
        Line::Row(22, 181),
        &[
          114, 122, 130, 139, 147, 156, 163, 170, 177, 182, 187, 190, 193, 195, 196, 196, 195, 193,
          190, 187, 182, 177, 170, 163, 156, 147, 139, 130, 122, 114,
        ],
      ),
      (
        Line::Column(195, 11),
        &[
          126, 135, 144, 153, 161, 169, 177, 183, 188, 192, 195, 196, 196, 195, 192, 188, 183, 177,
          169, 161, 153, 144, 135, 126,
        ],
      ),
      (
        Line::Row(150, 300),
        &[138, 159, 179, 197, 213, 226, 235, 243, 248, 252, 254, 255],
      ),
      (
        Line::Column(150, 120),
        &[252, 248, 243, 235, 226, 213, 197, 179, 159, 138],
      ),
    ],
  );
}

/// Under `scale(1, 3)` a filter blurs three times as far down as across, as Skia's
/// `Mapping::paramToLayer` scales each deviation.
#[test]
fn a_blur_under_a_non_uniform_scale_matches_chrome() {
  let image = render_page(
    r#"<div style="position:absolute;left:40px;top:200px;width:300px;height:30px;background:rgb(37,99,235);filter:blur(4px);transform:scale(1,3);transform-origin:0 0"></div>"#,
    400,
    340,
  );

  assert_lines(
    &image,
    &[(
      Line::Column(100, 180),
      &[
        245, 243, 240, 238, 234, 231, 228, 223, 219, 214, 209, 203, 197, 191, 184, 177, 170, 163,
        157, 150, 142, 135, 129, 122, 115, 108, 101, 95, 89, 83, 78, 73,
      ],
    )],
  );
}

/// A decoration's `text-shadow` under `scaleX(3)` blurs three times as far across as down, and a
/// line-through's shadow paints over the glyphs (`PaintOnlyLineThrough`).
#[test]
fn a_decoration_shadow_matches_chrome() {
  let image = render_page(
    r#"<div style="position:absolute;left:20px;top:20px;font-family:Geist;font-size:40px;line-height:1;color:transparent;text-decoration:underline rgb(0,0,0) 8px;text-shadow:0 20px 6px rgb(0,0,0);transform:scaleX(3);transform-origin:0 0">Hxi</div>
    <div style="position:absolute;left:20px;top:120px;font-family:Geist;font-size:72px;line-height:1;color:rgb(0,0,0);text-decoration:line-through rgb(37,99,235) 10px;text-shadow:0 24px 0 rgb(220,38,38)">Hxi</div>"#,
    500,
    240,
  );

  assert_lines(
    &image,
    &[
      (
        Line::Row(80, 2),
        &[
          252, 251, 248, 247, 244, 241, 237, 234, 229, 224, 218, 211, 205, 197, 189, 181, 173, 165,
          156, 148, 140,
        ],
      ),
      (
        Line::Column(28, 170),
        &[
          0, 0, 0, 0, 0, 0, 220, 220, 220, 220, 220, 220, 220, 220, 220, 220, 220, 220, 220, 220,
        ],
      ),
    ],
  );
}

/// An `feDropShadow` offset between pixels moves the shadow with bilinear filtering, as
/// `FilterResult` draws a translation off the pixel grid.
#[test]
fn a_fractional_fe_drop_shadow_matches_chrome() {
  let image = render_page(
    r#"<svg width="400" height="160" style="position:absolute;left:0;top:0"><defs><filter id="a" x="-50%" y="-50%" width="200%" height="200%" color-interpolation-filters="sRGB"><feDropShadow dx="10.5" dy="6.25" stdDeviation="0" flood-color="rgb(15,23,42)"/></filter></defs><rect x="30" y="30" width="80" height="80" fill="rgb(59,130,246)" filter="url(#a)"/></svg>"#,
    400,
    160,
  );

  assert_lines(
    &image,
    &[
      (Line::Row(60, 118), &[15, 15, 135, 255, 255]),
      (Line::Column(60, 114), &[15, 15, 195, 255, 255]),
    ],
  );
}

/// In linearRGB the input's deferred conversion folds into the unblurred shadow's draw, which then
/// runs in highp: the edge samples in floats and rounds its bytes ties to even.
#[test]
fn a_fractional_fe_drop_shadow_in_linear_rgb_matches_chrome() {
  let image = render_page(
    r#"<svg width="400" height="160" style="position:absolute;left:0;top:0"><defs><filter id="a" x="-50%" y="-50%" width="200%" height="200%"><feDropShadow dx="10.5" dy="6.25" stdDeviation="0" flood-color="rgb(15,23,42)"/></filter></defs><rect x="30" y="30" width="80" height="80" fill="rgb(59,130,246)" filter="url(#a)"/></svg>"#,
    400,
    160,
  );

  assert_lines(
    &image,
    &[
      (Line::Row(60, 118), &[13, 13, 127, 255, 255]),
      (Line::Column(60, 114), &[13, 13, 191, 255, 255]),
    ],
  );
}
