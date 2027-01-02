//! Tests for animated image output (GIF, APNG, WebP), `--at` frame sampling, timeline
//! auto-duration, settled still defaults, and flag validation.

use std::fs;

use crate::common::TempDir;

const SLIDE_HTML: &str = r#"<!doctype html>
<html>
<head>
<style>
  * { margin: 0; padding: 0; }
  body { width: 160px; height: 90px; background: #101820; position: relative; overflow: hidden; }
  .box {
    position: absolute; top: 20px; left: 0; width: 40px; height: 50px;
    background: #ff5500;
    animation: slide 1s linear forwards;
  }
  @keyframes slide {
    from { transform: translateX(0px); background: #ff5500; }
    to { transform: translateX(100px); background: #00aaff; }
  }
</style>
</head>
<body><div class="box"></div></body>
</html>"#;

const INFINITE_ALTERNATE_HTML: &str = r#"<!doctype html>
<html>
<head>
<style>
  * { margin: 0; padding: 0; }
  body { width: 120px; height: 80px; background: #0f172a; }
  .dot {
    width: 30px; height: 30px; background: #38bdf8;
    animation: pulse 500ms ease-in-out infinite alternate;
  }
  @keyframes pulse {
    from { transform: translateX(0px); }
    to { transform: translateX(60px); }
  }
</style>
</head>
<body><div class="dot"></div></body>
</html>"#;

const DELAYED_HTML: &str = r#"<!doctype html>
<html>
<head>
<style>
  * { margin: 0; padding: 0; }
  body { width: 120px; height: 80px; background: #111; }
  .bar {
    width: 40px; height: 40px; background: #22c55e;
    animation: move 500ms linear 300ms forwards;
  }
  @keyframes move {
    from { transform: translateX(0px); }
    to { transform: translateX(60px); }
  }
</style>
</head>
<body><div class="bar"></div></body>
</html>"#;

const FADE_IN_PAGE_HTML: &str = r#"<!doctype html>
<html>
<head>
<style>
  * { margin: 0; padding: 0; }
  body { width: 200px; height: 120px; background: #0b1020; display: flex; flex-direction: column; gap: 8px; padding: 12px; }
  .headline {
    width: 140px; height: 28px; background: #38bdf8;
    opacity: 0;
    animation: fade-in 600ms ease-out forwards;
  }
  .dismissed {
    width: 140px; height: 28px; background: #f43f5e;
    animation: fade-out 400ms linear forwards;
  }
  .pulse {
    width: 60px; height: 20px; background: #22c55e;
    animation: sway 1000ms linear infinite;
  }
  @keyframes fade-in {
    from { opacity: 0; }
    to { opacity: 1; }
  }
  @keyframes fade-out {
    from { opacity: 1; }
    to { opacity: 0; }
  }
  @keyframes sway {
    0% { transform: translateX(0px); }
    50% { transform: translateX(80px); }
    100% { transform: translateX(0px); }
  }
</style>
</head>
<body>
  <div class="headline"></div>
  <div class="dismissed"></div>
  <div class="pulse"></div>
</body>
</html>"#;

#[test]
fn at_flag_samples_different_frames_for_png_webp_and_svg() {
  let dir = TempDir::new("anim-at");
  fs::write(dir.join("slide.html"), SLIDE_HTML).unwrap();

  for ext in ["png", "webp", "svg"] {
    let f0 = format!("t0.{ext}");
    let f1 = format!("t1.{ext}");
    let out0 = dir.takumi(&[
      "slide.html",
      "-o",
      &f0,
      "--width",
      "160",
      "--height",
      "90",
      "--at",
      "0s",
    ]);
    let out1 = dir.takumi(&[
      "slide.html",
      "-o",
      &f1,
      "--width",
      "160",
      "--height",
      "90",
      "--at",
      "1s",
    ]);
    assert!(
      out0.status.success(),
      "{ext} 0s: {}",
      String::from_utf8_lossy(&out0.stderr)
    );
    assert!(
      out1.status.success(),
      "{ext} 1s: {}",
      String::from_utf8_lossy(&out1.stderr)
    );
    let b0 = fs::read(dir.join(&f0)).unwrap();
    let b1 = fs::read(dir.join(&f1)).unwrap();
    assert_ne!(b0, b1, "{ext} at 0s and 1s should differ");
  }
}

#[test]
fn renders_animated_gif_apng_and_webp_with_auto_duration_and_summary() {
  let dir = TempDir::new("anim-builtin");
  fs::write(dir.join("slide.html"), SLIDE_HTML).unwrap();

  for (ext, magic, extra) in [
    ("gif", b"GIF89a" as &[u8], None),
    ("apng", b"\x89PNG" as &[u8], Some(&b"acTL"[..])),
    ("webp", b"RIFF" as &[u8], Some(&b"ANIM"[..])),
  ] {
    let out_name = format!("out.{ext}");
    let output = dir.takumi(&[
      "slide.html",
      "-o",
      &out_name,
      "--width",
      "160",
      "--height",
      "90",
      "--fps",
      "10",
    ]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{ext}: {stderr}");
    assert!(
      stderr
        .trim()
        .starts_with(&format!("wrote {out_name} (160x90, 1.0 s at 10 fps, ")),
      "{ext}: {stderr}"
    );
    let bytes = fs::read(dir.join(&out_name)).unwrap();
    assert!(bytes.starts_with(magic), "{ext} magic mismatch");
    if let Some(marker) = extra {
      assert!(
        bytes.windows(marker.len()).any(|w| w == marker),
        "{ext} missing animation chunk"
      );
    }
  }

  let quiet = dir.takumi(&[
    "-q",
    "slide.html",
    "-o",
    "quiet.gif",
    "--width",
    "160",
    "--height",
    "90",
    "--fps",
    "10",
  ]);
  assert!(quiet.status.success());
  assert!(
    quiet.stderr.is_empty(),
    "{}",
    String::from_utf8_lossy(&quiet.stderr)
  );
}

#[test]
fn auto_duration_uses_two_cycles_for_infinite_alternate() {
  let dir = TempDir::new("anim-infinite-alt");
  fs::write(dir.join("pulse.html"), INFINITE_ALTERNATE_HTML).unwrap();

  let output = dir.takumi(&[
    "pulse.html",
    "-o",
    "pulse.gif",
    "--width",
    "120",
    "--height",
    "80",
    "--fps",
    "10",
  ]);
  let stderr = String::from_utf8_lossy(&output.stderr);
  assert!(output.status.success(), "{stderr}");
  // 500ms infinite alternate -> 1.0 s full cycle at 10 fps.
  assert!(
    stderr.contains("wrote pulse.gif (120x80, 1.0 s at 10 fps, "),
    "{stderr}"
  );
}

#[test]
fn from_and_to_slice_timeline_and_deduplicate_quiet_tail() {
  let dir = TempDir::new("anim-range");
  fs::write(dir.join("delayed.html"), DELAYED_HTML).unwrap();

  let output = dir.takumi(&[
    "delayed.html",
    "-o",
    "clip.apng",
    "--width",
    "120",
    "--height",
    "80",
    "--from",
    "200ms",
    "--to",
    "1.5s",
    "--fps",
    "10",
    "--log",
    "info",
  ]);
  let stderr = String::from_utf8_lossy(&output.stderr);
  assert!(output.status.success(), "{stderr}");
  assert!(
    stderr.contains("wrote clip.apng (120x80, 1.3 s at 10 fps, "),
    "{stderr}"
  );
  let bytes = fs::read(dir.join("clip.apng")).unwrap();
  assert!(bytes.starts_with(b"\x89PNG"));
  assert!(bytes.windows(4).any(|w| w == b"acTL"));

  let from_zero = dir.takumi(&[
    "delayed.html",
    "-o",
    "zero.apng",
    "--width",
    "120",
    "--height",
    "80",
    "--duration",
    "1.3s",
    "--fps",
    "10",
  ]);
  assert!(
    from_zero.status.success(),
    "{}",
    String::from_utf8_lossy(&from_zero.stderr)
  );
  let zero_bytes = fs::read(dir.join("zero.apng")).unwrap();
  assert_ne!(
    bytes, zero_bytes,
    "--from 200ms must stream shifted frames rather than starting at 0ms"
  );
}

#[test]
fn stdout_apng_streams_valid_animated_png_without_stderr_summary() {
  let dir = TempDir::new("anim-stdout-apng");
  fs::write(dir.join("slide.html"), SLIDE_HTML).unwrap();

  let output = dir.takumi(&[
    "slide.html",
    "-o",
    "-",
    "--format",
    "apng",
    "--width",
    "160",
    "--height",
    "90",
    "--fps",
    "10",
    "--duration",
    "500ms",
  ]);
  assert!(
    output.status.success(),
    "{}",
    String::from_utf8_lossy(&output.stderr)
  );
  assert!(output.stdout.starts_with(b"\x89PNG"));
  assert!(output.stdout.windows(4).any(|w| w == b"acTL"));
  assert!(
    output.stderr.is_empty(),
    "{}",
    String::from_utf8_lossy(&output.stderr)
  );
}

#[test]
fn webp_stays_still_by_default_even_on_animated_pages_until_timeline_flag_is_passed() {
  let dir = TempDir::new("anim-webp-still-default");
  fs::write(dir.join("slide.html"), SLIDE_HTML).unwrap();

  let still = dir.takumi(&[
    "slide.html",
    "-o",
    "still.webp",
    "--width",
    "160",
    "--height",
    "90",
  ]);
  let still_err = String::from_utf8_lossy(&still.stderr);
  assert!(still.status.success(), "{still_err}");
  assert!(!still_err.contains("warning:"), "{still_err}");
  assert!(
    still_err.trim().starts_with("wrote still.webp (160x90, "),
    "{still_err}"
  );
  let still_bytes = fs::read(dir.join("still.webp")).unwrap();
  assert!(still_bytes.starts_with(b"RIFF"));
  assert!(!still_bytes.windows(4).any(|w| w == b"ANIM"));

  let anim = dir.takumi(&[
    "slide.html",
    "-o",
    "anim.webp",
    "--width",
    "160",
    "--height",
    "90",
    "--fps",
    "10",
  ]);
  let anim_err = String::from_utf8_lossy(&anim.stderr);
  assert!(anim.status.success(), "{anim_err}");
  assert!(
    anim_err
      .trim()
      .starts_with("wrote anim.webp (160x90, 1.0 s at 10 fps, "),
    "{anim_err}"
  );
  let anim_bytes = fs::read(dir.join("anim.webp")).unwrap();
  assert!(anim_bytes.starts_with(b"RIFF"));
  assert!(anim_bytes.windows(4).any(|w| w == b"ANIM"));
}

#[test]
fn rejects_missing_animation_and_invalid_flag_combinations() {
  let dir = TempDir::new("anim-errors");
  fs::write(
    dir.join("static.html"),
    "<div style='width:80px;height:40px;background:red'></div>",
  )
  .unwrap();
  fs::write(dir.join("slide.html"), SLIDE_HTML).unwrap();

  let cases: &[(&[&str], &str)] = &[
    (
      &["static.html", "-o", "out.gif"],
      "no running CSS animation",
    ),
    (
      &["slide.html", "-o", "out.gif", "--fps", "60"],
      "too high for `.gif`",
    ),
    (
      &["slide.html", "-o", "out.apng", "--fps", "100"],
      "too high for `.apng`",
    ),
    (
      &[
        "slide.html",
        "-o",
        "out.gif",
        "--duration",
        "1s",
        "--to",
        "2s",
      ],
      "not both",
    ),
    (
      &["slide.html", "-o", "out.png", "--duration", "1s"],
      "belongs to animated or video output",
    ),
    (
      &["slide.html", "-o", "out.gif", "--at", "500ms"],
      "writes one still frame",
    ),
    (
      &[
        "slide.html",
        "-o",
        "out.webp",
        "--at",
        "500ms",
        "--fps",
        "24",
      ],
      "cannot be combined",
    ),
    (
      &["slide.html", "-o", "out.gif", "--selector", ".box"],
      "still raster images",
    ),
    (
      &[
        "slide.html",
        "-o",
        "out.webp",
        "--fps",
        "10",
        "--selector",
        ".box",
      ],
      "still raster images",
    ),
    (
      &["slide.html", "-o", "out.png", "--at", "1.5"],
      "not a time",
    ),
  ];

  for (args, expected) in cases {
    let output = dir.takumi(args);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{args:?}: {stderr}");
    assert!(stderr.contains(expected), "{args:?}: {stderr}");
  }
}

#[test]
fn still_picture_and_pdf_default_to_end_of_finite_animations_with_endless_at_period_start() {
  let dir = TempDir::new("anim-settled-default");
  fs::write(dir.join("fade.html"), FADE_IN_PAGE_HTML).unwrap();

  let settled = dir.takumi(&[
    "fade.html",
    "-o",
    "default.png",
    "--width",
    "200",
    "--height",
    "120",
  ]);
  let at_zero = dir.takumi(&[
    "fade.html",
    "-o",
    "at0.png",
    "--width",
    "200",
    "--height",
    "120",
    "--at",
    "0s",
  ]);
  let at_one = dir.takumi(&[
    "fade.html",
    "-o",
    "at1.png",
    "--width",
    "200",
    "--height",
    "120",
    "--at",
    "1s",
  ]);
  let at_mid = dir.takumi(&[
    "fade.html",
    "-o",
    "at600ms.png",
    "--width",
    "200",
    "--height",
    "120",
    "--at",
    "600ms",
  ]);
  for out in [&settled, &at_zero, &at_one, &at_mid] {
    assert!(
      out.status.success(),
      "{}",
      String::from_utf8_lossy(&out.stderr)
    );
  }

  let b_default = fs::read(dir.join("default.png")).unwrap();
  let b_zero = fs::read(dir.join("at0.png")).unwrap();
  let b_one = fs::read(dir.join("at1.png")).unwrap();
  let b_mid = fs::read(dir.join("at600ms.png")).unwrap();

  assert_ne!(b_default, b_zero, "default PNG should not draw at t=0");
  assert_ne!(
    b_default, b_mid,
    "default PNG should align endless animation to start of period"
  );
  assert_eq!(b_default, b_one, "default PNG should match t=1s");

  let pdf_default = dir.takumi(&[
    "fade.html",
    "-o",
    "default.pdf",
    "--creation-date",
    "2027-01-01T00:00:00Z",
  ]);
  let pdf_zero = dir.takumi(&[
    "fade.html",
    "-o",
    "at0.pdf",
    "--at",
    "0s",
    "--creation-date",
    "2027-01-01T00:00:00Z",
  ]);
  let pdf_one = dir.takumi(&[
    "fade.html",
    "-o",
    "at1.pdf",
    "--at",
    "1s",
    "--creation-date",
    "2027-01-01T00:00:00Z",
  ]);
  for out in [&pdf_default, &pdf_zero, &pdf_one] {
    assert!(
      out.status.success(),
      "{}",
      String::from_utf8_lossy(&out.stderr)
    );
  }
  let p_default = fs::read(dir.join("default.pdf")).unwrap();
  let p_zero = fs::read(dir.join("at0.pdf")).unwrap();
  let p_one = fs::read(dir.join("at1.pdf")).unwrap();
  assert!(p_default.starts_with(b"%PDF"));
  assert_ne!(
    p_default, p_zero,
    "default PDF should settle finite animations"
  );
  assert_eq!(p_default, p_one, "default PDF should match --at 1s");
}

#[test]
fn streaming_animation_failure_preserves_existing_file() {
  let dir = TempDir::new("anim-preserve");
  fs::write(dir.join("static.html"), "<div>hello</div>").unwrap();
  let target = dir.join("existing.gif");
  fs::write(&target, b"SENTINEL-GIF").unwrap();

  let out = dir.takumi(&[
    "static.html",
    "-o",
    "existing.gif",
    "--duration",
    "1s",
    "--width",
    "9000",
    "--height",
    "9000",
  ]);
  assert!(
    !out.status.success(),
    "expected oversized frame error: {}",
    String::from_utf8_lossy(&out.stderr)
  );
  assert_eq!(fs::read(&target).unwrap(), b"SENTINEL-GIF");
  for entry in fs::read_dir(dir.join(".")).unwrap() {
    let name = entry.unwrap().file_name().to_string_lossy().into_owned();
    assert!(!name.contains(".takumi-tmp-"), "leftover temp file: {name}");
  }
}

#[test]
fn pdf_default_settles_animation_defined_inside_media_print() {
  let dir = TempDir::new("anim-pdf-print");
  let html = r#"<!doctype html>
<html>
<head>
<style>
  @keyframes reveal {
    from { opacity: 0; }
    to { opacity: 1; }
  }
  .banner {
    width: 240px;
    height: 80px;
    background: #dc2626;
    color: #ffffff;
    font-size: 24px;
  }
  @media print {
    .banner {
      animation: reveal 600ms linear forwards;
    }
  }
</style>
</head>
<body><div class="banner">PRINT READY</div></body>
</html>"#;
  fs::write(dir.join("print.html"), html).unwrap();

  let settled = dir.takumi(&["print.html", "-o", "settled.pdf"]);
  assert!(
    settled.status.success(),
    "{}",
    String::from_utf8_lossy(&settled.stderr)
  );
  let at_zero = dir.takumi(&["print.html", "-o", "zero.pdf", "--at", "0s"]);
  assert!(
    at_zero.status.success(),
    "{}",
    String::from_utf8_lossy(&at_zero.stderr)
  );

  let settled_bytes = fs::read(dir.join("settled.pdf")).unwrap();
  let zero_bytes = fs::read(dir.join("zero.pdf")).unwrap();
  assert!(settled_bytes.starts_with(b"%PDF-"));
  assert_ne!(
    settled_bytes, zero_bytes,
    "PDF default should settle `@media print` animations instead of sampling at 0ms"
  );
}

#[test]
fn unresolved_animation_name_is_rejected_and_delayed_zero_duration_forwards_settles() {
  let dir = TempDir::new("anim-core-owner");

  // 1. Animation referencing missing keyframes must be ignored instead of producing a static clip.
  let missing_html = r#"<!doctype html>
<html>
<head><style>.box { width: 80px; height: 80px; background: #2563eb; animation: missing 10s linear; }</style></head>
<body><div class="box"></div></body>
</html>"#;
  fs::write(dir.join("missing.html"), missing_html).unwrap();
  let missing_out = dir.takumi(&[
    "missing.html",
    "-o",
    "missing.gif",
    "--width",
    "80",
    "--height",
    "80",
  ]);
  assert!(!missing_out.status.success());
  let missing_err = String::from_utf8_lossy(&missing_out.stderr);
  assert!(
    missing_err.contains("no running CSS animation"),
    "{missing_err}"
  );

  // 2. Delayed zero-duration forwards animation (`show 0s 1s forwards`) settles at 1s for stills
  // and resolves auto-duration to 1s for animated outputs.
  let snap_html = r#"<!doctype html>
<html>
<head>
<style>
  * { margin: 0; padding: 0; }
  body { width: 80px; height: 80px; background: #ffffff; }
  .box {
    width: 80px;
    height: 80px;
    background: #16a34a;
    opacity: 0;
    animation: show 0s 1s forwards;
  }
  @keyframes show { to { opacity: 1; } }
</style>
</head>
<body><div class="box"></div></body>
</html>"#;
  fs::write(dir.join("snap.html"), snap_html).unwrap();

  let at_zero = dir.takumi(&[
    "snap.html",
    "-o",
    "zero.png",
    "--width",
    "80",
    "--height",
    "80",
    "--at",
    "0s",
  ]);
  assert!(
    at_zero.status.success(),
    "{}",
    String::from_utf8_lossy(&at_zero.stderr)
  );
  let settled = dir.takumi(&[
    "snap.html",
    "-o",
    "settled.png",
    "--width",
    "80",
    "--height",
    "80",
  ]);
  assert!(
    settled.status.success(),
    "{}",
    String::from_utf8_lossy(&settled.stderr)
  );
  assert_ne!(
    fs::read(dir.join("zero.png")).unwrap(),
    fs::read(dir.join("settled.png")).unwrap(),
    "default still should settle after the 1s delay of `show 0s 1s forwards`"
  );

  let apng = dir.takumi(&[
    "snap.html",
    "-o",
    "snap.apng",
    "--width",
    "80",
    "--height",
    "80",
    "--fps",
    "10",
  ]);
  let apng_err = String::from_utf8_lossy(&apng.stderr);
  assert!(apng.status.success(), "{apng_err}");
  assert!(apng_err.contains("1.0 s at 10 fps"), "{apng_err}");

  // 3. Built-in theme keyframes (such as Tailwind's `spin`) resolve without an explicit @keyframes rule.
  let theme_html = r#"<!doctype html>
<html>
<head><style>.box { width: 80px; height: 80px; background: #2563eb; animation: spin 1s linear infinite; }</style></head>
<body><div class="box"></div></body>
</html>"#;
  fs::write(dir.join("theme.html"), theme_html).unwrap();
  let theme_apng = dir.takumi(&[
    "theme.html",
    "-o",
    "theme.apng",
    "--width",
    "80",
    "--height",
    "80",
    "--fps",
    "10",
  ]);
  let theme_err = String::from_utf8_lossy(&theme_apng.stderr);
  assert!(theme_apng.status.success(), "{theme_err}");
  assert!(theme_err.contains("1.0 s at 10 fps"), "{theme_err}");

  // 4. `show 1.00001ms step-end 999ms forwards` stays in Active at 1000ms under f32 arithmetic;
  // default still must settle in After (1001ms) so the element is visible.
  let f32_edge_html = r#"<!doctype html>
<html>
<head>
<style>
  * { margin: 0; padding: 0; }
  body { width: 80px; height: 80px; background: #ffffff; }
  .box {
    width: 80px;
    height: 80px;
    background: #16a34a;
    opacity: 0;
    animation: show 1.00001ms step-end 999ms forwards;
  }
  @keyframes show { to { opacity: 1; } }
</style>
</head>
<body><div class="box"></div></body>
</html>"#;
  fs::write(dir.join("f32-edge.html"), f32_edge_html).unwrap();

  let edge_1000 = dir.takumi(&[
    "f32-edge.html",
    "-o",
    "edge-1000.png",
    "--width",
    "80",
    "--height",
    "80",
    "--at",
    "1000ms",
  ]);
  let edge_1001 = dir.takumi(&[
    "f32-edge.html",
    "-o",
    "edge-1001.png",
    "--width",
    "80",
    "--height",
    "80",
    "--at",
    "1001ms",
  ]);
  let edge_default = dir.takumi(&[
    "f32-edge.html",
    "-o",
    "edge-default.png",
    "--width",
    "80",
    "--height",
    "80",
  ]);
  for out in [&edge_1000, &edge_1001, &edge_default] {
    assert!(
      out.status.success(),
      "{}",
      String::from_utf8_lossy(&out.stderr)
    );
  }
  let b1000 = fs::read(dir.join("edge-1000.png")).unwrap();
  let b1001 = fs::read(dir.join("edge-1001.png")).unwrap();
  let bdef = fs::read(dir.join("edge-default.png")).unwrap();
  assert_ne!(b1000, b1001, "1000ms is still Active while 1001ms is After");
  assert_eq!(bdef, b1001, "default still must land in After (opacity: 1)");
}
