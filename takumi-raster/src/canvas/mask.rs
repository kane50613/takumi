use std::sync::Arc;

use crate::pixmap::{Mask, Pixmap};
use takumi_core::{
  geometry::{
    ComputedLayout as Layout, CoverageMask, PathCommand, Point, Rect, Size,
    transformed_rect_extents,
  },
  paint_property::{ClipKind, ClipNode},
  painter::{BoxBackground, FillShape},
  resources::glyph_cache::GlyphCache,
  scene::SceneBounds,
};
use xxhash_rust::xxh3::xxh3_64;

use super::MASK_RUN;
use crate::{
  BorderProperties, Canvas, Placement, RenderContext, Result, Style, background_image_layers,
  checked_area, coverage, draw_border_box_layers,
  matrix::{map_rect, resolution_scale},
  placement_overlap, simd,
  style::{Affine, FillRule},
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

impl CanvasViewport {
  /// A viewport for coordinates already localized to a buffer's own origin.
  pub(crate) fn local(size: Size<u32>) -> Self {
    Self {
      origin: Point { x: 0, y: 0 },
      size,
    }
  }

  pub(crate) fn right(self) -> i32 {
    self.origin.x + self.size.width as i32
  }

  pub(crate) fn bottom(self) -> i32 {
    self.origin.y + self.size.height as i32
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

  /// The part of `bounds`, grown by `padding` on every side, inside the viewport.
  pub(crate) fn clamp_bounds(self, bounds: SceneBounds, padding: i32) -> Option<Placement> {
    Placement::from_bounds(
      (bounds.left - padding).max(self.origin.x),
      (bounds.top - padding).max(self.origin.y),
      (bounds.right + padding).min(self.right()),
      (bounds.bottom + padding).min(self.bottom()),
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
    context: &RenderContext,
    layout: Layout,
    canvas: &mut Canvas,
  ) -> Result<Option<Self>> {
    if context.transform.invert().is_none() {
      return Ok(Some(Self::Hidden));
    }

    let border = BorderProperties::from_context(context, layout.size, layout.border);
    let mask = BoxBackground::mask(context, layout, border, context.box_paint_offset(layout));
    let layers = background_image_layers(&mask, mask.border_box(), context)?;

    if layers.is_empty() {
      return Ok((!mask.layers.is_empty()).then_some(Self::Hidden));
    }

    let viewport = canvas.viewport();
    let Some(placement) = SceneBounds::of_rect(
      mask.size,
      context.transform * Affine::translation(mask.offset.x, mask.offset.y),
    )
    .and_then(|bounds| viewport.clamp_bounds(bounds, 1)) else {
      return Ok(Some(Self::Hidden));
    };
    let layer = canvas.begin_effect_subcanvas(placement)?;
    let painted = draw_border_box_layers(&mask, layers, border, false, context, canvas);
    let subcanvas = canvas.take_subcanvas(layer);
    let alpha = alpha_mask(subcanvas.data());
    canvas.recycle_offscreen(subcanvas);

    painted?;

    Ok(Some(
      PlacedMask::of_coverage(CoverageMask { alpha, placement }).map_or(Self::Hidden, Self::Masked),
    ))
  }
}

/// A mask over part of the canvas: `mask`'s pixels from `origin`, in the coordinates of the
/// viewport origin. Everything outside it is masked out.
pub(crate) struct PlacedMask {
  pub(crate) data: Arc<Vec<u8>>,
  pub(crate) size: Size<u32>,
  pub(crate) origin: Point<i32>,
  /// World-space rectangle guaranteed to have alpha 255 everywhere inside this mask.
  pub(crate) opaque_rect: Option<Placement>,
}

impl PlacedMask {
  /// `mask` over the whole of `viewport`.
  pub(crate) fn covering(viewport: CanvasViewport, mask: Mask) -> Self {
    let size = Size::new(mask.width(), mask.height());
    Self {
      data: Arc::new(mask.take()),
      size,
      origin: viewport.origin,
      opaque_rect: None,
    }
  }

  /// `coverage` as a mask over its placement, or `None` when it covers no pixel.
  fn of_coverage(coverage: CoverageMask) -> Option<Self> {
    let CoverageMask { alpha, placement } = coverage;
    let size = Pixmap::checked_size(placement.width, placement.height)
      .filter(|size| alpha.len() == size.width as usize * size.height as usize)?;

    Some(Self {
      data: Arc::new(alpha),
      size,
      origin: Point {
        x: placement.left,
        y: placement.top,
      },
      opaque_rect: None,
    })
  }

  /// The region `clip` keeps, over the pixels it covers alone, or `None` for an empty viewport.
  pub(crate) fn of_clip(
    clip: &ClipNode,
    viewport: CanvasViewport,
    glyphs: &GlyphCache,
    mask_l1: &mut super::MaskL1,
  ) -> Option<Self> {
    let (ClipKind::Shape(shape) | ClipKind::ClipPath(shape)) = &clip.kind else {
      return None;
    };
    Pixmap::checked_size(viewport.size.width, viewport.size.height)?;

    let opaque_rect = shape_opaque_rect(shape, clip.transform);
    let CoverageMask {
      alpha: mask,
      placement,
    } = if let FillShape::Rect(size) = shape
      && let Some(rect_mask) = render_rect_mask(*size, clip.transform, Some(viewport))
    {
      rect_mask.shared()
    } else if let FillShape::RoundedRect {
      border,
      size,
      offset,
    } = shape
      && border.is_zero()
      && let Some(rect_mask) = render_rect_mask(
        *size,
        clip.transform * Affine::translation(offset.x, offset.y),
        Some(viewport),
      )
    {
      rect_mask.shared()
    } else if let FillShape::RoundedRect { size, offset, .. } = shape
      && *offset == Point::ZERO
    {
      let commands = shape.to_commands();
      render_cached_mask_l1(
        glyphs,
        mask_l1,
        &commands,
        *size,
        clip.transform,
        shape.rule(),
        viewport,
      )
    } else {
      render_mask(
        &shape.to_commands(),
        Some(clip.transform),
        Some(shape.rule().into()),
        Some(viewport),
      )
      .shared()
    };

    // The mask is culled to the viewport, so its placement starts inside it.
    let covered = Pixmap::checked_size(placement.width, placement.height)
      .filter(|size| mask.len() == size.width as usize * size.height as usize);

    Some(match covered {
      Some(size) => {
        let mask_placement = Placement {
          left: placement.left,
          top: placement.top,
          width: size.width,
          height: size.height,
        };
        Self {
          data: mask,
          size,
          origin: Point {
            x: placement.left,
            y: placement.top,
          },
          opaque_rect: opaque_rect
            .and_then(|rect| placement_overlap(rect, mask_placement).map(|o| o.placement)),
        }
      }
      // A clip that covers no pixel masks out everything.
      None => Self::covering(viewport, Mask::new(Size::new(1, 1))?),
    })
  }
}

/// A conservative world-space rectangle strictly covered with alpha 255 by `shape` at `transform`.
fn shape_opaque_rect(shape: &FillShape, transform: Affine) -> Option<Placement> {
  if !transform.only_translation() || transform.x.fract() != 0.0 || transform.y.fract() != 0.0 {
    return None;
  }
  match shape {
    FillShape::Rect(size) if size.width.fract() == 0.0 && size.height.fract() == 0.0 => {
      Placement::from_bounds(
        transform.x as i32,
        transform.y as i32,
        transform.x as i32 + size.width as i32,
        transform.y as i32 + size.height as i32,
      )
    }
    FillShape::RoundedRect {
      border,
      size,
      offset,
    } if size.width.fract() == 0.0
      && size.height.fract() == 0.0
      && offset.x.fract() == 0.0
      && offset.y.fract() == 0.0 =>
    {
      let left = (transform.x + offset.x) as i32;
      let top = (transform.y + offset.y) as i32;
      let right = left + size.width as i32;
      let bottom = top + size.height as i32;
      if border.is_zero() {
        return Placement::from_bounds(left, top, right, bottom);
      }
      let max_rx = border.radius.0.iter().map(|r| r.x).fold(0.0f32, f32::max);
      let max_ry = border.radius.0.iter().map(|r| r.y).fold(0.0f32, f32::max);
      let inset_x = max_rx.ceil() as i32 + 1;
      let inset_y = max_ry.ceil() as i32 + 1;
      Placement::from_bounds(
        left + inset_x,
        top + inset_y,
        right - inset_x,
        bottom - inset_y,
      )
    }
    _ => None,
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

    simd::intersect_bytes_into(mask_row, lhs_row, rhs_row);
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

      simd::union_bytes(
        &mut union[union_start..union_start + width],
        &mask.alpha[mask_start..mask_start + width],
      );
    }
  }

  Some(CoverageMask {
    alpha: union,
    placement,
  })
}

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

    simd::attenuate_bytes(dst_row, mask_row);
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
  let mut out = vec![0u8; pixels.len() / 4];
  simd::extract_alpha_channel(pixels, &mut out);
  out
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
  let Some(mask_size) = Pixmap::checked_size(placement.width, placement.height) else {
    return Some(CoverageMask {
      alpha: Vec::new(),
      placement,
    });
  };

  checked_area(placement.width, placement.height, 1)?;

  let origin = Point::new(placement.left as f32, placement.top as f32);
  let mask = coverage::fill_rect(
    [
      left - origin.x,
      top - origin.y,
      right - origin.x,
      bottom - origin.y,
    ],
    mask_size,
  )?;

  Some(CoverageMask {
    alpha: mask,
    placement,
  })
}

/// Whether a fill of `size` at `transform` fits the glyph cache: its rasterized bounds, a byte a
/// pixel, within [`GlyphCache::max_entry_bytes`].
fn fits_glyph_cache(glyphs: &GlyphCache, size: Size<f32>, transform: Affine) -> bool {
  if !glyphs.keeps() {
    return false;
  }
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
  render_cached_mask_with_rule(glyphs, paths, size, transform, FillRule::NonZero, cull)
}

fn shape_mask_key(paths: &[PathCommand], transform: Affine, fill_rule: FillRule) -> u64 {
  let mut key_bytes = [0u8; 34];
  key_bytes[0] = b'F';
  key_bytes[1] = fill_rule as u8;
  key_bytes[2..10].copy_from_slice(&PathCommand::digest(paths).to_le_bytes());
  key_bytes[10..14].copy_from_slice(&transform.a.to_bits().to_le_bytes());
  key_bytes[14..18].copy_from_slice(&transform.b.to_bits().to_le_bytes());
  key_bytes[18..22].copy_from_slice(&transform.c.to_bits().to_le_bytes());
  key_bytes[22..26].copy_from_slice(&transform.d.to_bits().to_le_bytes());
  key_bytes[26..30].copy_from_slice(&transform.x.to_bits().to_le_bytes());
  key_bytes[30..34].copy_from_slice(&transform.y.to_bits().to_le_bytes());
  xxh3_64(&key_bytes)
}

/// [`render_cached_mask`] backed by the render-local [`MaskL1`] as well as the shared
/// [`GlyphCache`], so large shape masks (`> 256 KiB`, e.g. rounded card clips and backgrounds)
/// are rasterized once per render instead of once for the background and again for the clip.
pub(crate) fn render_cached_mask_l1(
  glyphs: &GlyphCache,
  mask_l1: &mut super::MaskL1,
  paths: &[PathCommand],
  size: Size<f32>,
  transform: Affine,
  fill_rule: FillRule,
  cull: CanvasViewport,
) -> CoverageMask<Arc<Vec<u8>>> {
  if let Some(placement) = transformed_placement(size, transform)
    && !cull.overlaps(placement)
  {
    return CoverageMask::default().shared();
  }

  let fits_shared = fits_glyph_cache(glyphs, size, transform);
  let key = shape_mask_key(paths, transform, fill_rule);

  if let Some(cached) = mask_l1.get(glyphs, key, fits_shared) {
    return cached;
  }

  let fresh = if fits_shared {
    glyphs.glyph_mask(key, || {
      render_mask(paths, Some(transform), Some(fill_rule.into()), None)
    })
  } else {
    render_mask(paths, Some(transform), Some(fill_rule.into()), Some(cull)).shared()
  };

  if !fresh.alpha.is_empty() {
    mask_l1.insert(glyphs, key, fresh.clone());
  }
  fresh
}

/// [`render_cached_mask`] with an explicit fill rule, keying on the transform.
fn render_cached_mask_with_rule(
  glyphs: &GlyphCache,
  paths: &[PathCommand],
  size: Size<f32>,
  transform: Affine,
  fill_rule: FillRule,
  cull: CanvasViewport,
) -> CoverageMask<Arc<Vec<u8>>> {
  if !fits_glyph_cache(glyphs, size, transform) {
    return render_mask(paths, Some(transform), Some(fill_rule.into()), Some(cull)).shared();
  }

  if let Some(placement) = transformed_placement(size, transform)
    && !cull.overlaps(placement)
  {
    return CoverageMask::default().shared();
  }

  let key = shape_mask_key(paths, transform, fill_rule);
  glyphs.glyph_mask(key, || {
    render_mask(paths, Some(transform), Some(fill_rule.into()), None)
  })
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
    path = path.stroke(stroke, transform.map_or(1.0, resolution_scale))?;
  }

  if let Some(transform) = transform {
    path = path.transform(transform)?;
  }

  let bounds = path.compute_tight_bounds()?;
  let Placement {
    left,
    top,
    width,
    height,
  } = cull_bounds(
    [
      bounds.left.floor() as i32,
      bounds.top.floor() as i32,
      bounds.right.ceil() as i32,
      bounds.bottom.ceil() as i32,
    ],
    cull,
  )?;
  let size = Pixmap::checked_size(width, height)?;

  checked_area(width, height, 1)?;

  let local_path = path.transform(Affine::translation(-(left as f32), -(top as f32)))?;

  let fill = if anti_alias {
    coverage::fill_path
  } else {
    coverage::fill_path_aliased
  };

  Some(CoverageMask {
    alpha: fill(&local_path, style.fill_rule(), size),
    placement: Placement {
      left,
      top,
      width,
      height,
    },
  })
}

