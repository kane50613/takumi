use std::{rc::Rc, slice, sync::Arc};

use crate::pixmap::{Mask, Pixmap};
use takumi_core::{
  geometry::{
    ComputedLayout as Layout, CoverageMask, PathCommand, Point, Rect, Size,
    transformed_rect_extents,
  },
  layout::background_image_geometry::BackgroundLayer,
  paint_property::{ClipKind, ClipNode},
  painter::{BackgroundClipArea, BoxBackground},
  resources::glyph_cache::GlyphCache,
  scene::SceneBounds,
};
use xxhash_rust::xxh3::Xxh3Default;

use crate::{
  BorderProperties, Canvas, Placement, RasterContext, Result, Style,
  background_drawing::{BackgroundTile, TileLayer, tile_layers},
  background_image_layers, checked_area, coverage, draw_border_box_layers,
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
    context: RasterContext<'_>,
    layout: Layout,
    canvas: &mut Canvas,
  ) -> Result<Option<Self>> {
    if context.transform.invert().is_none() {
      return Ok(Some(Self::Hidden));
    }

    let border = BorderProperties::from_context(context.render, layout.size, layout.border);
    let mask = BoxBackground::mask(context.render, layout, border, layout.location);

    if mask.layers.is_empty() {
      return Ok(None);
    }

    let viewport = canvas.viewport();
    let Some(placement) = SceneBounds::of_rect(
      mask.size,
      context.transform * Affine::translation(mask.offset.x, mask.offset.y),
    )
    .and_then(|bounds| viewport.clamp_bounds(bounds)) else {
      return Ok(Some(Self::Hidden));
    };
    let alpha = if mask.layers.iter().all(BackgroundLayer::is_plain_mask) {
      let layers = background_image_layers(&mask, visible_box(&mask, context, canvas), context)?;

      if layers.is_empty() {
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
  context: RasterContext<'_>,
  canvas: &mut Canvas,
) -> Result<Vec<u8>> {
  let offset = layout.location;
  let transform = context.transform * Affine::translation(mask.offset.x, mask.offset.y);
  let mut below = Vec::new();

  for layer in &mask.layers {
    let area = BackgroundClipArea::mask(layer.clip, layout, border, offset);
    let Some(shape) = area.shape(mask.size) else {
      continue;
    };
    let tiles = tile_layers(
      slice::from_ref(layer),
      mask.border_box(),
      visible_box(mask, context, canvas),
      context,
    )?;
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

        draw_frame_layers(vec![white], mask, transform, context, canvas)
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

  /// The region `clip` keeps with its shape placed under `transform`, over the pixels it covers
  /// alone, or `None` for an empty viewport.
  pub(crate) fn of_clip(
    clip: &ClipNode,
    transform: Affine,
    viewport: CanvasViewport,
  ) -> Option<Self> {
    let (ClipKind::Shape(shape) | ClipKind::ClipPath(shape)) = &clip.kind else {
      return None;
    };
    Pixmap::checked_size(viewport.size.width, viewport.size.height)?;

    let coverage = render_mask(
      &shape.to_commands(),
      Some(transform),
      Some(shape.rule().into()),
      Some(viewport),
    );

    // The mask is culled to the viewport, so its placement starts inside it.
    match Self::of_coverage(coverage) {
      Some(mask) => Some(mask),
      // A clip that covers no pixel masks out everything.
      None => Some(Self::covering(viewport, Mask::new(Size::new(1, 1))?)),
    }
  }
}

struct AlphaOverlap {
  placement: Placement,
  lhs_stride: usize,
  rhs_stride: usize,
  lhs_origin: usize,
  rhs_origin: usize,
}

impl AlphaOverlap {
  fn new(lhs: Placement, rhs: Placement) -> Option<Self> {
    let overlap = placement_overlap(lhs, rhs)?;
    let lhs_stride = lhs.width as usize;
    let rhs_stride = rhs.width as usize;
    Some(Self {
      lhs_origin: overlap.lhs_offset.y as usize * lhs_stride + overlap.lhs_offset.x as usize,
      rhs_origin: overlap.rhs_offset.y as usize * rhs_stride + overlap.rhs_offset.x as usize,
      lhs_stride,
      rhs_stride,
      placement: overlap.placement,
    })
  }
}

#[inline(never)]
#[optimize(speed)]
pub(crate) fn intersect_alpha_masks(
  lhs: &[u8],
  lhs_placement: Placement,
  rhs: &[u8],
  rhs_placement: Placement,
) -> Option<CoverageMask> {
  let overlap = AlphaOverlap::new(lhs_placement, rhs_placement)?;
  let width = overlap.placement.width as usize;
  let height = overlap.placement.height as usize;

  let mut mask = vec![0; width * height];
  for (row_index, mask_row) in mask.chunks_exact_mut(width).enumerate() {
    let lhs_row_start = overlap.lhs_origin + row_index * overlap.lhs_stride;
    let rhs_row_start = overlap.rhs_origin + row_index * overlap.rhs_stride;
    let lhs_row = &lhs[lhs_row_start..lhs_row_start + width];
    let rhs_row = &rhs[rhs_row_start..rhs_row_start + width];

    if lhs_row.iter().all(|&alpha| alpha == 0) || rhs_row.iter().all(|&alpha| alpha == 0) {
      continue;
    }

    for index in 0..width {
      mask_row[index] = mul_div_255(lhs_row[index], rhs_row[index]);
    }
  }

  Some(CoverageMask {
    alpha: mask,
    placement: overlap.placement,
  })
}

/// `masks` drawn over one another, in the placement they span together, or `None` when none
/// covers anything.
pub(crate) fn union_alpha_masks(masks: Vec<CoverageMask<Arc<Vec<u8>>>>) -> Option<CoverageMask> {
  let mut masks: Vec<_> = masks
    .into_iter()
    .filter(|mask| !mask.alpha.is_empty() && mask.placement.width > 0 && mask.placement.height > 0)
    .collect();
  let placement = masks.iter().map(|mask| mask.placement).reduce(|lhs, rhs| {
    Placement::from_bounds(
      lhs.left.min(rhs.left),
      lhs.top.min(rhs.top),
      lhs.right().max(rhs.right()),
      lhs.bottom().max(rhs.bottom()),
    )
    .unwrap_or(lhs)
  })?;

  if masks.len() == 1 {
    let mask = masks.swap_remove(0);

    return Some(CoverageMask {
      alpha: Arc::unwrap_or_clone(mask.alpha),
      placement: mask.placement,
    });
  }

  let mut union = vec![0u8; placement.width as usize * placement.height as usize];

  for mask in &masks {
    let Some(overlap) = AlphaOverlap::new(placement, mask.placement) else {
      continue;
    };
    let width = overlap.placement.width as usize;

    for row_index in 0..overlap.placement.height as usize {
      let union_start = overlap.lhs_origin + row_index * overlap.lhs_stride;
      let mask_start = overlap.rhs_origin + row_index * overlap.rhs_stride;

      for (covered, &alpha) in union[union_start..union_start + width]
        .iter_mut()
        .zip(&mask.alpha[mask_start..mask_start + width])
      {
        *covered =
          (u16::from(*covered) + u16::from(alpha) - u16::from(mul_div_255(*covered, alpha))) as u8;
      }
    }
  }

  Some(CoverageMask {
    alpha: union,
    placement,
  })
}

#[inline(never)]
#[optimize(speed)]
pub(crate) fn attenuate_alpha_by_mask(
  dst: &mut [u8],
  dst_placement: Placement,
  mask: &[u8],
  mask_placement: Placement,
) {
  let Some(overlap) = AlphaOverlap::new(dst_placement, mask_placement) else {
    return;
  };
  let width = overlap.placement.width as usize;

  for row_index in 0..overlap.placement.height as usize {
    let dst_row_start = overlap.lhs_origin + row_index * overlap.lhs_stride;
    let mask_row_start = overlap.rhs_origin + row_index * overlap.rhs_stride;
    let dst_row = &mut dst[dst_row_start..dst_row_start + width];
    let mask_row = &mask[mask_row_start..mask_row_start + width];

    if mask_row.iter().all(|&alpha| alpha == 0) {
      continue;
    }

    for (alpha, &mask_alpha) in dst_row.iter_mut().zip(mask_row) {
      *alpha = mul_div_255(*alpha, 255 - mask_alpha);
    }
  }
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

  let mut hasher = Xxh3Default::new();

  hasher.update(b"filled-shape");
  hasher.update(&PathCommand::digest(paths).to_le_bytes());
  for value in [a, b, c, d, x, y] {
    hasher.update(&value.to_bits().to_le_bytes());
  }
  for value in [cull.origin.x, cull.origin.y] {
    hasher.update(&value.to_le_bytes());
  }
  for value in [cull.size.width, cull.size.height] {
    hasher.update(&value.to_le_bytes());
  }
  glyphs.glyph_mask(hasher.digest(), render)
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
