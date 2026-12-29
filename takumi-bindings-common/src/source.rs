//! The source a wasm binding renders: a node tree, the `{ json }` text of one, or HTML.

use std::cell::Cell;

use js_sys::{Error, JSON, Reflect};
use serde_wasm_bindgen::from_value;
use takumi_core::html::{FromHtmlOptions, parse_html};
use wasm_bindgen::{JsCast, JsValue};

use crate::source_cache::{ParsedSource, Pass, SourceCache, SourceKind};

/// What a wasm renderer read last: a source text, or the tree object a needs pass leaves for its render.
#[derive(Default)]
pub struct JsSourceCache {
  texts: SourceCache,
  tree: Cell<Option<(JsValue, ParsedSource)>>,
}

impl JsSourceCache {
  /// The tree `source` deserializes to. A render takes the parse of the needs pass before it, once,
  /// so an object edited between two renders is read again.
  fn read_tree(&self, source: JsValue, pass: Pass) -> Result<ParsedSource, Error> {
    let held = self.tree.take().filter(|(held, _)| *held == source);

    if let (Pass::Render, Some((_, parsed))) = (pass, held) {
      return Ok(parsed);
    }

    let parsed: ParsedSource = (from_value(source.clone()).map_err(error)?, Vec::new());

    if pass == Pass::Needs {
      self.tree.set(Some((source, parsed.clone())));
    }

    Ok(parsed)
  }
}

/// The node tree `source` describes, and the CSS of its `<style>` elements when it is HTML.
/// Approximate: `takumi_core::html` does not rebuild misnested formatting elements or move stray table content.
pub fn read_source(
  source: JsValue,
  sources: &JsSourceCache,
  pass: Pass,
) -> Result<ParsedSource, Error> {
  if let Some(html) = source.as_string() {
    return sources.texts.parse(SourceKind::Html, html, pass, |html| {
      let parsed = parse_html(html, FromHtmlOptions::default()).map_err(error)?;

      Ok((parsed.node, parsed.css))
    });
  }

  if let Some(json) = Reflect::get(&source, &JsValue::from_str("json"))
    .ok()
    .and_then(|json| json.as_string())
  {
    return sources.texts.parse(SourceKind::Json, json, pass, |json| {
      let tree = JSON::parse(json).map_err(JsCast::unchecked_into::<Error>)?;

      Ok((from_value(tree).map_err(error)?, Vec::new()))
    });
  }

  sources.read_tree(source, pass)
}

fn error(message: impl ToString) -> Error {
  Error::new(&message.to_string())
}
