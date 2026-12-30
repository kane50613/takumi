use crate::{helper::map_error, model::*};
use serde_wasm_bindgen::{from_value, to_value};
use std::mem::take;
use takumi_bindings_common::{
  FontStore,
  input::{ListedFonts, decode_images, retain_svg},
  listed_needs,
  options::{Animation, Image},
  source::{JsSourceCache, read_source},
  source_cache::{ParsedSource, Pass},
  warning::Reporter,
  wasm_renderer,
};
#[cfg(feature = "pdf")]
use takumi_bindings_common::{
  pdf::wasm::{MeasureOptionsType, MeasuredSizeType, PdfOutputType, PdfRenderOptionsType},
  pdf_renderer,
};
use takumi_core::{
  Fonts,
  diagnostics::Warnings,
  resources::{cache::Cache, image::to_data_url},
};
use takumi_raster::{measure, needs};
use wasm_bindgen::prelude::*;

/// Renders node trees and HTML with a shared font registry and resource cache.
#[wasm_bindgen]
pub struct Renderer {
  fonts: FontStore,
  cache: Cache,
  sources: JsSourceCache,
  #[cfg(feature = "pdf")]
  bands: JsSourceCache,
}
#[cfg(not(feature = "pdf"))]
wasm_renderer!(Renderer);
#[cfg(feature = "pdf")]
wasm_renderer!(Renderer, bands);
#[cfg(feature = "pdf")]
pdf_renderer!(Renderer);

#[wasm_bindgen]
impl Renderer {
  /// Renders a node tree, or HTML, into an image buffer.
  #[wasm_bindgen(unchecked_return_type = "Uint8Array<ArrayBuffer>")]
  pub fn render(
    &self,
    source: NodeType,
    options: Option<RenderOptionsType>,
  ) -> Result<Vec<u8>, js_sys::Error> {
    self.image(
      source,
      options.map(Into::into),
      Pass::Render,
      None,
      |image, warnings, _| image.encode(warnings).map_err(map_error),
    )
  }

  /// Renders a node tree, or HTML, into an SVG document string.
  #[wasm_bindgen(js_name = renderSvg)]
  pub fn render_svg(
    &self,
    source: NodeType,
    options: Option<SvgRenderOptionsType>,
  ) -> Result<String, js_sys::Error> {
    self.image(
      source,
      options.map(Into::into),
      Pass::Render,
      None,
      |image, warnings, _| {
        takumi_svg::render(image.svg().map_err(map_error)?, warnings).map_err(map_error)
      },
    )
  }

  /// Measures a node tree, or HTML, and returns layout information.
  #[wasm_bindgen(js_name = measure)]
  pub fn measure(
    &self,
    source: NodeType,
    options: Option<RenderOptionsType>,
  ) -> Result<MeasuredNodeType, js_sys::Error> {
    self.image(
      source,
      options.map(Into::into),
      Pass::Render,
      None,
      |image, warnings, _| {
        let layout = measure(image.raster().map_err(map_error)?, warnings).map_err(map_error)?;
        to_value(&layout).map(Into::into).map_err(map_error)
      },
    )
  }

  /// Reads what a node tree, or HTML, needs fetched before it renders.
  #[wasm_bindgen(js_name = needs)]
  pub fn needs(
    &self,
    source: NodeType,
    options: Option<RenderOptionsType>,
    fonts: Option<ListedFontsType>,
  ) -> Result<RenderNeedsType, js_sys::Error> {
    self.image(
      source,
      options.map(Into::into),
      Pass::Needs,
      fonts,
      |image, warnings, listed| {
        let result = needs(image.raster().map_err(map_error)?, warnings);
        to_value(&listed_needs(result, listed))
          .map(Into::into)
          .map_err(map_error)
      },
    )
  }

  /// Renders a node tree, or HTML, into a data URL.
  ///
  /// `raw` format is not supported for data URL.
  #[wasm_bindgen(js_name = "renderAsDataUrl")]
  pub fn render_as_data_url(
    &self,
    source: NodeType,
    options: RenderOptionsType,
  ) -> Result<String, js_sys::Error> {
    Reporter::from_options(Some(options.as_ref())).run(|warnings| {
      let parsed = read_source(source.into(), &self.sources, Pass::Render, warnings)?;
      let options: RenderOptions = from_value(options.into()).map_err(map_error)?;
      let format = options
        .encoding()
        .ok_or_else(|| js_sys::Error::new("Raw format is not supported for data URL"))?;
      let bytes = self.draw(parsed, options, warnings, None, |image, warnings, _| {
        image.encode(warnings).map_err(map_error)
      })?;
      Ok(to_data_url(format.content_type(), &bytes))
    })
  }

