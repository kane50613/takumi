use super::blit::PlacementOverlap;
use std::{rc::Rc, slice, sync::Arc};

use crate::pixmap::{Mask, Pixmap};
use takumi_core::{
  content_key::ContentHasher,
  geometry::{
    ComputedLayout as Layout, CoverageMask, PathCommand, Point, Rect, Size,
    transformed_rect_extents,
  },
  layout::background_image_geometry::BackgroundLayer,
  paint_property::ClipNode,
  painter::{BackgroundClipArea, BoxBackground, FillShape},
  resources::glyph_cache::GlyphCache,
  scene::SceneBounds,
};

use crate::{
  BorderProperties, BoxStyle, Canvas, Placement, Result, Style,
  background_drawing::{BackgroundTile, TileLayer, tile_layers},
  background_layers, checked_area, coverage, draw_border_box_layers,
  matrix::{local_clip, map_rect, resolution_scale},
  mul_div_255,
  node_paint::{draw_frame_layers, visible_box, within_shape},
  placement_overlap,
  style::{Affine, BlendMode, Color},
};

/// What a node's `mask-image` does to the box and its descendants.
pub(crate) enum NodeMask {
  Masked(PlacedMask),
  Hidden,
}

#[derive(Clone, Copy)]
pub(crate) struct CanvasViewport {
  pub(crate) origin: Point<i32>,
  pub(crate) size: Size<u32>,
}

impl From<Placement> for CanvasViewport {
  fn from(placement: Placement) -> Self {
    Self {
      origin: Point {
        x: placement.left,
        y: placement.top,
      },
      size: Size::new(placement.width, placement.height),
    }
  }
}

impl CanvasViewport {
  /// A viewport for coordinates already localized to a buffer's own origin.
  pub(crate) fn local(size: Size<u32>) -> Self {
    Self {
      origin: Point { x: 0, y: 0 },
      size,
    }
  }

  pub(crate) fn right(self) -> i32 {
    self.origin.x.saturating_add_unsigned(self.size.width)
  }

  pub(crate) fn bottom(self) -> i32 {
    self.origin.y.saturating_add_unsigned(self.size.height)
  }

  /// `placement`, which lies inside the viewport, in the viewport's own pixels.
  pub(crate) fn to_local(self, placement: Placement) -> Placement {
    Placement {
      left: placement.left - self.origin.x,
      top: placement.top - self.origin.y,
      ..placement
    }
  }

  pub(crate) fn placement(self) -> Placement {
    Placement {
      left: self.origin.x,
      top: self.origin.y,
      width: self.size.width,
      height: self.size.height,
    }
  }

  /// The pixels the viewport covers.
  pub(crate) fn bounds(self) -> SceneBounds {
    SceneBounds {
      left: self.origin.x,
      top: self.origin.y,
      right: self.right(),
      bottom: self.bottom(),
    }
  }

  /// A viewport over the pixels `bounds` covers, or `None` when they cover none.
  pub(crate) fn covering(bounds: SceneBounds) -> Option<Self> {
    (!bounds.is_empty()).then(|| Self {
      origin: Point {
        x: bounds.left,
        y: bounds.top,
      },
      size: Size {
        width: bounds.right.abs_diff(bounds.left),
        height: bounds.bottom.abs_diff(bounds.top),
      },
    })
  }

  pub(crate) fn intersects(self, bounds: SceneBounds) -> bool {
    !bounds.is_empty()
      && bounds.right > self.origin.x
      && bounds.bottom > self.origin.y
      && bounds.left < self.right()
      && bounds.top < self.bottom()
  }

  /// Whether any pixel of `placement` lies in the viewport.
  pub(crate) fn overlaps(self, placement: Placement) -> bool {
    self.intersects(SceneBounds {
      left: placement.left,
      top: placement.top,
      right: placement.right(),
      bottom: placement.bottom(),
    })
  }

  /// The part of `bounds` inside the viewport.
  pub(crate) fn clamp_bounds(self, bounds: SceneBounds) -> Option<Placement> {
    Placement::from_bounds(
      bounds.left.max(self.origin.x),
      bounds.top.max(self.origin.y),
      bounds.right.min(self.right()),
      bounds.bottom.min(self.bottom()),
    )
  }

