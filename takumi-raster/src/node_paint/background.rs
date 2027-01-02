use super::*;
pub(crate) fn draw_background(
  painter: &BoxPainter<'_>,
  canvas: &mut Canvas,
  text_clip: Option<&TextClip>,
) -> Result<()> {
  let context = painter.context();
  let transform = canvas.transform;
  let background = painter.background();
  let visible = visible_box(&background, canvas);
  let mut device = CanvasDevice::of(canvas, context);

  // A blending layer mixes with the layers and color beneath it and nothing behind the box, so
  // the whole background composites in one tile, color included.
  let isolated = background
    .layers
    .iter()
    .any(|layer| layer.blend_mode != BlendMode::Normal);

  // Approximate: the color paints even under an opaque image layer, where Blink skips it.
  if !isolated
    && !background.clips_in_layer
    && !matches!(background.clip, BackgroundClipArea::BorderArea(_))
  {
    painter.background_color(Point::ZERO, &mut device);
  }

  let layers = || {
    background_layers(
      &background,
      visible,
      context,
      transform,
      isolated || background.clips_in_layer,
    )
  };

  match background.clip {
    BackgroundClipArea::BorderBox(border_radius) => {
      draw_border_box_layers(
        &background,
        layers(),
        border_radius,
        isolated,
        context,
        canvas,
      )?;
    }
    BackgroundClipArea::Inner(clip) if isolated => {
      draw_clipped_background(clip, background.offset, layers(), context, canvas)?;
    }
    BackgroundClipArea::Inner(clip) => {
      let offset = background.offset;
      let frame_transform = canvas.transform * Affine::translation(offset.x, offset.y);
      let layers = background_layers(&background, visible, context, transform, false);

      within_shape(canvas, frame_transform, clip.into(), |canvas| {
        draw_frame_layers(layers, &background, frame_transform, context, canvas)
      })?;
    }
    BackgroundClipArea::BorderArea(_) => {
      let offset = background.offset;
      let into_frame = Affine::translation(-offset.x, -offset.y);
      let tile = rasterize_layers(
        &device.canvas.budget,
        background_layers(&background, visible, context, transform, true),
        background.size.map(|size| size as u32),
        context,
        BorderProperties::default(),
        into_frame,
      )?;

      if let Some(tile) = &tile
        && let Some(shape) = background.clip.shape(background.size)
      {
        let algorithm = context.style.misc_inherited_data.image_rendering;
        let at = Affine::translation(offset.x, offset.y);

        match background.clip.border_mask() {
          Some(mask) => device.with_border_mask(&mask, background.size, offset, |device| {
            device.fill_shape_with_source(
              &FillShape::Rect(background.size),
              at,
              tile.into(),
              into_frame,
              algorithm,
            );
          }),
          None => device.fill_shape_with_source(&shape, at, tile.into(), into_frame, algorithm),
        }
      }
    }
    BackgroundClipArea::Text => {
      if let Some(text_clip) = text_clip {
        let mut device = CanvasDevice::of(canvas, context);

        text_clip.paint_background(Point::ZERO, &mut device)?;
        device.finish()?;
      }
    }
  }

  Ok(())
}

