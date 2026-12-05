#[cfg(feature = "svg")]
use std::{rc::Rc, sync::Arc};

use crate::pixmap::PixmapRef;
#[cfg(feature = "svg")]
use takumi_core::resources::image_buffer::ImageBuffer;
use takumi_core::{
  geometry::{ComputedLayout as Layout, Point, Size},
  layout::{decoration::ClipBox, replaced::ReplacedPlacement},
  painter::{FillShape, PaintDevice},
};

#[cfg(feature = "svg")]
use crate::resources::image::SvgRaster;
#[cfg(feature = "svg")]
use crate::svg::SvgPixmapRasterizer;
use crate::{
  BorderProperties, Canvas, CanvasDevice, PaintSource, RenderContext, Result, SamplingOptions,
  painter::BoxPainter,
  resources::image::{ImageSource, RenderedImage},
  style::{Affine, BlendMode, ImageScalingAlgorithm},
};

enum PreparedImageKind {
  Owned(RenderedImage),
  #[cfg(feature = "svg")]
  #[allow(clippy::redundant_allocation)]
  RasterizedRc(Rc<Arc<ImageBuffer>>),
}

struct PreparedImage {
  image: PreparedImageKind,
  logical_to_source: Affine,
  offset: Point<f32>,
}

/// Renders the part of an image at `placement`, relative to the content box, that lands inside
/// the `crop` rectangle at `crop_origin` from the content box. An SVG lays out at `container`.
fn process_image_for_object_fit(
  image: &ImageSource,
  context: &RenderContext,
  placement: ReplacedPlacement,
  #[cfg_attr(not(feature = "svg"), allow(unused_variables))] container: Size<f32>,
  crop_origin: Point<f32>,
  crop: Size<f32>,
) -> Result<Option<PreparedImage>> {
  let clipped = ReplacedPlacement {
    offset: placement.offset - crop_origin,
    size: placement.size,
  }
  .clipped(crop);
  let (width, height) = (clipped.size.width as u32, clipped.size.height as u32);

  if !image.is_drawable_at(width, height) {
    return Ok(None);
  }

  // An SVG lays out at the size it is drawn at, Blink's container size, so only the crop draws.
  #[cfg(feature = "svg")]
  if let ImageSource::Svg(svg) = image {
    // The placement snapped to pixels, while the SVG lays out at the size before snapping.
    let scale = |point: Point<f32>| Point {
      x: point.x * container.width / placement.size.width,
      y: point.y * container.height / placement.size.height,
    };
    let size = scale(Point {
      x: clipped.size.width,
      y: clipped.size.height,
    });
    let raster = SvgRaster::cropped(
      container,
      scale(clipped.crop),
      Size {
        width: size.x,
        height: size.y,
      },
      width,
      height,
    );

    return Ok(Some(PreparedImage {
      image: PreparedImageKind::RasterizedRc(svg.rasterize_cached_rc(
        raster,
        context.style.misc_inherited_data.image_rendering,
        context,
        &SvgPixmapRasterizer,
      )?),
      logical_to_source: Affine::IDENTITY,
      offset: crop_origin + clipped.origin,
    }));
  }

  // A bitmap decodes at the size the whole image draws at, and only the crop of it draws, as
  // Blink's `ImagePainter::PaintIntoRect` maps the visible part back to a source rect of the image.
  let rendered = match image.render_for_layout(
    (placement.size.width.round() as u32).max(1),
    (placement.size.height.round() as u32).max(1),
    context.style.misc_inherited_data.image_rendering,
    context.time_ms(),
    context,
  )? {
    RenderedImage::Sampled {
      source,
      algorithm,
      source_scale,
      ..
    } => RenderedImage::Sampled {
      source,
      width,
      height,
      algorithm,
      source_scale,
    },
    RenderedImage::Rasterized(_) => image.render_for_layout(
      width,
      height,
      context.style.misc_inherited_data.image_rendering,
      context.time_ms(),
      context,
    )?,
  };
  // One division from the drawn buffer's size, so a buffer decoded at the placement's size maps
  // back through exactly the identity.
  let logical_to_source = match &rendered {
    RenderedImage::Sampled { source, .. }
      if placement.size.width != 0.0 && placement.size.height != 0.0 =>
    {
      Affine::scale(
        source.width() as f32 / placement.size.width,
        source.height() as f32 / placement.size.height,
      ) * Affine::translation(clipped.crop.x, clipped.crop.y)
    }
    _ => Affine::IDENTITY,
  };

  Ok(Some(PreparedImage {
    image: PreparedImageKind::Owned(rendered),
    logical_to_source,
    offset: crop_origin + clipped.origin,
  }))
}

