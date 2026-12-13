//! A render job JS drives with `begin`, `step`, and `closeJob`: Rust reads the source and asks for
//! the bytes it lacks, and renders once nothing is missing.

use std::sync::{Arc, Mutex, PoisonError};

use napi::{Env, bindgen_prelude::*, sys};
use napi_derive::napi;
use serde::de::IgnoredAny;
use takumi_bindings_common::{
  Scenes,
  input::decode_images,
  job::{Answer, Inputs, Job, JobError, JobPlan, JobWarning, Needs, Step},
  options::{Draw, RenderAnimationOptions, RenderOptions},
  stylesheet,
};
use takumi_core::{
  diagnostics::{self, Warning},
  layout::{needs::RenderNeeds, node::Node},
  style::StyleSheet,
};
use takumi_raster::{SequentialScene, measure, needs, render, write_animation, write_image};

use crate::{
  JsBytes, NodeSource, RenderInput, map_error,
  pool::install,
  render_animation_task::AnimationSources,
  renderer::{MeasuredNode, RendererState},
  throwing,
  warning::TakumiWarning,
};

/// What a finished job hands back.
#[derive(Clone, Copy)]
pub(crate) enum Output {
  Image,
  Svg,
  Measure,
}

/// A job's source parsed once, for every read and the render.
enum Document {
  /// One tree and how the job outputs it.
  Single {
    output: Output,
    input: Option<RenderInput>,
    parsed: Option<(Node, Arc<StyleSheet>)>,
    options: RenderOptions,
  },
  /// An animation's scenes.
  Animation {
    sources: Option<AnimationSources>,
    parsed: Option<(Vec<(Node, u32)>, Arc<StyleSheet>)>,
    options: RenderAnimationOptions<IgnoredAny>,
  },
}

/// A job with its document, closed when dropped, so a step a signal aborted releases its leases.
pub struct Flight {
  job: Option<Job>,
  document: Document,
  state: Arc<RendererState>,
}

impl Drop for Flight {
  fn drop(&mut self) {
    if let Some(job) = self.job.take() {
      job.close(&self.state.fonts);
    }
  }
}

/// A job's error as a napi error, so [`Job::step`] reports the codes the bindings throw.
struct Failure(Error);

impl From<JobError> for Failure {
  fn from(error: JobError) -> Self {
    Self(map_error(error))
  }
}

impl From<Error> for Failure {
  fn from(error: Error) -> Self {
    Self(error)
  }
}

impl Document {
  /// The tree and stylesheet of a single document, parsed the first time.
  fn single(
    input: &mut Option<RenderInput>,
    parsed: &mut Option<(Node, Arc<StyleSheet>)>,
    state: &RendererState,
  ) -> Result<(Node, Arc<StyleSheet>)> {
    if parsed.is_none() {
      let Some(input) = input.take() else {
        return Err(Error::from_reason("this job already used its source"));
      };

      *parsed = Some(input.resolve(state)?);
    }

    let Some((node, stylesheet)) = parsed else {
      return Err(Error::from_reason("this job already used its source"));
    };

    Ok((node.clone(), Arc::clone(stylesheet)))
  }

  /// The scenes and stylesheet of an animation, parsed the first time.
  fn scenes(
    sources: &mut Option<AnimationSources>,
    parsed: &mut Option<(Vec<(Node, u32)>, Arc<StyleSheet>)>,
    options: &mut RenderAnimationOptions<IgnoredAny>,
    state: &RendererState,
  ) -> Result<(Vec<(Node, u32)>, Arc<StyleSheet>)> {
    if parsed.is_none() {
      let Some(sources) = sources.take() else {
        return Err(Error::from_reason("this job already used its scenes"));
      };
      let Scenes { nodes, css } =
        Scenes::read(sources, options.css.take(), NodeSource::into_parts)?;

      *parsed = Some((nodes, stylesheet(&state.cache, css).map_err(map_error)?));
    }

    let Some((nodes, stylesheet)) = parsed else {
      return Err(Error::from_reason("this job already used its scenes"));
    };

    Ok((nodes.clone(), Arc::clone(stylesheet)))
  }

