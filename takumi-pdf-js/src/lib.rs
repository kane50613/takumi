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

use std::fmt::Display;

use js_sys::{Object, Uint8Array};
use serde::{Deserialize, Deserializer, de::DeserializeOwned};
use serde_wasm_bindgen::{from_value, preserve, to_value};
use takumi_bindings_common::{
  FontStore, NeedsOutput,
  pdf::{Band, Document, PdfRenderOptions},
  renderer::RendererOptions,
  source::{JsSourceCache, read_source},
  source_cache::Pass,
  warning::Reporter,
  wasm_renderer,
};
use takumi_core::{diagnostics::Warnings, layout::node::Node, resources::cache::Cache};
use wasm_bindgen::prelude::*;

/// The heap, grown a part of the memory at a time.
#[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
#[global_allocator]
static HEAP: takumi_bindings_common::heap::Heap = takumi_bindings_common::heap::Heap::new();

pub(crate) fn map_error(error: impl Display) -> js_sys::Error {
  js_sys::Error::new(&error.to_string())
}

#[wasm_bindgen(typescript_custom_section)]
const TS_APPEND_CONTENT: &'static str = include_str!("./dts-header.d.ts");

#[wasm_bindgen]
extern "C" {
  /// A layout node, the `{ json }` text of one, or HTML markup to parse in its place.
  #[wasm_bindgen(typescript_type = "Node | string | { json: string }")]
  pub type NodeType;

  /// JavaScript type for font input (details object or raw buffer).
  #[wasm_bindgen(typescript_type = "Font")]
  pub type FontType;

  /// JavaScript object holding the renderer options.
  #[wasm_bindgen(typescript_type = "RendererOptions")]
  pub type RendererOptionsType;

  /// JavaScript object reporting what a renderer's caches hold.
  #[wasm_bindgen(typescript_type = "CacheStats")]
  pub type CacheStatsType;

  /// JavaScript type for the families produced by `registerFont`.
  #[wasm_bindgen(typescript_type = "RegisteredFamily[]")]
  pub type RegisteredFamiliesType;

  /// JavaScript object representing render options.
  #[wasm_bindgen(typescript_type = "PdfRenderOptions")]
  pub type PdfRenderOptionsType;

  /// PDF bytes and layout.
  #[wasm_bindgen(typescript_type = "PdfOutput")]
  pub type PdfOutputType;

  #[wasm_bindgen(method, setter)]
  fn set_data(this: &PdfOutputType, data: Uint8Array);
  #[wasm_bindgen(method, setter, js_name = pageCount)]
  fn set_page_count(this: &PdfOutputType, count: u32);
  #[wasm_bindgen(method, setter)]
  fn set_rects(this: &PdfOutputType, rects: JsValue);

  /// JavaScript object representing measure options.
  #[wasm_bindgen(typescript_type = "MeasureOptions")]
  pub type MeasureOptionsType;

  /// JavaScript object representing a measured size.
  #[wasm_bindgen(typescript_type = "MeasuredSize")]
  pub type MeasuredSizeType;

  /// JavaScript object listing what a document needs fetched.
  #[wasm_bindgen(typescript_type = "RenderNeeds")]
  pub type RenderNeedsType;
  /// JavaScript list of a render's fonts, described before their bytes arrive.
  #[wasm_bindgen(typescript_type = "ListedFont[]")]
  pub type ListedFontsType;
}

#[derive(serde::Serialize)]
struct PdfRect<'a> {
  id: &'a str,
  page: usize,
  x: f32,
  y: f32,
  width: f32,
  height: f32,
}

/// The size returned by [`PdfRenderer::measure`].
#[derive(serde::Serialize)]
struct MeasuredSizeOutput {
  width: f32,
  height: f32,
}

/// A band as the caller writes it, left in JavaScript until its document is read.
#[derive(Default)]
struct BandInput(JsValue);

impl<'de> Deserialize<'de> for BandInput {
  fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
    preserve::deserialize(deserializer).map(Self)
  }
}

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

impl PdfRenderer {
  fn read_document(
    &self,
    node: NodeType,
    options: PdfRenderOptions<BandInput>,
    pass: Pass,
    warnings: &Warnings,
  ) -> Result<Document<BandInput>, js_sys::Error> {
    let source = read_source(node.into(), &self.sources, pass, warnings)?;

    Document::read(source, options, |BandInput(value)| {
      match value.as_bool() {
        Some(false) => Ok((Band::Off, Vec::new())),
        Some(true) => Err(js_sys::Error::new(
          "a band is a node, HTML, or false; true names nothing",
        )),
        None if value.is_string() => {
          let (node, css) = read_source(value.clone(), &self.bands, pass, warnings)?;

          Ok((node.into(), css))
        }
        // Read anew each time, since a caller may change the object between renders.
        None => {
          let node = Node::deserialize_with_warnings(
            serde_wasm_bindgen::Deserializer::from(value.clone()),
            warnings,
          )
          .map_err(map_error)?;

          Ok((node.into(), Vec::new()))
        }
      }
    })
  }
}

