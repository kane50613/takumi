//! The `image` element, after Blink's `LayoutSVGImage` and `SVGImagePainter`: a bitmap or a
//! nested SVG, fitted into its rectangle by `preserveAspectRatio`.

use std::{mem, rc::Rc};

use super::{Bounds, Scope, Styled, SvgLayout, view_box::PreserveAspectRatio};
#[cfg(feature = "gif")]
use crate::resources::image_decoder::{GifFrames, Replays, gif_dimensions};
use crate::{
  geometry::{Rect, Size},
  resources::{
    data_url::DataUrl,
    image::{SvgImageData, SvgOp},
    image_decoder::{DetectedImageFormat, bitmap_dimensions, detect_image_format},
  },
  style::{Affine, ImageScalingAlgorithm, Length, Size as SizeValue, Visibility},
  svg::{SvgDocument, SvgHost, length::LengthAxis},
};

/// How deep SVG images may nest in SVG images.
const MAXIMUM_IMAGE_DEPTH: usize = 8;

/// What an `image` refers to, decoded once.
#[derive(Clone)]
pub(super) enum ImageContent {
  /// The pixels, none where a frame has none to draw but keeps its place.
  Bitmap(Option<SvgImageData>),
  /// An SVG document, which lays out at the container size of each place it draws.
  Svg(Rc<SvgDocument>),
}

/// How an image is fitted into the rectangle it draws in.
#[derive(Clone, Copy)]
pub(super) struct Placement {
  pub(super) aspect: PreserveAspectRatio,
  pub(super) rect: Rect<f32>,
  pub(super) rendering: ImageScalingAlgorithm,
  pub(super) visible: bool,
}

/// What an `href` holds.
enum Source {
  Bitmap(Vec<u8>),
  Gif(Vec<u8>),
  Svg(Vec<u8>),
}

