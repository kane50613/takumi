//! An SVG image or a color glyph written as the vector ops takumi-core flattens it to, so an
//! image's text draws in the fonts the render registered instead of whatever the viewer falls back to.

use std::{
  f32::consts::TAU,
  hash::{Hash, Hasher},
  io,
};

use takumi_core::{
  geometry::{Point, Rect},
  paint::SpreadMethod,
  path_data::path_data,
  resources::{
    deflate::Deflating,
    glyph::outline_ink,
    image::{
      SvgFill, SvgGradient, SvgImageData, SvgOp, SvgOpPaint, SvgStrokeStyle, sniff_mime,
      to_data_url,
    },
  },
  style::{Affine, FillRule, ImageScalingAlgorithm, LineCap, LineJoin, ToCss},
};
use xxhash_rust::xxh3::Xxh3Default;

use crate::{
  Frame, GradientStop, ImageKey, Rgba, SvgDocument, gradient::CONIC_WEDGES, href::png_data_url,
};

/// The color `gradient` paints at `position`, `None` without stops.
fn color_at(gradient: &SvgGradient, position: f32) -> Option<Rgba> {
  let position = match gradient.spread {
    SpreadMethod::Pad => position.clamp(0.0, 1.0),
    SpreadMethod::Repeat => position.rem_euclid(1.0),
    SpreadMethod::Reflect => 1.0 - (position.rem_euclid(2.0) - 1.0).abs(),
  };
  let after = gradient
    .stops
    .partition_point(|stop| stop.offset <= position);
  let from = gradient.stops.get(after.saturating_sub(1))?;
  let to = gradient.stops.get(after).unwrap_or(from);
  let span = to.offset - from.offset;
  let t = if span > 0.0 {
    ((position - from.offset) / span).clamp(0.0, 1.0)
  } else {
    0.0
  };
  let mix = |from: f32, to: f32| (from + (to - from) * t).round() as u8;
  let channel = |index: usize| mix(f32::from(from.color.0[index]), f32::from(to.color.0[index]));

  Some(Rgba([
    channel(0),
    channel(1),
    channel(2),
    mix(from.opacity * 255.0, to.opacity * 255.0),
  ]))
}

/// Whether SVG elements can express all of `ops`, which leaves out filters.
pub(crate) fn is_vector(ops: &[SvgOp]) -> bool {
  ops.iter().all(|op| match op {
    SvgOp::PushFilter(_) => false,
    SvgOp::PushMask { ops, .. } => is_vector(ops),
    SvgOp::Draw { fill, stroke, .. } => fill
      .iter()
      .map(|fill| &fill.paint)
      .chain(stroke.iter().map(|stroke| &stroke.paint))
      .all(|paint| match paint {
        SvgOpPaint::Pattern { ops, .. } => is_vector(ops),
        _ => true,
      }),
    _ => true,
  })
}

