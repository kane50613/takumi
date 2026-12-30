//! The render options every image binding reads from JavaScript.

use std::{collections::HashMap, sync::Arc};

use serde::Deserialize;
use takumi_core::{
  Error, Fonts,
  diagnostics::Warnings,
  keyframes::deserialize_optional_keyframes,
  layout::needs::RenderNeeds,
  layout::{inline::GraphemeImages, node::Node},
  resources::{cache::Cache, image::ImageSource as DecodedImage},
  style::{CssSource, CssSourceError, FontFamily, KeyframesRule, StyleSheet},
  viewport::{ColorScheme, DEFAULT_DEVICE_PIXEL_RATIO, Viewport},
};
use takumi_raster::{
  AnimatedGifOptions, AnimatedPngOptions, AnimatedWebpOptions, AnimationFormat, DitheringAlgorithm,
  OutputFormat as RasterOutputFormat, Quality, RenderOptions as RasterRenderOptions,
  SequentialScene, needs, render, write_animation, write_image,
};

use crate::{
  FontScope, append_css, css_or_stylesheets, device_pixel_ratio, input::ImageSource,
  input::decode_images, number, parse_lang, source_cache::ParsedSource, stylesheet, time_ms,
};

/// Options for rendering an image or an SVG document.
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RenderOptions {
  /// The width of the image in pixels.
  #[serde(default, deserialize_with = "number::optional_width")]
  pub width: Option<u32>,
  /// The height of the image in pixels.
  #[serde(default, deserialize_with = "number::optional_height")]
  pub height: Option<u32>,
  /// The output image format.
  pub format: Option<OutputFormat>,
  /// The quality of lossy formats, 0 to 100.
  #[serde(default, deserialize_with = "number::quality")]
  pub quality: Option<u8>,
  /// Whether WebP encodes losslessly.
  pub lossless: Option<bool>,
  /// Whether to draw debug borders.
  pub draw_debug_border: Option<bool>,
  /// The device pixel ratio.
  pub device_pixel_ratio: Option<f32>,
  /// Dithering for gradient fills.
  pub dithering: Option<DitheringAlgorithm>,
  /// The animation timeline time in milliseconds.
  #[serde(default, deserialize_with = "number::time_ms")]
  pub time_ms: Option<i64>,
  /// The images the render looks up by `src`.
  pub images: Option<Vec<ImageSource>>,
  /// The image `src` each grapheme cluster draws as, in place of its glyphs.
  pub grapheme_images: Option<GraphemeImages>,
  /// CSS to apply before rendering.
  pub css: Option<Vec<CssSource>>,
  /// Deprecated alias of `css`.
  pub stylesheets: Option<Vec<String>>,
  /// Deprecated top-level keyframes.
  #[serde(default, deserialize_with = "deserialize_optional_keyframes")]
  pub keyframes: Option<Vec<KeyframesRule>>,
  /// The families the render falls back through, in order.
  pub font_families: Option<Vec<String>>,
  /// The fonts the render lists and the ones that failed.
  #[serde(default)]
  pub font_scope: FontScope,
  /// The BCP-47 language of the root.
  pub lang: Option<String>,
  /// The scheme `prefers-color-scheme` matches, and the one `light-dark()` picks on elements whose
  /// `color-scheme` lists it.
  pub color_scheme: Option<ColorScheme>,
}

impl RenderOptions {
  pub fn stylesheet(
    &mut self,
    cache: &Cache,
    document: Vec<String>,
  ) -> Result<Arc<StyleSheet>, CssSourceError> {
    let css = css_or_stylesheets(self.css.take(), self.stylesheets.take());
    stylesheet(
      cache,
      append_css(css, document),
      self.keyframes.take().unwrap_or_default(),
    )
  }

  pub fn encoding(&self) -> Option<RasterOutputFormat> {
    self
      .format
      .unwrap_or_default()
      .raster(self.quality, self.lossless)
  }