  /// Grows the viewport for masks that move before landing, capped so `i32` math cannot wrap.
  pub(crate) fn inflate(self, margin_x: f32, margin_y: f32) -> Self {
    const MAX_MARGIN: f32 = (1 << 20) as f32;
    let margin_x = margin_x.ceil().clamp(0.0, MAX_MARGIN) as u32;
    let margin_y = margin_y.ceil().clamp(0.0, MAX_MARGIN) as u32;

    Self {
      origin: Point {
        x: (self.origin.x - margin_x as i32).max(0),
        y: (self.origin.y - margin_y as i32).max(0),
      },
      size: Size {
        width: self.size.width.saturating_add(margin_x * 2),
        height: self.size.height.saturating_add(margin_y * 2),
      },
    }
  }
}

impl NodeMask {
  /// The node's mask, `None` when it has no `mask-image`, hidden when its transform cannot invert
  /// or no layer paints.
  ///
  /// Blink's `BoxPainterBase::PaintMaskImages` paints the mask layers as it paints background
  /// layers, under the box's transform, into the effect `PaintPropertyTreeBuilder` composites over
  /// the content with `SkBlendMode::kDstIn`. The layer's alpha becomes a mask that scales the
  /// content as `kDstIn` does. A layer whose image fails to load or lands outside the box paints
  /// nothing, the transparent black CSS Masking gives such a layer. Approximate where
  /// `draw_border_box_layers` rasterizes a layer before the transform, for rounded corners, a
  /// clipped `dest`, or tiles that cannot blit, where Blink paints at device resolution.
  pub(crate) fn of(
    context: &BoxStyle,
    layout: Layout,
    canvas: &mut Canvas,
  ) -> Result<Option<Self>> {
    if canvas.transform.invert().is_none() {
      return Ok(Some(Self::Hidden));
    }

    let border = BorderProperties::from_context(context, layout.size, layout.border);
    let mask = BoxBackground::mask(context, layout, border, layout.location);

    if mask.layers.is_empty() {
      return Ok(None);
    }

    let viewport = canvas.viewport();
    let Some(placement) = SceneBounds::of_rect(
      mask.size,
      canvas.transform * Affine::translation(mask.offset.x, mask.offset.y),
    )
    .and_then(|bounds| viewport.clamp_bounds(bounds)) else {
      return Ok(Some(Self::Hidden));
    };
    let alpha = if mask.layers.iter().all(BackgroundLayer::is_plain_mask) {
      let mut layers = background_layers(
        &mask,
        visible_box(&mask, canvas),
        context,
        canvas.transform,
        false,
      )
      .peekable();

      if layers.peek().is_none() {
        return Ok(Some(Self::Hidden));
      }

      alpha_of(placement, canvas, |canvas| {
        draw_border_box_layers(&mask, layers, border, false, context, canvas)
      })?
    } else {
      composite_layers(&mask, layout, border, placement, context, canvas)?
    };

    Ok(Some(
      PlacedMask::of_coverage(CoverageMask { alpha, placement }).map_or(Self::Hidden, Self::Masked),
    ))
  }
}

/// The alpha of `mask`'s layers, each composited onto those under it by its `mask-composite`
/// inside its `mask-clip`, as Skia does a draw with an operator under a clip.
fn composite_layers(
  mask: &BoxBackground<'_>,
  layout: Layout,
  border: BorderProperties,
  placement: Placement,
  context: &BoxStyle,
  canvas: &mut Canvas,
) -> Result<Vec<u8>> {
  let offset = layout.location;
  let transform = canvas.transform * Affine::translation(mask.offset.x, mask.offset.y);
  let mut below = Vec::new();

  for layer in &mask.layers {
    let area = BackgroundClipArea::mask(layer.clip, layout, border, offset);
    let Some(shape) = area.shape(mask.size) else {
      continue;
    };
    let tiles = tile_layers(
      slice::from_ref(layer),
      mask.border_box(),
      visible_box(mask, canvas),
      context,
      canvas.transform,
    );
    let source = alpha_of(placement, canvas, |canvas| {
      let square = BorderProperties::default();

      draw_border_box_layers(mask, tiles, square, false, context, canvas)
    })?;
    let coverage = alpha_of(placement, canvas, |canvas| {
      within_shape(canvas, transform, shape, |canvas| {
        let white = TileLayer::whole(
          BackgroundTile::Color(Color::white().premultiplied(), mask.size.map(|v| v as u32)),
          mask.offset,
          BlendMode::Normal,
        );

        draw_frame_layers([Ok(white)].into_iter(), mask, transform, context, canvas)
      })
    })?;

    below.resize(source.len(), 0);
    for ((destination, &source), &coverage) in below.iter_mut().zip(&source).zip(&coverage) {
      let composited = layer.composite.alpha(source, *destination);

      *destination = mul_div_255(composited, coverage) + mul_div_255(*destination, 255 - coverage);
    }
  }

  Ok(below)
}

