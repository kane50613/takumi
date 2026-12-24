//! Draws the flattened ops of an SVG or a color glyph onto a writer surface, leaving out a group's
//! SVG filters.

use takumi_core::{
  geometry::Point,
  resources::image::{SvgFill, SvgGradient, SvgOp, SvgOpPaint, SvgStrokeStyle},
  style::{Affine, Color, FillRule, MaskType},
};
#[cfg(feature = "images")]
use takumi_core::{geometry::Size, resources::image::SvgImageData};

use crate::{
  filter::{ColorFilter, filtered},
  paint::{draw_stream, normalized, pdf_path},
  writer::{
    color::rgb,
    mask::Mask,
    paint::{Fill, LinearGradient, Paint, Pattern, RadialGradient, Stop, Stroke, SweepGradient},
    surface::Surface,
  },
};
#[cfg(feature = "images")]
use crate::{paint::bitmap_image, raster::embedded_image, writer::image::Image as PdfImage};

/// Draws SVG ops in the colors a CSS `filter` leaves them.
pub(crate) struct SvgPainter<'a> {
  filter: Option<&'a ColorFilter>,
}

impl<'a> SvgPainter<'a> {
  pub(crate) const fn new(filter: Option<&'a ColorFilter>) -> Self {
    Self { filter }
  }

  /// Draws `ops` onto `surface`, then resets its fill and stroke.
  pub(crate) fn draw(&self, surface: &mut Surface, ops: &[SvgOp]) {
    self.draw_ops(surface, ops);
    surface.set_fill(None);
    surface.set_stroke(None);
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

          surface.set_fill(fill);
          surface.set_stroke(stroke);
          surface.draw_path(&path);
        }
        #[cfg(not(feature = "images"))]
        SvgOp::Image { .. } => {}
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
          let Some(image) = self.image(data) else {
            continue;
          };

          surface.draw_image(image, size);
        }
      }
    }
  }

  /// An encoded bitmap embeds as it came, unless the filter recolors it or it does not embed.
  #[cfg(feature = "images")]
  fn image(&self, data: &SvgImageData) -> Option<PdfImage> {
    if let (SvgImageData::Encoded(bytes), None) = (data, self.filter)
      && let Some(image) = embedded_image(bytes)
    {
      return Some(image);
    }

    Some(bitmap_image(&data.decode()?, self.filter))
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
  fn filtered_color(&self, color: Color, opacity: f32) -> (rgb::Color, f32) {
    let [red, green, blue, alpha] = filtered(self.filter, color);

    (
      rgb::Color::new(red, green, blue),
      opacity * f32::from(alpha) / 255.0,
    )
  }

  /// `paint` for a fill or stroke of `opacity`, with the opacity the filter leaves it.
  fn paint(&self, paint: &SvgOpPaint, opacity: f32, surface: &mut Surface) -> (Paint, f32) {
    match paint {
      SvgOpPaint::Color(color) => {
        let (color, opacity) = self.filtered_color(*color, opacity);

        (color.into(), opacity)
      }
      SvgOpPaint::Linear {
        start,
        end,
        gradient,
      } => (
        LinearGradient {
          x1: start.x,
          y1: start.y,
          x2: end.x,
          y2: end.y,
          transform: gradient.transform,
          spread_method: gradient.spread,
          stops: self.gradient_stops(gradient),
          anti_alias: false,
        }
        .into(),
        opacity,
      ),
      SvgOpPaint::Radial {
        center,
        radius,
        focal,
        focal_radius,
        gradient,
      } => (
        RadialGradient {
          cx: center.x,
          cy: center.y,
          cr: *radius,
          fx: focal.x,
          fy: focal.y,
          fr: *focal_radius,
          transform: gradient.transform,
          spread_method: gradient.spread,
          stops: self.gradient_stops(gradient),
          anti_alias: false,
        }
        .into(),
        opacity,
      ),
      SvgOpPaint::Sweep {
        center,
        start_angle,
        end_angle,
        gradient,
      } => (
        SweepGradient {
          cx: center.x,
          cy: center.y,
          start_angle: *start_angle,
          end_angle: *end_angle,
          transform: gradient.transform,
          spread_method: gradient.spread,
          stops: self.gradient_stops(gradient),
          anti_alias: false,
        }
        .into(),
        opacity,
      ),
      SvgOpPaint::Pattern {
        ops,
        transform,
        width,
        height,
      } => (
        Pattern {
          stream: draw_stream(surface, |tile| self.draw_ops(tile, ops)),
          transform: *transform,
          width: *width,
          height: *height,
        }
        .into(),
        opacity,
      ),
    }
  }

  fn gradient_stops(&self, gradient: &SvgGradient) -> Vec<Stop> {
    gradient
      .stops
      .iter()
      .map(|stop| {
        let (color, opacity) = self.filtered_color(stop.color, stop.opacity);

        Stop {
          offset: normalized(stop.offset),
          color: color.into(),
          opacity: normalized(opacity),
        }
      })
      .collect()
  }
}

const fn fill_rule(evenodd: bool) -> FillRule {
  if evenodd {
    FillRule::EvenOdd
  } else {
    FillRule::NonZero
  }
}
