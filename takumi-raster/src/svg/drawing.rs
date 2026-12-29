//! Draws flattened SVG ops onto a pixmap. A layer covers its supplied paint bounds, or a
//! filter layer's region when it has none.

use std::slice::Iter;

use crate::{
  int_rect::IntRect,
  matrix::{local_clip, map_rect, resolution_scale},
  mipmap::DecodedImage,
  pixmap::{Mask, Pixmap, PixmapMut, PixmapRef},
  style::FillRule,
};
use takumi_core::{
  geometry::{Point, Rect, Size},
  path::{Path, Stroke},
};

use super::filter::apply as apply_filter;
use crate::{
  Placement,
  canvas::{Fill, MaskView, Paint, composite_layer},
  coverage,
  gradient::{Gradient, GradientShape, GradientStop, Interpolation},
  pixel_budget::{PixelBudget, area},
  sampler::{ImageFilter, ImageShader},
  shader::Shader,
  source_over::scale_premultiplied_pixel,
};
use takumi_core::{
  geometry::PathCommand,
  paint::SpreadMethod,
  resources::{
    image::{
      MAX_RASTER_PIXELS, SvgFill, SvgFilters, SvgGradient, SvgImageData, SvgOp, SvgOpPaint,
      SvgRasterizer, SvgStrokeStyle, within_raster_pixel_budget,
    },
    image_buffer::{ImageBuffer, premultiply_pixel},
  },
  style::{Affine, BlendMode, Color, ImageScalingAlgorithm, math::mul_div_255},
};

/// The pixels nested layers may hold at once, takumi's own limit.
const MAX_HELD_PIXELS: u64 = 4 * MAX_RASTER_PIXELS;
/// How many pixels of a path's bounds cost as much as one of a layer.
const PATH_PIXELS: u64 = 16;

/// The room for the layers inside the one being drawn.
#[derive(Clone, Copy)]
pub(super) struct LayerRoom<'a> {
  budget: &'a PixelBudget,
  pixels: u64,
}

impl<'a> LayerRoom<'a> {
  pub(super) fn new(budget: &'a PixelBudget) -> Self {
    Self {
      budget,
      pixels: MAX_HELD_PIXELS,
    }
  }

  pub(super) fn spend(self, pixels: u64) -> Option<()> {
    self.budget.spend(pixels).ok()
  }

  /// The room inside a layer of `size`.
  fn nested(self, size: Size<u32>) -> Option<Self> {
    // A layer that does not fit ends the drawing, since the picture would lack it.
    let Some(pixels) = self.pixels.checked_sub(area(size)) else {
      self.spend(u64::MAX)?;
      return None;
    };

    self.spend(area(size))?;
    Some(Self { pixels, ..self })
  }
}

/// A pixmap being drawn on, with the transform and clip that apply to what is drawn.
struct Target<'a, 'b> {
  pixmap: &'a mut PixmapMut<'b>,
  transform: Affine,
  clip: Option<Mask>,
  /// The root pixmap grown by twice its size on each side, in this pixmap's pixels, as resvg's `max_bbox`.
  limit: IntRect,
  room: LayerRoom<'a>,
}

impl<'a, 'b> Target<'a, 'b> {
  fn root(pixmap: &'a mut PixmapMut<'b>, transform: Affine, room: LayerRoom<'a>) -> Option<Self> {
    let width = pixmap.width();
    let height = pixmap.height();
    let limit = IntRect::checked_from_size(
      i32::try_from(width).ok()?.checked_mul(-2)?,
      i32::try_from(height).ok()?.checked_mul(-2)?,
      width.checked_mul(5)?,
      height.checked_mul(5)?,
    )?;

    Some(Self {
      pixmap,
      transform,
      clip: None,
      limit,
      room,
    })
  }

