//! Raster box decorations, compositing [`takumi_core::layout::decoration`].

use crate::{int_rect::IntRect, pixmap::Pixmap};
use skrifa::{FontRef, MetadataProvider};
use takumi_core::{
  geometry::{ComputedLayout as Layout, CoverageMask, PathCommand, Point, Rect, Size},
  layout::{
    decoration::ClipBox,
    inline::{PositionedGlyph, PositionedInlineRun},
  },
  paint_property::{ClipKind, ClipNode},
  painter::{
    BackgroundClipArea, BoxBorderPainter, BoxFrame, BoxPainter, CellArea, CellBackground,
    FillShape, GlyphDevice, GlyphFill, LayerBounds, PaintDevice, PendingOutline, ShadowShape,
    StripBackground, StrokeStyle, TableDecorations, TextClip,
  },
  path::Stroke,
  resources::{font::FontError, glyph::ResolvedGlyph},
  scene::SceneBounds,
  shadow::SizedShadow,
  style::{Color, ImageScalingAlgorithm, PaintPhase},
};
use xxhash_rust::xxh3::xxh3_64;

use super::{
  BackgroundTile, BorderProperties, Canvas, CanvasViewport, ColorTile, PaintSource, RenderContext,
  SizedFontStyle, TileLayer, TileLayers, background_image_layers, collect_background_layers,
  draw_image, rasterize_layers,
};

use crate::{
  BlurType, CanvasSubcanvas, Error, MaskSamplingOptions, Placement, Result, Style, alpha_mask,
  attenuate_alpha_by_mask, bitmap_coverage, blur_alpha_region_bytes, cached_glyph_mask,
  checked_area, draw_glyph, intersect_alpha_masks,
  layout::node::ImageData,
  placement_overlap, render_aliased_mask, render_mask, render_rect_mask,
  style::{Affine, BlendMode},
  union_alpha_masks,
};

/// Paints a box's own decorations, bottom to top: outset shadows, background, through
/// `text_clip` when it has one, inset shadows, and border when `paints_border`.
pub(crate) fn draw_box_shell(
  context: &RenderContext,
  canvas: &mut Canvas,
  layout: Layout,
  text_clip: Option<&TextClip>,
  paints_border: bool,
) -> Result<()> {
  let painter = BoxPainter::new(context, layout);

  CanvasDevice::paint(canvas, context, |device| {
    painter.paint_normal_box_shadows(Point::ZERO, device);
  })?;
  draw_background(context, canvas, layout, text_clip)?;
  CanvasDevice::paint(canvas, context, |device| {
    painter.paint_inset_box_shadows(Point::ZERO, device);
  })?;
  if paints_border {
    draw_border(context, canvas, layout)?;
  }
  Ok(())
}

/// Paints a box's own decorations as its part in a table paints them.
pub(crate) fn draw_table_box_shell(
  context: &RenderContext,
  canvas: &mut Canvas,
  layout: Layout,
  text_clip: Option<&TextClip>,
  table: TableDecorations,
) -> Result<()> {
  match table {
    TableDecorations::None => draw_box_shell(context, canvas, layout, text_clip, true),
    TableDecorations::Cell {
      paints_border,
      clip: None,
    } => draw_box_shell(context, canvas, layout, text_clip, paints_border),
    TableDecorations::Cell {
      paints_border,
      clip: Some(clip),
    } => within_cell(canvas, context.transform, clip, |canvas| {
      draw_box_shell(context, canvas, layout, text_clip, paints_border)
    }),
    TableDecorations::Table {
      grid,
      grid_offset,
      paints_border,
      columns,
    } => {
      let mut grid_context = context.clone();

      grid_context.transform =
        context.transform * Affine::translation(grid_offset.x, grid_offset.y);
      draw_box_shell(&grid_context, canvas, grid, text_clip, paints_border)?;

      for column in columns {
        for background in column.cells {
          draw_cell_background(
            &column.context,
            canvas,
            context.transform,
            layout,
            background,
          )?;
        }
      }
      Ok(())
    }
    TableDecorations::Part { cells } => {
      let painter = BoxPainter::new(context, layout);

      CanvasDevice::paint(canvas, context, |device| {
        painter.paint_normal_box_shadows(Point::ZERO, device);
      })?;
      for background in cells {
        draw_cell_background(context, canvas, context.transform, layout, background)?;
      }
      CanvasDevice::paint(canvas, context, |device| {
        painter.paint_inset_box_shadows(Point::ZERO, device);
      })
    }
  }
}

/// Draws the background of `context`, a table part, over `background.area` inside its cell, both
/// placed under `transform` relative to `layout`, the box painting it.
fn draw_cell_background(
  context: &RenderContext,
  canvas: &mut Canvas,
  transform: Affine,
  layout: Layout,
  background: CellBackground,
) -> Result<()> {
  let at = background.area.offset;
  let mut part_context = context.clone();

  part_context.transform = transform * Affine::translation(at.x, at.y);
  let part_layout = Layout {
    location: layout.location + at,
    size: background.area.size,
    border: Rect::default(),
    padding: Rect::default(),
  };

  within_cell(canvas, transform, background.cell, |canvas| {
    draw_background(&part_context, canvas, part_layout, None)
  })
}

/// Runs `paint` with the canvas masked to `cell`, placed under `transform`.
fn within_cell(
  canvas: &mut Canvas,
  transform: Affine,
  cell: CellArea,
  paint: impl FnOnce(&mut Canvas) -> Result<()>,
) -> Result<()> {
  let clip = ClipNode {
    parent: None,
    transform: transform * Affine::translation(cell.offset.x, cell.offset.y),
    kind: ClipKind::Shape(FillShape::Rect(cell.size)),
    owner: Vec::new(),
  };
  let Some(mask) = canvas.clip_mask(&clip) else {
    return Ok(());
  };

  canvas.push_mask(mask);
  let result = paint(canvas);

  canvas.pop_mask();
  result
}

/// The canvas as a [`PaintDevice`].
pub(crate) struct CanvasDevice<'c> {
  pub(crate) canvas: &'c mut Canvas,
  pub(crate) transform: Affine,
  pub(crate) algorithm: ImageScalingAlgorithm,
  /// Each open clip.
  pub(crate) clips: Vec<CanvasClip>,
  /// Each open layer and the opacity it composites at, or `None` when it could not open.
  layers: Vec<Option<(CanvasSubcanvas, f32)>>,
  /// The shadow every draw becomes while one is open.
  shadow: Option<SizedShadow>,
  /// The span background strips already rasterized, reused on every line.
  strip_tiles: Vec<(StripTileKey, Option<BackgroundTile>)>,
  /// The first error a draw hit.
  error: Option<Error>,
}

/// A clip the canvas device holds: a shape's coverage, and whether draws keep to it or avoid it.
pub(crate) struct CanvasClip {
  coverage: CoverageMask,
  out: bool,
  /// Opened inside a text shadow, so it clips what casts the shadow, moved with it, before the
  /// blur, as Blink draws a text shadow's content into a `DropShadowPaintFilter` layer.
  casts_shadow: bool,
}

impl<'c> CanvasDevice<'c> {
  pub(crate) fn new(
    canvas: &'c mut Canvas,
    transform: Affine,
    algorithm: ImageScalingAlgorithm,
  ) -> Self {
    Self {
      canvas,
      transform,
      algorithm,
      clips: Vec::new(),
      layers: Vec::new(),
      shadow: None,
      strip_tiles: Vec::new(),
      error: None,
    }
  }

  /// Whether a solid tile paints a `size` rectangle under `transform` as its coverage would.
  fn tiles_whole_pixels(&self, size: Size<f32>, transform: Affine) -> bool {
    let transform = self.transform * transform;

    size.width.fract() == 0.0
      && size.height.fract() == 0.0
      && (!transform.only_translation()
        || (transform.x.fract() == 0.0 && transform.y.fract() == 0.0))
  }

