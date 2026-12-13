//! The main renderer for Takumi image rendering engine.

use std::{cell::RefCell, collections::HashMap, mem::take, sync::Arc};
use takumi_bindings_common::error_code::{ErrorCode, coded_js_error};

use js_sys::{Object, Reflect, Uint8Array};
use serde_wasm_bindgen::{from_value, to_value};
use takumi_bindings_common::{
  FontStore, NeedsOutput, Scenes, append_css,
  document::{Context, ImageDocument, Output, Rendered, Stepped, advance},
  input::{decode_images, retain_svg},
  job::{Answer, Job, JobPlan},
  options::Draw,
  registrations::Retention,
  source::{JsSourceCache, read_source},
  source_cache::ParsedSource,
  stylesheet,
  warning::reported,
};
use takumi_core::{
  Fonts,
  layout::{needs::RenderNeeds, node::Node},
  resources::{
    cache::{Cache, CacheKind},
    image::{ImageSource as LoadedImageSource, to_data_url},
  },
};
use takumi_raster::{SequentialScene, measure, needs, render, write_animation, write_image};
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

fn raster_options<'fonts>(
  cache: &'fonts Cache,
  fonts: &'fonts Fonts,
  node: Node,
  mut options: RenderOptions,
  images: HashMap<Arc<str>, LoadedImageSource>,
) -> Result<takumi_raster::RenderOptions<'fonts>, js_sys::Error> {
  let stylesheet = stylesheet(cache, options.css.take()).map_err(map_error)?;

  options
    .raster(
      node,
      Draw {
        fonts,
        cache,
        stylesheet,
        images,
      },
    )
    .map_err(map_error)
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

  /// Registers fonts into the renderer, returning the families each font produced.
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

  /// Registers a font a render's `fonts` list loaded under `key`, its file leased to `lease` and
  /// evicted once no lease holds it and the renderer's cache needs the room.
  #[wasm_bindgen(js_name = cacheFont)]
  pub fn cache_font(
    &self,
    font: FontType,
    key: &str,
    lease: Option<u32>,
  ) -> Result<RegisteredFamiliesType, js_sys::Error> {
    self
      .fonts
      .register_value(font, Some(key), Retention::Evictable, lease)
  }

  /// The families a registration under `key` added, while the renderer holds its file. Leases the
  /// file to `lease`, or with `pin` keeps it from eviction for good.
  #[wasm_bindgen(js_name = cachedFonts)]
  pub fn cached_fonts(
    &self,
    key: &str,
    pin: bool,
    lease: Option<u32>,
  ) -> Result<Option<RegisteredFamiliesType>, js_sys::Error> {
    self.fonts.cached_value(key, pin, lease)
  }

  /// Loads the `@font-face` file `url` names, as `needs` reported it, leased to `lease` and evicted
  /// once no lease holds it and the renderer's cache needs the room.
  #[wasm_bindgen(js_name = cacheFontFile)]
  pub fn cache_font_file(
    &self,
    url: &str,
    data: Vec<u8>,
    lease: Option<u32>,
  ) -> Result<(), js_sys::Error> {
    self
      .fonts
      .cache_font_file(url, data, lease)
      .map_err(map_error)
  }

  /// Whether the renderer still holds the `@font-face` file `url`, leasing it to `lease` when it
  /// does.
  #[wasm_bindgen(js_name = cachedFontFile)]
  pub fn cached_font_file(&self, url: &str, lease: u32) -> bool {
    self.fonts.cached_font_file(url, lease)
  }

  /// Opens a set of leases that keeps the font files a render uses from eviction until
  /// `releaseFonts`.
  #[wasm_bindgen(js_name = leaseFonts)]
  pub fn lease_fonts(&self) -> u32 {
    self.fonts.lease_fonts()
  }

  /// Releases the leases of the set `lease` names, evicting what no longer fits.
  #[wasm_bindgen(js_name = releaseFonts)]
  pub fn release_fonts(&self, lease: u32) {
    self.fonts.release_fonts(lease);
  }

  /// Forgets the fonts registered under `keys` whose files no render leases, as a font with
  /// `cache: "none"` asks once its render settles, returning those keys and the ones nothing is
  /// registered under.
  #[wasm_bindgen(js_name = dropFonts)]
  pub fn drop_fonts(&self, keys: Vec<String>) -> Vec<String> {
    self.fonts.drop_fonts(&keys)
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
    let kind = kind
      .map(|name| {
        CacheKind::from_name(&name).ok_or_else(|| {
          coded_js_error(
            ErrorCode::InvalidInput,
            format!("no cache kind is named {name:?}"),
          )
        })
      })
      .transpose()?;

    self.cache.clear(kind);

    Ok(())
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

  /// Renders a node tree, or HTML, into an image buffer.
  #[wasm_bindgen(unchecked_return_type = "Reported<Uint8Array<ArrayBuffer>>")]
  pub fn render(
    &self,
    source: SourceType,
    options: Option<RenderOptionsType>,
  ) -> Result<JsValue, JsValue> {
    reported(|| -> Result<_, JsValue> {
      let (node, document_css) = read_source(source.into(), &self.sources)?;
      let mut options: RenderOptions = options
        .map(|options| from_value(options.into()).map_err(map_error))
        .transpose()?
        .unwrap_or_default();

      options.css = append_css(options.css.take(), document_css);

      let images = decode_images(&self.cache, options.images.as_deref().unwrap_or_default());
      let fonts = self.fonts.for_render(&options.font_scope);
      self.render_internal(&fonts, node, options, images)
    })
  }

  fn render_internal(
    &self,
    fonts: &Fonts,
    node: Node,
    options: RenderOptions,
    images: HashMap<Arc<str>, LoadedImageSource>,
  ) -> Result<Vec<u8>, JsValue> {
    let format = options
      .format
      .unwrap_or_default()
      .raster(options.quality, options.lossless);
    let render_options = raster_options(&self.cache, fonts, node, options, images)?;
    let image = render(render_options).map_err(map_error)?;
    let Some(format) = format else {
      return Ok(image.into_raw());
    };
    let mut buffer = Vec::new();

    write_image(&image, &mut buffer, format).map_err(map_error)?;

    Ok(buffer)
  }

  /// Renders a node tree, or HTML, into an SVG document string.
  #[wasm_bindgen(js_name = renderSvg, unchecked_return_type = "Reported<string>")]
  pub fn render_svg(
    &self,
    source: SourceType,
    options: Option<SvgRenderOptionsType>,
  ) -> Result<JsValue, JsValue> {
    reported(|| -> Result<_, JsValue> {
      let (node, document_css) = read_source(source.into(), &self.sources)?;
      let mut options: RenderOptions = options
        .map(|options| from_value(options.into()).map_err(map_error))
        .transpose()?
        .unwrap_or_default();

      options.css = append_css(options.css.take(), document_css);

      let images = decode_images(
        &self.cache,
        options.images.take().as_deref().unwrap_or_default(),
      );
      let stylesheet = stylesheet(&self.cache, options.css.take()).map_err(map_error)?;
      let fonts = self.fonts.for_render(&options.font_scope);
      let draw = Draw {
        fonts: &fonts,
        cache: &self.cache,
        stylesheet,
        images,
      };
      let svg =
        takumi_svg::render(options.svg(node, draw).map_err(map_error)?).map_err(map_error)?;

      Ok(svg)
    })
  }

  /// Measures a node tree, or HTML, and returns layout information.
  #[wasm_bindgen(js_name = measure, unchecked_return_type = "Reported<MeasuredNode>")]
  pub fn measure(
    &self,
    source: SourceType,
    options: Option<RenderOptionsType>,
  ) -> Result<JsValue, JsValue> {
    reported(|| -> Result<_, JsValue> {
      let (node, document_css) = read_source(source.into(), &self.sources)?;
      let mut options: RenderOptions = options
        .map(|options| from_value(options.into()).map_err(map_error))
        .transpose()?
        .unwrap_or_default();

      options.css = append_css(options.css.take(), document_css);

      let images = decode_images(&self.cache, options.images.as_deref().unwrap_or_default());

      let fonts = self.fonts.for_render(&options.font_scope);
      let render_options = raster_options(&self.cache, &fonts, node, options, images)?;

      let layout = measure(render_options).map_err(map_error)?;

      Ok(to_value(&layout).map_err(map_error)?)
    })
  }

  /// Reads what a node tree, or HTML, needs fetched before it renders.
  #[wasm_bindgen(js_name = needs, unchecked_return_type = "Reported<RenderNeeds>")]
  pub fn needs(
    &self,
    source: SourceType,
    options: Option<RenderOptionsType>,
    fonts: Option<ListedFontsType>,
  ) -> Result<JsValue, JsValue> {
    reported(|| -> Result<_, JsValue> {
      let listed = self.fonts.listed(fonts.map(Into::into))?;
      let (node, document_css) = read_source(source.into(), &self.sources)?;
      let mut options: RenderOptions = options
        .map(|options| from_value(options.into()).map_err(map_error))
        .transpose()?
        .unwrap_or_default();

      options.css = append_css(options.css.take(), document_css);

      retain_svg(&mut options.images);

      let images = decode_images(
        &self.cache,
        options.images.take().as_deref().unwrap_or_default(),
      );
      let fonts = self.fonts.for_needs(
        &mut options.font_families,
        listed.as_ref(),
        &options.font_scope,
      );
      let render_options = raster_options(&self.cache, &fonts, node, options, images)?;

      Ok(to_value(&NeedsOutput::new(needs(render_options), listed.as_ref())).map_err(map_error)?)
    })
  }

  /// Renders a node tree, or HTML, into a data URL.
  ///
  /// `raw` format is not supported for data URL.
  #[wasm_bindgen(
    js_name = "renderAsDataUrl",
    unchecked_return_type = "Reported<string>"
  )]
  pub fn render_as_data_url(
    &self,
    source: SourceType,
    options: RenderOptionsType,
  ) -> Result<JsValue, JsValue> {
    reported(|| -> Result<_, js_sys::Error> {
      let (node, document_css) = read_source(source.into(), &self.sources)?;
      let mut options: RenderOptions = from_value(options.into()).map_err(map_error)?;

      options.css = append_css(options.css.take(), document_css);

      let Some(format) = options.format.unwrap_or_default().raster(None, None) else {
        return Err(coded_js_error(
          ErrorCode::InvalidInput,
          "Raw format is not supported for data URL",
        ));
      };

      let images = decode_images(&self.cache, options.images.as_deref().unwrap_or_default());
      let fonts = self.fonts.for_render(&options.font_scope);
      let buffer = self.render_internal(&fonts, node, options, images)?;

      Ok(to_data_url(format.content_type(), &buffer))
    })
  }

  /// Reads what every scene of an animation needs fetched before it renders.
  #[wasm_bindgen(js_name = animationNeeds, unchecked_return_type = "Reported<RenderNeeds>")]
  pub fn animation_needs(
    &self,
    options: RenderAnimationOptionsType,
    fonts: Option<ListedFontsType>,
  ) -> Result<JsValue, JsValue> {
    reported(|| -> Result<_, JsValue> {
      let listed = self.fonts.listed(fonts.map(Into::into))?;
      let mut options: RenderAnimationOptions = from_value(options.into()).map_err(map_error)?;

      retain_svg(&mut options.images);

      let fonts = self.fonts.for_needs(
        &mut options.font_families,
        listed.as_ref(),
        &options.font_scope,
      );
      let needs = self
        .animation_scenes(&fonts, options)?
        .into_iter()
        .map(|(options, _)| needs(options))
        .collect::<RenderNeeds>();

      Ok(to_value(&NeedsOutput::new(needs, listed.as_ref())).map_err(map_error)?)
    })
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
      .map(|scene| (scene.node, scene.duration_ms))
      .collect();

    self.job(ImageDocument::animation(scenes, options), plan)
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
      Stepped::Output(rendered, warnings) => {
        let output = match rendered {
          Rendered::Bytes(bytes) => Uint8Array::from(bytes.as_slice()).into(),
          Rendered::Text(text) => JsValue::from(text),
          Rendered::Measured(node) => to_value(&node).map_err(map_error)?,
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
    }

    Ok(outcome.into())
  }

  /// Ends `job`, releasing the font files it leased.
  #[wasm_bindgen(js_name = closeJob)]
  pub fn close_job(&self, job: &RenderJob) {
    job.close();
  }

  /// Renders a sequential animation timeline into a buffer.
  #[wasm_bindgen(
    js_name = renderAnimation,
    unchecked_return_type = "Reported<Uint8Array<ArrayBuffer>>"
  )]
  pub fn render_animation(&self, options: RenderAnimationOptionsType) -> Result<JsValue, JsValue> {
    reported(|| -> Result<_, JsValue> {
      let options: RenderAnimationOptions = from_value(options.into()).map_err(map_error)?;

      if let Some(reason) = options.invalid() {
        return Err(JsValue::from_str(reason));
      }

      let fps = options.fps;
      let format = options
        .format
        .unwrap_or_default()
        .raster(options.quality, options.lossless);
      let fonts = self.fonts.for_render(&options.font_scope);
      let scenes = self
        .animation_scenes(&fonts, options)?
        .into_iter()
        .map(|(options, duration_ms)| {
          SequentialScene::builder()
            .duration_ms(duration_ms)
            .options(options)
            .build()
        })
        .collect::<Vec<_>>();

      let mut buffer = Vec::new();
      write_animation(&scenes, fps, format, &mut buffer).map_err(map_error)?;

      Ok(buffer)
    })
  }
}

