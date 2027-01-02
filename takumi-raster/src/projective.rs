//! Perspective-correct warping of a flattened offscreen layer through a 3×3 homography.

use std::mem::replace;

use takumi_core::{
  error::Result,
  geometry::{Placement, Point, Size},
  paint_property::PropertyTrees,
  scene::SceneBounds,
  style::{Affine, BlendMode, PROJECTIVE_W_MIN, Projective, ProjectiveId},
};

use crate::{
  canvas::{Canvas, CanvasSubcanvas, CanvasViewport, MaskView, blit::RowBlend},
  pixel_budget::{PixelBudget, area},
  pixmap::{Pixmap, PixmapMut, PixmapRef},
};

/// Saved state for an open projective offscreen layer.
pub(crate) struct ProjectiveOutput {
  outer: Affine,
  h_to_canvas: Projective,
  scale: Point<f32>,
  origin: Point<i32>,
  backdrop_src: Option<(Placement, Pixmap)>,
}

impl ProjectiveOutput {
  pub(crate) fn outer(&self) -> Affine {
    self.outer
  }

  pub(crate) fn take_backdrop(&mut self) -> Option<(Placement, Pixmap)> {
    self.backdrop_src.take()
  }
}

fn sample_backdrop_for_projective(
  canvas: &Canvas,
  h_to_canvas: Projective,
  scale: Point<f32>,
  placement: Placement,
) -> Result<Option<(Placement, Pixmap)>> {
  let src = canvas.pixmap();
  let (sw, sh) = (src.width() as f32, src.height() as f32);
  if sw <= 0.0 || sh <= 0.0 {
    return Ok(None);
  }
  let size = Size::new(placement.width, placement.height);
  canvas.budget.spend(area(size))?;
  let Some(mut dst) = Pixmap::new(size) else {
    return Ok(None);
  };
  let flat_to_local = Affine::scale(1.0 / scale.x, 1.0 / scale.y)
    * Affine::translation(placement.left as f32, placement.top as f32);
  let h_flat = h_to_canvas.post_mul_affine(flat_to_local);
  let src_origin = canvas.viewport().origin;
  let (ox, oy) = (src_origin.x as f32, src_origin.y as f32);
  let (dw, dh) = (placement.width as usize, placement.height as usize);
  let dst_pixels = dst.pixels_mut();
  for y in 0..dh {
    let py = y as f32 + 0.5;
    let row = &mut dst_pixels[y * dw..(y + 1) * dw];
    for (x, pixel) in row.iter_mut().enumerate() {
      let [hx, hy, hw] = h_flat.map_homogeneous(x as f32 + 0.5, py);
      if hw >= PROJECTIVE_W_MIN {
        let inv_w = 1.0 / hw;
        let (cx, cy) = (hx * inv_w - ox, hy * inv_w - oy);
        if cx >= 0.0 && cy >= 0.0 && cx <= sw && cy <= sh {
          let s = sample_bilinear_clamped(src, cx, cy);
          let a = (s[3] + 0.5).clamp(0.0, 255.0) as u8;
          *pixel = [
            ((s[0] + 0.5).clamp(0.0, 255.0) as u8).min(a),
            ((s[1] + 0.5).clamp(0.0, 255.0) as u8).min(a),
            ((s[2] + 0.5).clamp(0.0, 255.0) as u8).min(a),
            a,
          ];
        }
      }
    }
  }
  Ok(Some((placement, dst)))
}

fn checked_i32(value: f64) -> Option<i32> {
  (value.is_finite() && value >= f64::from(i32::MIN) && value <= f64::from(i32::MAX))
    .then_some(value as i32)
}

