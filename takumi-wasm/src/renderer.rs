//! The main renderer for Takumi image rendering engine.

use std::{cell::RefCell, sync::Arc};
use takumi_bindings_common::error_code::{ErrorCode, coded_js_error};

use js_sys::{Object, Reflect, Uint8Array};
use serde_wasm_bindgen::{from_value, to_value};
use takumi_bindings_common::{
  FontStore,
  document::{Context, Settled, Stepped, Work, advance},
  image_document::{ImageDocument, Output, Rendered},
  job::{Answer, Job, JobFont, JobPlan},
  source::{JsSourceCache, read_source},
  source_cache::ParsedSource,
};
use takumi_core::resources::cache::Cache;
use wasm_bindgen::prelude::*;

use crate::{helper::map_error, model::*};

/// The main renderer for Takumi image rendering engine.
///
/// Every method takes `&self` and the fonts are copy-on-write, mirroring the
/// napi bindings: a panic mid-call can't leave the wasm-bindgen borrow flag or
/// the font store held, which would otherwise fail all subsequent calls.
#[wasm_bindgen]
pub struct Renderer {
  fonts: Arc<FontStore>,
  cache: Cache,
  sources: JsSourceCache,
}

#[wasm_bindgen]
impl Renderer {
  /// Creates a new Renderer instance.
  #[wasm_bindgen(constructor)]
  pub fn new(options: Option<RendererOptionsType>) -> Result<Renderer, js_sys::Error> {
    let options: RendererOptions = options
      .map(|options| from_value(options.into()).map_err(map_error))
      .transpose()?
      .unwrap_or_default();

    let cache = options.cache();

    Ok(Renderer {
      fonts: Arc::new(FontStore::new(cache.clone()).map_err(map_error)?),
      cache,
      sources: JsSourceCache::default(),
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

  /// Starts a job that renders a node tree, or HTML, as `output` once it has every resource.
  #[wasm_bindgen(js_name = begin)]
  pub fn begin(
    &self,
    source: SourceType,
    #[wasm_bindgen(unchecked_param_type = "RenderOptions | SvgRenderOptions | undefined")]
    options: JsValue,
    #[wasm_bindgen(unchecked_param_type = "object")] plan: JsValue,
    #[wasm_bindgen(unchecked_param_type = "\"image\" | \"dataUrl\" | \"svg\" | \"measure\"")]
    output: &str,
  ) -> Result<RenderJob, JsValue> {
    let output = Output::from_name(output).ok_or_else(|| {
      coded_js_error(
        ErrorCode::InvalidInput,
        format!("no job output is named {output:?}"),
      )
    })?;
    let options: RenderOptions = if options.is_undefined() {
      RenderOptions::default()
    } else {
      from_value(options).map_err(map_error)?
    };

    self.job(ImageDocument::single(source.into(), options, output), plan)
  }

  /// Starts a job that renders a sequential animation once it has every resource.
  #[wasm_bindgen(js_name = beginAnimation)]
  pub fn begin_animation(
    &self,
    options: RenderAnimationOptionsType,
    #[wasm_bindgen(unchecked_param_type = "object")] plan: JsValue,
  ) -> Result<RenderJob, JsValue> {
    let options: RenderAnimationOptions = from_value(options.into()).map_err(map_error)?;

    if let Some(reason) = options.invalid() {
      return Err(coded_js_error(ErrorCode::InvalidInput, reason).into());
    }

    let (scenes, options) = options.take_scenes();
    let scenes = scenes
      .into_iter()
      .map(|scene| (scene.node, scene.duration))
      .collect();

    self.job(ImageDocument::animation(scenes, options), plan)
  }

  /// Hands `job` the resources `answer` describes, whose bytes `blobs` holds, then advances it
  /// until it needs more or renders.
  #[wasm_bindgen(
    js_name = step,
    unchecked_return_type = "{ needs: { images?: string[]; fontFiles?: string[]; fonts?: number[]; fallbacks?: Fallback[]; decompress?: { format: \"brotli\"; data: Uint8Array<ArrayBuffer>; length: number }[]; compress?: { format: \"deflate\"; data: Uint8Array<ArrayBuffer>; level: number }[] } } | { output: unknown; warnings: TakumiWarning[] } | { error: unknown; warnings: TakumiWarning[] }"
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
      Stepped::Output(settled, warnings) => {
        let output = match settled {
          Settled::Rendered(Rendered::Bytes(bytes)) => Uint8Array::from(bytes.as_slice()).into(),
          Settled::Rendered(Rendered::Text(text)) => JsValue::from(text),
          Settled::Rendered(Rendered::Measured(node)) => to_value(&node).map_err(map_error)?,
          Settled::Registered(families) => to_value(&families).map_err(map_error)?,
        };

        Reflect::set(&outcome, &"output".into(), &output)?;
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

impl Renderer {
  /// A job rendering `document` under `plan`.
  fn job(&self, mut document: ImageDocument<JsValue>, plan: JsValue) -> Result<RenderJob, JsValue> {
    let plan: JobPlan = from_value(plan).map_err(map_error)?;
    let job = Job::new(&self.fonts, plan, document.take_images());

    Ok(RenderJob {
      flight: RefCell::new(Some((job, Work::Render(document)))),
      fonts: Arc::clone(&self.fonts),
    })
  }
}

impl Context for Renderer {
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

/// A render in progress, which `step` advances and `closeJob` ends.
#[wasm_bindgen]
pub struct RenderJob {
  flight: RefCell<Option<(Job, Work<ImageDocument<JsValue>>)>>,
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
