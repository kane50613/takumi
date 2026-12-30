//! Path, gradient, decoration and image helpers translating takumi paint into the writer.

#[cfg(feature = "images")]
use std::{collections::hash_map::Entry, sync::Arc};

#[cfg(feature = "images")]
use rustc_hash::FxHashMap;
#[cfg(feature = "images")]
use takumi_core::{
  context::BoxStyle,
  resources::{
    image::{ImageError, ImageSource, RenderedImage},
    image_buffer::{ImageBuffer, demultiply_pixel},
  },
};
use takumi_core::{
  geometry::{PathCommand, Point, Rect, Size},
  painter::FillShape,
  path::{Path, PathBuilder},
  style::{Color, FillRule},
};

use crate::writer::{
  color::Color as PdfColor,
  num::NormalizedF32,
  paint::{Fill, Paint},
  stream::Stream,
  surface::Surface,
};
#[cfg(feature = "images")]
use crate::{filter::ColorFilter, raster::embedded_image, writer::image::Image as PdfImage};

/// A degenerate path, for a clip that must hide everything: an empty region is
/// what CSS asks for when a shape resolves to no area.
pub(crate) fn empty_path(origin: Point<f32>) -> Option<Path> {
  let mut builder = PathBuilder::new();

  builder.move_to(origin.x, origin.y);
  builder.line_to(origin.x, origin.y);
  builder.close();
  builder.finish()
}

/// `commands` as a path translated by `origin`.
pub(crate) fn pdf_path(commands: &[PathCommand], origin: Point<f32>) -> Option<Path> {
  let Point { x, y } = origin;
  let mut builder = PathBuilder::new();

  for command in commands {
    match command {
      PathCommand::MoveTo(p) => builder.move_to(p.x + x, p.y + y),
      PathCommand::LineTo(p) => builder.line_to(p.x + x, p.y + y),
      PathCommand::QuadTo(c, p) => builder.quad_to(c.x + x, c.y + y, p.x + x, p.y + y),
      PathCommand::CubicTo(c1, c2, p) => {
        builder.cubic_to(c1.x + x, c1.y + y, c2.x + x, c2.y + y, p.x + x, p.y + y);
      }
      PathCommand::Close => builder.close(),
    }
  }
  builder.finish()
}

/// `shape` as a path translated by `origin`.
pub(crate) fn shape_path(shape: &FillShape, origin: Point<f32>) -> Option<Path> {
  match shape {
    FillShape::Rect(size) => {
      Rect::from_xywh(origin.x, origin.y, size.width, size.height).map(Path::from_rect)
    }
    _ => pdf_path(&shape.to_commands(), origin),
  }
}

/// Why an image that had bytes could not be drawn.
#[cfg(feature = "images")]
fn undrawable_reason(filtered: bool, error: &ImageError) -> String {
  if filtered {
    format!("a filter needs the image's pixels: {error}")
  } else {
    error.to_string()
  }
}

/// An image source as a writer image, `Ok(None)` for no raster image, such as an SVG the vector
/// path draws.
#[cfg(feature = "images")]
pub(crate) fn rasterized_image(
  source: &ImageSource,
  context: &BoxStyle,
  filter: Option<&ColorFilter>,
) -> Result<Option<PdfImage>, String> {
  if filter.is_none()
    && let ImageSource::Encoded(encoded) = source
    && let Some(image) = embedded_image(encoded.clone().into())
  {
    return Ok(Some(image));
  }

  let (width, height) = match source {
    ImageSource::Bitmap(bitmap) => (bitmap.width(), bitmap.height()),
    ImageSource::Animated(animated) => animated.dimensions(),
    ImageSource::Encoded(encoded) => encoded.dimensions(),
    _ => return Ok(None),
  };
  if width == 0 || height == 0 {
    return Ok(None);
  }
  let rendered = source
    .render_for_layout(
      width,
      height,
      context.style.misc_inherited_data.image_rendering,
      0,
      context,
    )
    .map_err(|error| undrawable_reason(filter.is_some(), &error))?;
  let buffer = match &rendered {
    RenderedImage::Rasterized(buffer) => buffer.as_ref(),
    RenderedImage::Sampled { source, .. } => source.as_ref(),
  };

  let image = context.resources.cache().encoded_image(
    buffer,
    filter.map(ColorFilter::key).unwrap_or_default(),
    || {
      let image = bitmap_image(buffer, filter);
      let bytes = image.estimated_bytes();

      Some((image, bytes))
    },
  );

  Ok(image)
}

