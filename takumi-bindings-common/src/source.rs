//! The source a wasm binding renders: an element tree, the `{ json }` text of one, or HTML.

use crate::error_code::{ErrorCode, coded_js_error};
use std::cell::Cell;
use std::fmt::Display;

use js_sys::{Error, JSON, Reflect};
use serde_wasm_bindgen::Deserializer;
use takumi_core::html::{FromHtmlOptions, parse_element, parse_html};
use wasm_bindgen::{JsCast, JsValue};

use crate::source_cache::{ParsedSource, SourceCache, SourceKind, WarnedParse};

/// The source text and the node tree object a wasm renderer read last, so a render after `needs`
/// reads each once. Reading the last tree object again returns its earlier parse, so it must not change.
#[derive(Default)]
pub struct JsSourceCache {
  texts: SourceCache,
  tree: Cell<Option<(JsValue, WarnedParse)>>,
}

impl JsSourceCache {
  /// The tree and `<style>` CSS `source` deserializes to, unless `source` is the object read last.
  fn read_tree(&self, source: JsValue) -> Result<ParsedSource, Error> {
    if let Some((held, parsed)) = self.tree.take()
      && held == source
    {
      let read = parsed.read();

      self.tree.set(Some((held, parsed)));

      return Ok(read);
    }

    let parsed = WarnedParse::run(|| {
      parse_element(
        Deserializer::from(source.clone()),
        FromHtmlOptions::default(),
      )
      .map(|parsed| (parsed.node, parsed.css))
      .map_err(error)
    })?;
    let read = parsed.source();

    self.tree.set(Some((source, parsed)));

    Ok(read)
  }
}

/// The node tree `source` describes, and the CSS of its `<style>` elements.
/// Approximate: `takumi_core::html` does not rebuild misnested formatting elements or move stray table content.
pub fn read_source(source: JsValue, sources: &JsSourceCache) -> Result<ParsedSource, Error> {
  if let Some(html) = source.as_string() {
    return sources.texts.parse(SourceKind::Html, &html, |html| {
      let parsed = parse_html(html, FromHtmlOptions::default()).map_err(error)?;

      Ok((parsed.node, parsed.css))
    });
  }

  if let Some(json) = Reflect::get(&source, &JsValue::from_str("json"))
    .ok()
    .and_then(|json| json.as_string())
  {
    return sources.texts.parse(SourceKind::Json, &json, |json| {
      let tree = JSON::parse(json)
        .map_err(|syntax| error(String::from(syntax.unchecked_into::<Error>().message())))?;
      let parsed =
        parse_element(Deserializer::from(tree), FromHtmlOptions::default()).map_err(error)?;

      Ok((parsed.node, parsed.css))
    });
  }

  sources.read_tree(source)
}

fn error(message: impl Display) -> Error {
  coded_js_error(ErrorCode::InvalidInput, message)
}
