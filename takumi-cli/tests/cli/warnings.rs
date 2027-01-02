//! Runs `takumi` on a document that warns, with and without `--deny-warnings`.

use std::{fs, process::Output};

use crate::common::{TempDir, image};

const PAGE: &str = r#"<style>
  p { colr: red; cursor: pointer; -webkit-font-smoothing: antialiased }
</style>
<p style="widht: 1px">One</p><p style="widht: 1px">Two</p>"#;

fn warning_lines(stderr: &str) -> Vec<&str> {
  stderr
    .lines()
    .filter(|line| line.starts_with("warning: "))
    .collect()
}

fn render(name: &str, html: &str, flags: &[&str]) -> (Output, TempDir) {
  image(&format!("warnings-{name}"), html, flags)
}

#[test]
fn an_unsupported_property_warns_once_with_its_place() {
  let (output, dir) = render("plain", PAGE, &[]);
  let messages = String::from_utf8(output.stderr).unwrap();

  assert!(output.status.success(), "{messages}");
  assert!(dir.join("out.png").exists());
  assert_eq!(
    warning_lines(&messages),
    [
      "warning: ignored the property `widht` at line 1, column 7 of its style sheet or `style` attribute, since takumi does not support it. Check its spelling. Run `takumi css widht` to check supported properties.",
      "warning: ignored the property `colr` at line 2, column 12 of its style sheet or `style` attribute, since takumi does not support it. Check its spelling. Run `takumi css colr` to check supported properties.",
    ]
  );
}

#[test]
fn a_dropped_value_warns_only_without_a_fallback() {
  let page = r#"<style>
  p { display: flexx; transform: skeww(3deg) }
  p { display: block; display: run-in; width: 1px }
  p { width: wat; width: 1px; background: red; background-image: paint(dots) }
  p { width: -moz-fit-content; display: -ms-flexbox }
  .absent { display: flexx } p:hover { color: reed }
  @supports (colr: red) or (display: flexx) { p { color: red } }
</style>
<p style="color: reed">One</p><p style="color: red; color: reed">Two</p>"#;
  let (output, _dir) = render("values", page, &[]);
  let messages = String::from_utf8(output.stderr).unwrap();
  let warning = |declaration: &str, line: u32, column: u32| {
    format!(
      "warning: ignored `{declaration}` at line {line}, column {column} of its style sheet or `style` attribute, since takumi cannot read the value. Check its spelling."
    )
  };

  assert!(output.status.success(), "{messages}");
  assert_eq!(
    warning_lines(&messages),
    [
      warning("color: reed", 1, 1),
      warning("display: flexx", 2, 7),
      warning("transform: skeww(3deg)", 2, 23),
    ]
  );
}

