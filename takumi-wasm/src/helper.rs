//! Helper functions and utilities for the WebAssembly bindings.

use js_sys::Error;
use serde::Serialize;
use serde_wasm_bindgen::Serializer;
pub use takumi_bindings_common::error_code::js_error as map_error;
use takumi_core::html::{ElementTree, FromHtmlOptions};
use wasm_bindgen::prelude::*;

/// Parses HTML into the element tree a render of it reads back, as `render` parses an HTML source.
#[wasm_bindgen(js_name = fromHtml, unchecked_return_type = "ElementTree")]
pub fn from_html(html: &str) -> Result<JsValue, Error> {
  ElementTree::from_html(html, FromHtmlOptions::default())
    .map_err(map_error)?
    .serialize(&Serializer::new().serialize_maps_as_objects(true))
    .map_err(map_error)
}
