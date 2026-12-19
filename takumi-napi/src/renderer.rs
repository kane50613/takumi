use std::sync::Arc;

use napi::bindgen_prelude::*;
use napi_derive::napi;
use takumi_bindings_common::{
  FontStore,
  image_document::{ImageDocument, Output},
  pdf::{PdfDocument, PdfOutput, PdfRenderOptions},
  renderer::{CacheStats, RendererOptions},
  source_cache::SourceCache,
};
use takumi_core::{Cache, diagnostics, resources::cache::CacheKind};

use takumi_bindings_common::error_code::ErrorCode;

use crate::{
  JsBytes, NodeSource, RegisteredFamily,
  animation::read_animation,
  deserialize_with_tracing,
  job::{JobDocument, RenderJob, StepTask},
  load_font_task::LoadFontTask,
  map_error, read_font, read_options, tagged, throwing,
};

/// Represents a single run of text in a measured node.
#[napi(object)]
pub struct MeasuredTextRun {
  /// The text content of the run.
  pub text: String,
  /// The inline x-coordinate of the run.
  pub x: f64,
  /// The inline y-coordinate of the run.
  pub y: f64,
  /// The width of the run.
  pub width: f64,
  /// The height of the run.
  pub height: f64,
}

impl From<takumi_raster::MeasuredTextRun> for MeasuredTextRun {
  fn from(run: takumi_raster::MeasuredTextRun) -> Self {
    Self {
      text: run.text,
      x: run.x as f64,
      y: run.y as f64,
      width: run.width as f64,
      height: run.height as f64,
    }
  }
}

/// Represents a node that has been measured, including its layout information.
#[napi(object)]
pub struct MeasuredNode {
  /// The measured width of the node.
  pub width: f64,
  /// The measured height of the node.
  pub height: f64,
  /// The transformation matrix of the node.
  #[napi(ts_type = "[number, number, number, number, number, number]")]
  pub transform: Vec<f64>,
  /// The children of the node.
  pub children: Vec<MeasuredNode>,
  /// The text runs within the node.
  pub runs: Vec<MeasuredTextRun>,
}

impl From<takumi_raster::MeasuredNode> for MeasuredNode {
  fn from(node: takumi_raster::MeasuredNode) -> Self {
    Self {
      width: node.width as f64,
      height: node.height as f64,
      transform: node.transform.iter().map(|&x| x as f64).collect(),
      children: node.children.into_iter().map(Into::into).collect(),
      runs: node.runs.into_iter().map(Into::into).collect(),
    }
  }
}

/// The main renderer for Takumi image rendering engine (Node.js version).
#[napi]
pub struct Renderer {
  pub(crate) state: Arc<RendererState>,
}

pub(crate) struct RendererState {
  pub(crate) fonts: FontStore,
  pub(crate) cache: Cache,
  pub(crate) sources: SourceCache,
  /// The HTML of a PDF's bands, parsed apart from its main source so each stays cached.
  pub(crate) bands: SourceCache,
}

/// Represents a single scene in a sequential animation timeline.
#[napi(object)]
pub struct AnimationScene<'ctx> {
  /// The node tree to render for this scene, the `{ json }` text of one, or HTML markup.
  #[napi(ts_type = "unknown")]
  pub node: Either<String, Object<'ctx>>,
  /// The duration of this scene in milliseconds.
  pub duration: f64,
}