  /// The canvas as a device for the box `context` paints.
  pub(crate) fn of(canvas: &'c mut Canvas, context: &RenderContext) -> Self {
    Self::new(
      canvas,
      context.transform,
      context.style.misc_inherited_data.image_rendering,
    )
  }

  /// Surfaces the first error a draw hit.
  pub(crate) fn finish(self) -> Result<()> {
    self.error.map_or(Ok(()), Err)
  }

  /// Runs `paint` against `canvas` for the box `context` paints, surfacing the first error a
  /// draw hit.
  pub(crate) fn paint(
    canvas: &'c mut Canvas,
    context: &RenderContext,
    paint: impl FnOnce(&mut Self),
  ) -> Result<()> {
    let mut device = Self::of(canvas, context);

    paint(&mut device);
    device.finish()
  }

  /// If `shape` is a whole-pixel axis-aligned fill rectangle under `transform`, returns its
  /// viewport-clamped placement without allocating an all-255 coverage mask.
  fn whole_pixel_rect_placement(
    &self,
    shape: &FillShape,
    style: &Style,
    transform: Affine,
  ) -> Option<Placement> {
    if style.stroke().is_some() {
      return None;
    }
    let (size, offset) = match shape {
      FillShape::Rect(size) => (*size, Point::ZERO),
      FillShape::RoundedRect {
        border,
        size,
        offset,
      } if border.is_zero() => (*size, *offset),
      _ => return None,
    };
    let device = self.transform * transform * Affine::translation(offset.x, offset.y);
    if !device.only_translation()
      || ![size.width, size.height, device.x, device.y]
        .iter()
        .all(|value| value.fract() == 0.0)
    {
      return None;
    }

    Some(
      SceneBounds::of_rect(size, device)
        .and_then(|bounds| self.canvas.viewport().clamp_bounds(bounds, 0))
        .unwrap_or_default(),
    )
  }

  /// Rasterizes `shape` under `transform`, culled to the canvas.
  fn coverage(&self, shape: &FillShape, style: Style, transform: Affine) -> CoverageMask {
    if let Some(placement) = self.whole_pixel_rect_placement(shape, &style, transform) {
      return CoverageMask {
        alpha: vec![u8::MAX; placement.width as usize * placement.height as usize],
        placement,
      };
    }

    shape_coverage(
      shape,
      style,
      self.transform * transform,
      self.canvas.viewport(),
    )
  }

  /// Crops `src` to `placement` without allocating an intermediate all-255 mask.
  fn crop_mask_to_placement(src: &CoverageMask, placement: Placement) -> Option<CoverageMask> {
    let overlap = placement_overlap(placement, src.placement)?;
    let width = overlap.placement.width as usize;
    let height = overlap.placement.height as usize;
    let src_stride = src.placement.width as usize;
    let src_origin = overlap.rhs_offset.y as usize * src_stride + overlap.rhs_offset.x as usize;

    if overlap.placement == src.placement {
      return Some(src.clone());
    }

    let mut alpha = vec![0u8; width * height];
    for (row_idx, dst_row) in alpha.chunks_exact_mut(width).enumerate() {
      let src_start = src_origin + row_idx * src_stride;
      dst_row.copy_from_slice(&src.alpha[src_start..src_start + width]);
    }
    Some(CoverageMask {
      alpha,
      placement: overlap.placement,
    })
  }

  /// Limits `coverage` to the open clips that `casts_shadow` selects, or `None` when nothing is
  /// left.
  fn clipped(&self, coverage: CoverageMask, casts_shadow: bool) -> Option<CoverageMask> {
    self
      .clips
      .iter()
      .filter(|clip| clip.casts_shadow == casts_shadow)
      .try_fold(coverage, |mut mask, clip| {
        if clip.out {
          attenuate_alpha_by_mask(
            &mut mask.alpha,
            mask.placement,
            &clip.coverage.alpha,
            clip.coverage.placement,
          );

          return Some(mask);
        }

        intersect_alpha_masks(
          &mask.alpha,
          mask.placement,
          &clip.coverage.alpha,
          clip.coverage.placement,
        )
      })
  }

  /// Opens a clip to `shape`, or out of it when `out` is set.
  fn open_clip(&mut self, shape: &FillShape, transform: Affine, out: bool, aliased: bool) {
    let transform = match self.shadow {
      Some(shadow) => Affine::translation(shadow.offset_x, shadow.offset_y) * transform,
      None => transform,
    };
    let coverage = if aliased {
      render_aliased_mask(
        &shape.to_commands(),
        self.transform * transform,
        shape.rule().into(),
        self.canvas.viewport(),
      )
    } else {
      self.coverage(shape, shape.rule().into(), transform)
    };

    self.push_clip_coverage(coverage, out);
  }

  /// Opens a clip to `coverage` at `placement`, or out of it when `out` is set.
  fn push_clip_coverage(&mut self, coverage: CoverageMask, out: bool) {
    self.clips.push(CanvasClip {
      coverage,
      out,
      casts_shadow: self.shadow.is_some(),
    });
  }

  /// Paints `coverage` in `color`, limited to the open clips.
  fn draw_coverage(&mut self, coverage: CoverageMask, color: Color) {
    if let Some(mask) = self.clipped(coverage, false) {
      self
        .canvas
        .draw_mask(&mask.alpha, mask.placement, color, BlendMode::Normal);
    }
  }

