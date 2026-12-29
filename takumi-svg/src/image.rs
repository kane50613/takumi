//! Image node and `background-image: url(...)` → SVG emission.
//!
//! Raster sources are embedded as `data:` URLs (original encoded bytes when
//! available, otherwise re-encoded PNG). SVG sources are written as their vector ops, or embed
//! their original markup as `data:image/svg+xml` where an op needs a raster. An image node draws
//! where takumi-core's replaced-content placement puts it. An image drawn again from the same
//! `src` reuses its encoding and, when stretched to its box, one `<defs>` entry.

use std::{io, rc::Rc, sync::Arc};

use takumi_core::{
  context::RenderContext,
  geometry::Size,
  layout::{
    inline::ImageGlyph,
    node::{ImageData, ImageSourceInput, resolve_image},
  },
  painter::{BoxFrame, BoxPainter, PaintDevice},
  resources::image::{ImageSource, SvgOp, SvgPicture, SvgSource, sniff_mime, to_data_url},
  style::{Affine, FillRule, ImageScalingAlgorithm},
};

use crate::{Frame, ImageKey, SvgDocument, render::DocumentDevice, svg_image::is_vector};

pub(crate) const PRESERVE_ASPECT_NONE: &str = "none";

/// Emits an image node's content, drawn in `context`, into the content box of the box `painter`
/// paints at `frame`, clipped to the content box's curve or edge where it has to be.
pub(crate) fn emit_image(
  image: &ImageData,
  context: &RenderContext,
  painter: &BoxPainter,
  frame: BoxFrame,
  doc: &mut SvgDocument,
) -> io::Result<()> {
  let content = Frame::content_box(frame);

  if content.w <= 0.0 || content.h <= 0.0 {
    return Ok(());
  }
  let source = image.src.resolve(context).ok();
  let intrinsic = source
    .as_ref()
    .and_then(|source| intrinsic_size(source, context));
  let replaced = painter.replaced_content(intrinsic.map_or(
    Size {
      width: content.w,
      height: content.h,
    },
    |(width, height)| Size { width, height },
  ));
  // Without an intrinsic size the image keeps its own ratio inside the box.
  let (rect, aspect) = match intrinsic {
    Some(_) => (
      Frame::new(
        content.x + replaced.placement.offset.x,
        content.y + replaced.placement.offset.y,
        replaced.placement.size.width,
        replaced.placement.size.height,
      ),
      PRESERVE_ASPECT_NONE,
    ),
    None => (content, "xMidYMid meet"),
  };
  let vector = match (&source, intrinsic) {
    (Some(ImageSource::Svg(svg)), Some(_)) => vector_ops(svg, context, replaced.container),
    _ => None,
  };
  let Some(drawing) = vector.or_else(|| {
    raster(
      &image.src,
      source.as_ref(),
      context,
      replaced.container,
      doc,
    )
  }) else {
    return Ok(());
  };

  DocumentDevice::paint(doc, |device| {
    if let Some(clip) = replaced.clip {
      device.push_clip(&clip.into(), frame.translation());
    }
    device.write(|doc| doc.draw(&drawing, rect, aspect));
    if replaced.clip.is_some() {
      device.pop_clip();
    }
  })
}

fn intrinsic_size(source: &ImageSource, context: &RenderContext) -> Option<(f32, f32)> {
  let (width, height) = source.size(&context.sizing);
  (width > 0.0 && height > 0.0).then_some((width, height))
}

/// What an image draws as in SVG output.
pub(crate) enum Drawing {
  /// An SVG image's vector ops, drawn on `canvas`.
  Ops {
    picture: Arc<SvgPicture>,
    canvas: Frame,
  },
  /// A `data:` URL for an `<image>`, with the key and pixel size it can be defined once under.
  Raster {
    href: Rc<str>,
    definition: Option<(ImageKey, (f32, f32))>,
  },
}

impl Drawing {
  /// What a `background-image: url(...)` draws in a `tile`, or `None` when it cannot resolve.
  pub(crate) fn of_url(
    url: &Arc<str>,
    tile: Frame,
    image_size: Size<f32>,
    context: &RenderContext,
    doc: &mut SvgDocument,
  ) -> Option<Self> {
    let source = resolve_image(url, context).ok()?;

    if !source.is_drawable_at(tile.w.round() as u32, tile.h.round() as u32) {
      return None;
    }

    let vector = match &source {
      ImageSource::Svg(svg) => vector_ops(svg, context, image_size),
      _ => None,
    };

    vector.or_else(|| Self::raster_of(url, &source, context, image_size, doc))
  }

