//! WebAssembly bindings for takumi's paint tree.
#![deny(missing_docs)]
#![deny(
  clippy::unwrap_used,
  clippy::expect_used,
  clippy::panic,
  clippy::unreachable,
  clippy::todo,
  clippy::unimplemented
)]

use std::{cell::RefCell, mem::take, sync::Arc};

use js_sys::{Object, Reflect, Uint8Array};

use serde::{Deserialize, Serialize};
use serde_wasm_bindgen::{Serializer, from_value, to_value};
use takumi_bindings_common::{
  FontStore, append_css,
  document::{Context, Document, Rendering, Settled, Stepped, Work, advance},
  error_code::{ErrorCode, coded_js_error},
  input::{ImageSource, decode_images},
  job::{Answer, Inputs, Job, JobFont, JobPlan},
  number,
  renderer::RendererOptions,
  source::{JsSourceCache, read_source},
  source_cache::ParsedSource,
  stylesheet,
};
use takumi_core::{
  layout::{needs::RenderNeeds, node::Node},
  paint_tree::{PaintTree, PaintTreeOptions, paint_tree, paint_tree_needs},
  resources::cache::Cache,
  style::{CssSource, FontFamily, Lang, StyleSheet},
  viewport::{ColorScheme, DEFAULT_DEVICE_PIXEL_RATIO, Viewport},
};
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
  /// JavaScript object representing a painted tree.
  #[wasm_bindgen(typescript_type = "RawPaintTree")]
  pub type RawPaintTreeType;
}

/// Options for [`Painter::paint`].
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RenderOptions {
  #[serde(default, deserialize_with = "number::optional_width")]
  width: Option<u32>,
  #[serde(default, deserialize_with = "number::optional_height")]
  height: Option<u32>,
  device_pixel_ratio: Option<f32>,
  images: Option<Vec<ImageSource>>,
  css: Option<Vec<CssSource>>,
  lang: Option<String>,
  color_scheme: Option<ColorScheme>,
}

/// A renderer holding registered fonts and a decoded-resource cache.
///
/// Every method takes `&self` and the fonts are copy-on-write, mirroring the
/// other wasm bindings: a panic mid-call can't leave the wasm-bindgen borrow
/// flag or the font store held.
#[wasm_bindgen]
pub struct Painter {
  fonts: Arc<FontStore>,
  cache: Cache,
  sources: JsSourceCache,
}

