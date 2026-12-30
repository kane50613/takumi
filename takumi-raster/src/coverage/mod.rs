//! A8 coverage masks for filled paths, rasterized by a port of the analytic anti-aliasing scan
//! converter Chromium's Skia uses for every anti-aliased path fill (`SkScan::AntiFillPath`, which
//! always calls `SkScan::AAAFillPath`), of rects by its `SkScan::AntiFillRect`, and of aliased
//! paths by its `SkScan::FillPath`.

mod aliased;
mod convexity;
mod edge;
#[cfg(fuzzing)]
pub mod fuzzing;
mod rect;
mod scan;
mod segments;
mod target;

use crate::{CanvasViewport, placement_overlap, style::FillRule};
use takumi_core::{
  geometry::{CoverageMask, Placement, Rect, Size},
  path::Path,
  style::Affine,
};

use target::{IntBounds, Target};

/// A shape on the device grid. The caller chooses the area to rasterize so that
/// reusable masks keep their origin and immediate fills can clip to the target.
pub(crate) enum Shape {
  Rect(Rect<f32>),
  Path(Path, FillRule, bool),
}

impl Shape {
  pub(crate) fn mask(self, placement: Placement) -> Option<CoverageMask> {
    let size = Size::new(placement.width, placement.height);
    let x = placement.left as f32;
    let y = placement.top as f32;
    let alpha = match self {
      Self::Rect(rect) => fill_rect(
        [rect.left - x, rect.top - y, rect.right - x, rect.bottom - y],
        size,
      )?,
      Self::Path(path, rule, anti_alias) => {
        let local = path.transform(Affine::translation(-x, -y))?;
        if anti_alias {
          fill_path(&local, rule, size)
        } else {
          fill_path_aliased(&local, rule, size)
        }
      }
    };
    Some(CoverageMask { alpha, placement })
  }
}

/// `SkDrawTiler`'s `kMaxDim`: the widest and tallest a fill scans at once, whose supersampled
/// edges still fit 16.16 fixed point.
const MAX_TILE: u32 = 8192 - 1;

/// The coverage of `path` over a `size` mask at the origin, filled by `fill_rule`.
pub(crate) fn fill_path(path: &Path, fill_rule: FillRule, size: Size<u32>) -> Vec<u8> {
  fill_path_region(path, fill_rule, size, full(size))
}

fn full(size: Size<u32>) -> Placement {
  CanvasViewport::local(size).placement()
}

/// Keep the original tile grid and scan bounds. Clipping edges before the scan changes their coverage.
pub(crate) fn fill_path_region(
  path: &Path,
  fill_rule: FillRule,
  size: Size<u32>,
  region: Placement,
) -> Vec<u8> {
  tiled(path, size, region, |path, size, region| {
    let mask_bounds = IntBounds::of_size(size);
    let ir = IntBounds::round_out(path.bounds());
    let fits = |bounds: IntBounds| mask_bounds.contains(bounds);
    // A path inside the mask would lie inside a device-sized clip even where its control points
    // leave the mask, so only a path the mask cuts is clipped. The device is a tile at most, so
    // control points past one are clipped still, as are those of a curve whose tight bounds
    // overflow.
    let device = mask_bounds.union(ir);
    let inside = fits(ir)
      || path
        .compute_tight_bounds()
        .is_some_and(|tight| fits(IntBounds::round_out(tight)));
    let clip = if inside && device.width() <= MAX_TILE as i32 && device.height() <= MAX_TILE as i32
    {
      device
    } else {
      mask_bounds
    };
    let clipped_ir = ir.intersect(clip);
    let mut target = Target::new(region);

    // A tile holds the bounds within `rect_overflows_short_shift`, so the scan never falls back
    // to an aliased fill.
    if !clipped_ir.is_empty() {
      scan::fill_path(path, fill_rule, ir, clip, &mut target);
    }

    target.mask
  })
}

/// The coverage of `path` over a `size` mask at the origin without anti-aliasing, as
/// `SkScan::FillPath` fills it.
pub(crate) fn fill_path_aliased(path: &Path, fill_rule: FillRule, size: Size<u32>) -> Vec<u8> {
  tiled(path, size, full(size), |path, size, _| {
    let mut mask = vec![0; size.width as usize * size.height as usize];

    aliased::fill_path(path, fill_rule, IntBounds::of_size(size), &mut mask);

    mask
  })
}

/// The coverage `fill` gives `path` over a `size` mask, filled tile by tile, each at most
/// [`MAX_TILE`] wide and tall with `path` translated to its origin, as `SkDrawTiler` draws into a
/// large device. Approximate: Skia tiles the device from the draw's bounds, and this tiles the mask.
fn tiled(
  path: &Path,
  size: Size<u32>,
  region: Placement,
  fill: impl Fn(&Path, Size<u32>, Placement) -> Vec<u8>,
) -> Vec<u8> {
  if size.width <= MAX_TILE && size.height <= MAX_TILE {
    return fill(path, size, region);
  }

  let width = region.width as usize;
  let mut mask = vec![0; width * region.height as usize];

  let tile_start = |v: i32| v as u32 / MAX_TILE * MAX_TILE;
  for top in (tile_start(region.top)..region.bottom() as u32).step_by(MAX_TILE as usize) {
    for left in (tile_start(region.left)..region.right() as u32).step_by(MAX_TILE as usize) {
      let tile = Size {
        width: (size.width - left).min(MAX_TILE),
        height: (size.height - top).min(MAX_TILE),
      };
      let Some(overlap) = placement_overlap(full(tile).translate(left as i32, top as i32), region)
      else {
        continue;
      };
      let window = overlap.placement.translate(-(left as i32), -(top as i32));
      let Some(local) = path
        .clone()
        .transform(Affine::translation(-(left as f32), -(top as f32)))
      else {
        continue;
      };

      for (row, line) in fill(&local, tile, window)
        .chunks_exact(window.width as usize)
        .enumerate()
      {
        let start = (overlap.rhs_offset.y as usize + row) * width + overlap.rhs_offset.x as usize;

        mask[start..start + line.len()].copy_from_slice(line);
      }
    }
  }

  mask
}

/// The coverage of the axis-aligned rect `[left, top, right, bottom]` over a `size` mask at the
/// origin, as `SkDraw::drawRect` fills a rect the matrix keeps a rect.
pub(crate) fn fill_rect(rect: [f32; 4], size: Size<u32>) -> Option<Vec<u8>> {
  // The scan takes the mask's edges to 16.16 fixed point, which holds 32767.
  if size.width > 32767 || size.height > 32767 {
    return None;
  }

  let mut target = Target::new(full(size));

  rect::fill_rect(rect, &mut target);

  Some(target.mask)
}

#[cfg(test)]
mod tests;