  /// Caches blurred rect / rounded-rect shadow masks by `(shape geometry, blur_radius)` when the
  /// shadow lies wholly inside the viewport at an exact integer translation and has no
  /// shadow-casting clip, avoiding redundant rasterization and 2D blur across repeated cards.
  fn try_draw_cached_shadow_shape(
    &mut self,
    shadow_shape: &FillShape,
    shadow: SizedShadow,
    transform: Affine,
  ) -> bool {
    let blur_radius = shadow.blur_radius * self.transform.uniform_scale();
    if blur_radius <= 0.0 || !self.canvas.glyphs().keeps() {
      return false;
    }
    if self.clips.iter().any(|clip| clip.casts_shadow) {
      return false;
    }
    let device =
      self.transform * (Affine::translation(shadow.offset_x, shadow.offset_y) * transform);
    if !device.only_translation() {
      return false;
    }
    let (size, offset, border) = match shadow_shape {
      FillShape::Rect(size) => (*size, Point::ZERO, None),
      FillShape::RoundedRect {
        border,
        size,
        offset,
      } => (*size, *offset, (!border.is_zero()).then_some(*border)),
      _ => return false,
    };
    let origin_x = device.x + offset.x;
    let origin_y = device.y + offset.y;
    if origin_x.fract() != 0.0
      || origin_y.fract() != 0.0
      || origin_x.abs() > 16_777_216.0
      || origin_y.abs() > 16_777_216.0
    {
      return false;
    }
    let shift_x = origin_x as i32;
    let shift_y = origin_y as i32;
    if !size.width.is_finite()
      || !size.height.is_finite()
      || size.width <= 0.0
      || size.height <= 0.0
      || size.width > 16_777_216.0
      || size.height > 16_777_216.0
    {
      return false;
    }
    let base_bounds = Placement {
      left: 0,
      top: 0,
      width: size.width.ceil() as u32,
      height: size.height.ceil() as u32,
    };
    let padding = BlurType::Shadow.extent(blur_radius) as u32;
    let padded_w = base_bounds.width.saturating_add(padding * 2);
    let padded_h = base_bounds.height.saturating_add(padding * 2);
    if checked_area(padded_w, padded_h, 1).is_none()
      || u64::from(padded_w) * u64::from(padded_h) > self.canvas.glyphs().max_entry_bytes()
    {
      return false;
    }
    let padded = Placement {
      left: base_bounds.left + shift_x - padding as i32,
      top: base_bounds.top + shift_y - padding as i32,
      width: padded_w,
      height: padded_h,
    };
    let Some(overlap) = placement_overlap(padded, self.canvas.viewport().placement()) else {
      return true;
    };
    if overlap.placement != padded {
      return false;
    }

    let mut key_buf = [0u8; 62];
    key_buf[0] = b'S';
    key_buf[1] = u8::from(border.is_some());
    key_buf[2..6].copy_from_slice(&size.width.to_bits().to_le_bytes());
    key_buf[6..10].copy_from_slice(&size.height.to_bits().to_le_bytes());
    key_buf[10..14].copy_from_slice(&blur_radius.to_bits().to_le_bytes());
    if let Some(border) = border {
      for (i, radius) in border.radius.0.iter().enumerate() {
        let base = 14 + i * 8;
        key_buf[base..base + 4].copy_from_slice(&radius.x.to_bits().to_le_bytes());
        key_buf[base + 4..base + 8].copy_from_slice(&radius.y.to_bits().to_le_bytes());
      }
      for (i, shape) in border.shape.0.iter().enumerate() {
        let base = 46 + i * 4;
        key_buf[base..base + 4].copy_from_slice(&shape.0.to_bits().to_le_bytes());
      }
    }
    let key = xxh3_64(&key_buf);
    let unshifted_shape = match border {
      Some(border) => FillShape::RoundedRect {
        border,
        size,
        offset: Point::ZERO,
      },
      None => FillShape::Rect(size),
    };
    let local_cull = CanvasViewport::local(Size {
      width: base_bounds.width,
      height: base_bounds.height,
    })
    .inflate(padding as f32, padding as f32);
    let mask = self.canvas.cached_mask(key, || {
      let base = shape_coverage(
        &unshifted_shape,
        unshifted_shape.rule().into(),
        Affine::IDENTITY,
        local_cull,
      );
      if base.alpha.is_empty() {
        return CoverageMask::default();
      }
      let width = base.placement.width.saturating_add(padding * 2);
      let height = base.placement.height.saturating_add(padding * 2);
      if checked_area(width, height, 1).is_none() {
        return CoverageMask::default();
      }
      let source = Placement {
        left: padding as i32,
        top: padding as i32,
        ..base.placement
      };
      let region = Placement {
        left: 0,
        top: 0,
        width,
        height,
      };
      let blurred = blur_alpha_region_bytes(
        &base.alpha,
        source,
        Size { width, height },
        region,
        blur_radius,
        BlurType::Shadow,
      );
      CoverageMask {
        alpha: blurred,
        placement: Placement {
          left: base.placement.left - padding as i32,
          top: base.placement.top - padding as i32,
          width,
          height,
        },
      }
    });
    if mask.alpha.is_empty() {
      return true;
    }
    let placement = Placement {
      left: mask.placement.left + shift_x,
      top: mask.placement.top + shift_y,
      width: mask.placement.width,
      height: mask.placement.height,
    };
    if self.clips.is_empty() {
      self
        .canvas
        .draw_mask(&mask.alpha, placement, shadow.color, BlendMode::Normal);
    } else {
      self.draw_coverage(
        CoverageMask {
          alpha: (*mask.alpha).clone(),
          placement,
        },
        shadow.color,
      );
    }
    true
  }

  /// Paints the shadow `shadow` casts from what `cover` rasterizes under a device transform within
  /// a cull viewport.
  fn draw_blurred(
    &mut self,
    shadow: SizedShadow,
    transform: Affine,
    cover: impl FnOnce(Affine, CanvasViewport) -> CoverageMask,
  ) {
    // Skia's blur mask filter maps its sigma through the CTM (`SkMatrix::mapRadius`). A `text-fit`
    // scale on the run comes from the painter, which scales the shadow it passes.
    let blur_radius = shadow.blur_radius * self.transform.uniform_scale();
    let device =
      self.transform * (Affine::translation(shadow.offset_x, shadow.offset_y) * transform);
    let coverage = cover(device, self.shadow_viewport(blur_radius));

    self.draw_blurred_coverage(coverage, blur_radius, shadow.color);
  }

  /// The canvas viewport grown by how far a shadow of `blur_radius` blurs.
  fn shadow_viewport(&self, blur_radius: f32) -> CanvasViewport {
    let reach = BlurType::Shadow.extent(blur_radius);

    self.canvas.viewport().inflate(reach, reach)
  }

  /// Paints `coverage` in `color`, blurred as a CSS shadow of `blur_radius` blurs.
  fn draw_blurred_coverage(&mut self, coverage: CoverageMask, blur_radius: f32, color: Color) {
    let Some(coverage) = self.clipped(coverage, true) else {
      return;
    };

    if coverage.alpha.is_empty() {
      return;
    }
    if blur_radius <= 0.0 {
      return self.draw_coverage(coverage, color);
    }

    let CoverageMask {
      alpha: mask,
      placement,
    } = coverage;

    let padding = BlurType::Shadow.extent(blur_radius) as u32;
    let width = placement.width.saturating_add(padding * 2);
    let height = placement.height.saturating_add(padding * 2);

    if checked_area(width, height, 1).is_none() {
      return;
    }

    let padded = Placement {
      left: placement.left - padding as i32,
      top: placement.top - padding as i32,
      width,
      height,
    };
    let Some(overlap) = placement_overlap(padded, self.canvas.viewport().placement()) else {
      return;
    };
    let region = Placement {
      left: overlap.lhs_offset.x as i32,
      top: overlap.lhs_offset.y as i32,
      ..overlap.placement
    };
    let source = Placement {
      left: padding as i32,
      top: padding as i32,
      ..placement
    };
    let blurred = blur_alpha_region_bytes(
      &mask,
      source,
      Size { width, height },
      region,
      blur_radius,
      BlurType::Shadow,
    );

    self.draw_coverage(
      CoverageMask {
        alpha: blurred,
        placement: overlap.placement,
      },
      color,
    );
  }

  /// Paints the shadow the open `shadow` casts from `commands` drawn as `style` under `transform`.
  fn draw_shadow_of(
    &mut self,
    shadow: SizedShadow,
    commands: &[PathCommand],
    style: Style,
    transform: Affine,
  ) {
    self.draw_blurred(shadow, transform, |device, cull| {
      render_mask(commands, Some(device), Some(style), Some(cull))
    });
  }

  /// The part of the viewport a layer within `bounds` covers, all of it when `bounds` is unknown.
  fn layer_placement(&self, bounds: Option<LayerBounds>) -> Placement {
    let viewport = self.canvas.viewport();

    bounds
      .and_then(|bounds| SceneBounds::of_rect(bounds.size, self.transform * bounds.transform))
      .and_then(|bounds| viewport.clamp_bounds(bounds, 1))
      .unwrap_or_else(|| viewport.placement())
  }

  /// Paints what `content` draws within `bounds` only where `mask` draws, as a `DstIn` layer keeps
  /// it.
  fn with_painted_mask(
    &mut self,
    bounds: Option<LayerBounds>,
    mask: impl FnOnce(&mut Self),
    content: impl FnOnce(&mut Self),
  ) {
    let placement = self.layer_placement(bounds);
    let subcanvas = match self.canvas.begin_subcanvas(placement) {
      Ok(subcanvas) => subcanvas,
      Err(error) => {
        self.error.get_or_insert(error);
        return;
      }
    };

    mask(self);

    let painted = self.canvas.take_subcanvas(subcanvas);

    self.push_clip_coverage(
      CoverageMask {
        alpha: alpha_mask(painted.data()),
        placement,
      },
      false,
    );
    content(self);
    self.clips.pop();
  }