/// A decoded bitmap as a straight-alpha PDF image, recolored by `filter`.
#[cfg(feature = "images")]
pub(crate) fn bitmap_image(buffer: &ImageBuffer, filter: Option<&ColorFilter>) -> PdfImage {
  let (pixels, _) = buffer.data().as_chunks::<4>();
  let straight = pixels.iter().copied().map(|mut pixel| {
    demultiply_pixel(&mut pixel);
    filter.map_or(pixel, |filter| filter.apply(pixel))
  });
  PdfImage::from_pixels(straight, buffer.width(), buffer.height())
}

/// What a rasterized image depends on: the `src` it resolved from and the filter.
#[cfg(feature = "images")]
#[derive(Hash, PartialEq, Eq)]
struct RasterKey {
  src: Arc<str>,
  filter: Vec<u32>,
}

/// Images [`rasterized_image`] made for one document, so an image drawn again from the same `src`
/// is decoded, filtered, and hashed once.
#[cfg(feature = "images")]
#[derive(Default)]
pub(crate) struct RasterizedImages {
  images: FxHashMap<RasterKey, Option<PdfImage>>,
}

#[cfg(feature = "images")]
impl RasterizedImages {
  /// [`rasterized_image`] of `source`, which `src` resolved to, reused when it was drawn the same
  /// way before.
  pub(crate) fn get(
    &mut self,
    src: &Arc<str>,
    source: &ImageSource,
    context: &BoxStyle,
    filter: Option<&ColorFilter>,
  ) -> Result<Option<PdfImage>, String> {
    let key = RasterKey {
      src: Arc::clone(src),
      filter: filter.map(ColorFilter::key).unwrap_or_default(),
    };

    let image = match self.images.entry(key) {
      Entry::Occupied(entry) => entry.into_mut(),
      Entry::Vacant(entry) => entry.insert(rasterized_image(source, context, filter)?),
    };
    Ok(image.clone())
  }
}

/// Fills the page box, an unset color leaving it empty as Chromium's print path does.
pub(crate) fn paint_page_background(color: Option<Color>, size: Size<f32>, surface: &mut Surface) {
  let Some(color) = color else {
    return;
  };
  let Some(path) = Rect::from_xywh(0.0, 0.0, size.width, size.height).map(Path::from_rect) else {
    return;
  };

  surface.set_fill(Some(fill_from_rgba(color.0, 1.0)));
  surface.draw_path(&path);
}

/// Draws into a stream of its own, for a pattern tile or a mask.
pub(crate) fn draw_stream(surface: &mut Surface, draw: impl FnOnce(&mut Surface)) -> Stream {
  Stream::draw(surface.sc, draw)
}

pub(crate) fn pop_transforms(surface: &mut Surface, pushed: usize) {
  for _ in 0..pushed {
    surface.pop();
  }
}

pub(crate) fn fill_from_rgba([red, green, blue, alpha]: [u8; 4], opacity: f32) -> Fill {
  let alpha = (f32::from(alpha) / 255.0) * opacity;

  Fill {
    paint: Paint::Color(PdfColor([red, green, blue])),
    opacity: normalized(alpha),
    rule: FillRule::NonZero,
  }
}

/// A value clamped into `0..=1`, with NaN read as one.
pub(crate) fn normalized(value: f32) -> NormalizedF32 {
  NormalizedF32::new(value.clamp(0.0, 1.0)).unwrap_or(NormalizedF32::ONE)
}