  /// The viewport the width, height, device pixel ratio, and color scheme describe.
  pub fn viewport(&self) -> Viewport {
    Viewport::new((self.width, self.height))
      .with_device_pixel_ratio(device_pixel_ratio(self.device_pixel_ratio))
      .with_color_scheme(self.color_scheme.unwrap_or_default())
  }
}
/// A parsed source and its resources for one layout or render.
pub struct Image<'f> {
  pub options: RenderOptions,
  pub node: Node,
  pub fonts: &'f Fonts,
  pub cache: &'f Cache,
  pub stylesheet: Arc<StyleSheet>,
  pub images: HashMap<Arc<str>, DecodedImage>,
  /// What reading the source warned of, which the render adds to.
  pub warnings: Warnings,
}

impl<'f> Image<'f> {
  pub fn encode(self) -> Result<Vec<u8>, Error> {
    let format = self.options.encoding();
    let image = render(self.raster()?)?;
    let Some(format) = format else {
      return Ok(image.into_raw());
    };
    let mut bytes = Vec::new();
    write_image(&image, &mut bytes, format)?;
    Ok(bytes)
  }
  /// The raster options for drawing the source under these options.
  pub fn raster(self) -> Result<RasterRenderOptions<'f>, Error> {
    let mut options = RasterRenderOptions::builder()
      .viewport(self.options.viewport())
      .draw_debug_border(self.options.draw_debug_border.unwrap_or_default())
      .dithering(self.options.dithering.unwrap_or_default())
      .time_ms(time_ms(self.options.time_ms))
      .font_families(self.options.font_families.map(FontFamily::from_names))
      .lang(parse_lang(self.options.lang.as_deref())?)
      .images(self.images)
      .grapheme_images(self.options.grapheme_images.unwrap_or_default())
      .cache(self.cache.clone())
      .stylesheet(self.stylesheet)
      .fonts(self.fonts)
      .node(self.node)
      .build();

    options.warnings = self.warnings;
    Ok(options)
  }

  /// The options for drawing the source as SVG, which has a device pixel ratio of 1.
  pub fn svg(self) -> Result<RasterRenderOptions<'f>, Error> {
    let mut options = self.raster()?;

    options.viewport.device_pixel_ratio = DEFAULT_DEVICE_PIXEL_RATIO;
    Ok(options)
  }
}

/// Options for rendering an animation whose scenes each binding reads as `S`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderAnimationOptions<S> {
  /// The scenes to render in order.
  pub scenes: Vec<S>,
  /// The width of each frame in pixels.
  #[serde(deserialize_with = "number::width")]
  pub width: u32,
  /// The height of each frame in pixels.
  #[serde(deserialize_with = "number::height")]
  pub height: u32,
  /// The output animation format.
  pub format: Option<AnimationOutputFormat>,
  /// The quality of lossy WebP, 0 to 100.
  #[serde(default, deserialize_with = "number::quality")]
  pub quality: Option<u8>,
  /// Whether WebP encodes losslessly.
  pub lossless: Option<bool>,
  /// Frames per second for timeline sampling.
  #[serde(deserialize_with = "number::fps")]
  pub fps: u32,
  /// Whether to draw debug borders.
  pub draw_debug_border: Option<bool>,
  /// The device pixel ratio.
  pub device_pixel_ratio: Option<f32>,
  /// The images the render looks up by `src`.
  pub images: Option<Vec<ImageSource>>,
  /// The image `src` each grapheme cluster draws as, in place of its glyphs.
  pub grapheme_images: Option<GraphemeImages>,
  /// CSS to apply before rendering.
  pub css: Option<Vec<CssSource>>,
  /// Deprecated alias of `css`.
  pub stylesheets: Option<Vec<String>>,
  /// Deprecated top-level keyframes.
  #[serde(default, deserialize_with = "deserialize_optional_keyframes")]
  pub keyframes: Option<Vec<KeyframesRule>>,
  /// The families the render falls back through, in order.
  pub font_families: Option<Vec<String>>,
  /// The fonts the render lists and the ones that failed.
  #[serde(default)]
  pub font_scope: FontScope,
  /// The BCP-47 language of the root.
  pub lang: Option<String>,
  /// The scheme `prefers-color-scheme` matches, and the one `light-dark()` picks on elements whose
  /// `color-scheme` lists it.
  pub color_scheme: Option<ColorScheme>,
}

