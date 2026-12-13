//! WebAssembly bindings for takumi-pdf.

#![deny(missing_docs)]
#![deny(
  clippy::unwrap_used,
  clippy::expect_used,
  clippy::panic,
  clippy::unreachable,
  clippy::todo,
  clippy::unimplemented
)]

mod date;
mod metadata;
mod options;

use std::{cell::RefCell, collections::HashMap, iter::once, sync::Arc};

use js_sys::{Object, Reflect, Uint8Array};
use serde_wasm_bindgen::{from_value, to_value};
use takumi_bindings_common::{
  FontStore, append_css,
  document::{Context, Document, Stepped, advance},
  error_code::{ErrorCode, coded_js_error},
  input::decode_images,
  job::{Answer, Inputs, Job, JobPlan},
  parse_lang,
  registrations::Retention,
  renderer::RendererOptions,
  source::{JsSourceCache, read_source},
  source_cache::ParsedSource,
  stylesheet,
};
use takumi_core::{
  Fonts,
  diagnostics::{self, Warning},
  layout::{inline::GraphemeImages, needs::RenderNeeds, node::Node},
  resources::{cache::Cache, image::ImageSource},
  style::{FontFamily, Lang, StyleSheet},
  viewport::Viewport,
};
use takumi_pdf::{
  Attachment, Band, MeasureOptions, PageOptions, PageRange, PageRules, PdfMetadata, PdfOptions,
  PdfStandard, Tagging, UncoveredText,
};
use wasm_bindgen::prelude::*;

use crate::options::{BandInput, PdfRenderOptions, page_background, resolve_geometry};

/// The heap, grown a part of the memory at a time.
#[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
#[global_allocator]
static HEAP: takumi_bindings_common::heap::Heap = takumi_bindings_common::heap::Heap::new();

use takumi_bindings_common::error_code::js_error as map_error;

#[wasm_bindgen(typescript_custom_section)]
const TS_APPEND_CONTENT: &'static str = include_str!("./dts-header.d.ts");

#[wasm_bindgen]
extern "C" {
  /// A layout node, the `{ json }` text of one, or HTML markup to parse in its place.
  #[wasm_bindgen(typescript_type = "unknown")]
  pub type NodeType;

  /// JavaScript type for font input (details object or raw buffer).
  #[wasm_bindgen(typescript_type = "Font")]
  pub type FontType;

  /// JavaScript object holding the renderer options.
  #[wasm_bindgen(typescript_type = "RendererOptions")]
  pub type RendererOptionsType;

  /// JavaScript object reporting what a renderer's caches hold.
  #[wasm_bindgen(typescript_type = "CacheStats")]
  pub type CacheStatsType;

  /// JavaScript type for the families produced by `registerFont`.
  #[wasm_bindgen(typescript_type = "RegisteredFamily[]")]
  pub type RegisteredFamiliesType;

  /// JavaScript object representing render options.
  #[wasm_bindgen(typescript_type = "PdfRenderOptions")]
  pub type PdfRenderOptionsType;

  /// JavaScript object representing measure options.
  #[wasm_bindgen(typescript_type = "MeasureOptions")]
  pub type MeasureOptionsType;

  /// JavaScript object representing a measured size.
  #[wasm_bindgen(typescript_type = "MeasuredSize")]
  pub type MeasuredSizeType;

  /// JavaScript object listing what a document needs fetched.
  #[wasm_bindgen(typescript_type = "RenderNeeds")]
  pub type RenderNeedsType;
  /// JavaScript list of a render's fonts, described before their bytes arrive.
  #[wasm_bindgen(typescript_type = "ListedFont[]")]
  pub type ListedFontsType;
}

/// The size returned by [`PdfRenderer::measure`].
#[derive(serde::Serialize)]
struct MeasuredSizeOutput {
  width: f32,
  height: f32,
}

/// The layout inputs [`PdfRenderer::render`] and [`PdfRenderer::measure`] share.
struct Layout {
  viewport: Option<Viewport>,
  page: Option<PageOptions>,
  images: HashMap<Arc<str>, ImageSource>,
  grapheme_images: GraphemeImages,
  lang: Option<Lang>,
}

/// What every tree of a document lays out with as [`PdfRenderer::measure`] lays it out.
struct MeasureInputs {
  layout: Layout,
  fonts: Arc<Fonts>,
  stylesheet: Arc<StyleSheet>,
  cache: Cache,
  font_families: Option<FontFamily>,
}

