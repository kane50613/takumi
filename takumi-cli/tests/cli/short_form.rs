//! Tests the unified root CLI (`takumi <input> -o <output>`), flag ownership, mistakes, and
//! `.svg` input handling.

use std::{
  fs,
  io::Write,
  process::{Command, Stdio},
};

use crate::common::TempDir;

#[test]
fn renders_png_pdf_and_svg_at_the_root() {
  let dir = TempDir::new("root-formats");
  fs::write(dir.join("page.html"), "<p>Hello</p>").unwrap();

  for (ext, magic) in [
    ("png", b"\x89PNG" as &[u8]),
    ("pdf", b"%PDF"),
    ("svg", b"<svg"),
  ] {
    let out = format!("out.{ext}");
    let output = dir.takumi(&["page.html", "-o", &out]);
    assert!(
      output.status.success(),
      "{ext}: {}",
      String::from_utf8_lossy(&output.stderr)
    );
    let bytes = fs::read(dir.join(&out)).unwrap();
    assert!(bytes.starts_with(magic), "{ext} did not start with magic");
  }
}

#[test]
fn accepts_flags_before_or_after_the_input() {
  let dir = TempDir::new("root-flag-order");
  fs::write(dir.join("page.html"), "<div style='height:40px'>Hi</div>").unwrap();

  for args in [
    &["--width", "320", "page.html", "-o", "a.png"][..],
    &["-o", "b.png", "page.html", "--width", "320"][..],
  ] {
    let output = dir.takumi(args);
    assert!(
      output.status.success(),
      "{args:?}: {}",
      String::from_utf8_lossy(&output.stderr)
    );
  }
}

#[test]
fn stdin_renders_pdf_with_format_flag() {
  let mut child = Command::new(env!("CARGO_BIN_EXE_takumi"))
    .args(["-", "-o", "-", "--format", "pdf"])
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .expect("runs takumi");

  child
    .stdin
    .take()
    .unwrap()
    .write_all(b"<p>From stdin</p>")
    .unwrap();
  let output = child.wait_with_output().unwrap();
  assert!(
    output.status.success(),
    "{}",
    String::from_utf8_lossy(&output.stderr)
  );
  assert!(output.stdout.starts_with(b"%PDF"));
}

#[test]
fn rejects_flags_for_another_format() {
  let cases = [
    (
      &["page.html", "-o", "out.png", "--margin", "2cm"][..],
      "belongs to PDF output",
    ),
    (
      &["page.html", "-o", "out.pdf", "--width", "800"][..],
      "belongs to image output",
    ),
    (
      &["page.html", "-o", "out.svg", "--dpr", "2"][..],
      "applies to raster images",
    ),
    (
      &["page.html", "-o", "out.svg", "--selector", ".card"][..],
      "applies to raster images",
    ),
  ];

  for (args, expected) in cases {
    let output = Command::new(env!("CARGO_BIN_EXE_takumi"))
      .args(args)
      .output()
      .expect("runs takumi");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{args:?}: {stderr}");
    assert!(stderr.contains(expected), "{args:?}: {stderr}");
  }
}

#[test]
fn removed_image_and_pdf_commands_fail_with_one_line() {
  for (args, expected) in [
    (
      &["image", "a.html", "-o", "a.png"][..],
      "error: `takumi image` was removed. Run `takumi a.html -o a.png`.",
    ),
    (
      &["pdf", "a.html", "-o", "a.pdf", "--margin", "2cm"][..],
      "error: `takumi pdf` was removed. Run `takumi a.html -o a.pdf --margin 2cm`.",
    ),
  ] {
    let output = Command::new(env!("CARGO_BIN_EXE_takumi"))
      .args(args)
      .output()
      .expect("runs takumi");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert_eq!(stderr.trim(), expected);
    assert_eq!(stderr.lines().count(), 1, "{stderr}");
  }
}

