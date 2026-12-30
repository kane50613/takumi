//! PDF rendering for the WASM bindings: the methods and their JavaScript types.

use std::fmt::Display;

use js_sys::{Error, Object, Uint8Array};
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
use serde_wasm_bindgen::{Deserializer as JsDeserializer, from_value, preserve, to_value};
use takumi_core::{diagnostics::Warnings, layout::node::Node, resources::cache::Cache};
use wasm_bindgen::prelude::*;

use super::{Band, Document, PdfRenderOptions};
use crate::{
  FontStore, listed_needs,
  source::{JsSourceCache, read_source},
  source_cache::Pass,
  warning::Reporter,
};

#[wasm_bindgen]
extern "C" {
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
}

fn map_error(error: impl Display) -> Error {
  Error::new(&error.to_string())
}

/// The size `measurePdf` returns.
#[derive(Serialize)]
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

/// The parts of a renderer that a PDF call reads.
pub struct PdfCall<'r> {
  /// The renderer's fonts.
  pub fonts: &'r FontStore,
  /// The renderer's cache.
  pub cache: &'r Cache,
  /// The documents read last.
  pub sources: &'r JsSourceCache,
  /// The bands read last, apart from the documents they would push out.
  pub bands: &'r JsSourceCache,
}

impl PdfCall<'_> {
  /// The document as PDF bytes.
  pub fn render(&self, node: JsValue, options: Option<JsValue>) -> Result<Vec<u8>, Error> {
    Reporter::from_options(options.as_ref()).run(|warnings| {
      let options: PdfRenderOptions<_> = read_options(options)?;
      let fonts = self.fonts.for_render(&options.font_scope);

      self
        .read_document(node, options, Pass::Render, warnings)?
        .render(&fonts, self.cache, warnings)
        .map_err(map_error)
    })
  }

  /// The PDF with its page count and the rects of its named elements.
  pub fn render_with_layout(
    &self,
    node: JsValue,
    options: Option<JsValue>,
  ) -> Result<PdfOutputType, Error> {
    Reporter::from_options(options.as_ref()).run(|warnings| {
      let options: PdfRenderOptions<_> = read_options(options)?;
      let fonts = self.fonts.for_render(&options.font_scope);
      let rendered = self
        .read_document(node, options, Pass::Render, warnings)?
        .render_document(&fonts, self.cache, warnings)
        .map_err(map_error)?;
      let output: PdfOutputType = Object::new().unchecked_into();

      output.set_data(Uint8Array::from(rendered.bytes.as_slice()));
      output.set_page_count(rendered.page_count as u32);
      output.set_rects(to_value(&rendered.rects).map_err(map_error)?);
      Ok(output)
    })
  }

  /// The main tree's laid-out size in CSS px.
  pub fn measure(
    &self,
    node: JsValue,
    options: Option<JsValue>,
  ) -> Result<MeasuredSizeType, Error> {
    Reporter::from_options(options.as_ref()).run(|warnings| {
      let options: PdfRenderOptions<_> = read_options(options)?;
      let fonts = self.fonts.for_render(&options.font_scope);
      let measured = self
        .read_document(node, options, Pass::Render, warnings)?
        .measure(&fonts, self.cache, warnings)
        .map_err(map_error)?;
      let size = MeasuredSizeOutput {
        width: measured.width,
        height: measured.height,
      };

      Ok(to_value(&size).map_err(map_error)?.unchecked_into())
    })
  }

  /// The images and pending fonts of the document and its bands, among the `fonts` a render lists.
  pub fn needs(
    &self,
    node: JsValue,
    options: Option<JsValue>,
    fonts: Option<JsValue>,
  ) -> Result<JsValue, Error> {
    Reporter::from_options(options.as_ref()).run(|warnings| {
      let listed = self.fonts.listed(fonts)?;
      let mut options: PdfRenderOptions<_> = read_options(options)?;
      let fonts = self.fonts.for_needs(
        &mut options.font_families,
        listed.as_ref(),
        &options.font_scope,
      );
      let needs = self
        .read_document(node, options, Pass::Needs, warnings)?
        .needs(&fonts, self.cache, warnings)
        .map_err(map_error)?;

      to_value(&listed_needs(needs, listed.as_ref())).map_err(map_error)
    })
  }

  fn read_document(
    &self,
    node: JsValue,
    options: PdfRenderOptions<BandInput>,
    pass: Pass,
    warnings: &Warnings,
  ) -> Result<Document<BandInput>, Error> {
    let source = read_source(node, self.sources, pass, warnings)?;

    Document::read(source, options, |BandInput(value)| {
      match value.as_bool() {
        Some(false) => Ok((Band::Off, Vec::new())),
        Some(true) => Err(Error::new(
          "a band is a node, HTML, or false; true names nothing",
        )),
        None if value.is_string() => {
          let (node, css) = read_source(value.clone(), self.bands, pass, warnings)?;

          Ok((node.into(), css))
        }
        // Read anew each time, since a caller may change the object between renders.
        None => {
          let node = Node::deserialize_with_warnings(JsDeserializer::from(value.clone()), warnings)
            .map_err(map_error)?;

          Ok((node.into(), Vec::new()))
        }
      }
    })
  }
}