#[derive(Clone)]
pub(crate) struct MaskStackEntry {
  pub(crate) data: Arc<Vec<u8>>,
  pub(crate) size: Size<u32>,
  pub(crate) origin: Point<i32>,
  pub(crate) opaque_rect: Option<Placement>,
}

#[derive(Clone, Copy)]
pub(crate) struct MaskView<'a> {
  pub(crate) data: &'a [u8],
  pub(crate) size: Size<u32>,
  pub(crate) origin: Point<i32>,
  pub(crate) canvas_origin: Point<i32>,
}

impl<'a> MaskView<'a> {
  #[inline]
  pub(crate) fn row(&self, canvas_y: i32, canvas_x_start: i32) -> MaskRow<'a> {
    let local_y = canvas_y + self.canvas_origin.y - self.origin.y;
    let mask_width = self.size.width as i32;
    let mask_height = self.size.height as i32;
    if local_y < 0 || local_y >= mask_height {
      return MaskRow::EMPTY;
    }
    let local_x_start = canvas_x_start + self.canvas_origin.x - self.origin.x;
    let row_offset = local_y as usize * self.size.width as usize;
    MaskRow {
      data: self.data,
      row_offset,
      local_x_start,
      mask_width,
    }
  }
}

#[derive(Clone, Copy)]
pub(crate) struct MaskRow<'a> {
  data: &'a [u8],
  row_offset: usize,
  local_x_start: i32,
  mask_width: i32,
}

