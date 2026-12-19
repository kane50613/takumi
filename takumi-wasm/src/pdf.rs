//! Paged PDF documents on the shared renderer.

use js_sys::Uint8Array;
use serde::Serialize;
use serde_wasm_bindgen::{from_value, to_value};
use takumi_bindings_common::{
  document::{Document, Rendering},
  error_code::{ErrorCode, coded_js_error},
  job::Inputs,
  pdf::{PdfContext, PdfDocument, PdfOutput, PdfRenderOptions, PdfRendered},
  source::read_source,
  source_cache::ParsedSource,
};
use takumi_core::{diagnostics, layout::needs::RenderNeeds};
use wasm_bindgen::prelude::*;

use crate::{
  helper::map_error,
  job::{JobDocument, converted},
  model::SourceType,
  renderer::{RenderJob, Renderer},
};

#[wasm_bindgen(typescript_custom_section)]
const TS_PDF: &'static str = include_str!("./pdf.d.ts");

/// The size a PDF measure job outputs.
#[derive(Serialize)]
struct MeasuredSizeOutput {
  width: f32,
  height: f32,
}

#[wasm_bindgen]
impl Renderer {
  /// Starts a job that renders a document to PDF bytes, or measures it, once it has every
  /// resource.
  #[wasm_bindgen(js_name = beginPdf)]
  pub fn begin_pdf(
    &self,
    source: SourceType,
    #[wasm_bindgen(unchecked_param_type = "PdfRenderOptions | MeasureOptions | undefined")]
    options: JsValue,
    #[wasm_bindgen(unchecked_param_type = "object")] plan: JsValue,
    #[wasm_bindgen(unchecked_param_type = "\"pdf\" | \"measure\"")] output: &str,
  ) -> Result<RenderJob, JsValue> {
    self.job(pdf_document(source, options, output)?, plan)
  }
}

/// The document a PDF job renders from `source` under `options`.
// Out of line, as are `read_pdf` and `render_pdf`, so the PDF chunk takes the work instead of the
// exports every output shares.
#[inline(never)]
fn pdf_document(
  source: SourceType,
  options: JsValue,
  output: &str,
) -> Result<JobDocument, JsValue> {
  let Some(output) = PdfOutput::from_name(output) else {
    return Err(
      coded_js_error(
        ErrorCode::InvalidInput,
        format!("no job output is named {output:?}"),
      )
      .into(),
    );
  };
  // A band given as a tree parses as the options do, so its warnings wait for the first read.
  let (options, warnings) = diagnostics::collect(|| {
    if options.is_undefined() {
      Ok(PdfRenderOptions::default())
    } else {
      from_value::<PdfRenderOptions>(options)
    }
  });

  Ok(JobDocument::Pdf(Box::new(PdfDocument::new(
    source.into(),
    options.map_err(map_error)?,
    warnings,
    output,
  ))))
}

/// What a PDF `document` needs under `inputs`.
#[inline(never)]
pub(crate) fn read_pdf(
  document: &mut PdfDocument<JsValue>,
  renderer: &Renderer,
  inputs: Inputs<'_>,
) -> Result<RenderNeeds, JsValue> {
  document.read(renderer, inputs)
}

/// Renders a PDF `document` under `inputs`, as JavaScript receives it.
#[inline(never)]
pub(crate) fn render_pdf(
  document: &mut PdfDocument<JsValue>,
  renderer: &Renderer,
  inputs: Inputs<'_>,
) -> Result<Rendering<JsValue>, JsValue> {
  converted(document.render(renderer, inputs)?, pdf_output)
}

/// The PDF a `document` held, from the zlib streams of the data it gave, or its next round.
#[inline(never)]
pub(crate) fn finish_pdf(
  document: &mut PdfDocument<JsValue>,
  streams: Vec<Vec<u8>>,
) -> Result<Rendering<JsValue>, JsValue> {
  converted(Document::<Renderer>::finish(document, streams)?, pdf_output)
}

/// What a PDF job rendered, as JavaScript receives it.
fn pdf_output(rendered: PdfRendered) -> Result<JsValue, JsValue> {
  match rendered {
    PdfRendered::Pdf(pdf) => Ok(Uint8Array::from(pdf.as_slice()).into()),
    PdfRendered::Measured(size) => Ok(
      to_value(&MeasuredSizeOutput {
        width: size.width,
        height: size.height,
      })
      .map_err(map_error)?,
    ),
  }
}

impl PdfContext for Renderer {
  fn parse_band(&self, html: &str) -> Result<ParsedSource, JsValue> {
    Ok(read_source(JsValue::from_str(html), &self.bands)?)
  }
}
