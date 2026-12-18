//! Renders every HTML file in `tests/fixtures-html/` into its raster and
//! vector goldens. The HTML is the fixture source: add a file, run this test,
//! eyeball the generated goldens. The same file opens in a browser for a
//! reference render (it links `shared.css` for the font faces).
//! `FIXTURE=text_sup,inline` renders only the fixtures whose names contain one
//! of those comma-separated fragments.
//!
//! `bun fmt` formats the fixtures under `htmlWhitespaceSensitivity: strict`
//! (see `.oxfmtrc.json`), so it never adds or removes whitespace between
//! elements. Whitespace that is itself test content (preserve spans,
//! tab-size) is written as `&#9;`/`&#10;`/`&#32;` entities, which the
//! formatter cannot re-wrap.

use std::{
  env, fs,
  path::{Path, PathBuf},
};

use rayon::iter::{IntoParallelRefIterator, ParallelIterator};
use takumi::{
  needs, parse_html,
  prelude::{
    FontSource, Fonts, FromHtml, FromHtmlOptions, Node, RenderOptions, StylePresets, StyleSheet,
    Viewport,
  },
  render,
  unstable::html::{ElementTree, parse_element},
};

use crate::test_utils::{
  CONTEXT, TEST_IMAGES, matches_fragments, repo_base_path, svg_of, write_goldens,
};

#[test]
fn html_fixtures() {
  let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures-html");
  let only = env::var("FIXTURE").ok();
  let mut files: Vec<PathBuf> = fs::read_dir(&dir)
    .expect("tests/fixtures-html directory")
    .filter_map(|entry| {
      let path = entry.ok()?.path();

      (path.extension()? == "html" && is_selected(&path, only.as_deref())).then_some(path)
    })
    .collect();

  files.sort();
  assert!(!files.is_empty(), "no HTML fixtures match {only:?}");

  let failures: Vec<String> = files
    .par_iter()
    .filter_map(|path| {
      let name = path.file_stem().unwrap().to_string_lossy();

      render_fixture(path, &name)
        .err()
        .map(|error| format!("{name}: {error}"))
    })
    .collect();

  assert!(failures.is_empty(), "{failures:#?}");
}

/// Whether `only`, the `FIXTURE` fragments, picks the fixture at `path`.
fn is_selected(path: &Path, only: Option<&str>) -> bool {
  matches_fragments(
    only,
    &path.file_stem().unwrap_or_default().to_string_lossy(),
  )
}

/// A fixture's body markup, the options it parses under, its `<style>` text, and its viewport.
struct Fixture {
  body: String,
  options: FromHtmlOptions,
  css: String,
  viewport: Viewport,
}

impl Fixture {
  fn read(path: &Path) -> Result<Self, String> {
    let html = fs::read_to_string(path).map_err(|error| error.to_string())?;
    let body = section(&html, "<body", "</body>")
      .and_then(|tag_onward| tag_onward.split_once('>'))
      .map(|(_, inner)| inner.trim())
      .ok_or("no <body> element")?;
    let viewport = body_viewport(&html)?;
    let css = section(&html, "<style>", "</style>").unwrap_or("").trim();

    // A fixture opts into the element presets with `<meta name="takumi-presets" content="chromium">`.
    let presets = if html.contains(r#"<meta name="takumi-presets" content="chromium" />"#) {
      StylePresets::chromium()
    } else {
      StylePresets::empty()
    };

    Ok(Self {
      body: body.to_owned(),
      options: FromHtmlOptions::builder().presets(presets).build(),
      css: css.to_owned(),
      viewport,
    })
  }

