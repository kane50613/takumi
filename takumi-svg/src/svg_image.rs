//! An SVG image written as the vector ops takumi-core flattens it to, so its text draws in the
//! fonts the render registered instead of whatever the viewer falls back to.

use takumi_core::{
  content_key::ContentKey,
  paint::SpreadMethod,
  path_data::path_data,
  resources::image::{
    SvgGradient, SvgImageData, SvgOp, SvgOpPaint, SvgStrokeStyle, sniff_mime, to_data_url,
  },
  style::{Affine, FillRule, ImageScalingAlgorithm, LineCap, LineJoin, ToCss},
};

use crate::{Frame, GradientStop, ImageKey, Rgba, SvgDocument, document::Value};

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
        SvgOpPaint::Sweep { .. } => false,
        _ => true,
      }),
    _ => true,
  })
}

impl SvgDocument {
  /// Writes `ops`, each `Push*` as a `<g>` its `Pop` closes.
  pub(crate) fn svg_ops(&mut self, ops: &[SvgOp]) {
    let depth = self.depth();

    for op in ops {
      match op {
        SvgOp::PushTransform(transform) => {
          self.open_group(*transform, 1.0, None, None);
        }
        SvgOp::PushClip { path, evenodd, .. } => {
          let clip = self.clip_path(
            &path_data(path, Affine::IDENTITY),
            fill_rule(*evenodd),
            false,
          );

          self.open_clipped(&clip);
        }
        SvgOp::PushBlend { blend, .. } => self.open_blended(&blend.to_css_string()),
        SvgOp::PushIsolation { .. } => self.open_isolated(),
        SvgOp::PushOpacity { opacity, .. } => {
          self.open_group(Affine::IDENTITY, *opacity, None, None);
        }
        SvgOp::PushMask { ops, luminance } => {
          let reference = self.open_mask(*luminance);

          self.svg_ops(ops);
          self.close();
          self.open_masked(&reference);
        }
        SvgOp::Pop => {
          if self.depth() > depth {
            self.close();
          }
        }
        SvgOp::Draw {
          path, fill, stroke, ..
        } => {
          let fill = fill
            .as_ref()
            .map(|fill| (self.svg_paint(&fill.paint), fill));
          let stroke = stroke
            .as_ref()
            .map(|stroke| (self.svg_paint(&stroke.paint), stroke));

          self.start_tag("path");
          self.attr("d", Value::Path(path, Affine::IDENTITY));
          match fill {
            Some((paint, fill)) => {
              self.attr("fill", Value::Raw(&paint));
              self.attr_opacity("fill-opacity", fill.opacity);
              self.attr_fill_rule("fill-rule", fill_rule(fill.evenodd));
            }
            None => self.attr("fill", Value::Raw("none")),
          }
          if let Some((paint, stroke)) = stroke {
            self.write_stroke_attrs(&paint, stroke);
          }
          self.finish_empty_tag();
        }
        // `is_vector` keeps filters out, but the matching `Pop` still closes a group.
        SvgOp::PushFilter(_) => {
          self.open("g", &[]);
        }
        SvgOp::Image {
          data,
          width,
          height,
          rendering,
        } => {
          let key = ImageKey::SvgBitmap(key_of(data));
          let Some(href) = self.image_href(&key, || image_href(data)) else {
            continue;
          };
          let rect = Frame::new(0.0, 0.0, *width, *height);

          if *rendering == ImageScalingAlgorithm::Pixelated {
            self.start_tag("image");
            self.attr_frame(rect);
            self.attr("href", Value::Escaped(&href));
            self.attr("image-rendering", Value::Raw("pixelated"));
            self.finish_empty_tag();
          } else {
            self.image_use(&key, &href, (*width, *height), rect);
          }
        }
      }
    }
    self.close_to(depth);
  }