/// Opens a flat offscreen subcanvas for a projective effect layer.
#[cold]
#[inline(never)]
pub(crate) fn open_projective_effect<T>(
  pid: ProjectiveId,
  properties: &PropertyTrees,
  (canvas, space, viewport): (&mut Canvas, &mut Affine, &mut CanvasViewport),
  content_bounds: Option<SceneBounds>,
  needs_backdrop: bool,
  hidden: T,
  make_group: impl FnOnce(CanvasSubcanvas, CanvasViewport, Box<ProjectiveOutput>) -> T,
) -> Result<T> {
  let Some(content) = content_bounds.filter(|b| !b.is_empty()) else {
    return Ok(hidden);
  };
  let h_to_canvas = properties.projective(pid).map.pre_mul_affine(*space);
  let Some(scale) = choose_flat_scale(h_to_canvas, content) else {
    return Ok(hidden);
  };
  let (Some(left), Some(top), Some(right), Some(bottom)) = (
    checked_i32((f64::from(content.left) * f64::from(scale.x)).floor()),
    checked_i32((f64::from(content.top) * f64::from(scale.y)).floor()),
    checked_i32((f64::from(content.right) * f64::from(scale.x)).ceil()),
    checked_i32((f64::from(content.bottom) * f64::from(scale.y)).ceil()),
  ) else {
    return Ok(hidden);
  };
  let Some(placement) = Placement::from_bounds(left, top, right, bottom) else {
    return Ok(hidden);
  };
  let backdrop_src = if needs_backdrop {
    sample_backdrop_for_projective(canvas, h_to_canvas, scale, placement)?
  } else {
    None
  };
  let layer = canvas.begin_effect_subcanvas(placement)?;
  let outer = replace(space, Affine::scale(scale.x, scale.y));
  let saved_viewport = replace(viewport, CanvasViewport::from(placement));
  Ok(make_group(
    layer,
    saved_viewport,
    Box::new(ProjectiveOutput {
      outer,
      h_to_canvas,
      scale,
      origin: Point::new(placement.left, placement.top),
      backdrop_src,
    }),
  ))
}

/// Warps the closed projective subcanvas onto `dst` under `clip`.
#[cold]
#[inline(never)]
pub(crate) fn finish_projective(
  output: ProjectiveOutput,
  dst: &mut PixmapMut<'_>,
  dst_origin: Point<i32>,
  clip: Option<MaskView<'_>>,
  src: PixmapRef<'_>,
  mode: BlendMode,
  budget: &PixelBudget,
) -> Result<()> {
  let flat_to_local = Affine::scale(1.0 / output.scale.x, 1.0 / output.scale.y)
    * Affine::translation(output.origin.x as f32, output.origin.y as f32);
  let h_flat = output.h_to_canvas.post_mul_affine(flat_to_local);
  warp_projective(dst, dst_origin, clip, src, h_flat, mode, budget)
}

const MAX_PROJECTIVE_PIXELS: f32 = 4_194_304.0;
const MAX_PROJECTIVE_EDGE: f32 = 4096.0;

#[inline]
fn fast_log2(x: f32) -> f32 {
  let bits = x.to_bits();
  let exp = ((bits >> 23) & 0xff) as i32 - 127;
  let frac = f32::from_bits((bits & 0x007f_ffff) | 0x3f80_0000) - 1.0;
  exp as f32 + frac
}

#[inline]
fn len2(x: f32, y: f32) -> f32 {
  (x * x + y * y).sqrt()
}

fn choose_flat_scale(h: Projective, bounds: SceneBounds) -> Option<Point<f32>> {
  let local_w = (i64::from(bounds.right) - i64::from(bounds.left)) as f32;
  let local_h = (i64::from(bounds.bottom) - i64::from(bounds.top)) as f32;
  if local_w <= 0.0 || local_h <= 0.0 {
    return None;
  }

  let (verts, count) = h.clip_rect_near_plane(
    bounds.left as f32,
    bounds.top as f32,
    bounds.right as f32,
    bounds.bottom as f32,
  );
  if count == 0 {
    return None;
  }

  let (mut max_sx, mut max_sy) = (0.0f32, 0.0f32);
  for &(local, _) in &verts[..count] {
    if let Some(j) = h.jacobian_at(local.x, local.y) {
      max_sx = max_sx.max(len2(j.a, j.b));
      max_sy = max_sy.max(len2(j.c, j.d));
    }
  }
  if max_sx <= 0.0 || max_sy <= 0.0 {
    return None;
  }

  let mut sx = max_sx.clamp(1.0, 4.0).min(MAX_PROJECTIVE_EDGE / local_w);
  let mut sy = max_sy.clamp(1.0, 4.0).min(MAX_PROJECTIVE_EDGE / local_h);
  let area = (local_w * sx) * (local_h * sy);
  if area > MAX_PROJECTIVE_PIXELS {
    let shrink = (MAX_PROJECTIVE_PIXELS / area).sqrt();
    sx *= shrink;
    sy *= shrink;
  }

  (sx > 0.0 && sy > 0.0 && sx.is_finite() && sy.is_finite()).then_some(Point::new(sx, sy))
}

