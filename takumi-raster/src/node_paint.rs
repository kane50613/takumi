//! Raster box decorations, compositing [`takumi_core::layout::decoration`].

mod background;
use std::{iter, sync::Arc};

use crate::{int_rect::IntRect, matrix::local_clip};
pub(crate) use background::*;
use skrifa::{FontRef, MetadataProvider};
use takumi_core::{
  blur::blur_alpha_region,
  content_key::ContentKey,
  geometry::{ComputedLayout as Layout, CoverageMask, PathCommand, Point, Rect, Size},
  layout::{
    decoration::ClipBox,
    inline::{ImageGlyph, PositionedGlyph, TextFragment},
  },
  paint_property::{ClipKind, ClipNode},
  painter::{
    BackgroundClipArea, BoxBackground, BoxBorderPainter, BoxFrame, BoxPainter, CellArea,
    CellBackground, FillShape, GlyphDevice, GlyphFill, LayerBounds, PaintDevice, ShadowShape,
    StripBackground, StrokeStyle, TableDecorations, TextClip,
  },
  path::Stroke,
  resources::{font::FontError, glyph::ResolvedGlyph},
  scene::SceneBounds,
  shadow::SizedShadow,
  style::{Color, ImageScalingAlgorithm, PaintPhase},
};

#[cfg(feature = "svg")]
use takumi_core::resources::glyph::ResolvedBitmapGlyph;

#[cfg(feature = "svg")]
use crate::{
  SvgPixmapRasterizer,
  resources::image::{ImageSource, SvgRaster},
};

use super::{
  BorderProperties, BoxStyle, Canvas, CanvasViewport, PaintSource, TileLayer, background_layers,
  draw_image, rasterize_layers,
};

use crate::{
  BlurType, CanvasSubcanvas, Error, GlyphViewport, MaskRegion, PlacedMask, Placement, Result,
  SamplingOptions, Style, alpha_mask, bitmap_coverage, checked_area, clip_alpha, draw_bitmap_glyph,
  draw_glyph,
  layout::node::ImageData,
  placement_overlap, render_aliased_mask, render_mask, render_rect_mask,
  style::{Affine, BlendMode},
  union_alpha_masks,
};

impl MaskRegion {
  /// Source and output are relative to the padded shadow. Fractional translations and
  /// clipping are already in the source pixels and the two placements.
  fn blurred(&self, canvas: &mut Canvas, region: Placement, sigma: f32) -> Vec<u8> {
    let source = Placement {
      left: self.coverage.placement.left - self.extent.left,
      top: self.coverage.placement.top - self.extent.top,
      ..self.coverage.placement
    };
    let size = Size::new(self.extent.width, self.extent.height);
    let render = || CoverageMask {
      alpha: blur_alpha_region(
        &self.coverage.alpha,
        source,
        size,
        region,
        Point::new(sigma, sigma),
      ),
      placement: region,
    };

    if std::mem::replace(&mut canvas.shadow_size, size) != size
      || u64::from(region.width) * u64::from(region.height) > canvas.glyphs().max_entry_bytes()
    {
      return render().alpha;
    }

    let bounds = |rect: Placement| [rect.left as u32, rect.top as u32, rect.width, rect.height];
    let key = ContentKey::of_value(&(
      b"shadow",
      [size.width, size.height, sigma.to_bits()],
      bounds(source),
      bounds(region),
      &self.coverage.alpha,
    ));

    Arc::unwrap_or_clone(canvas.glyphs().glyph_mask(key, render).alpha)
  }
}

/// Paints the own decorations of the box `painter` paints, bottom to top: outset shadows,
/// background, through `text_clip` when it has one, inset shadows, and border when `paints_border`.
pub(crate) fn draw_box_shell(
  painter: &BoxPainter<'_>,
  canvas: &mut Canvas,
  text_clip: Option<&TextClip>,
  paints_border: bool,
) -> Result<()> {
  draw_shell_around(painter, canvas, paints_border, |canvas| {
    draw_background(painter, canvas, text_clip)
  })
}