  /// Draws `run`'s glyphs filled as `fill` says, or their shadow while one is open. The fill and
  /// the stroke each cover the whole run, in the order `paint-order` gives.
  fn draw_glyphs(
    &mut self,
    run: &PositionedInlineRun,
    style: &SizedFontStyle,
    fill: GlyphFill,
    frame: BoxFrame,
  ) -> Result<()> {
    let glyph_run = &run.glyph_run;
    let local = run.transform(frame.translation());
    let offset = run.glyph_offset(frame.layout);
    let (color, stroke_color) = match fill {
      GlyphFill::Mask => (Color::black(), Color::black()),
      GlyphFill::Text => (glyph_run.brush.color, glyph_run.brush.stroke_color),
    };
    // A span may set `-webkit-text-stroke` for itself, so it comes off the run.
    let stroke = (glyph_run.brush.stroke_width, stroke_color);
    let placed = |glyph: &PositionedGlyph| Point {
      x: offset.x + glyph.x,
      y: offset.y + glyph.y,
    };

    // Approximate: one shadow per run, where Blink's `DropShadowPaintFilter` covers a fragment.
    if let Some(shadow) = self.shadow {
      // Skia's blur mask filter maps its sigma through the CTM (`SkMatrix::mapRadius`).
      let blur_radius = shadow.blur_radius * self.transform.uniform_scale();
      let viewport = self.shadow_viewport(blur_radius);
      let cast = self.transform * Affine::translation(shadow.offset_x, shadow.offset_y);
      let text_stroke = (stroke.0 > 0.0).then(|| Stroke {
        width: stroke.0,
        line_join: style.parent.misc_inherited_data.stroke_linejoin,
        ..Stroke::default()
      });
      let mut coverages = Vec::with_capacity(glyph_run.glyphs.len());

      for glyph in &glyph_run.glyphs {
        let at = placed(glyph);
        let transform = cast * local * Affine::translation(at.x, at.y);

        match run.resolved_glyphs.get(&glyph.id).map(AsRef::as_ref) {
          Some(ResolvedGlyph::Outline(outline)) => {
            let signature = outline.cache_signature();

            coverages.push(cached_glyph_mask(
              self.canvas.glyphs(),
              signature,
              outline.paths(),
              transform,
              None,
            ));
            if let Some(text_stroke) = &text_stroke {
              coverages.push(cached_glyph_mask(
                self.canvas.glyphs(),
                signature,
                outline.paths(),
                transform,
                Some(text_stroke),
              ));
            }
          }
          Some(ResolvedGlyph::Bitmap(bitmap)) => {
            coverages
              .extend(bitmap_coverage(bitmap, transform, viewport).map(CoverageMask::shared));
          }
          None => {}
        }
      }

      // The cached masks are uncropped, so one wholly outside would only widen the union.
      coverages.retain(|mask| viewport.overlaps(mask.placement));

      if let Some(coverage) = union_alpha_masks(coverages) {
        self.draw_blurred_coverage(coverage, blur_radius, shadow.color);
      }

      return Ok(());
    }

    let transform = self.transform * local;

    // Cull completely off-screen runs before scanning palettes or looking up glyph masks.
    if stroke.0 <= 0.0
      && transform.only_translation()
      && !glyph_run.glyphs.is_empty()
      && run
        .resolved_glyphs
        .values()
        .all(|glyph| matches!(**glyph, ResolvedGlyph::Outline(_)))
    {
      let mut ink_min_y = f32::INFINITY;
      let mut ink_max_y = f32::NEG_INFINITY;
      for glyph in run.resolved_glyphs.values() {
        if let Some((_, min_y, _, max_y)) = glyph.ink_extents() {
          ink_min_y = ink_min_y.min(min_y);
          ink_max_y = ink_max_y.max(max_y);
        }
      }
      if !ink_min_y.is_finite() {
        return Ok(());
      }
      let viewport = self.canvas.viewport();
      let vp_top = viewport.origin.y as f32 - 2.0;
      let vp_bottom = viewport.bottom() as f32 + 2.0;
      let base_y = transform.y + offset.y;
      let any_visible_y = glyph_run.glyphs.iter().any(|glyph| {
        let gy = base_y + glyph.y;
        gy + ink_max_y >= vp_top && gy + ink_min_y <= vp_bottom
      });
      if !any_visible_y {
        return Ok(());
      }
    }

    let has_color_layers = glyph_run.glyphs.iter().any(|glyph| {
      matches!(
        run.resolved_glyphs.get(&glyph.id).map(std::ops::Deref::deref),
        Some(ResolvedGlyph::Outline(outline)) if outline.color_layers().is_some()
      )
    });
    let font_ref = if has_color_layers {
      Some(
        FontRef::from_index(glyph_run.font_data(), glyph_run.font_index)
          .map_err(|_| FontError::InvalidFontIndex)?,
      )
    } else {
      None
    };
    let palettes = font_ref.as_ref().map(MetadataProvider::color_palettes);
    let palette = palettes.as_ref().and_then(|palettes| palettes.get(0));

    for phase in glyph_run.brush.paint_order.text_phases() {
      if phase == PaintPhase::Stroke && stroke.0 <= 0.0 {
        continue;
      }

      for glyph in &glyph_run.glyphs {
        if let Some(content) = run.resolved_glyphs.get(&glyph.id) {
          draw_glyph(
            phase,
            content,
            self.canvas,
            style,
            stroke,
            transform,
            placed(glyph),
            color,
            palette.as_ref(),
          )?;
        }
      }
    }

    Ok(())
  }

  /// Fills `shape` under `transform` with `source`, whose pixels `box_to_source` finds from the
  /// box's coordinates, sampled with `algorithm`.
  pub(crate) fn fill_shape_with_source(
    &mut self,
    shape: &FillShape,
    transform: Affine,
    source: PaintSource<'_>,
    box_to_source: Affine,
    algorithm: ImageScalingAlgorithm,
  ) {
    if let Some(fill) = self.visible_fill(shape, transform) {
      self.composite_fill(fill, source, box_to_source, algorithm);
    }
  }

  /// The coverage of `shape` under `transform` that the clips leave, and the canvas pixels it
  /// covers, or none when nothing of it shows.
  fn visible_fill(&self, shape: &FillShape, transform: Affine) -> Option<VisibleFill> {
    let canvas_to_box = self.transform.invert()?;
    let style: Style = shape.rule().into();
    let coverage = if let Some(rect_placement) =
      self.whole_pixel_rect_placement(shape, &style, transform)
      && let Some(first_pos_idx) = self
        .clips
        .iter()
        .position(|clip| !clip.casts_shadow && !clip.out)
    {
      let initial =
        Self::crop_mask_to_placement(&self.clips[first_pos_idx].coverage, rect_placement)?;
      self
        .clips
        .iter()
        .enumerate()
        .filter(|&(idx, clip)| idx != first_pos_idx && !clip.casts_shadow)
        .try_fold(initial, |mut mask, (_, clip)| {
          if clip.out {
            attenuate_alpha_by_mask(
              &mut mask.alpha,
              mask.placement,
              &clip.coverage.alpha,
              clip.coverage.placement,
            );
            return Some(mask);
          }
          intersect_alpha_masks(
            &mask.alpha,
            mask.placement,
            &clip.coverage.alpha,
            clip.coverage.placement,
          )
        })?
    } else {
      let coverage = self.coverage(shape, style, transform);
      self.clipped(coverage, false)?
    };
    let CoverageMask {
      alpha: mask,
      placement,
    } = coverage;

    Some(VisibleFill {
      mask,
      placement,
      canvas_to_box,
    })
  }

  /// Composites `source` through `fill`, whose pixels `box_to_source` finds from the box's
  /// coordinates.
  fn composite_fill(
    &mut self,
    fill: VisibleFill,
    source: PaintSource<'_>,
    box_to_source: Affine,
    algorithm: ImageScalingAlgorithm,
  ) {
    self.canvas.composite_mask_source(
      &fill.mask,
      fill.placement,
      source,
      MaskSamplingOptions {
        canvas_to_source: box_to_source * fill.canvas_to_box,
        sample_bias: Point { x: 0.5, y: 0.5 },
        algorithm,
      },
      BlendMode::Normal,
    );
  }
}

