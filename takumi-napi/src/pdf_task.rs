//! Native PDF tasks parse HTML and JSON and lay out documents on a worker.

use std::sync::Arc;

use napi::bindgen_prelude::*;
use takumi_bindings_common::{
  input::{ListedFont, ListedFonts},
  pdf::{Document, MeasuredSize, RenderedPdf, options::PdfRenderOptions},
};
use takumi_core::{Fonts, layout::needs::RenderNeeds as DocumentNeeds};

use crate::{
  NodeSource, map_error,
  pool::install,
  renderer::{PdfFile, PdfMeasuredSize, RenderNeeds, RendererState},
};

/// A document and its options as JS passed them, parsed on the worker.
pub(crate) struct PdfJob {
  input: Option<(NodeSource, PdfRenderOptions)>,
  /// The fonts as they were when the call was made, so a later change leaves this one alone.
  fonts: Arc<Fonts>,
  state: Arc<RendererState>,
}

impl PdfJob {
  pub(crate) fn new(
    source: NodeSource,
    options: PdfRenderOptions,
    state: Arc<RendererState>,
  ) -> Self {
    let fonts = options.render_fonts(&state.fonts);

    Self {
      input: Some((source, options)),
      fonts,
      state,
    }
  }

  /// The document, its main tree and HTML bands parsed.
  fn document(&mut self) -> Result<Document> {
    let Some((source, options)) = self.input.take() else {
      return Err(Error::from_reason("this PDF job already used its input"));
    };

    Document::read(source.into_parts(&self.state.sources)?, options, |html| {
      NodeSource::Html(html.to_owned()).into_parts(&self.state.bands)
    })
  }
}

/// A render to a PDF file.
pub struct PdfRenderTask(pub(crate) PdfJob);

impl Task for PdfRenderTask {
  type Output = RenderedPdf;
  type JsValue = PdfFile;

  fn compute(&mut self) -> Result<Self::Output> {
    install(|| {
      self
        .0
        .document()?
        .render(&self.0.fonts, &self.0.state.cache)
        .map_err(map_error)
    })
  }

  fn resolve(&mut self, _env: Env, output: Self::Output) -> Result<Self::JsValue> {
    Ok(PdfFile {
      page_count: output.page_count as u32,
      data: output.bytes.into(),
    })
  }
}

/// A measure of the main tree in CSS px.
pub struct PdfMeasureTask(pub(crate) PdfJob);

impl Task for PdfMeasureTask {
  type Output = MeasuredSize;
  type JsValue = PdfMeasuredSize;

  fn compute(&mut self) -> Result<Self::Output> {
    install(|| {
      self
        .0
        .document()?
        .measure(Arc::clone(&self.0.fonts), &self.0.state.cache)
        .map_err(map_error)
    })
  }

  fn resolve(&mut self, _env: Env, output: Self::Output) -> Result<Self::JsValue> {
    Ok(PdfMeasuredSize {
      width: f64::from(output.width),
      height: f64::from(output.height),
    })
  }
}

/// A read of what the document and its bands need fetched.
pub struct PdfNeedsTask {
  job: PdfJob,
  listed: Option<ListedFonts>,
}

impl PdfNeedsTask {
  pub(crate) fn new(
    source: NodeSource,
    mut options: PdfRenderOptions,
    fonts: Option<Vec<ListedFont>>,
    state: Arc<RendererState>,
  ) -> Self {
    let listed = fonts.map(|fonts| state.fonts.read_listed(fonts));
    let fonts = options.needs_fonts(&state.fonts, listed.as_ref());

    Self {
      job: PdfJob {
        input: Some((source, options)),
        fonts,
        state,
      },
      listed,
    }
  }
}

impl Task for PdfNeedsTask {
  type Output = DocumentNeeds;
  type JsValue = RenderNeeds;

  fn compute(&mut self) -> Result<Self::Output> {
    install(|| {
      self
        .job
        .document()?
        .needs(Arc::clone(&self.job.fonts), &self.job.state.cache)
        .map_err(map_error)
    })
  }

  fn resolve(&mut self, _env: Env, output: Self::Output) -> Result<Self::JsValue> {
    Ok(RenderNeeds::new(output, self.listed.as_ref()))
  }
}
