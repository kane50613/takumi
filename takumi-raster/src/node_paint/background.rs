use super::*;
pub(crate) fn draw_background(
  painter: &BoxPainter<'_>,
  context: RasterContext<'_>,
  canvas: &mut Canvas,
  text_clip: Option<&TextClip>,
) -> Result<()> {
  let background = painter.background();
  let visible = visible_box(&background, context, canvas);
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
    if isolated || background.clips_in_layer {
      collect_background_layers(&background, visible, context)
    } else {
      background_image_layers(&background, visible, context)
    }
  };

  match background.clip {
    BackgroundClipArea::BorderBox(border_radius) => {
      draw_border_box_layers(
        &background,
        layers()?,
        border_radius,
        isolated,
        context,
        canvas,
      )?;
    }
    BackgroundClipArea::Inner(clip) if isolated => {
      draw_clipped_background(clip, background.offset, layers()?, context, canvas)?;
    }
    BackgroundClipArea::Inner(clip) => {
      let offset = background.offset;
      let frame_transform = context.transform * Affine::translation(offset.x, offset.y);
      let layers = background_image_layers(&background, visible, context)?;

      within_shape(canvas, frame_transform, clip.into(), |canvas| {
        draw_frame_layers(layers, &background, frame_transform, context, canvas)
      })?;
    }
    BackgroundClipArea::BorderArea(_) => {
      let offset = background.offset;
      let into_frame = Affine::translation(-offset.x, -offset.y);
      let tile = rasterize_layers(
        collect_background_layers(&background, visible, context)?,
        background.size.map(|size| size as u32),
        context.render,
        BorderProperties::default(),
        into_frame,
      )?;

      if let Some(tile) = &tile
        && let Some(shape) = background.clip.shape(background.size)
      {
        let algorithm = context.algorithm();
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

/// Paints `layers` over `background`'s snapped border box inside the corners of `border_radius`,
/// compositing them in one tile when `isolated`.
pub(crate) fn draw_border_box_layers(
  background: &BoxBackground,
  layers: TileLayers,
  border_radius: BorderProperties,
  isolated: bool,
  context: RasterContext<'_>,
  canvas: &mut Canvas,
) -> Result<()> {
  let offset = background.offset;
  let frame_transform = context.transform * Affine::translation(offset.x, offset.y);

  if isolated {
    if let Some(tile) = rasterize_layers(
      layers,
      background.size.map(|size| size as u32),
      context.render,
      BorderProperties::default(),
      Affine::translation(-offset.x, -offset.y),
    )? {
      canvas.overlay_image(
        &tile,
        border_radius,
        frame_transform,
        context.algorithm(),
        BlendMode::Normal,
      );
    }
    return Ok(());
  }
  if border_radius.is_zero() {
    return draw_frame_layers(layers, background, frame_transform, context, canvas);
  }
  if layers.is_empty() {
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
  layers: TileLayers,
  background: &BoxBackground<'_>,
  frame_transform: Affine,
  context: RasterContext<'_>,
  canvas: &mut Canvas,
) -> Result<()> {
  let algorithm = context.algorithm();
  let border_box = background.border_box();
  let visible = visible_frame(
    background.size.map(|size| size as u32),
    frame_transform,
    canvas.viewport(),
  );

  for mut layer in layers {
    if layer.blits(context.transform) {
      blit_background_tiles(&layer, border_box, context, canvas);
      continue;
    }

    let Some(visible) = visible else {
      continue;
    };
    let blend_mode = layer.blend_mode;

    layer.blend_mode = BlendMode::Normal;
    if let Some(tile) = rasterize_layers(
      vec![layer],
      visible.size(),
      context.render,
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
pub(crate) fn visible_box(
  background: &BoxBackground<'_>,
  context: RasterContext<'_>,
  canvas: &Canvas,
) -> Rect<f32> {
  let offset = background.offset;

  visible_frame(
    background.size.map(|size| size as u32),
    context.transform * Affine::translation(offset.x, offset.y),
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

/// Blits each tile of `layer`, cutting the ones that cross the edge of `border_box` to what the
/// canvas shows inside it.
fn blit_background_tiles(
  layer: &TileLayer,
  border_box: Rect<f32>,
  context: RasterContext<'_>,
  canvas: &mut Canvas,
) {
  let algorithm = context.algorithm();
  let (width, height) = layer.tile.dimensions();
  let mut cuts: Vec<(IntRect, Pixmap)> = Vec::new();

  for y in &layer.ys {
    for x in &layer.xs {
      let Some(part) = layer.visible_part(*x, *y, border_box) else {
        continue;
      };
      let transform = layer.tile_transform(context.transform, *x, *y);

      if part.width() != width || part.height() != height {
        let at = Point {
          x: transform.x as i32,
          y: transform.y as i32,
        };
        let visible = canvas.viewport().bounds();
        let Some(part) = IntRect::checked_from_edges(
          visible.left.saturating_sub(at.x).max(part.left),
          visible.top.saturating_sub(at.y).max(part.top),
          visible.right.saturating_sub(at.x).min(part.right),
          visible.bottom.saturating_sub(at.y).min(part.bottom),
        ) else {
          continue;
        };
        let cut = match cuts.iter().position(|(cut, _)| *cut == part) {
          Some(index) => &cuts[index].1,
          None => {
            let Some(pixmap) = layer.tile.cut(part) else {
              continue;
            };

            cuts.push((part, pixmap));
            &cuts[cuts.len() - 1].1
          }
        };

        canvas.overlay_image(
          cut,
          BorderProperties::default(),
          Affine::translation((at.x + part.left) as f32, (at.y + part.top) as f32),
          algorithm,
          layer.blend_mode,
        );
        continue;
      }

      canvas.overlay_image(
        &layer.tile,
        BorderProperties::default(),
        transform,
        algorithm,
        layer.blend_mode,
      );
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
  layers: TileLayers,
  context: RasterContext<'_>,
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

  if let Some(tile) = rasterize_layers(
    layers,
    size.map(|size| size as u32),
    context.render,
    clip.border,
    Affine::translation(-at.x, -at.y),
  )? {
    canvas.overlay_image(
      &tile,
      BorderProperties::default(),
      context.transform * Affine::translation(at.x, at.y),
      context.algorithm(),
      BlendMode::Normal,
    );
  }

  Ok(())
}