  fn write_stroke_attrs(&mut self, paint: &str, stroke: &SvgStrokeStyle) {
    self.attr("stroke", Value::Raw(paint));
    self.attr_opacity("stroke-opacity", stroke.opacity);
    self.attr("stroke-width", Value::Num(stroke.width));
    if stroke.miter_limit != 4.0 {
      self.attr("stroke-miterlimit", Value::Num(stroke.miter_limit));
    }
    match stroke.cap {
      LineCap::Butt => {}
      LineCap::Round => self.attr("stroke-linecap", Value::Raw("round")),
      LineCap::Square => self.attr("stroke-linecap", Value::Raw("square")),
    }
    match stroke.join {
      LineJoin::Miter => {}
      LineJoin::Round => self.attr("stroke-linejoin", Value::Raw("round")),
      LineJoin::Bevel => self.attr("stroke-linejoin", Value::Raw("bevel")),
    }
    if let Some((array, offset)) = &stroke.dash {
      self.attr("stroke-dasharray", Value::Nums(array));
      self.attr("stroke-dashoffset", Value::Num(*offset));
    }
  }

  /// The `fill` or `stroke` value for `paint`, defining its gradient or pattern first.
  fn svg_paint(&mut self, paint: &SvgOpPaint) -> String {
    match paint {
      SvgOpPaint::Color(color) => {
        let mut hex = String::with_capacity(7);

        Rgba(color.0).write_hex(&mut hex);
        hex
      }
      SvgOpPaint::Linear {
        start,
        end,
        gradient,
      } => self.svg_gradient("linearGradient", "lg", gradient, |doc| {
        doc.attr("x1", Value::Num(start.x));
        doc.attr("y1", Value::Num(start.y));
        doc.attr("x2", Value::Num(end.x));
        doc.attr("y2", Value::Num(end.y));
      }),
      SvgOpPaint::Radial {
        center,
        radius,
        focal,
        focal_radius,
        gradient,
      } => self.svg_gradient("radialGradient", "rg", gradient, |doc| {
        doc.attr("cx", Value::Num(center.x));
        doc.attr("cy", Value::Num(center.y));
        doc.attr("r", Value::Num(*radius));
        doc.attr("fx", Value::Num(focal.x));
        doc.attr("fy", Value::Num(focal.y));
        if *focal_radius != 0.0 {
          doc.attr("fr", Value::Num(*focal_radius));
        }
      }),
      SvgOpPaint::Sweep { .. } => String::from("none"),
      SvgOpPaint::Pattern {
        ops,
        transform,
        width,
        height,
      } => {
        let (id, reference) = self.alloc_id("pat");

        self.start_tag("pattern");
        self.attr("id", Value::Raw(&id));
        self.attr("patternUnits", Value::Raw("userSpaceOnUse"));
        self.attr("patternTransform", Value::Matrix(*transform));
        self.attr("width", Value::Num(*width));
        self.attr("height", Value::Num(*height));
        self.finish_open_tag();
        self.svg_ops(ops);
        self.close();
        reference
      }
    }
  }

  /// Defines `gradient` as a `name` element with `geometry`, and returns its `url(#id)`.
  fn svg_gradient(
    &mut self,
    name: &'static str,
    id_prefix: &str,
    gradient: &SvgGradient,
    geometry: impl FnOnce(&mut Self),
  ) -> String {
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
        doc.attr_transform("gradientTransform", transform);
        if gradient.spread == SpreadMethod::Reflect {
          doc.attr("spreadMethod", Value::Raw("reflect"));
        }
      },
    )
  }
}

/// The key of `data`'s bytes or pixels, which finds its one encoding.
fn key_of(data: &SvgImageData) -> ContentKey {
  match data {
    SvgImageData::Encoded(image) => image.content_key(),
    SvgImageData::Bitmap(buffer) => {
      ContentKey::of_value(&(buffer.width(), buffer.height(), buffer.data()))
    }
  }
}

/// The `data:` URL of an image op's pixels.
fn image_href(data: &SvgImageData) -> Option<String> {
  match data {
    SvgImageData::Encoded(image) => Some(to_data_url(sniff_mime(image.bytes()), image.bytes())),
    SvgImageData::Bitmap(buffer) => buffer
      .encode_png()
      .map(|png| to_data_url("image/png", &png)),
  }
}

fn fill_rule(evenodd: bool) -> FillRule {
  if evenodd {
    FillRule::EvenOdd
  } else {
    FillRule::NonZero
  }
}