/// The alpha `draw` leaves on a transparent layer at `placement`.
fn alpha_of(
  placement: Placement,
  canvas: &mut Canvas,
  draw: impl FnOnce(&mut Canvas) -> Result<()>,
) -> Result<Vec<u8>> {
  let layer = canvas.begin_effect_subcanvas(placement)?;
  let drawn = draw(canvas);
  let alpha = alpha_mask(canvas.take_subcanvas(layer).data());

  drawn?;
  Ok(alpha)
}

/// A mask over part of the canvas: `mask`'s pixels from `origin`, in the coordinates of the
/// viewport origin. Everything outside it is masked out.
pub(crate) struct PlacedMask {
  pub(crate) mask: Mask,
  pub(crate) origin: Point<i32>,
}

impl PlacedMask {
  /// `mask` over the whole of `viewport`.
  pub(crate) fn covering(viewport: CanvasViewport, mask: Mask) -> Self {
    Self {
      mask,
      origin: viewport.origin,
    }
  }

  /// `coverage` as a mask over its placement, or `None` when it covers no pixel.
  fn of_coverage(coverage: CoverageMask) -> Option<Self> {
    let CoverageMask { alpha, placement } = coverage;
    let size = Pixmap::checked_size(placement.width, placement.height)?;

    Some(Self {
      mask: Mask::from_vec(alpha, size)?,
      origin: Point {
        x: placement.left,
        y: placement.top,
      },
    })
  }

  /// Axis-aligned clip rectangle in device coordinates, over the pixels it covers alone.
  #[cfg(feature = "pages")]
  pub(crate) fn of_rect(rect: Rect<f32>, viewport: CanvasViewport) -> Option<Self> {
    Pixmap::checked_size(viewport.size.width, viewport.size.height)?;

    let coverage = viewport
      .clamp_bounds(SceneBounds::enclosing(
        rect.left,
        rect.top,
        rect.right,
        rect.bottom,
      ))
      .and_then(|placement| coverage::Shape::Rect(rect).mask(placement));

    match coverage.and_then(Self::of_coverage) {
      Some(mask) => Some(mask),
      None => Some(Self::covering(viewport, Mask::new(Size::new(1, 1))?)),
    }
  }

  /// The region `clip` keeps with its shape placed under `transform`, over the pixels it covers
  /// alone, or `None` for an empty viewport.
  pub(crate) fn of_clip(
    clip: &ClipNode,
    transform: Affine,
    viewport: CanvasViewport,
  ) -> Option<Self> {
    let shape = clip.kind.shape()?;

    Pixmap::checked_size(viewport.size.width, viewport.size.height)?;

    let rect = match shape {
      FillShape::Rect(size) => Rect::from_xywh(0.0, 0.0, size.width, size.height),
      FillShape::RoundedRect {
        border,
        size,
        offset,
      } if border.is_zero() => Rect::from_xywh(offset.x, offset.y, size.width, size.height),
      _ => None,
    };
    let coverage = if let Some(rect) = rect.and_then(|rect| map_rect(transform, rect))
      && [rect.left, rect.top, rect.right, rect.bottom]
        .iter()
        .all(|edge| edge.fract() == 0.0)
    {
      viewport
        .clamp_bounds(SceneBounds::enclosing(
          rect.left,
          rect.top,
          rect.right,
          rect.bottom,
        ))
        .and_then(|placement| coverage::Shape::Rect(rect).mask(placement))
    } else {
      let coverage = render_mask(
        &shape.to_commands(),
        Some(transform),
        Some(shape.rule().into()),
        Some(viewport),
      );
      Self::crop_coverage(coverage, viewport)
    };

    match coverage.and_then(Self::of_coverage) {
      Some(mask) => Some(mask),
      // A clip that covers no pixel masks out everything.
      None => Some(Self::covering(viewport, Mask::new(Size::new(1, 1))?)),
    }
  }

