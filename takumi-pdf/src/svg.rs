//! Draws flattened SVG ops onto a writer surface, leaving out a group's SVG filters.

use std::sync::Arc;

use takumi_core::{
  geometry::Point,
  resources::image::{SvgFill, SvgGradient, SvgOp, SvgOpPaint, SvgStrokeStyle},
  style::{Affine, Color, FillRule, MaskType},
};
#[cfg(feature = "images")]
use takumi_core::{geometry::Size, resources::image::SvgImageData, style::ImageScalingAlgorithm};

use crate::{
  filter::{ColorFilter, filtered},
  paint::{draw_stream, normalized, pdf_path},
  writer::{
    color::Color as PdfColor,
    mask::Mask,
    paint::{Fill, Gradient, GradientLine, Paint, Pattern, Stop, Stroke},
    surface::Surface,
  },
};
#[cfg(feature = "images")]
use crate::{
  paint::{bitmap_image, filter_size, resized_bitmap},
  raster::embedded_image,
  writer::image::Image as PdfImage,
};

/// Draws SVG ops in the colors a CSS `filter` leaves them.
pub(crate) struct SvgPainter<'a> {
  filter: Option<&'a ColorFilter>,
}

impl<'a> SvgPainter<'a> {
  pub(crate) const fn new(filter: Option<&'a ColorFilter>) -> Self {
    Self { filter }
  }

  /// Draws `ops` onto `surface`, leaving its fill and stroke as the caller set them.
  pub(crate) fn draw(&self, surface: &mut Surface, ops: &[SvgOp]) {
    surface.with_saved_paint(|surface| self.draw_ops(surface, ops));
  }

  fn draw_ops(&self, surface: &mut Surface, ops: &[SvgOp]) {
    for op in ops {
      match op {
        SvgOp::PushTransform(transform) => surface.push_transform(transform),
        SvgOp::PushClip { path, evenodd, .. } => match pdf_path(path, Point::ZERO) {
          Some(path) => surface.push_clip_path(&path, &fill_rule(*evenodd)),
          // The matching `Pop` still comes; keep the layer stack balanced.
          None => surface.push_transform(&Affine::IDENTITY),
        },
        SvgOp::PushBlend { blend, .. } => surface.push_blend_mode(*blend),
        SvgOp::PushIsolation { .. } => surface.push_isolated(),
        SvgOp::PushOpacity { opacity, .. } => surface.push_opacity(normalized(*opacity)),
        SvgOp::PushMask { ops, luminance } => {
          // CSS filters the element after masking, so the mask's own colors stay as drawn.
          let stream = draw_stream(surface, |mask| SvgPainter::new(None).draw_ops(mask, ops));
          let kind = if *luminance {
            MaskType::Luminance
          } else {
            MaskType::Alpha
          };

          surface.push_mask(Mask::new(stream, kind));
        }
        SvgOp::PushFilter(_) => surface.push_transform(&Affine::IDENTITY),
        SvgOp::Pop => surface.pop(),
        SvgOp::Draw {
          path, fill, stroke, ..
        } => {
          let Some(path) = pdf_path(path, Point::ZERO) else {
            continue;
          };
          let fill = fill.as_ref().map(|fill| self.fill(fill, surface));
          let stroke = stroke.as_ref().map(|stroke| self.stroke(stroke, surface));

          if stroke.is_none()
            && let Some(fill) = fill
          {
            surface.fill_path(&path, &fill);
          } else {
            surface.set_fill(fill);
            surface.set_stroke(stroke);
            surface.draw_path(&path);
          }
        }
        #[cfg(feature = "images")]
        SvgOp::Image {
          data,
          width,
          height,
          ..
        } => {
          let Some(size) = Size::positive(*width, *height) else {
            continue;
          };
          let Some(image) = self.image(data, surface.image_sample_size(size)) else {
            continue;
          };

          surface.draw_image(image, size);
        }
        #[cfg(not(feature = "images"))]
        SvgOp::Image { .. } => {}
      }
    }
  }