  /// The fonts `node` reaches, loaded, and the render options that draw it with the fixture's CSS
  /// and `document_css`, the CSS of its markup's `<style>` elements.
  fn render_options<'f>(
    &self,
    fonts: &'f mut Fonts,
    node: &Node,
    document_css: &[String],
  ) -> Result<RenderOptions<'f>, String> {
    let css = [self.css.as_str()]
      .into_iter()
      .chain(document_css.iter().map(String::as_str))
      .collect::<Vec<_>>()
      .join("\n");
    let stylesheet = StyleSheet::parse(&css).map_err(|error| format!("stylesheet: {error:?}"))?;

    load_font_files(fonts, |fonts| {
      needs(fixture_options(fonts, self.viewport, node, &stylesheet)).font_files
    });

    Ok(fixture_options(fonts, self.viewport, node, &stylesheet))
  }

  /// Renders the fixture's markup, and its element tree read back, and fails where they differ.
  fn round_trip(&self) -> Result<(), String> {
    let from_markup =
      parse_html(&self.body, self.options.clone()).map_err(|error| format!("parse: {error:?}"))?;
    let tree = ElementTree::from_html(&self.body, self.options.clone())
      .map_err(|error| format!("element tree: {error:?}"))?;
    // Text keeps the attributes in order, as a JavaScript object does, where a `Value` sorts them.
    let json = serde_json::to_string(&tree).map_err(|error| error.to_string())?;
    let from_tree = parse_element(
      &mut serde_json::Deserializer::from_str(&json),
      self.options.clone(),
    )
    .map_err(|error| format!("read tree: {error}"))?;
    let mut fonts = CONTEXT.clone();
    let markup_options = self.render_options(&mut fonts, &from_markup.node, &from_markup.css)?;
    let markup_svg = svg_of(&markup_options);
    let markup_pixels = render(markup_options).map_err(|error| format!("render: {error:?}"))?;
    let mut fonts = CONTEXT.clone();
    let tree_options = self.render_options(&mut fonts, &from_tree.node, &from_tree.css)?;
    let tree_svg = svg_of(&tree_options);
    let tree_pixels = render(tree_options).map_err(|error| format!("render: {error:?}"))?;

    match (
      markup_svg == tree_svg,
      markup_pixels.as_raw() == tree_pixels.as_raw(),
    ) {
      (true, true) => Ok(()),
      (svg, pixels) => Err(format!("same SVG: {svg}, same pixels: {pixels}")),
    }
  }
}

fn render_fixture(path: &Path, name: &str) -> Result<(), String> {
  let fixture = Fixture::read(path)?;
  let node = Node::from_html(&fixture.body, fixture.options.clone())
    .map_err(|error| format!("parse: {error:?}"))?;
  let mut fonts = CONTEXT.clone();

  write_goldens(fixture.render_options(&mut fonts, &node, &[])?, name)
}

/// Each fixture's markup, written as an element tree and read back, draws the same pixels and SVG
/// as the markup.
#[test]
fn element_trees_of_html_fixtures_render_as_their_markup() {
  let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures-html");
  let only = env::var("FIXTURE").ok();
  let mut files: Vec<PathBuf> = fs::read_dir(&dir)
    .expect("tests/fixtures-html directory")
    .filter_map(|entry| {
      let path = entry.ok()?.path();

      (path.extension()? == "html" && is_selected(&path, only.as_deref())).then_some(path)
    })
    .collect();

  files.sort();

  let failures: Vec<String> = files
    .par_iter()
    .filter_map(|path| {
      let name = path.file_stem().unwrap().to_string_lossy();

      Fixture::read(path)
        .and_then(|fixture| fixture.round_trip())
        .err()
        .map(|error| format!("{name}: {error}"))
    })
    .collect();

  assert!(failures.is_empty(), "{failures:#?}");
}

