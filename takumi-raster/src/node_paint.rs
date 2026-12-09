//! Raster box decorations, compositing [`takumi_core::layout::decoration`].

use std::{mem, sync::Arc};

use crate::{int_rect::IntRect, pixmap::Pixmap};
use skrifa::{FontRef, MetadataProvider};
use takumi_core::{
  blur::{ImageBlur, MaskBlur},
  geometry::{ComputedLayout as Layout, CoverageMask, PathCommand, Point, Rect, Size},
  layout::{
    decoration::ClipBox,
    inline::{PositionedGlyph, PositionedInlineRun},
  },
  paint_property::{ClipKind, ClipNode},
  painter::{
    BackgroundClipArea, BoxBackground, BoxBorderPainter, BoxFrame, BoxPainter, CellArea,
    CellBackground, FillShape, GlyphDevice, GlyphFill, LayerBounds, PaintDevice, PendingOutline,
    ShadowShape, StripBackground, StrokeStyle, TableDecorations, TextClip,
  },
  path::Stroke,
  resources::{font::FontError, glyph::ResolvedGlyph},
  scene::SceneBounds,
  shadow::SizedShadow,
  style::{BlurType, Color, ImageScalingAlgorithm, PaintPhase},
};

use super::{
  BackgroundTile, BorderProperties, Canvas, CanvasViewport, ColorTile, PaintSource, RenderContext,
  SizedFontStyle, TileLayer, TileLayers, background_image_layers, collect_background_layers,
  draw_image, rasterize_layers,
};

use crate::{
  CanvasSubcanvas, Error, MaskSamplingOptions, PlacedMask, Placement, Result, Style, alpha_mask,
  attenuate_alpha_by_mask, bitmap_coverage, cached_glyph_mask, checked_area, draw_glyph,
  intersect_alpha_masks,
  layout::node::ImageData,
  mask_filter::{BlurMaskFilter, NinePatch},
  mul_div_255, placement_overlap, render_aliased_mask, render_mask, render_rect_mask,
  style::{Affine, BlendMode},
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
  within_shape(
    canvas,
    transform * Affine::translation(cell.offset.x, cell.offset.y),
    FillShape::Rect(cell.size),
    paint,
  )
}