impl SvgDocument {
  /// Writes `ops`, each `Push*` as a `<g>` its `Pop` closes, with their masks covering `region`.
  pub(crate) fn svg_ops(&mut self, ops: &[SvgOp], region: Frame) -> io::Result<()> {
    let mut groups = Vec::new();

    for op in ops {
      match op {
        SvgOp::PushTransform(transform) => {
          groups.push(self.begin_group(*transform, 1.0, None, None)?);
        }
        SvgOp::PushClip { path, evenodd, .. } => {
          let clip = self.clip_path(
            &path_data(path, Affine::IDENTITY),
            fill_rule(*evenodd),
            None,
          )?;

          groups.push(self.begin_group(Affine::IDENTITY, 1.0, Some(&clip), None)?);
        }
        SvgOp::PushBlend { blend, .. } => {
          groups.push(self.begin_blend_group(&blend.to_css_string())?)
        }
        SvgOp::PushIsolation { .. } => groups.push(self.begin_isolate_group()?),
        SvgOp::PushOpacity { opacity, .. } => {
          groups.push(self.begin_group(Affine::IDENTITY, *opacity, None, None)?);
        }
        SvgOp::PushMask { ops, luminance } => {
          let (token, reference) = self.begin_mask(*luminance, region)?;

          self.svg_ops(ops, region)?;
          self.end_mask(token)?;
          groups.push(self.begin_masked_group(&reference)?);
        }
        SvgOp::Pop => {
          if let Some(group) = groups.pop() {
            self.end_group(group)?;
          }
        }
        SvgOp::Draw {
          path,
          fill:
            Some(SvgFill {
              paint:
                SvgOpPaint::Sweep {
                  center,
                  start_angle,
                  end_angle,
                  gradient,
                },
              opacity,
              ..
            }),
          ..
        } => {
          let clip = self.begin_clipped_group(&path_data(path, Affine::IDENTITY))?;
          let group = self.begin_group(gradient.transform, *opacity, None, None)?;
          let bounds = outline_ink(path, None)
            .and_then(|(left, top, right, bottom)| Rect::from_ltrb(left, top, right, bottom))
            .and_then(|bounds| bounds.transformed(gradient.transform.skia_invert()?));

          if let Some(bounds) = bounds {
            self.sweep(gradient, *center, [*start_angle, *end_angle], bounds)?;
          }
          self.end_group(group)?;
          self.end_group(clip)?;
        }
        SvgOp::Draw {
          path, fill, stroke, ..
        } => {
          let fill_paint = match fill {
            Some(fill) => Some((
              self.svg_paint(&fill.paint, region)?,
              fill.opacity,
              fill.evenodd,
            )),
            None => None,
          };
          let stroke_paint = match stroke {
            Some(stroke) => Some((self.svg_paint(&stroke.paint, region)?, stroke)),
            None => None,
          };

          self.start_tag("path");
          self.attr_path_data("d", path, Affine::IDENTITY);
          match fill_paint {
            Some((paint, opacity, evenodd)) => {
              self.attr_raw("fill", &paint);
              self.attr_opacity("fill-opacity", opacity);
              if evenodd {
                self.attr_raw("fill-rule", "evenodd");
              }
            }
            None => self.attr_raw("fill", "none"),
          }
          if let Some((paint, stroke)) = stroke_paint {
            self.write_stroke_attrs(&paint, stroke);
          }
          self.finish_empty_tag();
        }
        // `is_vector` keeps filters out, but the matching `Pop` still closes a group.
        SvgOp::PushFilter(_) => {
          groups.push(self.begin_group(Affine::IDENTITY, 1.0, None, None)?);
        }
        SvgOp::Image {
          data,
          width,
          height,
          rendering,
        } => {
          let key = ImageKey::SvgBitmap(digest(data));
          let Some(href) = self.image_href(&key, || image_href(data)) else {
            continue;
          };
          let rect = Frame::new(0.0, 0.0, *width, *height);

          if *rendering == ImageScalingAlgorithm::Pixelated {
            self.start_tag("image");
            self.attr_frame(rect);
            self.attr_href(&href);
            self.attr_raw("image-rendering", "pixelated");
            self.finish_empty_tag();
          } else {
            self.image_use(&key, &href, (*width, *height), rect)?;
          }
        }
      }
    }

    Ok(())
  }

  /// Fills `bounds` with a sweep `gradient` as wedges, which SVG has no gradient for.
  fn sweep(
    &mut self,
    gradient: &SvgGradient,
    center: Point<f32>,
    [start, end]: [f32; 2],
    bounds: Rect<f32>,
  ) -> io::Result<()> {
    let radius = [bounds.left, bounds.right]
      .into_iter()
      .flat_map(|x| [bounds.top, bounds.bottom].map(|y| center.distance(Point::new(x, y))))
      .fold(0.0_f32, f32::max);
    // The wedges' chords fall short of the arc between their corners.
    let reach = radius / (TAU / CONIC_WEDGES as f32).cos();
    // An opaque wedge runs on under the next one, so no seam shows between them.
    let opaque = gradient.stops.iter().all(|stop| stop.opacity >= 1.0);
    let at = |index: f32| {
      let (sin, cos) = (index / CONIC_WEDGES as f32 * TAU).sin_cos();

      (center.x + reach * cos, center.y + reach * sin)
    };

    for index in 0..CONIC_WEDGES {
      let angle = (index as f32 + 0.5) / CONIC_WEDGES as f32 * 360.0;
      let position = (angle - start) / (end - start).max(f32::EPSILON);

      if let Some(fill) = color_at(gradient, position).filter(|fill| fill.0[3] > 0) {
        let overlap = if opaque && index + 1 < CONIC_WEDGES {
          0.5
        } else {
          0.0
        };

        self.fill_wedge(
          [
            (center.x, center.y),
            at(index as f32),
            at(index as f32 + 1.0 + overlap),
          ],
          fill,
        )?;
      }
    }

    Ok(())
  }