/// The options `options` describes, their defaults when it is absent.
fn read_options<T: DeserializeOwned + Default>(options: Option<JsValue>) -> Result<T, Error> {
  Ok(
    options
      .map(|options| from_value(options).map_err(map_error))
      .transpose()?
      .unwrap_or_default(),
  )
}

/// Exposes the PDF methods on a WASM renderer that `wasm_renderer!` gave a `bands` cache.
/// The binding supplies its own `NodeType`, `ListedFontsType` and `RenderNeedsType`.
#[macro_export]
macro_rules! pdf_renderer {
  ($renderer:ident) => {
    impl $renderer {
      fn pdf(&self) -> $crate::pdf::wasm::PdfCall<'_> {
        $crate::pdf::wasm::PdfCall {
          fonts: &self.fonts,
          cache: &self.cache,
          sources: &self.sources,
          bands: &self.bands,
        }
      }
    }

    #[wasm_bindgen]
    impl $renderer {
      /// Renders a node tree to PDF bytes. Without options the output is paged A4;
      /// `viewport` renders a single fixed page instead.
      #[wasm_bindgen(js_name = renderPdf, unchecked_return_type = "Uint8Array<ArrayBuffer>")]
      pub fn render_pdf(
        &self,
        node: NodeType,
        options: Option<PdfRenderOptionsType>,
      ) -> Result<Vec<u8>, js_sys::Error> {
        self.pdf().render(node.into(), options.map(Into::into))
      }

      /// Renders a PDF with its layout.
      #[wasm_bindgen(js_name = renderPdfWithLayout)]
      pub fn render_pdf_with_layout(
        &self,
        node: NodeType,
        options: Option<PdfRenderOptionsType>,
      ) -> Result<PdfOutputType, js_sys::Error> {
        self
          .pdf()
          .render_with_layout(node.into(), options.map(Into::into))
      }

      /// Lays out a node tree without rendering and returns its size in CSS px.
      /// Page options lay out at the full page width, like a header/footer band;
      /// `pageNumber` / `totalPages` hooks are filled with three-digit counters.
      #[wasm_bindgen(js_name = measurePdf)]
      pub fn measure_pdf(
        &self,
        node: NodeType,
        options: Option<MeasureOptionsType>,
      ) -> Result<MeasuredSizeType, js_sys::Error> {
        self.pdf().measure(node.into(), options.map(Into::into))
      }

      /// Reads the images a document and its bands look up and the pending fonts their text loads.
      #[wasm_bindgen(js_name = pdfNeeds)]
      pub fn pdf_needs(
        &self,
        node: NodeType,
        options: Option<PdfRenderOptionsType>,
        fonts: Option<ListedFontsType>,
      ) -> Result<RenderNeedsType, js_sys::Error> {
        self
          .pdf()
          .needs(node.into(), options.map(Into::into), fonts.map(Into::into))
          .map(JsCast::unchecked_into)
      }
    }
  };
}