  /// Where a layer sits, from its paint bounds or a filter region within `limit` and the raster budget.
  fn layer_bounds(
    &self,
    scope: Option<Rect<f32>>,
    filters: Option<&SvgFilters>,
  ) -> Option<IntRect> {
    if let Some(scope) = scope
      && let Some(bounds) = self.scope_bounds(scope)
    {
      return Some(bounds);
    }

    let width = self.pixmap.width();
    let height = self.pixmap.height();

    let Some(filters) = filters else {
      return IntRect::checked_from_size(0, 0, width, height);
    };
    let region = filters.region()?.transformed(self.transform)?;
    let region = IntRect::checked_from_size(
      region.left.floor() as i32,
      region.top.floor() as i32,
      region.width().ceil().max(1.0) as u32,
      region.height().ceil().max(1.0) as u32,
    )?
    .intersection(&self.limit)?;

    if within_raster_pixel_budget(region.width(), region.height()) {
      Some(region)
    } else {
      IntRect::checked_from_size(0, 0, width, height)
    }
  }

  /// Draws ops up to the `Pop` closing the scope they are in, or the end of `ops`.
  fn run(&mut self, ops: &mut Iter<'_, SvgOp>) {
    while let Some(op) = ops.next() {
      // Nothing is left once the picture asked for too much.
      if self.room.spend(0).is_none() {
        return;
      }

      match op {
        SvgOp::Pop => return,
        SvgOp::PushTransform(transform) => {
          let outer = self.transform;

          self.transform = outer * *transform;
          self.run(ops);
          self.transform = outer;
        }
        SvgOp::PushClip {
          path,
          evenodd,
          bounds,
        } => {
          if self.clip.is_none()
            && !scope_has_unbounded_effects(&mut ops.clone())
            && self.clip_layer(ops, path, *evenodd, *bounds)
          {
            continue;
          }
          let outer_room = self.room;
          let Some(room) = outer_room.nested(self.pixmap.size()) else {
            return;
          };
          let outer = self.clip.take();

          self.room = room;
          self.clip = clipped(outer.as_ref(), path, *evenodd, self);
          self.run(ops);
          self.clip = outer;
          self.room = outer_room;
        }
        SvgOp::PushOpacity { opacity, bounds } => self.layer(
          ops,
          Composite {
            opacity: Some(*opacity),
            ..Composite::default()
          },
          *bounds,
        ),
        SvgOp::PushBlend { blend, bounds } => self.layer(
          ops,
          Composite {
            blend: Some(*blend),
            ..Composite::default()
          },
          *bounds,
        ),
        SvgOp::PushIsolation { bounds } => self.layer(ops, Composite::default(), *bounds),
        SvgOp::PushMask {
          ops: mask_ops,
          luminance,
        } => match self.mask(mask_ops, *luminance) {
          Some(mask) => self.layer(
            ops,
            Composite {
              mask: Some(mask),
              ..Composite::default()
            },
            None,
          ),
          None => skip_scope(ops),
        },
        SvgOp::PushFilter(filters) => self.layer(
          ops,
          Composite {
            filters: Some(filters),
            ..Composite::default()
          },
          None,
        ),
        SvgOp::Draw {
          path,
          fill,
          stroke,
          anti_alias,
          rect,
        } => self.draw_path(path, fill.as_ref(), stroke.as_ref(), *anti_alias, *rect),
        SvgOp::Image {
          data,
          width,
          height,
          rendering,
        } => self.draw_image(data, *width, *height, *rendering),
      }
    }
  }

  /// Draws the scope that follows into a fresh layer and composites it onto this target.
  fn layer(&mut self, ops: &mut Iter<'_, SvgOp>, composite: Composite, scope: Option<Rect<f32>>) {
    let Some(bounds) = self.layer_bounds(scope, composite.filters) else {
      skip_scope(ops);
      return;
    };
    let Some(room) = self.room.nested(bounds.size()) else {
      return;
    };
    let Some(mut layer) = Pixmap::new(bounds.size()) else {
      skip_scope(ops);
      return;
    };
    let transform = Affine::translation(-bounds.left as f32, -bounds.top as f32) * self.transform;
    let Some(limit) = self.limit.checked_translated(-bounds.left, -bounds.top) else {
      skip_scope(ops);
      return;
    };
    let mut view = layer.as_mut();

    Target {
      pixmap: &mut view,
      transform,
      clip: None,
      limit,
      room,
    }
    .run(ops);

    if let Some(filters) = composite.filters {
      for filter in filters.filters() {
        apply_filter(filter, transform, &mut layer, room);
      }
    }
    if let Some(mask) = &composite.mask {
      // Skia's `DestinationIn` with the mask's coverage.
      let pixels = layer.pixels_mut();

      for (pixel, alpha) in pixels.iter_mut().zip(mask.data()) {
        *pixel = scale_premultiplied_pixel(*pixel, *alpha);
      }
    }

    composite_layer(
      self.pixmap,
      &layer,
      Point::new(bounds.left, bounds.top),
      composite.blend.unwrap_or_default(),
      composite.opacity.unwrap_or(1.0),
      self.clip.as_ref().map(MaskView::local),
    );
  }