/// Runs `paint` with the canvas masked to `shape`, placed under `transform`.
fn within_shape(
  canvas: &mut Canvas,
  transform: Affine,
  shape: FillShape,
  paint: impl FnOnce(&mut Canvas) -> Result<()>,
) -> Result<()> {
  let clip = ClipNode {
    parent: None,
    transform,
    kind: ClipKind::Shape(shape),
    owner: Vec::new(),
  };
  let Some(mask) = PlacedMask::of_clip(&clip, canvas.viewport()) else {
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
  /// What the open shadow's decoration lines cover, the layer Blink paints them into.
  decoration_shadow: Vec<CoverageMask>,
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
      decoration_shadow: Vec::new(),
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

  /// Rasterizes `shape` under `transform`, culled to the canvas.
  fn coverage(&self, shape: &FillShape, style: Style, transform: Affine) -> CoverageMask {
    let device = self.transform * transform;

    if let FillShape::Rect(size) = shape
      && style.stroke().is_none()
      && device.only_translation()
      && [size.width, size.height, device.x, device.y]
        .iter()
        .all(|value| value.fract() == 0.0)
    {
      let placement = SceneBounds::of_rect(*size, device)
        .and_then(|bounds| self.canvas.viewport().clamp_bounds(bounds, 0))
        .unwrap_or_default();

      return CoverageMask {
        alpha: vec![u8::MAX; placement.width as usize * placement.height as usize],
        placement,
      };
    }

    shape_coverage(shape, style, device, self.canvas.viewport())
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

  /// Paints the shadow `shadow` casts from what `cover` rasterizes under a device transform within
  /// a cull viewport.
  fn draw_blurred(
    &mut self,
    shadow: SizedShadow,
    transform: Affine,
    cover: impl FnOnce(Affine, CanvasViewport) -> CoverageMask,
  ) {
    let filter = self.shadow_filter(&shadow);
    let coverage = cover(
      self.shadow_device(&shadow, transform),
      self.shadow_viewport(filter, MaskBlur::clip_margin),
    );

    self.draw_blurred_coverage(coverage, filter, MaskBlur::clip_margin, shadow.color);
  }

  /// The blur `shadow` sets on what it casts. Skia's blur mask filter maps its sigma through the
  /// CTM (`SkMatrix::mapRadius`), and a `text-fit` scale on a run comes from the painter, which
  /// scales the shadow it passes.
  fn shadow_filter(&self, shadow: &SizedShadow) -> Option<BlurMaskFilter> {
    BlurMaskFilter::of_shadow(shadow.blur_radius * self.transform.uniform_scale())
  }

  /// The device transform `shadow` casts what `transform` places through, moved by its offset.
  fn shadow_device(&self, shadow: &SizedShadow, transform: Affine) -> Affine {
    self.transform * (Affine::translation(shadow.offset_x, shadow.offset_y) * transform)
  }

  /// The canvas viewport grown by the `reach` of a shadow's mask that `filter` reads past it.
  fn shadow_viewport(
    &self,
    filter: Option<BlurMaskFilter>,
    reach: fn(MaskBlur) -> u32,
  ) -> CanvasViewport {
    let margin = filter
      .and_then(BlurMaskFilter::mask_blur)
      .map_or(0.0, |blur| reach(blur) as f32);

    self.canvas.viewport().inflate(margin, margin)
  }

  /// The pixels the viewport and the open clips that do not cast the shadow leave, the clip bounds
  /// Skia's `compute_mask_bounds` trims a mask to.
  fn clip_bounds(&self) -> Option<Placement> {
    self
      .clips
      .iter()
      .filter(|clip| !clip.out && !clip.casts_shadow)
      .try_fold(self.canvas.viewport().placement(), |bounds, clip| {
        placement_overlap(bounds, clip.coverage.placement).map(|overlap| overlap.placement)
      })
  }

  /// Paints `coverage` in `color`, blurred as `filter` blurs a mask read up to `reach` past the
  /// clip bounds: Skia's `SkMaskFilterBase::filterPath` past the nine-patches with
  /// [`MaskBlur::clip_margin`], or `SkScalerContext::getImage`'s whole glyph with
  /// [`MaskBlur::border`].
  fn draw_blurred_coverage(
    &mut self,
    coverage: CoverageMask,
    filter: Option<BlurMaskFilter>,
    reach: fn(MaskBlur) -> u32,
    color: Color,
  ) {
    let Some(coverage) = self.clipped(coverage, true) else {
      return;
    };

    if coverage.alpha.is_empty() {
      return;
    }

    let Some(blur) = filter.and_then(BlurMaskFilter::mask_blur) else {
      return self.draw_coverage(coverage, color);
    };
    let Some(clip_bounds) = self.clip_bounds() else {
      return;
    };
    let Some(source) = clip_bounds.inflate(reach(blur) as i32) else {
      return;
    };
    let Some(region) = placement_overlap(coverage.placement, source)
      .and_then(|overlap| overlap.placement.inflate(blur.border() as i32))
      .and_then(|blurred| placement_overlap(blurred, clip_bounds))
      .map(|overlap| overlap.placement)
    else {
      return;
    };

    if checked_area(region.width, region.height, 1).is_none() {
      return;
    }

    let alpha = blur.blur_region(&coverage.alpha, coverage.placement, source, region);

    self.draw_coverage(
      CoverageMask {
        alpha,
        placement: region,
      },
      color,
    );
  }

  /// The image filter blur `shadow` sets on the decoration lines it casts, its sigma mapped onto
  /// the device through the CTM.
  fn decoration_blur(&self, shadow: &SizedShadow) -> Option<ImageBlur> {
    let sigma = BlurType::Shadow.to_sigma(shadow.blur_radius);

    ImageBlur::new(self.transform.map_deviation(Point { x: sigma, y: sigma }))
  }

  /// Gathers what `cover` rasterizes under a device transform within a cull viewport into the open
  /// shadow's decoration layer, moved by the shadow's offset.
  fn cast_decoration(
    &mut self,
    shadow: SizedShadow,
    transform: Affine,
    cover: impl FnOnce(Affine, CanvasViewport) -> CoverageMask,
  ) {
    let outset = self
      .decoration_blur(&shadow)
      .map_or(Point::new(0, 0), ImageBlur::outset);
    let coverage = cover(
      self.shadow_device(&shadow, transform),
      self
        .canvas
        .viewport()
        .inflate(outset.x as f32, outset.y as f32),
    );

    if let Some(coverage) = self.clipped(coverage, true)
      && !coverage.alpha.is_empty()
    {
      self.decoration_shadow.push(coverage);
    }
  }

  /// Paints the open shadow's decoration layer as Blink's text shadow `DropShadowPaintFilter` in
  /// `kDrawShadowOnly` does: the lines drawn black over each other, blurred, and filled with the
  /// shadow's colour. Approximate: the offset moves the lines before they rasterize, where Skia
  /// moves the blurred layer, so a fractional offset shifts their antialiasing instead.
  fn paint_decoration_shadow(&mut self, shadow: &SizedShadow) {
    let masks = mem::take(&mut self.decoration_shadow);
    let Some(bounds) = masks.iter().map(|mask| mask.placement).reduce(|a, b| {
      Placement::from_bounds(
        a.left.min(b.left),
        a.top.min(b.top),
        a.right().max(b.right()),
        a.bottom().max(b.bottom()),
      )
      .unwrap_or(a)
    }) else {
      return;
    };

    if checked_area(bounds.width, bounds.height, 1).is_none() {
      return;
    }

    let mut layer = vec![[0u8]; bounds.width as usize * bounds.height as usize];

    for mask in &masks {
      let Some(overlap) = placement_overlap(bounds, mask.placement) else {
        continue;
      };
      let (into, from, width) = (
        overlap.lhs_offset,
        overlap.rhs_offset,
        overlap.placement.width as usize,
      );

      for row in 0..overlap.placement.height as usize {
        let target = (into.y as usize + row) * bounds.width as usize + into.x as usize;
        let source = (from.y as usize + row) * mask.placement.width as usize + from.x as usize;

        // Each line is drawn black over those before it, `srcover`.
        for (pixel, &alpha) in layer[target..target + width]
          .iter_mut()
          .zip(&mask.alpha[source..source + width])
        {
          pixel[0] = alpha.saturating_add(mul_div_255(pixel[0], u8::MAX - alpha));
        }
      }
    }

    let coverage = match self.decoration_blur(shadow) {
      None => CoverageMask {
        alpha: layer.into_iter().map(|[alpha]| alpha).collect(),
        placement: bounds,
      },
      Some(blur) => {
        let outset = blur.outset();
        let Some(region) = Placement::from_bounds(
          bounds.left - outset.x as i32,
          bounds.top - outset.y as i32,
          bounds.right() + outset.x as i32,
          bounds.bottom() + outset.y as i32,
        )
        .and_then(|grown| placement_overlap(grown, self.canvas.viewport().placement()))
        .map(|overlap| overlap.placement) else {
          return;
        };
        let Some(blurred) = blur.blur_region(
          &layer,
          bounds.width as usize,
          bounds.height as usize,
          Rect {
            left: i64::from(region.left - bounds.left),
            right: i64::from(region.right() - bounds.left),
            top: i64::from(region.top - bounds.top),
            bottom: i64::from(region.bottom() - bounds.top),
          },
        ) else {
          return;
        };

        CoverageMask {
          alpha: blurred.into_iter().map(|[alpha]| alpha).collect(),
          placement: region,
        }
      }
    };

    self.draw_coverage(coverage, shadow.color);
  }

  /// Paints `patch` in `color` within the viewport, as `draw_nine` blits it through the clips.
  fn draw_nine_patch(&mut self, patch: &NinePatch, color: Color) {
    let Some(region) = patch
      .outer
      .placement()
      .and_then(|outer| placement_overlap(outer, self.canvas.viewport().placement()))
      .map(|overlap| overlap.placement)
    else {
      return;
    };

    if checked_area(region.width, region.height, 1).is_none() {
      return;
    }

    self.draw_coverage(
      CoverageMask {
        alpha: patch.render(region),
        placement: region,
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

  /// Draws `run`'s glyphs filled as `fill` says, or the shadow of their fill while one is open. The
  /// fill and the stroke each cover the whole run, in the order `paint-order` gives.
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

    // Blink sets the shadow's blur mask filter on the fill pass only (`DrawTextPasses` clears the
    // stroke pass's looper when the fill runs), so Skia blurs each glyph's whole mask on its own
    // and blends them.
    if let Some(shadow) = self.shadow {
      let filter = self.shadow_filter(&shadow);
      let viewport = self.shadow_viewport(filter, MaskBlur::border);
      let cast = self.shadow_device(&shadow, Affine::IDENTITY);

      for glyph in &glyph_run.glyphs {
        let at = placed(glyph);
        let transform = cast * local * Affine::translation(at.x, at.y);
        let coverage = match run.resolved_glyphs.get(&glyph.id).map(AsRef::as_ref) {
          Some(ResolvedGlyph::Outline(outline)) => Some(cached_glyph_mask(
            self.canvas.glyphs(),
            outline.cache_signature(),
            outline.paths(),
            transform,
            None,
          )),
          Some(ResolvedGlyph::Bitmap(bitmap)) => {
            bitmap_coverage(bitmap, transform, viewport).map(CoverageMask::shared)
          }
          _ => None,
        };

        // The cached masks are uncropped, so one wholly outside blurs nothing onto the canvas.
        if let Some(coverage) = coverage.filter(|mask| viewport.overlaps(mask.placement)) {
          let coverage = CoverageMask {
            alpha: Arc::unwrap_or_clone(coverage.alpha),
            placement: coverage.placement,
          };

          self.draw_blurred_coverage(coverage, filter, MaskBlur::border, shadow.color);
        }
      }

      return Ok(());
    }

    let transform = self.transform * local;
    let font = FontRef::from_index(glyph_run.font_data(), glyph_run.font_index)
      .map_err(|_| FontError::InvalidFontIndex)?;
    let palettes = font.color_palettes();
    let palette = palettes.get(0);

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
    let coverage = self.coverage(shape, shape.rule().into(), transform);
    let CoverageMask {
      alpha: mask,
      placement,
    } = self.clipped(coverage, false)?;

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
  if let FillShape::Rect(size) = shape
    && style.stroke().is_none()
    && let Some(coverage) = render_rect_mask(*size, device, Some(cull))
  {
    return coverage;
  }

  render_mask(&shape.to_commands(), Some(device), Some(style), Some(cull))
}

impl PaintDevice for CanvasDevice<'_> {
  fn transform(&self) -> Affine {
    self.transform
  }

  fn fill_shape(&mut self, shape: &FillShape, color: Color, transform: Affine) {
    if let Some(shadow) = self.shadow {
      return self.cast_decoration(shadow, transform, |device, cull| {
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
      let style = Style::Stroke(Stroke::from(stroke));

      return self.cast_decoration(shadow, transform, |device, cull| {
        render_mask(&shape.to_commands(), Some(device), Some(style), Some(cull))
      });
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
    let patch = self
      .shadow_filter(shadow)
      .and_then(|filter| filter.shadow_nine_patch(shape, self.shadow_device(shadow, transform)));

    if let Some(patch) = patch {
      return self.draw_nine_patch(&patch, shadow.color);
    }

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
    if let Some(shadow) = self.shadow.take() {
      self.paint_decoration_shadow(&shadow);
    }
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

  // Approximate: the color paints even under an opaque image layer, where Blink skips it.
  if !isolated
    && !background.clips_in_layer
    && !matches!(background.clip, BackgroundClipArea::BorderArea(_))
  {
    painter.background_color(Point::ZERO, &mut device);
  }

  let layers = || {
    if isolated || background.clips_in_layer {
      collect_background_layers(&background, context)
    } else {
      background_image_layers(&background, background.border_box(), context)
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
      let layers = background_image_layers(&background, background.border_box(), context)?;

      within_shape(canvas, frame_transform, clip.into(), |canvas| {
        draw_frame_layers(layers, &background, frame_transform, context, canvas)
      })?;
    }
    BackgroundClipArea::BorderArea(_) => {
      let offset = background.offset;
      let into_frame = Affine::translation(-offset.x, -offset.y);
      let tile = rasterize_layers(
        collect_background_layers(&background, context)?,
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

/// Paints `layers` over `background`'s snapped border box inside the corners of `border_radius`,
/// compositing them in one tile when `isolated`.
pub(crate) fn draw_border_box_layers(
  background: &BoxBackground,
  layers: TileLayers,
  border_radius: BorderProperties,
  isolated: bool,
  context: &RenderContext,
  canvas: &mut Canvas,
) -> Result<()> {
  let offset = background.offset;
  let frame_transform = context.transform * Affine::translation(offset.x, offset.y);

  if isolated {
    if let Some(tile) = rasterize_layers(
      layers,
      background.size.map(|size| size as u32),
      context,
      BorderProperties::default(),
      Affine::translation(-offset.x, -offset.y),
    )? {
      canvas.overlay_image(
        &tile,
        border_radius,
        frame_transform,
        context.style.misc_inherited_data.image_rendering,
        BlendMode::Normal,
      );
    }
    return Ok(());
  }
  if border_radius.is_zero() {
    return draw_frame_layers(layers, background, frame_transform, context, canvas);
  }
  if !background.clips_in_layer
    && let Some(layer) = single_solid_color_layer(&layers, background.border_box(), canvas)
  {
    canvas.overlay_image(
      layer.tile,
      border_radius,
      context.transform * Affine::translation(layer.x, layer.y),
      context.style.misc_inherited_data.image_rendering,
      layer.blend_mode,
    );
    return Ok(());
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
      .and_then(|bounds| canvas.viewport().clamp_bounds(bounds, 1))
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
fn draw_frame_layers(
  layers: TileLayers,
  background: &BoxBackground<'_>,
  frame_transform: Affine,
  context: &RenderContext,
  canvas: &mut Canvas,
) -> Result<()> {
  let algorithm = context.style.misc_inherited_data.image_rendering;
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

/// Blits each tile of `layer`, cutting the ones that cross the edge of `border_box` to it.
fn blit_background_tiles(
  layer: &TileLayer,
  border_box: Rect<f32>,
  context: &RenderContext,
  canvas: &mut Canvas,
) {
  let algorithm = context.style.misc_inherited_data.image_rendering;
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

      if canvas.overlay_background_tile_direct(
        &layer.tile,
        Point {
          x: transform.x,
          y: transform.y,
        },
        layer.blend_mode,
      ) {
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

struct SolidColorLayer<'a> {
  tile: &'a BackgroundTile,
  x: f32,
  y: f32,
  blend_mode: BlendMode,
}

fn single_solid_color_layer<'a>(
  layers: &'a [TileLayer],
  area: Rect<f32>,
  canvas: &Canvas,
) -> Option<SolidColorLayer<'a>> {
  if !canvas.has_no_constraint_mask() {
    return None;
  }
  let [layer] = layers else {
    return None;
  };
  if !matches!(layer.tile, BackgroundTile::Color(_)) {
    return None;
  }
  if layer.xs.len() != 1
    || layer.ys.len() != 1
    || !layer.blits(Affine::IDENTITY)
    || !layer.fits(area)
  {
    return None;
  }
  Some(SolidColorLayer {
    tile: &layer.tile,
    x: layer.xs[0],
    y: layer.ys[0],
    blend_mode: layer.blend_mode,
  })
}

pub(crate) fn draw_image_node_content(
  image: &ImageData,
  context: &RenderContext,
  canvas: &mut Canvas,
  layout: Layout,
) -> Result<()> {
  let Ok(image_source) = image.src.resolve(context) else {
    return Ok(());
  };

  draw_image(&image_source, context, canvas, layout)
}

#[cfg(test)]
mod tests {
  use takumi_core::{
    geometry::{Point, Rect, Size},
    layout::{border::BorderProperties, decoration::ClipBox},
    painter::{BoxBorderPainter, FillShape, PaintDevice, ShadowShape, StrokeStyle},
    path::Stroke,
    shadow::SizedShadow,
    style::{AbsoluteColor, Affine, BorderStyle, Color, ImageScalingAlgorithm, Sides, SpacePair},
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
      color: Sides([AbsoluteColor::from(Color([255, 0, 0, 255])); 4]).into(),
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

  /// The alpha a black `blur_radius` shadow of `shape` leaves on a transparent `width` by `height`
  /// canvas, row by row.
  fn shadow_alpha(width: u32, height: u32, shape: ShadowShape, blur_radius: f32) -> Vec<Vec<u8>> {
    let mut canvas = Canvas::new(Size { width, height });
    let mut device = CanvasDevice::new(&mut canvas, Affine::IDENTITY, ImageScalingAlgorithm::Auto);

    device.fill_shadow(
      &shape,
      &SizedShadow {
        offset_x: 0.0,
        offset_y: 0.0,
        blur_radius,
        spread_radius: 0.0,
        color: Color::black(),
      },
      Affine::IDENTITY,
    );

    let image = canvas
      .into_inner()
      .unwrap_or_else(|error| unreachable!("test canvas should be readable: {error}"));

    (0..height)
      .map(|y| (0..width).map(|x| image.get_pixel(x, y)[3]).collect())
      .collect()
  }

  fn rect_box(left: f32, top: f32, right: f32, bottom: f32) -> ClipBox {
    ClipBox {
      border: BorderProperties::default(),
      size: Size {
        width: right - left,
        height: bottom - top,
      },
      offset: Point { x: left, y: top },
      origin: None,
    }
  }

  fn column(rows: &[Vec<u8>], x: usize) -> Vec<u8> {
    rows.iter().map(|row| row[x]).collect()
  }

  // Expected values come from a literal transcription of Skia's `SkBlurMask::BlurRect`,
  // `SkBlurMaskFilterImpl::filterRectsToNine`, and `draw_nine_clipped`.
  #[test]
  fn a_rect_shadow_blurs_through_skias_analytic_nine_patch() {
    let rows = shadow_alpha(
      80,
      70,
      ShadowShape::Inside(rect_box(20.0, 20.0, 60.0, 50.0)),
      4.0,
    );

    assert_eq!(
      rows[14],
      [
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
        1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0
      ]
    );
    assert_eq!(
      rows[17],
      [
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 3, 7, 12, 17, 22, 26, 28, 29, 29, 29,
        29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29,
        29, 29, 29, 29, 29, 29, 28, 26, 22, 17, 12, 7, 3, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0
      ]
    );
    assert_eq!(
      rows[20],
      [
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 2, 7, 17, 36, 62, 91, 116, 135, 146, 151, 152,
        152, 152, 152, 152, 152, 152, 152, 152, 152, 152, 152, 152, 152, 152, 152, 152, 152, 152,
        152, 152, 152, 152, 152, 152, 152, 152, 152, 152, 152, 151, 146, 135, 116, 91, 62, 36, 17,
        7, 2, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0
      ]
    );
    assert_eq!(
      rows[35],
      [
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 3, 11, 29, 61, 104, 152, 195, 227, 245, 253,
        255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255,
        255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 253, 245, 227, 195, 152, 104,
        61, 29, 11, 3, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0
      ]
    );
    assert_eq!(
      column(&rows, 16),
      [
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 3, 4, 7, 8, 10, 11, 11, 11, 11, 11,
        11, 11, 11, 11, 11, 11, 11, 11, 11, 11, 11, 11, 11, 11, 11, 11, 11, 11, 11, 10, 8, 7, 4, 3,
        1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0
      ]
    );
    assert_eq!(
      column(&rows, 40),
      [
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 3, 11, 29, 61, 104, 152, 195, 227, 245, 253,
        255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255,
        255, 255, 253, 245, 227, 195, 152, 104, 61, 29, 11, 3, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0
      ]
    );
  }

  // Too small for the nine-patch, so Skia blurs the rect's mask with `SkMaskBlurFilter`'s three
  // box passes.
  #[test]
  fn a_small_rect_shadow_blurs_through_skias_box_passes() {
    let rows = shadow_alpha(
      30,
      30,
      ShadowShape::Inside(rect_box(10.0, 10.0, 14.0, 13.0)),
      4.0,
    );

    assert_eq!(
      rows[11],
      [
        0, 0, 0, 0, 0, 1, 6, 16, 32, 51, 68, 79, 79, 68, 51, 32, 16, 6, 1, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0
      ]
    );
    assert_eq!(
      column(&rows, 12),
      [
        0, 0, 0, 0, 0, 2, 8, 20, 38, 58, 74, 79, 74, 58, 38, 20, 8, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0
      ]
    );
  }

  // A sigma below 2 takes `SkMaskBlurFilter`'s discrete Gaussian.
  #[test]
  fn a_small_sigma_shadow_blurs_through_skias_gaussian() {
    let rows = shadow_alpha(
      16,
      16,
      ShadowShape::Inside(rect_box(5.0, 5.0, 8.0, 7.0)),
      2.0,
    );

    assert_eq!(
      rows[5],
      [0, 0, 0, 9, 46, 129, 157, 129, 46, 9, 0, 0, 0, 0, 0, 0]
    );
    assert_eq!(
      rows[6],
      [0, 0, 0, 9, 46, 129, 157, 129, 46, 9, 0, 0, 0, 0, 0, 0]
    );
    assert_eq!(
      column(&rows, 6),
      [0, 0, 0, 12, 60, 157, 157, 60, 12, 0, 0, 0, 0, 0, 0, 0]
    );
  }

  // An inset shadow's rect hole makes two nested rects, which Skia blurs as a nine-patch with an
  // empty centre.
  #[test]
  fn an_inset_rect_shadow_blurs_through_skias_nested_rect_nine_patch() {
    let rows = shadow_alpha(
      60,
      50,
      ShadowShape::Outside {
        hole: rect_box(15.0, 12.0, 45.0, 38.0),
        bounds: Rect {
          left: 0.0,
          top: 0.0,
          right: 60.0,
          bottom: 50.0,
        },
      },
      3.0,
    );

    assert_eq!(
      rows[12],
      [
        165, 220, 246, 255, 255, 255, 255, 255, 255, 255, 255, 255, 249, 232, 197, 148, 113, 96,
        90, 90, 90, 90, 90, 90, 90, 90, 90, 90, 90, 90, 90, 90, 90, 90, 90, 90, 90, 90, 90, 90, 90,
        90, 96, 113, 148, 197, 232, 249, 255, 255, 255, 255, 255, 255, 255, 255, 255, 246, 220,
        165
      ]
    );
    assert_eq!(
      rows[14],
      [
        165, 220, 246, 255, 255, 255, 255, 255, 255, 255, 255, 255, 246, 221, 168, 96, 43, 18, 9,
        9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 18, 43, 96, 168, 221,
        246, 255, 255, 255, 255, 255, 255, 255, 255, 255, 246, 220, 165
      ]
    );
    assert_eq!(
      rows[25],
      [
        165, 220, 246, 255, 255, 255, 255, 255, 255, 255, 255, 255, 246, 220, 165, 90, 35, 9, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 9, 35, 90, 165, 220, 246,
        255, 255, 255, 255, 255, 255, 255, 255, 255, 246, 220, 165
      ]
    );
    assert_eq!(
      column(&rows, 30),
      [
        165, 220, 246, 255, 255, 255, 255, 255, 255, 246, 220, 165, 90, 35, 9, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 9, 35, 90, 165, 220, 246, 255, 255, 255, 255, 255,
        255, 246, 220, 165
      ]
    );
  }

  // A shape left of the canvas, too small for the nine-patch, still blurs onto it as it would one
  // further in.
  #[test]
  fn an_off_canvas_shadow_blurs_onto_the_canvas() {
    let off = shadow_alpha(
      30,
      30,
      ShadowShape::Inside(rect_box(-6.0, -5.0, -2.0, -2.0)),
      8.0,
    );
    let inside = shadow_alpha(
      50,
      50,
      ShadowShape::Inside(rect_box(14.0, 15.0, 18.0, 18.0)),
      8.0,
    );
    let shifted: Vec<Vec<u8>> = inside[20..].iter().map(|row| row[20..].to_vec()).collect();

    assert!(off[0][0] > 0, "the shadow loses its off-canvas source");
    assert_eq!(off, shifted);
  }
}