impl<'a> MaskRow<'a> {
  const EMPTY: Self = Self {
    data: &[],
    row_offset: 0,
    local_x_start: 0,
    mask_width: 0,
  };

  #[inline]
  pub(crate) fn alpha_at_offset(&self, offset: usize) -> u8 {
    let local_x = self.local_x_start + offset as i32;
    if local_x < 0 || local_x >= self.mask_width {
      return 0;
    }
    self.data[self.row_offset + local_x as usize]
  }

  #[inline]
  pub(crate) fn is_empty(&self) -> bool {
    self.data.is_empty()
  }

  /// Writes the alphas at offsets `start..start + out.len()` into `out`, zero outside the mask.
  pub(crate) fn write_alphas(&self, start: usize, out: &mut [u8]) {
    let (first, covered) = self.covered(start + out.len());
    let from = first.max(start);
    let to = (first + covered.len()).min(start + out.len());

    out.fill(0);
    if from < to {
      out[from - start..to - start].copy_from_slice(&covered[from - first..to - first]);
    }
  }

  /// The mask bytes under offsets `0..len`: the first covered offset and the bytes from there.
  /// Offsets outside them read as `0`.
  pub(crate) fn covered(&self, len: usize) -> (usize, &'a [u8]) {
    let start = self.local_x_start.max(0);
    let end = (self.local_x_start + len as i32).min(self.mask_width);

    if self.data.is_empty() || start >= end {
      return (0, &[]);
    }

    (
      (start - self.local_x_start) as usize,
      &self.data[self.row_offset + start as usize..self.row_offset + end as usize],
    )
  }