impl MeasureInputs {
  /// The options measuring `node` takes.
  fn options(&self, node: Node) -> MeasureOptions<'_> {
    MeasureOptions {
      viewport: self.layout.viewport,
      fonts: &self.fonts,
      node,
      stylesheet: self.stylesheet.clone(),
      images: self.layout.images.clone(),
      grapheme_images: self.layout.grapheme_images.clone(),
      cache: self.cache.clone(),
      page: self.layout.page,
      font_families: self.font_families.clone(),
      lang: self.layout.lang,
    }
  }
}

/// A PDF renderer holding registered fonts and a decoded-resource cache.
///
/// Every method takes `&self` and the fonts are copy-on-write, mirroring the
/// other wasm bindings: a panic mid-call can't leave the wasm-bindgen borrow
/// flag or the font store held.
#[wasm_bindgen]
pub struct PdfRenderer {
  fonts: Arc<FontStore>,
  cache: Cache,
  sources: JsSourceCache,
  bands: JsSourceCache,
}

impl PdfRenderer {
  /// The tree `node` describes, with the HTML bands of `options` parsed and every `<style>` CSS
  /// appended to its `css`.
  fn read_document(
    &self,
    node: JsValue,
    options: &mut PdfRenderOptions,
  ) -> Result<Node, js_sys::Error> {
    let (node, mut document_css) = read_source(node, &self.sources)?;

    for band in options.bands_mut() {
      if let BandInput::Html(html) = band {
        *band = BandInput::Parsed(Box::new(read_source(JsValue::from_str(html), &self.bands)?));
      }

      if let BandInput::Parsed(parsed) = band {
        document_css.append(&mut parsed.1);
      }
    }

    options.css = append_css(options.css.take(), document_css);

    Ok(node)
  }

  fn layout(
    &self,
    options: &PdfRenderOptions,
    images: HashMap<Arc<str>, ImageSource>,
    grapheme_images: GraphemeImages,
  ) -> Result<Layout, js_sys::Error> {
    let (viewport, page) = resolve_geometry(options)?;
    let lang = parse_lang(options.lang.as_deref()).map_err(map_error)?;

    Ok(Layout {
      viewport,
      page,
      images,
      grapheme_images,
      lang,
    })
  }
}

#[wasm_bindgen]
impl PdfRenderer {
  /// Creates a renderer with the bundled last-resort fonts.
  #[wasm_bindgen(constructor)]
  pub fn new(options: Option<RendererOptionsType>) -> Result<PdfRenderer, js_sys::Error> {
    let options: RendererOptions = options
      .map(|options| from_value(options.into()).map_err(map_error))
      .transpose()?
      .unwrap_or_default();

    let cache = options.cache();

    Ok(PdfRenderer {
      fonts: Arc::new(FontStore::new(cache.clone()).map_err(map_error)?),
      cache,
      sources: JsSourceCache::default(),
      bands: JsSourceCache::default(),
    })
  }

  /// Registers a font (raw bytes or a details object), returning the families
  /// it produced.
  #[wasm_bindgen(js_name = registerFont)]
  pub fn register_font(
    &self,
    font: FontType,
    key: Option<String>,
  ) -> Result<RegisteredFamiliesType, js_sys::Error> {
    self
      .fonts
      .register_value(font, key.as_deref(), Retention::Pinned, None)
  }

  /// The families a registration under `key` added, while the renderer holds its file. With `pin`
  /// it keeps the file from eviction for good.
  #[wasm_bindgen(js_name = cachedFonts)]
  pub fn cached_fonts(
    &self,
    key: &str,
    pin: bool,
  ) -> Result<Option<RegisteredFamiliesType>, js_sys::Error> {
    self.fonts.cached_value(key, pin)
  }

  /// What the renderer's caches hold and how their lookups went since it was created.
  #[wasm_bindgen(js_name = cacheStats)]
  pub fn cache_stats(&self) -> Result<CacheStatsType, js_sys::Error> {
    self.fonts.cache_stats_value()
  }

  /// Removes every face registered under `family`, each `unicodeRange` subset alike, returning
  /// whether it had any.
  #[wasm_bindgen(js_name = unregisterFont)]
  pub fn unregister_font(&self, family: &str) -> bool {
    self.fonts.unregister_family(family)
  }

  /// Removes every registered font, leaving the bundled fallback font.
  #[wasm_bindgen(js_name = clearFonts)]
  pub fn clear_fonts(&self) -> Result<(), js_sys::Error> {
    self.fonts.reset().map_err(map_error)
  }