  fn crop_coverage(coverage: CoverageMask, viewport: CanvasViewport) -> Option<CoverageMask> {
    let full = CanvasViewport::from(coverage.placement);
    let placement = viewport.clamp_bounds(full.bounds())?;
    if coverage.placement == placement {
      return Some(coverage);
    }

    let window = full.to_local(placement);
    let alpha = coverage
      .alpha
      .chunks_exact(full.size.width as usize)
      .skip(window.top as usize)
      .take(window.height as usize)
      .flat_map(|row| &row[window.left as usize..][..window.width as usize])
      .copied()
      .collect();

    Some(CoverageMask { alpha, placement })
  }
}

/// Blends only rows shared by the two masks, retaining the destination's stride.
#[optimize(speed)]
fn blend_mask(
  dst: &mut CoverageMask,
  alpha: &[u8],
  source: Placement,
  blend: impl Fn(u8, u8) -> u8,
) -> Option<PlacementOverlap> {
  let overlap = placement_overlap(dst.placement, source)?;
  let width = overlap.placement.width as usize;
  let (a, b) = (overlap.lhs_offset, overlap.rhs_offset);
  let rows = dst
    .alpha
    .chunks_exact_mut(dst.placement.width as usize)
    .skip(a.y as usize);
  let mask = alpha.chunks_exact(source.width as usize).skip(b.y as usize);
  for (row, mask) in rows.zip(mask).take(overlap.placement.height as usize) {
    let row = &mut row[a.x as usize..][..width];
    let mask = &mask[b.x as usize..][..width];
    for (pixel, &coverage) in row.iter_mut().zip(mask) {
      *pixel = blend(*pixel, coverage);
    }
  }
  Some(overlap)
}

pub(crate) fn clip_alpha(
  mut dst: CoverageMask,
  clip: &CoverageMask,
  out: bool,
) -> Option<CoverageMask> {
  if out {
    blend_mask(&mut dst, &clip.alpha, clip.placement, |a, b| {
      mul_div_255(a, 255 - b)
    });
    return Some(dst);
  }
  let overlap = blend_mask(&mut dst, &clip.alpha, clip.placement, mul_div_255)?;
  let area = overlap.placement;
  if area != dst.placement {
    let stride = dst.placement.width as usize;
    let width = area.width as usize;
    let start = overlap.lhs_offset.y as usize * stride + overlap.lhs_offset.x as usize;
    // Each packed row ends before the following source row begins.
    for y in 0..area.height as usize {
      let from = start + y * stride;
      dst.alpha.copy_within(from..from + width, y * width);
    }
    dst.alpha.truncate(width * area.height as usize);
    dst.placement = area;
  }
  Some(dst)
}

/// Stored coverage and the full bounds that anchor blur downsampling.
#[derive(Default)]
pub(crate) struct MaskRegion<T = Vec<u8>> {
  pub(crate) coverage: CoverageMask<T>,
  pub(crate) extent: Placement,
}

impl<T> From<CoverageMask<T>> for MaskRegion<T> {
  fn from(coverage: CoverageMask<T>) -> Self {
    Self {
      extent: coverage.placement,
      coverage,
    }
  }
}

/// `masks` drawn over one another, in the placement they span together, or `None` when none
/// covers anything.
pub(crate) fn union_alpha_masks(masks: Vec<MaskRegion<Arc<Vec<u8>>>>) -> Option<MaskRegion> {
  let mut masks = masks;
  masks.retain(|mask| !mask.coverage.alpha.is_empty());
  let union_bounds = |lhs: Placement, rhs: Placement| {
    Placement::from_bounds(
      lhs.left.min(rhs.left),
      lhs.top.min(rhs.top),
      lhs.right().max(rhs.right()),
      lhs.bottom().max(rhs.bottom()),
    )
    .unwrap_or(lhs)
  };
  let placement = masks
    .iter()
    .map(|mask| mask.coverage.placement)
    .reduce(union_bounds)?;
  let extent = masks.iter().map(|mask| mask.extent).reduce(union_bounds)?;

  if masks.len() == 1 {
    let mask = masks.swap_remove(0);

    return Some(MaskRegion {
      coverage: CoverageMask {
        alpha: Arc::unwrap_or_clone(mask.coverage.alpha),
        placement,
      },
      extent,
    });
  }

  let mut union = CoverageMask {
    alpha: vec![0; placement.width as usize * placement.height as usize],
    placement,
  };
  for MaskRegion { coverage: mask, .. } in masks {
    blend_mask(&mut union, &mask.alpha, mask.placement, |a, b| {
      a + mul_div_255(255 - a, b)
    });
  }
  Some(MaskRegion {
    coverage: union,
    extent,
  })
}

