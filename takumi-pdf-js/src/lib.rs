//! WebAssembly bindings for takumi-pdf.

#![deny(missing_docs)]
#![deny(
  clippy::unwrap_used,
  clippy::expect_used,
  clippy::panic,
  clippy::unreachable,
  clippy::todo,
  clippy::unimplemented
)]

use takumi_bindings_common::{
  FontStore,
  pdf::wasm::{MeasureOptionsType, MeasuredSizeType, PdfOutputType, PdfRenderOptionsType},
  pdf_renderer,
  source::JsSourceCache,
  wasm_renderer,
  wasm_types::*,
};
use takumi_core::resources::cache::Cache;
use wasm_bindgen::prelude::*;

/// The heap, grown a part of the memory at a time.
#[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
#[global_allocator]
static HEAP: takumi_bindings_common::heap::Heap = takumi_bindings_common::heap::Heap::new();

#[wasm_bindgen(typescript_custom_section)]
const TS_APPEND_CONTENT: &'static str = include_str!("./dts-header.d.ts");

/// A PDF renderer holding registered fonts and a decoded-resource cache.
///
/// Every method takes `&self` and the fonts are copy-on-write, mirroring the
/// other wasm bindings: a panic mid-call can't leave the wasm-bindgen borrow
/// flag or the font store held.
#[wasm_bindgen]
pub struct PdfRenderer {
  fonts: FontStore,
  cache: Cache,
  sources: JsSourceCache,
  bands: JsSourceCache,
}

wasm_renderer!(PdfRenderer, bands);
pdf_renderer!(PdfRenderer);
