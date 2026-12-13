//! What a job renders, and how a binding steps a [`Job`] over it.

use std::fmt::Display;

use takumi_core::{
  Cache,
  diagnostics::{self, Warning},
  layout::needs::RenderNeeds,
};

use crate::{
  FontStore,
  error_code::{Coded, ErrorCode},
  job::{Answer, Inputs, Job, JobError, JobWarning, Needs, Step},
  source_cache::ParsedSource,
};

/// What a binding gives a document: its fonts and cache, how it parses a source, and how it makes
/// an error.
pub trait Context {
  /// A source as the binding read it from JavaScript.
  type Source;
  type Error;

  fn fonts(&self) -> &FontStore;
  fn cache(&self) -> &Cache;
  /// The tree `source` holds and the CSS of its `<style>` elements.
  fn parse(&self, source: Self::Source) -> Result<ParsedSource, Self::Error>;
  /// An error with `code` and `message`.
  fn error(code: ErrorCode, message: String) -> Self::Error;

  /// `error` as this binding throws it.
  fn fail(error: impl Coded + Display) -> Self::Error {
    Self::error(error.code(), error.to_string())
  }
}

/// A source a job reads and renders.
pub trait Document<C: Context> {
  type Output;

  /// What the source needs under `inputs`.
  fn read(&mut self, context: &C, inputs: Inputs<'_>) -> Result<RenderNeeds, C::Error>;
  /// Renders the source under `inputs`.
  fn render(&mut self, context: &C, inputs: Inputs<'_>) -> Result<Self::Output, C::Error>;
}

/// What one step gave: the resources the job lacks, or its output with every warning.
pub enum Stepped<O> {
  Needs(Needs),
  Output(O, Vec<JobWarning>),
}

/// A failure of a step: the job's own, or the binding's.
enum StepError<E> {
  Job(JobError),
  Binding(E),
}

impl<E> From<JobError> for StepError<E> {
  fn from(error: JobError) -> Self {
    Self::Job(error)
  }
}

/// Hands `job` what `answer` and `blobs` hold, then advances it over `document` until it needs
/// more or renders.
pub fn advance<C: Context, D: Document<C>>(
  job: &mut Job,
  context: &C,
  document: &mut D,
  answer: Answer,
  blobs: Vec<Vec<u8>>,
) -> Result<Stepped<D::Output>, C::Error> {
  let step = job
    .step(context.fonts(), answer, blobs, &mut |inputs| {
      document.read(context, inputs).map_err(StepError::Binding)
    })
    .map_err(|error| match error {
      StepError::Job(error) => C::fail(error),
      StepError::Binding(error) => error,
    })?;

  match step {
    Step::Needs(needs) => Ok(Stepped::Needs(needs)),
    Step::Ready => {
      let (rendered, warnings): (Result<D::Output, C::Error>, Vec<Warning>) =
        diagnostics::collect(|| document.render(context, job.inputs(context.fonts())));

      Ok(Stepped::Output(rendered?, job.warnings(warnings)))
    }
  }
}