  /// What the document needs under `inputs`.
  fn read(&mut self, state: &RendererState, inputs: Inputs<'_>) -> Result<RenderNeeds> {
    let images = decode_images(
      &state.cache,
      inputs.images.iter().filter(|image| image.is_svg()),
    );

    match self {
      Self::Single {
        input,
        parsed,
        options,
        ..
      } => {
        let (node, stylesheet) = Self::single(input, parsed, state)?;

        options.font_families = inputs.font_families;
        options.grapheme_images = Some(inputs.grapheme_images);

        let draw = Draw {
          fonts: &inputs.fonts,
          cache: &state.cache,
          stylesheet,
          images,
        };

        Ok(needs(options.raster(node, draw).map_err(map_error)?))
      }
      Self::Animation {
        sources,
        parsed,
        options,
      } => {
        let (nodes, stylesheet) = Self::scenes(sources, parsed, options, state)?;

        options.font_families = inputs.font_families;
        options.grapheme_images = Some(inputs.grapheme_images);

        let draw = Draw {
          fonts: &inputs.fonts,
          cache: &state.cache,
          stylesheet,
          images,
        };

        Ok(
          options
            .frames(nodes, draw)
            .map_err(map_error)?
            .into_iter()
            .map(|(options, _)| needs(options))
            .collect(),
        )
      }
    }
  }

  /// Renders the document under `inputs`.
  fn render(&mut self, state: &RendererState, inputs: Inputs<'_>) -> Result<Rendered> {
    let images = decode_images(&state.cache, inputs.images);

    match self {
      Self::Single {
        output,
        input,
        parsed,
        options,
      } => {
        let (node, stylesheet) = Self::single(input, parsed, state)?;

        options.font_families = inputs.font_families;
        options.grapheme_images = Some(inputs.grapheme_images);

        let draw = Draw {
          fonts: &inputs.fonts,
          cache: &state.cache,
          stylesheet,
          images,
        };

        match output {
          Output::Image => {
            let format = options
              .format
              .unwrap_or_default()
              .raster(options.quality, options.lossless);
            let image =
              render(options.raster(node, draw).map_err(map_error)?).map_err(map_error)?;
            let Some(format) = format else {
              return Ok(Rendered::Bytes(image.into_raw()));
            };
            let mut buffer = Vec::new();

            write_image(&image, &mut buffer, format).map_err(map_error)?;

            Ok(Rendered::Bytes(buffer))
          }
          Output::Svg => Ok(Rendered::Svg(
            takumi_svg::render(options.svg(node, draw).map_err(map_error)?).map_err(map_error)?,
          )),
          Output::Measure => Ok(Rendered::Measured(
            measure(options.raster(node, draw).map_err(map_error)?).map_err(map_error)?,
          )),
        }
      }
      Self::Animation {
        sources,
        parsed,
        options,
      } => {
        let (nodes, stylesheet) = Self::scenes(sources, parsed, options, state)?;

        options.font_families = inputs.font_families;
        options.grapheme_images = Some(inputs.grapheme_images);

        let format = options
          .format
          .unwrap_or_default()
          .raster(options.quality, options.lossless);
        let draw = Draw {
          fonts: &inputs.fonts,
          cache: &state.cache,
          stylesheet,
          images,
        };
        let scenes = options
          .frames(nodes, draw)
          .map_err(map_error)?
          .into_iter()
          .map(|(options, duration_ms)| {
            SequentialScene::builder()
              .duration_ms(duration_ms)
              .options(options)
              .build()
          })
          .collect::<Vec<_>>();
        let mut buffer = Vec::new();

        write_animation(&scenes, options.fps, format, &mut buffer).map_err(map_error)?;

        Ok(Rendered::Bytes(buffer))
      }
    }
  }
}

/// What a render gave.
pub enum Rendered {
  Bytes(Vec<u8>),
  Svg(String),
  Measured(takumi_raster::MeasuredNode),
}

/// What one step gave: the resources the job lacks, or its output with every warning.
pub enum Stepped {
  Needs(Needs),
  Output(Rendered, Vec<JobWarning>),
}

impl TypeName for Stepped {
  fn type_name() -> &'static str {
    "Stepped"
  }

  fn value_type() -> ValueType {
    ValueType::Object
  }
}

