use std::sync::Arc;

use napi::bindgen_prelude::*;
use napi_derive::napi;
use takumi_bindings_common::{
  FontStore,
  input::{ListedFont, ListedFonts},
  registrations::Retention,
  renderer::{CacheStats, RendererOptions},
  source_cache::SourceCache,
};
use takumi_core::{Cache, diagnostics::Warnings};

use crate::{
  JsBytes, NodeSource, deserialize_with_tracing,
  load_font_file_task::LoadFontFileTask,
  load_font_task::LoadFontTask,
  map_error,
  measure_task::MeasureTask,
  needs_task::{AnimationNeedsTask, NeedsTask},
  pdf_task::{PdfJob, PdfLayoutTask, PdfMeasureTask, PdfNeedsTask, PdfRenderTask},
  read_font, read_options,
  render_animation_task::{AnimationInput, RenderAnimationTask},
  render_job::RenderJob,
  render_task::RenderTask,
  svg_render_task::SvgRenderTask,
  warning::Reported,
};

/// The PDF with its layout.
#[napi(object, object_from_js = false)]
pub struct PdfOutput {
  /// PDF bytes.
  #[napi(ts_type = "Uint8Array<ArrayBuffer>")]
  pub data: Uint8Array,
  /// Pages in the file.
  pub page_count: u32,
  /// Named fragments on the pages in the file.
  #[napi(ts_type = "PdfRect[]")]
  pub rects: Unknown<'static>,
}

/// A PDF document's laid-out size in CSS px.
#[napi(object)]
pub struct PdfMeasuredSize {
  /// The width.
  pub width: f64,
  /// The height.
  pub height: f64,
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
  /// The HTML of a PDF's bands, kept apart so it does not push the main tree out.
  pub(crate) bands: SourceCache,
}

impl RendererState {
  /// A render's `fonts` list read against the fonts this renderer holds.
  pub(crate) fn listed(
    &self,
    families: &mut Option<Vec<String>>,
    listed: Option<Vec<ListedFont>>,
  ) -> Option<ListedFonts> {
    let listed = self.fonts.read_listed(listed?);

    if families.is_none() {
      families.clone_from(&listed.families);
    }

    Some(listed)
  }
}

/// Represents a single scene in a sequential animation timeline.
#[napi(object)]
pub struct AnimationScene<'ctx> {
  /// The node tree to render for this scene, the `{ json }` text of one, or HTML markup.
  #[napi(ts_type = "Node | string | { json: string }")]
  pub node: Either<String, Object<'ctx>>,
  /// The duration of this scene in milliseconds.
  pub duration_ms: f64,
}

