//! Images, SVG pictures and bitmap glyphs.

#[cfg(feature = "svg")]
use std::collections::hash_map::Entry;
use std::ptr;

use rustc_hash::FxHashMap;
#[cfg(feature = "svg")]
use takumi_core::resources::image::{SvgPicture, SvgSource};
use takumi_core::{
  blur::{blur_alpha, image_filter_sigma},
  context::BoxStyle,
  geometry::{Point, Rect, Size},
  layout::{
    inline::ImageGlyph,
    node::{ImageData, ImageSourceInput},
  },
  painter::{BoxFrame, BoxPainter},
  path::Path,
  resources::{glyph::ResolvedBitmapGlyph, image::ImageSource},
  style::{Affine, BlurType, FillRule},
};

#[cfg(feature = "svg")]
use crate::{document::PictureDraws, filter::ColorFilter, paint::draw_stream, svg::SvgPainter};
use crate::{
  emitter::Emitter,
  options::PdfError,
  paint::{rasterized_image, shape_path},
  writer::{image::Image as PdfImage, surface::Surface},
};

impl Emitter<'_> {
  /// The image to draw, or nothing and a kept failure.
  pub(crate) fn drawable(
    &mut self,
    label: &str,
    image: Result<Option<PdfImage>, String>,
  ) -> Option<PdfImage> {
    match image {
      Ok(image) => image,
      Err(reason) => {
        self
          .document
          .fail(PdfError::UndrawableImage(format!("{label}: {reason}")));
        None
      }
    }
  }

  /// Draws an image node into its content box, an SVG as vector ops.
  pub(crate) fn emit_image(
    &mut self,
    image: &ImageData,
    context: &BoxStyle,
    frame: BoxFrame,
    surface: &mut Surface,
  ) {
    let BoxFrame {
      layout,
      origin: Point { x, y },
    } = frame;
    let content = layout.content_box_size();
    let offset = layout.content_box_offset();
    let (bx, by, w, h) = (x + offset.x, y + offset.y, content.width, content.height);
    if w <= 0.0 || h <= 0.0 {
      return;
    }
    let Some((source, (iw, ih))) = drawn_source(image, context) else {
      return;
    };
    let replaced = BoxPainter::new(context, layout).replaced_content(Size {
      width: iw,
      height: ih,
    });
    let placement = replaced.placement;
    let (dw, dh) = (placement.size.width, placement.size.height);
    let ix = bx + placement.offset.x;
    let iy = by + placement.offset.y;

    let Some(size) = Size::positive(dw, dh) else {
      return;
    };
    let (mut top, mut bottom) = (iy, iy + dh);

    if replaced.clip.is_some() {
      (top, bottom) = (top.max(by), bottom.min(by + h));
    }

    // The page's clip would hide it, but the file would still hold it.
    if Rect::from_ltrb(ix, top, ix + dw, bottom)
      .is_none_or(|shown| self.window.excludes_rect(shown))
    {
      return;
    }

    let clip_path = replaced.clip.and_then(|clip| {
      if clip.border.is_zero() {
        Rect::from_xywh(bx, by, w, h).map(Path::from_rect)
      } else {
        shape_path(&clip.into(), frame.origin)
      }
    });

    if let Some(path) = &clip_path {
      surface.push_clip_path(path, &FillRule::NonZero);
    }
    let at = Point { x: ix, y: iy };

    self.draw_source(image, &source, context, at, size, surface);
    if clip_path.is_some() {
      surface.pop();
    }
  }

  /// Draws `source`, which `image` resolved to, over `size` at `at`.
  fn draw_source(
    &mut self,
    image: &ImageData,
    source: &ImageSource,
    context: &BoxStyle,
    at: Point<f32>,
    size: Size<f32>,
    surface: &mut Surface,
  ) {
    #[cfg(feature = "svg")]
    if let ImageSource::Svg(svg) = source {
      return self.draw_svg(svg, context, at, size, size, surface);
    }
    let filter = self.color_filter.as_ref();
    let samples = surface.image_sample_size(size);
    let drawn = match &image.src {
      ImageSourceInput::Url(src) => self
        .document
        .images
        .get(src, source, context, filter, samples),
      _ => rasterized_image(source, context, filter, samples),
    };

    if let Some(drawn) = self.drawable(image_label(&image.src), drawn) {
      surface.push_transform(&Affine::translation(at.x, at.y));
      surface.draw_image(drawn, size);
      surface.pop();
    }
  }

  /// Draws `glyph`'s image stretched over `size` at the origin, an SVG as vector ops laid out at
  /// `size` as an `<img>` lays out at its container size.
  pub(crate) fn draw_image_glyph(
    &mut self,
    glyph: &ImageGlyph,
    size: Size<f32>,
    surface: &mut Surface,
  ) {
    let (image, host) = (glyph.image(), glyph.host());

    #[cfg(feature = "svg")]
    if let ImageSource::Svg(svg) = image {
      return self.draw_svg(svg, host, Point::ZERO, size, size, surface);
    }

    let image = rasterized_image(
      image,
      host,
      self.color_filter.as_ref(),
      surface.image_sample_size(size),
    );

    if let Some(image) = self.drawable(glyph.src(), image) {
      surface.draw_image(image, size);
    }
  }

  #[cfg(feature = "svg")]
  /// Draws `svg` laid out at `viewport`, Blink's container size, stretched over `size` at `at` and
  /// clipped to its canvas.
  pub(crate) fn draw_svg(
    &mut self,
    svg: &SvgSource,
    context: &BoxStyle,
    at: Point<f32>,
    viewport: Size<f32>,
    size: Size<f32>,
    surface: &mut Surface,
  ) {
    if viewport.width <= 0.0 || viewport.height <= 0.0 {
      return;
    }
    let picture = svg.picture(context, viewport);
    let filter = self.color_filter.as_ref();

    surface.push_transform(&Affine {
      a: size.width / viewport.width,
      b: 0.0,
      c: 0.0,
      d: size.height / viewport.height,
      x: at.x,
      y: at.y,
    });

    // A color filter repaints the picture, so only an unfiltered one is shared.
    match picture.key().filter(|_| filter.is_none()) {
      Some(key) => match self.document.pictures.entry(key) {
        Entry::Vacant(entry) => {
          entry.insert(PictureDraws::Once);
          paint_picture(&picture, viewport, filter, surface);
        }
        Entry::Occupied(mut entry) => {
          let graphic = match entry.get() {
            PictureDraws::Shared(graphic) => Some(*graphic),
            PictureDraws::InPlace => None,
            PictureDraws::Once => {
              let stream = draw_stream(surface, |content| {
                paint_picture(&picture, viewport, filter, content);
              });
              let graphic = (!stream.uses_mask).then(|| surface.form(stream));

              entry.insert(graphic.map_or(PictureDraws::InPlace, PictureDraws::Shared));
              graphic
            }
          };

          match graphic {
            Some(graphic) => surface.draw_form(graphic),
            None => paint_picture(&picture, viewport, filter, surface),
          }
        }
      },
      None => paint_picture(&picture, viewport, filter, surface),
    }

    surface.pop();
  }
}

