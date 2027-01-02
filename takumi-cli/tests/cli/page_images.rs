//! Tests paged image output (`-o page-%d.png`, `.jpg`, `.webp`, `.svg`).

use std::{fs, process::Command};

use crate::common::TempDir;

fn png_dimensions(bytes: &[u8]) -> (u32, u32) {
  assert!(bytes.starts_with(b"\x89PNG"));
  let width = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
  let height = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
  (width, height)
}

#[test]
fn renders_all_image_formats_and_zero_padded_patterns() {
  let dir = TempDir::new("page-images-formats");
  fs::write(
    dir.join("report.html"),
    r#"<style>@page { size: 200px 300px; margin: 20px; }</style>
    <p>Page one</p>
    <p style="break-before: page">Page two</p>
    <p style="break-before: page">Page three</p>"#,
  )
  .unwrap();

  let png = dir.takumi(&["report.html", "-o", "page-%d.png"]);
  let stderr = String::from_utf8_lossy(&png.stderr);
  assert!(png.status.success(), "{stderr}");
  assert!(png.stdout.is_empty());
  assert!(
    stderr
      .trim()
      .starts_with("wrote page-1.png..page-3.png (3 pages, 200x300, "),
    "{stderr}"
  );
  for n in 1..=3 {
    let bytes = fs::read(dir.join(format!("page-{n}.png"))).unwrap();
    assert_eq!(png_dimensions(&bytes), (200, 300));
  }

  let padded = dir.takumi(&["report.html", "-o", "p-%03d.jpg", "--quality", "80"]);
  let padded_err = String::from_utf8_lossy(&padded.stderr);
  assert!(padded.status.success(), "{padded_err}");
  assert!(
    padded_err
      .trim()
      .starts_with("wrote p-001.jpg..p-003.jpg (3 pages, 200x300, "),
    "{padded_err}"
  );
  for n in 1..=3 {
    let bytes = fs::read(dir.join(format!("p-{n:03}.jpg"))).unwrap();
    assert!(bytes.starts_with(&[0xFF, 0xD8, 0xFF]));
  }

  let webp = dir.takumi(&["report.html", "-o", "w-%d.webp"]);
  assert!(
    webp.status.success(),
    "{}",
    String::from_utf8_lossy(&webp.stderr)
  );
  let w1 = fs::read(dir.join("w-1.webp")).unwrap();
  assert!(w1.starts_with(b"RIFF") && &w1[8..12] == b"WEBP");

  let svg = dir.takumi(&["report.html", "-o", "s-%d.svg"]);
  assert!(
    svg.status.success(),
    "{}",
    String::from_utf8_lossy(&svg.stderr)
  );
  let s1 = fs::read_to_string(dir.join("s-1.svg")).unwrap();
  assert!(s1.starts_with("<svg"), "{s1}");
  assert!(s1.contains("width=\"200\""), "{s1}");
  assert!(s1.contains("height=\"300\""), "{s1}");
}

#[test]
fn supports_pages_selection_dpr_margin_boxes_header_and_footer() {
  let dir = TempDir::new("page-images-chrome");
  fs::write(
    dir.join("header.html"),
    r#"<div style="background:#dc2626;height:16px;color:#fff;font-size:10px">H <span class="pageNumber"></span>/<span class="totalPages"></span></div>"#,
  )
  .unwrap();
  fs::write(
    dir.join("footer.html"),
    r#"<div style="background:#2563eb;height:16px;color:#fff;font-size:10px">F <span class="pageNumber"></span>/<span class="totalPages"></span></div>"#,
  )
  .unwrap();
  fs::write(
    dir.join("report.html"),
    r#"<style>
      @page {
        size: 240px 320px;
        margin: 48px 24px;
        @top-center {
          content: "Page " counter(page) " of " counter(pages);
          font-size: 10px;
          color: #111827;
        }
      }
      .fixed-bar {
        position: fixed;
        bottom: 0;
        left: 0;
        right: 0;
        height: 10px;
        background: #16a34a;
      }
    </style>
    <div class="fixed-bar"></div>
    <p>First page body</p>
    <p style="break-before: page">Second page body</p>
    <p style="break-before: page">Third page body</p>"#,
  )
  .unwrap();

  let out = dir.takumi(&[
    "report.html",
    "-o",
    "sel-%d.png",
    "--pages",
    "2",
    "--dpr",
    "2",
    "--header",
    "header.html",
    "--footer",
    "footer.html",
    "--deny-warnings",
  ]);
  let stderr = String::from_utf8_lossy(&out.stderr);
  assert!(out.status.success(), "{stderr}");
  assert!(
    stderr
      .trim()
      .starts_with("wrote sel-2.png (1 page, 480x640, "),
    "{stderr}"
  );
  assert!(!dir.join("sel-1.png").exists());
  assert!(dir.join("sel-2.png").exists());
  assert!(!dir.join("sel-3.png").exists());

  let bytes = fs::read(dir.join("sel-2.png")).unwrap();
  assert_eq!(png_dimensions(&bytes), (480, 640));

  // Verify the SVG variant emits header, footer, fixed bar, and @top-center margin box.
  let svg = dir.takumi(&[
    "report.html",
    "-o",
    "chrome-%d.svg",
    "--pages",
    "2",
    "--header",
    "header.html",
    "--footer",
    "footer.html",
  ]);
  assert!(
    svg.status.success(),
    "{}",
    String::from_utf8_lossy(&svg.stderr)
  );
  let s2 = fs::read_to_string(dir.join("chrome-2.svg")).unwrap();
  assert!(s2.contains("#dc2626"), "header missing in SVG: {s2}");
  assert!(s2.contains("#2563eb"), "footer missing in SVG: {s2}");
  assert!(s2.contains("#16a34a"), "fixed box missing in SVG: {s2}");
}

