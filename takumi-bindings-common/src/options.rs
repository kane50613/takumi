//! The render options every image binding reads from JavaScript.

use std::{collections::HashMap, sync::Arc};

use serde::{Deserialize, de::IgnoredAny};
#[cfg(feature = "svg-output")]
use takumi_core::resources::deflate::Deflating;
use takumi_core::{
  Error, Fonts,
  layout::{inline::GraphemeImages, node::Node},
  resources::{cache::Cache, image::ImageSource as DecodedImage},
  style::{CssSource, FontFamily, StyleSheet},
  viewport::{ColorScheme, Viewport},
};
use takumi_raster::{
  AnimatedGifOptions, AnimatedPngOptions, AnimatedWebpOptions, AnimationFormat, DitheringAlgorithm,
  OutputFormat as RasterOutputFormat, Quality, RenderOptions as RasterRenderOptions,
};
#[cfg(feature = "svg-output")]
use takumi_svg::SvgOptions;

use crate::{device_pixel_ratio, input::ImageSource, number, parse_lang, time_ms};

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
  #[serde(default, deserialize_with = "number::time")]
  pub time: Option<i64>,
  /// The images the render looks up by `src`.
  pub images: Option<Vec<ImageSource>>,
  /// The image `src` each grapheme cluster draws as, in place of its glyphs.
  pub grapheme_images: Option<GraphemeImages>,
  /// CSS to apply before rendering.
  pub css: Option<Vec<CssSource>>,
  /// The families the render falls back through, in order.
  pub font_families: Option<Vec<String>>,
  /// The BCP-47 language of the root.
  pub lang: Option<String>,
  /// The scheme `prefers-color-scheme` matches, and the one `light-dark()` picks on elements whose
  /// `color-scheme` lists it.
  pub color_scheme: Option<ColorScheme>,
}

impl RenderOptions {
  /// The viewport the width, height, device pixel ratio, and color scheme describe.
  pub fn viewport(&self) -> Viewport {
    Viewport::new((self.width, self.height))
      .with_device_pixel_ratio(device_pixel_ratio(self.device_pixel_ratio))
      .with_color_scheme(self.color_scheme.unwrap_or_default())
  }

  /// The raster options for drawing `node` under these options.
  pub fn raster<'f>(&self, node: Node, draw: Draw<'f>) -> Result<RasterRenderOptions<'f>, Error> {
    Ok(
      RasterRenderOptions::builder()
        .viewport(self.viewport())
        .draw_debug_border(self.draw_debug_border.unwrap_or_default())
        .dithering(self.dithering.unwrap_or_default())
        .time_ms(time_ms(self.time))
        .font_families(self.font_families.clone().map(FontFamily::from_names))
        .lang(parse_lang(self.lang.as_deref())?)
        .images(draw.images)
        .grapheme_images(self.grapheme_images.clone().unwrap_or_default())
        .cache(draw.cache.clone())
        .stylesheet(draw.stylesheet)
        .fonts(draw.fonts)
        .node(node)
        .build(),
    )
  }

  /// The SVG markup of `node` under these options, which draw at a device pixel ratio of 1, once
  /// the PNG data of its images deflates.
  #[cfg(feature = "svg-output")]
  // Out of line, so takumi-wasm's `svg` chunk takes the SVG writer instead of the image render.
  #[inline(never)]
  pub fn render_svg(&self, node: Node, draw: Draw<'_>) -> Result<Deflating<String>, Error> {
    takumi_svg::render_deflating(
      SvgOptions::builder()
        .viewport(
          Viewport::new((self.width, self.height))
            .with_color_scheme(self.color_scheme.unwrap_or_default()),
        )
        .time_ms(time_ms(self.time))
        .font_families(self.font_families.clone().map(FontFamily::from_names))
        .lang(parse_lang(self.lang.as_deref())?)
        .images(draw.images)
        .grapheme_images(self.grapheme_images.clone().unwrap_or_default())
        .cache(draw.cache.clone())
        .stylesheet(draw.stylesheet)
        .fonts(draw.fonts)
        .node(node)
        .build(),
    )
  }
}

