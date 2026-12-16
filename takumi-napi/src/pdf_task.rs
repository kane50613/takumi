//! PDF renders, measures, and needs reads, read on the JS thread and run on a worker.

use std::sync::Arc;

use napi::bindgen_prelude::*;
use takumi_bindings_common::{
  input::{ListedFont, ListedFonts},
  pdf::{Document, MeasuredSize, options::PdfRenderOptions},
};
use takumi_core::{Fonts, layout::needs::RenderNeeds as DocumentNeeds};

use crate::{
  NodeSource, map_error,
  pool::install,
  renderer::{PdfMeasuredSize, RenderNeeds, RendererState},
};

/// A document and its options as JS passed them, parsed on the worker.
pub(crate) struct PdfJob {
  source: Option<NodeSource>,
  options: Option<PdfRenderOptions>,
  state: Arc<RendererState>,
}

impl PdfJob {
  pub(crate) fn new(
    source: NodeSource,
    options: PdfRenderOptions,
    state: Arc<RendererState>,
  ) -> Self {
    Self {
      source: Some(source),
      options: Some(options),
      state,
    }
  }

  /// The document, its main tree and HTML bands parsed.
  fn document(&mut self) -> Result<Document> {
    let (Some(source), Some(options)) = (self.source.take(), self.options.take()) else {
      return Err(Error::from_reason("this PDF job already used its input"));
    };

    Document::read(source.into_parts(&self.state.sources)?, options, |html| {
      NodeSource::Html(html.to_owned()).into_parts(&self.state.bands)
    })
  }
}

/// A render to PDF bytes.
pub struct PdfRenderTask {
  job: PdfJob,
  /// The fonts as they were when the call was made, so a later change leaves this one alone.
  fonts: Arc<Fonts>,
}

impl PdfRenderTask {
  pub(crate) fn new(
    source: NodeSource,
    options: PdfRenderOptions,
    state: Arc<RendererState>,
  ) -> Self {
    Self {
      fonts: options.render_fonts(&state.fonts),
      job: PdfJob::new(source, options, state),
    }
  }
}

impl Task for PdfRenderTask {
  type Output = Vec<u8>;
  type JsValue = Buffer;

  fn compute(&mut self) -> Result<Self::Output> {
    install(|| {
      self
        .job
        .document()?
        .render(&self.fonts, &self.job.state.cache)
        .map_err(map_error)
    })
  }

  fn resolve(&mut self, _env: Env, output: Self::Output) -> Result<Self::JsValue> {
    Ok(output.into())
  }
}

/// A measure of the main tree in CSS px.
pub struct PdfMeasureTask(pub(crate) PdfJob);

impl Task for PdfMeasureTask {
  type Output = MeasuredSize;
  type JsValue = PdfMeasuredSize;

  fn compute(&mut self) -> Result<Self::Output> {
    install(|| {
      let state = Arc::clone(&self.0.state);

      self
        .0
        .document()?
        .measure(&state.fonts, &state.cache)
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
    options: PdfRenderOptions,
    fonts: Option<Vec<ListedFont>>,
    state: Arc<RendererState>,
  ) -> Self {
    let listed = fonts.map(|fonts| state.fonts.read_listed(fonts));

    Self {
      job: PdfJob::new(source, options, state),
      listed,
    }
  }
}

impl Task for PdfNeedsTask {
  type Output = DocumentNeeds;
  type JsValue = RenderNeeds;

  fn compute(&mut self) -> Result<Self::Output> {
    install(|| {
      let state = Arc::clone(&self.job.state);

      self
        .job
        .document()?
        .needs(&state.fonts, &state.cache, self.listed.as_ref())
        .map_err(map_error)
    })
  }

  fn resolve(&mut self, _env: Env, output: Self::Output) -> Result<Self::JsValue> {
    Ok(RenderNeeds::new(output, self.listed.as_ref()))
  }
}
