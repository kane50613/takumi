//! The source a wasm binding renders: a node tree, the `{ json }` text of one, or HTML.

use js_sys::{Error, JSON, Reflect};
use serde_wasm_bindgen::from_value;
use takumi_core::html::{FromHtmlOptions, parse_html};
use wasm_bindgen::{JsCast, JsValue};

use crate::source_cache::{ParsedSource, Pass, SourceCache, SourceKind};

/// The last source text read by this renderer.
pub type JsSourceCache = SourceCache;

/// The node tree `source` describes, and the CSS of its `<style>` elements when it is HTML.
/// Approximate: `takumi_core::html` does not rebuild misnested formatting elements or move stray table content.
pub fn read_source(
  source: JsValue,
  sources: &JsSourceCache,
  pass: Pass,
) -> Result<ParsedSource, Error> {
  if let Some(html) = source.as_string() {
    return sources.parse(SourceKind::Html, html, pass, |html| {
      let parsed = parse_html(html, FromHtmlOptions::default()).map_err(error)?;

      Ok((parsed.node, parsed.css))
    });
  }

  if let Some(json) = Reflect::get(&source, &JsValue::from_str("json"))
    .ok()
    .and_then(|json| json.as_string())
  {
    return sources.parse(SourceKind::Json, json, pass, |json| {
      let tree = JSON::parse(json).map_err(JsCast::unchecked_into::<Error>)?;

      Ok((from_value(tree).map_err(error)?, Vec::new()))
    });
  }

  Ok((from_value(source).map_err(error)?, Vec::new()))
}

fn error(message: impl ToString) -> Error {
  Error::new(&message.to_string())
}