  /// Draws a clipped scope against a copied backdrop, then replaces that clipped region.
  fn clip_layer(
    &mut self,
    ops: &mut Iter<'_, SvgOp>,
    path: &[PathCommand],
    evenodd: bool,
    scope: Option<Rect<f32>>,
  ) -> bool {
    let Some(scope) = scope.and_then(|scope| self.scope_bounds(scope)) else {
      return false;
    };
    if !within_raster_pixel_budget(scope.width(), scope.height()) {
      return false;
    }
    let Some(room) = self.room.nested(scope.size()) else {
      return true;
    };
    let Some(mut layer) = self.pixmap.as_ref().clone_rect(scope) else {
      return false;
    };
    let transform = Affine::translation(-(scope.left as f32), -(scope.top as f32)) * self.transform;
    let Some(limit) = self.limit.checked_translated(-scope.left, -scope.top) else {
      return false;
    };
    let mut view = layer.as_mut();
    let mut target = Target {
      pixmap: &mut view,
      transform,
      clip: None,
      limit,
      room,
    };
    let Some(clip) = clipped(None, path, evenodd, &target) else {
      return false;
    };

    target.clip = Some(clip);
    target.run(ops);
    copy_from_layer(&layer, self.pixmap, scope);
    true
  }

  /// The mask `ops` draw, which cuts the layer it is pushed with: their alpha, or the luminance of
  /// their unpremultiplied color times their alpha, rounded up.
  fn mask(&self, ops: &[SvgOp], luminance: bool) -> Option<Mask> {
    let width = self.pixmap.width();
    let height = self.pixmap.height();
    let room = self.room.nested(self.pixmap.size())?;
    let mut drawn = Pixmap::new(Size::new(width, height))?;

    draw(ops, self.transform, &mut drawn.as_mut(), room);

    let coverage = drawn
      .pixels()
      .iter()
      .map(|pixel| {
        if !luminance {
          return pixel[3];
        }

        let alpha = f32::from(pixel[3]) / 255.0;
        let channel = |value: u8| {
          let value = f32::from(value) / 255.0;

          if pixel[3] == 0 { value } else { value / alpha }
        };
        let luma =
          channel(pixel[0]) * 0.2126 + channel(pixel[1]) * 0.7152 + channel(pixel[2]) * 0.0722;

        ((luma * alpha) * 255.0).clamp(0.0, 255.0).ceil() as u8
      })
      .collect();

    Mask::from_vec(coverage, Pixmap::checked_size(width, height)?)
  }

  fn scope_bounds(&self, scope: Rect<f32>) -> Option<IntRect> {
    let bounds = Rect::from_ltrb(scope.left, scope.top, scope.right, scope.bottom)?;
    let device = bounds.transformed(self.transform)?;

    self.device_bounds(Rect::from_ltrb(
      device.left - 2.0,
      device.top - 2.0,
      device.right + 2.0,
      device.bottom + 2.0,
    )?)
  }

