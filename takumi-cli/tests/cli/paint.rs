//! Runs `takumi paint` and reads what it says of a document.

use std::{env, fs, path::Path, process::Command};

use crate::common::TempDir;

const PAGE: &str = r#"<style>
  body { margin: 0 }
  #card { width: 300px; height: 100px; background: #0f172a; color: white; overflow: hidden }
  .ghost { position: absolute; left: 900px; top: 0; width: 20px; height: 20px; background: red }
</style>
<div id="card"><h1 class="title big">Hello</h1><div class="ghost"></div><p style="height: 0"></p><section style="opacity: 0; position: absolute; top: 0">faded <b>deep</b></section><p class="unseen" style="visibility: hidden; position: absolute; top: 0; margin: 0">unseen</p><span>shown<em style="opacity: 0">inline</em><i style="visibility: hidden">hidden</i></span></div>"#;

fn paint(name: &str, arguments: &[&str]) -> String {
  paint_html(name, PAGE, arguments)
}

fn paint_html(name: &str, html: &str, arguments: &[&str]) -> String {
  let dir = TempDir::new(&format!("paint-{name}"));

  fs::write(dir.join("page.html"), html).unwrap();

  let output = Command::new(env!("CARGO_BIN_EXE_takumi"))
    .arg("paint")
    .arg(dir.join("page.html"))
    .args(["-o", "-", "--width", "300", "--height", "100"])
    .args(arguments)
    .output()
    .expect("runs takumi");

  assert!(
    output.status.success(),
    "{}",
    String::from_utf8_lossy(&output.stderr)
  );
  String::from_utf8(output.stdout).unwrap()
}

#[test]
fn a_box_across_an_edge_is_cut_off() {
  let outline = paint_html(
    "cut-off",
    r#"<style>body { margin: 0 } div { position: absolute; width: 50px; height: 40px; background: red }</style><div id="bottom" style="left: 10px; top: 80px"></div><div id="corner" style="left: 280px; top: 80px"></div><div id="inside" style="left: 10px; top: 10px"></div>"#,
    &[],
  );
  let line = |needle: &str| {
    outline
      .lines()
      .find(|line| line.contains(needle))
      .unwrap_or_else(|| panic!("nothing holds {needle:?} in:\n{outline}"))
  };

  assert!(
    line("div#bottom").ends_with("cut off at the bottom edge"),
    "{outline}"
  );
  assert!(
    line("div#corner").ends_with("cut off at the right and bottom edges"),
    "{outline}"
  );
  assert!(!line("div#inside").contains("cut off"), "{outline}");
}