impl SvgLayout<'_> {
  pub(super) fn convert_image(&mut self, styled: &Styled, scope: &Scope) -> Bounds {
    let (content, natural) = self.cached_image_content(styled.index)?;
    let style = styled.style();
    let geometry = &style.svg_geometry_data;
    let side = |size: &SizeValue, axis| match size {
      SizeValue::Length(length) if !matches!(length, Length::Auto) => {
        Some(self.px(styled, scope, length, axis))
      }
      _ => None,
    };
    // A side that is not given follows the ratio of the image.
    let (width, height) = match (
      side(&style.box_data.width, LengthAxis::X),
      side(&style.box_data.height, LengthAxis::Y),
    ) {
      (Some(width), Some(height)) => (width, height),
      (Some(width), None) => (width, natural.height * (width / natural.width)),
      (None, Some(height)) => (natural.width * (height / natural.height), height),
      (None, None) => (natural.width, natural.height),
    };
    let placement = Placement {
      aspect: self.aspect_ratio(styled.index),
      rect: Rect::positive_from_xywh(
        self.px(styled, scope, &geometry.x, LengthAxis::X),
        self.px(styled, scope, &geometry.y, LengthAxis::Y),
        width,
        height,
      )?,
      rendering: match style.misc_inherited_data.image_rendering {
        ImageScalingAlgorithm::Pixelated => ImageScalingAlgorithm::Pixelated,
        _ => ImageScalingAlgorithm::Auto,
      },
      visible: style.inherited_data.visibility == Visibility::Visible,
    };

    self.draw_image(content, natural, placement, scope)
  }

  /// Draws `content` scaled and aligned into the rectangle of `placement`, and cropped to it when
  /// the aspect ratio slices.
  pub(super) fn draw_image(
    &mut self,
    content: ImageContent,
    natural: Size<f32>,
    placement: Placement,
    scope: &Scope,
  ) -> Bounds {
    let Placement { aspect, rect, .. } = placement;
    let target = Size::new(rect.width(), rect.height());
    // Blink's `ComputeImageViewportSize`.
    let size = match &content {
      ImageContent::Svg(document) if aspect.stretches() => {
        document.size.intrinsic.concrete_object_size(target)
      }
      ImageContent::Svg(_) => target,
      _ => natural,
    };
    let fitted = if aspect.stretches() {
      target
    } else {
      size.fitted_to(target, aspect.slice)
    };
    let (x, y) = aspect.aligned_position(
      rect.left,
      rect.top,
      rect.width() - fitted.width,
      rect.height() - fitted.height,
    );
    let fitted = Rect::positive_from_xywh(x, y, fitted.width, fitted.height)?;
    let transform = Affine {
      a: fitted.width() / size.width,
      b: 0.0,
      c: 0.0,
      d: fitted.height() / size.height,
      x: fitted.left,
      y: fitted.top,
    };
    let crop = aspect.slice.then_some(rect);

    self.layer(Affine::IDENTITY, crop, scope, |layout, scope| {
      layout.layer(transform, None, scope, |layout, _| {
        if placement.visible && !layout.measures {
          match content {
            ImageContent::Bitmap(Some(data)) => layout.push(SvgOp::Image {
              data,
              width: size.width,
              height: size.height,
              rendering: placement.rendering,
            }),
            ImageContent::Svg(document) => layout.nested_document(&document, size)?,
            ImageContent::Bitmap(None) => {}
          }
        }

        Some(Rect {
          left: 0.0,
          right: size.width,
          top: 0.0,
          bottom: size.height,
        })
      })
    })
  }

  /// What the `image` at `index` shows, decoded once however many `use` elements instantiate it.
  fn cached_image_content(&mut self, index: usize) -> Option<(ImageContent, Size<f32>)> {
    if let Some(cached) = self.images.get(&index) {
      return cached.clone();
    }

    let content = self
      .attribute(index, "href")
      .and_then(|href| self.image_content(href));

    self.images.insert(index, content.clone());
    content
  }

  /// What an `image` shows, and its natural size. Only `data:` URLs load, as files and the network
  /// are not the image's to read.
  pub(super) fn image_content(&mut self, href: &str) -> Option<(ImageContent, Size<f32>)> {
    if !self.budget.spend_image_bytes(href.len()) {
      return None;
    }

    let DataUrl { mime, bytes: data } = DataUrl::decode(href).ok()?;
    let source = match mime.as_str() {
      "image/jpg" | "image/jpeg" | "image/pjpeg" | "image/png" | "image/x-png" | "image/apng"
      | "image/webp" => Source::Bitmap(data),
      "image/gif" => Source::Gif(data),
      "image/svg+xml" => Source::Svg(data),
      "text/plain" => match detect_image_format(&data) {
        Some(DetectedImageFormat::Gif) => Source::Gif(data),
        Some(_) => Source::Bitmap(data),
        None => Source::Svg(data),
      },
      _ => return None,
    };

    match source {
      Source::Bitmap(data) => {
        let (width, height) = bitmap_dimensions(
          &data,
          self.styles.root_context().resources.cache().image_limits(),
        )?
        .ok()?;
        let size = positive_size(width as f32, height as f32)?;

        Some((
          ImageContent::Bitmap(Some(SvgImageData::Encoded(data.into()))),
          size,
        ))
      }
      Source::Gif(data) => self.gif_content(data),
      Source::Svg(data) => {
        if self.image_depth >= MAXIMUM_IMAGE_DEPTH {
          return None;
        }

        let document = SvgDocument::parse_nested(
          str::from_utf8(&data).ok()?,
          self.image_depth + 1,
          self.styles.root_context().resources.warnings(),
        )
        .ok()?;
        let (width, height) = document.canvas_size();
        let size = positive_size(width, height)?;

        Some((ImageContent::Svg(Rc::new(document)), size))
      }
    }
  }

  #[cfg(feature = "gif")]
  fn gif_content(&mut self, data: Vec<u8>) -> Option<(ImageContent, Size<f32>)> {
    let limits = self.styles.root_context().resources.cache().image_limits();
    let (width, height) = gif_dimensions(&data, limits).ok()?;
    let size = positive_size(width as f32, height as f32)?;

    // A frame decodes to four bytes a pixel.
    if !self.budget.spend_image_bytes(
      (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4),
    ) {
      return None;
    }

    let frame = GifFrames::new(&data, limits)
      .and_then(|frames| Replays::default().frame(frames, 0, None))
      .ok()
      .flatten();

    Some((ImageContent::Bitmap(frame.map(SvgImageData::Bitmap)), size))
  }

  #[cfg(not(feature = "gif"))]
  fn gif_content(&mut self, _data: Vec<u8>) -> Option<(ImageContent, Size<f32>)> {
    None
  }

  /// Draws a nested SVG image at `size`, none when its root cannot be laid out.
  fn nested_document(&mut self, document: &SvgDocument, size: Size<f32>) -> Option<()> {
    self.push_clip_rect(Rect::positive_from_xywh(0.0, 0.0, size.width, size.height)?);

    let host = SvgHost::Image {
      current_color: None,
      fonts: self.fonts,
      cache: Some(self.styles.root_context().resources.cache()),
      warnings: self.styles.root_context().resources.warnings(),
    };
    let mut layout = SvgLayout::nested(document, host, size, self.image_depth + 1);

    layout.budget = mem::take(&mut self.budget);
    layout.ops = mem::take(&mut self.ops);

    let nested = layout.layout_root();

    self.ops = mem::take(&mut layout.ops);
    self.budget = mem::take(&mut layout.budget);
    self.read(layout.host_reads());
    drop(layout);
    self.pop(1);
    nested
  }
}

fn positive_size(width: f32, height: f32) -> Option<Size<f32>> {
  (width > 0.0 && width.is_finite() && height > 0.0 && height.is_finite())
    .then_some(Size::new(width, height))
}