#[cfg(feature = "svg")]
/// Paints `picture`, laid out at `viewport`, clipped to its canvas.
fn paint_picture(
  picture: &SvgPicture,
  viewport: Size<f32>,
  filter: Option<&ColorFilter>,
  surface: &mut Surface,
) {
  let canvas = Rect::from_xywh(0.0, 0.0, viewport.width, viewport.height).map(Path::from_rect);

  if let Some(canvas) = &canvas {
    surface.push_clip_path(canvas, &FillRule::NonZero);
  }

  SvgPainter::new(filter).draw(surface, picture.ops());

  if canvas.is_some() {
    surface.pop();
  }
}

/// Draws the alpha of each bitmap glyph of the file `font` filled with `color`.
pub(crate) fn draw_silhouettes(
  bitmaps: &[(&ResolvedBitmapGlyph, Point<f32>)],
  font: &[u8],
  color: [u8; 4],
  surface: &mut Surface,
) {
  for (bitmap, origin) in bitmaps {
    let Some(alpha) = bitmap.decode(font, 0).map(|image| {
      image
        .data()
        .iter()
        .skip(3)
        .step_by(4)
        .copied()
        .collect::<Vec<u8>>()
    }) else {
      continue;
    };

    draw_alpha(
      &alpha,
      bitmap.size.width,
      bitmap.size.height,
      color,
      Affine::translation(origin.x, origin.y) * bitmap.image_transform(),
      surface,
    );
  }
}

/// Draws the alpha of each bitmap glyph of the file `font` blurred as Blink's `DropShadowPaintFilter` blurs it.
pub(crate) fn draw_blurred_silhouettes(
  bitmaps: &[(&ResolvedBitmapGlyph, Point<f32>)],
  font: &[u8],
  blur_radius: f32,
  color: [u8; 4],
  surface: &mut Surface,
) {
  let silhouettes = blurred_silhouettes(bitmaps, font, blur_radius, color);

  for (bitmap, origin) in bitmaps {
    if let Some(silhouette) = silhouettes.get(&ptr::from_ref(*bitmap)) {
      draw_alpha_image(
        silhouette.image.clone(),
        silhouette.size,
        Affine::translation(origin.x, origin.y) * silhouette.transform,
        surface,
      );
    }
  }
}

/// The blurred silhouette of each glyph among `bitmaps`, one for all the places it is drawn at.
fn blurred_silhouettes(
  bitmaps: &[(&ResolvedBitmapGlyph, Point<f32>)],
  font: &[u8],
  blur_radius: f32,
  color: [u8; 4],
) -> FxHashMap<*const ResolvedBitmapGlyph, BlurredSilhouette> {
  let mut silhouettes = FxHashMap::default();

  for (bitmap, _) in bitmaps {
    silhouettes
      .entry(ptr::from_ref(*bitmap))
      .or_insert_with(|| BlurredSilhouette::new(bitmap, font, blur_radius, color));
  }
  silhouettes
}