#[test]
fn rejects_invalid_patterns_and_incompatible_flags() {
  let dir = TempDir::new("page-images-errors");
  fs::write(dir.join("report.html"), "<p>Hi</p>").unwrap();

  let cases: &[(&[&str], &str)] = &[
    (
      &["report.html", "-o", "page-%d-%d.png"],
      "only one `%d` placeholder",
    ),
    (&["report.html", "-o", "page-%s.png"], "invalid placeholder"),
    (&["report.html", "-o", "page-%.png"], "invalid placeholder"),
    (&["report.html", "-o", "page-%d.pdf"], "not PDF"),
    (
      &["report.html", "-o", "page-%d.svg", "--dpr", "2"],
      "applies to raster images",
    ),
    (
      &["report.html", "-o", "page-%d.png", "--width", "800"],
      "single-page image output",
    ),
    (
      &["report.html", "-o", "page-%d.png", "--title", "Doc"],
      "belongs to PDF output, not paged images",
    ),
    (
      &["report.html", "-o", "page-%d.png", "--sheet"],
      "cannot be combined with `%d` page numbering",
    ),
    (
      &["report.html", "-o", "page-%d.png", "--fps", "10"],
      "not `%d` paged images",
    ),
    (
      &["report.html", "-o", "page-%d.webp", "--fps", "10"],
      "not `%d` paged images",
    ),
    (
      &["report.html", "-o", "page-%d.png", "--duration", "1s"],
      "not `%d` paged images",
    ),
    (
      &["report.html", "-o", "page-%d.png", "--from", "0s"],
      "not `%d` paged images",
    ),
    (
      &["report.html", "-o", "page-%d.png", "--to", "1s"],
      "not `%d` paged images",
    ),
    (
      &["report.html", "-o", "page-%d.mp4"],
      "not animated or video output",
    ),
    (
      &["report.html", "-o", "page-%d.webm"],
      "not animated or video output",
    ),
    (
      &["report.html", "-o", "page-%d.mov"],
      "not animated or video output",
    ),
    (
      &["report.html", "-o", "page-%d.gif"],
      "not animated or video output",
    ),
    (
      &["report.html", "-o", "page-%d.apng"],
      "not animated or video output",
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
fn paged_images_settle_finite_animations_and_honor_at() {
  let dir = TempDir::new("page-images-at");
  fs::write(
    dir.join("anim.html"),
    r#"<style>
      @page { size: 120px 80px; margin: 0; }
      @keyframes paint {
        from { background-color: #dc2626; }
        to { background-color: #2563eb; }
      }
      .swatch {
        width: 120px;
        height: 80px;
        animation: paint 1s linear forwards;
      }
    </style>
    <div class="swatch"></div>
    <div class="swatch" style="break-before: page"></div>"#,
  )
  .unwrap();

  let settled = dir.takumi(&["anim.html", "-o", "settled-%d.svg"]);
  assert!(
    settled.status.success(),
    "{}",
    String::from_utf8_lossy(&settled.stderr)
  );
  for page in 1..=2 {
    let svg = fs::read_to_string(dir.join(format!("settled-{page}.svg"))).unwrap();
    assert!(
      svg.contains("#2563eb"),
      "page {page} should settle to final blue color: {svg}"
    );
    assert!(
      !svg.contains("#dc2626"),
      "page {page} should not stay at start red color: {svg}"
    );
  }

  let start = dir.takumi(&["anim.html", "-o", "start-%d.svg", "--at", "0s"]);
  assert!(
    start.status.success(),
    "{}",
    String::from_utf8_lossy(&start.stderr)
  );
  for page in 1..=2 {
    let svg = fs::read_to_string(dir.join(format!("start-{page}.svg"))).unwrap();
    assert!(
      svg.contains("#dc2626"),
      "page {page} at 0s should sample start red color: {svg}"
    );
    assert!(
      !svg.contains("#2563eb"),
      "page {page} at 0s should not have settled blue color: {svg}"
    );
  }
}

#[test]
fn deny_warnings_fails_before_writing_any_page_images() {
  let dir = TempDir::new("page-images-deny-warnings");
  fs::write(dir.join("warn.html"), "<p style='colr:red'>Hi</p>").unwrap();

  let output = dir.takumi(&["warn.html", "-o", "page-%d.png", "--deny-warnings"]);
  assert!(!output.status.success());
  assert!(!dir.join("page-1.png").exists());
}

#[test]
fn deny_warnings_writes_nothing_when_a_late_page_warns() {
  let dir = TempDir::new("page-images-deny-late-warning");
  let out_dir = dir.join("out");
  let stage_tmp = dir.join("stage-tmp");
  fs::create_dir_all(&out_dir).unwrap();
  fs::create_dir_all(&stage_tmp).unwrap();

  let mut html = String::from("<style>@page { size: 160px 120px; margin: 12px; }</style>");
  for page in 1..=11 {
    html.push_str(&format!(
      "<p style=\"break-before: page\">Clean page {page}</p>"
    ));
  }
  // Page 12 has an uncovered CJK character past the first parallel batch.
  html.push_str("<p style=\"break-before: page\">Late warning 漢</p>");
  fs::write(dir.join("late.html"), html).unwrap();

  let run = || {
    Command::new(env!("CARGO_BIN_EXE_takumi"))
      .current_dir(dir.join("."))
      .env("TMPDIR", &stage_tmp)
      .env("TEMP", &stage_tmp)
      .env("TMP", &stage_tmp)
      .args(["late.html", "-o", "out/page-%d.png", "--deny-warnings"])
      .output()
      .expect("runs takumi")
  };
  let list_dir = |path: &std::path::Path| -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(path)
      .unwrap()
      .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
      .collect();
    names.sort();
    names
  };

  // Case 1: none of the destination files exist beforehand.
  let output = run();
  let stderr = String::from_utf8_lossy(&output.stderr);
  assert!(!output.status.success(), "{stderr}");
  assert!(stderr.contains("U+6F22"), "{stderr}");
  assert!(
    list_dir(&out_dir).is_empty(),
    "no new page or staged files should remain in output dir"
  );
  assert!(
    list_dir(&stage_tmp).is_empty(),
    "no staged temp files should remain in temp dir"
  );

  // Case 2: some destination files already exist (staged in-place via temp dir) and others do not.
  fs::write(out_dir.join("page-1.png"), b"original page 1").unwrap();
  fs::write(out_dir.join("page-2.png"), b"original page 2").unwrap();
  let output = run();
  let stderr = String::from_utf8_lossy(&output.stderr);
  assert!(!output.status.success(), "{stderr}");
  assert!(stderr.contains("U+6F22"), "{stderr}");
  assert_eq!(
    list_dir(&out_dir),
    vec!["page-1.png".to_owned(), "page-2.png".to_owned()],
    "existing files should stay intact and no new or staged files should remain"
  );
  assert_eq!(
    fs::read(out_dir.join("page-1.png")).unwrap(),
    b"original page 1"
  );
  assert_eq!(
    fs::read(out_dir.join("page-2.png")).unwrap(),
    b"original page 2"
  );
  assert!(
    list_dir(&stage_tmp).is_empty(),
    "no in-place staged temp files should remain in temp dir"
  );
}

#[test]
fn missing_parent_dir_and_escaped_percent_patterns() {
  let dir = TempDir::new("page-images-dir-and-percent");
  fs::write(
    dir.join("doc.html"),
    "<style>@page { size: 120px 80px; margin: 8px; }</style><p>Hi</p>",
  )
  .unwrap();

  let missing = dir.takumi(&["doc.html", "-o", "nope/page-%d.png"]);
  let stderr = String::from_utf8_lossy(&missing.stderr);
  assert!(!missing.status.success());
  assert!(
    stderr.contains("the directory nope does not exist. Create it before writing there."),
    "{stderr}"
  );

  let escaped = dir.takumi(&["doc.html", "-o", "100%%-p%02d.png"]);
  assert!(
    escaped.status.success(),
    "{}",
    String::from_utf8_lossy(&escaped.stderr)
  );
  assert!(dir.join("100%-p01.png").exists());

  for bad in ["p-%00d.png", "p-%017d.png", "p-%0d.png"] {
    let out = dir.takumi(&["doc.html", "-o", bad]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{bad}: {err}");
    assert!(err.contains("invalid placeholder"), "{bad}: {err}");
  }
}
