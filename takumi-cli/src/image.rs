//! Image, animated image, video, and contact sheet rendering.

use std::error::Error;

use clap::ValueEnum;
use takumi::{
  prelude::{Bitmap, ColorScheme, Error as RenderError, OutputFormat, Quality, Viewport},
  unstable::{raster::render_scene, svg::PageSvg},
  write_image,
};
use takumi_core::{
  layout::omissions, paint_tree::paint_scene, resources::image::MAX_RASTER_PIXELS, scene::Scene,
};

use crate::{
  animation::{
    AnimationOptions, AnimationOutput, BuiltinAnimationFormat, ffmpeg::VideoFormat,
    render_animation_output, render_sheet_bitmap, timeline::inspect_boxes,
  },
  input::svg_attr,
  product::{Files, Loaded, Media, Rendered},
  selector::ElementSelector,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
  Image(ImageFormat),
  Animated(AnimationOutput),
  Pdf,
}

impl Format {
  pub(crate) const PNG: Self = Self::Image(ImageFormat::Png);

  pub(crate) fn parse(value: &str) -> Result<Self, String> {
    match value.to_ascii_lowercase().as_str() {
      "png" => Ok(Self::Image(ImageFormat::Png)),
      "jpeg" | "jpg" => Ok(Self::Image(ImageFormat::Jpeg)),
      "webp" => Ok(Self::Image(ImageFormat::Webp)),
      "svg" => Ok(Self::Image(ImageFormat::Svg)),
      "gif" => Ok(Self::Animated(AnimationOutput::Builtin(
        BuiltinAnimationFormat::Gif,
      ))),
      "apng" => Ok(Self::Animated(AnimationOutput::Builtin(
        BuiltinAnimationFormat::Apng,
      ))),
      "mp4" => Ok(Self::Animated(AnimationOutput::Video(VideoFormat::Mp4))),
      "webm" => Ok(Self::Animated(AnimationOutput::Video(VideoFormat::Webm))),
      "mov" => Ok(Self::Animated(AnimationOutput::Video(VideoFormat::Mov))),
      "pdf" => Ok(Self::Pdf),
      _ => Err(format!(
        "`{value}` is not a format takumi writes. Use png, jpg, webp, svg, gif, apng, mp4, webm, mov, or pdf."
      )),
    }
  }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ImageFormat {
  Png,
  Jpeg,
  Webp,
  Svg,
}

impl ImageFormat {
  pub(crate) fn raster_format(self, quality: Option<u8>) -> Option<OutputFormat> {
    match (self, quality.map(Quality::new)) {
      (Self::Svg, _) => None,
      (Self::Png, _) => Some(OutputFormat::Png),
      (Self::Jpeg, quality) => Some(OutputFormat::Jpeg {
        quality: quality.unwrap_or_default(),
      }),
      (Self::Webp, Some(quality)) => Some(OutputFormat::WebP { quality }),
      (Self::Webp, None) => Some(OutputFormat::WebPLossless),
    }
  }
}

pub(crate) fn warn_uncovered_characters(uncovered: impl IntoIterator<Item = char>) {
  let named = uncovered
    .into_iter()
    .map(|character| format!("{character} (U+{:04X})", character as u32))
    .collect::<Vec<_>>()
    .join(", ");

  if !named.is_empty() {
    log::warn!(
      target: "takumi::render",
      "no font draws {named}, so each shows as an empty box. Pass a font that does with `--font`, or check the `font-family` of that text."
    );
  }
}

/// The viewport a product lays the document out in.
#[derive(clap::Args)]
pub(crate) struct ViewportArgs {
  #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
  pub(crate) width: Option<u32>,

  #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
  pub(crate) height: Option<u32>,

  #[arg(long, default_value_t = 1.0, value_parser = parse_device_pixel_ratio)]
  pub(crate) dpr: f32,

  #[arg(long, value_enum, default_value_t = ColorSchemeArg::Light)]
  pub(crate) color_scheme: ColorSchemeArg,
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum ColorSchemeArg {
  Light,
  Dark,
}

impl From<ColorSchemeArg> for ColorScheme {
  fn from(scheme: ColorSchemeArg) -> Self {
    match scheme {
      ColorSchemeArg::Light => Self::Light,
      ColorSchemeArg::Dark => Self::Dark,
    }
  }
}

impl ViewportArgs {
  pub(crate) fn device_viewport(&self) -> Viewport {
    self.viewport_with_width(self.width.unwrap_or(1200))
  }

