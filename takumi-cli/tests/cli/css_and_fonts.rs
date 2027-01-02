//! Tests `--css <file or rules>` and directory support for `--font <file or dir>`.

use std::{
  fs,
  io::{Read, Write},
  net::TcpListener,
  thread,
};

use crate::common::TempDir;

const FONT_BYTES: &[u8] = include_bytes!("../../assets/Geist[wght].woff2");

/// 1x1 red PNG for testing sibling images referenced from `--css`.
const RED_PNG: &[u8] = &[
  0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
  0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
  0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00,
  0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E,
  0x44, 0xAE, 0x42, 0x60, 0x82,
];

#[test]
fn inline_css_overrides_page_rules_and_works_for_paint_and_pdf() {
  let dir = TempDir::new("css-inline");
  fs::write(
    dir.join("page.html"),
    r#"<style>
      .banner { width: 100px; height: 40px; background: red; }
      .box { width: 100px; height: 40px; background: #112233; }
    </style>
    <div class="banner">Cookie</div>
    <div class="box" style="background: #112233">Keep</div>"#,
  )
  .unwrap();

  let paint = dir.takumi(&[
    "paint",
    "page.html",
    "--css",
    ".banner { display: none }",
    "--css",
    ".box { background: #445566 !important }",
  ]);
  let stdout = String::from_utf8_lossy(&paint.stdout);
  assert!(
    paint.status.success(),
    "{}",
    String::from_utf8_lossy(&paint.stderr)
  );
  assert!(!stdout.contains("Cookie"), "{stdout}");
  assert!(stdout.contains("Keep"), "{stdout}");
  assert!(stdout.contains("#445566"), "{stdout}");

  let pdf = dir.takumi(&[
    "page.html",
    "-o",
    "out.pdf",
    "--css",
    ".banner { display: none }",
  ]);
  assert!(
    pdf.status.success(),
    "{}",
    String::from_utf8_lossy(&pdf.stderr)
  );
  assert!(fs::read(dir.join("out.pdf")).unwrap().starts_with(b"%PDF"));
}

#[test]
fn repeatable_css_applies_in_order_after_page_sheets() {
  let dir = TempDir::new("css-order");
  fs::write(
    dir.join("page.html"),
    r#"<style>.card { width: 80px; height: 40px; background: #111111; }</style>
    <div class="card">Hi</div>"#,
  )
  .unwrap();

  let paint = dir.takumi(&[
    "paint",
    "page.html",
    "--css",
    ".card { background: #222222 }",
    "--css",
    ".card { background: #333333 }",
  ]);
  let stdout = String::from_utf8_lossy(&paint.stdout);
  assert!(
    paint.status.success(),
    "{}",
    String::from_utf8_lossy(&paint.stderr)
  );
  assert!(stdout.contains("#333333"), "{stdout}");
  assert!(!stdout.contains("#222222"), "{stdout}");
}

#[test]
fn a_css_file_applies_to_a_remote_page_and_opens_no_folder() {
  let dir = TempDir::new("css-file-siblings");
  let theme = dir.join("theme");
  fs::create_dir_all(&theme).unwrap();
  fs::write(theme.join("bg.png"), RED_PNG).unwrap();
  fs::write(theme.join("brand.woff2"), FONT_BYTES).unwrap();
  fs::write(theme.join("tokens.css"), ".banner { display: none; }").unwrap();
  fs::write(
    theme.join("override.css"),
    r#"@import "tokens.css";
@font-face { font-family: Brand; src: url("brand.woff2"); }
body { font-family: Brand; background-image: url("bg.png"); }"#,
  )
  .unwrap();

  let listener = TcpListener::bind("127.0.0.1:0").unwrap();
  let addr = listener.local_addr().unwrap();
  let picture = url::Url::from_file_path(theme.join("bg.png")).unwrap();
  let server = thread::spawn(move || {
    if let Ok((mut stream, _)) = listener.accept() {
      let mut buf = [0u8; 1024];
      let _ = stream.read(&mut buf);
      let body = format!(
        "<html><body><div class=\"banner\">Ad</div><p>Hello</p><img src=\"{picture}\"></body></html>"
      );
      let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
      );
      let _ = stream.write_all(response.as_bytes());
      let _ = stream.write_all(body.as_bytes());
    }
  });

  let url = format!("http://{addr}/index.html");
  let remote = dir.takumi(&["paint", &url, "--css", "theme/override.css"]);
  let _ = server.join();
  let painted = String::from_utf8_lossy(&remote.stdout);
  let warned = String::from_utf8_lossy(&remote.stderr);

  assert!(remote.status.success(), "{warned}");
  assert!(painted.contains("Hello"), "{painted}");
  for file in ["bg.png", "brand.woff2", "tokens.css"] {
    assert!(warned.contains(file), "{file} was read: {warned}");
  }

  fs::create_dir_all(dir.join("site")).unwrap();
  fs::write(
    dir.join("site/page.html"),
    "<div class=banner>Ad</div><p>Hello</p>",
  )
  .unwrap();
  let allowed = dir.takumi(&[
    "paint",
    "site/page.html",
    "--css",
    "theme/override.css",
    "--allow-read",
    "theme",
    "--deny-warnings",
  ]);
  let painted = String::from_utf8_lossy(&allowed.stdout);

  assert!(
    allowed.status.success(),
    "{}",
    String::from_utf8_lossy(&allowed.stderr)
  );
  assert!(
    painted.contains("Hello") && !painted.contains("Ad\""),
    "{painted}"
  );
}