/// A bitmap glyph's alpha, blurred and filled with a colour.
struct BlurredSilhouette {
  image: PdfImage,
  size: Size<u32>,
  /// From the image's pixels to the glyph's space.
  transform: Affine,
}

impl BlurredSilhouette {
  fn new(bitmap: &ResolvedBitmapGlyph, font: &[u8], blur_radius: f32, color: [u8; 4]) -> Self {
    let sigma = image_filter_sigma(BlurType::Shadow.to_sigma(blur_radius));
    let pad = (3.0 * sigma).ceil() as usize;
    let (width, height) = (
      bitmap.placement.width as usize,
      bitmap.placement.height as usize,
    );
    let padded_width = width + 2 * pad;
    let padded_height = height + 2 * pad;
    let mut raw = vec![0u8; width * height];
    let mut alpha = vec![0u8; padded_width * padded_height];

    if let Some(image) = bitmap.decode(font, 0) {
      bitmap.write_alpha_mask(&image, &mut raw);
    }
    for (row, line) in raw.chunks_exact(width.max(1)).enumerate() {
      let start = (row + pad) * padded_width + pad;
      alpha[start..start + width].copy_from_slice(line);
    }
    blur_alpha(&mut alpha, padded_width, padded_height, sigma);

    let size = Size {
      width: padded_width as u32,
      height: padded_height as u32,
    };
    let edge = pad as f32;

    Self {
      image: alpha_image(&alpha, size, color),
      size,
      transform: Affine::translation(
        bitmap.placement.left as f32 - edge,
        -(bitmap.placement.top as f32) - edge,
      ),
    }
  }
}

/// Draws an alpha mask filled with `color`.
fn draw_alpha(
  alpha: &[u8],
  width: u32,
  height: u32,
  color: [u8; 4],
  transform: Affine,
  surface: &mut Surface,
) {
  if width == 0 || height == 0 {
    return;
  }

  let size = Size { width, height };

  draw_alpha_image(alpha_image(alpha, size, color), size, transform, surface);
}

/// An alpha mask of `size` filled with `color`.
fn alpha_image(alpha: &[u8], size: Size<u32>, color: [u8; 4]) -> PdfImage {
  let mut rgb = Vec::with_capacity(alpha.len() * 3);
  let mut out_alpha = Vec::with_capacity(alpha.len());

  for &value in alpha {
    rgb.extend_from_slice(&color[..3]);
    out_alpha.push(((u16::from(value) * u16::from(color[3]) + 127) / 255) as u8);
  }
  PdfImage::from_rgb8_and_alpha(&rgb, &out_alpha, size.width, size.height)
}

/// Draws an image of `size` pixels, one for each unit of `transform`.
fn draw_alpha_image(image: PdfImage, size: Size<u32>, transform: Affine, surface: &mut Surface) {
  let Some(size) = Size::positive(size.width as f32, size.height as f32) else {
    return;
  };

  surface.push_transform(&transform);
  surface.draw_image(image, size);
  surface.pop();
}

/// Names an image in an error: its URL, or that it came in as raw bytes.
fn image_label(src: &ImageSourceInput) -> &str {
  match src {
    ImageSourceInput::Url(url) => url,
    _ => "inline image bytes",
  }
}

/// The source of `image` and its size, `None` when it is not loaded or has no size.
pub(crate) fn drawn_source(
  image: &ImageData,
  context: &BoxStyle,
) -> Option<(ImageSource, (f32, f32))> {
  let source = image.src.resolve(context).ok()?;
  let (width, height) = source.size(context.zoom());

  (width > 0.0 && height > 0.0).then_some((source, (width, height)))
}

#[cfg(test)]
mod tests {
  use takumi_core::{
    geometry::Point,
    resources::{glyph::ResolvedBitmapGlyph, image_buffer::ImageBuffer},
  };

  use super::{BlurredSilhouette, blurred_silhouettes};

  fn glyph() -> ResolvedBitmapGlyph {
    let image = ImageBuffer::from_rgba_bytes(vec![255; 40 * 40 * 4], 40, 40).expect("an image");

    ResolvedBitmapGlyph::stretched(image.into(), 40.0, 40.0)
  }

  #[test]
  fn a_wide_blur_keeps_the_silhouette_small() {
    let glyph = glyph();
    let blurred = |radius| BlurredSilhouette::new(&glyph, &[], radius, [0, 0, 0, 255]).size;

    assert_eq!(blurred(8.0).width, 40 + 2 * 12);
    assert_eq!(blurred(100.0).width, 40 + 2 * 150);
    let pad = (3.0 * super::image_filter_sigma(f32::MAX)).ceil() as u32;
    assert_eq!(blurred(1.0e9).width, 40 + 2 * pad);
  }

  #[test]
  fn a_repeated_glyph_blurs_once() {
    let (smile, wave) = (glyph(), glyph());
    let at = |x| Point { x, y: 0.0 };
    let line = [
      (&smile, at(0.0)),
      (&smile, at(40.0)),
      (&wave, at(80.0)),
      (&smile, at(120.0)),
    ];

    assert_eq!(
      blurred_silhouettes(&line, &[], 8.0, [0, 0, 0, 255]).len(),
      2
    );
  }
}