impl ToNapiValue for Stepped {
  unsafe fn to_napi_value(env: sys::napi_env, value: Self) -> Result<sys::napi_value> {
    let env = Env::from_raw(env);
    let mut object = Object::new(&env)?;

    match value {
      Self::Needs(needs) => object.set_named_property("needs", env.to_js_value(&needs)?)?,
      Self::Output(rendered, warnings) => {
        match rendered {
          Rendered::Bytes(bytes) => object.set_named_property("output", Buffer::from(bytes))?,
          Rendered::Svg(svg) => object.set_named_property("output", svg)?,
          Rendered::Measured(node) => {
            object.set_named_property("output", MeasuredNode::from(node))?
          }
        }

        let warnings: Vec<TakumiWarning> = warnings
          .into_iter()
          .map(|warning| TakumiWarning {
            code: warning.code,
            message: warning.message,
          })
          .collect();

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
  /// A job for `document` under `plan`, the images the render provides taken from its options.
  fn begin(state: Arc<RendererState>, mut document: Document, plan: JobPlan) -> Self {
    let images = match &mut document {
      Document::Single { options, .. } => options.images.take(),
      Document::Animation { options, .. } => options.images.take(),
    };
    let job = Job::new(&state.fonts, plan, images.unwrap_or_default());

    Self {
      flight: Arc::new(Mutex::new(Some(Flight {
        job: Some(job),
        document,
        state,
      }))),
    }
  }

  /// A job rendering `source` as `output` under `options`.
  pub(crate) fn single(
    state: Arc<RendererState>,
    source: NodeSource,
    mut options: RenderOptions,
    output: Output,
    plan: JobPlan,
  ) -> Self {
    let input = RenderInput::new(source, options.css.take());

    Self::begin(
      state,
      Document::Single {
        output,
        input: Some(input),
        parsed: None,
        options,
      },
      plan,
    )
  }

  /// A job rendering an animation's `sources` under `options`.
  pub(crate) fn animation(
    state: Arc<RendererState>,
    sources: AnimationSources,
    options: RenderAnimationOptions<IgnoredAny>,
    plan: JobPlan,
  ) -> Self {
    Self::begin(
      state,
      Document::Animation {
        sources: Some(sources),
        parsed: None,
        options,
      },
      plan,
    )
  }

  /// The job's flight, taken for one step.
  pub(crate) fn take(&self) -> Result<Flight> {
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
  pub(crate) flight: Option<Flight>,
  pub(crate) home: Arc<Mutex<Option<Flight>>>,
  pub(crate) answer: Option<Answer>,
  pub(crate) blobs: Vec<JsBytes>,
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
  type Output = Stepped;
  type JsValue = Stepped;

  fn compute(&mut self) -> Result<Self::Output> {
    let Some(flight) = self.flight.as_mut() else {
      return Err(Error::from_reason("this job is closed or already stepping"));
    };
    let Flight {
      job,
      document,
      state,
    } = flight;
    let Some(job) = job.as_mut() else {
      return Err(Error::from_reason("this job is closed"));
    };
    let answer = self.answer.take().unwrap_or_default();
    let blobs = self.blobs.drain(..).map(JsBytes::into_vec).collect();

    install(|| {
      let step = job
        .step(&state.fonts, answer, blobs, &mut |inputs| {
          document.read(state, inputs).map_err(Failure)
        })
        .map_err(|Failure(error)| error)?;

      match step {
        Step::Needs(needs) => Ok(Stepped::Needs(needs)),
        Step::Ready => {
          let (rendered, warnings): (Result<Rendered>, Vec<Warning>) =
            diagnostics::collect(|| document.render(state, job.inputs(&state.fonts)));

          Ok(Stepped::Output(rendered?, job.warnings(warnings)))
        }
      }
    })
  }

  fn resolve(&mut self, _env: Env, output: Self::Output) -> Result<Self::JsValue> {
    if let Stepped::Needs(_) = output {
      *self.home.lock().unwrap_or_else(PoisonError::into_inner) = self.flight.take();
    }

    Ok(output)
  }
}
