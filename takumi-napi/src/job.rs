//! A render job JS drives with `begin`, `step`, and `closeJob`: Rust reads the source and asks for
//! the bytes it lacks, and renders once nothing is missing.

use std::sync::{Arc, Mutex, PoisonError};

use napi::{Env, bindgen_prelude::*, sys};
use napi_derive::napi;
use takumi_bindings_common::{
  FontStore,
  document::{Context, Document, Rendering, Stepped, advance},
  error_code::ErrorCode,
  image_document::{ImageDocument, Rendered},
  input::ImageSource,
  job::{Answer, Inputs, Job, JobPlan},
  pdf::{PdfContext, PdfDocument, PdfRendered},
  source_cache::ParsedSource,
};
use takumi_core::{Cache, layout::needs::RenderNeeds};

use crate::{
  JsBytes, NodeSource, coded_error,
  pool::install,
  read_html,
  renderer::{MeasuredNode, RendererState},
  tagged, throwing,
  warning::TakumiWarning,
};

impl Context for RendererState {
  type Source = NodeSource;
  type Error = Error;

  fn fonts(&self) -> &FontStore {
    &self.fonts
  }

  fn cache(&self) -> &Cache {
    &self.cache
  }

  fn parse(&self, source: NodeSource) -> Result<ParsedSource> {
    source.into_parts(&self.sources)
  }

  fn error(code: ErrorCode, message: String) -> Error {
    tagged(code, message)
  }
}

impl PdfContext for RendererState {
  fn parse_band(&self, html: &str) -> Result<ParsedSource> {
    read_html(html, &self.bands)
  }
}

/// What a job renders: an image, SVG, measure, or animation, or a PDF.
pub enum JobDocument {
  Image(Box<ImageDocument<NodeSource>>),
  Pdf(Box<PdfDocument<NodeSource>>),
}

impl JobDocument {
  /// The images the render provides, taken from its options.
  fn take_images(&mut self) -> Vec<ImageSource> {
    match self {
      Self::Image(document) => document.take_images(),
      Self::Pdf(document) => document.take_images(),
    }
  }
}

/// What a job rendered.
pub enum JobOutput {
  Image(Rendered),
  Pdf(PdfRendered),
}

impl Document<RendererState> for JobDocument {
  type Output = JobOutput;

  fn read(&mut self, context: &RendererState, inputs: Inputs<'_>) -> Result<RenderNeeds> {
    match self {
      Self::Image(document) => document.read(context, inputs),
      Self::Pdf(document) => document.read(context, inputs),
    }
  }

  fn render(
    &mut self,
    context: &RendererState,
    inputs: Inputs<'_>,
  ) -> Result<Rendering<JobOutput>> {
    match self {
      Self::Image(document) => Ok(document.render(context, inputs)?.map(JobOutput::Image)),
      Self::Pdf(document) => Ok(document.render(context, inputs)?.map(JobOutput::Pdf)),
    }
  }

  fn finish(&mut self, streams: Vec<Vec<u8>>) -> Result<Rendering<JobOutput>> {
    match self {
      Self::Image(document) => {
        Ok(Document::<RendererState>::finish(&mut **document, streams)?.map(JobOutput::Image))
      }
      Self::Pdf(document) => {
        Ok(Document::<RendererState>::finish(&mut **document, streams)?.map(JobOutput::Pdf))
      }
    }
  }
}

/// A job with its document, closed when dropped, so a step a signal aborted releases its leases.
pub struct Flight {
  job: Option<Job>,
  document: JobDocument,
  state: Arc<RendererState>,
}

impl Drop for Flight {
  fn drop(&mut self) {
    if let Some(job) = self.job.take() {
      job.close(&self.state.fonts);
    }
  }
}

/// What one step gave, as JS receives it.
pub struct JsStepped(Stepped<JobOutput, Error>);

impl TypeName for JsStepped {
  fn type_name() -> &'static str {
    "Stepped"
  }

  fn value_type() -> ValueType {
    ValueType::Object
  }
}

