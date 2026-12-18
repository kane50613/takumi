//! What a job renders, and how a binding steps a [`Job`] over it.

use std::fmt::Display;

use takumi_core::{
  Cache,
  diagnostics::{self, Warning},
  layout::needs::RenderNeeds,
  resources::font::RegisteredFamily,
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

/// What a job does once it has every resource.
pub enum Work<D> {
  /// Renders the document.
  Render(D),
  /// Gives the families of the font a registration loaded under the key, as `registerFont` does.
  Register(String),
}

/// What a [`Work`] gave.
pub enum Settled<O> {
  Rendered(O),
  Registered(Vec<RegisteredFamily>),
}

impl<C: Context, D: Document<C>> Document<C> for Work<D> {
  type Output = Settled<D::Output>;

  fn read(&mut self, context: &C, inputs: Inputs<'_>) -> Result<RenderNeeds, C::Error> {
    match self {
      Self::Render(document) => document.read(context, inputs),
      Self::Register(_) => Ok(RenderNeeds::default()),
    }
  }

  fn render(&mut self, context: &C, inputs: Inputs<'_>) -> Result<Self::Output, C::Error> {
    match self {
      Self::Render(document) => document.render(context, inputs).map(Settled::Rendered),
      Self::Register(key) => context
        .fonts()
        .cached(key, true, None)
        .map(Settled::Registered)
        .ok_or_else(|| {
          C::error(
            ErrorCode::Internal,
            format!("the font under {key:?} left before its registration settled"),
          )
        }),
    }
  }
}

/// What one step gave: the resources the job lacks, its output with every warning, or why it
/// failed with the warnings it gave before.
pub enum Stepped<O, E> {
  Needs(Needs),
  Output(O, Vec<JobWarning>),
  Failed(E, Vec<JobWarning>),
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
/// more or renders. A failure keeps the warnings the job gave before it, which a render that
/// rejects still prints.
pub fn advance<C: Context, D: Document<C>>(
  job: &mut Job,
  context: &C,
  document: &mut D,
  answer: Answer,
  blobs: Vec<Vec<u8>>,
) -> Stepped<D::Output, C::Error> {
  let step = job
    .step(context.fonts(), answer, blobs, &mut |inputs| {
      document.read(context, inputs).map_err(StepError::Binding)
    })
    .map_err(|error| match error {
      StepError::Job(error) => C::fail(error),
      StepError::Binding(error) => error,
    });

  match step {
    Ok(Step::Needs(needs)) => Stepped::Needs(needs),
    Ok(Step::Ready) => {
      let (rendered, warnings): (Result<D::Output, C::Error>, Vec<Warning>) =
        diagnostics::collect(|| document.render(context, job.inputs(context.fonts())));
      let warnings = job.warnings(warnings);

      match rendered {
        Ok(output) => Stepped::Output(output, warnings),
        Err(error) => Stepped::Failed(error, warnings),
      }
    }
    Err(error) => Stepped::Failed(error, job.warnings(Vec::new())),
  }
}

#[cfg(test)]
mod tests {
  use serde_json::from_str;

  use super::*;

  struct Host {
    fonts: FontStore,
    cache: Cache,
  }

  impl Context for Host {
    type Source = ();
    type Error = String;

    fn fonts(&self) -> &FontStore {
      &self.fonts
    }

    fn cache(&self) -> &Cache {
      &self.cache
    }

    fn parse(&self, _: ()) -> Result<ParsedSource, String> {
      Err("no source".to_owned())
    }

    fn error(code: ErrorCode, message: String) -> String {
      format!("{}: {message}", code.as_str())
    }
  }

  struct Blank;

  impl Document<Host> for Blank {
    type Output = ();

    fn read(&mut self, _: &Host, _: Inputs<'_>) -> Result<RenderNeeds, String> {
      Ok(RenderNeeds::default())
    }

    fn render(&mut self, _: &Host, _: Inputs<'_>) -> Result<(), String> {
      Ok(())
    }
  }

  #[test]
  fn a_failed_step_keeps_the_warnings_given_before_it() {
    let cache = Cache::default();
    let host = Host {
      fonts: FontStore::new(cache.clone()).unwrap(),
      cache,
    };
    let plan = from_str(
      r#"{ "fonts": [
        { "key": "spare", "optional": true, "options": { "name": "Spare" } },
        { "key": "needed", "options": { "name": "Needed" } }
      ] }"#,
    )
    .unwrap();
    let mut job = Job::new(&host.fonts, plan, Vec::new());

    assert!(matches!(
      advance(&mut job, &host, &mut Blank, Answer::default(), Vec::new()),
      Stepped::Needs(_)
    ));

    let answer = from_str(
      r#"{ "fonts": [{ "index": 0, "error": "offline" }, { "index": 1, "error": "404" }] }"#,
    )
    .unwrap();
    let Stepped::Failed(error, warnings) = advance(&mut job, &host, &mut Blank, answer, Vec::new())
    else {
      panic!("the step did not fail");
    };

    assert_eq!(error, "font: Failed to load the font needed: 404");
    assert_eq!(
      warnings
        .into_iter()
        .map(|warning| warning.message)
        .collect::<Vec<_>>(),
      ["Failed to load the font spare: offline"]
    );
    job.close(&host.fonts);
  }
}