  /// Like [`Self::covered`], with leading and trailing [`MASK_RUN`]-aligned zero runs trimmed off.
  #[inline(always)]
  pub(crate) fn trimmed_covered(&self, len: usize) -> (usize, &'a [u8]) {
    let (first, alphas) = self.covered(len);
    let (runs, tail) = alphas.as_chunks::<MASK_RUN>();
    let is_clear = |run: &&[u8; MASK_RUN]| u64::from_ne_bytes(**run) == 0;
    let leading = runs.iter().take_while(is_clear).count();
    let start = leading * MASK_RUN;
    let end = if tail.iter().any(|&alpha| alpha != 0) {
      alphas.len()
    } else {
      (runs.len() - runs[leading..].iter().rev().take_while(is_clear).count()) * MASK_RUN
    };
    if start >= end {
      (0, &[])
    } else {
      (first + start, &alphas[start..end])
    }
  }
}

#[cfg(test)]
mod tests {
  use takumi_core::{
    Cache,
    layout::border::BorderProperties,
    path::Stroke,
    style::{Angle, LineCap, Sides, SpacePair},
  };

  use crate::{int_rect::IntRect, mul_div_255, style::FillRule};

  use super::*;

  #[test]
  fn a_stroke_under_a_transform_splits_its_caps_at_the_device_scale() {
    let paths = [
      PathCommand::MoveTo(Point::new(1.0, 1.0)),
      PathCommand::LineTo(Point::new(3.0, 1.0)),
    ];
    let stroke = Stroke {
      width: 1.0,
      line_cap: LineCap::Round,
      ..Stroke::default()
    };
    let transform = Affine::scale(40.0, 40.0);
    let outline = PathCommand::build_path(&paths)
      .and_then(|path| path.stroke(&stroke, 40.0))
      .and_then(|path| path.transform(transform))
      .unwrap();
    let bounds = IntRect::round_out(outline.compute_tight_bounds().unwrap()).unwrap();
    let local = outline
      .transform(Affine::translation(
        -(bounds.left as f32),
        -(bounds.top as f32),
      ))
      .unwrap();
    let size = Size::new(bounds.width(), bounds.height());
    let mask = render_mask(&paths, Some(transform), Some(Style::Stroke(stroke)), None).alpha;

    assert_eq!(mask, coverage::fill_path(&local, FillRule::NonZero, size));
  }