/// Markup the fixtures leave out, written as an element tree and read back, draws the same pixels
/// and SVG as the markup.
#[test]
fn element_trees_of_markup_render_as_their_markup() {
  let cases = [
    "<!doctype html><html><head><style>p { color: red }</style></head><body><p>a</p></body></html>",
    "<div>a<!-- comment -->b <b>c</b><!-- comment --> d</div>",
    "<p>&amp; &lt;b&gt; &nbsp;&copy; &#x1F600;</p><template><p>hidden</p></template>",
    r##"<svg width="40" height="40" viewBox="0 0 10 10"><defs><linearGradient id="g"><stop offset="0" stop-color="red"/><stop offset="1" stop-color="blue"/></linearGradient></defs><rect id="r" width="5" height="5" fill="url(#g)" style="stroke: black"/><use xlink:href="#r" x="5" y="5"/></svg>"##,
    "<textarea>a <b>b</b></textarea><style>p + p { color: blue }</style><p>a</p><p>b</p>",
    "<ul><li>a<li>b</ul><table><tr><td>c<td>d</table>",
    "<div><p>a</p>\n  <!-- c -->\n  <p>b</p></div>",
    "<div><span>a</span> <!-- c --> <span>b</span></div>",
    "<div style=\"display: flex\">a <!-- c --> <span>b</span></div>",
    "<p>f<!-- c -->i</p>",
    r#"<div style="color: red" class="a">a</div>"#,
  ];
  let failures: Vec<String> = cases
    .iter()
    .filter_map(|body| {
      Fixture {
        body: (*body).to_owned(),
        options: FromHtmlOptions::default(),
        css: String::new(),
        viewport: Viewport::new((200, 100)),
      }
      .round_trip()
      .err()
      .map(|error| format!("{body}: {error}"))
    })
    .collect();

  assert!(failures.is_empty(), "{failures:#?}");
}

fn fixture_options<'f>(
  fonts: &'f Fonts,
  viewport: Viewport,
  node: &Node,
  stylesheet: &StyleSheet,
) -> RenderOptions<'f> {
  RenderOptions::builder()
    .viewport(viewport)
    .node(node.clone())
    .fonts(fonts)
    .images(TEST_IMAGES.clone())
    .stylesheet(stylesheet.clone().into())
    .build()
}

/// Loads each `@font-face` file the render reaches from the repository root, as the fixtures'
/// `<base href>` resolves it, until none is left. A missing file fails, which moves its rule on
/// to its next `src`.
fn load_font_files(fonts: &mut Fonts, mut reached: impl FnMut(&Fonts) -> Vec<String>) {
  loop {
    let urls = reached(fonts);

    if urls.is_empty() {
      return;
    }

    let failed: Vec<String> = urls
      .into_iter()
      .filter(|url| {
        fs::read(repo_base_path(url)).map_or(true, |bytes| {
          fonts
            .load_font_file(url.as_str(), FontSource::from(bytes))
            .is_err()
        })
      })
      .collect();

    *fonts = fonts.with_failed_font_files(&failed);
  }
}

fn body_viewport(html: &str) -> Result<Viewport, String> {
  let style = section(html, "<body style=\"", "\"").ok_or("no styled <body>")?;
  let pixels = |property: &str| {
    style
      .split(';')
      .filter_map(|declaration| declaration.split_once(':'))
      .find(|(name, _)| name.trim() == property)
      .ok_or(format!("no body {property}"))
      .and_then(|(_, value)| {
        value
          .trim()
          .trim_end_matches("px")
          .parse::<u32>()
          .map_err(|error| error.to_string())
      })
  };

  // A fixture renders at a device pixel ratio with `<meta name="takumi-device-pixel-ratio" content="2" />`.
  let device_pixel_ratio = match section(
    html,
    r#"<meta name="takumi-device-pixel-ratio" content=""#,
    "\"",
  ) {
    Some(ratio) => ratio.parse::<u32>().map_err(|error| error.to_string())?,
    None => 1,
  };

  Ok(
    Viewport::new((
      pixels("width")? * device_pixel_ratio,
      pixels("height")? * device_pixel_ratio,
    ))
    .with_device_pixel_ratio(device_pixel_ratio as f32),
  )
}

fn section<'h>(html: &'h str, start: &str, end: &str) -> Option<&'h str> {
  let after = &html[html.find(start)? + start.len()..];

  Some(&after[..after.find(end)?])
}