#[napi]
impl Renderer {
  /// Creates a new Renderer instance.
  #[napi(
    constructor,
    ts_args_type = "options?: RendererOptions | undefined | null"
  )]
  pub fn new(env: Env, options: Option<Object>) -> Result<Self> {
    crate::pool::register_cleanup(&env);

    let built = (|| {
      let options: RendererOptions = read_options(options)?;
      let cache = options.cache();

      Ok(Self {
        state: Arc::new(RendererState {
          fonts: FontStore::new(cache.clone()).map_err(map_error)?,
          cache,
          sources: SourceCache::default(),
          bands: SourceCache::default(),
        }),
      })
    })();

    throwing(&env, built)
  }

  /// Register font into the renderer, under `key` when its loader gives one, returning the
  /// families produced. It is never evicted.
  #[napi(
    js_name = "registerFont",
    ts_args_type = "fonts: Font, key?: string | null, signal?: AbortSignal",
    ts_return_type = "Promise<RegisteredFamily[]>"
  )]
  pub fn register_font(
    &self,
    env: Env,
    font: Object,
    key: Option<String>,
    signal: Option<AbortSignal>,
  ) -> Result<AsyncTask<LoadFontTask>> {
    let resource = throwing(&env, read_font(env, font, &self.state.fonts.current()))?;

    Ok(AsyncTask::with_optional_signal(
      LoadFontTask {
        state: Arc::clone(&self.state),
        resource: Some(resource),
        key,
      },
      signal,
    ))
  }

  /// The families a registration under `key` added, while the renderer holds its file. With `pin`
  /// it keeps the file from eviction for good.
  #[napi(js_name = "cachedFonts")]
  pub fn cached_fonts(&self, key: String, pin: bool) -> Option<Vec<RegisteredFamily>> {
    let registered = self.state.fonts.cached(&key, pin, None);

    registered.map(|registered| registered.into_iter().map(Into::into).collect())
  }

  /// What the renderer's caches hold and how their lookups went since it was created.
  #[napi(js_name = "cacheStats", ts_return_type = "CacheStats")]
  pub fn cache_stats<'env>(&self, env: &'env Env) -> Result<Unknown<'env>> {
    env.to_js_value(&CacheStats::new(&self.state.cache))
  }

  /// Drops what the cache holds of `kind`, or everything but font files.
  #[napi(js_name = "clearCache", ts_args_type = "kind?: CacheKind")]
  pub fn clear_cache(&self, env: &Env, kind: Option<String>) -> Result<()> {
    let kind = kind
      .map(|name| {
        CacheKind::from_name(&name).ok_or_else(|| {
          tagged(
            ErrorCode::InvalidInput,
            format!("no cache kind is named {name:?}"),
          )
        })
      })
      .transpose();
    let kind = throwing(env, kind)?;

    self.state.cache.clear(kind);

    Ok(())
  }

  /// Removes every face registered under `family`, each `unicodeRange` subset alike, returning
  /// whether it had any.
  #[napi(js_name = "unregisterFont")]
  pub fn unregister_font(&self, family: String) -> bool {
    self.state.fonts.unregister_family(&family)
  }

  /// Removes every registered font, leaving the bundled fallback font.
  #[napi(js_name = "clearFonts")]
  pub fn clear_fonts(&self, env: &Env) -> Result<()> {
    throwing(env, self.state.fonts.reset().map_err(map_error))
  }

  /// Starts a job that renders a node tree, or HTML, as `output` once it has every resource.
  #[napi(
    ts_args_type = "source: unknown, options: RenderOptions | SvgRenderOptions | undefined, plan: object, output: \"image\" | \"svg\" | \"measure\""
  )]
  pub fn begin(
    &self,
    env: &Env,
    source: Either<String, Object>,
    options: Option<Object>,
    plan: Object,
    output: String,
  ) -> Result<RenderJob> {
    throwing(
      env,
      (|| {
        let output = Output::from_name(&output).ok_or_else(|| {
          tagged(
            ErrorCode::InvalidInput,
            format!("no job output is named {output:?}"),
          )
        })?;
        let document =
          ImageDocument::single(NodeSource::from_js(source)?, read_options(options)?, output);

        Ok(RenderJob::begin(
          Arc::clone(&self.state),
          JobDocument::Image(Box::new(document)),
          deserialize_with_tracing(plan)?,
        ))
      })(),
    )
  }

  /// Starts a job that renders a sequential scene animation once it has every resource.
  #[napi(
    js_name = "beginAnimation",
    ts_args_type = "options: RenderAnimationOptions, plan: object"
  )]
  pub fn begin_animation(&self, env: &Env, options: Object, plan: Object) -> Result<RenderJob> {
    throwing(
      env,
      (|| {
        let (sources, options) = read_animation(options)?;

        Ok(RenderJob::begin(
          Arc::clone(&self.state),
          JobDocument::Image(Box::new(ImageDocument::animation(sources, options))),
          deserialize_with_tracing(plan)?,
        ))
      })(),
    )
  }

  /// Starts a job that renders a node tree, or HTML, to PDF bytes, or measures it, once it has
  /// every resource.
  #[napi(
    js_name = "beginPdf",
    ts_args_type = "source: unknown, options: object | undefined, plan: object, output: \"pdf\" | \"measure\""
  )]
  pub fn begin_pdf(
    &self,
    env: &Env,
    source: Either<String, Object>,
    options: Option<Object>,
    plan: Object,
    output: String,
  ) -> Result<RenderJob> {
    throwing(
      env,
      (|| {
        let output = PdfOutput::from_name(&output).ok_or_else(|| {
          tagged(
            ErrorCode::InvalidInput,
            format!("no job output is named {output:?}"),
          )
        })?;
        // A band given as a tree parses as the options do, so its warnings wait for the first read.
        let (options, warnings) =
          diagnostics::collect(|| read_options::<PdfRenderOptions>(options));
        let document = PdfDocument::new(NodeSource::from_js(source)?, options?, warnings, output);

        Ok(RenderJob::begin(
          Arc::clone(&self.state),
          JobDocument::Pdf(Box::new(document)),
          deserialize_with_tracing(plan)?,
        ))
      })(),
    )
  }

  /// Hands `job` the resources `answer` describes, whose bytes `blobs` holds, then advances it
  /// until it needs more or renders.
  #[napi(
    ts_args_type = "job: RenderJob, answer: object, blobs: Uint8Array[], signal?: AbortSignal",
    ts_return_type = "Promise<{ needs: { images?: string[]; fontFiles?: string[]; fonts?: number[]; fallbacks?: { type: \"emoji\" | \"text\"; grapheme: string }[] } } | { output: unknown; warnings: NativeWarning[] } | { error: unknown; warnings: NativeWarning[] }>"
  )]
  pub fn step(
    &self,
    env: Env,
    job: &RenderJob,
    answer: Object,
    blobs: Vec<Object>,
    signal: Option<AbortSignal>,
  ) -> Result<AsyncTask<StepTask>> {
    let task = throwing(
      &env,
      (|| {
        let blobs = blobs
          .into_iter()
          .map(|blob| JsBytes::from_object(env, blob))
          .collect::<Result<Vec<_>>>()?;

        StepTask::new(job, deserialize_with_tracing(answer)?, blobs)
      })(),
    )?;

    Ok(AsyncTask::with_optional_signal(task, signal))
  }

  /// Ends `job`, releasing the font files it leased.
  #[napi(js_name = "closeJob")]
  pub fn close_job(&self, job: &RenderJob) {
    job.close();
  }
}

impl Renderer {}