  #[test]
  fn a_rect_past_the_fixed_point_range_fills_as_a_path() {
    let cull = CanvasViewport::local(Size::new(100, 10));

    assert!(render_rect_mask(Size::new(40000.0, 10.0), Affine::IDENTITY, Some(cull)).is_none());
    assert!(render_rect_mask(Size::new(400.0, 10.0), Affine::IDENTITY, Some(cull)).is_some());
  }

  #[test]
  fn a_cached_mask_matches_a_fresh_one_and_is_reused() {
    let mut paths = Vec::new();
    let border = BorderProperties {
      radius: Sides([SpacePair { x: 9.5, y: 9.5 }; 4]),
      ..Default::default()
    };
    let size = Size::new(73.0, 41.0);

    border.append_mask_commands(&mut paths, size, Point::ZERO);

    let transform = Affine::translation(11.25, 7.75);
    let cull = CanvasViewport {
      origin: Point { x: 0, y: 0 },
      size: Size::new(200, 100),
    };
    let fresh = render_mask(&paths, Some(transform), None, Some(cull));
    let glyphs = Cache::default();
    let first = render_cached_mask(glyphs.glyphs(), &paths, size, transform, cull);
    let second = render_cached_mask(glyphs.glyphs(), &paths, size, transform, cull);

    assert_eq!(
      (first.alpha.as_slice(), first.placement),
      (fresh.alpha.as_slice(), fresh.placement)
    );
    assert!(Arc::ptr_eq(&first.alpha, &second.alpha));
  }

  #[test]
  fn the_cache_takes_a_fill_by_its_rasterized_bounds() {
    let cache = Cache::default();
    let glyphs = cache.glyphs();
    let strip = Size::new(1_000.0, 1.0);
    let widest = Size::new(glyphs.max_entry_bytes() as f32, 1.0);

    assert!(fits_glyph_cache(
      glyphs,
      Size::new(270.0, 70.0),
      Affine::IDENTITY
    ));
    assert!(fits_glyph_cache(glyphs, strip, Affine::IDENTITY));
    assert!(!fits_glyph_cache(
      glyphs,
      strip,
      Affine::rotation(Angle::new(45.0))
    ));
    assert!(fits_glyph_cache(glyphs, widest, Affine::IDENTITY));
    assert!(!fits_glyph_cache(
      glyphs,
      widest,
      Affine::translation(0.5, 0.5)
    ));
  }