/// `shape` filled or stroked as `style` under `device` within `cull`, a rect fill through
/// [`render_rect_mask`] where it applies and anything else as a path.
fn shape_coverage(
  shape: &FillShape,
  style: Style,
  device: Affine,
  cull: CanvasViewport,
) -> CoverageMask {
  if style.stroke().is_none() {
    match shape {
      FillShape::Rect(size) => {
        if let Some(coverage) = render_rect_mask(*size, device, Some(cull)) {
          return coverage;
        }
      }
      FillShape::RoundedRect {
        border,
        size,
        offset,
      } if border.is_zero() => {
        if let Some(coverage) = render_rect_mask(
          *size,
          device * Affine::translation(offset.x, offset.y),
          Some(cull),
        ) {
          return coverage;
        }
      }
      _ => {}
    }
  }

  render_mask(&shape.to_commands(), Some(device), Some(style), Some(cull))
}

impl PaintDevice for CanvasDevice<'_> {
  fn transform(&self) -> Affine {
    self.transform
  }

  fn fill_shape(&mut self, shape: &FillShape, color: Color, transform: Affine) {
    if let Some(shadow) = self.shadow {
      if self.try_draw_cached_shadow_shape(shape, shadow, transform) {
        return;
      }
      return self.draw_blurred(shadow, transform, |device, cull| {
        shape_coverage(shape, shape.rule().into(), device, cull)
      });
    }

    let unclipped = self.clips.is_empty();
    let (border, size, offset) = match shape {
      FillShape::Rect(size) if unclipped && self.tiles_whole_pixels(*size, transform) => {
        (BorderProperties::default(), *size, Point::ZERO)
      }
      FillShape::RoundedRect {
        border,
        size,
        offset,
      } if unclipped
        && self.tiles_whole_pixels(*size, transform * Affine::translation(offset.x, offset.y)) =>
      {
        (*border, *size, *offset)
      }
      _ => {
        let coverage = self.coverage(shape, shape.rule().into(), transform);

        return self.draw_coverage(coverage, color);
      }
    };
    if size.width <= 0.0 || size.height <= 0.0 {
      return;
    }
    let tile = ColorTile::new(color, size.width as u32, size.height as u32);

    self.canvas.overlay_image(
      &BackgroundTile::Color(tile),
      border,
      self.transform * transform * Affine::translation(offset.x, offset.y),
      self.algorithm,
      BlendMode::Normal,
    );
  }

  fn stroke_shape(&mut self, shape: &FillShape, stroke: &StrokeStyle, transform: Affine) {
    if let Some(shadow) = self.shadow {
      return self.draw_shadow_of(
        shadow,
        &shape.to_commands(),
        Style::Stroke(Stroke::from(stroke)),
        transform,
      );
    }

    let coverage = self.coverage(shape, Style::Stroke(Stroke::from(stroke)), transform);

    self.draw_coverage(coverage, stroke.color);
  }

  fn push_clip(&mut self, shape: &FillShape, transform: Affine) {
    self.open_clip(shape, transform, false, false);
  }

  fn push_clip_out(&mut self, shape: &FillShape, transform: Affine) {
    self.open_clip(shape, transform, true, false);
  }

  fn push_aliased_clip(&mut self, shape: &FillShape, transform: Affine) {
    self.open_clip(shape, transform, false, true);
  }

  fn push_aliased_clip_out(&mut self, shape: &FillShape, transform: Affine) {
    self.open_clip(shape, transform, true, true);
  }

  fn with_border_mask(
    &mut self,
    border: &BorderProperties,
    size: Size<f32>,
    origin: Point<f32>,
    content: impl FnOnce(&mut Self),
  ) {
    self.with_painted_mask(
      Some(LayerBounds {
        size,
        transform: Affine::translation(origin.x, origin.y),
      }),
      |device| BoxBorderPainter::new(border, size).paint(origin, device),
      content,
    );
  }

  fn pop_clip(&mut self) {
    self.clips.pop();
  }

  fn begin_layer(&mut self, opacity: f32, bounds: Option<LayerBounds>) {
    let placement = self.layer_placement(bounds);
    let layer = match self.canvas.begin_subcanvas(placement) {
      Ok(subcanvas) => Some((subcanvas, opacity)),
      Err(error) => {
        self.error.get_or_insert(error);
        None
      }
    };

    self.layers.push(layer);
  }

  fn end_layer(&mut self) {
    if let Some(Some((subcanvas, opacity))) = self.layers.pop() {
      self
        .canvas
        .composite_subcanvas(subcanvas, BlendMode::Normal, opacity);
    }
  }

  fn fill_shadow(&mut self, shape: &ShadowShape, shadow: &SizedShadow, transform: Affine) {
    let fill = shape.fill_shape();

    self.draw_shadow_of(*shadow, &fill.to_commands(), fill.rule().into(), transform);
  }
}

/// A strip background's id, size, and subpixel origin, then the window of it a fill shows.
type StripTileKey = ((usize, u32, u32, u32, u32), (i32, i32, u32, u32));

/// The part of a fill the clips leave, with the canvas pixels it covers.
struct VisibleFill {
  mask: Vec<u8>,
  placement: Placement,
  canvas_to_box: Affine,
}

impl VisibleFill {
  /// The pixels of a `size` source that `box_to_source` maps this fill onto, with a pixel of margin
  /// for filtering, or none when they miss the source. A fill that scales, rotates, or skews keeps
  /// the whole source, since its filter reaches past a pixel of margin and shifting its sampling by
  /// the window would round differently.
  fn source_window(&self, box_to_source: Affine, size: Size<u32>) -> Option<Placement> {
    let canvas_to_source = box_to_source * self.canvas_to_box;

    if !canvas_to_source.only_translation() {
      return Placement::from_bounds(0, 0, size.width as i32, size.height as i32);
    }

    let x = canvas_to_source.x;
    let y = canvas_to_source.y;

    Placement::from_bounds(
      ((self.placement.left as f32 + x).floor() as i32 - 1).max(0),
      ((self.placement.top as f32 + y).floor() as i32 - 1).max(0),
      ((self.placement.right() as f32 + x).ceil() as i32 + 1).min(size.width as i32),
      ((self.placement.bottom() as f32 + y).ceil() as i32 + 1).min(size.height as i32),
    )
  }
}