#[test]
fn css_rejects_stdin_dash_and_missing_file() {
  let dir = TempDir::new("css-errors");
  fs::write(dir.join("page.html"), "<p>Hi</p>").unwrap();

  let dash = dir.takumi(&["page.html", "-o", "out.png", "--css", "-"]);
  let dash_err = String::from_utf8_lossy(&dash.stderr);
  assert_eq!(dash.status.code(), Some(2), "{dash_err}");
  assert!(dash_err.contains("`--css`"), "{dash_err}");

  let missing = dir.takumi(&["page.html", "-o", "out.png", "--css", "nope.css"]);
  let missing_err = String::from_utf8_lossy(&missing.stderr);
  assert!(!missing.status.success());
  assert!(missing_err.contains("`--css nope.css`"), "{missing_err}");
}

#[test]
fn font_directory_loads_fonts_non_recursively_and_ignores_other_files() {
  let dir = TempDir::new("font-dir");
  fs::write(dir.join("page.html"), "<p>Hello</p>").unwrap();

  let fonts_dir = dir.join("fonts");
  let nested = fonts_dir.join("nested");
  fs::create_dir_all(&nested).unwrap();
  fs::write(fonts_dir.join("Geist.woff2"), FONT_BYTES).unwrap();
  fs::write(fonts_dir.join("README.md"), "not a font").unwrap();
  // Corrupt font in a subdirectory: non-recursive loading must ignore it.
  fs::write(nested.join("corrupt.ttf"), b"not a valid font").unwrap();

  let ok = dir.takumi(&[
    "page.html",
    "-o",
    "ok.png",
    "--font",
    "fonts",
    "--deny-warnings",
  ]);
  assert!(
    ok.status.success(),
    "{}",
    String::from_utf8_lossy(&ok.stderr)
  );

  let bad_dir = dir.join("bad-fonts");
  fs::create_dir_all(&bad_dir).unwrap();
  fs::write(bad_dir.join("broken.ttf"), b"not a valid font").unwrap();

  let bad = dir.takumi(&["page.html", "-o", "bad.png", "--font", "bad-fonts"]);
  let bad_err = String::from_utf8_lossy(&bad.stderr);
  assert!(!bad.status.success());
  assert!(bad_err.contains("broken.ttf"), "{bad_err}");

  let empty_dir = dir.join("empty-fonts");
  fs::create_dir_all(&empty_dir).unwrap();
  fs::write(empty_dir.join("notes.txt"), "nothing here").unwrap();

  let empty = dir.takumi(&[
    "page.html",
    "-o",
    "empty.png",
    "--font",
    "empty-fonts",
    "--deny-warnings",
  ]);
  let empty_err = String::from_utf8_lossy(&empty.stderr);
  assert!(!empty.status.success());
  assert!(empty_err.contains("no font files found"), "{empty_err}");
}