/// Paints the shadows and border of a box around the background that `background` paints.
fn draw_shell_around(
  painter: &BoxPainter<'_>,
  canvas: &mut Canvas,
  paints_border: bool,
  background: impl FnOnce(&mut Canvas) -> Result<()>,
) -> Result<()> {
  let context = painter.context();
  CanvasDevice::paint(canvas, context, |device| {
    painter.paint_normal_box_shadows(Point::ZERO, device);
  })?;
  background(canvas)?;
  CanvasDevice::paint(canvas, context, |device| {
    painter.paint_inset_box_shadows(Point::ZERO, device);
    if paints_border {
      painter.paint_border(Point::ZERO, device);
    }
  })
}

/// Paints the own decorations of the box `painter` paints as its part in a table paints them.
pub(crate) fn draw_table_box_shell(
  painter: &BoxPainter<'_>,
  canvas: &mut Canvas,
  text_clip: Option<&TextClip>,
  table: TableDecorations,
) -> Result<()> {
  let context = painter.context();
  let layout = painter.layout();

  match table {
    TableDecorations::None => draw_box_shell(painter, canvas, text_clip, true),
    TableDecorations::Cell {
      paints_border,
      clip: None,
    } => draw_box_shell(painter, canvas, text_clip, paints_border),
    TableDecorations::Cell {
      paints_border,
      clip: Some(clip),
    } => within_cell(canvas, clip, |canvas| {
      draw_box_shell(painter, canvas, text_clip, paints_border)
    }),
    TableDecorations::Table {
      grid,
      grid_offset,
      paints_border,
      columns,
    } => {
      canvas.translated(grid_offset, |canvas| {
        draw_box_shell(
          &BoxPainter::of_fragment(context, grid),
          canvas,
          text_clip,
          paints_border,
        )
      })?;

      for column in columns {
        for background in column.cells {
          draw_cell_background(&column.node.context, canvas, layout, background)?;
        }
      }
      Ok(())
    }
    TableDecorations::Part { cells } => draw_shell_around(painter, canvas, false, |canvas| {
      for background in cells {
        draw_cell_background(context, canvas, layout, background)?;
      }
      Ok(())
    }),
  }
}

/// Draws the background of `context`, a table part, over `background.area` inside its cell, both
/// placed relative to the box painting it.
fn draw_cell_background(
  context: &BoxStyle,
  canvas: &mut Canvas,
  layout: Layout,
  background: CellBackground,
) -> Result<()> {
  let at = background.area.offset;

  let part_layout = Layout {
    location: layout.location + at,
    size: background.area.size,
    border: Rect::default(),
    padding: Rect::default(),
  };

  within_cell(canvas, background.cell, |canvas| {
    canvas.translated(at, |canvas| {
      draw_background(&BoxPainter::new(context, part_layout), canvas, None)
    })
  })
}

/// Runs `paint` with the canvas masked to `cell`.
fn within_cell(
  canvas: &mut Canvas,
  cell: CellArea,
  paint: impl FnOnce(&mut Canvas) -> Result<()>,
) -> Result<()> {
  within_shape(
    canvas,
    canvas.transform * Affine::translation(cell.offset.x, cell.offset.y),
    FillShape::Rect(cell.size),
    paint,
  )
}

/// Runs `paint` with the canvas masked to `shape`, placed under `transform`.
pub(crate) fn within_shape(
  canvas: &mut Canvas,
  transform: Affine,
  shape: FillShape,
  paint: impl FnOnce(&mut Canvas) -> Result<()>,
) -> Result<()> {
  let mut paint = Some(paint);
  within_shape_dyn(canvas, transform, shape, &mut |canvas| {
    if let Some(paint) = paint.take() {
      paint(canvas)
    } else {
      Ok(())
    }
  })
}

