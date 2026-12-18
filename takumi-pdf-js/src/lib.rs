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

use std::{cell::RefCell, sync::Arc};

use js_sys::{Object, Reflect, Uint8Array};
use serde_wasm_bindgen::{from_value, to_value};
use takumi_bindings_common::{
  FontStore,
  document::{Context, Settled, Stepped, Work, advance},
  error_code::{ErrorCode, coded_js_error},
  job::{Answer, Job, JobFont, JobPlan},
  pdf::{PdfContext, PdfDocument, PdfOutput, PdfRenderOptions, PdfRendered},
  renderer::RendererOptions,
  source::{JsSourceCache, read_source},
  source_cache::ParsedSource,
};
use takumi_core::{diagnostics, resources::cache::Cache};
use wasm_bindgen::prelude::*;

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

  /// JavaScript object holding the renderer options.
  #[wasm_bindgen(typescript_type = "RendererOptions")]
  pub type RendererOptionsType;

  /// JavaScript object reporting what a renderer's caches hold.
  #[wasm_bindgen(typescript_type = "CacheStats")]
  pub type CacheStatsType;

  /// JavaScript type for the families produced by `registerFont`.
  #[wasm_bindgen(typescript_type = "RegisteredFamily[]")]
  pub type RegisteredFamiliesType;

}

/// The size a measure job outputs.
#[derive(serde::Serialize)]
struct MeasuredSizeOutput {
  width: f32,
  height: f32,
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

  /// Starts a job that registers `font` for good, as `registerFont` does, once its first step
  /// hands it the font's bytes as the font of index 0. It gives the families the font produced.
  #[wasm_bindgen(js_name = beginFont)]
  pub fn begin_font(
    &self,
    #[wasm_bindgen(unchecked_param_type = "object")] font: JsValue,
  ) -> Result<RenderJob, JsValue> {
    let font: JobFont = from_value(font).map_err(map_error)?;
    let key = font.key().to_owned();

    Ok(RenderJob {
      flight: RefCell::new(Some((
        Job::registration(&self.fonts, font),
        Work::Register(key),
      ))),
      fonts: Arc::clone(&self.fonts),
    })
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

  /// Drops what the cache holds of `kind`, or everything but font files.
  #[wasm_bindgen(js_name = clearCache)]
  pub fn clear_cache(
    &self,
    #[wasm_bindgen(unchecked_param_type = "CacheKind | undefined")] kind: Option<String>,
  ) -> Result<(), js_sys::Error> {
    self.fonts.clear_cache(kind)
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
    let Some(output) = PdfOutput::from_name(output) else {
      return Err(
        coded_js_error(
          ErrorCode::InvalidInput,
          format!("no job output is named {output:?}"),
        )
        .into(),
      );
    };
    // A band given as a tree parses as the options do, so its warnings wait for the first read.
    let (options, warnings) = diagnostics::collect(|| {
      if options.is_undefined() {
        Ok(PdfRenderOptions::default())
      } else {
        from_value::<PdfRenderOptions>(options)
      }
    });
    let plan: JobPlan = from_value(plan).map_err(map_error)?;
    let mut document = PdfDocument::new(node.into(), options.map_err(map_error)?, warnings, output);
    let job = Job::new(&self.fonts, plan, document.take_images());

    Ok(RenderJob {
      flight: RefCell::new(Some((job, Work::Render(document)))),
      fonts: Arc::clone(&self.fonts),
    })
  }

  /// Hands `job` the resources `answer` describes, whose bytes `blobs` holds, then advances it
  /// until it needs more or renders.
  #[wasm_bindgen(
    js_name = step,
    unchecked_return_type = "{ needs: { images?: string[]; fontFiles?: string[]; fonts?: number[]; fallbacks?: Fallback[]; decompress?: { format: \"brotli\"; data: Uint8Array<ArrayBuffer>; length: number }[] } } | { output: unknown; warnings: TakumiWarning[] } | { error: unknown; warnings: TakumiWarning[] }"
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
    let stepped = advance(running, self, document, answer, blobs);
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
        Reflect::set(&outcome, &"output".into(), &output_value(output)?)?;
        Reflect::set(
          &outcome,
          &"warnings".into(),
          &to_value(&warnings).map_err(map_error)?,
        )?;
        drop(slot);
        job.close();
      }
      Stepped::Failed(error, warnings) => {
        Reflect::set(&outcome, &"error".into(), &error)?;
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

  /// Ends `job`, releasing the font files it leased and the job itself.
  #[wasm_bindgen(js_name = closeJob)]
  pub fn close_job(&self, job: RenderJob) {
    drop(job);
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

impl PdfContext for PdfRenderer {
  fn parse_band(&self, html: &str) -> Result<ParsedSource, JsValue> {
    Ok(read_source(JsValue::from_str(html), &self.bands)?)
  }
}

/// What a job gave, as JavaScript receives it.
fn output_value(output: Settled<PdfRendered>) -> Result<JsValue, JsValue> {
  match output {
    Settled::Rendered(PdfRendered::Pdf(pdf)) => Ok(Uint8Array::from(pdf.as_slice()).into()),
    Settled::Registered(families) => Ok(to_value(&families).map_err(map_error)?),
    Settled::Rendered(PdfRendered::Measured(size)) => Ok(
      to_value(&MeasuredSizeOutput {
        width: size.width,
        height: size.height,
      })
      .map_err(map_error)?,
    ),
  }
}

/// A render in progress, which `step` advances and `closeJob` ends.
#[wasm_bindgen]
pub struct RenderJob {
  flight: RefCell<Option<(Job, Work<PdfDocument<JsValue>>)>>,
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