/// The options `options` describes, their defaults when it is absent.
fn read_options<T: DeserializeOwned + Default>(
  options: Option<impl Into<JsValue>>,
) -> Result<T, js_sys::Error> {
  Ok(
    options
      .map(|options| from_value(options.into()).map_err(map_error))
      .transpose()?
      .unwrap_or_default(),
  )
}

wasm_renderer!(PdfRenderer, bands);

#[wasm_bindgen]
impl PdfRenderer {
  /// Renders a node tree to PDF bytes. Without options the output is paged A4;
  /// `viewport` renders a single fixed page instead.
  #[wasm_bindgen(js_name = renderPdf, unchecked_return_type = "Uint8Array<ArrayBuffer>")]
  pub fn render(
    &self,
    node: NodeType,
    options: Option<PdfRenderOptionsType>,
  ) -> Result<Vec<u8>, js_sys::Error> {
    Reporter::from_options(options.as_ref().map(AsRef::as_ref)).run(|warnings| {
      let options: PdfRenderOptions<_> = read_options(options)?;
      let fonts = self.fonts.for_render(&options.font_scope);

      self
        .read_document(node, options, Pass::Render, warnings)?
        .render(&fonts, &self.cache, warnings)
        .map_err(map_error)
    })
  }

  /// Renders a PDF with its layout.
  #[wasm_bindgen(js_name = renderPdfWithLayout)]
  pub fn render_with_layout(
    &self,
    node: NodeType,
    options: Option<PdfRenderOptionsType>,
  ) -> Result<PdfOutputType, js_sys::Error> {
    Reporter::from_options(options.as_ref().map(AsRef::as_ref)).run(|warnings| {
      let options: PdfRenderOptions<_> = read_options(options)?;
      let fonts = self.fonts.for_render(&options.font_scope);
      let rendered = self
        .read_document(node, options, Pass::Render, warnings)?
        .render_document(&fonts, &self.cache, warnings)
        .map_err(map_error)?;
      let output: PdfOutputType = Object::new().unchecked_into();

      output.set_data(Uint8Array::from(rendered.bytes.as_slice()));
      output.set_page_count(rendered.page_count as u32);
      let rects = rendered
        .rects
        .iter()
        .map(|rect| PdfRect {
          id: &rect.id,
          page: rect.page,
          x: rect.x,
          y: rect.y,
          width: rect.width,
          height: rect.height,
        })
        .collect::<Vec<_>>();
      output.set_rects(to_value(&rects).map_err(map_error)?);
      Ok(output)
    })
  }

  /// Lays out a node tree without rendering and returns its size in CSS px.
  /// Page options lay out at the full page width, like a header/footer band;
  /// `pageNumber` / `totalPages` hooks are filled with three-digit counters.
  #[wasm_bindgen(js_name = measurePdf)]
  pub fn measure(
    &self,
    node: NodeType,
    options: Option<MeasureOptionsType>,
  ) -> Result<MeasuredSizeType, js_sys::Error> {
    Reporter::from_options(options.as_ref().map(AsRef::as_ref)).run(|warnings| {
      let options: PdfRenderOptions<_> = read_options(options)?;
      let fonts = self.fonts.for_render(&options.font_scope);
      let measured = self
        .read_document(node, options, Pass::Render, warnings)?
        .measure(&fonts, &self.cache, warnings)
        .map_err(map_error)?;

      Ok(
        to_value(&MeasuredSizeOutput {
          width: measured.width,
          height: measured.height,
        })
        .map_err(map_error)?
        .unchecked_into(),
      )
    })
  }

  /// Reads the images a document and its bands look up and the pending fonts their text loads.
  #[wasm_bindgen(js_name = pdfNeeds)]
  pub fn needs(
    &self,
    node: NodeType,
    options: Option<PdfRenderOptionsType>,
    fonts: Option<ListedFontsType>,
  ) -> Result<RenderNeedsType, js_sys::Error> {
    Reporter::from_options(options.as_ref().map(AsRef::as_ref)).run(|warnings| {
      let listed = self.fonts.listed(fonts.map(Into::into))?;
      let mut options: PdfRenderOptions<_> = read_options(options)?;
      let fonts = self.fonts.for_needs(
        &mut options.font_families,
        listed.as_ref(),
        &options.font_scope,
      );
      let needs = self
        .read_document(node, options, Pass::Needs, warnings)?
        .needs(&fonts, &self.cache, warnings)
        .map_err(map_error)?;

      Ok(
        to_value(&NeedsOutput::new(needs, listed.as_ref()))
          .map_err(map_error)?
          .unchecked_into(),
      )
    })
  }
}