pub struct Animation<'f> {
  frames: Vec<(RasterRenderOptions<'f>, u32)>,
  fps: u32,
  format: AnimationFormat,
  warnings: Warnings,
}

impl Animation<'_> {
  pub fn needs(self) -> RenderNeeds {
    self
      .frames
      .into_iter()
      .map(|(options, _)| needs(options))
      .collect()
  }

  pub fn encode(self) -> Result<Vec<u8>, Error> {
    let scenes = self
      .frames
      .into_iter()
      .map(|(options, duration_ms)| {
        SequentialScene::builder()
          .duration_ms(duration_ms)
          .options(options)
          .build()
      })
      .collect::<Vec<_>>();
    let mut bytes = Vec::new();
    write_animation(&scenes, self.fps, self.format, &mut bytes, &self.warnings)?;
    Ok(bytes)
  }
}

impl<S> RenderAnimationOptions<S> {
  /// Decode images before reading scene trees. Each HTML scene contributes to the same stylesheet.
  pub fn animation<'f, T, E>(
    &mut self,
    fonts: &'f Fonts,
    cache: &Cache,
    warnings: &Warnings,
    scenes: impl IntoIterator<Item = (T, u32)>,
    read: impl Fn(T) -> Result<ParsedSource, E>,
    error: impl Fn(String) -> E,
  ) -> Result<Animation<'f>, E> {
    let images = Arc::new(decode_images(
      warnings,
      cache,
      &self.images.take().unwrap_or_default(),
    ));
    let mut document = Vec::new();
    let nodes = scenes
      .into_iter()
      .map(|(source, duration)| {
        let (node, css) = read(source)?;
        document.extend(css);
        Ok((node, duration))
      })
      .collect::<Result<Vec<_>, E>>()?;
    let css = css_or_stylesheets(self.css.take(), self.stylesheets.take());
    let sheet = stylesheet(
      cache,
      append_css(css, document),
      self.keyframes.take().unwrap_or_default(),
    )
    .map_err(|e| error(e.to_string()))?;
    let viewport = Viewport::new((self.width, self.height))
      .with_device_pixel_ratio(device_pixel_ratio(self.device_pixel_ratio))
      .with_color_scheme(self.color_scheme.unwrap_or_default());
    let font_families = self.font_families.take().map(FontFamily::from_names);
    let lang = parse_lang(self.lang.as_deref()).map_err(|e| error(e.to_string()))?;
    let grapheme_images = self.grapheme_images.take().unwrap_or_default();
    let frames = nodes
      .into_iter()
      .map(|(node, duration)| {
        let mut options = RasterRenderOptions::builder()
          .viewport(viewport)
          .draw_debug_border(self.draw_debug_border.unwrap_or_default())
          .font_families(font_families.clone())
          .lang(lang)
          .grapheme_images(grapheme_images.clone())
          .cache(cache.clone())
          .stylesheet(Arc::clone(&sheet))
          .fonts(fonts)
          .node(node)
          .build();

        options.images = Arc::clone(&images);
        options.warnings = warnings.clone();
        (options, duration)
      })
      .collect();
    Ok(Animation {
      frames,
      fps: self.fps,
      format: self
        .format
        .unwrap_or_default()
        .raster(self.quality, self.lossless),
      warnings: warnings.clone(),
    })
  }
}

/// Output format for static images.
#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum OutputFormat {
  /// WebP format.
  WebP,
  /// PNG format.
  #[default]
  Png,
  /// JPEG format.
  Jpeg,
  /// ICO format.
  Ico,
  /// Raw pixels.
  Raw,
}