#[test]
fn common_flag_mistakes_name_the_right_flag() {
  for (wrong, right) in [
    ("--landscape", "--page \"A4 landscape\""),
    ("--scale", "--dpr <n>"),
    ("--page-size", "--page <size>"),
    ("--size", "--page <size>"),
    ("--fonts", "--font <file or dir>"),
    ("--font-dir", "--font <file or dir>"),
    ("--strict", "--deny-warnings"),
    ("--transparent", "transparent"),
    ("-w", "--width"),
  ] {
    let output = Command::new(env!("CARGO_BIN_EXE_takumi"))
      .args(["page.html", "-o", "page.pdf", wrong])
      .output()
      .expect("runs takumi");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{wrong}: {stderr}");
    assert!(stderr.contains(right), "{wrong}: {stderr}");
  }

  let render_sub = Command::new(env!("CARGO_BIN_EXE_takumi"))
    .args(["render", "card.html", "-o", "card.png"])
    .output()
    .expect("runs takumi");
  let stderr = String::from_utf8_lossy(&render_sub.stderr);
  assert_eq!(render_sub.status.code(), Some(2), "{stderr}");
  assert!(stderr.contains("takumi card.html -o card.png"), "{stderr}");
  assert!(stderr.contains("takumi render"), "{stderr}");
}