#[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
fn within_shape_dyn(
  canvas: &mut Canvas,
  transform: Affine,
  shape: FillShape,
  paint: &mut dyn FnMut(&mut Canvas) -> Result<()>,
) -> Result<()> {
  let clip = ClipNode {
    parent: None,
    transform,
    kind: ClipKind::Shape(Arc::new(shape)),
    owner: 0..0,
  };
  let Some(mask) = PlacedMask::of_clip(&clip, transform, canvas.viewport()) else {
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
  pub(crate) algorithm: ImageScalingAlgorithm,
  /// Each open clip.
  pub(crate) clips: Vec<CanvasClip>,
  /// Each open layer and the opacity it composites at, or `None` when it could not open.
  layers: Vec<Option<(CanvasSubcanvas, f32)>>,
  /// The shadow every draw becomes while one is open.
  shadow: Option<SizedShadow>,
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
  pub(crate) fn new(canvas: &'c mut Canvas, algorithm: ImageScalingAlgorithm) -> Self {
    Self {
      canvas,
      algorithm,
      clips: Vec::new(),
      layers: Vec::new(),
      shadow: None,
      error: None,
    }
  }

  /// Whether a solid tile paints a `size` rectangle under `transform` as its coverage would.
  fn tiles_whole_pixels(&self, size: Size<f32>, transform: Affine) -> bool {
    let transform = self.canvas.transform * transform;

    size.width.fract() == 0.0
      && size.height.fract() == 0.0
      && (!transform.only_translation()
        || (transform.x.fract() == 0.0 && transform.y.fract() == 0.0))
  }

  /// The canvas as a device for the box `context` paints.
  pub(crate) fn of(canvas: &'c mut Canvas, context: &BoxStyle) -> Self {
    Self::new(canvas, context.style.misc_inherited_data.image_rendering)
  }

  /// Surfaces the first error a draw hit.
  pub(crate) fn finish(self) -> Result<()> {
    self.error.map_or(Ok(()), Err)
  }

  /// Runs `paint` against `canvas` for the box `context` paints, surfacing the first error a
  /// draw hit.
  pub(crate) fn paint(
    canvas: &'c mut Canvas,
    context: &BoxStyle,
    paint: impl FnOnce(&mut Self),
  ) -> Result<()> {
    let mut device = Self::of(canvas, context);

    paint(&mut device);
    device.finish()
  }

  /// Rasterizes `shape` under `transform`, culled to the canvas.
  fn coverage(&self, shape: &FillShape, style: Style, transform: Affine) -> CoverageMask {
    let device = self.canvas.transform * transform;

    if let FillShape::Rect(size) = shape
      && style.stroke().is_none()
      && device.only_translation()
      && [size.width, size.height, device.x, device.y]
        .iter()
        .all(|value| value.fract() == 0.0)
    {
      let placement = SceneBounds::of_rect(*size, device)
        .and_then(|bounds| self.canvas.viewport().clamp_bounds(bounds))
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
  fn clipped(&self, coverage: MaskRegion, casts_shadow: bool) -> Option<MaskRegion> {
    self
      .clips
      .iter()
      .filter(|clip| clip.casts_shadow == casts_shadow)
      .try_fold(coverage, |mask, clip| {
        let coverage = clip_alpha(mask.coverage, &clip.coverage, clip.out)?;
        let extent = if clip.out {
          mask.extent
        } else {
          placement_overlap(mask.extent, clip.coverage.placement)?.placement
        };
        Some(MaskRegion { coverage, extent })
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
        self.canvas.transform * transform,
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
    if let Some(MaskRegion { coverage: mask, .. }) = self.clipped(coverage.into(), false) {
      self.canvas.paint_mask(
        &mask.alpha,
        mask.placement,
        crate::canvas::Paint::Solid(color.premultiplied()),
      );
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
    // Skia's blur mask filter maps its sigma through the CTM (`SkMatrix::mapRadius`). A `text-fit`
    // scale on the run comes from the painter, which scales the shadow it passes.
    let blur_radius = shadow.blur_radius * self.canvas.transform.uniform_scale();
    let device =
      self.canvas.transform * (Affine::translation(shadow.offset_x, shadow.offset_y) * transform);
    let coverage = cover(device, self.shadow_viewport(blur_radius));

    self.draw_blurred_coverage(coverage, blur_radius, shadow.color);
  }

  /// The canvas viewport grown by how far a shadow of `blur_radius` blurs.
  fn shadow_viewport(&self, blur_radius: f32) -> CanvasViewport {
    let reach = BlurType::Shadow.extent(blur_radius);

    self.canvas.viewport().inflate(reach, reach)
  }

  /// Paints `coverage` in `color`, blurred as a CSS shadow of `blur_radius` blurs.
  fn draw_blurred_coverage(
    &mut self,
    coverage: impl Into<MaskRegion>,
    blur_radius: f32,
    color: Color,
  ) {
    let Some(MaskRegion {
      coverage,
      extent: placement,
    }) = self.clipped(coverage.into(), true)
    else {
      return;
    };

    if coverage.alpha.is_empty() {
      return;
    }
    if blur_radius <= 0.0 {
      return self.draw_coverage(coverage, color);
    }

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
    let sigma = BlurType::Shadow.to_sigma(blur_radius);
    let blurred = MaskRegion {
      coverage,
      extent: padded,
    }
    .blurred(self.canvas, region, sigma);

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
      .and_then(|bounds| {
        SceneBounds::of_rect(bounds.size, self.canvas.transform * bounds.transform)
      })
      .and_then(|bounds| viewport.clamp_bounds(bounds))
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
    run: &TextFragment<'_>,
    fill: GlyphFill,
    frame: BoxFrame,
  ) -> Result<()> {
    let local = run.transform(frame.translation());
    let offset = frame.layout.content_box_offset();
    let (color, stroke_color) = match fill {
      GlyphFill::Mask => (Color::black(), Color::black()),
      GlyphFill::Text => (run.style.color, run.style.text_stroke_color),
    };
    // A span may set `-webkit-text-stroke` for itself, so it comes off the run.
    let stroke = (run.style.stroke_width, stroke_color);
    let placed = |glyph: &PositionedGlyph| Point {
      x: offset.x + glyph.x,
      y: offset.y + glyph.y,
    };

    // Approximate: one shadow per run, where Blink's `DropShadowPaintFilter` covers a fragment.
    if let Some(shadow) = self.shadow {
      // Skia's blur mask filter maps its sigma through the CTM (`SkMatrix::mapRadius`).
      let blur_radius = shadow.blur_radius * self.canvas.transform.uniform_scale();
      let glyphs = GlyphViewport::new(self.canvas.viewport(), BlurType::Shadow.extent(blur_radius));
      let viewport = glyphs.cull;
      let cast = self.canvas.transform * Affine::translation(shadow.offset_x, shadow.offset_y);
      let text_stroke = (stroke.0 > 0.0).then(|| Stroke {
        width: stroke.0,
        line_join: run.style.parent.misc_inherited_data.stroke_linejoin,
        ..Stroke::default()
      });
      let mut coverages = Vec::with_capacity(run.glyphs().len());

      for glyph in run.glyphs() {
        let at = placed(&glyph);
        let transform = cast * local * Affine::translation(at.x, at.y);

        match run.resolved_glyph(glyph.id).map(AsRef::as_ref) {
          Some(ResolvedGlyph::Outline(outline)) => {
            let signature = outline.cache_signature();

            for stroke in iter::once(None).chain(text_stroke.as_ref().map(Some)) {
              coverages.push(glyphs.glyph_mask(
                self.canvas.glyphs(),
                signature,
                outline.paths(),
                run.font_size,
                transform,
                stroke,
              ));
            }
          }
          Some(ResolvedGlyph::Bitmap(bitmap)) => {
            let coverage = bitmap_coverage(
              bitmap,
              run.font_data(),
              transform,
              viewport,
              self.canvas.glyphs(),
              &self.canvas.budget,
            )?;

            coverages.extend(coverage.map(CoverageMask::shared).map(MaskRegion::from));
          }
          None => {}
        }
      }

      // The cached masks are uncropped, so one wholly outside would only widen the union.
      coverages.retain(|mask| viewport.overlaps(mask.extent));

      if let Some(coverage) = union_alpha_masks(coverages) {
        self.draw_blurred_coverage(coverage, blur_radius, shadow.color);
      }

      return Ok(());
    }

    let transform = self.canvas.transform * local;
    let font = FontRef::from_index(run.font_data(), run.font_index)
      .map_err(|_| FontError::InvalidFontIndex)?;
    let palettes = font.color_palettes();
    let palette = palettes.get(0);

    for phase in run
      .style
      .parent
      .svg_inherited_data
      .paint_order
      .text_phases()
    {
      if phase == PaintPhase::Stroke && stroke.0 <= 0.0 {
        continue;
      }

      for glyph in run.glyphs() {
        if let Some(content) = run.resolved_glyph(glyph.id) {
          draw_glyph(
            phase,
            content,
            run.font_data(),
            self.canvas,
            &run.style,
            stroke,
            run.font_size,
            transform,
            placed(&glyph),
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
    let canvas_to_box = self.canvas.transform.invert()?;
    let coverage = self.coverage(shape, shape.rule().into(), transform);

    Some(VisibleFill {
      coverage: self.clipped(coverage.into(), false)?.coverage,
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
    self.canvas.paint_mask(
      &fill.coverage.alpha,
      fill.coverage.placement,
      crate::canvas::Paint::Image(
        source,
        SamplingOptions {
          logical_to_source: box_to_source * fill.canvas_to_box,
          algorithm,
        },
      ),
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
    self.canvas.transform
  }

  fn visible_area(&self, transform: Affine) -> Option<Rect<f32>> {
    let (viewport, transform) = match self.shadow {
      Some(shadow) => (
        self.shadow_viewport(shadow.blur_radius),
        Affine::translation(shadow.offset_x, shadow.offset_y) * transform,
      ),
      None => (self.canvas.viewport(), transform),
    };
    let bounds = viewport.bounds();

    local_clip(
      self.canvas.transform * transform,
      Rect {
        left: bounds.left as f32,
        top: bounds.top as f32,
        right: bounds.right as f32,
        bottom: bounds.bottom as f32,
      },
    )
  }

  fn fill_shape(&mut self, shape: &FillShape, color: Color, transform: Affine) {
    if let Some(shadow) = self.shadow {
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

    self.canvas.overlay_image(
      PaintSource::Color(color.premultiplied(), size.map(|v| v as u32)),
      border,
      self.canvas.transform * transform * Affine::translation(offset.x, offset.y),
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

/// The part of a fill the clips leave, with the canvas pixels it covers.
struct VisibleFill {
  coverage: CoverageMask,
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

    let Affine { x, y, .. } = canvas_to_source;
    let placement = self.coverage.placement;

    Placement::from_bounds(
      ((placement.left as f32 + x).floor() as i32 - 1).max(0),
      ((placement.top as f32 + y).floor() as i32 - 1).max(0),
      ((placement.right() as f32 + x).ceil() as i32 + 1).min(size.width as i32),
      ((placement.bottom() as f32 + y).ceil() as i32 + 1).min(size.height as i32),
    )
  }
}

mod glyph;
pub(crate) fn draw_image_node_content(
  image: &ImageData,
  context: &BoxStyle,
  canvas: &mut Canvas,
  layout: Layout,
) -> Result<()> {
  let Ok(image_source) = image.src.resolve(context) else {
    return Ok(());
  };

  draw_image(&image_source, context, canvas, layout)
}

#[cfg(test)]
mod tests;
