//! What a job renders, as one type over every output the build carries.

#[cfg(feature = "raster")]
use takumi_bindings_common::image_document::ImageDocument;
#[cfg(feature = "pdf")]
use takumi_bindings_common::pdf::PdfDocument;
use takumi_bindings_common::{
  document::{Document, Rendering},
  input::ImageSource,
  job::Inputs,
};
use takumi_core::layout::needs::RenderNeeds;
use wasm_bindgen::JsValue;

#[cfg(feature = "raster")]
use crate::image::image_output;
#[cfg(feature = "paint")]
use crate::paint::PaintDocument;
#[cfg(feature = "pdf")]
use crate::pdf::{pdf_output, read_pdf, render_pdf};
use crate::renderer::Renderer;

/// What a job renders: an image, SVG, measure, or animation, a PDF, or a paint tree.
pub enum JobDocument {
  #[cfg(feature = "raster")]
  Image(Box<ImageDocument<JsValue>>),
  #[cfg(feature = "pdf")]
  Pdf(Box<PdfDocument<JsValue>>),
  #[cfg(feature = "paint")]
  Paint(Box<PaintDocument>),
}

impl JobDocument {
  /// The images the render provides, taken from its options.
  pub fn take_images(&mut self) -> Vec<ImageSource> {
    match self {
      #[cfg(feature = "raster")]
      Self::Image(document) => document.take_images(),
      #[cfg(feature = "pdf")]
      Self::Pdf(document) => document.take_images(),
      #[cfg(feature = "paint")]
      Self::Paint(document) => document.take_images(),
    }
  }
}

impl Document<Renderer> for JobDocument {
  type Output = JsValue;

  fn read(&mut self, renderer: &Renderer, inputs: Inputs<'_>) -> Result<RenderNeeds, JsValue> {
    match self {
      #[cfg(feature = "raster")]
      Self::Image(document) => document.read(renderer, inputs),
      #[cfg(feature = "pdf")]
      Self::Pdf(document) => read_pdf(document, renderer, inputs),
      #[cfg(feature = "paint")]
      Self::Paint(document) => document.read(renderer, inputs),
    }
  }

  fn render(
    &mut self,
    renderer: &Renderer,
    inputs: Inputs<'_>,
  ) -> Result<Rendering<JsValue>, JsValue> {
    match self {
      #[cfg(feature = "raster")]
      Self::Image(document) => converted(document.render(renderer, inputs)?, image_output),
      #[cfg(feature = "pdf")]
      Self::Pdf(document) => render_pdf(document, renderer, inputs),
      #[cfg(feature = "paint")]
      Self::Paint(document) => Ok(document.render(renderer, inputs)?.map(Into::into)),
    }
  }

  fn finish(&mut self, streams: Vec<Vec<u8>>) -> Result<JsValue, JsValue> {
    match self {
      #[cfg(feature = "raster")]
      Self::Image(document) => {
        image_output(Document::<Renderer>::finish(&mut **document, streams)?)
      }
      #[cfg(feature = "pdf")]
      Self::Pdf(document) => pdf_output(Document::<Renderer>::finish(&mut **document, streams)?),
      #[cfg(feature = "paint")]
      Self::Paint(document) => document.finish(streams).map(Into::into),
    }
  }
}

/// `rendering`, its output as JavaScript receives it.
pub(crate) fn converted<O>(
  rendering: Rendering<O>,
  convert: impl FnOnce(O) -> Result<JsValue, JsValue>,
) -> Result<Rendering<JsValue>, JsValue> {
  Ok(match rendering {
    Rendering::Output(output) => Rendering::Output(convert(output)?),
    Rendering::Deflate(data) => Rendering::Deflate(data),
  })
}