  fn draw_path(
    &mut self,
    commands: &[PathCommand],
    fill: Option<&SvgFill>,
    stroke: Option<&SvgStrokeStyle>,
    anti_alias: bool,
    rect: bool,
  ) {
    let Some(path) = PathCommand::build_path(commands) else {
      return;
    };

    if let Some(fill) = fill {
      // Horizontal and vertical lines have no area to fill.
      if path.bounds().width() != 0.0 && path.bounds().height() != 0.0 {
        let rule = fill_rule(fill.evenodd);
        let mut tile = None;

        if let Some(shader) = shader_of(
          &fill.paint,
          fill.opacity,
          self.transform,
          self.room,
          &mut tile,
        ) {
          if stroke.is_none() {
            return self.fill(path, rule, &shader, anti_alias, rect);
          }
          self.fill(path.clone(), rule, &shader, anti_alias, rect);
        }
      }
    }
    if let Some(stroke) = stroke {
      // Approximate: a stroke thinner than a device pixel outlines and fills, where Skia draws it
      // as a hairline of reduced coverage.
      let mut tile = None;
      let visible = Rect::from_ltrb(
        0.0,
        0.0,
        self.pixmap.width() as f32,
        self.pixmap.height() as f32,
      )
      .and_then(|target| local_clip(self.transform, target));

      if let Some(outline) = path.stroke(
        &Stroke::from(stroke),
        resolution_scale(self.transform),
        visible,
      ) && let Some(shader) = shader_of(
        &stroke.paint,
        stroke.opacity,
        self.transform,
        self.room,
        &mut tile,
      ) {
        self.fill(outline, FillRule::NonZero, &shader, anti_alias, false);
      }
    }
  }

  /// Fills `path` under the target's transform with `shader`, through the target's clip.
  fn fill(&mut self, path: Path, rule: FillRule, shader: &Shader, anti_alias: bool, rect: bool) {
    let (shape, device) = if rect
      && anti_alias
      && let Some(rect) = map_rect(self.transform, path.bounds())
    {
      (coverage::Shape::Rect(rect), rect)
    } else {
      let Some(path) = path.transform(self.transform) else {
        return;
      };
      let bounds = path.bounds();
      (coverage::Shape::Path(path, rule, anti_alias), bounds)
    };
    let Some(bounds) = self.device_bounds(device) else {
      return;
    };
    let placement = Placement {
      left: bounds.left,
      top: bounds.top,
      width: bounds.width(),
      height: bounds.height(),
    };
    if let Some(mask) = shape.mask(placement)
      && self.room.spend(area(bounds.size()) / PATH_PIXELS).is_some()
    {
      Fill {
        placement,
        coverage: Some(&mask.alpha),
        clip: self.clip.as_ref().map(MaskView::local),
        mode: BlendMode::Normal,
      }
      .paint(self.pixmap, Paint::Shader(shader));
    }
  }

  /// The target's pixels `device` touches, none where it misses the target.
  fn device_bounds(&self, device: Rect<f32>) -> Option<IntRect> {
    let width = self.pixmap.width();
    let height = self.pixmap.height();
    // An edge far past the target would saturate as it rounds to `i32`.
    let near_target = Rect::from_ltrb(
      device.left.clamp(-1.0, width as f32 + 1.0),
      device.top.clamp(-1.0, height as f32 + 1.0),
      device.right.clamp(-1.0, width as f32 + 1.0),
      device.bottom.clamp(-1.0, height as f32 + 1.0),
    )?;

    IntRect::round_out(near_target)?.intersection(&IntRect::checked_from_size(0, 0, width, height)?)
  }

  fn draw_image(
    &mut self,
    data: &SvgImageData,
    width: f32,
    height: f32,
    rendering: ImageScalingAlgorithm,
  ) {
    // Bytes that do not decode cost their reading.
    if let SvgImageData::Encoded(bytes) = data
      && self.room.spend(bytes.len() as u64).is_none()
    {
      return;
    }

    let Some(buffer) = data.decode() else {
      return;
    };
    let Some(rect) = Rect::from_xywh(0.0, 0.0, width, height) else {
      return;
    };
    let Ok(image) = PixmapRef::try_from(&buffer) else {
      return;
    };

    if self.room.spend(area(image.size())).is_none() {
      return;
    }

    let transform = self.transform;
    let to_device = |pixmap: PixmapRef<'_>| {
      transform
        * Affine::scale(
          width / pixmap.width() as f32,
          height / pixmap.height() as f32,
        )
    };
    // Blink paints an SVG `<image>` through `GraphicsContext::DrawImage`, which cc decodes as it
    // decodes an HTML image.
    let decoded = DecodedImage::new(image, image.bounds(), to_device(image), rendering);
    let Some(source) = decoded.pixmap(image) else {
      return;
    };
    let Some(image) = ImageShader::new(
      source,
      to_device(source),
      rect.transformed(transform),
      SpreadMethod::Pad,
      if rendering == ImageScalingAlgorithm::Pixelated {
        ImageFilter::Nearest
      } else {
        ImageFilter::Linear
      },
      1.0,
    ) else {
      return;
    };

