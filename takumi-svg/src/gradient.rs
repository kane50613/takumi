//! CSS gradient / background-image → SVG paint emission.

use std::{
  array::from_fn,
  f32::consts::{SQRT_2, TAU},
  io,
  sync::Arc,
};

use takumi_core::{
  context::BoxStyle,
  geometry::{Point, Size},
  layout::background_image_geometry::{BackgroundLayer, ImageTiling},
  paint::{ColorStop, GradientLine, ResolvedGradient, SpreadMethod},
  path_data::{APPROX_CHARS_PER_NUMBER, PathData},
  style::{BackgroundImage, BlendMode, FillRule, ToCss},
};

use crate::{
  Frame, GradientStop, Rgba, SvgDocument,
  image::{Drawing, PRESERVE_ASPECT_NONE},
};

/// How much of a turn one color fills where a conic gradient blends.
const BLENDED_WEDGE: f32 = 1.0 / 180.0;

/// Emits background/mask image layers for one node into an SVG document.
pub(crate) struct LayerEmitter<'a, 'd> {
  context: &'a BoxStyle,
  doc: &'d mut SvgDocument,
}

impl<'a, 'd> LayerEmitter<'a, 'd> {
  pub(crate) fn new(context: &'a BoxStyle, doc: &'d mut SvgDocument) -> Self {
    Self { context, doc }
  }