#[test]
fn an_empty_src_warns_that_the_image_is_left_out() {
  let (output, _dir) = render("empty-src", r#"<img src=""><img>"#, &[]);
  let messages = String::from_utf8(output.stderr).unwrap();

  assert!(output.status.success(), "{messages}");
  assert_eq!(
    warning_lines(&messages),
    ["warning: left out the image of an <img>, since its `src` is empty."]
  );
}

#[test]
fn deny_warnings_fails_before_writing() {
  let (output, dir) = render("deny", PAGE, &["--deny-warnings"]);
  let messages = String::from_utf8(output.stderr).unwrap();

  assert_eq!(output.status.code(), Some(1), "{messages}");
  assert!(!dir.join("out.png").exists());
  assert!(
    messages.contains("error: `--deny-warnings` is set and the command raised 2 warnings"),
    "{messages}"
  );
}

#[test]
fn deny_warnings_counts_the_warnings_quiet_hides() {
  let (output, dir) = render("quiet", PAGE, &["--deny-warnings", "-q"]);
  let messages = String::from_utf8(output.stderr).unwrap();

  assert_eq!(output.status.code(), Some(1), "{messages}");
  assert!(!dir.join("out.png").exists());
  assert!(!messages.contains("warning: "), "{messages}");
}

#[test]
fn deny_warnings_counts_a_character_no_font_draws() {
  let (output, _) = render("glyph", "<p>你</p>", &["--deny-warnings"]);
  let messages = String::from_utf8(output.stderr).unwrap();

  assert_eq!(output.status.code(), Some(1), "{messages}");
  assert!(messages.contains("raised 1 warning,"), "{messages}");
}

#[test]
fn deny_warnings_passes_a_document_that_raises_none() {
  let (output, dir) = render(
    "clean",
    "<p style=\"cursor: pointer\">One</p>",
    &["--deny-warnings"],
  );

  assert!(output.status.success());
  assert!(dir.join("out.png").exists());
}

#[test]
fn quiet_hides_warnings_under_log() {
  let (output, dir) = render("quiet-log", PAGE, &["-q", "--log", "info"]);
  let messages = String::from_utf8(output.stderr).unwrap();

  assert!(output.status.success(), "{messages}");
  assert!(dir.join("out.png").exists());
  assert!(!messages.contains("warning: "), "{messages}");
  assert!(messages.contains("render: "), "{messages}");
}

#[test]
fn a_property_that_can_change_a_static_render_warns() {
  for property in [
    "scrollbar-gutter: stable",
    "will-change: transform",
    "text-rendering: optimizeSpeed",
  ] {
    let (output, _) = render(
      "static",
      &format!("<p style=\"{property}; scroll-behavior: smooth\">One</p>"),
      &[],
    );
    let messages = String::from_utf8(output.stderr).unwrap();

    assert_eq!(warning_lines(&messages).len(), 1, "{property}: {messages}");
  }
}

#[test]
fn deny_warnings_writes_no_resource_listing() {
  let dir = TempDir::new("warnings-listing");

  fs::write(
    dir.join("page.html"),
    format!("{PAGE}<img src=\"logo.png\">"),
  )
  .unwrap();

  let output = dir.takumi(&["--list-resources", "--deny-warnings", "page.html"]);

  assert_eq!(output.status.code(), Some(1));
  assert!(output.stdout.is_empty(), "{:?}", output.stdout);
}

#[test]
fn a_page_size_raises_no_warning() {
  let dir = TempDir::new("warnings-page-size");

  fs::write(
    dir.join("page.html"),
    "<style>@page { size: letter; margin: 2cm }</style><p>One</p>",
  )
  .unwrap();

  let output = dir.takumi(&[
    "page.html",
    "-o",
    "out.pdf",
    "--page",
    "A4",
    "--deny-warnings",
  ]);
  let messages = String::from_utf8(output.stderr).unwrap();

  assert!(output.status.success(), "{messages}");
  assert!(warning_lines(&messages).is_empty(), "{messages}");
}

#[test]
fn a_missing_first_font_family_warns_once() {
  let html = r#"<style>
  h1 { font-family: "Playfair Display", serif; font-weight: 700 }
  p { font-family: "Playfair Display", serif }
  footer { font-family: ui-sans-serif, system-ui, "Apple Color Emoji" }
  aside { font-family: "Playfair Display", Geist, serif }
  nav { font-family: -Apple-System, blinkmacsystemfont, sans-serif }
</style>
<h1>Title</h1><p>Body</p><footer>Footer</footer><aside>Aside</aside><nav>Nav</nav>"#;
  let (output, _dir) = render("font-family", html, &[]);
  let messages = String::from_utf8(output.stderr).unwrap();

  assert!(output.status.success(), "{messages}");
  assert_eq!(
    warning_lines(&messages),
    [
      "warning: no face is loaded for font-family \"Playfair Display\", so text falls back to the next family that has one. Load the font, or check the name in font-family."
    ]
  );
}

#[test]
fn a_form_control_raises_no_warning() {
  let (output, _dir) = render(
    "form-control",
    r#"<input value="Ada"><textarea>Notes</textarea><button>Send</button>"#,
    &["--deny-warnings"],
  );

  assert!(
    output.status.success(),
    "{}",
    String::from_utf8_lossy(&output.stderr)
  );
}

#[test]
fn an_image_it_cannot_read_warns_once() {
  let page = r#"<style>div { width: 10px; height: 10px; background-image: url(logo.png) }</style>
<img src="covers/friday.png"><div></div>"#;
  let (output, _dir) = render("missing-image", page, &[]);
  let messages = String::from_utf8(output.stderr).unwrap();

  assert!(output.status.success(), "{messages}");
  assert_eq!(warning_lines(&messages).len(), 2, "{messages}");
  assert!(!messages.contains("left out the image"), "{messages}");
}

#[test]
fn outside_root_resources_warn_and_continue() {
  let dir = TempDir::new("outside-root-warn");
  let site = dir.join("site");
  fs::create_dir_all(&site).unwrap();
  fs::write(dir.join("outside.css"), "body { color: red }").unwrap();
  fs::write(
    site.join("page.html"),
    r#"<link rel="stylesheet" href="../outside.css"><img src="/static/a.svg"><img src="/a.svg"><p>Ok</p>"#,
  )
  .unwrap();

  let output = dir.takumi(&["site/page.html", "-o", "out.png"]);
  let stderr = String::from_utf8_lossy(&output.stderr);
  assert!(output.status.success(), "{stderr}");
  assert!(dir.join("out.png").exists());
  assert!(stderr.contains("warning:"), "{stderr}");
  assert!(
    stderr.contains("outside the readable directories"),
    "{stderr}"
  );
  assert!(stderr.contains("leading `/`"), "{stderr}");

  let denied = dir.takumi(&["site/page.html", "-o", "denied.png", "--deny-warnings"]);
  assert_eq!(denied.status.code(), Some(1));
  assert!(!dir.join("denied.png").exists());
}

#[test]
fn stdin_sibling_image_warns_and_names_root_dot() {
  use std::io::Write;
  use std::process::{Command, Stdio};

  let dir = TempDir::new("stdin-root-dot");
  fs::write(dir.join("logo.png"), b"").unwrap();

  let mut child = Command::new(env!("CARGO_BIN_EXE_takumi"))
    .current_dir(dir.join("."))
    .args(["-", "-o", "out.png"])
    .stdin(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .expect("runs takumi");

  child
    .stdin
    .take()
    .unwrap()
    .write_all(br#"<img src="logo.png"><p>Hello</p>"#)
    .unwrap();
  let output = child.wait_with_output().unwrap();
  let stderr = String::from_utf8_lossy(&output.stderr);

  assert!(output.status.success(), "{stderr}");
  assert!(dir.join("out.png").exists());
  assert!(stderr.contains("`--root .`"), "{stderr}");
}

#[test]
fn projective_3d_warns_once_in_native_pdf_and_svg() {
  let page = r#"<div style="width:200px;height:120px;background:#fff;perspective:500px;display:flex;gap:12px">
    <div style="width:60px;height:60px;background:#2563eb;transform:rotateY(35deg)"></div>
    <div style="width:60px;height:60px;background:#dc2626;transform:rotateX(35deg)"></div>
  </div>"#;
  let dir = TempDir::new("projective-vector-warnings");
  fs::write(dir.join("page.html"), page).unwrap();

  let pdf_out = dir.takumi(&["page.html", "-o", "out.pdf"]);
  let pdf_err = String::from_utf8(pdf_out.stderr).unwrap();
  assert!(pdf_out.status.success(), "{pdf_err}");
  let pdf_bytes = fs::read(dir.join("out.pdf")).unwrap();
  assert!(pdf_bytes.starts_with(b"%PDF-"));
  let pdf_warnings = warning_lines(&pdf_err);
  assert_eq!(pdf_warnings.len(), 1, "{pdf_warnings:?}");
  assert!(pdf_warnings[0].contains("PDF"), "{pdf_warnings:?}");

  let svg_out = dir.takumi(&[
    "page.html",
    "-o",
    "out.svg",
    "--width",
    "200",
    "--height",
    "120",
  ]);
  let svg_err = String::from_utf8(svg_out.stderr).unwrap();
  assert!(svg_out.status.success(), "{svg_err}");
  let svg_text = fs::read_to_string(dir.join("out.svg")).unwrap();
  assert!(svg_text.contains("matrix("));
  let svg_warnings = warning_lines(&svg_err);
  assert_eq!(svg_warnings.len(), 1, "{svg_warnings:?}");
  assert!(svg_warnings[0].contains("SVG"), "{svg_warnings:?}");
}