fn build_mipmaps(
  src: PixmapRef<'_>,
  max_levels: usize,
  budget: &PixelBudget,
) -> Result<Vec<Pixmap>> {
  let mut levels = Vec::new();
  for _ in 0..max_levels {
    let prev = levels.last().map_or(src, Pixmap::as_ref);
    let (pw, ph) = (prev.width() as usize, prev.height() as usize);
    if pw <= 1 && ph <= 1 {
      break;
    }
    let (nw, nh) = ((pw >> 1).max(1), (ph >> 1).max(1));
    let size = Size::new(nw as u32, nh as u32);
    budget.spend(area(size))?;
    let Some(mut next) = Pixmap::new(size) else {
      break;
    };
    let prev_px = prev.pixels();
    let next_px = next.pixels_mut();
    for y in 0..nh {
      let (y0, y1) = (y * 2, (y * 2 + 1).min(ph - 1));
      let (r0, r1) = (&prev_px[y0 * pw..], &prev_px[y1 * pw..]);
      for x in 0..nw {
        let (x0, x1) = (x * 2, (x * 2 + 1).min(pw - 1));
        let (p00, p10, p01, p11) = (r0[x0], r0[x1], r1[x0], r1[x1]);
        let dst = &mut next_px[y * nw + x];
        for c in 0..4 {
          let sum = u16::from(p00[c]) + u16::from(p10[c]) + u16::from(p01[c]) + u16::from(p11[c]);
          dst[c] = ((sum + 2) >> 2) as u8;
        }
      }
    }
    levels.push(next);
  }
  Ok(levels)
}

fn sample_bilinear_clamped(src: PixmapRef<'_>, u: f32, v: f32) -> [f32; 4] {
  let (w, h) = (src.width() as usize, src.height() as usize);
  let x = (u - 0.5).clamp(0.0, (w - 1) as f32);
  let y = (v - 0.5).clamp(0.0, (h - 1) as f32);
  let (x0, y0) = (x as usize, y as usize);
  let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
  let (tx, ty) = (x - x0 as f32, y - y0 as f32);
  let (itx, ity) = (1.0 - tx, 1.0 - ty);
  let pixels = src.pixels();
  let (p00, p10) = (pixels[y0 * w + x0], pixels[y0 * w + x1]);
  let (p01, p11) = (pixels[y1 * w + x0], pixels[y1 * w + x1]);
  let (w00, w10, w01, w11) = (itx * ity, tx * ity, itx * ty, tx * ty);
  let mut out = [0.0f32; 4];
  for c in 0..4 {
    out[c] = f32::from(p00[c]) * w00
      + f32::from(p10[c]) * w10
      + f32::from(p01[c]) * w01
      + f32::from(p11[c]) * w11;
  }
  out
}

fn sample_trilinear(src: PixmapRef<'_>, mips: &[Pixmap], u: f32, v: f32, lod: f32) -> [f32; 4] {
  if mips.is_empty() || lod <= 1e-3 {
    return sample_bilinear_clamped(src, u, v);
  }
  let (sw, sh) = (src.width() as f32, src.height() as f32);
  let clamped = lod.min(mips.len() as f32);
  let l0 = clamped as usize;
  let l1 = (l0 + 1).min(mips.len());
  let frac = clamped - l0 as f32;
  let m0 = if l0 == 0 { src } else { mips[l0 - 1].as_ref() };
  let mut c0 = sample_bilinear_clamped(
    m0,
    u * (m0.width() as f32 / sw),
    v * (m0.height() as f32 / sh),
  );
  if l0 != l1 && frac > 1e-3 {
    let m1 = mips[l1 - 1].as_ref();
    let c1 = sample_bilinear_clamped(
      m1,
      u * (m1.width() as f32 / sw),
      v * (m1.height() as f32 / sh),
    );
    for c in 0..4 {
      c0[c] += (c1[c] - c0[c]) * frac;
    }
  }
  c0
}