  #[test]
  fn a_row_covers_only_the_offsets_inside_the_mask() {
    let mask = Mask::from_vec((0..12).collect(), Pixmap::checked_size(4, 3).unwrap()).unwrap();
    let view = |x: i32| MaskView {
      data: mask.data(),
      size: Size::new(mask.width(), mask.height()),
      origin: Point { x, y: 0 },
      canvas_origin: Point { x: 0, y: 0 },
    };

    assert_eq!(view(0).row(1, -2).covered(3), (2, &[4u8][..]));
    assert_eq!(view(0).row(1, 2).covered(5), (0, &[6u8, 7][..]));
    assert_eq!(view(0).row(3, 0).covered(4), (0, &[][..]));
    assert_eq!(view(10).row(0, 0).covered(4), (0, &[][..]));
  }

  fn attenuate_reference(alpha: u8, mask_alpha: u8) -> u8 {
    if mask_alpha == 0 {
      return alpha;
    }

    mul_div_255(alpha, 255 - mask_alpha)
  }

  #[test]
  fn attenuate_matches_the_branching_formula_for_every_pair() {
    let placement = Placement {
      left: 0,
      top: 0,
      width: 256,
      height: 256,
    };

    let mut dst: Vec<u8> = (0..256 * 256).map(|i| (i / 256) as u8).collect();
    let mask: Vec<u8> = (0..256 * 256).map(|i| (i % 256) as u8).collect();
    attenuate_alpha_by_mask(&mut dst, placement, &mask, placement);

    for (i, &alpha) in dst.iter().enumerate() {
      assert_eq!(
        alpha,
        attenuate_reference((i / 256) as u8, (i % 256) as u8),
        "index {i}"
      );
    }
  }

  #[test]
  fn intersect_alpha_masks_respects_overlap_placement() {
    let lhs = vec![
      0, 64, 0, 0, //
      0, 255, 0, 0, //
      0, 0, 0, 0, //
    ];
    let rhs = vec![
      0, 0, 0, //
      255, 255, 128, //
      0, 0, 0, //
    ];

    let lhs_placement = Placement {
      left: 0,
      top: 0,
      width: 4,
      height: 3,
    };
    let rhs_placement = Placement {
      left: 1,
      top: 0,
      width: 3,
      height: 3,
    };

    let Some(CoverageMask {
      alpha: mask,
      placement,
    }) = intersect_alpha_masks(&lhs, lhs_placement, &rhs, rhs_placement)
    else {
      unreachable!("should overlap");
    };
    assert_eq!(
      placement,
      Placement {
        left: 1,
        top: 0,
        width: 3,
        height: 3
      }
    );
    assert_eq!(mask[0], 0);
    assert_eq!(mask[3], 255);
    assert_eq!(mask[4], 0);
  }

  #[test]
  fn attenuate_alpha_by_mask_applies_overlap_only() {
    let mut dst = vec![
      255, 255, 255, //
      255, 255, 255, //
      255, 255, 255, //
    ];
    let mask = vec![
      0, 128, 0, //
      255, 0, 0, //
    ];

    let dst_placement = Placement {
      left: 0,
      top: 0,
      width: 3,
      height: 3,
    };
    let mask_placement = Placement {
      left: 1,
      top: 1,
      width: 3,
      height: 2,
    };

    attenuate_alpha_by_mask(&mut dst, dst_placement, &mask, mask_placement);

    assert_eq!(dst[0], 255);
    assert_eq!(dst[4], 255);
    assert_eq!(dst[5], mul_div_255(255, 255 - 128));
    assert_eq!(dst[7], 0);
  }

  #[test]
  fn a_mask_outside_the_cull_rect_is_skipped() {
    let cull = CanvasViewport {
      origin: Point { x: 100, y: 100 },
      size: Size {
        width: 50,
        height: 50,
      },
    };

    assert_eq!(cull_bounds([0, 0, 100, 200], Some(cull)), None);
    assert_eq!(cull_bounds([150, 120, 160, 130], Some(cull)), None);
    assert_eq!(
      cull_bounds([99, 99, 101, 101], Some(cull)),
      Placement::from_bounds(99, 99, 101, 101)
    );
    assert_eq!(
      cull_bounds([0, 0, 100, 200], None),
      Placement::from_bounds(0, 0, 100, 200)
    );
  }
}
