//! An SVG image written as the vector ops takumi-core flattens it to, so its text draws in the
//! fonts the render registered instead of whatever the viewer falls back to.

use std::{
  hash::{Hash, Hasher},
  io,
};

use takumi_core::{
  paint::SpreadMethod,
  path_data::path_data,
  resources::{
    deflate::Deflating,
    image::{
      SvgGradient, SvgImageData, SvgOp, SvgOpPaint, SvgStrokeStyle, sniff_mime, to_data_url,
    },
  },
  style::{Affine, FillRule, ImageScalingAlgorithm, LineCap, LineJoin, ToCss},
};
use xxhash_rust::xxh3::Xxh3Default;

use crate::{Frame, GradientStop, ImageKey, Rgba, SvgDocument, href::png_data_url};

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
  /// Writes `ops`, each `Push*` as a `<g>` its `Pop` closes.
  pub(crate) fn svg_ops(&mut self, ops: &[SvgOp]) -> io::Result<()> {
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
          let (token, reference) = self.begin_mask(*luminance)?;

          self.svg_ops(ops)?;
          self.end_mask(token)?;
          groups.push(self.begin_masked_group(&reference)?);
        }
        SvgOp::Pop => {
          if let Some(group) = groups.pop() {
            self.end_group(group)?;
          }
        }
        SvgOp::Draw {
          path, fill, stroke, ..
        } => {
          let fill_paint = match fill {
            Some(fill) => Some((self.svg_paint(&fill.paint)?, fill.opacity, fill.evenodd)),
            None => None,
          };
          let stroke_paint = match stroke {
            Some(stroke) => Some((self.svg_paint(&stroke.paint)?, stroke)),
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
  fn svg_paint(&mut self, paint: &SvgOpPaint) -> io::Result<String> {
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
        self.svg_ops(ops)?;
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
