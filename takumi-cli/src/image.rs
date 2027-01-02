//! Image, animated image, video, and contact sheet rendering.

use std::error::Error;

use clap::ValueEnum;
use takumi::{
  prelude::{Bitmap, ColorScheme, Error as RenderError, OutputFormat, Quality, Viewport},
  unstable::{
    raster::{render, uncovered_characters},
    svg::render as render_svg,
  },
  write_image,
};
use takumi_core::{paint_tree::paint_tree, resources::image::MAX_RASTER_PIXELS};

use crate::{
  animation::{
    AnimationOptions, AnimationOutput, BuiltinAnimationFormat, ffmpeg::VideoFormat,
    render_animation_output, render_sheet_bitmap, timeline::settled_time_ms,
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

fn draw_image(
  Loaded {
    document,
    fonts,
    images,
    ..
  }: Loaded,
  viewport: Viewport,
  quality: Option<u8>,
  selector: Option<&ElementSelector>,
  at_ms: Option<u64>,
  format: ImageFormat,
) -> Result<Rendered, Box<dyn Error>> {
  let fonts = &fonts;
  let time_ms = match at_ms {
    Some(ms) => ms,
    None => settled_time_ms(&document, viewport, fonts, &images),
  };
  let mut uncovered_options = document.render_options(viewport, fonts, images.clone());
  uncovered_options.time_ms = time_ms;
  let uncovered =
    crate::logger::report(uncovered_options, uncovered_characters).unwrap_or_default();

  warn_uncovered_characters(uncovered);
  if format == ImageFormat::Svg {
    let mut options = document.render_options(viewport, fonts, images);
    options.time_ms = time_ms;
    let svg = crate::logger::report(options, render_svg)?;
    let detail = svg_dimensions(&svg);

    return Ok(Rendered {
      bytes: svg.into_bytes(),
      detail,
    });
  }
  let region = selector
    .map(|selector| -> Result<_, Box<dyn Error>> {
      let mut options = document.render_options(viewport, fonts, images.clone());
      options.time_ms = time_ms;
      let tree = crate::logger::report(options, paint_tree)?;

      Ok((selector, tree.document))
    })
    .transpose()?;
  let mut render_options = document.render_options(viewport, fonts, images);
  render_options.time_ms = time_ms;
  let bitmap = crate::logger::report(render_options, render).map_err(|error| -> Box<dyn Error> {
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
  })?;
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
}