impl Renderer {
  /// A job rendering `document` under `plan`.
  fn job(&self, mut document: ImageDocument<JsValue>, plan: JsValue) -> Result<RenderJob, JsValue> {
    let plan: JobPlan = from_value(plan).map_err(map_error)?;
    let job = Job::new(&self.fonts, plan, document.take_images());

    Ok(RenderJob {
      flight: RefCell::new(Some((job, document))),
      fonts: Arc::clone(&self.fonts),
    })
  }

  /// Each scene's render options under `fonts` and how long it shows, its HTML parsed.
  fn animation_scenes<'fonts>(
    &'fonts self,
    fonts: &'fonts Fonts,
    mut options: RenderAnimationOptions,
  ) -> Result<Vec<(takumi_raster::RenderOptions<'fonts>, u32)>, JsValue> {
    let images = decode_images(
      &self.cache,
      options.images.take().as_deref().unwrap_or_default(),
    );
    let Scenes { nodes, css } = Scenes::read(
      take(&mut options.scenes)
        .into_iter()
        .map(|scene| (scene.node, scene.duration_ms)),
      options.css.take(),
      read_source,
    )?;
    let stylesheet = stylesheet(&self.cache, css).map_err(map_error)?;
    let draw = Draw {
      fonts,
      cache: &self.cache,
      stylesheet,
      images,
    };

    Ok(options.frames(nodes, draw).map_err(map_error)?)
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
  flight: RefCell<Option<(Job, ImageDocument<JsValue>)>>,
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
