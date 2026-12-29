//! The source a wasm binding renders: a node tree, the `{ json }` text of one, or HTML.

use std::cell::Cell;

use js_sys::{Error, JSON, Reflect};
use serde_wasm_bindgen::Deserializer;
use takumi_core::diagnostics::{ParseWarnings, Warnings};
use takumi_core::html::{FromHtmlOptions, parse_html_with_warnings};
use takumi_core::layout::node::Node;
use wasm_bindgen::{JsCast, JsValue};

use crate::source_cache::{ParsedSource, SourceCache, SourceKind};

/// The source text and the node tree object a wasm renderer read last, so a render after `needs`
/// reads each once. Reading the last tree object again returns its earlier parse, so it must not change.
#[derive(Default)]
pub struct JsSourceCache {
  texts: SourceCache,
  tree: Cell<Option<(JsValue, ParsedSource, ParseWarnings)>>,
}

impl JsSourceCache {
  /// The tree `source` deserializes to, unless `source` is the object read last.
  fn read_tree(&self, source: JsValue, output: &Warnings) -> Result<ParsedSource, Error> {
    if let Some((held, parsed, warnings)) = self.tree.take()
      && held == source
    {
      warnings.report(output);
      self.tree.set(Some((held, parsed.clone(), warnings)));

      return Ok(parsed);
    }

    let (tree, warnings) = ParseWarnings::record(|warnings| {
      Node::deserialize_with_warnings(Deserializer::from(source.clone()), warnings)
    });
    warnings.report(output);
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
  output: &Warnings,
) -> Result<ParsedSource, Error> {
  if let Some(html) = source.as_string() {
    return sources
      .texts
      .parse(SourceKind::Html, &html, output, |html, warnings| {
        let parsed =
          parse_html_with_warnings(html, FromHtmlOptions::default(), warnings).map_err(error)?;

        Ok((parsed.node, parsed.css))
      });
  }

  if let Some(json) = Reflect::get(&source, &JsValue::from_str("json"))
    .ok()
    .and_then(|json| json.as_string())
  {
    return sources
      .texts
      .parse(SourceKind::Json, &json, output, |json, warnings| {
        let tree = JSON::parse(json).map_err(JsCast::unchecked_into::<Error>)?;

        Ok((
          Node::deserialize_with_warnings(Deserializer::from(tree), warnings).map_err(error)?,
          Vec::new(),
        ))
      });
  }

  sources.read_tree(source, output)
}

fn error(message: impl ToString) -> Error {
  Error::new(&message.to_string())
}
