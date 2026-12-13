//! What a job renders: a source parsed once for every read and the render, and how a binding steps
//! a [`Job`] over it.

use std::{fmt::Display, mem::replace, sync::Arc};

use serde::de::IgnoredAny;
use takumi_core::{
  Cache,
  diagnostics::{self, Warning},
  layout::{needs::RenderNeeds, node::Node},
  resources::image::to_data_url,
  style::StyleSheet,
};
use takumi_raster::{
  MeasuredNode, SequentialScene, measure, needs, render, write_animation, write_image,
};

use crate::{
  FontStore, Scenes, append_css,
  error_code::{Coded, ErrorCode},
  input::{ImageSource, decode_images},
  job::{Answer, Inputs, Job, JobError, JobWarning, Needs, Step},
  options::{Draw, RenderAnimationOptions, RenderOptions},
  source_cache::ParsedSource,
  stylesheet,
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

/// What an image document outputs.
#[derive(Clone, Copy)]
pub enum Output {
  Image,
  /// The image as a `data:` URL.
  DataUrl,
  Svg,
  Measure,
}

impl Output {
  /// The output a binding names `name`.
  pub fn from_name(name: &str) -> Option<Self> {
    match name {
      "image" => Some(Self::Image),
      "dataUrl" => Some(Self::DataUrl),
      "svg" => Some(Self::Svg),
      "measure" => Some(Self::Measure),
      _ => None,
    }
  }
}

/// What an image document rendered.
pub enum Rendered {
  Bytes(Vec<u8>),
  /// SVG markup or a `data:` URL.
  Text(String),
  Measured(MeasuredNode),
}

/// A source parsed the first time a read or the render needs it.
enum Parsed<S, T> {
  Source(S),
  Parsed(T),
  Gone,
}

impl<S, T: Clone> Parsed<S, T> {
  /// A copy of the parsed value, parsing the source with `parse` the first time.
  fn get<E>(
    &mut self,
    parse: impl FnOnce(S) -> Result<T, E>,
    gone: impl FnOnce() -> E,
  ) -> Result<T, E> {
    if let Self::Source(_) = self {
      let Self::Source(source) = replace(self, Self::Gone) else {
        return Err(gone());
      };

      *self = Self::Parsed(parse(source)?);
    }

    match self {
      Self::Parsed(parsed) => Ok(parsed.clone()),
      _ => Err(gone()),
    }
  }
}

/// A raster or SVG document: one tree, or an animation's scenes.
pub struct ImageDocument<S>(Kind<S>);

enum Kind<S> {
  Single {
    output: Output,
    tree: Parsed<S, (Node, Arc<StyleSheet>)>,
    options: RenderOptions,
  },
  Animation {
    scenes: Parsed<Vec<(S, u32)>, (Vec<(Node, u32)>, Arc<StyleSheet>)>,
    options: RenderAnimationOptions<IgnoredAny>,
  },
}

impl<S> ImageDocument<S> {
  /// `source` rendered as `output` under `options`.
  pub fn single(source: S, options: RenderOptions, output: Output) -> Self {
    Self(Kind::Single {
      output,
      tree: Parsed::Source(source),
      options,
    })
  }

  /// An animation of `scenes` under `options`.
  pub fn animation(scenes: Vec<(S, u32)>, options: RenderAnimationOptions<IgnoredAny>) -> Self {
    Self(Kind::Animation {
      scenes: Parsed::Source(scenes),
      options,
    })
  }

  /// The images the render provides, taken from its options.
  pub fn take_images(&mut self) -> Vec<ImageSource> {
    match &mut self.0 {
      Kind::Single { options, .. } => options.images.take(),
      Kind::Animation { options, .. } => options.images.take(),
    }
    .unwrap_or_default()
  }

  /// The tree and stylesheet, or the scenes and stylesheet, parsed the first time.
  fn parsed<C: Context<Source = S>>(&mut self, context: &C) -> Result<Tree, C::Error> {
    let gone = || {
      C::error(
        ErrorCode::Internal,
        "this job already used its source".to_owned(),
      )
    };

    match &mut self.0 {
      Kind::Single { tree, options, .. } => {
        let css = options.css.take();

        tree
          .get(
            |source| {
              let (node, document) = context.parse(source)?;
              let sheet =
                stylesheet(context.cache(), append_css(css, document)).map_err(C::fail)?;

              Ok((node, sheet))
            },
            gone,
          )
          .map(|(node, sheet)| Tree::Single(node, sheet))
      }
      Kind::Animation { scenes, options } => {
        let css = options.css.take();

        scenes
          .get(
            |sources| {
              let Scenes { nodes, css } =
                Scenes::read(sources, css, |source, _: &()| context.parse(source))?;
              let sheet = stylesheet(context.cache(), css).map_err(C::fail)?;

              Ok((nodes, sheet))
            },
            gone,
          )
          .map(|(nodes, sheet)| Tree::Scenes(nodes, sheet))
      }
    }
  }

  /// The families and grapheme images of `inputs` set on the options.
  fn apply(&mut self, inputs: &Inputs<'_>) {
    match &mut self.0 {
      Kind::Single { options, .. } => {
        options.font_families.clone_from(&inputs.font_families);
        options.grapheme_images = Some(inputs.grapheme_images.clone());
      }
      Kind::Animation { options, .. } => {
        options.font_families.clone_from(&inputs.font_families);
        options.grapheme_images = Some(inputs.grapheme_images.clone());
      }
    }
  }
}

/// A parsed document.
enum Tree {
  Single(Node, Arc<StyleSheet>),
  Scenes(Vec<(Node, u32)>, Arc<StyleSheet>),
}

impl<C: Context> Document<C> for ImageDocument<C::Source> {
  type Output = Rendered;

  fn read(&mut self, context: &C, inputs: Inputs<'_>) -> Result<RenderNeeds, C::Error> {
    let tree = self.parsed(context)?;

    self.apply(&inputs);

    let images = decode_images(
      context.cache(),
      inputs.images.iter().filter(|image| image.is_svg()),
    );

    match (tree, &mut self.0) {
      (Tree::Single(node, stylesheet), Kind::Single { options, .. }) => {
        let draw = Draw {
          fonts: &inputs.fonts,
          cache: context.cache(),
          stylesheet,
          images,
        };

        Ok(needs(options.raster(node, draw).map_err(C::fail)?))
      }
      (Tree::Scenes(nodes, stylesheet), Kind::Animation { options, .. }) => {
        let draw = Draw {
          fonts: &inputs.fonts,
          cache: context.cache(),
          stylesheet,
          images,
        };

        Ok(
          options
            .frames(nodes, draw)
            .map_err(C::fail)?
            .into_iter()
            .map(|(options, _)| needs(options))
            .collect(),
        )
      }
      _ => Err(C::error(
        ErrorCode::Internal,
        "a document parsed as another kind".to_owned(),
      )),
    }
  }

  fn render(&mut self, context: &C, inputs: Inputs<'_>) -> Result<Rendered, C::Error> {
    let tree = self.parsed(context)?;

    self.apply(&inputs);

    let draw = Draw {
      fonts: &inputs.fonts,
      cache: context.cache(),
      stylesheet: match &tree {
        Tree::Single(_, sheet) | Tree::Scenes(_, sheet) => Arc::clone(sheet),
      },
      images: decode_images(context.cache(), inputs.images),
    };

    match (tree, &mut self.0) {
      (
        Tree::Single(node, _),
        Kind::Single {
          output, options, ..
        },
      ) => match output {
        Output::Image => {
          let format = options
            .format
            .unwrap_or_default()
            .raster(options.quality, options.lossless);
          let image = render(options.raster(node, draw).map_err(C::fail)?).map_err(C::fail)?;
          let Some(format) = format else {
            return Ok(Rendered::Bytes(image.into_raw()));
          };
          let mut buffer = Vec::new();

          write_image(&image, &mut buffer, format).map_err(C::fail)?;

          Ok(Rendered::Bytes(buffer))
        }
        Output::DataUrl => {
          let Some(format) = options.format.unwrap_or_default().raster(None, None) else {
            return Err(C::error(
              ErrorCode::InvalidInput,
              "Raw format is not supported for data URL".to_owned(),
            ));
          };
          let image = render(options.raster(node, draw).map_err(C::fail)?).map_err(C::fail)?;
          let mut buffer = Vec::new();

          write_image(&image, &mut buffer, format).map_err(C::fail)?;

          Ok(Rendered::Text(to_data_url(format.content_type(), &buffer)))
        }
        Output::Svg => Ok(Rendered::Text(
          takumi_svg::render(options.svg(node, draw).map_err(C::fail)?).map_err(C::fail)?,
        )),
        Output::Measure => Ok(Rendered::Measured(
          measure(options.raster(node, draw).map_err(C::fail)?).map_err(C::fail)?,
        )),
      },
      (Tree::Scenes(nodes, _), Kind::Animation { options, .. }) => {
        let format = options
          .format
          .unwrap_or_default()
          .raster(options.quality, options.lossless);
        let scenes = options
          .frames(nodes, draw)
          .map_err(C::fail)?
          .into_iter()
          .map(|(options, duration_ms)| {
            SequentialScene::builder()
              .duration_ms(duration_ms)
              .options(options)
              .build()
          })
          .collect::<Vec<_>>();
        let mut buffer = Vec::new();

        write_animation(&scenes, options.fps, format, &mut buffer).map_err(C::fail)?;

        Ok(Rendered::Bytes(buffer))
      }
      _ => Err(C::error(
        ErrorCode::Internal,
        "a document parsed as another kind".to_owned(),
      )),
    }
  }
}
