//! What a job renders, and how a binding steps a [`Job`] over it.

use std::fmt::Display;

use takumi_core::{
  Cache, diagnostics,
  layout::needs::RenderNeeds,
  resources::{deflate::Deflate, font::RegisteredFamily},
};

use crate::{
  FontStore,
  error_code::{Coded, ErrorCode},
  job::{Answer, Inputs, Job, JobError, JobWarning, Needs, ReadTree, Step},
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

/// What a render gave: its output, or the data the host deflates before [`Document::finish`]
/// finishes the output it holds.
pub enum Rendering<O> {
  Output(O),
  Deflate(Vec<Deflate>),
}

impl<O> Rendering<O> {
  /// The output passed through `map`.
  pub fn map<P>(self, map: impl FnOnce(O) -> P) -> Rendering<P> {
    match self {
      Self::Output(output) => Rendering::Output(map(output)),
      Self::Deflate(data) => Rendering::Deflate(data),
    }
  }
}

/// A source a job reads and renders.
pub trait Document<C: Context> {
  type Output;

  /// What the source needs under `inputs`.
  fn read(&mut self, context: &C, inputs: Inputs<'_>) -> Result<RenderNeeds, C::Error>;
  /// Renders the source under `inputs`.
  fn render(
    &mut self,
    context: &C,
    inputs: Inputs<'_>,
  ) -> Result<Rendering<Self::Output>, C::Error>;

  /// The output the last render held, from the zlib streams of the data it gave in order, or more
  /// data to deflate before the output finishes.
  fn finish(&mut self, _streams: Vec<Vec<u8>>) -> Result<Rendering<Self::Output>, C::Error> {
    Err(nothing_held::<C>())
  }
}

/// The error of a finish with no output held.
pub(crate) fn nothing_held<C: Context>() -> C::Error {
  C::error(
    ErrorCode::Internal,
    "this job holds no output to finish".to_owned(),
  )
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

  fn render(
    &mut self,
    context: &C,
    inputs: Inputs<'_>,
  ) -> Result<Rendering<Self::Output>, C::Error> {
    match self {
      Self::Render(document) => Ok(document.render(context, inputs)?.map(Settled::Rendered)),
      Self::Register(key) => context
        .fonts()
        .cached(key, true, None)
        .map(|families| Rendering::Output(Settled::Registered(families)))
        .ok_or_else(|| {
          C::error(
            ErrorCode::Internal,
            format!("the font under {key:?} left before its registration settled"),
          )
        }),
    }
  }

  fn finish(&mut self, streams: Vec<Vec<u8>>) -> Result<Rendering<Self::Output>, C::Error> {
    match self {
      Self::Render(document) => Ok(document.finish(streams)?.map(Settled::Rendered)),
      Self::Register(_) => Err(nothing_held::<C>()),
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
/// more or renders. A render whose output waits on data the host deflates asks for it, and the
/// next step finishes the output from what the host answers. A failure keeps the warnings the job
/// gave before it, which a render that rejects still prints.
pub fn advance<C: Context, D: Document<C>>(
  job: &mut Job,
  context: &C,
  document: &mut D,
  answer: Answer,
  blobs: Vec<Vec<u8>>,
) -> Stepped<D::Output, C::Error> {
  if job.is_compressing() {
    let (warnings, streams) = job.compressed(answer, blobs);
    let finished = streams
      .map_err(|reason| {
        C::error(
          ErrorCode::Encode,
          format!("Failed to compress the output: {reason}"),
        )
      })
      .and_then(|streams| document.finish(streams));

    return match finished {
      Ok(Rendering::Output(output)) => Stepped::Output(output, warnings),
      Ok(Rendering::Deflate(data)) => Stepped::Needs(job.compress(data, warnings)),
      Err(error) => Stepped::Failed(error, warnings),
    };
  }

  let tree = ReadTree::default();
  let step = job
    .step(context.fonts(), answer, blobs, &mut |inputs| {
      tree.clear();

      let inputs = Inputs {
        tree: inputs.settled.then_some(&tree),
        ..inputs
      };

      document.read(context, inputs).map_err(StepError::Binding)
    })
    .map_err(|error| match error {
      StepError::Job(error) => C::fail(error),
      StepError::Binding(error) => error,
    });

  match step {
    Ok(Step::Needs(needs)) => Stepped::Needs(needs),
    Ok(Step::Ready) => {
      let inputs = Inputs {
        tree: Some(&tree),
        ..job.inputs(context.fonts())
      };
      let (rendered, warnings) = diagnostics::collect(|| document.render(context, inputs));
      let warnings = job.warnings(warnings);

      match rendered {
        Ok(Rendering::Output(output)) => Stepped::Output(output, warnings),
        Ok(Rendering::Deflate(data)) => Stepped::Needs(job.compress(data, warnings)),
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
  use crate::job::{JobPlan, Uncompressed};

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

    fn render(&mut self, _: &Host, _: Inputs<'_>) -> Result<Rendering<()>, String> {
      Ok(Rendering::Output(()))
    }
  }

  #[test]
  fn a_failed_step_keeps_the_warnings_given_before_it() {
    let host = host();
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

  /// A document whose output is the streams of the data it gives the host to deflate.
  struct Deflated;

  impl Document<Host> for Deflated {
    type Output = Vec<Vec<u8>>;

    fn read(&mut self, _: &Host, _: Inputs<'_>) -> Result<RenderNeeds, String> {
      Ok(RenderNeeds::default())
    }

    fn render(&mut self, _: &Host, _: Inputs<'_>) -> Result<Rendering<Vec<Vec<u8>>>, String> {
      Ok(Rendering::Deflate(vec![Deflate {
        data: b"pixels".to_vec(),
        level: 6,
      }]))
    }

    fn finish(&mut self, streams: Vec<Vec<u8>>) -> Result<Rendering<Vec<Vec<u8>>>, String> {
      Ok(Rendering::Output(streams))
    }
  }

  /// A document that deflates in two rounds, as a PDF deflates its streams and then the
  /// cross-reference stream their lengths place.
  #[derive(Default)]
  struct DeflatedTwice {
    first: Option<Vec<Vec<u8>>>,
  }

  impl Document<Host> for DeflatedTwice {
    type Output = Vec<Vec<u8>>;

    fn read(&mut self, _: &Host, _: Inputs<'_>) -> Result<RenderNeeds, String> {
      Ok(RenderNeeds::default())
    }

    fn render(
      &mut self,
      context: &Host,
      inputs: Inputs<'_>,
    ) -> Result<Rendering<Self::Output>, String> {
      Deflated.render(context, inputs)
    }

    fn finish(&mut self, streams: Vec<Vec<u8>>) -> Result<Rendering<Self::Output>, String> {
      let Some(first) = self.first.take() else {
        self.first = Some(streams);

        return Ok(Rendering::Deflate(vec![Deflate {
          data: b"xref".to_vec(),
          level: 6,
        }]));
      };

      Ok(Rendering::Output(
        first.into_iter().chain(streams).collect(),
      ))
    }
  }

  fn host() -> Host {
    let cache = Cache::default();

    Host {
      fonts: FontStore::new(cache.clone()).unwrap(),
      cache,
    }
  }

  #[test]
  fn a_render_that_deflates_finishes_from_what_the_host_compressed() {
    let host = host();
    let mut job = Job::new(&host.fonts, JobPlan::default(), Vec::new());
    let Stepped::Needs(needs) = advance(
      &mut job,
      &host,
      &mut Deflated,
      Answer::default(),
      Vec::new(),
    ) else {
      panic!("the render asked for nothing");
    };

    assert_eq!(
      needs.compress,
      [Uncompressed {
        format: "deflate",
        data: b"pixels".to_vec(),
        level: 6,
      }]
    );

    let answer = from_str(r#"{ "compressed": [{ "blob": 1 }] }"#).unwrap();
    let Stepped::Output(streams, _) = advance(
      &mut job,
      &host,
      &mut Deflated,
      answer,
      vec![Vec::new(), b"stream".to_vec()],
    ) else {
      panic!("the job did not finish");
    };

    assert_eq!(streams, [b"stream".to_vec()]);
    job.close(&host.fonts);
  }

  #[test]
  fn a_finish_that_deflates_again_asks_the_host_once_more() {
    let host = host();
    let mut job = Job::new(&host.fonts, JobPlan::default(), Vec::new());
    let mut document = DeflatedTwice::default();
    let answer = || from_str(r#"{ "compressed": [{ "blob": 0 }] }"#).unwrap();

    advance(
      &mut job,
      &host,
      &mut document,
      Answer::default(),
      Vec::new(),
    );

    let Stepped::Needs(needs) = advance(
      &mut job,
      &host,
      &mut document,
      answer(),
      vec![b"stream".to_vec()],
    ) else {
      panic!("the second round asked for nothing");
    };

    assert_eq!(needs.compress[0].data, b"xref");

    let Stepped::Output(streams, _) = advance(
      &mut job,
      &host,
      &mut document,
      answer(),
      vec![b"xref stream".to_vec()],
    ) else {
      panic!("the job did not finish");
    };

    assert_eq!(streams, [b"stream".to_vec(), b"xref stream".to_vec()]);
    job.close(&host.fonts);
  }

  #[test]
  fn a_stream_the_host_fails_to_compress_fails_the_render() {
    let host = host();
    let mut job = Job::new(&host.fonts, JobPlan::default(), Vec::new());

    advance(
      &mut job,
      &host,
      &mut Deflated,
      Answer::default(),
      Vec::new(),
    );

    let answer = from_str(r#"{ "compressed": [{ "error": "no zlib" }] }"#).unwrap();
    let Stepped::Failed(error, _) = advance(&mut job, &host, &mut Deflated, answer, Vec::new())
    else {
      panic!("the render did not fail");
    };

    assert_eq!(error, "encode: Failed to compress the output: no zlib");
    job.close(&host.fonts);
  }
}