  /// What `glyph`'s image draws over `size`, the em box its cluster takes.
  pub(crate) fn of_glyph(
    glyph: &ImageGlyph,
    size: Size<f32>,
    doc: &mut SvgDocument,
  ) -> Option<Self> {
    let (image, host) = (glyph.image(), glyph.host());

    if !image.is_drawable_at(size.width.ceil() as u32, size.height.ceil() as u32) {
      return None;
    }

    let vector = match image {
      ImageSource::Svg(svg) => vector_ops(svg, host, size),
      _ => None,
    };

    vector.or_else(|| Self::raster_of(glyph.src(), image, host, size, doc))
  }

  /// `source`, resolved from `src` and drawn at `viewport`, as a `data:` URL encoded once per
  /// document.
  fn raster_of(
    src: &Arc<str>,
    source: &ImageSource,
    context: &RenderContext,
    viewport: Size<f32>,
    doc: &mut SvgDocument,
  ) -> Option<Self> {
    let svg = matches!(source, ImageSource::Svg(_));
    let key = ImageKey::Src {
      src: Arc::clone(src),
      current_color: (svg && context.is_svg_element())
        .then_some(context.current_color.to_rgba8().0),
      viewport: svg.then(|| [viewport.width.to_bits(), viewport.height.to_bits()]),
    };
    let href = doc.image_href(&key, || loaded_data_url(source, context, viewport))?;
    // An SVG is defined at the size it is drawn, which its media queries and the color probe read.
    let size = if svg {
      (viewport.width > 0.0 && viewport.height > 0.0).then_some((viewport.width, viewport.height))
    } else {
      pixel_size(source)
    };

    Some(Self::Raster {
      href,
      definition: size.map(|size| (key, size)),
    })
  }
}

/// The image `src` names, drawn at `viewport`, keyed by its `src` when it has one so a repeat
/// reuses its encoding.
fn raster(
  src: &ImageSourceInput,
  source: Option<&ImageSource>,
  context: &RenderContext,
  viewport: Size<f32>,
  doc: &mut SvgDocument,
) -> Option<Drawing> {
  if let (ImageSourceInput::Url(url), Some(source)) = (src, source) {
    return Drawing::raster_of(url, source, context, viewport, doc);
  }

  data_url(src, context, viewport).map(|href| Drawing::Raster {
    href: href.into(),
    definition: None,
  })
}

/// The pixel size `source` is encoded at, which its `<defs>` entry takes.
fn pixel_size(source: &ImageSource) -> Option<(f32, f32)> {
  let (width, height) = match source {
    ImageSource::Bitmap(buffer) => (buffer.width() as f32, buffer.height() as f32),
    ImageSource::Encoded(encoded) => {
      let (width, height) = encoded.dimensions();

      (width as f32, height as f32)
    }
    ImageSource::Animated(animated) => {
      let (width, height) = animated.dimensions();

      (width as f32, height as f32)
    }
    ImageSource::Svg(svg) => svg.dimensions(),
    _ => return None,
  };

  (width > 0.0 && height > 0.0).then_some((width, height))
}

/// `svg`'s ops laid out at `viewport`, Blink's container size, when SVG elements can express every
/// op.
fn vector_ops(svg: &SvgSource, context: &RenderContext, viewport: Size<f32>) -> Option<Drawing> {
  let picture = svg.picture(context, viewport);

  (viewport.width > 0.0 && viewport.height > 0.0 && is_vector(picture.ops())).then(|| {
    Drawing::Ops {
      picture,
      canvas: Frame::new(0.0, 0.0, viewport.width, viewport.height),
    }
  })
}

impl SvgDocument {
  /// Draws `drawing` stretched over `rect`, an `<image>` keeping `aspect`.
  pub(crate) fn draw(&mut self, drawing: &Drawing, rect: Frame, aspect: &str) -> io::Result<()> {
    match drawing {
      Drawing::Ops { picture, canvas } => self.svg_image(picture.ops(), *canvas, rect),
      Drawing::Raster {
        href,
        definition: Some((key, natural)),
      } if aspect == PRESERVE_ASPECT_NONE => self.image_use(key, href, *natural, rect),
      Drawing::Raster { href, .. } => self.image(rect, href, Some(aspect)),
    }
  }