/// Draws an image into its box's content box, clipped to the content box's curve when the box
/// is rounded. Content past the box never renders, so a square box needs no clip.
pub(crate) fn draw_image(
  image: &ImageSource,
  context: &RenderContext,
  canvas: &mut Canvas,
  layout: Layout,
) -> Result<()> {
  let (width, height) = image.size(&context.sizing);
  let replaced = BoxPainter::new(context, layout).replaced_content(Size { width, height });
  let content_offset = layout.content_box_offset();
  let (crop_origin, crop) = match replaced.clip {
    Some(clip) => (clip.offset - content_offset, clip.size),
    None => (replaced.placement.offset, replaced.placement.size),
  };
  let Some(prepared) = process_image_for_object_fit(
    image,
    context,
    replaced.placement,
    replaced.container,
    crop_origin,
    crop,
  )?
  else {
    return Ok(());
  };
  let offset = content_offset + prepared.offset;
  let image_to_box = Affine::translation(offset.x, offset.y);
  let rounded_clip = replaced.clip.filter(|clip| !clip.border.is_zero());

  let draw_rasterized = |buffer: &takumi_core::resources::image_buffer::ImageBuffer,
                         canvas: &mut Canvas|
   -> Result<()> {
    let Ok(pixmap) = PixmapRef::try_from(buffer) else {
      return Ok(());
    };

    if let Some(clip) = rounded_clip {
      let image_size = Size {
        width: pixmap.width() as f32,
        height: pixmap.height() as f32,
      };
      if context.transform.only_translation() && clip.offset == offset && clip.size == image_size {
        canvas.overlay_image(
          pixmap,
          clip.border,
          context.transform * image_to_box,
          context.style.misc_inherited_data.image_rendering,
          BlendMode::Normal,
        );
        return Ok(());
      }
      ImageRect::new(offset, image_size.width, image_size.height).draw_clipped(
        canvas,
        context,
        clip,
        pixmap.into(),
        Affine::IDENTITY,
        context.style.misc_inherited_data.image_rendering,
      )?;
      return Ok(());
    }

    canvas.overlay_image(
      pixmap,
      BorderProperties::default(),
      context.transform * image_to_box,
      context.style.misc_inherited_data.image_rendering,
      // The node's blend mode applies when its layer composites.
      BlendMode::Normal,
    );
    Ok(())
  };

  match prepared.image {
    #[cfg(feature = "svg")]
    PreparedImageKind::RasterizedRc(rendered) => {
      draw_rasterized(rendered.as_ref().as_ref(), canvas)?
    }
    PreparedImageKind::Owned(RenderedImage::Rasterized(rendered)) => {
      draw_rasterized(rendered.as_ref(), canvas)?;
    }
    PreparedImageKind::Owned(RenderedImage::Sampled {
      source,
      width,
      height,
      algorithm,
      ..
    }) => {
      let Ok(pixmap) = PixmapRef::try_from(source.as_ref()) else {
        return Ok(());
      };

      if let Some(clip) = rounded_clip {
        let image_size = Size {
          width: width as f32,
          height: height as f32,
        };
        if context.transform.only_translation() && clip.offset == offset && clip.size == image_size
        {
          canvas.overlay_sampled_pixmap(
            pixmap,
            Size { width, height },
            clip.border,
            context.transform * image_to_box,
            SamplingOptions {
              logical_to_source: prepared.logical_to_source,
              algorithm,
            },
            BlendMode::Normal,
          );
          return Ok(());
        }
        ImageRect::new(offset, image_size.width, image_size.height).draw_clipped(
          canvas,
          context,
          clip,
          pixmap.into(),
          prepared.logical_to_source,
          algorithm,
        )?;
        return Ok(());
      }

      canvas.overlay_sampled_pixmap(
        pixmap,
        Size { width, height },
        BorderProperties::default(),
        context.transform * image_to_box,
        SamplingOptions {
          logical_to_source: prepared.logical_to_source,
          algorithm,
        },
        BlendMode::Normal,
      );
    }
  }

  Ok(())
}

/// Where an image draws in its box: its top-left and its drawn size.
struct ImageRect {
  offset: Point<f32>,
  size: Size<f32>,
}

impl ImageRect {
  fn new(offset: Point<f32>, width: f32, height: f32) -> Self {
    Self {
      offset,
      size: Size { width, height },
    }
  }

  /// Draws `source` over the rect, clipped to `clip`, finding each drawn pixel's source through
  /// `logical_to_source` from the image's own coordinates.
  fn draw_clipped(
    &self,
    canvas: &mut Canvas,
    context: &RenderContext,
    clip: ClipBox,
    source: PaintSource<'_>,
    logical_to_source: Affine,
    algorithm: ImageScalingAlgorithm,
  ) -> Result<()> {
    let image = FillShape::RoundedRect {
      border: BorderProperties::default(),
      size: self.size,
      offset: self.offset,
    };

    CanvasDevice::paint(canvas, context, |device| {
      device.push_clip(&clip.into(), Affine::IDENTITY);
      device.fill_shape_with_source(
        &image,
        Affine::IDENTITY,
        source,
        logical_to_source * Affine::translation(-self.offset.x, -self.offset.y),
        algorithm,
      );
      device.pop_clip();
    })
  }
}
