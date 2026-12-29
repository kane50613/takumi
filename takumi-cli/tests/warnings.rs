//! Runs `takumi` on a document that warns, with and without `--deny-warnings`.

use std::{
  env, fs,
  process::{Command, Output},
};

mod common;

use common::TempDir;

const PAGE: &str = r#"<style>
  p { colr: red; cursor: pointer; -webkit-font-smoothing: antialiased }
</style>
<p style="widht: 1px">One</p><p style="widht: 1px">Two</p>"#;

fn render(name: &str, html: &str, flags: &[&str]) -> (Output, TempDir) {
  let dir = TempDir::new(&format!("warnings-{name}"));
  let image = dir.join("out.png");

  fs::write(dir.join("page.html"), html).unwrap();

  let output = Command::new(env!("CARGO_BIN_EXE_takumi"))
    .arg("image")
    .arg(dir.join("page.html"))
    .arg("-o")
    .arg(&image)
    .args(flags)
    .output()
    .expect("runs takumi");

  (output, dir)
}

#[test]
fn an_unsupported_property_warns_once_with_its_place() {
  let (output, dir) = render("plain", PAGE, &[]);
  let messages = String::from_utf8(output.stderr).unwrap();

  assert!(output.status.success(), "{messages}");
  assert!(dir.join("out.png").exists());
  assert_eq!(
    messages.lines().collect::<Vec<_>>(),
    [
      "warning: ignored the property `widht` at line 1, column 7 of its style sheet or `style` attribute, since takumi does not support it. Check its spelling.",
      "warning: ignored the property `colr` at line 2, column 12 of its style sheet or `style` attribute, since takumi does not support it. Check its spelling.",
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
    messages.lines().collect::<Vec<_>>(),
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
    messages.lines().collect::<Vec<_>>(),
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

    assert_eq!(messages.lines().count(), 1, "{property}: {messages}");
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

  let output = Command::new(env!("CARGO_BIN_EXE_takumi"))
    .args(["image", "--list-resources", "--deny-warnings"])
    .arg(dir.join("page.html"))
    .output()
    .expect("runs takumi");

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

  let output = Command::new(env!("CARGO_BIN_EXE_takumi"))
    .arg("pdf")
    .arg(dir.join("page.html"))
    .arg("-o")
    .arg(dir.join("out.pdf"))
    .args(["--page", "A4", "--deny-warnings"])
    .output()
    .expect("runs takumi");
  let messages = String::from_utf8(output.stderr).unwrap();

  assert!(output.status.success(), "{messages}");
  assert_eq!(messages, "");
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
    messages.lines().collect::<Vec<_>>(),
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
  assert_eq!(messages.lines().count(), 2, "{messages}");
  assert!(!messages.contains("left out the image"), "{messages}");
}

#[test]
fn a_failed_pdf_keeps_the_previous_file() {
  let dir = TempDir::new("pdf-previous");
  let path = dir.join("report.pdf");
  fs::write(&path, "previous report").unwrap();
  fs::write(dir.join("page.html"), PAGE).unwrap();
  let output = Command::new(env!("CARGO_BIN_EXE_takumi"))
    .arg("pdf")
    .arg(dir.join("page.html"))
    .arg("-o")
    .arg(&path)
    .arg("--deny-warnings")
    .output()
    .unwrap();
  assert!(!output.status.success());
  assert_eq!(fs::read(path).unwrap(), b"previous report");
}

#[cfg(unix)]
#[test]
fn writing_a_pdf_follows_the_existing_link() {
  let dir = TempDir::new("pdf-link");
  let target = dir.join("previous.pdf");
  let link = dir.join("current.pdf");
  fs::write(&target, "previous report").unwrap();
  std::os::unix::fs::symlink(&target, &link).unwrap();
  fs::write(dir.join("page.html"), "<p>New report</p>").unwrap();
  let output = Command::new(env!("CARGO_BIN_EXE_takumi"))
    .arg("pdf")
    .arg(dir.join("page.html"))
    .arg("-o")
    .arg(&link)
    .output()
    .unwrap();
  assert!(
    output.status.success(),
    "{}",
    String::from_utf8_lossy(&output.stderr)
  );
  assert!(link.is_symlink());
  assert!(fs::read(target).unwrap().starts_with(b"%PDF-"));
}