impl ToNapiValue for JsStepped {
  unsafe fn to_napi_value(env: sys::napi_env, value: Self) -> Result<sys::napi_value> {
    let env = Env::from_raw(env);
    let mut object = Object::new(&env)?;

    match value.0 {
      Stepped::Needs(needs) => object.set_named_property("needs", env.to_js_value(&needs)?)?,
      Stepped::Output(rendered, warnings) => {
        match rendered {
          JobOutput::Image(Rendered::Bytes(bytes)) | JobOutput::Pdf(PdfRendered::Pdf(bytes)) => {
            object.set_named_property("output", Buffer::from(bytes))?;
          }
          JobOutput::Image(Rendered::Text(text)) => object.set_named_property("output", text)?,
          JobOutput::Image(Rendered::Measured(node)) => {
            object.set_named_property("output", MeasuredNode::from(node))?;
          }
          JobOutput::Pdf(PdfRendered::Measured(size)) => {
            let mut measured = Object::new(&env)?;

            measured.set_named_property("width", f64::from(size.width))?;
            measured.set_named_property("height", f64::from(size.height))?;
            object.set_named_property("output", measured)?;
          }
        }

        let warnings: Vec<TakumiWarning> = warnings.into_iter().map(Into::into).collect();

        object.set_named_property("warnings", warnings)?;
      }
      Stepped::Failed(error, warnings) => {
        let warnings: Vec<TakumiWarning> = warnings.into_iter().map(Into::into).collect();

        object.set_named_property("error", coded_error(&env, &error)?)?;
        object.set_named_property("warnings", warnings)?;
      }
    }

    // SAFETY: `env` is the live environment this conversion was called with.
    unsafe { Object::to_napi_value(env.raw(), object) }
  }
}

/// A render in progress, which `step` advances and `closeJob` ends.
#[napi]
pub struct RenderJob {
  flight: Arc<Mutex<Option<Flight>>>,
}

impl RenderJob {
  /// A job rendering `document` under `plan`, the images the render provides taken from its
  /// options.
  pub(crate) fn begin(state: Arc<RendererState>, mut document: JobDocument, plan: JobPlan) -> Self {
    let job = Job::new(&state.fonts, plan, document.take_images());

    Self {
      flight: Arc::new(Mutex::new(Some(Flight {
        job: Some(job),
        document,
        state,
      }))),
    }
  }

  /// The job's flight, taken for one step.
  fn take(&self) -> Result<Flight> {
    self
      .flight
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .take()
      .ok_or_else(|| Error::from_reason("this job is closed or already stepping"))
  }

  /// Ends the job, releasing its leases.
  pub(crate) fn close(&self) {
    drop(
      self
        .flight
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take(),
    );
  }
}

/// One step of a job, run on a worker.
pub struct StepTask {
  flight: Option<Flight>,
  home: Arc<Mutex<Option<Flight>>>,
  answer: Option<Answer>,
  blobs: Vec<JsBytes>,
}

impl StepTask {
  pub(crate) fn new(job: &RenderJob, answer: Answer, blobs: Vec<JsBytes>) -> Result<Self> {
    Ok(Self {
      flight: Some(job.take()?),
      home: Arc::clone(&job.flight),
      answer: Some(answer),
      blobs,
    })
  }
}

impl Task for StepTask {
  fn reject(&mut self, env: Env, error: Error) -> Result<Self::JsValue> {
    throwing(&env, Err(error))
  }
  type Output = JsStepped;
  type JsValue = JsStepped;

  fn compute(&mut self) -> Result<Self::Output> {
    let Some(Flight {
      job: Some(job),
      document,
      state,
    }) = self.flight.as_mut()
    else {
      return Err(Error::from_reason("this job is closed"));
    };
    let answer = self.answer.take().unwrap_or_default();
    let blobs = self.blobs.drain(..).map(JsBytes::into_vec).collect();

    Ok(JsStepped(install(|| {
      advance(job, &**state, document, answer, blobs)
    })))
  }

  fn resolve(&mut self, _env: Env, output: Self::Output) -> Result<Self::JsValue> {
    if let Stepped::Needs(_) = output.0 {
      *self.home.lock().unwrap_or_else(PoisonError::into_inner) = self.flight.take();
    }

    Ok(output)
  }
}