fn transformed_placement(size: Size<f32>, transform: Affine) -> Option<Placement> {
  let (left, top, right, bottom) = transformed_rect_extents(Point::ZERO, size, transform)?;
  Placement::from_bounds(
    left.floor() as i32,
    top.floor() as i32,
    right.ceil() as i32,
    bottom.ceil() as i32,
  )
}

/// The alpha channel of RGBA `pixels`, as an 8-bit mask.
pub(crate) fn alpha_mask(pixels: &[u8]) -> Vec<u8> {
  pixels
    .as_chunks::<4>()
    .0
    .iter()
    .map(|pixel| pixel[3])
    .collect()
}

/// `cull` rejects a mask outside it and cuts an oversized one to it with a halo, as Blink's
/// `ClipPathClipper::PaintClipPath` clips by the cull rect.
pub(crate) fn render_mask(
  paths: &[PathCommand],
  transform: Option<Affine>,
  style: Option<Style>,
  cull: Option<CanvasViewport>,
) -> CoverageMask {
  rasterize_mask(paths, transform, style.unwrap_or_default(), cull, true).unwrap_or_default()
}

/// [`render_mask`] without anti-aliasing, as a Skia clip that Blink opens with `antialias: false`
/// fills its path through `SkScan::FillPath`.
pub(crate) fn render_aliased_mask(
  paths: &[PathCommand],
  transform: Affine,
  style: Style,
  cull: CanvasViewport,
) -> CoverageMask {
  rasterize_mask(paths, Some(transform), style, Some(cull), false).unwrap_or_default()
}

/// The coverage of a `size` rect at `transform`, or `None` for the caller to fill as a path when
/// `transform` does not keep it a rect or its edges leave Skia's fixed-point range. Blink paints
/// such rects through `SkCanvas::drawRect`, which fills them with `SkScan::AntiFillRect`.
pub(crate) fn render_rect_mask(
  size: Size<f32>,
  transform: Affine,
  cull: Option<CanvasViewport>,
) -> Option<CoverageMask> {
  let Rect {
    left,
    top,
    right,
    bottom,
  } = map_rect(
    transform,
    Rect {
      left: 0.0,
      right: size.width,
      top: 0.0,
      bottom: size.height,
    },
  )?;

  // `SkDraw::drawRect` fills a rect past `SkRectPriv::FitsInFixed` as a path.
  if [left, top, right, bottom]
    .iter()
    .any(|value| value.abs() > 32767.0)
  {
    return None;
  }

  let placement = cull_bounds(
    [
      left.floor() as i32,
      top.floor() as i32,
      right.ceil() as i32,
      bottom.ceil() as i32,
    ],
    cull,
  )
  .unwrap_or_default();
  if Pixmap::checked_size(placement.width, placement.height).is_none() {
    return Some(CoverageMask {
      alpha: Vec::new(),
      placement,
    });
  };

  checked_area(placement.width, placement.height, 1)?;

  coverage::Shape::Rect(Rect {
    left,
    top,
    right,
    bottom,
  })
  .mask(placement)
}

/// Whether a fill of `size` at `transform` fits the glyph cache: its rasterized bounds, a byte a
/// pixel, within [`GlyphCache::max_entry_bytes`].
fn fits_glyph_cache(glyphs: &GlyphCache, size: Size<f32>, transform: Affine) -> bool {
  transformed_placement(size, transform).is_some_and(|placement| {
    u64::from(placement.width) * u64::from(placement.height) <= glyphs.max_entry_bytes()
  })
}

/// [`render_mask`] of `paths`, cached when it [fits](fits_glyph_cache).
pub(crate) fn render_cached_mask(
  glyphs: &GlyphCache,
  paths: &[PathCommand],
  size: Size<f32>,
  transform: Affine,
  cull: CanvasViewport,
) -> CoverageMask<Arc<Vec<u8>>> {
  let render = || render_mask(paths, Some(transform), None, Some(cull));

  if !fits_glyph_cache(glyphs, size, transform) {
    return render().shared();
  }

  let Affine { a, b, c, d, x, y } = transform;

  let mut hasher = ContentHasher::new();

  hasher.update(b"filled-shape");
  hasher.update(&PathCommand::digest(paths).to_bytes());
  for value in [a, b, c, d, x, y] {
    hasher.update(&value.to_bits().to_le_bytes());
  }
  for value in [cull.origin.x, cull.origin.y] {
    hasher.update(&value.to_le_bytes());
  }
  for value in [cull.size.width, cull.size.height] {
    hasher.update(&value.to_le_bytes());
  }
  glyphs.glyph_mask(hasher.key(), render)
}