  /// Starts a job that renders a document to PDF bytes, or measures it, once it has every
  /// resource.
  #[wasm_bindgen(js_name = begin)]
  pub fn begin(
    &self,
    node: NodeType,
    #[wasm_bindgen(unchecked_param_type = "PdfRenderOptions | MeasureOptions | undefined")]
    options: JsValue,
    #[wasm_bindgen(unchecked_param_type = "object")] plan: JsValue,
    #[wasm_bindgen(unchecked_param_type = "\"pdf\" | \"measure\"")] output: &str,
  ) -> Result<RenderJob, JsValue> {
    let measure = match output {
      "pdf" => false,
      "measure" => true,
      _ => {
        return Err(
          coded_js_error(
            ErrorCode::InvalidInput,
            format!("no job output is named {output:?}"),
          )
          .into(),
        );
      }
    };
    // A band given as a tree parses as the options do, so its warnings wait for the first read.
    let (options, warnings) = diagnostics::collect(|| {
      if options.is_undefined() {
        Ok(PdfRenderOptions::default())
      } else {
        from_value::<PdfRenderOptions>(options)
      }
    });
    let mut options = options.map_err(map_error)?;
    let plan: JobPlan = from_value(plan).map_err(map_error)?;
    let images = options.images.take().unwrap_or_default();
    let job = Job::new(&self.fonts, plan, images);
    let document = PdfDocument {
      source: Some(node.into()),
      parsed: None,
      warnings,
      options,
      measure,
    };

    Ok(RenderJob {
      flight: RefCell::new(Some((job, document))),
      fonts: Arc::clone(&self.fonts),
    })
  }

  /// Hands `job` the resources `answer` describes, whose bytes `blobs` holds, then advances it
  /// until it needs more or renders.
  #[wasm_bindgen(
    js_name = step,
    unchecked_return_type = "{ needs: { images?: string[]; fontFiles?: string[]; fonts?: number[]; fallbacks?: Fallback[] } } | { output: unknown; warnings: TakumiWarning[] }"
  )]
  pub fn step(
    &self,
    job: &RenderJob,
    #[wasm_bindgen(unchecked_param_type = "object")] answer: JsValue,
    blobs: Vec<Uint8Array>,
  ) -> Result<JsValue, JsValue> {
    let answer: Answer = from_value(answer).map_err(map_error)?;
    let blobs = blobs.iter().map(Uint8Array::to_vec).collect();
    let mut slot = job.flight.borrow_mut();
    let Some((running, document)) = slot.as_mut() else {
      return Err(coded_js_error(ErrorCode::Internal, "this job is closed").into());
    };
    let stepped = advance(running, self, document, answer, blobs)?;
    let outcome = Object::new();

    match stepped {
      Stepped::Needs(needs) => {
        Reflect::set(
          &outcome,
          &"needs".into(),
          &to_value(&needs).map_err(map_error)?,
        )?;
      }
      Stepped::Output(output, warnings) => {
        Reflect::set(&outcome, &"output".into(), &output)?;
        Reflect::set(
          &outcome,
          &"warnings".into(),
          &to_value(&warnings).map_err(map_error)?,
        )?;
        drop(slot);
        job.close();
      }
    }

    Ok(outcome.into())
  }

  /// Ends `job`, releasing the font files it leased.
  #[wasm_bindgen(js_name = closeJob)]
  pub fn close_job(&self, job: &RenderJob) {
    job.close();
  }
}

impl Context for PdfRenderer {
  type Source = JsValue;
  type Error = JsValue;

  fn fonts(&self) -> &FontStore {
    &self.fonts
  }

  fn cache(&self) -> &Cache {
    &self.cache
  }

  fn parse(&self, source: JsValue) -> Result<ParsedSource, JsValue> {
    Ok(read_source(source, &self.sources)?)
  }

  fn error(code: ErrorCode, message: String) -> JsValue {
    coded_js_error(code, message).into()
  }
}

/// A document a job renders to PDF bytes or measures.
struct PdfDocument {
  source: Option<JsValue>,
  /// The warnings reading the options gave, given again as the document parses.
  warnings: Vec<Warning>,
  /// The tree, with the bands of the options parsed and their CSS appended, and the stylesheet.
  parsed: Option<(Node, Arc<StyleSheet>)>,
  options: PdfRenderOptions,
  measure: bool,
}

impl PdfDocument {
  /// The tree and stylesheet, parsed the first time.
  fn parsed(&mut self, renderer: &PdfRenderer) -> Result<(Node, Arc<StyleSheet>), JsValue> {
    if let Some(source) = self.source.take() {
      self.warnings.drain(..).for_each(diagnostics::warn);

      let node = renderer.read_document(source, &mut self.options)?;
      let sheet = stylesheet(&renderer.cache, self.options.css.take()).map_err(map_error)?;

      self.parsed = Some((node, sheet));
    }

    let Some((node, sheet)) = &self.parsed else {
      return Err(coded_js_error(ErrorCode::Internal, "this job already used its source").into());
    };

    Ok((node.clone(), Arc::clone(sheet)))
  }