#[wasm_bindgen]
impl Painter {
  /// Creates a renderer with the bundled last-resort fonts.
  #[wasm_bindgen(constructor)]
  pub fn new(options: Option<RendererOptionsType>) -> Result<Painter, js_sys::Error> {
    let options: RendererOptions = options
      .map(|options| from_value(options.into()).map_err(map_error))
      .transpose()?
      .unwrap_or_default();

    let cache = options.cache();

    Ok(Painter {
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

  /// Starts a job that lays out a node tree and returns what painting it would draw, once it has
  /// every resource.
  #[wasm_bindgen(js_name = begin)]
  pub fn begin(
    &self,
    node: NodeType,
    #[wasm_bindgen(unchecked_param_type = "PaintOptions | undefined")] options: JsValue,
    #[wasm_bindgen(unchecked_param_type = "object")] plan: JsValue,
  ) -> Result<RenderJob, JsValue> {
    let mut options: RenderOptions = if options.is_undefined() {
      RenderOptions::default()
    } else {
      from_value(options).map_err(map_error)?
    };
    let plan: JobPlan = from_value(plan).map_err(map_error)?;
    let job = Job::new(&self.fonts, plan, options.images.take().unwrap_or_default());
    let document = PaintDocument {
      source: Some(node.into()),
      parsed: None,
      options,
    };

    Ok(RenderJob {
      flight: RefCell::new(Some((job, Work::Render(document)))),
      fonts: Arc::clone(&self.fonts),
    })
  }

  /// Hands `job` the resources `answer` describes, whose bytes `blobs` holds, then advances it
  /// until it needs more or paints.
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
      Stepped::Output(settled, warnings) => {
        let output = match settled {
          Settled::Rendered(painted) => painted.into(),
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

impl Context for Painter {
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

/// A node tree a job paints.
struct PaintDocument {
  source: Option<JsValue>,
  parsed: Option<(Node, Arc<StyleSheet>)>,
  options: RenderOptions,
}

impl PaintDocument {
  /// Calls `run` with the paint options of the tree under `inputs`, the images `images` keeps.
  fn run<T>(
    &mut self,
    painter: &Painter,
    inputs: Inputs<'_>,
    images: impl Fn(&ImageSource) -> bool,
    run: impl FnOnce(PaintTreeOptions<'_>) -> T,
  ) -> Result<T, JsValue> {
    if let Some(source) = self.source.take() {
      let (node, document_css) = read_source(source, &painter.sources)?;
      let css = append_css(self.options.css.take(), document_css);

      self.parsed = Some((node, stylesheet(&painter.cache, css).map_err(map_error)?));
    }

    let Some((node, sheet)) = &self.parsed else {
      return Err(coded_js_error(ErrorCode::Internal, "this job already used its source").into());
    };
    let options = &self.options;
    let lang = options
      .lang
      .as_deref()
      .map(Lang::parse)
      .transpose()
      .map_err(map_error)?;

    Ok(run(
      PaintTreeOptions::builder()
        .viewport(
          Viewport::new((options.width, options.height))
            .with_device_pixel_ratio(
              options
                .device_pixel_ratio
                .unwrap_or(DEFAULT_DEVICE_PIXEL_RATIO),
            )
            .with_color_scheme(options.color_scheme.unwrap_or_default()),
        )
        .fonts(&inputs.fonts)
        .node(node.clone())
        .images(decode_images(
          &painter.cache,
          inputs.images.iter().filter(|image| images(image)),
        ))
        .grapheme_images(inputs.grapheme_images)
        .cache(painter.cache.clone())
        .stylesheet(Arc::clone(sheet))
        .font_families(inputs.font_families.map(FontFamily::from_names))
        .lang(lang)
        .build(),
    ))
  }
}

impl Document<Painter> for PaintDocument {
  type Output = RenderedPaint;

  fn read(&mut self, painter: &Painter, inputs: Inputs<'_>) -> Result<RenderNeeds, JsValue> {
    self.run(painter, inputs, ImageSource::is_svg, paint_tree_needs)
  }

  fn render(
    &mut self,
    painter: &Painter,
    inputs: Inputs<'_>,
  ) -> Result<Rendering<RenderedPaint>, JsValue> {
    let mut tree = self
      .run(painter, inputs, |_| true, paint_tree)?
      .map_err(map_error)?;
    let raw = take(&mut tree.document)
      .serialize(&Serializer::json_compatible())
      .map_err(map_error)?;

    Ok(Rendering::Output(RenderedPaint { tree, raw }))
  }
}

/// A paint in progress, which `step` advances and `closeJob` ends.
#[wasm_bindgen]
pub struct RenderJob {
  flight: RefCell<Option<(Job, Work<PaintDocument>)>>,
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

/// A serialized tree, and the font files and run outlines it keeps in wasm memory.
#[wasm_bindgen]
pub struct RenderedPaint {
  tree: PaintTree,
  raw: JsValue,
}

#[wasm_bindgen]
impl RenderedPaint {
  /// The serialized tree.
  pub fn tree(&self) -> RawPaintTreeType {
    self.raw.clone().unchecked_into()
  }

  /// The file of the tree's font at `index`.
  #[wasm_bindgen(js_name = fontData)]
  pub fn font_data(&self, index: usize) -> Option<Uint8Array> {
    self.tree.font_data(index).map(Uint8Array::from)
  }

  /// The SVG path data of each glyph of run `run` of text node `node`, `null` for a glyph the
  /// run's color does not fill.
  #[wasm_bindgen(js_name = runOutlines, unchecked_return_type = "(string | null)[] | undefined")]
  pub fn run_outlines(&self, node: usize, run: usize) -> Option<Vec<JsValue>> {
    Some(
      self
        .tree
        .run_outlines(node, run)?
        .into_iter()
        .map(|outline| outline.map_or(JsValue::NULL, |outline| JsValue::from_str(&outline)))
        .collect(),
    )
  }
}