    self.fill(
      Path::from_rect(rect),
      FillRule::NonZero,
      &Shader::Image(image),
      true,
      false,
    );
  }
}

/// The shader `paint` at `opacity` draws with under `transform`, rasterizing a pattern's tile into
/// `tile` at `transform`'s scale. `None` where it paints nothing.
fn shader_of<'t>(
  paint: &SvgOpPaint,
  opacity: f32,
  transform: Affine,
  room: LayerRoom,
  tile: &'t mut Option<Pixmap>,
) -> Option<Shader<'t>> {
  let gradient = |shape, gradient: &SvgGradient| match Gradient::new(
    shape,
    &gradient_stops(gradient, opacity),
    gradient.spread,
    Interpolation::UNPREMULTIPLIED_SRGB,
    transform * gradient.transform,
    false,
  ) {
    Ok(gradient) => Some(Shader::Gradient(gradient)),
    Err(color) => color.map(Shader::Solid),
  };

  match paint {
    SvgOpPaint::Color(Color([red, green, blue, _])) => Some(Shader::Solid(premultiply_pixel([
      *red,
      *green,
      *blue,
      to_u8(opacity),
    ]))),
    SvgOpPaint::Linear {
      start,
      end,
      gradient: stops,
    } => gradient(
      GradientShape::Linear {
        start: *start,
        end: *end,
      },
      stops,
    ),
    SvgOpPaint::Radial {
      center,
      radius,
      focal,
      focal_radius,
      gradient: stops,
    } => gradient(
      GradientShape::Conical {
        start: *focal,
        start_radius: *focal_radius,
        end: *center,
        end_radius: *radius,
      },
      stops,
    ),
    SvgOpPaint::Pattern {
      ops,
      transform: pattern_transform,
      width,
      height,
    } => {
      let pattern_transform = *pattern_transform;
      let Point {
        x: scale_x,
        y: scale_y,
      } = (transform * pattern_transform).row_scales();
      let tile_width = (width * scale_x).round() as u32;
      let tile_height = (height * scale_y).round() as u32;

      if !within_raster_pixel_budget(tile_width, tile_height) {
        return None;
      }

      let size = Size::new(tile_width, tile_height);
      let room = room.nested(size)?;
      let mut pixmap = Pixmap::new(size)?;

      draw(
        ops,
        Affine::scale(scale_x, scale_y),
        &mut pixmap.as_mut(),
        room,
      );

      let tile = tile.insert(pixmap);
      let tile_to_device =
        transform * pattern_transform * Affine::scale(1.0 / scale_x, 1.0 / scale_y);

      ImageShader::new(
        tile.as_ref(),
        tile_to_device,
        None,
        SpreadMethod::Repeat,
        ImageFilter::Linear,
        opacity,
      )
      .map(Shader::Image)
    }
  }
}

/// How a layer joins the target below it.
#[derive(Default)]
struct Composite<'a> {
  opacity: Option<f32>,
  blend: Option<BlendMode>,
  mask: Option<Mask>,
  filters: Option<&'a SvgFilters>,
}

/// Draws an SVG image's ops onto pixels, for [`SvgSource::rasterize_cached`](takumi_core::resources::image::SvgSource::rasterize_cached).
pub struct SvgPixmapRasterizer;

impl SvgRasterizer for SvgPixmapRasterizer {
  fn rasterize(
    &self,
    ops: &[SvgOp],
    transform: Affine,
    width: u32,
    height: u32,
  ) -> Option<ImageBuffer> {
    let mut pixmap = Pixmap::new(Size::new(width, height))?;

    let budget = PixelBudget::default();
    let room = LayerRoom::new(&budget);

    draw(ops, transform, &mut pixmap.as_mut(), room);
    room.spend(0)?;
    ImageBuffer::from_premultiplied_rgba(pixmap.take(), width, height)
  }
}