/// Paints `layers` composited in one visible-sized tile inside `size` at `offset`, rounding each
/// tile by `layer_border` and clipping the result by `overlay_border` in a single coverage pass.
#[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
fn draw_isolated_background(
  size: Size<f32>,
  offset: Point<f32>,
  layer_border: BorderProperties,
  overlay_border: BorderProperties,
  layers: &mut dyn Iterator<Item = Result<TileLayer>>,
  context: &BoxStyle,
  canvas: &mut Canvas,
) -> Result<()> {
  let frame_transform = canvas.transform * Affine::translation(offset.x, offset.y);
  let box_size = size.map(|size| size as u32);
  let Some(visible) = visible_frame(box_size, frame_transform, canvas.viewport()) else {
    return Ok(());
  };
  let whole_translation = frame_transform.only_translation()
    && frame_transform.x.fract() == 0.0
    && frame_transform.y.fract() == 0.0;
  let visible = if whole_translation {
    visible
  } else {
    IntRect::from_size(0, 0, visible.right as u32, visible.bottom as u32)
  };
  let Some(crate::BackgroundTile::Pixmap(tile)) = rasterize_layers(
    &canvas.budget,
    layers,
    visible.size(),
    context,
    layer_border,
    Affine::translation(
      -offset.x - visible.left as f32,
      -offset.y - visible.top as f32,
    ),
  )?
  else {
    return Ok(());
  };
  let algorithm = context.style.misc_inherited_data.image_rendering;
  if overlay_border.is_zero() && whole_translation {
    canvas.overlay_image(
      &crate::BackgroundTile::Pixmap(tile),
      BorderProperties::default(),
      frame_transform * Affine::translation(visible.left as f32, visible.top as f32),
      algorithm,
      BlendMode::Normal,
    );
    return Ok(());
  }
  canvas.overlay_sampled_pixmap(
    tile.as_ref(),
    box_size,
    overlay_border,
    frame_transform,
    SamplingOptions {
      logical_to_source: if visible.left == 0 && visible.top == 0 {
        Affine::IDENTITY
      } else {
        Affine::translation(-(visible.left as f32), -(visible.top as f32))
      },
      algorithm,
    },
    BlendMode::Normal,
  );
  Ok(())
}

/// Paints `layers` over `background`'s snapped border box inside the corners of `border_radius`,
/// compositing them in one tile when `isolated`.
pub(crate) fn draw_border_box_layers(
  background: &BoxBackground,
  mut layers: impl Iterator<Item = Result<TileLayer>>,
  border_radius: BorderProperties,
  isolated: bool,
  context: &BoxStyle,
  canvas: &mut Canvas,
) -> Result<()> {
  let offset = background.offset;
  let frame_transform = canvas.transform * Affine::translation(offset.x, offset.y);

  if isolated {
    return draw_isolated_background(
      background.size,
      offset,
      BorderProperties::default(),
      border_radius,
      &mut layers,
      context,
      canvas,
    );
  }
  if border_radius.is_zero() {
    return draw_frame_layers(layers, background, frame_transform, context, canvas);
  }
  let mut layers = layers.peekable();
  if layers.peek().is_none() {
    return Ok(());
  }

  let rounded = FillShape::RoundedRect {
    border: border_radius,
    size: background.size,
    offset: Point::ZERO,
  };

  within_shape(canvas, frame_transform, rounded, |canvas| {
    if !background.clips_in_layer {
      return draw_frame_layers(layers, background, frame_transform, context, canvas);
    }
    let Some(placement) = SceneBounds::of_rect(background.size, frame_transform)
      .and_then(|bounds| canvas.viewport().clamp_bounds(bounds))
    else {
      return Ok(());
    };
    let layer = canvas.begin_effect_subcanvas(placement)?;
    let result = draw_frame_layers(layers, background, frame_transform, context, canvas);

    canvas.composite_subcanvas(layer, BlendMode::Normal, 1.0);
    result
  })
}

/// Draws each of `layers` over the snapped border box of `background`, at `frame_transform`,
/// through whatever clip the canvas holds, as Blink's `PaintFillLayer` clips each layer on its own.
/// A layer whose copies cannot blit draws them as one pattern over the part of the frame the canvas
/// shows, so their shared edges stay opaque.
pub(crate) fn draw_frame_layers(
  mut layers: impl Iterator<Item = Result<TileLayer>>,
  background: &BoxBackground<'_>,
  frame_transform: Affine,
  context: &BoxStyle,
  canvas: &mut Canvas,
) -> Result<()> {
  draw_frame_layers_dyn(&mut layers, background, frame_transform, context, canvas)
}

