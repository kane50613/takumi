//! The main renderer for Takumi image rendering engine.

use std::{collections::HashMap, mem::take, sync::Arc};

use serde_wasm_bindgen::{from_value, to_value};
use takumi_bindings_common::{
  FontStore, NeedsOutput, Scenes, append_css, css_or_stylesheets,
  input::{decode_images, retain_svg},
  options::Draw,
  source::{JsSourceCache, read_source},
  source_cache::Pass,
  stylesheet,
  warning::Reporter,
  wasm_renderer,
};
use takumi_core::{
  Fonts,
  diagnostics::Warnings,
  layout::{needs::RenderNeeds, node::Node},
  resources::{
    cache::Cache,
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
  fonts: FontStore,
  cache: Cache,
  sources: JsSourceCache,
}

fn raster_options<'fonts>(
  warnings: &Warnings,
  cache: &'fonts Cache,
  fonts: &'fonts Fonts,
  node: Node,
  mut options: RenderOptions,
  images: HashMap<Arc<str>, LoadedImageSource>,
) -> Result<takumi_raster::RenderOptions<'fonts>, js_sys::Error> {
  let stylesheet = stylesheet(
    warnings,
    cache,
    css_or_stylesheets(options.css.take(), options.stylesheets.take()),
    options.keyframes.take().unwrap_or_default(),
  )
  .map_err(map_error)?;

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

wasm_renderer!(Renderer);

#[wasm_bindgen]
impl Renderer {
  /// Renders a node tree, or HTML, into an image buffer.
  #[wasm_bindgen(unchecked_return_type = "Uint8Array<ArrayBuffer>")]
  pub fn render(
    &self,
    source: SourceType,
    options: Option<RenderOptionsType>,
  ) -> Result<Vec<u8>, JsValue> {
    Reporter::from_options(options.as_ref().map(AsRef::as_ref)).run(|warnings| {
      let (node, document_css) = read_source(source.into(), &self.sources, Pass::Render, warnings)?;
      let mut options: RenderOptions = options
        .map(|options| from_value(options.into()).map_err(map_error))
        .transpose()?
        .unwrap_or_default();

      options.css = append_css(
        css_or_stylesheets(options.css.take(), options.stylesheets.take()),
        document_css,
      );

      let images = decode_images(
        warnings,
        &self.cache,
        options.images.as_deref().unwrap_or_default(),
      );
      let fonts = self.fonts.for_render(&options.font_scope);
      self.render_internal(warnings, &fonts, node, options, images)
    })
  }

  fn render_internal(
    &self,
    warnings: &Warnings,
    fonts: &Fonts,
    node: Node,
    options: RenderOptions,
    images: HashMap<Arc<str>, LoadedImageSource>,
  ) -> Result<Vec<u8>, JsValue> {
    let format = options
      .format
      .unwrap_or_default()
      .raster(options.quality, options.lossless);
    let render_options = raster_options(warnings, &self.cache, fonts, node, options, images)?;
    let image = render(render_options, warnings).map_err(map_error)?;
    let Some(format) = format else {
      return Ok(image.into_raw());
    };
    let mut buffer = Vec::new();

    write_image(&image, &mut buffer, format).map_err(map_error)?;

    Ok(buffer)
  }

  /// Renders a node tree, or HTML, into an SVG document string.
  #[wasm_bindgen(js_name = renderSvg)]
  pub fn render_svg(
    &self,
    source: SourceType,
    options: Option<SvgRenderOptionsType>,
  ) -> Result<String, JsValue> {
    Reporter::from_options(options.as_ref().map(AsRef::as_ref)).run(|warnings| {
      let (node, document_css) = read_source(source.into(), &self.sources, Pass::Render, warnings)?;
      let mut options: RenderOptions = options
        .map(|options| from_value(options.into()).map_err(map_error))
        .transpose()?
        .unwrap_or_default();

      options.css = append_css(
        css_or_stylesheets(options.css.take(), options.stylesheets.take()),
        document_css,
      );

      let images = decode_images(
        warnings,
        &self.cache,
        options.images.take().as_deref().unwrap_or_default(),
      );
      let stylesheet = stylesheet(
        warnings,
        &self.cache,
        options.css.take(),
        options.keyframes.take().unwrap_or_default(),
      )
      .map_err(map_error)?;
      let fonts = self.fonts.for_render(&options.font_scope);
      let draw = Draw {
        fonts: &fonts,
        cache: &self.cache,
        stylesheet,
        images,
      };
      let svg = takumi_svg::render(options.svg(node, draw).map_err(map_error)?, warnings)
        .map_err(map_error)?;

      Ok(svg)
    })
  }

  /// Measures a node tree, or HTML, and returns layout information.
  #[wasm_bindgen(js_name = measure)]
  pub fn measure(
    &self,
    source: SourceType,
    options: Option<RenderOptionsType>,
  ) -> Result<MeasuredNodeType, JsValue> {
    Reporter::from_options(options.as_ref().map(AsRef::as_ref)).run(|warnings| {
      let (node, document_css) = read_source(source.into(), &self.sources, Pass::Render, warnings)?;
      let mut options: RenderOptions = options
        .map(|options| from_value(options.into()).map_err(map_error))
        .transpose()?
        .unwrap_or_default();

      options.css = append_css(
        css_or_stylesheets(options.css.take(), options.stylesheets.take()),
        document_css,
      );

      let images = decode_images(
        warnings,
        &self.cache,
        options.images.as_deref().unwrap_or_default(),
      );

      let fonts = self.fonts.for_render(&options.font_scope);
      let render_options = raster_options(warnings, &self.cache, &fonts, node, options, images)?;

      let layout = measure(render_options, warnings).map_err(map_error)?;

      Ok(to_value(&layout).map_err(map_error)?.into())
    })
  }