impl GlyphDevice for CanvasDevice<'_> {
  fn fill_background_layers(
    &mut self,
    background: &StripBackground<'_>,
    clip: &FillShape,
    transform: Affine,
  ) {
    let context = background.context;
    // The strip rasterizes on the device pixel grid, so its layers land where they snapped.
    let origin = background.strip.origin;
    let device = if self.transform.only_translation() {
      Point {
        x: origin.x + self.transform.x,
        y: origin.y + self.transform.y,
      }
    } else {
      origin
    };
    let fraction = Point {
      x: device.x - device.x.floor(),
      y: device.y - device.y.floor(),
    };
    let size = Size {
      width: (background.strip.layout.size.width + fraction.x).ceil() as u32,
      height: (background.strip.layout.size.height + fraction.y).ceil() as u32,
    };
    let key = (
      background.id,
      size.width,
      size.height,
      fraction.x.to_bits(),
      fraction.y.to_bits(),
    );
    let box_to_strip = Affine::translation(fraction.x - origin.x, fraction.y - origin.y);
    let Some(fill) = self.visible_fill(clip, transform) else {
      return;
    };
    // Only the strip pixels under the fill show, as Blink's shader fills the strip under its clip.
    let Some(window) = fill.source_window(box_to_strip, size) else {
      return;
    };
    let key = (key, (window.left, window.top, window.width, window.height));
    let cached = self
      .strip_tiles
      .iter()
      .position(|(cached, _)| *cached == key)
      .map(|index| self.strip_tiles.swap_remove(index).1);
    let tile = match cached {
      Some(tile) => tile,
      None => background_image_layers(
        &background.background,
        Rect {
          left: window.left as f32 - fraction.x,
          top: window.top as f32 - fraction.y,
          right: window.right() as f32 - fraction.x,
          bottom: window.bottom() as f32 - fraction.y,
        },
        context,
      )
      .and_then(|layers| {
        rasterize_layers(
          layers,
          Size::new(window.width, window.height),
          context,
          BorderProperties::default(),
          Affine::translation(
            fraction.x - window.left as f32,
            fraction.y - window.top as f32,
          ),
        )
      })
      .unwrap_or_else(|error| {
        self.error.get_or_insert(error);
        None
      }),
    };

    if let Some(tile) = &tile {
      self.composite_fill(
        fill,
        tile.into(),
        Affine::translation(-window.left as f32, -window.top as f32) * box_to_strip,
        context.style.misc_inherited_data.image_rendering,
      );
    }
    self.strip_tiles.push((key, tile));
  }

  fn fill_text_clip(
    &mut self,
    background: &StripBackground<'_>,
    clip: &FillShape,
    transform: Affine,
    mask: &mut dyn FnMut(&mut dyn GlyphDevice),
  ) {
    let bounds = match clip {
      FillShape::Rect(size) => Some(LayerBounds {
        size: *size,
        transform,
      }),
      _ => None,
    };

    self.with_painted_mask(
      bounds,
      |device| mask(device),
      |device| background.fill(clip, transform, device),
    );
  }

  fn begin_shadow(&mut self, shadow: &SizedShadow) {
    self.shadow = Some(*shadow);
  }

  fn end_shadow(&mut self) {
    self.shadow = None;
  }

  fn draw_glyph_run(
    &mut self,
    run: &PositionedInlineRun,
    style: &SizedFontStyle,
    fill: GlyphFill,
    frame: BoxFrame,
  ) {
    if let Err(error) = self.draw_glyphs(run, style, fill, frame) {
      self.error.get_or_insert(error);
    }
  }
}