#[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
fn draw_frame_layers_dyn(
  layers: &mut dyn Iterator<Item = Result<TileLayer>>,
  background: &BoxBackground<'_>,
  frame_transform: Affine,
  context: &BoxStyle,
  canvas: &mut Canvas,
) -> Result<()> {
  let algorithm = context.style.misc_inherited_data.image_rendering;
  let border_box = background.border_box();
  let visible = visible_frame(
    background.size.map(|size| size as u32),
    frame_transform,
    canvas.viewport(),
  );

  for layer in layers {
    let mut layer = layer?;
    let Some(visible) = visible else {
      continue;
    };
    if layer.blits(canvas.transform) {
      canvas.budget.spend(layer.pixels(visible.size()))?;
      if let Some(mut paint) = canvas.background.take() {
        let painted = paint(canvas, &layer, background, context);
        canvas.background = Some(paint);
        if painted {
          continue;
        }
      }
      blit_background_tiles(&layer, border_box, canvas);
      continue;
    }
    let blend_mode = layer.blend_mode;

    layer.blend_mode = BlendMode::Normal;
    if let Some(tile) = rasterize_layers(
      &canvas.budget,
      [Ok(layer)].into_iter(),
      visible.size(),
      context,
      BorderProperties::default(),
      Affine::translation(
        -background.offset.x - visible.left as f32,
        -background.offset.y - visible.top as f32,
      ),
    )? {
      canvas.overlay_image(
        &tile,
        BorderProperties::default(),
        frame_transform * Affine::translation(visible.left as f32, visible.top as f32),
        algorithm,
        blend_mode,
      );
    }
  }

  Ok(())
}

/// The part of `background`'s border box that shows on `canvas`, empty when none does.
pub(crate) fn visible_box(background: &BoxBackground<'_>, canvas: &Canvas) -> Rect<f32> {
  let offset = background.offset;

  visible_frame(
    background.size.map(|size| size as u32),
    canvas.transform * Affine::translation(offset.x, offset.y),
    canvas.viewport(),
  )
  .map_or(Rect::default(), |frame| Rect {
    left: offset.x + frame.left as f32,
    top: offset.y + frame.top as f32,
    right: offset.x + frame.right as f32,
    bottom: offset.y + frame.bottom as f32,
  })
}

/// The pixels of a frame `size` large that land on `viewport` under `frame_transform`, with one
/// more on each side for the bilinear taps at the edge.
fn visible_frame(
  size: Size<u32>,
  frame_transform: Affine,
  viewport: CanvasViewport,
) -> Option<IntRect> {
  let device = Rect::from_xywh(
    viewport.origin.x as f32,
    viewport.origin.y as f32,
    viewport.size.width as f32,
    viewport.size.height as f32,
  )?;
  let shown = IntRect::round_out(device.transformed(frame_transform.skia_invert()?)?)?;

  IntRect::checked_from_edges(
    shown.left.saturating_sub(1),
    shown.top.saturating_sub(1),
    shown.right.saturating_add(1),
    shown.bottom.saturating_add(1),
  )?
  .intersection(&IntRect::from_size(0, 0, size.width, size.height))
}

fn blit_background_tiles(layer: &TileLayer, border_box: Rect<f32>, canvas: &mut Canvas) {
  for &y in &layer.ys {
    for &x in &layer.xs {
      if let Some(part) = layer.visible_part(x, y, border_box) {
        let at = layer.tile_transform(canvas.transform, x, y);
        canvas.blit_tile((&layer.tile).into(), at, part, layer.blend_mode);
      }
    }
  }
}

/// Approximate: a clip a bleed inset leaves with fractional edges shrinks to the whole pixels
/// inside it, where Blink clips the layers to the fractional edges. Only an opaque border's inset
/// gives one, and the pixels it drops lie under that border. A padding or content box clip has
/// whole-pixel edges and keeps them.
fn draw_clipped_background(
  clip: ClipBox,
  offset: Point<f32>,
  mut layers: impl Iterator<Item = Result<TileLayer>>,
  context: &BoxStyle,
  canvas: &mut Canvas,
) -> Result<()> {
  let start = Point {
    x: clip.offset.x.ceil(),
    y: clip.offset.y.ceil(),
  };
  let size = Size {
    width: (clip.offset.x + clip.size.width).floor() - start.x,
    height: (clip.offset.y + clip.size.height).floor() - start.y,
  };
  let at = offset + start;

  if size.width <= 0.0 || size.height <= 0.0 {
    return Ok(());
  }

  draw_isolated_background(
    size,
    at,
    clip.border,
    BorderProperties::default(),
    &mut layers,
    context,
    canvas,
  )
}
