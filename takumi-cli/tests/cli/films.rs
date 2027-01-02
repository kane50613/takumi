//! End-to-end tests for one-file HTML films (`data-start` and `data-duration`).

use std::fs;

use takumi_core::resources::image::ImageSource;

use crate::common::TempDir;

fn pixel_at(path: &std::path::Path, x: u32, y: u32) -> [u8; 4] {
  let bytes = fs::read(path).unwrap();
  let Ok(ImageSource::Bitmap(picture)) = ImageSource::from_bytes(&bytes) else {
    panic!("expected PNG bitmap at {}", path.display());
  };
  let offset = ((y * picture.width() + x) * 4) as usize;
  picture.data()[offset..offset + 4].try_into().unwrap()
}

const SEQUENTIAL_FILM_HTML: &str = r#"<!doctype html>
<html>
<head>
<style>
  * { margin: 0; padding: 0; box-sizing: border-box; }
  body { width: 160px; height: 90px; background: #101010; position: relative; }
  .badge { position: absolute; top: 4px; left: 4px; width: 16px; height: 16px; background: #ffffff; z-index: 10; }
  section { width: 160px; height: 90px; }
  #intro { background: #dc2626; }
  #middle { background: #16a34a; }
  #outro { background: #2563eb; }
</style>
</head>
<body>
  <div class="badge"></div>
  <section id="intro" data-duration="2"></section>
  <section id="middle" data-duration="1.5"></section>
  <section id="outro" data-duration="1"></section>
</body>
</html>"#;

const OVERLAP_AND_LOCAL_CLOCK_HTML: &str = r#"<!doctype html>
<html>
<head>
<style>
  * { margin: 0; padding: 0; box-sizing: border-box; }
  body { width: 160px; height: 90px; background: #000000; position: relative; }
  section { position: absolute; inset: 0; }
  #scene-1 { background: #dc2626; }
  #scene-2 {
    background: #2563eb;
    opacity: 0;
    animation: fade-in 1s linear forwards;
  }
  @keyframes fade-in {
    from { opacity: 0; }
    to { opacity: 1; }
  }
</style>
</head>
<body>
  <section id="scene-1" data-duration="2"></section>
  <section id="scene-2" data-start="scene-1 - 0.5" data-duration="2"></section>
</body>
</html>"#;

const NESTED_AND_AUTO_DURATION_HTML: &str = r#"<!doctype html>
<html>
<head>
<style>
  * { margin: 0; padding: 0; box-sizing: border-box; }
  body { width: 160px; height: 90px; background: #111111; }
  .bar { width: 40px; height: 40px; background: #f59e0b; animation: grow 1s linear forwards; }
  .pulse { width: 12px; height: 12px; background: #22c55e; animation: blink 400ms linear infinite; }
  .pill { width: 40px; height: 40px; background: #ec4899; }
  @keyframes grow { from { width: 40px; } to { width: 120px; } }
  @keyframes blink { from { opacity: 0.2; } to { opacity: 1; } }
</style>
</head>
<body>
  <section id="auto" data-start="0">
    <div class="bar"></div>
    <div class="pulse"></div>
  </section>
  <section id="nested" data-duration="2">
    <div class="pill" data-start="0.5" data-duration="1"></div>
  </section>
</body>
</html>"#;

#[test]
fn sequential_scenes_chain_without_data_start_and_keep_untimed_overlay() {
  let dir = TempDir::new("film-sequential");
  fs::write(dir.join("film.html"), SEQUENTIAL_FILM_HTML).unwrap();

  for (at, name) in [("0s", "s1.png"), ("2s", "s2.png"), ("3.5s", "s3.png")] {
    let out = dir.takumi(&[
      "film.html",
      "-o",
      name,
      "--width",
      "160",
      "--height",
      "90",
      "--at",
      at,
    ]);
    assert!(
      out.status.success(),
      "{at}: {}",
      String::from_utf8_lossy(&out.stderr)
    );
  }

  // Persistent untimed badge stays white in every scene.
  for name in ["s1.png", "s2.png", "s3.png"] {
    assert_eq!(
      pixel_at(&dir.join(name), 10, 10),
      [255, 255, 255, 255],
      "{name}"
    );
  }

  // Scene center pixels switch red -> green -> blue.
  assert_eq!(pixel_at(&dir.join("s1.png"), 80, 45), [220, 38, 38, 255]);
  assert_eq!(pixel_at(&dir.join("s2.png"), 80, 45), [22, 163, 74, 255]);
  assert_eq!(pixel_at(&dir.join("s3.png"), 80, 45), [37, 99, 235, 255]);

  // Default still (without --at) lands on the last scene's settled frame instead of blank canvas.
  let settled = dir.takumi(&[
    "film.html",
    "-o",
    "settled.png",
    "--width",
    "160",
    "--height",
    "90",
  ]);
  assert!(
    settled.status.success(),
    "{}",
    String::from_utf8_lossy(&settled.stderr)
  );
  assert_eq!(
    pixel_at(&dir.join("settled.png"), 80, 45),
    [37, 99, 235, 255]
  );

  // Explicit --at at or past the exclusive end renders only untimed content (empty stage).
  let past = dir.takumi(&[
    "film.html",
    "-o",
    "past.png",
    "--width",
    "160",
    "--height",
    "90",
    "--at",
    "4.5s",
  ]);
  assert!(past.status.success());
  assert_eq!(pixel_at(&dir.join("past.png"), 80, 45), [16, 16, 16, 255]);
  assert_eq!(
    pixel_at(&dir.join("past.png"), 10, 10),
    [255, 255, 255, 255]
  );
}

#[test]
fn overlap_reference_with_hyphenated_id_blends_and_resets_local_clock() {
  let dir = TempDir::new("film-overlap");
  fs::write(dir.join("overlap.html"), OVERLAP_AND_LOCAL_CLOCK_HTML).unwrap();

  // At 1.75s, scene-1 [0, 2s) is still active and scene-2 [1.5s, 3.5s) is 0.25s into its 1s fade-in.
  let mid = dir.takumi(&[
    "overlap.html",
    "-o",
    "mid.png",
    "--width",
    "160",
    "--height",
    "90",
    "--at",
    "1.75s",
  ]);
  assert!(
    mid.status.success(),
    "{}",
    String::from_utf8_lossy(&mid.stderr)
  );
  let [r, _, b, a] = pixel_at(&dir.join("mid.png"), 80, 45);
  assert_eq!(a, 255);
  assert!(r > 120 && r < 200, "expected blended red, got r={r}");
  assert!(b > 60 && b < 130, "expected blended blue, got b={b}");

  // Auto duration resolves to 3.5s for GIF, APNG, WebP, and --sheet.
  let gif = dir.takumi(&[
    "overlap.html",
    "-o",
    "overlap.gif",
    "--width",
    "160",
    "--height",
    "90",
    "--fps",
    "10",
  ]);
  let stderr = String::from_utf8_lossy(&gif.stderr);
  assert!(gif.status.success(), "{stderr}");
  assert!(
    stderr.contains("3.5 s at 10 fps"),
    "expected 3.5s auto duration, got: {stderr}"
  );

  let sheet = dir.takumi(&[
    "overlap.html",
    "-o",
    "sheet.png",
    "--width",
    "160",
    "--height",
    "90",
    "--sheet",
    "4",
  ]);
  let sheet_stderr = String::from_utf8_lossy(&sheet.stderr);
  assert!(sheet.status.success(), "{sheet_stderr}");
  assert!(dir.join("sheet.png").exists());
}

#[test]
fn omitted_duration_uses_finite_animation_and_nested_children_use_local_clock() {
  let dir = TempDir::new("film-nested");
  fs::write(dir.join("nested.html"), NESTED_AND_AUTO_DURATION_HTML).unwrap();

  // `auto` has a 1s finite animation + 400ms infinite loop -> lasts 1s; `nested` chains [1s, 3s).
  let gif = dir.takumi(&[
    "nested.html",
    "-o",
    "nested.gif",
    "--width",
    "160",
    "--height",
    "90",
    "--fps",
    "10",
  ]);
  let stderr = String::from_utf8_lossy(&gif.stderr);
  assert!(gif.status.success(), "{stderr}");
  assert!(
    stderr.contains("3.0 s at 10 fps"),
    "expected 3.0s auto duration, got: {stderr}"
  );

  // Nested `.pill` is active at document [1.5s, 2.5s): absent at 1.2s, present at 2.0s, absent at 2.7s.
  for (at, name, expect_pink) in [
    ("1.2s", "before.png", false),
    ("2s", "during.png", true),
    ("2.7s", "after.png", false),
  ] {
    let out = dir.takumi(&[
      "nested.html",
      "-o",
      name,
      "--width",
      "160",
      "--height",
      "90",
      "--at",
      at,
    ]);
    assert!(out.status.success());
    let px = pixel_at(&dir.join(name), 20, 20);
    if expect_pink {
      assert_eq!(px, [236, 72, 153, 255], "{at}");
    } else {
      assert_eq!(px, [17, 17, 17, 255], "{at}");
    }
  }
}

#[test]
fn invalid_or_cyclic_data_start_warns_and_still_renders() {
  let dir = TempDir::new("film-warn");
  fs::write(
    dir.join("bad.html"),
    r#"<!doctype html><style>body{width:80px;height:80px;background:#111}section{width:80px;height:80px;background:#22c55e}</style>
    <body>
      <section id="a" data-start="b" data-duration="1"></section>
      <section id="b" data-start="a" data-duration="1"></section>
    </body>"#,
  )
  .unwrap();

  let out = dir.takumi(&[
    "bad.html", "-o", "out.png", "--width", "80", "--height", "80", "--at", "0s",
  ]);
  let stderr = String::from_utf8_lossy(&out.stderr);
  assert!(out.status.success(), "{stderr}");
  assert!(
    stderr.contains("cyclic `data-start`"),
    "expected cycle warning, got: {stderr}"
  );

  let denied = dir.takumi(&[
    "bad.html",
    "-o",
    "denied.png",
    "--width",
    "80",
    "--height",
    "80",
    "--deny-warnings",
  ]);
  assert_eq!(denied.status.code(), Some(1));
  assert!(!dir.join("denied.png").exists());
}

#[test]
fn film_discovers_images_in_later_scenes_and_encodes_mp4_when_ffmpeg_present() {
  let dir = TempDir::new("film-late-img");
  // Minimal 1x1 red PNG.
  let red_png: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0,
    0, 0, 144, 119, 83, 222, 0, 0, 0, 12, 73, 68, 65, 84, 8, 215, 99, 248, 207, 192, 0, 0, 3, 1, 1,
    0, 24, 221, 141, 176, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
  ];
  fs::write(dir.join("red.png"), red_png).unwrap();
  fs::write(
    dir.join("late.html"),
    r#"<!doctype html><style>*{margin:0;padding:0}body{width:80px;height:80px;background:#000}section,img{width:80px;height:80px;display:block}</style>
    <body>
      <section data-duration="1" style="background:#2563eb"></section>
      <section data-duration="1"><img src="red.png" /></section>
    </body>"#,
  )
  .unwrap();

  let at_late = dir.takumi(&[
    "late.html",
    "-o",
    "late.png",
    "--width",
    "80",
    "--height",
    "80",
    "--at",
    "1.5s",
    "--deny-warnings",
  ]);
  assert!(
    at_late.status.success(),
    "{}",
    String::from_utf8_lossy(&at_late.stderr)
  );
  assert_eq!(pixel_at(&dir.join("late.png"), 40, 40), [255, 0, 0, 255]);

  if std::process::Command::new("ffmpeg")
    .arg("-version")
    .output()
    .is_ok_and(|out| out.status.success())
  {
    let mp4 = dir.takumi(&[
      "late.html",
      "-o",
      "late.mp4",
      "--width",
      "80",
      "--height",
      "80",
      "--fps",
      "10",
      "--deny-warnings",
    ]);
    let stderr = String::from_utf8_lossy(&mp4.stderr);
    assert!(mp4.status.success(), "{stderr}");
    assert!(stderr.contains("2.0 s at 10 fps"), "{stderr}");
    assert!(fs::metadata(dir.join("late.mp4")).unwrap().len() > 256);
  }
}

#[test]
fn pdf_page_images_and_svg_settle_and_respect_at_on_films() {
  let dir = TempDir::new("film-print-and-svg");
  fs::write(dir.join("film.html"), SEQUENTIAL_FILM_HTML).unwrap();

  // Still SVG without --at lands on the final blue scene, while --at 0s lands on the first red scene.
  let svg_settled = dir.takumi(&[
    "film.html",
    "-o",
    "settled.svg",
    "--width",
    "160",
    "--height",
    "90",
  ]);
  assert!(
    svg_settled.status.success(),
    "{}",
    String::from_utf8_lossy(&svg_settled.stderr)
  );
  let svg_at0 = dir.takumi(&[
    "film.html",
    "-o",
    "at0.svg",
    "--width",
    "160",
    "--height",
    "90",
    "--at",
    "0s",
  ]);
  assert!(svg_at0.status.success());
  let settled_svg = fs::read_to_string(dir.join("settled.svg")).unwrap();
  let at0_svg = fs::read_to_string(dir.join("at0.svg")).unwrap();
  assert_ne!(settled_svg, at0_svg);
  assert!(settled_svg.contains("#2563eb") || settled_svg.contains("rgb(37,99,235)"));
  assert!(at0_svg.contains("#dc2626") || at0_svg.contains("rgb(220,38,38)"));

  // Page images without --at settle on the final blue scene; --at 0s renders red; --at 4.5s renders canvas.
  let page_settled = dir.takumi(&["film.html", "-o", "settled-p%d.png"]);
  assert!(
    page_settled.status.success(),
    "{}",
    String::from_utf8_lossy(&page_settled.stderr)
  );
  let page_at0 = dir.takumi(&["film.html", "-o", "at0-p%d.png", "--at", "0s"]);
  assert!(page_at0.status.success());
  let page_past = dir.takumi(&["film.html", "-o", "past-p%d.png", "--at", "4.5s"]);
  assert!(page_past.status.success());
  assert_eq!(
    pixel_at(&dir.join("settled-p1.png"), 80, 60),
    [37, 99, 235, 255]
  );
  assert_eq!(
    pixel_at(&dir.join("at0-p1.png"), 80, 60),
    [220, 38, 38, 255]
  );
  assert_eq!(
    pixel_at(&dir.join("past-p1.png"), 80, 60),
    [16, 16, 16, 255]
  );

  // PDF without --at settles to match --at 4.499s and differs from --at 0s.
  let pdf_settled = dir.takumi(&[
    "film.html",
    "-o",
    "settled.pdf",
    "--creation-date",
    "2027-01-01T00:00:00Z",
  ]);
  assert!(
    pdf_settled.status.success(),
    "{}",
    String::from_utf8_lossy(&pdf_settled.stderr)
  );
  let pdf_at0 = dir.takumi(&[
    "film.html",
    "-o",
    "at0.pdf",
    "--at",
    "0s",
    "--creation-date",
    "2027-01-01T00:00:00Z",
  ]);
  assert!(pdf_at0.status.success());
  let pdf_end = dir.takumi(&[
    "film.html",
    "-o",
    "end.pdf",
    "--at",
    "4499ms",
    "--creation-date",
    "2027-01-01T00:00:00Z",
  ]);
  assert!(pdf_end.status.success());
  let p_settled = fs::read(dir.join("settled.pdf")).unwrap();
  let p_at0 = fs::read(dir.join("at0.pdf")).unwrap();
  let p_end = fs::read(dir.join("end.pdf")).unwrap();
  assert_ne!(p_settled, p_at0);
  assert_eq!(p_settled, p_end);
}

#[test]
fn open_ended_future_element_stays_culled_at_default_still_and_print() {
  let dir = TempDir::new("film-future-open");
  fs::write(
    dir.join("future.html"),
    r#"<!doctype html><style>*{margin:0;padding:0}body{width:80px;height:80px;background:#111}section{width:80px;height:80px;background:#dc2626}</style>
    <body><section data-start="5"></section></body>"#,
  )
  .unwrap();

  // Settled time is 0s because there is no finite end; the element starting at 5s must stay culled.
  let still = dir.takumi(&[
    "future.html",
    "-o",
    "still.png",
    "--width",
    "80",
    "--height",
    "80",
  ]);
  assert!(still.status.success());
  assert_eq!(pixel_at(&dir.join("still.png"), 40, 40), [17, 17, 17, 255]);

  let page = dir.takumi(&["future.html", "-o", "page-%d.png"]);
  assert!(page.status.success());
  assert_eq!(pixel_at(&dir.join("page-1.png"), 60, 60), [17, 17, 17, 255]);
}

#[test]
fn film_discovers_images_in_later_scenes_for_pdf_and_page_images() {
  let dir = TempDir::new("film-print-late-img");
  let red_png: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0,
    0, 0, 144, 119, 83, 222, 0, 0, 0, 12, 73, 68, 65, 84, 8, 215, 99, 248, 207, 192, 0, 0, 3, 1, 1,
    0, 24, 221, 141, 176, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
  ];
  fs::write(dir.join("red.png"), red_png).unwrap();
  fs::write(
    dir.join("late.html"),
    r#"<!doctype html><style>@page{margin:0}*{margin:0;padding:0}body{width:80px;height:80px;background:#000}section,img{width:80px;height:80px;display:block}</style>
    <body>
      <section data-duration="1" style="background:#2563eb"></section>
      <section data-duration="1"><img src="red.png" /></section>
    </body>"#,
  )
  .unwrap();

  let page = dir.takumi(&["late.html", "-o", "page-%d.png", "--deny-warnings"]);
  assert!(
    page.status.success(),
    "{}",
    String::from_utf8_lossy(&page.stderr)
  );
  assert_eq!(pixel_at(&dir.join("page-1.png"), 40, 40), [255, 0, 0, 255]);
}

#[test]
fn pdf_and_page_images_with_fixed_badge_settle_to_final_scene() {
  let dir = TempDir::new("film-fixed-badge-print");
  fs::write(
    dir.join("film.html"),
    r#"<!doctype html><style>
      @page { size: 120px 80px; margin: 0; }
      * { margin: 0; padding: 0; box-sizing: border-box; }
      body { width: 120px; height: 80px; background: #000000; }
      .scene-a { width: 120px; height: 40px; background: #ef4444; }
      .scene-b { width: 120px; height: 40px; background: #22c55e; }
      .badge { position: fixed; right: 0; bottom: 0; width: 20px; height: 20px; background: #2563eb; }
    </style><body>
      <section class="scene-a" data-duration="2"></section>
      <section class="scene-b" data-duration="2"></section>
      <div class="badge"></div>
    </body>"#,
  )
  .unwrap();

  // Default page image must settle to scene B (green) at the top, not scene A (red) + scene B.
  let page = dir.takumi(&["film.html", "-o", "page-%d.png"]);
  assert!(
    page.status.success(),
    "{}",
    String::from_utf8_lossy(&page.stderr)
  );
  let top = pixel_at(&dir.join("page-1.png"), 20, 15);
  assert!(
    top[1] > 170 && top[0] < 80,
    "expected settled green scene B at top, got {top:?}"
  );
  let corner = pixel_at(&dir.join("page-1.png"), 110, 70);
  assert!(
    corner[2] > 180 && corner[0] < 80,
    "expected fixed blue badge in corner, got {corner:?}"
  );

  // Default PDF must match --at 3999ms and differ from --at 0.
  for (name, extra) in [
    ("settled.pdf", &[][..]),
    ("at0.pdf", &["--at", "0ms"][..]),
    ("end.pdf", &["--at", "3999ms"][..]),
  ] {
    let mut args = vec![
      "film.html",
      "-o",
      name,
      "--creation-date",
      "2027-01-01T00:00:00Z",
    ];
    args.extend_from_slice(extra);
    let out = dir.takumi(&args);
    assert!(
      out.status.success(),
      "{}",
      String::from_utf8_lossy(&out.stderr)
    );
  }
  let p_settled = fs::read(dir.join("settled.pdf")).unwrap();
  let p_at0 = fs::read(dir.join("at0.pdf")).unwrap();
  let p_end = fs::read(dir.join("end.pdf")).unwrap();
  assert_ne!(p_settled, p_at0);
  assert_eq!(p_settled, p_end);
}

#[test]
fn pseudo_element_animation_infers_scene_duration_in_film() {
  let dir = TempDir::new("film-pseudo-duration");
  fs::write(
    dir.join("film.html"),
    r#"<!doctype html><style>
      * { margin: 0; padding: 0; }
      body { width: 80px; height: 80px; background: #000; }
      @keyframes grow { from { opacity: 0.2; } to { opacity: 1; } }
      .a { width: 80px; height: 80px; background: #ef4444; }
      .a::before { content: ""; display: block; width: 10px; height: 10px; animation: grow 2s linear forwards; }
      .b { width: 80px; height: 80px; background: #22c55e; }
    </style><body>
      <section class="a" data-start="0"></section>
      <section class="b" data-duration="1"></section>
    </body>"#,
  )
  .unwrap();

  let at_1s = dir.takumi(&[
    "film.html",
    "-o",
    "at1.png",
    "--at",
    "1s",
    "--width",
    "80",
    "--height",
    "80",
  ]);
  assert!(at_1s.status.success());
  let p1 = pixel_at(&dir.join("at1.png"), 40, 40);
  assert!(
    p1[0] > 180 && p1[1] < 100,
    "expected red scene A at 1s, got {p1:?}"
  );

  let at_2500 = dir.takumi(&[
    "film.html",
    "-o",
    "at25.png",
    "--at",
    "2500ms",
    "--width",
    "80",
    "--height",
    "80",
  ]);
  assert!(at_2500.status.success());
  let p25 = pixel_at(&dir.join("at25.png"), 40, 40);
  assert!(
    p25[1] > 170 && p25[0] < 80,
    "expected green scene B at 2.5s, got {p25:?}"
  );
}

#[test]
fn contact_sheet_keeps_inclusive_endpoint_when_css_animation_outlasts_timed_element() {
  let dir = TempDir::new("film-sheet-inclusive-end");
  fs::write(
    dir.join("film.html"),
    r#"<!doctype html><style>
      * { margin: 0; padding: 0; }
      @keyframes flip {
        0%, 99.9% { background: #ef4444; }
        100% { background: #22c55e; }
      }
      body { width: 120px; height: 80px; animation: flip 1s linear forwards; }
      .flash { width: 10px; height: 10px; background: #2563eb; }
    </style><body>
      <div class="flash" data-duration="100ms"></div>
    </body>"#,
  )
  .unwrap();

  let sheet = dir.takumi(&[
    "film.html",
    "-o",
    "sheet.png",
    "--sheet",
    "2",
    "--width",
    "120",
    "--height",
    "80",
  ]);
  assert!(
    sheet.status.success(),
    "{}",
    String::from_utf8_lossy(&sheet.stderr)
  );
  // Tile #2 is on the right half of the 2-column sheet and must sample 1000ms (green), not 999ms (red).
  let bytes = fs::read(dir.join("sheet.png")).unwrap();
  let Ok(ImageSource::Bitmap(picture)) = ImageSource::from_bytes(&bytes) else {
    panic!("expected PNG bitmap for sheet.png");
  };
  let (w, h) = (picture.width(), picture.height());
  let right_tile = pixel_at(&dir.join("sheet.png"), w * 3 / 4, h / 2);
  assert!(
    right_tile[1] > 170 && right_tile[0] < 80,
    "expected green final tile at 1000ms, got {right_tile:?} (sheet {w}x{h})"
  );
}

#[test]
fn timed_section_runs_starting_style_transition_on_local_clock_and_infers_duration() {
  let dir = TempDir::new("film-starting-style");
  fs::write(
    dir.join("scene.html"),
    r#"<!doctype html><style>
      * { margin: 0; padding: 0; }
      body { width: 80px; height: 80px; background: #000; }
      section {
        width: 80px;
        height: 80px;
        background: #ff0000;
        opacity: 1;
        transition: opacity 400ms linear;
        @starting-style { opacity: 0; }
      }
    </style>
    <body><section data-start="1" data-duration="1"></section></body>"#,
  )
  .unwrap();

  for (at, out) in [
    ("0.5s", "before.png"),
    ("1s", "enter.png"),
    ("1.2s", "mid.png"),
    ("1.5s", "settled.png"),
  ] {
    let run = dir.takumi(&[
      "scene.html",
      "-o",
      out,
      "--width",
      "80",
      "--height",
      "80",
      "--at",
      at,
    ]);
    assert!(
      run.status.success(),
      "{at}: {}",
      String::from_utf8_lossy(&run.stderr)
    );
  }

  assert_eq!(pixel_at(&dir.join("before.png"), 40, 40), [0, 0, 0, 255]);
  assert_eq!(pixel_at(&dir.join("enter.png"), 40, 40), [0, 0, 0, 255]);
  let mid = pixel_at(&dir.join("mid.png"), 40, 40);
  assert!(
    mid[0] >= 120 && mid[0] <= 136 && mid[1] == 0 && mid[2] == 0,
    "mid={mid:?}"
  );
  assert_eq!(pixel_at(&dir.join("settled.png"), 40, 40), [255, 0, 0, 255]);

  // Omitted data-duration infers length from the section's @starting-style transition,
  // so default still rendering settles at the end of the entry transition.
  fs::write(
    dir.join("inferred.html"),
    r#"<!doctype html><style>
      * { margin: 0; padding: 0; }
      body { width: 80px; height: 80px; background: #000; }
      section {
        width: 80px;
        height: 80px;
        background: #ff0000;
        opacity: 1;
        transition: opacity 500ms linear;
        @starting-style { opacity: 0; }
      }
    </style>
    <body><section data-start="0.5"></section></body>"#,
  )
  .unwrap();

  let still = dir.takumi(&[
    "inferred.html",
    "-o",
    "inferred.png",
    "--width",
    "80",
    "--height",
    "80",
  ]);
  assert!(
    still.status.success(),
    "{}",
    String::from_utf8_lossy(&still.stderr)
  );
  let inferred = pixel_at(&dir.join("inferred.png"), 40, 40);
  assert!(
    inferred[0] >= 250 && inferred[1] == 0 && inferred[2] == 0,
    "inferred={inferred:?}"
  );
}
