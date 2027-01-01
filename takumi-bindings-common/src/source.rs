//! The source a wasm binding renders: a node tree, the `{ json }` text of one, or HTML.

use std::cell::Cell;

use js_sys::{Error, JSON, Reflect};
use serde_wasm_bindgen::Deserializer;
use takumi_core::diagnostics::{Warning, Warnings};
use takumi_core::html::{FromHtmlOptions, parse_html};
use takumi_core::layout::node::Node;
use wasm_bindgen::{JsCast, JsValue};

use crate::source_cache::{ParsedSource, Pass, SourceCache, SourceKind};

/// Each call owns a fresh root object. Its needs pass and render share that object,
/// so edits to its children after preparation cannot change the parsed tree.
#[derive(Default)]
pub struct JsSourceCache {
  texts: SourceCache,
  tree: Cell<Option<(JsValue, ParsedSource, Vec<Warning>)>>,
}

impl JsSourceCache {
  /// The tree `source` deserializes to, unless `source` is the object read last.
  fn read_tree(&self, source: JsValue, output: &Warnings) -> Result<ParsedSource, Error> {
    if let Some((held, parsed, warnings)) = self.tree.take()
      && held == source
    {
      output.replay(&warnings);
      self.tree.set(Some((held, parsed.clone(), warnings)));

      return Ok(parsed);
    }

    let (tree, warnings) = Warnings::collect(|warnings| {
      Node::deserialize_with_warnings(Deserializer::from(source.clone()), warnings)
    });
    output.replay(&warnings);
    let parsed: ParsedSource = (tree.map_err(error)?, Vec::new());

    self.tree.set(Some((source, parsed.clone(), warnings)));

    Ok(parsed)
  }
}

/// The node tree `source` describes, and the CSS of its `<style>` elements when it is HTML.
/// Approximate: `takumi_core::html` does not rebuild misnested formatting elements or move stray table content.
pub fn read_source(
  source: JsValue,
  sources: &JsSourceCache,
  pass: Pass,
  output: &Warnings,
) -> Result<ParsedSource, Error> {
  if let Some(html) = source.as_string() {
    return read_html_source(html, sources, pass, output);
  }

  if let Some(json) = Reflect::get(&source, &JsValue::from_str("json"))
    .ok()
    .and_then(|json| json.as_string())
  {
    return read_json_source(json, sources, pass, output);
  }

  sources.read_tree(source, output)
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
fn read_html_source(
  html: String,
  sources: &JsSourceCache,
  pass: Pass,
  output: &Warnings,
) -> Result<ParsedSource, Error> {
  sources
    .texts
    .parse(SourceKind::Html, html, pass, output, |html, warnings| {
      let parsed = parse_html(html, FromHtmlOptions::default(), warnings).map_err(error)?;

      Ok((parsed.node, parsed.css))
    })
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
fn read_json_source(
  json: String,
  sources: &JsSourceCache,
  pass: Pass,
  output: &Warnings,
) -> Result<ParsedSource, Error> {
  sources
    .texts
    .parse(SourceKind::Json, json, pass, output, |json, warnings| {
      let tree = JSON::parse(json).map_err(JsCast::unchecked_into::<Error>)?;

      Ok((
        Node::deserialize_with_warnings(Deserializer::from(tree), warnings).map_err(error)?,
        Vec::new(),
      ))
    })
}

fn error(message: impl ToString) -> Error {
  Error::new(&message.to_string())
}