/// `[left, top, right, bottom]` cut to `cull` once they cover too many pixels to rasterize whole,
/// or `None` when they lie wholly outside it.
pub(crate) fn cull_bounds(
  [mut left, mut top, mut right, mut bottom]: [i32; 4],
  cull: Option<CanvasViewport>,
) -> Option<Placement> {
  // Cutting the mask to the cull rect shifts anti-aliasing, so only an oversized mask is cut.
  const CULL_THRESHOLD_PIXELS: u64 = 1 << 24;
  // The halo keeps the clip edge off the visible pixels.
  const CULL_HALO: i32 = 8;

  let full_pixels = (right.saturating_sub(left).max(0) as u64)
    .saturating_mul(bottom.saturating_sub(top).max(0) as u64);

  if let Some(cull) = cull {
    if right <= cull.origin.x
      || bottom <= cull.origin.y
      || left >= cull.right()
      || top >= cull.bottom()
    {
      return None;
    }

    if full_pixels > CULL_THRESHOLD_PIXELS {
      left = left.max((cull.origin.x).saturating_sub(CULL_HALO));
      top = top.max((cull.origin.y).saturating_sub(CULL_HALO));
      right = right.min(cull.right().saturating_add(CULL_HALO));
      bottom = bottom.min(cull.bottom().saturating_add(CULL_HALO));
    }
  }

  Placement::from_bounds(left, top, right, bottom)
}

fn rasterize_mask(
  paths: &[PathCommand],
  transform: Option<Affine>,
  style: Style,
  cull: Option<CanvasViewport>,
  anti_alias: bool,
) -> Option<CoverageMask> {
  let mut path = PathCommand::build_path(paths)?;

  if let Some(stroke) = style.stroke() {
    let visible = cull.and_then(|cull| {
      let clip = Rect::from_ltrb(
        cull.origin.x as f32,
        cull.origin.y as f32,
        cull.right() as f32,
        cull.bottom() as f32,
      )?;

      local_clip(transform.unwrap_or(Affine::IDENTITY), clip)
    });

    path = path.stroke(stroke, transform.map_or(1.0, resolution_scale), visible)?;
  }

  if let Some(transform) = transform {
    path = path.transform(transform)?;
  }

  let bounds = path.compute_tight_bounds()?;

  let placement = cull_bounds(
    [
      bounds.left.floor() as i32,
      bounds.top.floor() as i32,
      bounds.right.ceil() as i32,
      bounds.bottom.ceil() as i32,
    ],
    cull,
  )?;
  Pixmap::checked_size(placement.width, placement.height)?;
  checked_area(placement.width, placement.height, 1)?;
  coverage::Shape::Path(path, style.fill_rule(), anti_alias).mask(placement)
}

#[derive(Clone)]
pub(crate) struct MaskStackEntry {
  pub(crate) mask: Rc<Mask>,
  pub(crate) origin: Point<i32>,
}

#[derive(Clone, Copy)]
pub(crate) struct MaskView<'a> {
  pub(crate) mask: &'a Mask,
  pub(crate) origin: Point<i32>,
  pub(crate) canvas_origin: Point<i32>,
}

impl<'a> MaskView<'a> {
  pub(crate) fn local(mask: &'a Mask) -> Self {
    Self {
      mask,
      origin: Point::default(),
      canvas_origin: Point::default(),
    }
  }

  /// Offset and mask bytes inside a horizontal canvas span. Outside it the clip is clear.
  pub(crate) fn covered(&self, y: i32, x: i32, len: usize) -> (usize, &'a [u8]) {
    let y = y + self.canvas_origin.y - self.origin.y;
    let x = x + self.canvas_origin.x - self.origin.x;
    let width = self.mask.width() as i32;
    let start = x.max(0);
    let end = (x + len as i32).min(width);
    if y < 0 || y >= self.mask.height() as i32 || start >= end {
      return (0, &[]);
    }
    let row = y as usize * width as usize;
    (
      (start - x) as usize,
      &self.mask.data()[row + start as usize..row + end as usize],
    )
  }
}

#[cfg(test)]
mod tests;