  /// Emits resolved background or mask layers, bottom first, over a box whose border box is
  /// `border_box`.
  pub(crate) fn layers(
    &mut self,
    layers: &[BackgroundLayer<'_>],
    border_box: Frame,
  ) -> io::Result<()> {
    for layer in layers {
      let blend = (layer.blend_mode != BlendMode::Normal)
        .then(|| {
          self
            .doc
            .begin_blend_group(&layer.blend_mode.to_css_string())
        })
        .transpose()?;

      self.layer(layer.image, &layer.tiling, border_box)?;
      if let Some(blend) = blend {
        self.doc.end_group(blend)?;
      }
    }
    Ok(())
  }

  fn layer(
    &mut self,
    image: &BackgroundImage,
    tiling: &ImageTiling,
    border_box: Frame,
  ) -> io::Result<()> {
    let tile = tiling.tile;
    let dest = Frame::new(
      border_box.x + tiling.dest.left,
      border_box.y + tiling.dest.top,
      tiling.dest.right - tiling.dest.left,
      tiling.dest.bottom - tiling.dest.top,
    );

    // One tile in view draws on its own; a pattern only pays off for several.
    if let Some(Point {
      x: tile_x,
      y: tile_y,
    }) = tiling.lone_origin()
    {
      let rect = Frame::new(
        border_box.x + tile_x,
        border_box.y + tile_y,
        tile.width,
        tile.height,
      );
      let overflows = rect.x < dest.x
        || rect.y < dest.y
        || rect.x + rect.w > dest.x + dest.w
        || rect.y + rect.h > dest.y + dest.h;

      if overflows {
        let token = self.doc.begin_clipped_group(&dest.path_data())?;
        self.tile(image, rect, tiling.image_size)?;
        return self.doc.end_group(token);
      }
      return self.tile(image, rect, tiling.image_size);
    }

    let step = tiling.step();
    let (token, pattern) = self.doc.begin_pattern(Frame::new(
      border_box.x + tiling.phase.x,
      border_box.y + tiling.phase.y,
      step.width,
      step.height,
    ))?;
    self.tile(
      image,
      Frame::new(0.0, 0.0, tile.width, tile.height),
      tiling.image_size,
    )?;
    self.doc.end_pattern(token)?;
    self.doc.rect_paint(dest, &pattern)
  }

  /// Paints one tile of a layer into `rect`, an image rendered at `image_size` stretched over it.
  fn tile(
    &mut self,
    image: &BackgroundImage,
    rect: Frame,
    image_size: Size<f32>,
  ) -> io::Result<()> {
    match image {
      BackgroundImage::Linear(_) | BackgroundImage::Radial(_) | BackgroundImage::Conic(_) => {
        self.gradient(image, rect)
      }
      BackgroundImage::Url(url) => self.url(url, rect, image_size),
      BackgroundImage::None => Ok(()),
    }
  }

  fn url(&mut self, url: &Arc<str>, rect: Frame, image_size: Size<f32>) -> io::Result<()> {
    let Some(drawing) = Drawing::of_url(url, rect, image_size, self.context, self.doc) else {
      return Ok(());
    };

    self.doc.draw(&drawing, rect, PRESERVE_ASPECT_NONE)
  }

  fn gradient(&mut self, image: &BackgroundImage, rect: Frame) -> io::Result<()> {
    let context = self.context;
    let size = Size::new(rect.w, rect.h);
    let Some(gradient) =
      ResolvedGradient::new(image, size, context.zoom(), context.current_color())
    else {
      return Ok(());
    };
    let origin = Point::new(rect.x, rect.y);

    if let GradientLine::Conic { center, from } = gradient.line {
      return self.conic(&gradient, origin + center, from, rect);
    }

    let even = gradient.even_stops();
    let repeating = even.spread == SpreadMethod::Repeat;
    let stops: Vec<GradientStop> = even
      .stops
      .iter()
      .map(|stop| GradientStop {
        offset: stop.offset,
        color: Rgba(stop.color.0),
      })
      .collect();
    let paint = match gradient.line {
      GradientLine::Radial { center, radii } => {
        let radius = radii.width.max(1e-6);
        let center = origin + center;

        self.doc.radial_gradient(
          (center.x, center.y),
          radius * even.end,
          (1.0, radii.height.max(1e-6) / radius),
          repeating,
          &stops,
        )?
      }
      GradientLine::Linear { start, end } => {
        let [start, end] = [even.start, even.end].map(|at| origin + start.lerp(end, at));

        self
          .doc
          .linear_gradient((start.x, start.y), (end.x, end.y), repeating, &stops)?
      }
      GradientLine::Conic { .. } => return Ok(()),
    };

    self.doc.rect_paint(rect, &paint)
  }

  fn conic(
    &mut self,
    gradient: &ResolvedGradient,
    center: Point<f32>,
    from: f32,
    rect: Frame,
  ) -> io::Result<()> {
    let Frame { x, y, w, h } = rect;
    // Even the middle of the widest wedge reaches past the corners.
    let radius = [(x, y), (x + w, y), (x, y + h), (x + w, y + h)]
      .into_iter()
      .map(|(x, y)| center.distance(Point::new(x, y)))
      .fold(0.0_f32, f32::max)
      * SQRT_2;
    let stops = gradient.stops_between(0.0, 1.0);
    let (Some(first), Some(last)) = (stops.first(), stops.last()) else {
      return Ok(());
    };
    let edges = [
      &[ColorStop {
        offset: 0.0,
        ..*first
      }],
      stops.as_slice(),
      &[ColorStop {
        offset: 1.0,
        ..*last
      }],
    ]
    .concat();
    let group = self.doc.begin_clipped_group(&rect.path_data())?;

    for pair in edges.windows(2) {
      let (start, end) = (pair[0].offset, pair[1].offset);
      let most = if pair[0].color == pair[1].color {
        0.25
      } else {
        BLENDED_WEDGE
      };
      let wedges = ((end - start) / most).ceil();

      for wedge in 0..wedges as usize {
        let at = |step: f32| start + (end - start) * (wedge as f32 + step) / wedges;
        let weight = (wedge as f32 + 0.5) / wedges;
        let fill = Rgba(from_fn(|channel| {
          let [from, to] = [0, 1].map(|side| f32::from(pair[side].color.0[channel]));

          (from + (to - from) * weight).round() as u8
        }));

        if fill.0[3] == 0 {
          continue;
        }

        let mut path = PathData::with_capacity(6 * APPROX_CHARS_PER_NUMBER);

        path.command(b'M');
        path.pair(center.x, center.y);
        path.command(b'L');
        for step in [0.0, 1.0] {
          let (sin, cos) = (from.to_radians() + at(step) * TAU).sin_cos();

          path.pair(center.x + radius * sin, center.y - radius * cos);
        }
        path.close();
        self
          .doc
          .fill_path(&path.into_string(), fill, FillRule::NonZero)?;
      }
    }
    self.doc.end_group(group)
  }
}