/// Draws `ops` onto `pixmap` with `transform` as the canvas transform.
pub(super) fn draw(ops: &[SvgOp], transform: Affine, pixmap: &mut PixmapMut, room: LayerRoom) {
  if let Some(mut target) = Target::root(pixmap, transform, room) {
    target.run(&mut ops.iter());
  }
}

fn copy_from_layer(source: &Pixmap, target: &mut PixmapMut, bounds: IntRect) {
  let width = bounds.width() as usize;
  let target_width = target.width() as usize;
  let target_x = bounds.left as usize;
  let target_y = bounds.top as usize;

  for row in 0..bounds.height() as usize {
    let source_start = row * width * 4;
    let target_start = ((target_y + row) * target_width + target_x) * 4;

    target.data_mut()[target_start..][..width * 4]
      .copy_from_slice(&source.data()[source_start..][..width * 4]);
  }
}

fn scope_has_unbounded_effects(ops: &mut Iter<'_, SvgOp>) -> bool {
  let mut depth = 0;

  for op in ops {
    match op {
      SvgOp::PushFilter(_) | SvgOp::PushMask { .. } => return true,
      SvgOp::Pop if depth == 0 => return false,
      SvgOp::Pop => depth -= 1,
      SvgOp::PushTransform(_)
      | SvgOp::PushClip { .. }
      | SvgOp::PushOpacity { .. }
      | SvgOp::PushBlend { .. }
      | SvgOp::PushIsolation { .. } => depth += 1,
      SvgOp::Draw { .. } | SvgOp::Image { .. } => {}
    }
  }

  false
}

/// Skips ops up to the `Pop` closing the scope they are in.
fn skip_scope(ops: &mut Iter<'_, SvgOp>) {
  let mut depth = 0_usize;

  for op in ops {
    match op {
      SvgOp::Pop if depth == 0 => return,
      SvgOp::Pop => depth -= 1,
      SvgOp::PushTransform(_)
      | SvgOp::PushClip { .. }
      | SvgOp::PushOpacity { .. }
      | SvgOp::PushBlend { .. }
      | SvgOp::PushIsolation { .. }
      | SvgOp::PushMask { .. }
      | SvgOp::PushFilter(_) => depth += 1,
      SvgOp::Draw { .. } | SvgOp::Image { .. } => {}
    }
  }
}

/// The clip `commands` cut under the target's transform, intersected with `outer`.
fn clipped(
  outer: Option<&Mask>,
  commands: &[PathCommand],
  evenodd: bool,
  target: &Target,
) -> Option<Mask> {
  let rule = fill_rule(evenodd);
  let size = Pixmap::checked_size(target.pixmap.width(), target.pixmap.height())?;
  let mut coverage =
    match PathCommand::build_path(commands).and_then(|path| path.transform(target.transform)) {
      Some(path) => coverage::fill_path(&path, rule, size),
      None => vec![0; size.width as usize * size.height as usize],
    };

  if let Some(outer) = outer {
    for (alpha, outer) in coverage.iter_mut().zip(outer.data()) {
      *alpha = mul_div_255(*alpha, *outer);
    }
  }

  Mask::from_vec(coverage, size)
}

fn gradient_stops(gradient: &SvgGradient, opacity: f32) -> Vec<GradientStop> {
  gradient
    .stops
    .iter()
    .map(|stop| {
      let [red, green, blue, _] = stop.color.0;
      let alpha = to_u8(stop.opacity * opacity);

      GradientStop {
        position: stop.offset,
        color: [red, green, blue, alpha].map(|channel| f32::from(channel) / 255.0),
      }
    })
    .collect()
}

fn fill_rule(evenodd: bool) -> FillRule {
  if evenodd {
    FillRule::EvenOdd
  } else {
    FillRule::NonZero
  }
}

fn to_u8(opacity: f32) -> u8 {
  (opacity.clamp(0.0, 1.0) * 255.0).round() as u8
}

#[cfg(test)]
mod tests;