  /// An encoded bitmap embeds as it came, unless the filter recolors it or it does not embed.
  #[cfg(feature = "images")]
  fn image(&self, data: &SvgImageData, samples: (u32, u32)) -> Option<PdfImage> {
    if let (SvgImageData::Encoded(bytes), None) = (data, self.filter)
      && let Some(image) = embedded_image(bytes.clone().into())
    {
      return Some(image);
    }

    let buffer = data.decode()?;
    let (_, target) = filter_size((buffer.width(), buffer.height()), samples, self.filter);
    let resized = resized_bitmap(&buffer, target, ImageScalingAlgorithm::Auto);
    Some(bitmap_image(
      resized.as_ref().unwrap_or(&buffer),
      self.filter,
    ))
  }

  fn fill(&self, fill: &SvgFill, surface: &mut Surface) -> Fill {
    let (paint, opacity) = self.paint(&fill.paint, fill.opacity, surface);

    Fill {
      paint,
      opacity: normalized(opacity),
      rule: fill_rule(fill.evenodd),
    }
  }

  fn stroke(&self, stroke: &SvgStrokeStyle, surface: &mut Surface) -> Stroke {
    let (paint, opacity) = self.paint(&stroke.paint, stroke.opacity, surface);

    Stroke {
      paint,
      opacity: normalized(opacity),
      outline: stroke.into(),
    }
  }

  /// `color` and `opacity` as the filter leaves them.
  fn filtered_color(&self, color: Color, opacity: f32) -> (PdfColor, f32) {
    let [red, green, blue, alpha] = filtered(self.filter, color);

    (
      PdfColor([red, green, blue]),
      opacity * f32::from(alpha) / 255.0,
    )
  }

  /// `paint` for a fill or stroke of `opacity`, with the opacity the filter leaves it.
  fn paint(&self, paint: &SvgOpPaint, opacity: f32, surface: &mut Surface) -> (Paint, f32) {
    match paint {
      SvgOpPaint::Color(color) => {
        let (color, opacity) = self.filtered_color(*color, opacity);

        (Paint::Color(color), opacity)
      }
      SvgOpPaint::Linear {
        start,
        end,
        gradient,
      } => {
        let line = GradientLine::Linear {
          start: *start,
          end: *end,
        };

        (self.gradient(line, gradient), opacity)
      }
      SvgOpPaint::Radial {
        center,
        radius,
        focal,
        focal_radius,
        gradient,
      } => {
        let line = GradientLine::Radial {
          focal: *focal,
          focal_radius: *focal_radius,
          center: *center,
          radius: *radius,
        };

        (self.gradient(line, gradient), opacity)
      }
      SvgOpPaint::Sweep {
        center,
        start_angle,
        end_angle,
        gradient,
      } => {
        let line = GradientLine::Sweep {
          center: *center,
          angles: [*start_angle, *end_angle],
        };

        (self.gradient(line, gradient), opacity)
      }
      SvgOpPaint::Pattern {
        ops,
        transform,
        width,
        height,
      } => (
        Paint::Pattern(Arc::new(Pattern {
          stream: draw_stream(surface, |tile| self.draw_ops(tile, ops)),
          transform: *transform,
          width: *width,
          height: *height,
        })),
        opacity,
      ),
    }
  }

  fn gradient(&self, line: GradientLine, gradient: &SvgGradient) -> Paint {
    let stops = gradient
      .stops
      .iter()
      .map(|stop| {
        let (color, opacity) = self.filtered_color(stop.color, stop.opacity);

        Stop {
          offset: normalized(stop.offset),
          color,
          opacity: normalized(opacity),
        }
      })
      .collect();

    Paint::Gradient(Gradient {
      line,
      spread: gradient.spread,
      transform: gradient.transform,
      stops,
    })
  }
}

const fn fill_rule(evenodd: bool) -> FillRule {
  if evenodd {
    FillRule::EvenOdd
  } else {
    FillRule::NonZero
  }
}