  fn write_stroke_attrs(&mut self, paint: &str, stroke: &SvgStrokeStyle) {
    self.attr_raw("stroke", paint);
    self.attr_opacity("stroke-opacity", stroke.opacity);
    self.attr_num("stroke-width", stroke.width);
    if stroke.miter_limit != 4.0 {
      self.attr_num("stroke-miterlimit", stroke.miter_limit);
    }
    match stroke.cap {
      LineCap::Butt => {}
      LineCap::Round => self.attr_raw("stroke-linecap", "round"),
      LineCap::Square => self.attr_raw("stroke-linecap", "square"),
    }
    match stroke.join {
      LineJoin::Miter => {}
      LineJoin::Round => self.attr_raw("stroke-linejoin", "round"),
      LineJoin::Bevel => self.attr_raw("stroke-linejoin", "bevel"),
    }
    if let Some((array, offset)) = &stroke.dash {
      self.attr_num_list("stroke-dasharray", array);
      self.attr_num("stroke-dashoffset", *offset);
    }
  }

  /// The `fill` or `stroke` value for `paint`, defining its gradient or pattern first.
  fn svg_paint(&mut self, paint: &SvgOpPaint, region: Frame) -> io::Result<String> {
    match paint {
      SvgOpPaint::Color(color) => Ok(Rgba(color.0).hex()),
      SvgOpPaint::Linear {
        start,
        end,
        gradient,
      } => self.svg_gradient("linearGradient", "lg", gradient, |doc| {
        doc.attr_num("x1", start.x);
        doc.attr_num("y1", start.y);
        doc.attr_num("x2", end.x);
        doc.attr_num("y2", end.y);
      }),
      SvgOpPaint::Radial {
        center,
        radius,
        focal,
        focal_radius,
        gradient,
      } => self.svg_gradient("radialGradient", "rg", gradient, |doc| {
        doc.attr_num("cx", center.x);
        doc.attr_num("cy", center.y);
        doc.attr_num("r", *radius);
        doc.attr_num("fx", focal.x);
        doc.attr_num("fy", focal.y);
        if *focal_radius != 0.0 {
          doc.attr_num("fr", *focal_radius);
        }
      }),
      // `svg_ops` fills with one through `sweep`, and nothing strokes with one.
      SvgOpPaint::Sweep { .. } => Ok("none".to_owned()),
      SvgOpPaint::Pattern {
        ops,
        transform,
        width,
        height,
      } => {
        let (id, reference) = self.alloc_id("pat");

        self.start_tag("pattern");
        self.attr_raw("id", &id);
        self.attr_raw("patternUnits", "userSpaceOnUse");
        self.attr_matrix("patternTransform", *transform);
        self.attr_num("width", *width);
        self.attr_num("height", *height);
        self.finish_open_tag();
        self.svg_ops(ops, region)?;
        self.close_tag("pattern");

        Ok(reference)
      }
    }
  }

  /// Defines `gradient` as a `name` element with `geometry`, and returns its `url(#id)`.
  fn svg_gradient(
    &mut self,
    name: &str,
    id_prefix: &str,
    gradient: &SvgGradient,
    geometry: impl FnOnce(&mut Self),
  ) -> io::Result<String> {
    let transform = gradient.transform;
    let stops: Vec<GradientStop> = gradient
      .stops
      .iter()
      .map(|stop| {
        let [red, green, blue, _] = stop.color.0;

        GradientStop {
          offset: stop.offset,
          color: Rgba([red, green, blue, (stop.opacity * 255.0).round() as u8]),
        }
      })
      .collect();

    self.write_gradient(
      name,
      id_prefix,
      gradient.spread == SpreadMethod::Repeat,
      &stops,
      |doc| {
        geometry(doc);
        if !transform.is_identity() {
          doc.attr_matrix("gradientTransform", transform);
        }
        if gradient.spread == SpreadMethod::Reflect {
          doc.attr_raw("spreadMethod", "reflect");
        }
      },
    )
  }
}

/// The `data:` URL of an image op's pixels.
/// A digest of `data`'s bytes or pixels, which keys its one encoding.
fn digest(data: &SvgImageData) -> u64 {
  let mut hasher = Xxh3Default::new();

  match data {
    SvgImageData::Encoded(bytes) => bytes.hash(&mut hasher),
    SvgImageData::Bitmap(buffer) => {
      (buffer.width(), buffer.height(), buffer.data()).hash(&mut hasher)
    }
  }
  hasher.finish()
}

fn image_href(data: &SvgImageData) -> Option<Deflating<String>> {
  match data {
    SvgImageData::Encoded(bytes) => Some(Deflating::ready(to_data_url(sniff_mime(bytes), bytes))),
    SvgImageData::Bitmap(buffer) => png_data_url(buffer),
  }
}

fn fill_rule(evenodd: bool) -> FillRule {
  if evenodd {
    FillRule::EvenOdd
  } else {
    FillRule::NonZero
  }
}