  pub(crate) fn viewport_with_width(&self, width: u32) -> Viewport {
    let device_pixels = |css_pixels: u32| {
      (f64::from(css_pixels) * f64::from(self.dpr))
        .round()
        .clamp(1.0, f64::from(u32::MAX)) as u32
    };

    Viewport::new((device_pixels(width), self.height.map(device_pixels)))
      .with_device_pixel_ratio(self.dpr)
      .with_color_scheme(self.color_scheme.into())
  }
}

fn parse_device_pixel_ratio(value: &str) -> Result<f32, String> {
  value
    .parse::<f32>()
    .ok()
    .filter(|ratio| ratio.is_finite() && *ratio > 0.0)
    .ok_or_else(|| {
      format!("`{value}` is not a device pixel ratio. Use a number above 0, such as 2.")
    })
}

pub(crate) fn render_image(
  files: Files,
  viewport_args: &ViewportArgs,
  quality: Option<u8>,
  selector: Option<ElementSelector>,
  at_ms: Option<u64>,
  format: ImageFormat,
  deny_warnings: bool,
) -> Result<(), Box<dyn Error>> {
  files.run(
    |input| {
      let width = viewport_args.width.or(input.svg_width).unwrap_or(1200);
      Media::Screen(viewport_args.viewport_with_width(width))
    },
    deny_warnings,
    format == ImageFormat::Svg,
    false,
    |loaded, media| {
      let Media::Screen(viewport) = media else {
        unreachable!()
      };
      draw_image(loaded, *viewport, quality, selector.as_ref(), at_ms, format)
    },
  )
}

pub(crate) fn render_animation(
  files: Files,
  viewport_args: &ViewportArgs,
  options: AnimationOptions,
  format: AnimationOutput,
  deny_warnings: bool,
) -> Result<(), Box<dyn Error>> {
  files.run_streaming(
    |input| {
      let width = viewport_args.width.or(input.svg_width).unwrap_or(1200);
      Media::Screen(viewport_args.viewport_with_width(width))
    },
    deny_warnings,
    |loaded, media, output| {
      let Media::Screen(viewport) = media else {
        unreachable!()
      };
      render_animation_output(loaded, *viewport, format, options, output, deny_warnings)
    },
  )
}

pub(crate) fn render_sheet(
  files: Files,
  viewport_args: &ViewportArgs,
  options: AnimationOptions,
  count: u32,
  format: ImageFormat,
  deny_warnings: bool,
) -> Result<(), Box<dyn Error>> {
  files.run(
    |input| {
      let width = viewport_args.width.or(input.svg_width).unwrap_or(1200);
      Media::Screen(viewport_args.viewport_with_width(width))
    },
    deny_warnings,
    false,
    false,
    |loaded, media| {
      let Media::Screen(viewport) = media else {
        unreachable!()
      };
      let bitmap = render_sheet_bitmap(loaded, *viewport, options, count)?;
      let detail = Some(format!(
        "{}x{}, {count} frames",
        bitmap.width(),
        bitmap.height()
      ));
      let bytes = encode_raster_bitmap(&bitmap, format, options.quality)?;
      Ok(Rendered { bytes, detail })
    },
  )
}

fn encode_raster_bitmap(
  bitmap: &Bitmap,
  format: ImageFormat,
  quality: Option<u8>,
) -> Result<Vec<u8>, Box<dyn Error>> {
  let output_format = format
    .raster_format(quality)
    .expect("SVG is handled before raster encoding");
  let mut bytes = Vec::new();
  write_image(bitmap, &mut bytes, output_format)?;
  Ok(bytes)
}

fn map_raster_error(error: RenderError, viewport: Viewport) -> Box<dyn Error> {
  match error {
    RenderError::InvalidViewport if viewport.size.height.is_none() => {
      let device_width = viewport.size.width.unwrap_or(1).max(1);
      let dpr = viewport.device_pixel_ratio;
      let width = (device_width as f32 / dpr).round();
      let max_height = ((MAX_RASTER_PIXELS / u64::from(device_width)) as f32 / dpr).floor();

      format!(
        "the image would be 0px tall or over 64 megapixels at the content's height, which at {width}px wide and `--dpr {dpr}` allows at most {max_height}px. Pass `--height`."
      )
      .into()
    }
    error => error.into(),
  }
}

fn draw_image(
  Loaded {
    document,
    fonts,
    images,
    screen,
    ..
  }: Loaded,
  viewport: Viewport,
  quality: Option<u8>,
  selector: Option<&ElementSelector>,
  at_ms: Option<u64>,
  format: ImageFormat,
) -> Result<Rendered, Box<dyn Error>> {
  let (boxes, warnings) = match (screen, at_ms) {
    (Some(screen), Some(0)) if !screen.tree.has_timed_elements() => (screen.tree, screen.warnings),
    (Some(_), Some(time_ms)) | (None, Some(time_ms)) => {
      let mut options = document.render_options(viewport, &fonts, images);
      options.time_ms = time_ms;
      let warnings = options.warnings.clone();
      (options.into_render_tree(), warnings)
    }
    (Some(screen), None) => {
      let time_ms = inspect_boxes(&screen.tree).settled_time_ms();
      if time_ms == 0 && !screen.tree.has_timed_elements() {
        (screen.tree, screen.warnings)
      } else {
        let mut options = document.render_options(viewport, &fonts, images);
        options.time_ms = time_ms;
        let warnings = options.warnings.clone();
        (options.into_render_tree(), warnings)
      }
    }
    (None, None) => {
      let options = document.render_options(viewport, &fonts, images.clone());
      let warnings = options.warnings.clone();
      let boxes = options.into_unculled_render_tree();
      let time_ms = inspect_boxes(&boxes).settled_time_ms();
      if time_ms == 0 && !boxes.has_timed_elements() {
        (boxes, warnings)
      } else {
        let mut options = document.render_options(viewport, &fonts, images);
        options.time_ms = time_ms;
        let warnings = options.warnings.clone();
        (options.into_render_tree(), warnings)
      }
    }
  };
  omissions::report(&boxes);
  let scene = Scene::lay_out(boxes, viewport, true);
  crate::logger::print(&warnings);
  let scene = match format {
    ImageFormat::Svg => scene?,
    _ => scene.map_err(|error| map_raster_error(error, viewport))?,
  };

  warn_uncovered_characters(scene.view().uncovered_characters());
  if format == ImageFormat::Svg {
    let mut svg = PageSvg::new(scene.size, None);
    let emitted = svg.paint_scene(scene.view());
    crate::logger::print(&warnings);
    emitted?;
    let svg = svg.finish();
    let detail = svg_dimensions(&svg);

    return Ok(Rendered {
      bytes: svg.into_bytes(),
      detail,
    });
  }
  let region = selector
    .map(|selector| -> Result<_, Box<dyn Error>> {
      let tree = paint_scene(&scene);
      crate::logger::print(&warnings);
      Ok((selector, tree?.document))
    })
    .transpose()?;
  let bitmap = render_scene(&scene);
  crate::logger::print(&warnings);
  let bitmap = bitmap.map_err(|error| map_raster_error(error, viewport))?;
  let bitmap = match region {
    Some((selector, tree)) => selector.crop(&tree, &bitmap)?,
    None => bitmap,
  };
  let detail = Some(format!("{}x{}", bitmap.width(), bitmap.height()));
  let bytes = encode_raster_bitmap(&bitmap, format, quality)?;

  Ok(Rendered { bytes, detail })
}

fn svg_dimensions(svg: &str) -> Option<String> {
  let start = svg.find("<svg")?;
  let end = svg[start..].find('>')? + start;
  let tag = &svg[start..end];
  let width = svg_attr(tag, "width")?;
  let height = svg_attr(tag, "height")?;
  Some(format!("{width}x{height}"))
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn the_device_pixel_ratio_scales_the_css_size() {
    let viewport = ViewportArgs {
      width: Some(1200),
      height: Some(630),
      dpr: 1.5,
      color_scheme: ColorSchemeArg::Light,
    }
    .device_viewport();

    assert_eq!(
      (viewport.size.width, viewport.size.height),
      (Some(1800), Some(945))
    );
    assert_eq!(viewport.device_pixel_ratio, 1.5);
  }

  #[test]
  fn screen_render_uses_one_style_tree_without_missing_assets_and_one_layout() {
    use std::path::Path;

    use takumi::prelude::Fonts;
    use url::Url;

    use crate::{
      document::{Document, ImageCache},
      product::Loaded,
      sandbox::Sandbox,
      stylesheet::StyleSheetLoader,
    };

    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let base = Url::from_file_path(root.join("index.html")).unwrap();
    let sandbox = Sandbox::new_local([root.to_path_buf()], false).unwrap();
    let mut loader = StyleSheetLoader::new(&sandbox);
    let html = r#"<!doctype html><html><body style="margin:0"><div id="card" style="width:120px;height:60px;background:#2563eb">Hello</div></body></html>"#;
    let (document, bands) =
      Document::load(html, base, None, [None, None], &[], &mut loader).unwrap();
    let viewport = Viewport::new((320, Some(160)));
    let mut fonts = Fonts::default();
    let mut images = ImageCache::default();
    let mut warnings = Vec::new();
    let mut style_trees = 0usize;

    let screen = document
      .load_tree_resources(
        &mut fonts,
        &mut images,
        &sandbox,
        &mut warnings,
        |watched, image_snapshot| {
          style_trees += 1;
          let options = document.render_options(viewport, watched, image_snapshot);
          let tree_warnings = options.warnings.clone();
          let cache = options.cache.clone();
          let boxes = options.into_unculled_render_tree();
          let needs = boxes.needs();
          (boxes, needs, tree_warnings, cache)
        },
      )
      .unwrap();
    assert_eq!(style_trees, 1);

    let selector = ElementSelector::parse("#card").unwrap();
    let rendered = draw_image(
      Loaded {
        document,
        bands,
        fonts,
        images: images.into_images(),
        screen: Some(screen),
        print: None,
      },
      viewport,
      None,
      Some(&selector),
      None,
      ImageFormat::Png,
    )
    .unwrap();
    assert!(rendered.bytes.starts_with(b"\x89PNG"));
  }

  #[test]
  fn screen_render_uses_two_style_trees_when_font_and_image_load_and_one_layout() {
    use std::path::Path;

    use takumi::prelude::Fonts;
    use url::Url;

    use crate::{
      document::{Document, ImageCache},
      product::Loaded,
      sandbox::Sandbox,
      stylesheet::StyleSheetLoader,
    };

    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let base = Url::from_file_path(repo_root.join("index.html")).unwrap();
    let sandbox = Sandbox::new_local([repo_root.to_path_buf()], false).unwrap();
    let mut loader = StyleSheetLoader::new(&sandbox);
    let html = r#"<!doctype html><html><head><style>
      @font-face { font-family: TestGeist; src: url("assets/fonts/geist/Geist[wght].woff2"); }
      body { margin: 0; font-family: TestGeist, sans-serif; }
    </style></head><body><p>Loaded</p><img src="assets/images/takumi.svg" width="32" height="32"></body></html>"#;
    let (document, bands) =
      Document::load(html, base, None, [None, None], &[], &mut loader).unwrap();
    let viewport = Viewport::new((320, Some(160)));
    let mut fonts = Fonts::default();
    let mut images = ImageCache::default();
    let mut warnings = Vec::new();
    let mut style_trees = 0usize;

    let screen = document
      .load_tree_resources(
        &mut fonts,
        &mut images,
        &sandbox,
        &mut warnings,
        |watched, image_snapshot| {
          style_trees += 1;
          let options = document.render_options(viewport, watched, image_snapshot);
          let tree_warnings = options.warnings.clone();
          let cache = options.cache.clone();
          let boxes = options.into_unculled_render_tree();
          let needs = boxes.needs();
          (boxes, needs, tree_warnings, cache)
        },
      )
      .unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(style_trees, 2);

    let rendered = draw_image(
      Loaded {
        document,
        bands,
        fonts,
        images: images.into_images(),
        screen: Some(screen),
        print: None,
      },
      viewport,
      None,
      None,
      None,
      ImageFormat::Svg,
    )
    .unwrap();
    assert!(
      std::str::from_utf8(&rendered.bytes)
        .unwrap()
        .starts_with("<svg")
    );
  }
}