#[test]
fn rejects_known_non_html_input_extensions() {
  let dir = TempDir::new("non-html");
  for name in ["card.tsx", "notes.md", "photo.png"] {
    fs::write(dir.join(name), "export default function Card() {}").unwrap();
    let output = dir.takumi(&[name, "-o", "out.png"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{name}: {stderr}");
    assert!(stderr.contains(".html"), "{name}: {stderr}");
    if name == "card.tsx" {
      assert!(stderr.contains("takumi-js"), "{stderr}");
    }
  }
}

#[test]
fn bare_unknown_word_lists_commands_and_suggests_dot_slash() {
  let output = Command::new(env!("CARGO_BIN_EXE_takumi"))
    .args(["bogus", "-o", "out.png"])
    .output()
    .expect("runs takumi");
  let stderr = String::from_utf8_lossy(&output.stderr);
  assert_eq!(output.status.code(), Some(2), "{stderr}");
  assert!(stderr.contains("paint, upgrade, completions"), "{stderr}");
  assert!(stderr.contains("./bogus"), "{stderr}");
}

#[test]
fn paint_writes_to_stdout_without_dash_o() {
  let dir = TempDir::new("paint-stdout");
  fs::write(dir.join("page.html"), "<p>Hi</p>").unwrap();

  let output = dir.takumi(&["paint", "page.html"]);
  let stdout = String::from_utf8_lossy(&output.stdout);
  assert!(
    output.status.success(),
    "{}",
    String::from_utf8_lossy(&output.stderr)
  );
  assert!(stdout.contains("canvas "), "{stdout}");
  assert!(stdout.contains("\"Hi\""), "{stdout}");
}

#[test]
fn svg_input_renders_at_its_own_size_without_body_margin() {
  let dir = TempDir::new("svg-input");
  fs::write(
    dir.join("icon.svg"),
    r##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="80"><rect width="120" height="80" fill="#2563eb"/></svg>"##,
  )
  .unwrap();

  let output = dir.takumi(&["icon.svg", "-o", "icon.png"]);
  assert!(
    output.status.success(),
    "{}",
    String::from_utf8_lossy(&output.stderr)
  );

  let png = fs::read(dir.join("icon.png")).unwrap();
  // PNG IHDR width/height are big-endian u32 at bytes 16..24.
  let width = u32::from_be_bytes(png[16..20].try_into().unwrap());
  let height = u32::from_be_bytes(png[20..24].try_into().unwrap());
  assert_eq!((width, height), (120, 80));
}

#[test]
fn short_and_long_help_are_identical() {
  let short = Command::new(env!("CARGO_BIN_EXE_takumi"))
    .arg("-h")
    .output()
    .expect("runs takumi -h");
  let long = Command::new(env!("CARGO_BIN_EXE_takumi"))
    .arg("--help")
    .output()
    .expect("runs takumi --help");

  assert!(short.status.success());
  assert!(long.status.success());
  assert_eq!(short.stdout, long.stdout);
  let text = String::from_utf8_lossy(&short.stdout);
  assert!(text.contains("Pictures"), "{text}");
  assert!(text.contains("PDF"), "{text}");
  assert!(text.contains("Fonts and files"), "{text}");
}

#[test]
fn a_format_before_the_input_is_not_a_removed_command() {
  let dir = TempDir::new("root-format-first");
  fs::write(dir.join("page.html"), "<p>Hello</p>").unwrap();

  let output = dir.takumi(&["--format", "pdf", "page.html", "-o", "out"]);

  assert!(
    output.status.success(),
    "{}",
    String::from_utf8_lossy(&output.stderr)
  );
  assert!(fs::read(dir.join("out")).unwrap().starts_with(b"%PDF"));
}

#[test]
fn listing_uses_the_media_of_the_output() {
  let dir = TempDir::new("root-listing-media");
  fs::write(
    dir.join("page.html"),
    "<style>@media screen{.p{display:none}}</style><div class=p style='background:url(p.png)'>x</div><img class=p src=print.png>",
  )
  .unwrap();

  let output = dir.takumi(&["page.html", "-o", "out.pdf", "--list-resources"]);

  assert!(output.status.success());
  assert!(String::from_utf8_lossy(&output.stdout).contains("print.png"));
}

#[test]
fn svg_width_is_not_read_from_stroke_width() {
  let dir = TempDir::new("svg-stroke-width");
  fs::write(
    dir.join("icon.svg"),
    r#"<svg xmlns="http://www.w3.org/2000/svg" stroke-width="2" width="120" height="80"><rect width="120" height="80"/></svg>"#,
  )
  .unwrap();

  let output = dir.takumi(&["icon.svg", "-o", "icon.png"]);
  let png = fs::read(dir.join("icon.png")).unwrap();

  assert!(output.status.success());
  assert_eq!(png[16..24], [0, 0, 0, 120, 0, 0, 0, 80]);
}

#[test]
fn a_render_flag_before_a_subcommand_says_where_it_goes() {
  let dir = TempDir::new("root-flag-before-paint");
  fs::write(dir.join("page.html"), "<p>Hello</p>").unwrap();

  let misplaced = dir.takumi(&["--width", "300", "paint", "page.html"]);
  let global = dir.takumi(&["-q", "paint", "page.html"]);

  assert_eq!(misplaced.status.code(), Some(2));
  assert!(String::from_utf8_lossy(&misplaced.stderr).contains("`--width` goes after `paint`"));
  assert!(global.status.success());
}

#[test]
fn a_byte_order_mark_before_an_svg_draws_nothing() {
  let dir = TempDir::new("svg-bom");
  fs::write(
    dir.join("icon.svg"),
    "\u{FEFF}<svg xmlns='http://www.w3.org/2000/svg' width='120' height='80'/>",
  )
  .unwrap();

  assert!(dir.takumi(&["icon.svg", "-o", "icon.png"]).status.success());
  assert_eq!(
    fs::read(dir.join("icon.png")).unwrap()[16..24],
    [0, 0, 0, 120, 0, 0, 0, 80]
  );
}

#[test]
fn the_replacement_of_a_removed_pdf_command_keeps_the_format() {
  let dir = TempDir::new("removed-pdf-stdout");
  let message = |arguments: &[&str]| {
    String::from_utf8_lossy(&dir.takumi(arguments).stderr)
      .trim()
      .to_owned()
  };

  assert!(message(&["pdf", "a.html", "-o", "-"]).ends_with("`takumi a.html -o - --format pdf`."));
  assert!(message(&["pdf", "a.html", "-o", "a.pdf"]).ends_with("`takumi a.html -o a.pdf`."));
}

#[test]
fn writes_one_line_summary_to_stderr_and_respects_quiet_and_stdout() {
  let dir = TempDir::new("stderr-summary");
  fs::write(
    dir.join("card.html"),
    "<div style='width:200px;height:100px;background:#0f172a'>Hi</div>",
  )
  .unwrap();
  fs::write(
    dir.join("report.html"),
    "<p>One</p><p style='break-before:page'>Two</p><p style='break-before:page'>Three</p>",
  )
  .unwrap();
  fs::write(dir.join("warn.html"), "<p style='colr:red'>Hi</p>").unwrap();

  let png = dir.takumi(&[
    "card.html",
    "-o",
    "card.png",
    "--width",
    "200",
    "--height",
    "100",
  ]);
  let png_err = String::from_utf8_lossy(&png.stderr);
  assert!(png.status.success(), "{png_err}");
  assert!(png.stdout.is_empty());
  assert!(
    png_err.trim().starts_with("wrote card.png (200x100, "),
    "{png_err}"
  );
  assert_eq!(png_err.lines().count(), 1, "{png_err}");

  let pdf = dir.takumi(&["report.html", "-o", "report.pdf"]);
  let pdf_err = String::from_utf8_lossy(&pdf.stderr);
  assert!(pdf.status.success(), "{pdf_err}");
  assert!(pdf.stdout.is_empty());
  assert!(
    pdf_err.trim().starts_with("wrote report.pdf (3 pages, "),
    "{pdf_err}"
  );
  assert_eq!(pdf_err.lines().count(), 1, "{pdf_err}");

  let svg = dir.takumi(&[
    "card.html",
    "-o",
    "card.svg",
    "--width",
    "200",
    "--height",
    "100",
  ]);
  let svg_err = String::from_utf8_lossy(&svg.stderr);
  assert!(svg.status.success(), "{svg_err}");
  assert!(
    svg_err.trim().starts_with("wrote card.svg (200x100, "),
    "{svg_err}"
  );

  let warned = dir.takumi(&[
    "warn.html",
    "-o",
    "warn.png",
    "--width",
    "200",
    "--height",
    "100",
  ]);
  let warned_err = String::from_utf8_lossy(&warned.stderr);
  assert!(warned.status.success(), "{warned_err}");
  assert!(
    warned_err.trim_end().ends_with(", 1 warning)"),
    "{warned_err}"
  );

  let quiet = dir.takumi(&[
    "-q",
    "card.html",
    "-o",
    "quiet.png",
    "--width",
    "200",
    "--height",
    "100",
  ]);
  assert!(quiet.status.success());
  assert!(
    quiet.stderr.is_empty(),
    "{}",
    String::from_utf8_lossy(&quiet.stderr)
  );

  let stdout_png = dir.takumi(&[
    "card.html",
    "-o",
    "-",
    "--format",
    "png",
    "--width",
    "200",
    "--height",
    "100",
  ]);
  assert!(stdout_png.status.success());
  assert!(stdout_png.stdout.starts_with(b"\x89PNG"));
  assert!(
    stdout_png.stderr.is_empty(),
    "{}",
    String::from_utf8_lossy(&stdout_png.stderr)
  );

  let paint_stdout = dir.takumi(&["paint", "card.html"]);
  assert!(paint_stdout.status.success());
  assert!(
    paint_stdout.stderr.is_empty(),
    "{}",
    String::from_utf8_lossy(&paint_stdout.stderr)
  );

  let paint_file = dir.takumi(&["paint", "card.html", "-o", "paint.txt"]);
  let paint_err = String::from_utf8_lossy(&paint_file.stderr);
  assert!(paint_file.status.success(), "{paint_err}");
  assert!(
    paint_err.trim().starts_with("wrote paint.txt ("),
    "{paint_err}"
  );
}

#[test]
fn svg_input_scales_cleanly_with_width_and_keeps_natural_size() {
  let dir = TempDir::new("svg-scaling");
  let cases = [
    (
      "vb.svg",
      r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 120 80"><rect width="120" height="80" fill="#ff0000"/></svg>"##,
    ),
    (
      "wh.svg",
      r##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="80"><rect width="120" height="80" fill="#00ff00"/></svg>"##,
    ),
    (
      "wh_vb.svg",
      r##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="80" viewBox="0 0 120 80"><rect width="120" height="80" fill="#0000ff"/></svg>"##,
    ),
    (
      "pct.svg",
      r##"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg" width="100%" height="100%" viewBox="0 0 120 80"><rect width="120" height="80" fill="#ff00ff"/></svg>"##,
    ),
  ];

  for (name, markup) in cases {
    fs::write(dir.join(name), markup).unwrap();

    let natural_out = format!("{name}.natural.png");
    let natural = dir.takumi(&[name, "-o", &natural_out]);
    assert!(
      natural.status.success(),
      "{name} natural: {}",
      String::from_utf8_lossy(&natural.stderr)
    );
    let natural_png = fs::read(dir.join(&natural_out)).unwrap();
    assert_eq!(
      natural_png[16..24],
      [0, 0, 0, 120, 0, 0, 0, 80],
      "{name} natural"
    );

    let scaled_out = format!("{name}.scaled.png");
    let scaled = dir.takumi(&[name, "-o", &scaled_out, "--width", "240"]);
    assert!(
      scaled.status.success(),
      "{name} scaled: {}",
      String::from_utf8_lossy(&scaled.stderr)
    );
    let scaled_png = fs::read(dir.join(&scaled_out)).unwrap();
    assert_eq!(
      scaled_png[16..24],
      [0, 0, 0, 240, 0, 0, 0, 160],
      "{name} scaled"
    );
    // A solid-color 240x160 PNG compresses tightly; an unscaled corner rect with blank margins
    // produces a much larger IDAT payload (tested explicitly on wh.svg too).
    assert!(
      scaled_png.len() < 200,
      "{name} scaled PNG ({} B) appears to contain unscaled blank space",
      scaled_png.len()
    );
  }
}