fn warp_projective(
  dst: &mut PixmapMut<'_>,
  dst_origin: Point<i32>,
  clip: Option<MaskView<'_>>,
  src: PixmapRef<'_>,
  h_flat: Projective,
  mode: BlendMode,
  budget: &PixelBudget,
) -> Result<()> {
  let (src_w, src_h) = (src.width() as f32, src.height() as f32);
  let (dst_w, dst_h) = (dst.width() as i32, dst.height() as i32);
  if src_w <= 0.0 || src_h <= 0.0 || dst_w <= 0 || dst_h <= 0 {
    return Ok(());
  }

  let h_dst = h_flat.pre_mul_affine(Affine::translation(
    -dst_origin.x as f32,
    -dst_origin.y as f32,
  ));
  let (verts, count) = h_dst.clip_rect_near_plane(0.0, 0.0, src_w, src_h);
  if count == 0 {
    return Ok(());
  }

  let (mut min_x, mut min_y) = (f32::INFINITY, f32::INFINITY);
  let (mut max_x, mut max_y) = (f32::NEG_INFINITY, f32::NEG_INFINITY);
  let mut min_scale = f32::INFINITY;
  for &(local, screen) in &verts[..count] {
    min_x = min_x.min(screen.x);
    min_y = min_y.min(screen.y);
    max_x = max_x.max(screen.x);
    max_y = max_y.max(screen.y);
    if let Some(j) = h_dst.jacobian_at(local.x, local.y) {
      min_scale = min_scale.min(len2(j.a, j.b).min(len2(j.c, j.d)));
    }
  }

  let x0 = ((min_x - 1.0).floor() as i32).clamp(0, dst_w);
  let y0 = ((min_y - 1.0).floor() as i32).clamp(0, dst_h);
  let x1 = ((max_x + 1.0).ceil() as i32).clamp(0, dst_w);
  let y1 = ((max_y + 1.0).ceil() as i32).clamp(0, dst_h);
  if x0 >= x1 || y0 >= y1 {
    return Ok(());
  }

  let Some(inv) = h_dst.invert() else {
    return Ok(());
  };
  let m = inv.0;

  budget.spend(area(Size::new((x1 - x0) as u32, (y1 - y0) as u32)))?;

  let max_levels = if min_scale.is_finite() && min_scale > 0.0 && min_scale < 1.0 {
    (-fast_log2(min_scale)).ceil().clamp(0.0, 10.0) as usize
  } else {
    0
  };
  let mips = build_mipmaps(src, max_levels, budget)?;

  let span_w = (x1 - x0) as usize;
  let mut row_buf = vec![[0u8; 4]; span_w];
  let dst_stride = dst.width() as usize;
  let dst_pixels = dst.pixels_mut();
  let q_max = 1.0 / PROJECTIVE_W_MIN;

  for y in y0..y1 {
    let (col_off, len, clip_alphas) = match clip {
      None => (0usize, span_w, None),
      Some(view) => {
        let (first, alphas) = view.covered(y, x0, span_w);
        if alphas.is_empty() {
          continue;
        }
        (first, alphas.len(), Some(alphas))
      }
    };

    let py = y as f32 + 0.5;
    let start_x = (x0 as usize + col_off) as f32 + 0.5;
    let mut big_u = m[0] * start_x + m[3] * py + m[6];
    let mut big_v = m[1] * start_x + m[4] * py + m[7];
    let mut q = m[2] * start_x + m[5] * py + m[8];

    let out_row = &mut row_buf[..len];
    for pixel in out_row.iter_mut() {
      let mut out_px = [0u8; 4];
      if q > 0.0 && q <= q_max {
        let inv_q = 1.0 / q;
        let (u, v) = (big_u * inv_q, big_v * inv_q);
        let dudx = (m[0] - u * m[2]) * inv_q;
        let dvdx = (m[1] - v * m[2]) * inv_q;
        let dudy = (m[3] - u * m[5]) * inv_q;
        let dvdy = (m[4] - v * m[5]) * inv_q;

        let gu = len2(dudx, dudy).max(1e-4);
        let gv = len2(dvdx, dvdy).max(1e-4);
        let cov_u = ((u + 0.5 * gu).min(src_w) - (u - 0.5 * gu).max(0.0)).max(0.0) / gu;
        let cov_v = ((v + 0.5 * gv).min(src_h) - (v - 0.5 * gv).max(0.0)).max(0.0) / gv;
        let cov = cov_u * cov_v;

        if cov > 0.0 {
          let (len_x, len_y) = (len2(dudx, dvdx), len2(dudy, dvdy));
          let (major, minor, du_m, dv_m) = if len_x >= len_y {
            (len_x, len_y, dudx, dvdx)
          } else {
            (len_y, len_x, dudy, dvdy)
          };
          let aniso = (major / minor.max(1e-4)).min(8.0);
          let taps = if aniso <= 1.25 {
            1u32
          } else {
            (aniso.ceil() as u32).clamp(2, 8)
          };
          let lod = if major <= 1.0 {
            0.0
          } else {
            fast_log2(major / taps as f32).max(0.0)
          };

          let inv_taps = 1.0 / taps as f32;
          let mut acc = [0.0f32; 4];
          for i in 0..taps {
            let offset = (i as f32 + 0.5) * inv_taps - 0.5;
            let s = sample_trilinear(src, &mips, u + du_m * offset, v + dv_m * offset, lod);
            for c in 0..4 {
              acc[c] += s[c];
            }
          }
          let scale = cov * inv_taps;
          let a = (acc[3] * scale + 0.5).clamp(0.0, 255.0) as u8;
          if a > 0 {
            out_px = [
              ((acc[0] * scale + 0.5).clamp(0.0, 255.0) as u8).min(a),
              ((acc[1] * scale + 0.5).clamp(0.0, 255.0) as u8).min(a),
              ((acc[2] * scale + 0.5).clamp(0.0, 255.0) as u8).min(a),
              a,
            ];
          }
        }
      }
      *pixel = out_px;
      big_u += m[0];
      big_v += m[1];
      q += m[2];
    }

    let dst_row = &mut dst_pixels[y as usize * dst_stride + x0 as usize + col_off..][..len];
    match clip_alphas {
      None => mode.blend_row(dst_row, out_row),
      Some(alphas) => mode.blend_row_masked(dst_row, out_row, alphas),
    }
  }
  Ok(())
}