  /// What every tree of the document lays out with under `inputs`.
  fn measure_inputs(
    &self,
    renderer: &PdfRenderer,
    stylesheet: Arc<StyleSheet>,
    inputs: &Inputs<'_>,
    images: HashMap<Arc<str>, ImageSource>,
  ) -> Result<MeasureInputs, JsValue> {
    Ok(MeasureInputs {
      layout: renderer.layout(&self.options, images, inputs.grapheme_images.clone())?,
      fonts: Arc::clone(&inputs.fonts),
      stylesheet,
      cache: renderer.cache.clone(),
      font_families: inputs.font_families.clone().map(FontFamily::from_names),
    })
  }
}

impl Document<PdfRenderer> for PdfDocument {
  type Output = JsValue;

  fn read(&mut self, renderer: &PdfRenderer, inputs: Inputs<'_>) -> Result<RenderNeeds, JsValue> {
    let (node, sheet) = self.parsed(renderer)?;
    let images = decode_images(
      &renderer.cache,
      inputs.images.iter().filter(|image| image.is_svg()),
    );
    let measured = self.measure_inputs(renderer, sheet, &inputs, images)?;
    let bands = self
      .options
      .bands_mut()
      .filter_map(|band| band.node().cloned())
      .collect::<Vec<_>>();

    Ok(
      once(node)
        .chain(bands)
        .map(|tree| takumi_pdf::needs(measured.options(tree)))
        .collect::<Result<RenderNeeds, _>>()
        .map_err(map_error)?,
    )
  }

  fn render(&mut self, renderer: &PdfRenderer, inputs: Inputs<'_>) -> Result<JsValue, JsValue> {
    let (node, sheet) = self.parsed(renderer)?;
    let images = decode_images(&renderer.cache, inputs.images);

    if self.measure {
      let measured = self.measure_inputs(renderer, sheet, &inputs, images)?;
      let size = takumi_pdf::measure(measured.options(node)).map_err(map_error)?;

      return Ok(
        to_value(&MeasuredSizeOutput {
          width: size.width,
          height: size.height,
        })
        .map_err(map_error)?,
      );
    }

    let Layout {
      viewport,
      page,
      images,
      grapheme_images,
      lang,
    } = renderer.layout(&self.options, images, inputs.grapheme_images)?;
    let options = &mut self.options;
    let pdf = takumi_pdf::render(PdfOptions {
      viewport,
      fonts: &inputs.fonts,
      node,
      stylesheet: sheet,
      images,
      grapheme_images,
      cache: renderer.cache.clone(),
      page,
      page_ranges: options
        .page_ranges
        .take()
        .map(|ranges| ranges.into_iter().map(PageRange::from).collect()),
      background_color: page_background(options.background_color.as_deref())?,
      header: options.header.take().map(Band::from).and_then(Band::node),
      footer: options.footer.take().map(Band::from).and_then(Band::node),
      pages: options
        .pages
        .take()
        .map(PageRules::from)
        .unwrap_or_default(),
      font_families: inputs.font_families.map(FontFamily::from_names),
      lang,
      metadata: options
        .metadata
        .take()
        .map(PdfMetadata::try_from)
        .transpose()?,
      producer: None,
      outline: options.outline.unwrap_or(false),
      standard: options
        .pdfa
        .take()
        .map(PdfStandard::from)
        .unwrap_or_default(),
      tagged: options.tagged.take().map(Tagging::from).unwrap_or_default(),
      attachments: options
        .attachments
        .take()
        .unwrap_or_default()
        .into_iter()
        .map(Attachment::try_from)
        .collect::<Result<_, _>>()?,
      uncovered_text: options
        .uncovered_text
        .take()
        .map(UncoveredText::from)
        .unwrap_or_default(),
    })
    .map_err(map_error)?;

    Ok(Uint8Array::from(pdf.as_slice()).into())
  }
}

/// A render in progress, which `step` advances and `closeJob` ends.
#[wasm_bindgen]
pub struct RenderJob {
  flight: RefCell<Option<(Job, PdfDocument)>>,
  fonts: Arc<FontStore>,
}

impl RenderJob {
  /// Ends the job, releasing its leases.
  fn close(&self) {
    if let Some((job, _)) = self.flight.borrow_mut().take() {
      job.close(&self.fonts);
    }
  }
}

impl Drop for RenderJob {
  fn drop(&mut self) {
    self.close();
  }
}