/// What a render draws with besides its options: the fonts, the stylesheet, and the images.
pub struct Draw<'f> {
  pub fonts: &'f Fonts,
  pub cache: &'f Cache,
  pub stylesheet: Arc<StyleSheet>,
  pub images: HashMap<Arc<str>, DecodedImage>,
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
  /// The families the render falls back through, in order.
  pub font_families: Option<Vec<String>>,
  /// The BCP-47 language of the root.
  pub lang: Option<String>,
  /// The scheme `prefers-color-scheme` matches, and the one `light-dark()` picks on elements whose
  /// `color-scheme` lists it.
  pub color_scheme: Option<ColorScheme>,
}

impl<S> RenderAnimationOptions<S> {
  /// The raster options of each scene's node and how long it shows, every frame drawing with
  /// `draw`.
  pub fn frames<'f>(
    &self,
    scenes: Vec<(Node, u32)>,
    draw: Draw<'f>,
  ) -> Result<Vec<(RasterRenderOptions<'f>, u32)>, Error> {
    let viewport = Viewport::new((self.width, self.height))
      .with_device_pixel_ratio(device_pixel_ratio(self.device_pixel_ratio))
      .with_color_scheme(self.color_scheme.unwrap_or_default());
    let font_families = self.font_families.clone().map(FontFamily::from_names);
    let lang = parse_lang(self.lang.as_deref())?;
    let grapheme_images = self.grapheme_images.clone().unwrap_or_default();

    Ok(
      scenes
        .into_iter()
        .map(|(node, duration_ms)| {
          let options = RasterRenderOptions::builder()
            .viewport(viewport)
            .draw_debug_border(self.draw_debug_border.unwrap_or_default())
            .font_families(font_families.clone())
            .lang(lang)
            .images(draw.images.clone())
            .grapheme_images(grapheme_images.clone())
            .cache(draw.cache.clone())
            .stylesheet(Arc::clone(&draw.stylesheet))
            .fonts(draw.fonts)
            .node(node)
            .build();

          (options, duration_ms)
        })
        .collect(),
    )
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
  /// The raster format, `None` for raw pixels. WebP is lossless unless a `quality` is given
  /// without `lossless`, and always lossless on wasm.
  pub fn raster(self, quality: Option<u8>, lossless: Option<bool>) -> Option<RasterOutputFormat> {
    let quality_or_default = || quality.map_or_else(Quality::default, Quality::new);

    Some(match self {
      Self::WebP if webp_lossless(quality, lossless) => RasterOutputFormat::WebPLossless,
      #[cfg(not(target_arch = "wasm32"))]
      Self::WebP => RasterOutputFormat::WebP {
        quality: quality_or_default(),
      },
      #[cfg(target_arch = "wasm32")]
      Self::WebP => RasterOutputFormat::WebPLossless,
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
  /// The raster animation format. WebP is lossless unless a `quality` is given without
  /// `lossless`, and always lossless on wasm.
  pub fn raster(self, quality: Option<u8>, lossless: Option<bool>) -> AnimationFormat {
    match self {
      #[cfg(not(target_arch = "wasm32"))]
      Self::WebP => AnimationFormat::WebP(
        AnimatedWebpOptions::builder()
          .lossless(webp_lossless(quality, lossless))
          .quality(quality.unwrap_or(75))
          .build(),
      ),
      #[cfg(target_arch = "wasm32")]
      Self::WebP => {
        let _ = (quality, lossless);

        AnimationFormat::WebP(AnimatedWebpOptions::default())
      }
      Self::APng => AnimationFormat::Apng(AnimatedPngOptions::default()),
      Self::Gif => AnimationFormat::Gif(AnimatedGifOptions::default()),
    }
  }
}

impl<S> RenderAnimationOptions<S> {
  /// The scenes, and these options without them.
  pub fn take_scenes(self) -> (Vec<S>, RenderAnimationOptions<IgnoredAny>) {
    let Self {
      scenes,
      width,
      height,
      format,
      quality,
      lossless,
      fps,
      draw_debug_border,
      device_pixel_ratio,
      images,
      grapheme_images,
      css,
      font_families,
      lang,
      color_scheme,
    } = self;

    (
      scenes,
      RenderAnimationOptions {
        scenes: Vec::new(),
        width,
        height,
        format,
        quality,
        lossless,
        fps,
        draw_debug_border,
        device_pixel_ratio,
        images,
        grapheme_images,
        css,
        font_families,
        lang,
        color_scheme,
      },
    )
  }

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
  use serde_json::from_str;
  use takumi_core::viewport::ColorScheme;

  use super::RenderOptions;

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