pub(crate) fn draw_background(
  context: &RenderContext,
  canvas: &mut Canvas,
  layout: Layout,
  text_clip: Option<&TextClip>,
) -> Result<()> {
  let painter = BoxPainter::new(context, layout);
  let background = painter.background();
  let mut device = CanvasDevice::of(canvas, context);

  // A blending layer mixes with the layers and color beneath it and nothing behind the box, so
  // the whole background composites in one tile, color included.
  let isolated = background
    .layers
    .iter()
    .any(|layer| layer.blend_mode != BlendMode::Normal);

  // Approximate: the color paints even under an opaque image layer, and the color and each layer
  // antialias their own rounded edge, where Blink skips a color the top layer occludes and, under
  // `kBackgroundBleedClipLayer`, clips them all in one layer so the edge blends once.
  if !isolated && !matches!(background.clip, BackgroundClipArea::BorderArea(_)) {
    painter.background_color(Point::ZERO, &mut device);
  }

  // Layers composite in a pixmap over the snapped border box, where their tiles land on pixels.
  let size = background.size.map(|size| size as u32);
  let offset = background.offset;
  let into_frame = Affine::translation(-offset.x, -offset.y);
  let frame_transform = context.transform * Affine::translation(offset.x, offset.y);

  match background.clip {
    BackgroundClipArea::BorderBox(border_radius) if isolated => {
      if let Some(tile) = rasterize_layers(
        collect_background_layers(&background, context)?,
        size,
        context,
        BorderProperties::default(),
        into_frame,
      )? {
        canvas.overlay_image(
          &tile,
          border_radius,
          frame_transform,
          context.style.misc_inherited_data.image_rendering,
          BlendMode::Normal,
        );
      }
    }
    BackgroundClipArea::BorderBox(border_radius) => {
      let layers = background_image_layers(&background, background.border_box(), context)?;

      if border_radius.is_zero() && layers.iter().all(TileLayer::blits) {
        blit_background_tiles(&layers, background.border_box(), context, canvas);
      } else if let Some(layer) = single_direct_layer(
        &layers,
        background.border_box(),
        offset,
        size,
        context.transform,
        canvas,
      ) {
        let transform = context.transform * Affine::translation(layer.x, layer.y);
        canvas.overlay_image(
          layer.tile,
          border_radius,
          transform,
          context.style.misc_inherited_data.image_rendering,
          layer.blend_mode,
        );
      } else if let Some(tile) = rasterize_layers(
        layers,
        size,
        context,
        BorderProperties::default(),
        into_frame,
      )? {
        canvas.overlay_image(
          &tile,
          border_radius,
          frame_transform,
          context.style.misc_inherited_data.image_rendering,
          BlendMode::Normal,
        );
      }
    }
    BackgroundClipArea::Inner(clip) => {
      let layers = if isolated {
        collect_background_layers(&background, context)?
      } else {
        background_image_layers(&background, background.border_box(), context)?
      };

      draw_clipped_background(clip, offset, layers, context, canvas)?;
    }
    BackgroundClipArea::BorderArea(_) => {
      let tile = rasterize_layers(
        collect_background_layers(&background, context)?,
        size,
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

/// Blits each tile of `layers`, cutting the ones that cross the edge of `border_box` to it.
fn blit_background_tiles(
  layers: &[TileLayer],
  border_box: Rect<f32>,
  context: &RenderContext,
  canvas: &mut Canvas,
) {
  let algorithm = context.style.misc_inherited_data.image_rendering;

  for layer in layers {
    let (width, height) = layer.tile.dimensions();
    let mut cuts: Vec<(IntRect, Pixmap)> = Vec::new();

    for y in &layer.ys {
      for x in &layer.xs {
        let Some(part) = layer.visible_part(*x, *y, border_box) else {
          continue;
        };
        let transform = layer.tile_transform(context.transform, *x, *y);

        if part.width() != width || part.height() != height {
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
            transform * Affine::translation(part.left as f32, part.top as f32),
            algorithm,
            layer.blend_mode,
          );
          continue;
        }

        if transform.only_translation()
          && canvas.overlay_background_tile_direct(
            &layer.tile,
            Point {
              x: transform.x,
              y: transform.y,
            },
            layer.blend_mode,
          )
        {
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
}

/// Approximate: a clip a bleed inset leaves with fractional edges shrinks to the whole pixels
/// inside it, where Blink clips the layers to the fractional edges. Only an opaque border's inset
/// gives one, and the pixels it drops lie under that border. A padding or content box clip has
/// whole-pixel edges and keeps them.
fn draw_clipped_background(
  clip: ClipBox,
  offset: Point<f32>,
  layers: TileLayers,
  context: &RenderContext,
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
    context,
    clip.border,
    Affine::translation(-at.x, -at.y),
  )? {
    canvas.overlay_image(
      &tile,
      BorderProperties::default(),
      context.transform * Affine::translation(at.x, at.y),
      context.style.misc_inherited_data.image_rendering,
      BlendMode::Normal,
    );
  }

  Ok(())
}

pub(crate) fn draw_border(
  context: &RenderContext,
  canvas: &mut Canvas,
  layout: Layout,
) -> Result<()> {
  CanvasDevice::paint(canvas, context, |device| {
    BoxPainter::new(context, layout).paint_border(Point::ZERO, device);
  })
}

/// A box's outline and the device state it paints with, kept until the box's children are done.
pub(crate) struct DeferredOutline {
  outline: PendingOutline,
  transform: Affine,
  algorithm: ImageScalingAlgorithm,
}

impl DeferredOutline {
  /// The outline of the box `context` paints at `layout`, or `None` when it paints none.
  pub(crate) fn of(context: &RenderContext, layout: Layout) -> Option<Self> {
    Some(Self {
      outline: BoxPainter::new(context, layout).pending_outline(Point::ZERO)?,
      transform: context.transform,
      algorithm: context.style.misc_inherited_data.image_rendering,
    })
  }

  pub(crate) fn paint(&self, canvas: &mut Canvas) -> Result<()> {
    let mut device = CanvasDevice::new(canvas, self.transform, self.algorithm);

    self.outline.paint(&mut device);
    device.finish()
  }
}

struct DirectLayer<'a> {
  tile: &'a BackgroundTile,
  x: f32,
  y: f32,
  blend_mode: BlendMode,
}

fn single_direct_layer<'a>(
  layers: &'a [TileLayer],
  area: Rect<f32>,
  offset: Point<f32>,
  size: Size<u32>,
  context_transform: Affine,
  canvas: &Canvas,
) -> Option<DirectLayer<'a>> {
  let [layer] = layers else {
    return None;
  };
  if layer.xs.len() != 1 || layer.ys.len() != 1 || !layer.blits() || !layer.fits(area) {
    return None;
  }

  let (x, y) = (layer.xs[0], layer.ys[0]);
  if matches!(layer.tile, BackgroundTile::Color(_)) {
    if !canvas.has_no_constraint_mask() {
      return None;
    }
    return Some(DirectLayer {
      tile: &layer.tile,
      x,
      y,
      blend_mode: layer.blend_mode,
    });
  }

  // Only bypass `rasterize_layers` when this single tile covers the exact border box frame, so
  // `border_radius` aligns identically with `frame_transform`.
  if layer.blend_mode != BlendMode::Normal
    || x != offset.x
    || y != offset.y
    || layer.tile.dimensions() != (size.width, size.height)
  {
    return None;
  }

  // Minified bitmaps only avoid per-pixel box sampling when the overlay can take the whole-pixel
  // translation row path; otherwise materialize the downscaled tile once via `rasterize_layers`.
  if let BackgroundTile::SampledBitmap {
    source,
    width,
    height,
    algo,
  } = &layer.tile
    && !matches!(algo, ImageScalingAlgorithm::Pixelated)
    && (source.width() > *width || source.height() > *height)
  {
    let transform = context_transform * Affine::translation(x, y);
    if !(transform.only_translation() && transform.x.fract() == 0.0 && transform.y.fract() == 0.0) {
      return None;
    }
  }

  Some(DirectLayer {
    tile: &layer.tile,
    x,
    y,
    blend_mode: layer.blend_mode,
  })
}

pub(crate) fn draw_image_node_content(
  image: &ImageData,
  context: &RenderContext,
  canvas: &mut Canvas,
  layout: Layout,
) -> Result<()> {
  let Ok(image_source) = image.src.resolve_ref(context) else {
    return Ok(());
  };

  draw_image(&image_source, context, canvas, layout)
}

#[cfg(test)]
mod tests {
  use takumi_core::{
    geometry::{Point, Rect, Size},
    layout::border::BorderProperties,
    painter::{BoxBorderPainter, FillShape, PaintDevice, StrokeStyle},
    path::Stroke,
    style::{Affine, BorderStyle, Color, ImageScalingAlgorithm, Sides, SpacePair},
  };

  use super::CanvasDevice;
  use crate::{Canvas, style::LineCap};

  fn paint_border(
    border: BorderProperties,
    canvas: &mut Canvas,
    size: Size<f32>,
    transform: Affine,
  ) {
    let mut device = CanvasDevice::new(canvas, transform, ImageScalingAlgorithm::Auto);

    BoxBorderPainter::new(&border, size).paint(Point::ZERO, &mut device);
  }

  fn test_border(style: BorderStyle, width: f32) -> BorderProperties {
    BorderProperties {
      width: Rect {
        top: width,
        right: width,
        bottom: width,
        left: width,
      },
      color: Rect {
        top: Color([255, 0, 0, 255]),
        right: Color([255, 0, 0, 255]),
        bottom: Color([255, 0, 0, 255]),
        left: Color([255, 0, 0, 255]),
      },
      radius: Sides([SpacePair::from_single(0.0); 4]),
      style: Rect {
        top: style,
        right: style,
        bottom: style,
        left: style,
      },
      image_rendering: ImageScalingAlgorithm::Auto,
      collapsed: false,
      shape: Sides::default(),
    }
  }

  #[test]
  fn an_aliased_clip_keeps_the_pixels_whose_centres_it_covers() {
    let mut canvas = Canvas::new(Size {
      width: 4,
      height: 1,
    });
    let mut device = CanvasDevice::new(&mut canvas, Affine::IDENTITY, ImageScalingAlgorithm::Auto);

    device.push_aliased_clip(
      &FillShape::Rect(Size::new(1.0, 1.0)),
      Affine::translation(0.5, 0.0),
    );
    device.fill_shape(
      &FillShape::Rect(Size::new(4.0, 1.0)),
      Color::black(),
      Affine::IDENTITY,
    );
    device.pop_clip();

    let image = canvas
      .into_inner()
      .unwrap_or_else(|error| unreachable!("test canvas should be readable: {error}"));
    let alpha: Vec<u8> = (0..4).map(|x| image.get_pixel(x, 0)[3]).collect();

    assert_eq!(alpha, [0, 255, 0, 0]);
  }

  #[test]
  fn solid_border_draws_continuous_edge() {
    let mut canvas = Canvas::new(Size {
      width: 48,
      height: 48,
    });

    paint_border(
      test_border(BorderStyle::Solid, 4.0),
      &mut canvas,
      Size {
        width: 48.0,
        height: 48.0,
      },
      Affine::IDENTITY,
    );

    let image = canvas
      .into_inner()
      .unwrap_or_else(|error| unreachable!("test canvas should be readable: {error}"));
    assert!((8..40).all(|x| image.get_pixel(x, 2)[3] > 0));
  }

  #[test]
  fn a_fractional_rounded_rect_covers_its_last_partial_pixel() {
    let mut canvas = Canvas::new(Size {
      width: 16,
      height: 16,
    });
    let mut device = CanvasDevice::new(&mut canvas, Affine::IDENTITY, ImageScalingAlgorithm::Auto);

    device.fill_shape(
      &FillShape::RoundedRect {
        border: BorderProperties::default(),
        size: Size {
          width: 10.5,
          height: 10.0,
        },
        offset: Point { x: 1.0, y: 1.0 },
      },
      Color([0, 0, 0, 255]),
      Affine::IDENTITY,
    );

    let image = canvas
      .into_inner()
      .unwrap_or_else(|error| unreachable!("test canvas should be readable: {error}"));
    let alpha = image.get_pixel(11, 5)[3];

    assert!((96..=160).contains(&alpha), "{alpha}");
  }

  #[test]
  fn hidden_border_does_not_draw() {
    let mut canvas = Canvas::new(Size {
      width: 24,
      height: 24,
    });

    paint_border(
      test_border(BorderStyle::Hidden, 4.0),
      &mut canvas,
      Size {
        width: 24.0,
        height: 24.0,
      },
      Affine::IDENTITY,
    );

    let image = canvas
      .into_inner()
      .unwrap_or_else(|error| unreachable!("test canvas should be readable: {error}"));
    assert!(image.pixels().iter().all(|pixel| pixel[3] == 0));
  }

  #[test]
  fn dashed_border_draws_pattern() {
    let mut canvas = Canvas::new(Size {
      width: 48,
      height: 48,
    });

    paint_border(
      test_border(BorderStyle::Dashed, 4.0),
      &mut canvas,
      Size {
        width: 48.0,
        height: 48.0,
      },
      Affine::IDENTITY,
    );

    let image = canvas
      .into_inner()
      .unwrap_or_else(|error| unreachable!("test canvas should be readable: {error}"));

    let row: Vec<u8> = (0..48).map(|x| image.get_pixel(x, 2)[3]).collect();
    let has_opaque = row.iter().any(|&a| a > 0);
    let has_transparent = row.iter().skip(8).take(32).any(|&a| a == 0);

    assert!(has_opaque, "Dashed border should have opaque pixels");
    assert!(
      has_transparent,
      "Dashed border should have transparent gaps"
    );
  }

  #[test]
  fn dotted_border_draws_pattern() {
    let mut canvas = Canvas::new(Size {
      width: 48,
      height: 48,
    });

    paint_border(
      test_border(BorderStyle::Dotted, 4.0),
      &mut canvas,
      Size {
        width: 48.0,
        height: 48.0,
      },
      Affine::IDENTITY,
    );

    let image = canvas
      .into_inner()
      .unwrap_or_else(|error| unreachable!("test canvas should be readable: {error}"));

    let row: Vec<u8> = (0..48).map(|x| image.get_pixel(x, 2)[3]).collect();
    let has_opaque = row.iter().any(|&a| a > 0);
    let has_transparent = row.iter().skip(8).take(32).any(|&a| a == 0);

    assert!(has_opaque, "Dotted border should have opaque pixels");
    assert!(
      has_transparent,
      "Dotted border should have transparent gaps"
    );
  }

  #[test]
  fn thin_dotted_border_draws_square_dots() {
    let stroke = StrokeStyle::border(
      Color::black(),
      2.0,
      BorderStyle::Dotted.dash_pattern(2.0, 48.0, false),
    );
    let stroke = Stroke::from(&stroke);
    let Some(dash_pattern) = stroke.dash else {
      unreachable!("thin dotted stroke should produce a dash pattern");
    };

    assert_eq!(stroke.line_cap, LineCap::Butt);
    assert_eq!(dash_pattern.intervals(), [2.0, 2.0]);
  }

  #[test]
  fn dashed_border_top_only_draws_pattern() {
    let mut canvas = Canvas::new(Size {
      width: 48,
      height: 48,
    });
    let mut border = test_border(BorderStyle::Dashed, 0.0);
    border.width.top = 4.0;

    paint_border(
      border,
      &mut canvas,
      Size {
        width: 48.0,
        height: 48.0,
      },
      Affine::IDENTITY,
    );

    let image = canvas
      .into_inner()
      .unwrap_or_else(|error| unreachable!("test canvas should be readable: {error}"));
    let top_row: Vec<u8> = (8..40).map(|x| image.get_pixel(x, 2)[3]).collect();

    assert!(
      top_row.iter().any(|&alpha| alpha > 0),
      "Top dashed side should contain opaque pixels"
    );
    assert!(
      top_row.contains(&0),
      "Top dashed side should contain transparent gaps"
    );
    assert_eq!(
      image.get_pixel(24, 45)[3],
      0,
      "Bottom side should stay transparent for top-only dashed border"
    );
    assert_eq!(
      image.get_pixel(2, 24)[3],
      0,
      "Left side should stay transparent for top-only dashed border"
    );
    assert_eq!(
      image.get_pixel(45, 24)[3],
      0,
      "Right side should stay transparent for top-only dashed border"
    );
  }

  #[test]
  fn dotted_border_left_only_draws_pattern() {
    let mut canvas = Canvas::new(Size {
      width: 48,
      height: 48,
    });
    let mut border = test_border(BorderStyle::Dotted, 0.0);
    border.width.left = 4.0;

    paint_border(
      border,
      &mut canvas,
      Size {
        width: 48.0,
        height: 48.0,
      },
      Affine::IDENTITY,
    );

    let image = canvas
      .into_inner()
      .unwrap_or_else(|error| unreachable!("test canvas should be readable: {error}"));
    let left_column: Vec<u8> = (8..40).map(|y| image.get_pixel(2, y)[3]).collect();

    assert!(
      left_column.iter().any(|&alpha| alpha > 0),
      "Left dotted side should contain opaque pixels"
    );
    assert!(
      left_column.contains(&0),
      "Left dotted side should contain transparent gaps"
    );
    assert_eq!(
      image.get_pixel(24, 2)[3],
      0,
      "Top side should stay transparent for left-only dotted border"
    );
    assert_eq!(
      image.get_pixel(45, 24)[3],
      0,
      "Right side should stay transparent for left-only dotted border"
    );
    assert_eq!(
      image.get_pixel(24, 45)[3],
      0,
      "Bottom side should stay transparent for left-only dotted border"
    );
  }

  #[test]
  fn solid_fast_path_skips_hidden_side_with_positive_width() {
    let mut canvas = Canvas::new(Size {
      width: 48,
      height: 48,
    });
    let mut border = test_border(BorderStyle::Solid, 4.0);
    border.style.top = BorderStyle::Hidden;

    paint_border(
      border,
      &mut canvas,
      Size {
        width: 48.0,
        height: 48.0,
      },
      Affine::IDENTITY,
    );

    let image = canvas
      .into_inner()
      .unwrap_or_else(|error| unreachable!("test canvas should be readable: {error}"));

    assert_eq!(
      image.get_pixel(24, 2)[3],
      0,
      "Hidden top side should stay transparent"
    );
    let right_band_has_ink = (44..48).any(|x| image.get_pixel(x, 24)[3] > 0);
    assert!(
      right_band_has_ink,
      "Visible right side should still be painted"
    );
  }

  #[test]
  fn double_fast_path_skips_hidden_side_with_positive_width() {
    let mut canvas = Canvas::new(Size {
      width: 48,
      height: 48,
    });
    let mut border = test_border(BorderStyle::Double, 6.0);
    border.style.top = BorderStyle::Hidden;

    paint_border(
      border,
      &mut canvas,
      Size {
        width: 48.0,
        height: 48.0,
      },
      Affine::IDENTITY,
    );

    let image = canvas
      .into_inner()
      .unwrap_or_else(|error| unreachable!("test canvas should be readable: {error}"));

    assert_eq!(
      image.get_pixel(24, 2)[3],
      0,
      "Hidden top side should stay transparent"
    );
    let right_band_has_ink = (42..48).any(|x| image.get_pixel(x, 24)[3] > 0);
    assert!(
      right_band_has_ink,
      "Visible right side should still be painted"
    );
  }

  #[test]
  fn solid_fallback_ignores_hidden_neighbor_widths() {
    let mut canvas = Canvas::new(Size {
      width: 64,
      height: 64,
    });
    let mut border = test_border(BorderStyle::Hidden, 0.0);
    border.style.top = BorderStyle::Solid;
    border.width.top = 8.0;
    border.style.right = BorderStyle::Dashed;
    border.width.right = 8.0;
    border.width.left = 24.0;

    paint_border(
      border,
      &mut canvas,
      Size {
        width: 64.0,
        height: 64.0,
      },
      Affine::IDENTITY,
    );

    let image = canvas
      .into_inner()
      .unwrap_or_else(|error| unreachable!("test canvas should be readable: {error}"));

    assert!(
      image.get_pixel(4, 3)[3] > 0,
      "Visible top side should not be clipped by hidden left width"
    );
    assert_eq!(
      image.get_pixel(3, 32)[3],
      0,
      "Hidden left side should stay transparent"
    );
  }

  #[test]
  fn oversized_solid_border_fills_without_panicking() {
    let mut canvas = Canvas::new(Size {
      width: 20,
      height: 20,
    });
    let border = test_border(BorderStyle::Solid, 40.0);

    paint_border(
      border,
      &mut canvas,
      Size {
        width: 20.0,
        height: 20.0,
      },
      Affine::IDENTITY,
    );

    let image = canvas
      .into_inner()
      .unwrap_or_else(|error| unreachable!("test canvas should be readable: {error}"));

    assert!(
      image.get_pixel(10, 10)[3] > 0,
      "Oversized border should still render a valid filled mask"
    );
  }
}