  /// Writes an SVG image's `ops`, drawn on `canvas`, stretched over `rect`.
  fn svg_image(&mut self, ops: &[SvgOp], canvas: Frame, rect: Frame) -> io::Result<()> {
    let clip = self.clip_path(&canvas.path_data(), FillRule::NonZero, None)?;
    let transform = Affine {
      a: rect.w / canvas.w,
      b: 0.0,
      c: 0.0,
      d: rect.h / canvas.h,
      x: rect.x,
      y: rect.y,
    };
    let group = self.begin_group(transform, 1.0, Some(&clip), None)?;
    let isolated = self.begin_isolate_group()?;

    self.svg_ops(ops)?;
    self.end_group(isolated)?;
    self.end_group(group)
  }
}

fn data_url(
  src: &ImageSourceInput,
  context: &RenderContext,
  viewport: Size<f32>,
) -> Option<String> {
  match src {
    // Embed the original encoded bytes losslessly. SVG markup resolves into a
    // parsed source first so the host `color` can reach `currentColor`.
    ImageSourceInput::Buffer(bytes) => match sniff_mime(bytes) {
      "image/svg+xml" => src
        .resolve(context)
        .ok()
        .and_then(|s| loaded_data_url(&s, context, viewport)),
      mime => Some(to_data_url(mime, bytes)),
    },
    ImageSourceInput::Loaded(source) => loaded_data_url(source, context, viewport),
    // Only resolvable when the render supplied a resource map (usually empty).
    ImageSourceInput::Url(_) => src
      .resolve(context)
      .ok()
      .and_then(|s| loaded_data_url(&s, context, viewport)),
    _ => None,
  }
}

fn loaded_data_url(
  source: &ImageSource,
  context: &RenderContext,
  viewport: Size<f32>,
) -> Option<String> {
  match source {
    ImageSource::Bitmap(buffer) => buffer
      .encode_png()
      .map(|png| to_data_url("image/png", &png)),
    ImageSource::Encoded(encoded) => {
      Some(to_data_url(sniff_mime(encoded.bytes()), encoded.bytes()))
    }
    ImageSource::Animated(animated) => {
      let (width, height) = animated.dimensions();
      animated
        .sample(
          context.time_ms(),
          width,
          height,
          ImageScalingAlgorithm::Auto,
          context.warnings(),
        )
        .0
        .encode_png()
        .map(|png| to_data_url("image/png", &png))
    }
    ImageSource::Svg(svg) => Some(to_data_url(
      "image/svg+xml",
      svg.embedded_source(context, viewport).as_bytes(),
    )),
    _ => None,
  }
}

#[cfg(test)]
mod tests {
  use takumi_core::{
    Fonts,
    diagnostics::{WarningCode, Warnings},
    layout::node::Node,
    resources::image::ImageSource,
    viewport::Viewport,
  };

  use crate::{SvgOptions, render_with_warnings};

  #[test]
  fn reports_a_corrupt_frame_to_the_svg_render_that_samples_it() {
    // Two 1x1 frames of 100 ms each. Only the second lacks pixel data.
    let mut gif = b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff".to_vec();
    for data in [b"\x44\x01", b"\x2c\x01"] {
      gif.extend_from_slice(b"\x21\xf9\x04\0\x0a\0\0\0\x2c\0\0\0\0\x01\0\x01\0\0\x02\x02");
      gif.extend_from_slice(data);
      gif.push(0);
    }
    gif.push(0x3b);
    let image = ImageSource::from_bytes(&gif).unwrap();
    let fonts = Fonts::default();
    for time in [0, 100] {
      let options = SvgOptions::builder()
        .fonts(&fonts)
        .viewport(Viewport::new((8, 8)))
        .node(Node::container([Node::image("a.gif")]))
        .images([("a.gif".into(), image.clone())].into())
        .time_ms(time)
        .build();
      let (svg, warnings) = Warnings::collect(|warnings| render_with_warnings(options, warnings));
      assert!(svg.unwrap().contains("data:image/png"));
      assert_eq!(warnings.len(), usize::from(time == 100));
      if time == 100 {
        assert_eq!(warnings[0].code(), WarningCode::ImageDecodeFailed);
      }
    }
  }
}
