//! Tests paged image output (`-o page-%d.png`, `.jpg`, `.webp`, `.svg`).

use std::{fs, process::Command};

use takumi_core::resources::image::ImageSource;

use crate::common::TempDir;

fn png_dimensions(bytes: &[u8]) -> (u32, u32) {
  assert!(bytes.starts_with(b"\x89PNG"));
  let width = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
  let height = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
  (width, height)
}

fn png_pixel(bytes: &[u8], x: u32, y: u32) -> [u8; 4] {
  let Ok(ImageSource::Bitmap(picture)) = ImageSource::from_bytes(bytes) else {
    panic!("expected PNG bitmap");
  };
  let offset = ((y * picture.width() + x) * 4) as usize;
  picture.data()[offset..offset + 4].try_into().unwrap()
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
    (
      &["report.html", "-o", "page-%s-%d.png"],
      "invalid placeholder",
    ),
    (
      &["report.html", "-o", "page-%-%d.png"],
      "invalid placeholder",
    ),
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

  // Without a valid `%d` / `%0Nd`, percent signs stay literal in single-file output names.
  for literal in ["100%.png", "100%%.png", "page-%x.png"] {
    let out = dir.takumi(&["doc.html", "-o", literal]);
    assert!(
      out.status.success(),
      "{literal}: {}",
      String::from_utf8_lossy(&out.stderr)
    );
    assert!(dir.join(literal).exists(), "{literal} was not written");
  }

  for bad in ["p-%00d-%d.png", "p-%017d-%d.png", "p-%0d-%d.png"] {
    let out = dir.takumi(&["doc.html", "-o", bad]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{bad}: {err}");
    assert!(err.contains("invalid placeholder"), "{bad}: {err}");
  }
}

#[test]
fn positions_second_page_content_and_footer_in_svg_and_png() {
  let dir = TempDir::new("page-images-positions");
  fs::write(
    dir.join("footer.html"),
    r#"<div style="height:20px;background:#2563eb"></div>"#,
  )
  .unwrap();
  fs::write(
    dir.join("doc.html"),
    r#"<style>
      @page { size: 240px 200px; margin: 40px 30px; }
      body { margin: 0; }
    </style>
    <div style="width:100px;height:120px;background:#dc2626"></div>
    <div style="break-before:page;width:80px;height:50px;margin-top:20px;margin-left:15px;background:#16a34a"></div>"#,
  )
  .unwrap();

  let png = dir.takumi(&["doc.html", "-o", "pos-%d.png", "--footer", "footer.html"]);
  assert!(
    png.status.success(),
    "{}",
    String::from_utf8_lossy(&png.stderr)
  );
  let p2 = fs::read(dir.join("pos-2.png")).unwrap();
  assert_eq!(png_dimensions(&p2), (240, 200));
  // Page 2 green box sits at x=30+15=45..125, y=40+20=60..110.
  assert_eq!(png_pixel(&p2, 60, 75), [0x16, 0xa3, 0x4a, 0xff]);
  assert_eq!(png_pixel(&p2, 60, 20), [0xff, 0xff, 0xff, 0xff]);
  assert_eq!(png_pixel(&p2, 15, 75), [0xff, 0xff, 0xff, 0xff]);
  assert_eq!(png_pixel(&p2, 60, 50), [0xff, 0xff, 0xff, 0xff]);
  assert_eq!(png_pixel(&p2, 60, 120), [0xff, 0xff, 0xff, 0xff]);
  // Footer sits in the bottom margin inset by BAND_EDGE_PADDING (20px): y=160..180.
  assert_eq!(png_pixel(&p2, 120, 170), [0x25, 0x63, 0xeb, 0xff]);

  let svg = dir.takumi(&["doc.html", "-o", "pos-%d.svg", "--footer", "footer.html"]);
  assert!(
    svg.status.success(),
    "{}",
    String::from_utf8_lossy(&svg.stderr)
  );
  let s2 = fs::read_to_string(dir.join("pos-2.svg")).unwrap();
  assert!(
    !s2.contains(r#"transform="translate("#),
    "SVG page layer should not wrap scenes in a translated group: {s2}"
  );
  // Green box must land at page coordinates (45, 60), 80x50.
  let green_rect = s2.contains(r##"<rect x="45" y="60" width="80" height="50" fill="#16a34a""##)
    || (s2.contains(r#"d="M45 60"#) && s2.contains(r##"fill="#16a34a""##));
  assert!(
    green_rect,
    "second-page green box is not positioned at (45, 60) in SVG: {s2}"
  );
  // Blue footer must sit in the bottom margin at y=160, not at y=0.
  let blue_footer = s2.contains(r##"<rect x="0" y="160" width="240" height="20" fill="#2563eb""##)
    || (s2.contains(r#"d="M0 160"#) && s2.contains(r##"fill="#2563eb""##));
  assert!(
    blue_footer,
    "footer is not positioned at y=160 in SVG: {s2}"
  );
}

#[test]
fn bleed_clips_continuation_of_monolithic_box_on_next_page() {
  let dir = TempDir::new("page-images-bleed-clip");
  let solid_red_svg = "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='160' height='120'%3E%3Crect width='160' height='120' fill='%23dc2626'/%3E%3C/svg%3E";
  fs::write(
    dir.join("bleed.html"),
    format!(
      r#"<style>
        @page {{ size: 240px 160px; margin: 40px; bleed: 12px; }}
        body {{ margin: 0; }}
      </style>
      <div style="margin-top:-10px;height:10px;background:#2563eb"></div>
      <img src="{solid_red_svg}" style="display:block;width:160px;height:120px">"#
    ),
  )
  .unwrap();

  let png = dir.takumi(&["bleed.html", "-o", "bleed-%d.png"]);
  assert!(
    png.status.success(),
    "{}",
    String::from_utf8_lossy(&png.stderr)
  );
  let p1 = fs::read(dir.join("bleed-1.png")).unwrap();
  let p2 = fs::read(dir.join("bleed-2.png")).unwrap();
  // Originating page 1 keeps its top bleed (y=30..40 is blue).
  assert_eq!(png_pixel(&p1, 120, 34), [0x25, 0x63, 0xeb, 0xff]);
  // Page 2 content area (y=40..80) shows the overflowing red image continuation.
  assert_eq!(png_pixel(&p2, 120, 55), [0xdc, 0x26, 0x26, 0xff]);
  // Page 2 top margin (y=28..40) must NOT receive the foreign continuation even with bleed: 12px.
  assert_eq!(png_pixel(&p2, 120, 34), [0xff, 0xff, 0xff, 0xff]);

  let svg = dir.takumi(&["bleed.html", "-o", "bleed-%d.svg"]);
  assert!(
    svg.status.success(),
    "{}",
    String::from_utf8_lossy(&svg.stderr)
  );
  let s2 = fs::read_to_string(dir.join("bleed-2.svg")).unwrap();
  // Page 2 SVG must define the page-area foreign clip (x=40, y=40, 160x80) AND wrap the red
  // continuation inside a `<g clip-path="url(#...)">` referencing that clip.
  let clip_id = extract_clip_id_for_path(&s2, "M40 40H200V120H40Z")
    .or_else(|| extract_clip_id_for_path(&s2, "M40 40L200 40L200 120L40 120Z"))
    .unwrap_or_else(|| panic!("expected page-area foreign clipPath in page 2 SVG: {s2}"));
  let clipped_group = extract_clipped_group(&s2, &clip_id)
    .unwrap_or_else(|| panic!("clipPath `{clip_id}` is defined but never applied: {s2}"));
  assert!(
    clipped_group.contains("<image") || clipped_group.contains("#dc2626"),
    "expected red continuation inside foreign clip group `{clip_id}`, got: {clipped_group}"
  );
  let outside = s2.replacen(clipped_group, "", 1);
  assert!(
    !outside.contains("<image") && !outside.contains("#dc2626"),
    "expected no unclipped red continuation outside `{clip_id}`: {outside}"
  );
}

fn find_def_id(svg: &str, tag: &str, needle: &str) -> Option<String> {
  let open = format!("<{tag} ");
  let close = format!("</{tag}>");
  let mut rest = svg;
  while let Some(start) = rest.find(&open) {
    let from = &rest[start..];
    let end = from.find(&close)?;
    let block = &from[..end];
    if block.contains(needle) {
      let id_start = block.find("id=\"")? + 4;
      let id_rest = &block[id_start..];
      let id_end = id_rest.find('"')?;
      return Some(id_rest[..id_end].to_owned());
    }
    rest = &from[end + close.len()..];
  }
  None
}

fn extract_clip_id_for_path(svg: &str, path_data: &str) -> Option<String> {
  find_def_id(svg, "clipPath", path_data)
}

fn extract_clipped_group<'a>(svg: &'a str, clip_id: &str) -> Option<&'a str> {
  extract_group_with_attr(svg, &format!("clip-path=\"url(#{clip_id})\""))
}

fn extract_group_with_attr<'a>(svg: &'a str, needle: &str) -> Option<&'a str> {
  let attr_pos = svg.find(needle)?;
  let open_start = svg[..attr_pos].rfind("<g")?;
  let mut cursor = open_start;
  let mut depth = 0usize;
  while cursor < svg.len() {
    let slice = &svg[cursor..];
    let next_open = slice.find("<g").filter(|&i| {
      matches!(
        slice.as_bytes().get(i + 2),
        Some(b' ' | b'>' | b'\t' | b'\n')
      )
    });
    let next_close = slice.find("</g>");
    match (next_open, next_close) {
      (Some(o), Some(c)) if o < c => {
        depth += 1;
        cursor += o + 2;
      }
      (_, Some(c)) => {
        depth = depth.saturating_sub(1);
        cursor += c + "</g>".len();
        if depth == 0 {
          return Some(&svg[open_start..cursor]);
        }
      }
      _ => break,
    }
  }
  None
}

#[test]
fn off_page_missing_glyph_does_not_fail_selected_page_export() {
  let dir = TempDir::new("page-images-offpage-glyph");
  fs::write(
    dir.join("overflow-glyph.html"),
    r#"<style>
      @page { size: 200px 100px; margin: 0 }
      body { margin: 0 }
    </style>
    <span style="display:inline-block;vertical-align:top;width:100px;height:200px;background:red">漢</span>"#,
  )
  .unwrap();

  for ext in ["png", "svg"] {
    let page2 = dir.takumi(&[
      "overflow-glyph.html",
      "-o",
      &format!("p2-%d.{ext}"),
      "--pages",
      "2",
      "--deny-warnings",
    ]);
    assert!(
      page2.status.success(),
      "{ext} page 2 failed unexpectedly: {}",
      String::from_utf8_lossy(&page2.stderr)
    );
    assert!(dir.join(format!("p2-2.{ext}")).exists());

    let page1 = dir.takumi(&[
      "overflow-glyph.html",
      "-o",
      &format!("p1-%d.{ext}"),
      "--pages",
      "1",
      "--deny-warnings",
    ]);
    assert!(
      !page1.status.success(),
      "{ext} page 1 should fail under --deny-warnings for missing U+6F22"
    );
    let stderr = String::from_utf8_lossy(&page1.stderr);
    assert!(
      stderr.contains("U+6F22"),
      "{ext} page 1 stderr should name U+6F22, got: {stderr}"
    );
  }
}

#[test]
fn svg_culls_off_page_lines_of_overflowing_block_and_keeps_cross_page_filters() {
  let dir = TempDir::new("page-images-cull-and-filters");
  // Tall overflowing inline-block spanning 20 pages; page 10 SVG should be tiny, not 20x.
  let lines: String = (1..=320)
    .map(|i| format!("Line {i:03} abcdef"))
    .collect::<Vec<_>>()
    .join("<br>");
  fs::write(
    dir.join("tall.html"),
    format!(
      r#"<style>
        @page {{ size: 300px 200px; margin: 20px; }}
        body {{ margin: 0; font-size: 12px; line-height: 16px; }}
      </style>
      <div style="display:inline-block;width:260px">{lines}</div>"#
    ),
  )
  .unwrap();

  let svg = dir.takumi(&["tall.html", "-o", "tall-%02d.svg", "--pages", "1,10"]);
  assert!(
    svg.status.success(),
    "{}",
    String::from_utf8_lossy(&svg.stderr)
  );
  let p1_len = fs::metadata(dir.join("tall-01.svg")).unwrap().len();
  let p10_len = fs::metadata(dir.join("tall-10.svg")).unwrap().len();
  // Each culled page holds ~10 lines (~20-40 KB), never all 320 lines (~400+ KB).
  assert!(
    p1_len < 120_000 && p10_len < 120_000,
    "expected culled SVG pages to stay small, got page1={p1_len} bytes, page10={p10_len} bytes"
  );

  // Cross-page pixel-moving filter (`drop-shadow` pushing red ink from page 1 onto page 2)
  // must stay visible on page 2 for both PNG and SVG.
  fs::write(
    dir.join("filter.html"),
    r#"<style>
      @page { size: 200px 100px; margin: 0; }
      body { margin: 0; }
      .wrap { display: inline-block; width: 200px; height: 200px; }
      .filtered { filter: drop-shadow(0 30px 0 #dc2626); }
      .src { width: 100px; height: 80px; background: #2563eb; }
    </style>
    <div class="wrap"><div class="filtered"><div class="src"></div></div></div>"#,
  )
  .unwrap();

  let fpng = dir.takumi(&["filter.html", "-o", "f-%d.png"]);
  assert!(
    fpng.status.success(),
    "{}",
    String::from_utf8_lossy(&fpng.stderr)
  );
  let fp2 = fs::read(dir.join("f-2.png")).unwrap();
  // The drop-shadow of the y=0..80 box lands at y=30..110, so y=105 (page 2 y=5) is red.
  assert_eq!(png_pixel(&fp2, 50, 5), [0xdc, 0x26, 0x26, 0xff]);

  let fsvg = dir.takumi(&["filter.html", "-o", "f-%d.svg"]);
  assert!(
    fsvg.status.success(),
    "{}",
    String::from_utf8_lossy(&fsvg.stderr)
  );
  let fs2 = fs::read_to_string(dir.join("f-2.svg")).unwrap();
  let filter_id = find_def_id(&fs2, "filter", "#dc2626")
    .unwrap_or_else(|| panic!("expected red drop-shadow <filter> in page 2 SVG: {fs2}"));
  let filtered_group = extract_group_with_attr(&fs2, &format!("filter=\"url(#{filter_id})\""))
    .unwrap_or_else(|| panic!("expected <g filter=\"url(#{filter_id})\"> in page 2 SVG: {fs2}"));
  assert!(
    filtered_group.contains("#2563eb"),
    "expected filtered group to contain blue source rect: {filtered_group}"
  );
  let fsvg_png = dir.takumi(&["f-2.svg", "-o", "f-2-svg.png"]);
  assert!(
    fsvg_png.status.success(),
    "rasterizing f-2.svg failed: {}",
    String::from_utf8_lossy(&fsvg_png.stderr)
  );
  let fsvg_bytes = fs::read(dir.join("f-2-svg.png")).unwrap();
  assert_eq!(png_pixel(&fsvg_bytes, 50, 5), [0xdc, 0x26, 0x26, 0xff]);

  // Backdrop-filter spanning the page boundary must preserve its backdrop source above the break
  // in SVG, while culling both on a later page where the backdrop is off-page.
  fs::write(
    dir.join("backdrop.html"),
    r#"<style>
      @page { size: 200px 100px; margin: 0; }
      body { margin: 0; }
      .wrap { position: relative; display: inline-block; width: 200px; height: 260px; }
      .bg { position: absolute; top: 85px; left: 0; width: 200px; height: 15px; background: #dc2626; }
      .glass { position: absolute; top: 80px; left: 0; width: 200px; height: 60px; backdrop-filter: blur(12px); }
    </style>
    <div class="wrap"><div class="bg"></div><div class="glass"></div></div>"#,
  )
  .unwrap();

  let bsvg = dir.takumi(&["backdrop.html", "-o", "b-%d.svg"]);
  assert!(
    bsvg.status.success(),
    "{}",
    String::from_utf8_lossy(&bsvg.stderr)
  );
  let bs2 = fs::read_to_string(dir.join("b-2.svg")).unwrap();
  let bs3 = fs::read_to_string(dir.join("b-3.svg")).unwrap();
  assert!(
    bs2.contains("#dc2626"),
    "expected red backdrop source preserved on page 2 SVG: {bs2}"
  );
  assert!(
    !bs3.contains("#dc2626"),
    "expected off-page backdrop source culled on page 3 SVG: {bs3}"
  );
}

#[test]
fn cross_page_shadow_and_filter_report_missing_glyphs_on_receiving_page() {
  let dir = TempDir::new("page-images-shadow-filter-glyph");

  // Off-page missing glyph whose text-shadow reaches page 2 must be reported on page 2.
  fs::write(
    dir.join("text-shadow-glyph.html"),
    r#"<style>
      @page { size: 200px 100px; margin: 0 }
      body { margin: 0 }
    </style>
    <span style="display:inline-block;vertical-align:top;width:100px;height:200px;text-shadow:0 100px 0 red">漢</span>"#,
  )
  .unwrap();

  // Off-page missing glyph whose filter drop-shadow reaches page 2 must be reported on page 2.
  fs::write(
    dir.join("filter-glyph.html"),
    r#"<style>
      @page { size: 200px 100px; margin: 0 }
      body { margin: 0 }
    </style>
    <div style="display:inline-block;width:100px;height:200px;filter:drop-shadow(0 100px 0 red)">漢</div>"#,
  )
  .unwrap();

  for (fixture, prefix) in [
    ("text-shadow-glyph.html", "ts"),
    ("filter-glyph.html", "flt"),
  ] {
    for ext in ["png", "svg"] {
      let out = dir.takumi(&[
        fixture,
        "-o",
        &format!("{prefix}-%d.{ext}"),
        "--pages",
        "2",
        "--deny-warnings",
      ]);
      assert!(
        !out.status.success(),
        "{fixture} ({ext}) page 2 should fail under --deny-warnings for missing U+6F22"
      );
      let stderr = String::from_utf8_lossy(&out.stderr);
      assert!(
        stderr.contains("U+6F22"),
        "{fixture} ({ext}) page 2 stderr should name U+6F22, got: {stderr}"
      );
    }
  }
}

#[test]
fn scaled_text_shadow_reaching_next_page_is_retained_in_raster_svg_and_warnings() {
  let dir = TempDir::new("page-images-scaled-shadow");
  // Local line [20, 30) under scale(4) maps to scene [80, 120); a 15px local downward shadow
  // reaches 60 scene px to [140, 180), crossing onto page 2 (which starts at y = 150).
  fs::write(
    dir.join("scaled-shadow.html"),
    r#"<style>
      @page { size: 300px 150px; margin: 0 }
      body { margin: 0; background: #ffffff }
      .page-wrap { display: inline-block; width: 300px; height: 300px; }
      .scaled {
        transform: scale(4);
        transform-origin: 0 0;
        padding-top: 20px;
        font-size: 10px;
        line-height: 10px;
        color: #000000;
        text-shadow: 0 15px 0 #dc2626;
      }
    </style>
    <div class="page-wrap"><div class="scaled">MMMMM</div></div>"#,
  )
  .unwrap();

  let png = dir.takumi(&["scaled-shadow.html", "-o", "ss-%d.png", "--pages", "2"]);
  assert!(
    png.status.success(),
    "{}",
    String::from_utf8_lossy(&png.stderr)
  );
  let p2 = fs::read(dir.join("ss-2.png")).unwrap();
  let Ok(ImageSource::Bitmap(picture)) = ImageSource::from_bytes(&p2) else {
    panic!("expected PNG bitmap");
  };
  let has_red = picture
    .data()
    .as_chunks::<4>()
    .0
    .iter()
    .any(|px| px[0] > 180 && px[1] < 80 && px[2] < 80 && px[3] > 200);
  assert!(
    has_red,
    "expected scaled text-shadow red pixels on page 2 PNG"
  );

  let svg = dir.takumi(&["scaled-shadow.html", "-o", "ss-%d.svg", "--pages", "2"]);
  assert!(
    svg.status.success(),
    "{}",
    String::from_utf8_lossy(&svg.stderr)
  );
  let svg_png = dir.takumi(&["ss-2.svg", "-o", "ss-2-svg.png"]);
  assert!(
    svg_png.status.success(),
    "{}",
    String::from_utf8_lossy(&svg_png.stderr)
  );
  let s2_png = fs::read(dir.join("ss-2-svg.png")).unwrap();
  let Ok(ImageSource::Bitmap(svg_picture)) = ImageSource::from_bytes(&s2_png) else {
    panic!("expected PNG bitmap from rasterised ss-2.svg");
  };
  let svg_has_red = svg_picture
    .data()
    .as_chunks::<4>()
    .0
    .iter()
    .any(|px| px[0] > 180 && px[1] < 80 && px[2] < 80 && px[3] > 200);
  assert!(
    svg_has_red,
    "expected scaled text-shadow red pixels when rasterising page 2 SVG"
  );

  // Same geometry with an uncovered glyph must report U+6F22 on page 2.
  fs::write(
    dir.join("scaled-shadow-glyph.html"),
    r#"<style>
      @page { size: 300px 150px; margin: 0 }
      body { margin: 0 }
      .page-wrap { display: inline-block; width: 300px; height: 300px; }
      .scaled {
        transform: scale(4);
        transform-origin: 0 0;
        padding-top: 20px;
        font-size: 10px;
        line-height: 10px;
        text-shadow: 0 15px 0 #dc2626;
      }
    </style>
    <div class="page-wrap"><div class="scaled">漢</div></div>"#,
  )
  .unwrap();

  for ext in ["png", "svg"] {
    let out = dir.takumi(&[
      "scaled-shadow-glyph.html",
      "-o",
      &format!("ssg-%d.{ext}"),
      "--pages",
      "2",
      "--deny-warnings",
    ]);
    assert!(
      !out.status.success(),
      "scaled-shadow-glyph ({ext}) page 2 should fail under --deny-warnings"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
      stderr.contains("U+6F22"),
      "scaled-shadow-glyph ({ext}) stderr should name U+6F22, got: {stderr}"
    );
  }
}

#[test]
fn chained_backdrop_filters_preserve_earlier_backdrop_input_across_page_break() {
  let dir = TempDir::new("page-images-chained-backdrop");
  // Both the red source [82, 97) and Backdrop A [80, 99) sit entirely above page 2 [100, 200),
  // while Backdrop B [80, 140) crosses onto page 2. Because page 2 shows a backdrop filter,
  // vertical culling is disabled for page 2 so Backdrop B blurs both the source and Backdrop A
  // onto page 2 identically to the unpaginated document. Page 3 [200, 300) has no visible
  // backdrop and still culls the source.
  let body = r#"
      body { margin: 0; background: #ffffff }
      .wrap { position: relative; display: inline-block; width: 200px; height: 260px; }
      .src { position: absolute; top: 82px; left: 0; width: 200px; height: 15px; background: #dc2626; }
      .bd-a { position: absolute; top: 80px; left: 0; width: 200px; height: 19px; background: rgba(37, 99, 235, 0.5); backdrop-filter: blur(8px); }
      .bd-b { position: absolute; top: 80px; left: 0; width: 200px; height: 60px; backdrop-filter: blur(12px); }
    </style>
    <div class="wrap"><div class="src"></div><div class="bd-a"></div><div class="bd-b"></div></div>"#;
  fs::write(
    dir.join("chained.html"),
    format!("<style>@page {{ size: 200px 100px; margin: 0 }}{body}"),
  )
  .unwrap();
  fs::write(
    dir.join("chained-ref.html"),
    format!("<style>@page {{ size: 200px 300px; margin: 0 }}{body}"),
  )
  .unwrap();

  let bsvg = dir.takumi(&["chained.html", "-o", "cb-%d.svg"]);
  assert!(
    bsvg.status.success(),
    "{}",
    String::from_utf8_lossy(&bsvg.stderr)
  );
  let ref_svg = dir.takumi(&["chained-ref.html", "-o", "cb-ref-%d.svg"]);
  assert!(
    ref_svg.status.success(),
    "{}",
    String::from_utf8_lossy(&ref_svg.stderr)
  );
  for (svg, png) in [
    ("cb-2.svg", "cb-2-svg.png"),
    ("cb-ref-1.svg", "cb-ref-1-svg.png"),
    ("cb-3.svg", "cb-3-svg.png"),
  ] {
    let out = dir.takumi(&[svg, "-o", png]);
    assert!(
      out.status.success(),
      "{}",
      String::from_utf8_lossy(&out.stderr)
    );
  }

  let decode = |name: &str| {
    let bytes = fs::read(dir.join(name)).unwrap();
    let Ok(ImageSource::Bitmap(picture)) = ImageSource::from_bytes(&bytes) else {
      panic!("expected PNG bitmap for {name}");
    };
    picture
  };
  let page2 = decode("cb-2-svg.png");
  let reference = decode("cb-ref-1-svg.png");
  let page3 = decode("cb-3-svg.png");

  // Page 2 top pixels carry the purple tint blended from the red source and blue Backdrop A.
  let top_px = page2.data().as_chunks::<4>().0[100];
  assert!(
    top_px[0] > top_px[1] + 10 && top_px[2] > top_px[1] + 15,
    "expected blurred red+blue backdrop pixels at top of page 2 SVG, got {top_px:?}"
  );

  // Page 2 matches the [100, 200) band of the single-page reference SVG.
  let p2_pixels = page2.data().as_chunks::<4>().0;
  let ref_band = &reference.data().as_chunks::<4>().0[200 * 100..200 * 200];
  assert_eq!(p2_pixels.len(), ref_band.len());
  let max_diff = p2_pixels
    .iter()
    .zip(ref_band)
    .flat_map(|(a, b)| a.iter().zip(b).map(|(&x, &y)| x.abs_diff(y)))
    .max()
    .unwrap_or(0);
  assert!(
    max_diff <= 6,
    "expected page 2 SVG pixels to match unpaginated reference band (max_diff={max_diff})"
  );

  // Page 3 has no visible backdrop: pixels stay white and the off-page source is culled.
  assert!(
    page3
      .data()
      .as_chunks::<4>()
      .0
      .iter()
      .all(|&px| px == [255, 255, 255, 255]),
    "expected page 3 SVG to draw pure white"
  );
  let s3 = fs::read_to_string(dir.join("cb-3.svg")).unwrap();
  assert!(
    !s3.contains("#dc2626"),
    "expected off-page source still culled on page 3 SVG: {s3}"
  );
}

#[cfg(unix)]
#[test]
fn non_utf8_output_pattern_writes_numbered_pages() {
  use std::ffi::OsStr;
  use std::os::unix::ffi::OsStrExt;
  use std::process::Command;

  let dir = TempDir::new("page-images-non-utf8");
  fs::write(
    dir.join("two.html"),
    r#"<style>@page { size: 120px 80px; margin: 0; } body { margin: 0; }</style>
       <div style="height:80px;background:#dc2626"></div>
       <div style="height:80px;background:#16a34a"></div>"#,
  )
  .unwrap();

  let out_arg = OsStr::from_bytes(b"page-\xff-%d.png");
  let output = Command::new(env!("CARGO_BIN_EXE_takumi"))
    .current_dir(dir.join("."))
    .arg("two.html")
    .arg("-o")
    .arg(out_arg)
    .output()
    .unwrap();
  assert!(
    output.status.success(),
    "{}",
    String::from_utf8_lossy(&output.stderr)
  );
  assert!(dir.join(OsStr::from_bytes(b"page-\xff-1.png")).exists());
  assert!(dir.join(OsStr::from_bytes(b"page-\xff-2.png")).exists());
  assert!(!dir.join(out_arg).exists());
}