#[napi]
impl Renderer {
  /// Creates a new Renderer instance.
  #[napi(
    catch_unwind,
    constructor,
    ts_args_type = "options?: RendererOptions | undefined | null"
  )]
  pub fn new(env: Env, options: Option<Object>) -> Result<Self> {
    crate::pool::register_cleanup(&env);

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
  }

  /// Register font into the renderer, under `key` when its loader gives one, returning the
  /// families produced. It is never evicted.
  #[napi(
    catch_unwind,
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
  ) -> Result<AsyncTask<Reported<LoadFontTask>>> {
    self.load_font(env, font, key, Retention::Pinned, None, signal)
  }

  /// Registers a font a render's `fonts` list loaded under `key`, its file leased to `lease` and
  /// evicted once no lease holds it and the cache needs the room.
  #[napi(
    catch_unwind,
    js_name = "cacheFont",
    ts_args_type = "fonts: Font, key: string, lease?: number | null, signal?: AbortSignal",
    ts_return_type = "Promise<RegisteredFamily[]>"
  )]
  pub fn cache_font(
    &self,
    env: Env,
    font: Object,
    key: String,
    lease: Option<u32>,
    signal: Option<AbortSignal>,
  ) -> Result<AsyncTask<Reported<LoadFontTask>>> {
    self.load_font(env, font, Some(key), Retention::Evictable, lease, signal)
  }

  /// The key of a font's bytes in this process, by which it is found again in another buffer.
  #[napi(catch_unwind, js_name = "hashFont")]
  pub fn hash_font(&self, data: &[u8]) -> String {
    takumi_bindings_common::hash_font(data)
  }

  /// The families a registration under `key` added, while the renderer holds its file. Leases the
  /// file to `lease`, or with `pin` keeps it from eviction for good.
  #[napi(
    catch_unwind,
    js_name = "cachedFonts",
    ts_return_type = "RegisteredFamily[] | null"
  )]
  pub fn cached_fonts(
    &self,
    env: Env,
    key: String,
    pin: bool,
    lease: Option<u32>,
  ) -> Result<Option<Unknown<'static>>> {
    let registered = self.state.fonts.cached(&key, pin, lease);

    registered
      .map(|families| env.to_js_value(&families))
      .transpose()
  }

  /// Loads the `@font-face` file `url` names, as `needs` reported it, leased to `lease` and evicted
  /// once no lease holds it and the cache needs the room.
  #[napi(
    catch_unwind,
    js_name = "cacheFontFile",
    ts_args_type = "url: string, data: Uint8Array | ArrayBuffer, lease?: number | null, signal?: AbortSignal",
    ts_return_type = "Promise<void>"
  )]
  pub fn cache_font_file(
    &self,
    env: Env,
    url: String,
    data: Object,
    lease: Option<u32>,
    signal: Option<AbortSignal>,
  ) -> Result<AsyncTask<Reported<LoadFontFileTask>>> {
    Reported::start(env, None, signal, |_| {
      Ok(LoadFontFileTask {
        state: Arc::clone(&self.state),
        url,
        buffer: JsBytes::from_object(env, data)?,
        lease,
      })
    })
  }

  /// Whether the renderer still holds the `@font-face` file `url`, leasing it to `lease` when it
  /// does.
  #[napi(catch_unwind, js_name = "cachedFontFile")]
  pub fn cached_font_file(&self, url: String, lease: u32) -> bool {
    self.state.fonts.cached_font_file(&url, lease)
  }

  /// Advances the pending font lookups of this read.
  #[napi(catch_unwind, js_name = "nextFontFiles")]
  pub fn next_font_files(&self, lease: u32, failed: Vec<String>) -> Vec<String> {
    self.state.fonts.next_font_files(lease, failed)
  }

  /// Opens a set of leases that keeps the font files a render uses from eviction until
  /// `releaseFonts`.
  #[napi(catch_unwind, js_name = "leaseFonts")]
  pub fn lease_fonts(&self) -> u32 {
    self.state.fonts.lease_fonts()
  }

  /// Releases the leases of the set `lease` names, evicting what no longer fits.
  #[napi(catch_unwind, js_name = "releaseFonts")]
  pub fn release_fonts(&self, lease: u32) {
    self.state.fonts.release_fonts(lease);
  }

  /// Forgets the fonts registered under `keys` whose files no render leases, as a font with
  /// `cache: "none"` asks once its render settles, returning those keys and the ones nothing is
  /// registered under.
  #[napi(catch_unwind, js_name = "dropFonts")]
  pub fn drop_fonts(&self, keys: Vec<String>) -> Vec<String> {
    self.state.fonts.drop_fonts(&keys)
  }

  fn load_font(
    &self,
    env: Env,
    font: Object,
    key: Option<String>,
    retention: Retention,
    lease: Option<u32>,
    signal: Option<AbortSignal>,
  ) -> Result<AsyncTask<Reported<LoadFontTask>>> {
    Reported::start(env, None, signal, |_| {
      Ok(LoadFontTask {
        state: Arc::clone(&self.state),
        resource: Some(read_font(env, font, &self.state.fonts.current())?),
        key,
        retention,
        lease,
      })
    })
  }

  /// What the renderer's caches hold and how their lookups went since it was created.
  #[napi(catch_unwind, js_name = "cacheStats", ts_return_type = "CacheStats")]
  pub fn cache_stats<'env>(&self, env: &'env Env) -> Result<Unknown<'env>> {
    env.to_js_value(&CacheStats::new(&self.state.cache))
  }

  /// Removes every face registered under `family`, each `unicodeRange` subset alike, returning
  /// whether it had any.
  #[napi(catch_unwind, js_name = "unregisterFont")]
  pub fn unregister_font(&self, family: String) -> bool {
    self.state.fonts.unregister_family(&family)
  }

  /// Removes every registered font, leaving the bundled fallback font.
  #[napi(catch_unwind, js_name = "clearFonts")]
  pub fn clear_fonts(&self) -> Result<()> {
    self.state.fonts.reset().map_err(map_error)
  }

  /// Renders a node tree, or HTML, into an image buffer asynchronously.
  #[napi(
    catch_unwind,
    ts_args_type = "source: Node | string | { json: string }, options?: RenderOptions, signal?: AbortSignal",
    ts_return_type = "Promise<Buffer<ArrayBuffer>>"
  )]
  pub fn render(
    &self,
    env: Env,
    source: Either<String, Object>,
    options: Option<Object>,
    signal: Option<AbortSignal>,
  ) -> Result<AsyncTask<Reported<RenderTask>>> {
    Reported::start(env, options, signal, |warnings| {
      Ok(RenderTask(self.job(source, options, warnings)?))
    })
  }

  /// Renders a node tree, or HTML, into an SVG document string asynchronously.
  #[napi(
    catch_unwind,
    ts_args_type = "source: Node | string | { json: string }, options?: SvgRenderOptions, signal?: AbortSignal",
    ts_return_type = "Promise<string>"
  )]
  pub fn render_svg(
    &self,
    env: Env,
    source: Either<String, Object>,
    options: Option<Object>,
    signal: Option<AbortSignal>,
  ) -> Result<AsyncTask<Reported<SvgRenderTask>>> {
    Reported::start(env, options, signal, |warnings| {
      Ok(SvgRenderTask(self.job(source, options, warnings)?))
    })
  }

  /// Measures a node tree, or HTML, and returns layout information asynchronously.
  #[napi(
    catch_unwind,
    ts_args_type = "source: Node | string | { json: string }, options?: RenderOptions, signal?: AbortSignal",
    ts_return_type = "Promise<MeasuredNode>"
  )]
  pub fn measure(
    &self,
    env: Env,
    source: Either<String, Object>,
    options: Option<Object>,
    signal: Option<AbortSignal>,
  ) -> Result<AsyncTask<Reported<MeasureTask>>> {
    Reported::start(env, options, signal, |warnings| {
      Ok(MeasureTask(self.job(source, options, warnings)?))
    })
  }

  /// Reads what a node tree, or HTML, needs fetched before it renders, asynchronously.
  #[napi(
    catch_unwind,
    ts_args_type = "source: Node | string | { json: string }, options?: RenderOptions, fonts?: ListedFont[], signal?: AbortSignal",
    ts_return_type = "Promise<RenderNeeds>"
  )]
  pub fn needs(
    &self,
    env: Env,
    source: Either<String, Object>,
    options: Option<Object>,
    fonts: Option<Object>,
    signal: Option<AbortSignal>,
  ) -> Result<AsyncTask<Reported<NeedsTask>>> {
    Reported::start(env, options, signal, |warnings| {
      Ok(NeedsTask::new(
        NodeSource::from_js(source, warnings)?,
        read_options(options)?,
        fonts.map(deserialize_with_tracing).transpose()?,
        Arc::clone(&self.state),
        warnings,
      ))
    })
  }

  /// Reads what every scene of an animation needs fetched before it renders, asynchronously.
  #[napi(
    catch_unwind,
    js_name = "animationNeeds",
    ts_args_type = "options: RenderAnimationOptions, fonts?: ListedFont[], signal?: AbortSignal",
    ts_return_type = "Promise<RenderNeeds>"
  )]
  pub fn animation_needs(
    &self,
    env: Env,
    options: Object,
    fonts: Option<Object>,
    signal: Option<AbortSignal>,
  ) -> Result<AsyncTask<Reported<AnimationNeedsTask>>> {
    Reported::start(env, Some(options), signal, |warnings| {
      AnimationNeedsTask::read(
        warnings,
        options,
        fonts.map(deserialize_with_tracing).transpose()?,
        Arc::clone(&self.state),
      )
    })
  }

  /// Renders a sequential scene animation into a buffer asynchronously.
  #[napi(
    catch_unwind,
    ts_args_type = "options: RenderAnimationOptions, signal?: AbortSignal",
    ts_return_type = "Promise<Buffer<ArrayBuffer>>"
  )]
  pub fn render_animation(
    &self,
    env: Env,
    options: Object,
    signal: Option<AbortSignal>,
  ) -> Result<AsyncTask<Reported<RenderAnimationTask>>> {
    Reported::start(env, Some(options), signal, |warnings| {
      Ok(RenderAnimationTask(AnimationInput::read(
        warnings,
        options,
        |_| {},
        Arc::clone(&self.state),
      )?))
    })
  }

  /// Renders a document to PDF bytes, for `takumi-pdf`.
  #[napi(
    catch_unwind,
    js_name = "renderPdf",
    ts_args_type = "source: Node | string | { json: string }, options?: PdfOptions, signal?: AbortSignal",
    ts_return_type = "Promise<Uint8Array<ArrayBuffer>>"
  )]
  pub fn render_pdf(
    &self,
    env: Env,
    source: Either<String, Object>,
    options: Option<Object>,
    signal: Option<AbortSignal>,
  ) -> Result<AsyncTask<Reported<PdfRenderTask>>> {
    Reported::start(env, options, signal, |warnings| {
      Ok(PdfRenderTask(self.pdf_job(source, options, warnings)?))
    })
  }

  /// Renders a document and reports its layout, for `takumi-pdf`.
  #[napi(
    catch_unwind,
    js_name = "renderPdfWithLayout",
    ts_args_type = "source: Node | string | { json: string }, options?: PdfOptions, signal?: AbortSignal",
    ts_return_type = "Promise<PdfOutput>"
  )]
  pub fn render_pdf_with_layout(
    &self,
    env: Env,
    source: Either<String, Object>,
    options: Option<Object>,
    signal: Option<AbortSignal>,
  ) -> Result<AsyncTask<Reported<PdfLayoutTask>>> {
    Reported::start(env, options, signal, |warnings| {
      Ok(PdfLayoutTask(self.pdf_job(source, options, warnings)?))
    })
  }

  /// Lays out a document's main tree as a PDF does and returns its size, for `takumi-pdf`.
  #[napi(
    catch_unwind,
    js_name = "measurePdf",
    ts_args_type = "source: Node | string | { json: string }, options?: PdfOptions, signal?: AbortSignal",
    ts_return_type = "Promise<PdfMeasuredSize>"
  )]
  pub fn measure_pdf(
    &self,
    env: Env,
    source: Either<String, Object>,
    options: Option<Object>,
    signal: Option<AbortSignal>,
  ) -> Result<AsyncTask<Reported<PdfMeasureTask>>> {
    Reported::start(env, options, signal, |warnings| {
      Ok(PdfMeasureTask(self.pdf_job(source, options, warnings)?))
    })
  }

  /// Reads what a PDF document and its bands need fetched, for `takumi-pdf`.
  #[napi(
    catch_unwind,
    js_name = "pdfNeeds",
    ts_args_type = "source: Node | string | { json: string }, options?: PdfOptions, fonts?: ListedFont[], signal?: AbortSignal",
    ts_return_type = "Promise<RenderNeeds>"
  )]
  pub fn pdf_needs(
    &self,
    env: Env,
    source: Either<String, Object>,
    options: Option<Object>,
    fonts: Option<Object>,
    signal: Option<AbortSignal>,
  ) -> Result<AsyncTask<Reported<PdfNeedsTask>>> {
    Reported::start(env, options, signal, |warnings| {
      Ok(PdfNeedsTask::new(
        NodeSource::from_js(source, warnings)?,
        read_options(options)?,
        fonts.map(deserialize_with_tracing).transpose()?,
        Arc::clone(&self.state),
        warnings,
      ))
    })
  }
}

impl Renderer {
  /// A render of `source` under `options`.
  fn pdf_job(
    &self,
    source: Either<String, Object>,
    options: Option<Object>,
    warnings: &Warnings,
  ) -> Result<PdfJob> {
    Ok(PdfJob::new(
      NodeSource::from_js(source, warnings)?,
      read_options(options)?,
      Arc::clone(&self.state),
      warnings,
    ))
  }

  fn job(
    &self,
    source: Either<String, Object>,
    options: Option<Object>,
    warnings: &Warnings,
  ) -> Result<RenderJob> {
    Ok(RenderJob::new(
      NodeSource::from_js(source, warnings)?,
      read_options(options)?,
      Arc::clone(&self.state),
      warnings,
    ))
  }
}
