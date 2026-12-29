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
use takumi_core::{Cache, diagnostics::Warnings, layout::needs::Fallback as NeedsFallback};

use crate::{
  JsBytes, NodeSource, RegisteredFamily, deserialize_with_tracing,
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

/// The images a node tree looks up by URL and the listed fonts the render loads.
#[napi(object)]
pub struct RenderNeeds {
  /// The image URLs the tree looks up, except `data:` URIs and inline SVG, sorted.
  pub images: Vec<String>,
  /// The ids of the listed fonts the render loads, sorted.
  pub fonts: Vec<u32>,
  /// The `@font-face` file URLs the render loads, sorted.
  pub font_files: Vec<String>,
  /// The URLs of the loaded `@font-face` files the render draws with, sorted.
  pub loaded_font_files: Vec<String>,
  /// The characters no font in their fallback chain draws, each once in document order.
  pub missing_characters: Vec<String>,
  /// The graphemes holding a missing character, each once in document order.
  pub fallbacks: Vec<Fallback>,
  /// The families `font-family` or `fontFamilies` names that no font provides, each once.
  pub unresolved_families: Vec<String>,
  /// The declarations and at-rules the style parser dropped, each once.
  pub ignored_declarations: Vec<IgnoredDeclaration>,
}

/// A grapheme no font draws, by the presentation font fallback gives it.
#[napi(object)]
pub struct Fallback {
  /// The presentation.
  #[napi(js_name = "type", ts_type = "\"emoji\" | \"text\"")]
  pub presentation: String,
  /// The grapheme.
  pub grapheme: String,
}

impl From<NeedsFallback> for Fallback {
  fn from(fallback: NeedsFallback) -> Self {
    let (presentation, grapheme) = match fallback {
      NeedsFallback::Emoji { grapheme } => ("emoji", grapheme),
      NeedsFallback::Text { grapheme } => ("text", grapheme),
    };

    Self {
      presentation: presentation.to_owned(),
      grapheme,
    }
  }
}

/// A declaration or at-rule the style parser dropped.
#[napi(object)]
pub struct IgnoredDeclaration {
  /// The property as written, or the at-rule's name with its `@`.
  pub property: String,
  /// The value as written, or the at-rule's prelude.
  pub value: String,
  /// Why it was dropped.
  #[napi(ts_type = "\"unknown-property\" | \"invalid-value\" | \"unknown-at-rule\"")]
  pub reason: String,
  /// Where it was written.
  #[napi(ts_type = "\"style-attribute\" | \"style-sheet\" | \"style-object\"")]
  pub origin: String,
}

impl From<takumi_core::style::IgnoredDeclaration> for IgnoredDeclaration {
  fn from(declaration: takumi_core::style::IgnoredDeclaration) -> Self {
    Self {
      reason: declaration.reason.as_str().to_owned(),
      origin: declaration.origin.as_str().to_owned(),
      property: declaration.property,
      value: declaration.value,
    }
  }
}

impl RenderNeeds {
  /// What `needs` reports, with the ids of the `listed` fonts the render loads.
  pub(crate) fn new(needs: takumi_raster::RenderNeeds, listed: Option<&ListedFonts>) -> Self {
    Self {
      fonts: listed.map_or_else(Vec::new, |listed| {
        listed
          .to_load(&needs.faces)
          .into_iter()
          .map(|id| id as u32)
          .collect()
      }),
      images: needs.images.into_iter().collect(),
      font_files: needs.font_files.into_iter().collect(),
      loaded_font_files: needs.loaded_font_files.into_iter().collect(),
      missing_characters: needs
        .missing_characters
        .into_iter()
        .map(String::from)
        .collect(),
      fallbacks: needs.fallbacks.into_iter().map(Into::into).collect(),
      unresolved_families: needs.unresolved_families,
      ignored_declarations: needs
        .ignored_declarations
        .into_iter()
        .map(Into::into)
        .collect(),
    }
  }
}

/// One named fragment on an output page, in points.
#[napi(object, object_from_js = false)]
pub struct PdfRect {
  /// The element id.
  pub id: String,
  /// One-based output page.
  pub page: u32,
  /// Left edge.
  pub x: f64,
  /// Top edge.
  pub y: f64,
  /// Horizontal extent.
  pub width: f64,
  /// Vertical extent.
  pub height: f64,
}

/// The PDF with its layout.
#[napi(object, object_from_js = false)]
pub struct PdfOutput {
  /// PDF bytes.
  #[napi(ts_type = "Uint8Array<ArrayBuffer>")]
  pub data: Uint8Array,
  /// Pages in the file.
  pub page_count: u32,
  /// Named fragments on the pages in the file.
  pub rects: Vec<PdfRect>,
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
    self.load_font(env, font, key, Retention::Pinned, None, signal)
  }

  /// Registers a font a render's `fonts` list loaded under `key`, its file leased to `lease` and
  /// evicted once no lease holds it and the cache needs the room.
  #[napi(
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
  ) -> Result<AsyncTask<LoadFontTask>> {
    self.load_font(env, font, Some(key), Retention::Evictable, lease, signal)
  }

  /// A hash of a font's bytes, by which its key finds it again in another buffer.
  #[napi(js_name = "hashFont")]
  pub fn hash_font(&self, data: &[u8]) -> f64 {
    takumi_bindings_common::hash_font(data)
  }

  /// The families a registration under `key` added, while the renderer holds its file. Leases the
  /// file to `lease`, or with `pin` keeps it from eviction for good.
  #[napi(js_name = "cachedFonts")]
  pub fn cached_fonts(
    &self,
    key: String,
    pin: bool,
    lease: Option<u32>,
  ) -> Result<Option<Vec<RegisteredFamily>>> {
    let registered = self.state.fonts.cached(&key, pin, lease);

    Ok(registered.map(|registered| registered.into_iter().map(Into::into).collect()))
  }

  /// Loads the `@font-face` file `url` names, as `needs` reported it, leased to `lease` and evicted
  /// once no lease holds it and the cache needs the room.
  #[napi(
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
  ) -> Result<AsyncTask<LoadFontFileTask>> {
    Ok(AsyncTask::with_optional_signal(
      LoadFontFileTask {
        state: Arc::clone(&self.state),
        url,
        buffer: JsBytes::from_object(env, data)?,
        lease,
      },
      signal,
    ))
  }

  /// Whether the renderer still holds the `@font-face` file `url`, leasing it to `lease` when it
  /// does.
  #[napi(js_name = "cachedFontFile")]
  pub fn cached_font_file(&self, url: String, lease: u32) -> bool {
    self.state.fonts.cached_font_file(&url, lease)
  }

  /// Opens a set of leases that keeps the font files a render uses from eviction until
  /// `releaseFonts`.
  #[napi(js_name = "leaseFonts")]
  pub fn lease_fonts(&self) -> u32 {
    self.state.fonts.lease_fonts()
  }

  /// Releases the leases of the set `lease` names, evicting what no longer fits.
  #[napi(js_name = "releaseFonts")]
  pub fn release_fonts(&self, lease: u32) {
    self.state.fonts.release_fonts(lease);
  }

  /// Forgets the fonts registered under `keys` whose files no render leases, as a font with
  /// `cache: "none"` asks once its render settles, returning those keys and the ones nothing is
  /// registered under.
  #[napi(js_name = "dropFonts")]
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
  ) -> Result<AsyncTask<LoadFontTask>> {
    let resource = read_font(env, font, &self.state.fonts.current())?;

    Ok(AsyncTask::with_optional_signal(
      LoadFontTask {
        state: Arc::clone(&self.state),
        resource: Some(resource),
        key,
        retention,
        lease,
      },
      signal,
    ))
  }

  /// What the renderer's caches hold and how their lookups went since it was created.
  #[napi(js_name = "cacheStats", ts_return_type = "CacheStats")]
  pub fn cache_stats<'env>(&self, env: &'env Env) -> Result<Unknown<'env>> {
    env.to_js_value(&CacheStats::new(&self.state.cache))
  }

  /// Removes every face registered under `family`, each `unicodeRange` subset alike, returning
  /// whether it had any.
  #[napi(js_name = "unregisterFont")]
  pub fn unregister_font(&self, family: String) -> bool {
    self.state.fonts.unregister_family(&family)
  }

  /// Removes every registered font, leaving the bundled fallback font.
  #[napi(js_name = "clearFonts")]
  pub fn clear_fonts(&self) -> Result<()> {
    self.state.fonts.reset().map_err(map_error)
  }

  /// Renders a node tree, or HTML, into an image buffer asynchronously.
  #[napi(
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
      ))
    })
  }

  /// Reads what every scene of an animation needs fetched before it renders, asynchronously.
  #[napi(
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
    ))
  }
}