#[test]
fn the_color_scheme_picks_the_prefers_color_scheme_rules() {
  let html = r#"<style>
  body { background: #ffffff }
  @media (prefers-color-scheme: dark) { body { background: #111111 } }
</style><p>One</p>"#;
  let canvas = |arguments: &[&str]| {
    let outline = paint_html("color-scheme", html, arguments);

    outline
      .lines()
      .find(|line| line.contains("box (anonymous)"))
      .unwrap_or_default()
      .to_owned()
  };

  assert!(canvas(&[]).ends_with("background #ffffff"));
  assert!(canvas(&["--color-scheme", "dark"]).ends_with("background #111111"));
}

#[test]
fn a_wrapped_text_marks_each_line_break() {
  let outline = paint_html(
    "wrapped",
    r#"<p style="margin: 0; font-size: 32px">Takumi CLI, tested by an agent</p>"#,
    &[],
  );

  assert!(
    outline.contains(r#""Takumi CLI, tested\nby an agent""#),
    "{outline}"
  );
}

#[test]
fn the_outline_names_each_node_where_it_lands_and_what_fills_it() {
  let outline = paint("nodes", &[]);
  let line = |needle: &str| {
    outline
      .lines()
      .find(|line| line.contains(needle))
      .unwrap_or_else(|| panic!("nothing holds {needle:?} in:\n{outline}"))
  };

  assert_eq!(outline.lines().next(), Some("canvas 300x100"));
  assert!(line("div#card").contains("0,0 300x100 background #0f172a clips-overflow"));
  assert!(line("text h1.title.big").contains("\"Hello\""));
  assert!(line("text h1.title.big").contains("#ffffff"));
  assert!(line("div.ghost").ends_with("background #ff0000 offscreen past the right edge"));
  assert!(line("text p.unseen").ends_with("\"unseen\" Geist 16px draws nothing"));
  assert!(
    outline.ends_with("not painted\n  section opacity: 0\n  em opacity: 0\n"),
    "{outline}"
  );
  assert!(!outline.contains("deep"));
  assert!(line("\"shown").contains("\"shown\""), "{outline}");
  // A child sits one level under its parent.
  assert!(line("box h1.title.big").starts_with("      box "));
  assert!(!outline.contains("- fill"));
  assert!(!outline.contains("paint order"));
}

#[test]
fn the_outline_lists_the_css_the_parser_dropped() {
  let html = r#"<style>@counter-style thumbs { system: cyclic; symbols: '+' } p { writing-mode: vertical-rl }</style><p style="filter: blurry(4px)">x</p>"#;
  let outline = paint_html("ignored", html, &[]);
  let json = paint_html("ignored-json", html, &["--format", "json"]);

  assert!(
    outline.ends_with(
      "ignored\n  @counter-style thumbs unknown-at-rule style-sheet\n  writing-mode: vertical-rl unknown-property style-sheet\n  filter: blurry(4px) invalid-value style-attribute\n"
    ),
    "{outline}"
  );
  let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();

  assert_eq!(
    parsed["ignoredDeclarations"][2],
    serde_json::json!({
      "property": "filter",
      "value": "blurry(4px)",
      "reason": "invalid-value",
      "origin": "style-attribute",
    })
  );
  assert!(!paint("plain", &[]).contains("ignored"));
}

#[test]
fn each_detail_adds_to_the_one_before() {
  let drawables = paint("drawables", &["--detail", "drawables"]);
  let full = paint("full", &["--detail", "full"]);

  assert!(drawables.contains("- fill background rect 0,0 300x100 #0f172a"));
  assert!(drawables.contains("- glyphs text #ffffff \"Hello\""));
  assert!(!drawables.contains("paint order"));
  assert!(full.starts_with(&drawables));
  assert!(full.contains("paint order\n  0 draw box div#card\n  1 begin clip box div#card"));
}

#[test]
fn json_leaves_out_what_the_detail_does() {
  let nodes = paint("json-nodes", &["--format", "json"]);
  let full = paint("json-full", &["--format", "json", "--detail", "full"]);
  let parsed: serde_json::Value = serde_json::from_str(&nodes).unwrap();

  assert_eq!(parsed["width"], 300.0);
  assert!(
    parsed["nodes"]
      .as_array()
      .is_some_and(|nodes| !nodes.is_empty())
  );
  assert!(!nodes.contains("\"drawables\""));
  assert!(!nodes.contains("\"glyphs\""));
  assert!(!nodes.contains("\"steps\""));
  assert!(full.contains("\"drawables\""));
  assert!(full.contains("\"glyphs\""));
  assert!(full.contains("\"steps\""));
}

#[test]
fn json_nodes_hold_no_mask_drawables() {
  let masked = r#"<div style="width: 50px; height: 50px; background: red; mask-image: linear-gradient(black, transparent)"></div>"#;
  let nodes = paint_html("json-mask", masked, &["--format", "json"]);
  let drawables = paint_html(
    "json-mask-drawables",
    masked,
    &["--format", "json", "--detail", "drawables"],
  );

  assert!(drawables.contains("\"mask\""), "{drawables}");
  assert!(!nodes.contains("\"mask\""), "{nodes}");
}

/// Writes the outline and the JSON of the page to `tests/fixtures-generated/`, which pin the
/// output.
#[test]
fn the_outline_and_its_json_write_their_goldens() {
  let goldens = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures-generated");

  fs::write(
    goldens.join("paint-outline.txt"),
    paint("golden-text", &["--detail", "full"]),
  )
  .unwrap();
  fs::write(
    goldens.join("paint-nodes.json"),
    paint("golden-json", &["--format", "json"]),
  )
  .unwrap();
}

#[test]
fn drawables_open_groups_and_name_each_draw_part() {
  let html = r#"<div style="outline: 2px solid red; width: 100px; height: 20px">x</div><p><span style="visibility: hidden; font-size: 40px">big</span><span style="font-size: 12px">small</span></p><p>a <span style="opacity: 0.5">half</span></p>"#;
  let full = paint_html("parts", html, &["--detail", "full"]);
  let line = |needle: &str| {
    full
      .lines()
      .find(|line| line.contains(needle))
      .unwrap_or_else(|| panic!("nothing holds {needle:?} in:\n{full}"))
  };

  assert!(line("\"small\" Geist").contains("Geist 12px"), "{full}");
  assert!(line(" opacity 0.5").starts_with("      box span"), "{full}");
  assert!(
    line("\"half\" at").starts_with("          - glyphs"),
    "{full}"
  );
  assert!(line(" draw outline ").ends_with("box div"), "{full}");
}

#[test]
fn a_table_keeps_its_row_paint_and_inline_mask() {
  let html = r#"<style>
table { border-collapse: collapse; width: 240px }
tr { background: radial-gradient(circle, red, blue) }
td { border: 2px dashed black; padding: 4px }
span { background: linear-gradient(red, blue); background-clip: text; color: transparent; text-shadow: 1px 2px 3px black }
div { width: 120px; height: 30px; border-radius: 8px; border: 3px double teal; background: linear-gradient(blue,red) yellow; background-blend-mode: multiply }
</style>
<table><tr><td><span>Hello</span></td><td>world</td></tr></table>
<div></div><img width="8" height="8" src="data:image/svg+xml,%3Csvg%20xmlns='http://www.w3.org/2000/svg'%20width='8'%20height='8'/%3E">"#;
  let json = paint_html(
    "table-paint",
    html,
    &["--format", "json", "--detail", "full"],
  );
  for name in ["radial", "masked", "text-shadow", "multiply"] {
    assert!(json.contains(name), "missing {name} in {json}");
  }
  let outline = paint_html("image-source", html, &["--detail", "drawables"]);
  assert!(outline.contains("data:image/svg+xml,… ("), "{outline}");
}