  /// Reads what a node tree, or HTML, needs fetched before it renders.
  #[wasm_bindgen(js_name = needs)]
  pub fn needs(
    &self,
    source: SourceType,
    options: Option<RenderOptionsType>,
    fonts: Option<ListedFontsType>,
  ) -> Result<RenderNeedsType, JsValue> {
    Reporter::from_options(options.as_ref().map(AsRef::as_ref)).run(|warnings| {
      let listed = self.fonts.listed(fonts.map(Into::into))?;
      let (node, document_css) = read_source(source.into(), &self.sources, Pass::Needs, warnings)?;
      let mut options: RenderOptions = options
        .map(|options| from_value(options.into()).map_err(map_error))
        .transpose()?
        .unwrap_or_default();

      options.css = append_css(
        css_or_stylesheets(options.css.take(), options.stylesheets.take()),
        document_css,
      );

      retain_svg(&mut options.images);

      let images = decode_images(
        warnings,
        &self.cache,
        options.images.take().as_deref().unwrap_or_default(),
      );
      let fonts = self.fonts.for_needs(
        &mut options.font_families,
        listed.as_ref(),
        &options.font_scope,
      );
      let render_options = raster_options(warnings, &self.cache, &fonts, node, options, images)?;

      Ok(
        to_value(&NeedsOutput::new(
          needs(render_options, warnings),
          listed.as_ref(),
        ))
        .map_err(map_error)?
        .into(),
      )
    })
  }

  /// Renders a node tree, or HTML, into a data URL.
  ///
  /// `raw` format is not supported for data URL.
  #[wasm_bindgen(js_name = "renderAsDataUrl")]
  pub fn render_as_data_url(
    &self,
    source: SourceType,
    options: RenderOptionsType,
  ) -> Result<String, js_sys::Error> {
    Reporter::from_options(Some(options.as_ref())).run(|warnings| {
      let (node, document_css) = read_source(source.into(), &self.sources, Pass::Render, warnings)?;
      let mut options: RenderOptions = from_value(options.into()).map_err(map_error)?;

      options.css = append_css(
        css_or_stylesheets(options.css.take(), options.stylesheets.take()),
        document_css,
      );

      let Some(format) = options.format.unwrap_or_default().raster(None, None) else {
        return Err(js_sys::Error::new(
          "Raw format is not supported for data URL",
        ));
      };

      let images = decode_images(
        warnings,
        &self.cache,
        options.images.as_deref().unwrap_or_default(),
      );
      let fonts = self.fonts.for_render(&options.font_scope);
      let buffer = self.render_internal(warnings, &fonts, node, options, images)?;

      Ok(to_data_url(format.content_type(), &buffer))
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
      let needs = self
        .animation_scenes(&fonts, options, warnings)?
        .into_iter()
        .map(|(options, _)| needs(options, warnings))
        .collect::<RenderNeeds>();

      Ok(
        to_value(&NeedsOutput::new(needs, listed.as_ref()))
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

      let fps = options.fps;
      let format = options
        .format
        .unwrap_or_default()
        .raster(options.quality, options.lossless);
      let fonts = self.fonts.for_render(&options.font_scope);
      let scenes = self
        .animation_scenes(&fonts, options, warnings)?
        .into_iter()
        .map(|(options, duration_ms)| {
          SequentialScene::builder()
            .duration_ms(duration_ms)
            .options(options)
            .build()
        })
        .collect::<Vec<_>>();

      let mut buffer = Vec::new();
      write_animation(&scenes, fps, format, &mut buffer, warnings).map_err(map_error)?;

      Ok(buffer)
    })
  }
}

impl Renderer {
  /// Each scene's render options under `fonts` and how long it shows, its HTML parsed.
  fn animation_scenes<'fonts>(
    &'fonts self,
    fonts: &'fonts Fonts,
    mut options: RenderAnimationOptions,
    warnings: &Warnings,
  ) -> Result<Vec<(takumi_raster::RenderOptions<'fonts>, u32)>, JsValue> {
    let images = decode_images(
      warnings,
      &self.cache,
      options.images.take().as_deref().unwrap_or_default(),
    );
    let Scenes { nodes, css } = Scenes::read(
      take(&mut options.scenes)
        .into_iter()
        .map(|scene| (scene.node, scene.duration_ms)),
      css_or_stylesheets(options.css.take(), options.stylesheets.take()),
      |source, cache, pass| read_source(source, cache, pass, warnings),
    )?;
    let stylesheet = stylesheet(
      warnings,
      &self.cache,
      css,
      options.keyframes.take().unwrap_or_default(),
    )
    .map_err(map_error)?;
    let draw = Draw {
      fonts,
      cache: &self.cache,
      stylesheet,
      images,
    };

    Ok(options.frames(nodes, draw).map_err(map_error)?)
  }
}