#[cfg(test)]
mod tests {
  use takumi_core::{Cache, style::Mat4};

  use super::*;

  #[test]
  fn choose_flat_scale_handles_wide_i32_bounds_without_overflow() {
    let bounds = SceneBounds {
      left: -1_100_000_000,
      top: -1_100_000_000,
      right: 1_100_000_000,
      bottom: 1_100_000_000,
    };
    let h = Mat4::IDENTITY.to_projective();
    let scale = choose_flat_scale(h, bounds).expect("wide bounds should yield positive scale");
    assert!(scale.x > 0.0 && scale.y > 0.0);
  }

  #[test]
  fn projective_warp_mipmaps_and_backdrop_charge_pixel_budget() {
    // 2x2 source projected across a 200x200 destination (40,000 pixels) must fail a 1,000px budget.
    let h = Mat4([
      1.0, 0.0, 0.0, 1e-6, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0005,
    ])
    .to_projective();
    let src = Pixmap::new(Size::new(2, 2)).unwrap();
    let mut dst = Pixmap::new(Size::new(200, 200)).unwrap();
    let tight = PixelBudget::new(1_000);
    assert!(
      warp_projective(
        &mut dst.as_mut(),
        Point::new(0, 0),
        None,
        src.as_ref(),
        h,
        BlendMode::Normal,
        &tight,
      )
      .is_err(),
      "warp must fail before drawing when destination exceeds budget"
    );

    // Mipmap pyramid of a 64x64 source needs 32x32=1024 px at level 1 and must fail a 500px budget.
    let big_src = Pixmap::new(Size::new(64, 64)).unwrap();
    assert!(
      build_mipmaps(big_src.as_ref(), 4, &PixelBudget::new(500)).is_err(),
      "mipmap build must charge budget before allocating levels"
    );

    // Backdrop sampling of a 40x40 placement (1600 px) must fail a 500px budget.
    let mut canvas = Canvas::try_new(Size::new(100, 100), Cache::default()).unwrap();
    canvas.budget = PixelBudget::new(500);
    let placement = Placement::from_bounds(0, 0, 40, 40).unwrap();
    assert!(
      sample_backdrop_for_projective(&canvas, Mat4::IDENTITY.to_projective(), Point::new(1.0, 1.0), placement).is_err(),
      "backdrop sampling must charge budget before allocating"
    );
  }
}