impl OutputFormat {
  /// The raster format, `None` for raw pixels. WebP defaults to lossless.
  /// An explicit `lossless` takes precedence over `quality`.
  pub fn raster(self, quality: Option<u8>, lossless: Option<bool>) -> Option<RasterOutputFormat> {
    let quality_or_default = || quality.map_or_else(Quality::default, Quality::new);

    Some(match self {
      Self::WebP if webp_lossless(quality, lossless) => RasterOutputFormat::WebPLossless,
      Self::WebP => RasterOutputFormat::WebP {
        quality: quality_or_default(),
      },
      Self::Png => RasterOutputFormat::Png,
      Self::Jpeg => RasterOutputFormat::Jpeg {
        quality: quality_or_default(),
      },
      Self::Ico => RasterOutputFormat::Ico,
      Self::Raw => return None,
    })
  }
}

/// Whether WebP encodes losslessly: when asked to, or when no `quality` is given.
pub fn webp_lossless(quality: Option<u8>, lossless: Option<bool>) -> bool {
  lossless.unwrap_or(quality.is_none())
}

/// Output format for animated images.
#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum AnimationOutputFormat {
  /// Animated WebP.
  #[default]
  WebP,
  /// Animated PNG.
  APng,
  /// Animated GIF.
  Gif,
}

impl AnimationOutputFormat {
  /// The raster animation format. WebP defaults to lossless.
  /// An explicit `lossless` takes precedence over `quality`.
  pub fn raster(self, quality: Option<u8>, lossless: Option<bool>) -> AnimationFormat {
    match self {
      Self::WebP => AnimationFormat::WebP(
        AnimatedWebpOptions::builder()
          .lossless(webp_lossless(quality, lossless))
          .quality(quality.unwrap_or(75))
          .build(),
      ),
      Self::APng => AnimationFormat::Apng(AnimatedPngOptions::default()),
      Self::Gif => AnimationFormat::Gif(AnimatedGifOptions::default()),
    }
  }
}

impl<S> RenderAnimationOptions<S> {
  /// Why the animation cannot render, if it cannot.
  pub fn invalid(&self) -> Option<&'static str> {
    if self.scenes.is_empty() {
      return Some("Expected at least one animation scene");
    }

    (self.fps == 0).then_some("Expected fps to be greater than 0")
  }
}

#[cfg(test)]
mod tests {
  use std::{convert::identity, sync::Arc};

  use serde::de::IgnoredAny;
  use serde_json::from_str;
  use takumi_core::{
    Cache, Fonts, diagnostics::Warnings, layout::node::Node, viewport::ColorScheme,
  };

  use super::{RenderAnimationOptions, RenderOptions};

  #[test]
  fn scenes_share_the_images() {
    let mut options: RenderAnimationOptions<IgnoredAny> =
      from_str(r#"{"scenes":[],"width":1,"height":1,"fps":1}"#).unwrap();
    let fonts = Fonts::default();
    let animation = options
      .animation(
        &fonts,
        &Cache::default(),
        &Warnings::empty(),
        [("a", 1), ("b", 1)],
        |text| Ok((Node::text(text), Vec::new())),
        identity,
      )
      .unwrap();
    let [(first, _), (second, _)] = animation.frames.as_slice() else {
      panic!("two scenes make two frames");
    };

    assert!(Arc::ptr_eq(&first.images, &second.images));
  }

  #[test]
  fn color_scheme_reaches_the_viewport() {
    let light: RenderOptions = from_str("{}").unwrap();
    let dark: RenderOptions = from_str(r#"{"colorScheme":"dark"}"#).unwrap();

    assert_eq!(light.viewport().color_scheme, ColorScheme::Light);
    assert_eq!(dark.viewport().color_scheme, ColorScheme::Dark);
  }

  #[test]
  fn a_null_color_scheme_is_light() {
    let options: RenderOptions = from_str(r#"{"colorScheme":null}"#).unwrap();

    assert_eq!(options.viewport().color_scheme, ColorScheme::Light);
  }

  #[test]
  fn color_scheme_rejects_an_unknown_scheme() {
    assert!(from_str::<RenderOptions>(r#"{"colorScheme":"sepia"}"#).is_err());
  }
}
