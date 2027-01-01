//! Path, gradient, decoration and image helpers translating takumi paint into the writer.

#[cfg(feature = "images")]
use std::{
  collections::hash_map::Entry,
  hash::{Hash, Hasher},
  sync::Arc,
};

#[cfg(feature = "images")]
use rustc_hash::FxHashMap;
#[cfg(feature = "images")]
use takumi_core::{
  context::BoxStyle,
  resources::{
    image::{EncodedBitmap, ImageError, ImageSource, RenderedImage},
    image_buffer::{ImageBuffer, demultiply_pixel},
  },
  style::ImageScalingAlgorithm,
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
  if origin == Point::ZERO {
    return PathCommand::build_path(commands);
  }
  let mut builder = PathBuilder::new();

  for command in commands {
    builder.push(command.map_points(|point| point + origin));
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
  samples: (u32, u32),
) -> Result<Option<PdfImage>, String> {
  if filter.is_none()
    && let ImageSource::Encoded(encoded) = source
    && let Some(image) = context.resources.cache().encoded_image_by_key(
      || encoded.content_key(),
      0_u8,
      || embedded_image(encoded.clone().into()),
    )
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
  let algorithm = context.style.misc_inherited_data.image_rendering;
  let (_, (width, height)) = filter_size((width, height), samples, filter);
  let rendered = source
    .render_for_layout(width, height, algorithm, 0, context)
    .map_err(|error| undrawable_reason(filter.is_some(), &error))?;
  let buffer = match &rendered {
    RenderedImage::Rasterized(buffer) => buffer.as_ref(),
    RenderedImage::Sampled { source, .. } => source.as_ref(),
  };

  let resized = resized_bitmap(buffer, (width, height), algorithm);

  let buffer = resized.as_ref().unwrap_or(buffer);

  let image = context.resources.cache().encoded_image(
    buffer,
    filter.map(ColorFilter::key).unwrap_or_default(),
    || Some(bitmap_image(buffer, filter)),
  );

  Ok(image)
}

#[cfg(feature = "images")]
pub(crate) fn resized_bitmap(
  buffer: &ImageBuffer,
  target: (u32, u32),
  algorithm: ImageScalingAlgorithm,
) -> Option<ImageBuffer> {
  let size = (buffer.width().min(target.0), buffer.height().min(target.1));
  if size == (buffer.width(), buffer.height()) {
    return None;
  }
  buffer.resample(size.0, size.1, algorithm)
}

#[cfg(feature = "images")]
pub(crate) fn filter_size(
  native: (u32, u32),
  drawn: (u32, u32),
  filter: Option<&ColorFilter>,
) -> (u8, (u32, u32)) {
  let mut size = native;
  let mut level = 0;
  if filter.is_some_and(ColorFilter::has_multiple_stages) {
    loop {
      let half = (size.0.div_ceil(2), size.1.div_ceil(2));
      if half == size || half.0 < drawn.0 || half.1 < drawn.1 {
        break;
      }
      size = half;
      level += 1;
    }
  }
  (level, size)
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

#[cfg(feature = "images")]
#[derive(Hash, PartialEq, Eq)]
enum RasterSource<'a> {
  Encoded(&'a [u8]),
  Bitmap((u32, u32), &'a [u8]),
  Other(&'a str),
}

#[cfg(feature = "images")]
enum KeptRasterSource {
  Encoded(Arc<EncodedBitmap>),
  Bitmap(Arc<ImageBuffer>),
  Other(Arc<str>),
}

#[cfg(feature = "images")]
impl KeptRasterSource {
  fn new(src: &Arc<str>, source: &ImageSource) -> Self {
    match source {
      ImageSource::Encoded(image) => Self::Encoded(Arc::clone(image)),
      ImageSource::Bitmap(image) => Self::Bitmap(Arc::clone(image)),
      _ => Self::Other(Arc::clone(src)),
    }
  }

  fn content(&self) -> RasterSource<'_> {
    match self {
      Self::Encoded(image) => RasterSource::Encoded(image.bytes()),
      Self::Bitmap(image) => RasterSource::Bitmap((image.width(), image.height()), image.data()),
      Self::Other(src) => RasterSource::Other(src),
    }
  }
}

#[cfg(feature = "images")]
impl Hash for KeptRasterSource {
  fn hash<H: Hasher>(&self, state: &mut H) {
    match self {
      Self::Encoded(image) => {
        0_u8.hash(state);
        image.content_key().hash(state);
      }
      Self::Bitmap(image) => {
        1_u8.hash(state);
        (image.width(), image.height(), image.data()).hash(state);
      }
      Self::Other(src) => {
        2_u8.hash(state);
        src.hash(state);
      }
    }
  }
}

#[cfg(feature = "images")]
impl PartialEq for KeptRasterSource {
  fn eq(&self, other: &Self) -> bool {
    self.content() == other.content()
  }
}

#[cfg(feature = "images")]
impl Eq for KeptRasterSource {}

#[cfg(feature = "images")]
#[derive(Hash, PartialEq, Eq)]
struct Sampling {
  level: u8,
  algorithm: u8,
}

/// Images rasterized in one document, shared by their source content and filter.
#[cfg(feature = "images")]
#[derive(Default)]
pub(crate) struct RasterizedImages {
  aliases: FxHashMap<Arc<str>, usize>,
  sources: FxHashMap<KeptRasterSource, usize>,
  images: FxHashMap<(usize, Vec<u32>, Option<Sampling>), Option<PdfImage>>,
}

#[cfg(feature = "images")]
impl RasterizedImages {
  pub(crate) fn get(
    &mut self,
    src: &Arc<str>,
    source: &ImageSource,
    context: &BoxStyle,
    filter: Option<&ColorFilter>,
    samples: (u32, u32),
  ) -> Result<Option<PdfImage>, String> {
    let id = *self.aliases.entry(Arc::clone(src)).or_insert_with(|| {
      let next = self.sources.len();
      *self
        .sources
        .entry(KeptRasterSource::new(src, source))
        .or_insert(next)
    });
    let (width, height) = source.dimensions();
    let native = (width as u32, height as u32);
    let (level, _) = filter_size(native, samples, filter);
    let sampling = (level != 0).then(|| Sampling {
      level,
      algorithm: context.style.misc_inherited_data.image_rendering as u8,
    });
    let key = (
      id,
      filter.map(ColorFilter::key).unwrap_or_default(),
      sampling,
    );

    let image = match self.images.entry(key) {
      Entry::Occupied(entry) => entry.into_mut(),
      Entry::Vacant(entry) => entry.insert(rasterized_image(source, context, filter, samples)?),
    };
    Ok(image.clone())
  }
}

/// Fills the page box, an unset color leaving it empty as Chromium's print path does.
pub(crate) fn paint_page_background(
  color: Option<Color>,
  size: Size<f32>,
  bleed: f32,
  surface: &mut Surface,
) {
  let Some(color) = color else {
    return;
  };
  let Some(path) = Rect::from_xywh(
    -bleed,
    -bleed,
    size.width + 2.0 * bleed,
    size.height + 2.0 * bleed,
  )
  .map(Path::from_rect) else {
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

#[cfg(all(test, feature = "images"))]
mod image_tests {
  use std::{slice, sync::Arc};

  use takumi_core::resources::image_buffer::ImageBuffer;

  use takumi_core::style::{Filter, PercentageNumber};

  use super::{ColorFilter, KeptRasterSource, filter_size};

  #[test]
  fn image_sampling_bounds_only_filter_chains_that_need_multiple_passes() {
    let brightness = Filter::Brightness(PercentageNumber(2.0));
    let mixed = Filter::Saturate(PercentageNumber(2.0));
    let single = ColorFilter::compose(None, slice::from_ref(&brightness));
    let chain = ColorFilter::compose(None, &[brightness, mixed]);
    assert_eq!(
      filter_size((4096, 2048), (1, 2), single.as_ref()),
      (0, (4096, 2048))
    );
    assert_eq!(
      filter_size((4096, 2048), (1, 2), chain.as_ref()),
      (10, (4, 2))
    );
  }

  #[test]
  fn five_hundred_drawn_sizes_share_at_most_thirteen_levels() {
    let filters = [
      Filter::Brightness(PercentageNumber(2.0)),
      Filter::Saturate(PercentageNumber(2.0)),
    ];
    let chain = ColorFilter::compose(None, &filters);
    let mut levels = [false; 13];
    for drawn in (1..=512).chain(3584..4096) {
      let (level, (width, height)) = filter_size((4096, 4096), (drawn, drawn), chain.as_ref());
      assert!(width >= drawn && height >= drawn);
      assert_eq!(width, 4096 >> level);
      levels[usize::from(level)] = true;
    }
    assert!(levels.into_iter().filter(|used| *used).count() <= 13);
  }

  #[test]
  fn bitmap_aliases_compare_by_pixels_and_dimensions() {
    let bitmap = |width, height| {
      KeptRasterSource::Bitmap(Arc::new(
        ImageBuffer::from_premultiplied_rgba(vec![0; 8], width, height).expect("pixels"),
      ))
    };
    let first = bitmap(2, 1);
    assert!(first == bitmap(2, 1));
    assert!(first != bitmap(1, 2));
  }
}