  /// Reads what every scene of an animation needs fetched before it renders.
  #[wasm_bindgen(js_name = animationNeeds)]
  pub fn animation_needs(
    &self,
    options: RenderAnimationOptionsType,
    fonts: Option<ListedFontsType>,
  ) -> Result<RenderNeedsType, JsValue> {
    Reporter::from_options(Some(options.as_ref())).run(|warnings| {
      let listed = self.fonts.listed(fonts.map(Into::into))?;
      let mut options: RenderAnimationOptions = from_value(options.into()).map_err(map_error)?;
      retain_svg(&mut options.images);
      let fonts = self.fonts.for_needs(
        &mut options.font_families,
        listed.as_ref(),
        &options.font_scope,
      );
      let result = self.animation(&fonts, options, warnings)?.needs(warnings);
      Ok(
        to_value(&listed_needs(result, listed.as_ref()))
          .map_err(map_error)?
          .into(),
      )
    })
  }
  /// Renders a sequential animation timeline into a buffer.
  #[wasm_bindgen(js_name = renderAnimation, unchecked_return_type = "Uint8Array<ArrayBuffer>")]
  pub fn render_animation(&self, options: RenderAnimationOptionsType) -> Result<Vec<u8>, JsValue> {
    Reporter::from_options(Some(options.as_ref())).run(|warnings| {
      let options: RenderAnimationOptions = from_value(options.into()).map_err(map_error)?;
      if let Some(reason) = options.invalid() {
        return Err(JsValue::from_str(reason));
      }
      let fonts = self.fonts.for_render(&options.font_scope);
      Ok(
        self
          .animation(&fonts, options, warnings)?
          .encode(warnings)
          .map_err(map_error)?,
      )
    })
  }
}

impl Renderer {
  fn image<T>(
    &self,
    source: NodeType,
    options: Option<JsValue>,
    pass: Pass,
    fonts: Option<ListedFontsType>,
    run: impl FnOnce(Image<'_>, &Warnings, Option<&ListedFonts>) -> Result<T, js_sys::Error>,
  ) -> Result<T, js_sys::Error> {
    Reporter::from_options(options.as_ref()).run(|warnings| {
      let listed = self.fonts.listed(fonts.map(Into::into))?;
      let parsed = read_source(source.into(), &self.sources, pass, warnings)?;
      let mut options: RenderOptions = options
        .map(from_value)
        .transpose()
        .map_err(map_error)?
        .unwrap_or_default();
      if pass == Pass::Needs {
        retain_svg(&mut options.images);
      }
      self.draw(parsed, options, warnings, listed.as_ref(), run)
    })
  }

  fn draw<T>(
    &self,
    (node, css): ParsedSource,
    mut options: RenderOptions,
    warnings: &Warnings,
    listed: Option<&ListedFonts>,
    run: impl FnOnce(Image<'_>, &Warnings, Option<&ListedFonts>) -> Result<T, js_sys::Error>,
  ) -> Result<T, js_sys::Error> {
    let images = decode_images(
      warnings,
      &self.cache,
      &options.images.take().unwrap_or_default(),
    );
    let fonts = self
      .fonts
      .for_needs(&mut options.font_families, listed, &options.font_scope);
    let stylesheet = options
      .stylesheet(&self.cache, css, warnings)
      .map_err(map_error)?;
    let image = Image {
      options,
      node,
      fonts: &fonts,
      cache: &self.cache,
      stylesheet,
      images,
    };
    run(image, warnings, listed)
  }

  fn animation<'f>(
    &self,
    fonts: &'f Fonts,
    mut options: RenderAnimationOptions,
    warnings: &Warnings,
  ) -> Result<Animation<'f>, js_sys::Error> {
    let scenes = take(&mut options.scenes)
      .into_iter()
      .map(|scene| (scene.node, scene.duration_ms));
    options.animation(
      fonts,
      &self.cache,
      warnings,
      scenes,
      |source| read_source(source, &JsSourceCache::default(), Pass::Render, warnings),
      map_error,
    )
  }
}
