//! Per-target SIMD primitives; `scalar` is the reference every backend is tested against.

#[cfg(target_arch = "x86_64")]
use avx2::Avx2;

/// Sixteen RGBA8 pixels, the run every backend classifies at once.
pub(crate) type PixelRun = [u8; 64];

/// The widest instruction set the running CPU supports.
#[derive(Clone, Copy)]
pub(crate) enum Simd {
  /// The compile-time baseline: NEON, SSE2, wasm simd128, or scalar.
  Baseline,
  #[cfg(target_arch = "x86_64")]
  Avx2(Avx2),
}

impl Simd {
  pub(crate) fn detect() -> Self {
    #[cfg(target_arch = "x86_64")]
    if let Some(avx2) = Avx2::detect() {
      return Self::Avx2(avx2);
    }

    Self::Baseline
  }

  /// Hands `edit` every run of mixed alpha, then the tail shorter than a run.
  #[cfg(any(not(all(target_arch = "aarch64", target_endian = "little")), test))]
  pub(crate) fn edit_mixed_alpha_runs(self, pixels: &mut [u8], edit: impl FnMut(&mut [[u8; 4]])) {
    match self {
      Self::Baseline => edit_runs_unless(pixels, edit, baseline::alpha_is_uniform),
      #[cfg(target_arch = "x86_64")]
      Self::Avx2(avx2) => avx2.edit_mixed_alpha_runs(pixels, edit),
    }
  }

  /// Undoes premultiplication in place, skipping runs whose alpha is uniform.
  pub(crate) fn demultiply_rgba_in_place(self, pixels: &mut [u8]) {
    #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
    {
      let _ = self;
      neon::demultiply_rgba_in_place(pixels);
    }
    #[cfg(not(all(target_arch = "aarch64", target_endian = "little")))]
    {
      self.edit_mixed_alpha_runs(pixels, |pixels| {
        pixels
          .iter_mut()
          .for_each(takumi_core::resources::image_buffer::demultiply_pixel);
      });
    }
  }
}

/// Four gradient projections to LUT indices; `axis_length` and `scale` are finite and
/// non-negative and the scaled index stays below 2^31, which every gradient LUT satisfies.
pub(crate) use baseline::{
  attenuate_bytes, blend_masked_over_run, blend_repeated_premultiplied, composite_over_clear_row,
  composite_over_row, composite_scaled_over_row, conic_unit_angles, constant_clipped_run_over,
  constant_run_over, extract_alpha_channel, extract_scaled_alpha_channel, intersect_bytes,
  intersect_bytes_into, linear_lut_indices, radial_lut_indices, scale_pixels_by_alphas,
  strip_alpha_row, union_bytes,
};

#[cfg(any(not(all(target_arch = "aarch64", target_endian = "little")), test))]
#[inline(always)]
fn edit_runs_unless(
  pixels: &mut [u8],
  mut edit: impl FnMut(&mut [[u8; 4]]),
  skip: impl Fn(&PixelRun) -> bool,
) {
  let (runs, tail) = pixels.as_chunks_mut::<64>();

  for run in runs {
    if skip(run) {
      continue;
    }

    edit(run.as_chunks_mut::<4>().0);
  }

  edit(tail.as_chunks_mut::<4>().0);
}

#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
use neon as baseline;
#[cfg(not(any(
  all(target_arch = "aarch64", target_endian = "little"),
  target_arch = "x86_64",
  all(target_arch = "wasm32", target_feature = "simd128")
)))]
use scalar as baseline;
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
use simd128 as baseline;
#[cfg(target_arch = "x86_64")]
use sse2 as baseline;

#[allow(
  dead_code,
  reason = "the reference every SIMD backend is tested against"
)]
pub(crate) mod scalar {
  use std::array;

  use super::PixelRun;
  use crate::{
    blend::{composite_premultiplied_over, scale_premultiplied_pixel},
    mul_div_255,
  };

  /// True when every pixel's alpha is 255, or every pixel's alpha is 0.
  #[inline(always)]
  pub(crate) fn alpha_is_uniform(run: &PixelRun) -> bool {
    let mut all = u32::MAX;
    let mut any = 0u32;

    for pixel in run.as_chunks::<4>().0 {
      let pixel = u32::from_le_bytes(*pixel);
      all &= pixel;
      any |= pixel;
    }

    all >> 24 == 0xFF || any >> 24 == 0
  }

  /// Clamp to the axis, scale, round half away from zero, clamp to `max_index`.
  #[inline(always)]
  pub(crate) fn lut_index(projection: f32, axis_length: f32, scale: f32, max_index: u32) -> u32 {
    let position = projection.clamp(0.0, axis_length);
    ((position * scale).round() as u32).min(max_index)
  }

  #[inline(always)]
  pub(crate) fn linear_lut_indices(
    projections: [f32; 4],
    axis_length: f32,
    scale: f32,
    max_index: u32,
  ) -> [u32; 4] {
    projections.map(|projection| lut_index(projection, axis_length, scale, max_index))
  }

  #[inline(always)]
  pub(crate) fn radial_lut_indices(
    dx2: [f32; 4],
    dy2: f32,
    radius_scale: f32,
    scale: f32,
    max_index: u32,
  ) -> [u32; 4] {
    dx2.map(|dx2| {
      let distance = (dx2 + dy2).sqrt() * radius_scale;
      lut_index(distance, radius_scale, scale, max_index)
    })
  }

  #[inline(always)]
  pub(crate) fn unit_angle(x: f32, y: f32) -> f32 {
    let x_abs = x.abs();
    let y_abs = y.abs();
    let max = x_abs.max(y_abs);
    if max == 0.0 {
      return 0.0;
    }

    let slope = x_abs.min(y_abs) / max;
    let s = slope * slope;
    let mut phi =
      slope * (1.591_211_7e-1 + s * (-5.185_397e-2 + s * (2.476_102e-2 + s * -7.054_738e-3)));

    if x_abs < y_abs {
      phi = 0.25 - phi;
    }
    if x < 0.0 {
      phi = 0.5 - phi;
    }
    if y < 0.0 {
      phi = 1.0 - phi;
    }
    if phi >= 1.0 { 0.0 } else { phi }
  }

  #[inline(always)]
  pub(crate) fn conic_unit_angles(x: f32, y: [f32; 4]) -> [f32; 4] {
    y.map(|y| unit_angle(x, y))
  }

  #[inline(always)]
  pub(crate) fn composite_over_row(dst: &mut [[u8; 4]], src: &[[u8; 4]]) {
    for (dst, &src) in dst.iter_mut().zip(src) {
      composite_premultiplied_over(dst, src);
    }
  }

  #[inline(always)]
  pub(crate) fn composite_over_clear_row(dst: &mut [[u8; 4]], src: &[[u8; 4]]) {
    for (dst, &src) in dst.iter_mut().zip(src) {
      *dst = if src[3] == 0 { [0; 4] } else { src };
    }
  }

  #[inline(always)]
  pub(crate) fn composite_scaled_over_row(dst: &mut [[u8; 4]], src: &[[u8; 4]], alpha: u8) {
    for (dst, &src) in dst.iter_mut().zip(src) {
      composite_premultiplied_over(dst, scale_premultiplied_pixel(src, alpha));
    }
  }

  #[inline(always)]
  pub(crate) fn blend_repeated_premultiplied(dst: &mut [[u8; 4]], color: [u8; 4]) {
    let alpha = color[3];
    if alpha == 0 {
      return;
    }
    if alpha == u8::MAX {
      dst.fill(color);
      return;
    }

    let inv_alpha = u8::MAX - alpha;
    for pixel in dst {
      *pixel = if pixel[3] == 0 {
        color
      } else {
        array::from_fn(|lane| color[lane].saturating_add(mul_div_255(pixel[lane], inv_alpha)))
      };
    }
  }

  #[inline(always)]
  pub(crate) fn constant_run_over(dst: &mut [[u8; 4]; 8], mask: &[u8; 8], color: [u8; 4]) {
    for (dst, &alpha) in dst.iter_mut().zip(mask) {
      composite_premultiplied_over(dst, scale_premultiplied_pixel(color, alpha));
    }
  }

  #[inline(always)]
  pub(crate) fn constant_clipped_run_over(
    dst: &mut [[u8; 4]; 8],
    mask: &[u8; 8],
    clip: &[u8; 8],
    color: [u8; 4],
  ) {
    for ((dst, &alpha), &clip_alpha) in dst.iter_mut().zip(mask).zip(clip) {
      let scaled = scale_premultiplied_pixel(scale_premultiplied_pixel(color, alpha), clip_alpha);
      composite_premultiplied_over(dst, scaled);
    }
  }

  #[inline(always)]
  pub(crate) fn blend_masked_over_run(
    dst: &mut [[u8; 4]; 8],
    src: &[[u8; 4]; 8],
    alphas: &[u8; 8],
  ) {
    for ((dst, &src), &alpha) in dst.iter_mut().zip(src).zip(alphas) {
      composite_premultiplied_over(dst, scale_premultiplied_pixel(src, alpha));
    }
  }

  #[inline(always)]
  pub(crate) fn intersect_bytes(dst: &mut [u8], rhs: &[u8]) {
    for (dst, &rhs) in dst.iter_mut().zip(rhs) {
      *dst = mul_div_255(*dst, rhs);
    }
  }

  #[inline(always)]
  pub(crate) fn intersect_bytes_into(dst: &mut [u8], lhs: &[u8], rhs: &[u8]) {
    for ((dst, &lhs), &rhs) in dst.iter_mut().zip(lhs).zip(rhs) {
      *dst = mul_div_255(lhs, rhs);
    }
  }

  #[inline(always)]
  pub(crate) fn attenuate_bytes(dst: &mut [u8], mask: &[u8]) {
    for (dst, &mask) in dst.iter_mut().zip(mask) {
      *dst = mul_div_255(*dst, u8::MAX - mask);
    }
  }

  #[inline(always)]
  pub(crate) fn union_bytes(dst: &mut [u8], rhs: &[u8]) {
    for (dst, &rhs) in dst.iter_mut().zip(rhs) {
      *dst = *dst + (rhs - mul_div_255(*dst, rhs));
    }
  }

  #[inline(always)]
  pub(crate) fn scale_pixels_by_alphas(pixels: &mut [[u8; 4]], alphas: &[u8]) {
    for (pixel, &alpha) in pixels.iter_mut().zip(alphas) {
      *pixel = scale_premultiplied_pixel(*pixel, alpha);
    }
  }

  #[inline(always)]
  pub(crate) fn extract_alpha_channel(rgba: &[u8], out: &mut [u8]) {
    for (dst, pixel) in out.iter_mut().zip(rgba.as_chunks::<4>().0) {
      *dst = pixel[3];
    }
  }

  #[inline(always)]
  pub(crate) fn extract_scaled_alpha_channel(rgba: &[u8], alpha: u8, out: &mut [u8]) {
    for (dst, pixel) in out.iter_mut().zip(rgba.as_chunks::<4>().0) {
      *dst = mul_div_255(alpha, pixel[3]);
    }
  }

  #[inline(always)]
  pub(crate) fn strip_alpha_row(rgba: &[u8], rgb: &mut [u8]) {
    for (dst, pixel) in rgb
      .as_chunks_mut::<3>()
      .0
      .iter_mut()
      .zip(rgba.as_chunks::<4>().0)
    {
      *dst = [pixel[0], pixel[1], pixel[2]];
    }
  }
}

#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
pub(crate) mod neon {
  use std::arch::aarch64::*;

  #[cfg(test)]
  use super::PixelRun;
  use super::scalar;

  const ALPHA_BROADCAST: [u8; 16] = [3, 3, 3, 3, 7, 7, 7, 7, 11, 11, 11, 11, 15, 15, 15, 15];
  const MASK_EXPAND: [u8; 16] = [0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3];

  #[inline(always)]
  unsafe fn mul_div_255_u8x16(a: uint8x16_t, b: uint8x16_t) -> uint8x16_t {
    // SAFETY: NEON is baseline on aarch64.
    unsafe {
      let lo = vmull_u8(vget_low_u8(a), vget_low_u8(b));
      let hi = vmull_high_u8(a, b);
      let lo_r = vrshrn_n_u16::<8>(vrsraq_n_u16::<8>(lo, lo));
      vrshrn_high_n_u16::<8>(lo_r, vrsraq_n_u16::<8>(hi, hi))
    }
  }

  #[inline(always)]
  unsafe fn mul_div_255_u8x8(a: uint8x8_t, b: uint8x8_t) -> uint8x8_t {
    // SAFETY: NEON is baseline on aarch64.
    unsafe {
      let prod = vmull_u8(a, b);
      vrshrn_n_u16::<8>(vrsraq_n_u16::<8>(prod, prod))
    }
  }

  #[inline(always)]
  unsafe fn source_over_u8x16(d: uint8x16_t, s: uint8x16_t, alpha_shuf: uint8x16_t) -> uint8x16_t {
    // SAFETY: NEON is baseline on aarch64.
    unsafe {
      let sa = vqtbl1q_u8(s, alpha_shuf);
      let da = vqtbl1q_u8(d, alpha_shuf);
      let inv_sa = vmvnq_u8(sa);
      let over = vqaddq_u8(s, mul_div_255_u8x16(d, inv_sa));
      let src_zero = vceqzq_u8(sa);
      let dst_zero = vceqzq_u8(da);
      vbslq_u8(src_zero, d, vbslq_u8(dst_zero, s, over))
    }
  }

  #[inline(always)]
  unsafe fn expand_4_alphas(alphas: [u8; 4], expand_shuf: uint8x16_t) -> uint8x16_t {
    // SAFETY: NEON is baseline on aarch64.
    unsafe {
      let raw = vreinterpretq_u8_u32(vdupq_n_u32(u32::from_ne_bytes(alphas)));
      vqtbl1q_u8(raw, expand_shuf)
    }
  }

  #[cfg(test)]
  #[inline(always)]
  pub(crate) fn alpha_is_uniform(run: &PixelRun) -> bool {
    // SAFETY: NEON is baseline on aarch64 and the loads stay inside `run`.
    unsafe {
      let p = run.as_ptr();
      let (v0, v1, v2, v3) = (
        vld1q_u8(p),
        vld1q_u8(p.add(16)),
        vld1q_u8(p.add(32)),
        vld1q_u8(p.add(48)),
      );
      let all = vandq_u8(vandq_u8(v0, v1), vandq_u8(v2, v3));
      let any = vorrq_u8(vorrq_u8(v0, v1), vorrq_u8(v2, v3));
      vminvq_u32(vshrq_n_u32::<24>(vreinterpretq_u32_u8(all))) == 0xFF
        || vmaxvq_u32(vshrq_n_u32::<24>(vreinterpretq_u32_u8(any))) == 0
    }
  }

  #[inline(always)]
  pub(crate) fn linear_lut_indices(
    projections: [f32; 4],
    axis_length: f32,
    scale: f32,
    max_index: u32,
  ) -> [u32; 4] {
    // SAFETY: NEON is baseline on aarch64; loads and stores use owned arrays.
    unsafe {
      let projections = vld1q_f32(projections.as_ptr());
      let position = vminq_f32(
        vmaxq_f32(projections, vdupq_n_f32(0.0)),
        vdupq_n_f32(axis_length),
      );
      let rounded = vrndaq_f32(vmulq_n_f32(position, scale));
      let indices = vminq_u32(vcvtq_u32_f32(rounded), vdupq_n_u32(max_index));
      let mut out = [0u32; 4];
      vst1q_u32(out.as_mut_ptr(), indices);
      out
    }
  }

  #[inline(always)]
  pub(crate) fn radial_lut_indices(
    dx2: [f32; 4],
    dy2: f32,
    radius_scale: f32,
    scale: f32,
    max_index: u32,
  ) -> [u32; 4] {
    // SAFETY: NEON is baseline on aarch64; loads and stores use owned arrays.
    unsafe {
      let vdx2 = vld1q_f32(dx2.as_ptr());
      let dist = vmulq_n_f32(vsqrtq_f32(vaddq_f32(vdx2, vdupq_n_f32(dy2))), radius_scale);
      let position = vminq_f32(vmaxq_f32(dist, vdupq_n_f32(0.0)), vdupq_n_f32(radius_scale));
      let rounded = vrndaq_f32(vmulq_n_f32(position, scale));
      let indices = vminq_u32(vcvtq_u32_f32(rounded), vdupq_n_u32(max_index));
      let mut out = [0u32; 4];
      vst1q_u32(out.as_mut_ptr(), indices);
      out
    }
  }

  #[inline(always)]
  pub(crate) fn conic_unit_angles(x: f32, y: [f32; 4]) -> [f32; 4] {
    // SAFETY: NEON is baseline on aarch64; loads and stores use owned arrays.
    unsafe {
      let vx = vdupq_n_f32(x);
      let vy = vld1q_f32(y.as_ptr());
      let x_abs = vabsq_f32(vx);
      let y_abs = vabsq_f32(vy);
      let max = vmaxq_f32(x_abs, y_abs);
      let min = vminq_f32(x_abs, y_abs);
      let zero_max = vceqzq_f32(max);
      let safe_max = vbslq_f32(zero_max, vdupq_n_f32(1.0), max);
      let slope = vdivq_f32(min, safe_max);
      let s = vmulq_f32(slope, slope);
      let p = vaddq_f32(
        vdupq_n_f32(2.476_102e-2),
        vmulq_f32(s, vdupq_n_f32(-7.054_738e-3)),
      );
      let p = vaddq_f32(vdupq_n_f32(-5.185_397e-2), vmulq_f32(s, p));
      let p = vaddq_f32(vdupq_n_f32(1.591_211_7e-1), vmulq_f32(s, p));
      let mut phi = vmulq_f32(slope, p);

      phi = vbslq_f32(
        vcltq_f32(x_abs, y_abs),
        vsubq_f32(vdupq_n_f32(0.25), phi),
        phi,
      );
      if x < 0.0 {
        phi = vsubq_f32(vdupq_n_f32(0.5), phi);
      }
      phi = vbslq_f32(vcltzq_f32(vy), vsubq_f32(vdupq_n_f32(1.0), phi), phi);
      let zero = vdupq_n_f32(0.0);
      phi = vbslq_f32(vcgeq_f32(phi, vdupq_n_f32(1.0)), zero, phi);
      phi = vbslq_f32(zero_max, zero, phi);

      let mut out = [0.0f32; 4];
      vst1q_f32(out.as_mut_ptr(), phi);
      out
    }
  }

  #[inline]
  pub(crate) fn composite_over_row(dst: &mut [[u8; 4]], src: &[[u8; 4]]) {
    let len = dst.len().min(src.len());
    let dst = &mut dst[..len];
    let src = &src[..len];
    let (dst_16, dst_rem) = dst.as_chunks_mut::<16>();
    let (src_16, src_rem) = src.as_chunks::<16>();

    // SAFETY: NEON is baseline on aarch64 and each chunk is 64 bytes (16 RGBA pixels).
    unsafe {
      let alpha_shuf = vld1q_u8(ALPHA_BROADCAST.as_ptr());

      for (d_chunk, s_chunk) in dst_16.iter_mut().zip(src_16) {
        let sp = s_chunk.as_ptr().cast::<u8>();
        let (s0, s1, s2, s3) = (
          vld1q_u8(sp),
          vld1q_u8(sp.add(16)),
          vld1q_u8(sp.add(32)),
          vld1q_u8(sp.add(48)),
        );
        let all = vandq_u8(vandq_u8(s0, s1), vandq_u8(s2, s3));
        let any = vorrq_u8(vorrq_u8(s0, s1), vorrq_u8(s2, s3));
        let dp = d_chunk.as_mut_ptr().cast::<u8>();

        if vminvq_u32(vshrq_n_u32::<24>(vreinterpretq_u32_u8(all))) == 0xFF {
          vst1q_u8(dp, s0);
          vst1q_u8(dp.add(16), s1);
          vst1q_u8(dp.add(32), s2);
          vst1q_u8(dp.add(48), s3);
          continue;
        }
        if vmaxvq_u32(vshrq_n_u32::<24>(vreinterpretq_u32_u8(any))) == 0 {
          continue;
        }

        let (d0, d1, d2, d3) = (
          vld1q_u8(dp),
          vld1q_u8(dp.add(16)),
          vld1q_u8(dp.add(32)),
          vld1q_u8(dp.add(48)),
        );
        vst1q_u8(dp, source_over_u8x16(d0, s0, alpha_shuf));
        vst1q_u8(dp.add(16), source_over_u8x16(d1, s1, alpha_shuf));
        vst1q_u8(dp.add(32), source_over_u8x16(d2, s2, alpha_shuf));
        vst1q_u8(dp.add(48), source_over_u8x16(d3, s3, alpha_shuf));
      }

      let (dst_4, dst_tail) = dst_rem.as_chunks_mut::<4>();
      let (src_4, src_tail) = src_rem.as_chunks::<4>();
      for (d_chunk, s_chunk) in dst_4.iter_mut().zip(src_4) {
        let dp = d_chunk.as_mut_ptr().cast::<u8>();
        let sp = s_chunk.as_ptr().cast::<u8>();
        let d = vld1q_u8(dp);
        let s = vld1q_u8(sp);
        vst1q_u8(dp, source_over_u8x16(d, s, alpha_shuf));
      }
      scalar::composite_over_row(dst_tail, src_tail);
    }
  }

  /// Source-over onto a guaranteed-clear (`[0; 4]`) destination: skips reading `dst` and zeroes
  /// any pixel whose source alpha is 0 so the result matches `composite_over_row` bit-for-bit.
  #[inline]
  pub(crate) fn composite_over_clear_row(dst: &mut [[u8; 4]], src: &[[u8; 4]]) {
    let len = dst.len().min(src.len());
    let dst = &mut dst[..len];
    let src = &src[..len];
    let (dst_16, dst_rem) = dst.as_chunks_mut::<16>();
    let (src_16, src_rem) = src.as_chunks::<16>();

    // SAFETY: NEON is baseline on aarch64 and each chunk is 64 bytes (16 RGBA pixels).
    unsafe {
      let alpha_shuf = vld1q_u8(ALPHA_BROADCAST.as_ptr());

      for (d_chunk, s_chunk) in dst_16.iter_mut().zip(src_16) {
        let sp = s_chunk.as_ptr().cast::<u8>();
        let dp = d_chunk.as_mut_ptr().cast::<u8>();
        let (s0, s1, s2, s3) = (
          vld1q_u8(sp),
          vld1q_u8(sp.add(16)),
          vld1q_u8(sp.add(32)),
          vld1q_u8(sp.add(48)),
        );
        let all = vandq_u8(vandq_u8(s0, s1), vandq_u8(s2, s3));
        if vminvq_u32(vshrq_n_u32::<24>(vreinterpretq_u32_u8(all))) != 0 {
          vst1q_u8(dp, s0);
          vst1q_u8(dp.add(16), s1);
          vst1q_u8(dp.add(32), s2);
          vst1q_u8(dp.add(48), s3);
          continue;
        }
        vst1q_u8(dp, vbicq_u8(s0, vceqzq_u8(vqtbl1q_u8(s0, alpha_shuf))));
        vst1q_u8(
          dp.add(16),
          vbicq_u8(s1, vceqzq_u8(vqtbl1q_u8(s1, alpha_shuf))),
        );
        vst1q_u8(
          dp.add(32),
          vbicq_u8(s2, vceqzq_u8(vqtbl1q_u8(s2, alpha_shuf))),
        );
        vst1q_u8(
          dp.add(48),
          vbicq_u8(s3, vceqzq_u8(vqtbl1q_u8(s3, alpha_shuf))),
        );
      }

      let (dst_4, dst_tail) = dst_rem.as_chunks_mut::<4>();
      let (src_4, src_tail) = src_rem.as_chunks::<4>();
      for (d_chunk, s_chunk) in dst_4.iter_mut().zip(src_4) {
        let s = vld1q_u8(s_chunk.as_ptr().cast::<u8>());
        vst1q_u8(
          d_chunk.as_mut_ptr().cast::<u8>(),
          vbicq_u8(s, vceqzq_u8(vqtbl1q_u8(s, alpha_shuf))),
        );
      }
      scalar::composite_over_clear_row(dst_tail, src_tail);
    }
  }

  #[inline]
  pub(crate) fn composite_scaled_over_row(dst: &mut [[u8; 4]], src: &[[u8; 4]], alpha: u8) {
    if alpha == 0 {
      return;
    }
    if alpha == u8::MAX {
      composite_over_row(dst, src);
      return;
    }

    let len = dst.len().min(src.len());
    let dst = &mut dst[..len];
    let src = &src[..len];
    let (dst_16, dst_rem) = dst.as_chunks_mut::<16>();
    let (src_16, src_rem) = src.as_chunks::<16>();

    // SAFETY: NEON is baseline on aarch64 and each chunk is 64 bytes (16 RGBA pixels).
    unsafe {
      let alpha_shuf = vld1q_u8(ALPHA_BROADCAST.as_ptr());
      let v_alpha = vdupq_n_u8(alpha);

      for (d_chunk, s_chunk) in dst_16.iter_mut().zip(src_16) {
        let sp = s_chunk.as_ptr().cast::<u8>();
        let (s0, s1, s2, s3) = (
          vld1q_u8(sp),
          vld1q_u8(sp.add(16)),
          vld1q_u8(sp.add(32)),
          vld1q_u8(sp.add(48)),
        );
        let any = vorrq_u8(vorrq_u8(s0, s1), vorrq_u8(s2, s3));
        if vmaxvq_u32(vshrq_n_u32::<24>(vreinterpretq_u32_u8(any))) == 0 {
          continue;
        }

        let dp = d_chunk.as_mut_ptr().cast::<u8>();
        let (d0, d1, d2, d3) = (
          vld1q_u8(dp),
          vld1q_u8(dp.add(16)),
          vld1q_u8(dp.add(32)),
          vld1q_u8(dp.add(48)),
        );
        let s0 = mul_div_255_u8x16(s0, v_alpha);
        let s1 = mul_div_255_u8x16(s1, v_alpha);
        let s2 = mul_div_255_u8x16(s2, v_alpha);
        let s3 = mul_div_255_u8x16(s3, v_alpha);
        vst1q_u8(dp, source_over_u8x16(d0, s0, alpha_shuf));
        vst1q_u8(dp.add(16), source_over_u8x16(d1, s1, alpha_shuf));
        vst1q_u8(dp.add(32), source_over_u8x16(d2, s2, alpha_shuf));
        vst1q_u8(dp.add(48), source_over_u8x16(d3, s3, alpha_shuf));
      }

      let (dst_4, dst_tail) = dst_rem.as_chunks_mut::<4>();
      let (src_4, src_tail) = src_rem.as_chunks::<4>();
      for (d_chunk, s_chunk) in dst_4.iter_mut().zip(src_4) {
        let dp = d_chunk.as_mut_ptr().cast::<u8>();
        let sp = s_chunk.as_ptr().cast::<u8>();
        let d = vld1q_u8(dp);
        let s = mul_div_255_u8x16(vld1q_u8(sp), v_alpha);
        vst1q_u8(dp, source_over_u8x16(d, s, alpha_shuf));
      }
      scalar::composite_scaled_over_row(dst_tail, src_tail, alpha);
    }
  }

  #[inline]
  pub(crate) fn blend_repeated_premultiplied(dst: &mut [[u8; 4]], color: [u8; 4]) {
    let alpha = color[3];
    if alpha == 0 {
      return;
    }
    if alpha == u8::MAX {
      dst.fill(color);
      return;
    }

    let inv_alpha = u8::MAX - alpha;
    let (dst_16, dst_rem) = dst.as_chunks_mut::<16>();

    // SAFETY: NEON is baseline on aarch64 and each chunk is 64 bytes.
    unsafe {
      let alpha_shuf = vld1q_u8(ALPHA_BROADCAST.as_ptr());
      let v_color = vreinterpretq_u8_u32(vdupq_n_u32(u32::from_ne_bytes(color)));
      let v_inv = vdupq_n_u8(inv_alpha);

      #[inline(always)]
      unsafe fn over_const(
        d: uint8x16_t,
        v_color: uint8x16_t,
        v_inv: uint8x16_t,
        alpha_shuf: uint8x16_t,
      ) -> uint8x16_t {
        // SAFETY: NEON is baseline on aarch64.
        unsafe {
          let dst_zero = vceqzq_u8(vqtbl1q_u8(d, alpha_shuf));
          let over = vqaddq_u8(v_color, mul_div_255_u8x16(d, v_inv));
          vbslq_u8(dst_zero, v_color, over)
        }
      }

      for d_chunk in dst_16 {
        let dp = d_chunk.as_mut_ptr().cast::<u8>();
        let (d0, d1, d2, d3) = (
          vld1q_u8(dp),
          vld1q_u8(dp.add(16)),
          vld1q_u8(dp.add(32)),
          vld1q_u8(dp.add(48)),
        );
        vst1q_u8(dp, over_const(d0, v_color, v_inv, alpha_shuf));
        vst1q_u8(dp.add(16), over_const(d1, v_color, v_inv, alpha_shuf));
        vst1q_u8(dp.add(32), over_const(d2, v_color, v_inv, alpha_shuf));
        vst1q_u8(dp.add(48), over_const(d3, v_color, v_inv, alpha_shuf));
      }

      let (dst_4, dst_tail) = dst_rem.as_chunks_mut::<4>();
      for d_chunk in dst_4 {
        let dp = d_chunk.as_mut_ptr().cast::<u8>();
        let d = vld1q_u8(dp);
        vst1q_u8(dp, over_const(d, v_color, v_inv, alpha_shuf));
      }
      scalar::blend_repeated_premultiplied(dst_tail, color);
    }
  }

  #[inline(always)]
  pub(crate) fn constant_run_over(dst: &mut [[u8; 4]; 8], mask: &[u8; 8], color: [u8; 4]) {
    // SAFETY: NEON is baseline on aarch64 and `dst` holds 32 bytes.
    unsafe {
      let alpha_shuf = vld1q_u8(ALPHA_BROADCAST.as_ptr());
      let expand_shuf = vld1q_u8(MASK_EXPAND.as_ptr());
      let v_color = vreinterpretq_u8_u32(vdupq_n_u32(u32::from_ne_bytes(color)));
      let m0 = expand_4_alphas([mask[0], mask[1], mask[2], mask[3]], expand_shuf);
      let m1 = expand_4_alphas([mask[4], mask[5], mask[6], mask[7]], expand_shuf);
      let s0 = mul_div_255_u8x16(v_color, m0);
      let s1 = mul_div_255_u8x16(v_color, m1);
      let dp = dst.as_mut_ptr().cast::<u8>();
      let d0 = vld1q_u8(dp);
      let d1 = vld1q_u8(dp.add(16));
      vst1q_u8(dp, source_over_u8x16(d0, s0, alpha_shuf));
      vst1q_u8(dp.add(16), source_over_u8x16(d1, s1, alpha_shuf));
    }
  }

  #[inline(always)]
  pub(crate) fn constant_clipped_run_over(
    dst: &mut [[u8; 4]; 8],
    mask: &[u8; 8],
    clip: &[u8; 8],
    color: [u8; 4],
  ) {
    // SAFETY: NEON is baseline on aarch64 and `dst` holds 32 bytes.
    unsafe {
      let alpha_shuf = vld1q_u8(ALPHA_BROADCAST.as_ptr());
      let expand_shuf = vld1q_u8(MASK_EXPAND.as_ptr());
      let v_color = vreinterpretq_u8_u32(vdupq_n_u32(u32::from_ne_bytes(color)));
      let m0 = expand_4_alphas([mask[0], mask[1], mask[2], mask[3]], expand_shuf);
      let m1 = expand_4_alphas([mask[4], mask[5], mask[6], mask[7]], expand_shuf);
      let c0 = expand_4_alphas([clip[0], clip[1], clip[2], clip[3]], expand_shuf);
      let c1 = expand_4_alphas([clip[4], clip[5], clip[6], clip[7]], expand_shuf);
      let s0 = mul_div_255_u8x16(mul_div_255_u8x16(v_color, m0), c0);
      let s1 = mul_div_255_u8x16(mul_div_255_u8x16(v_color, m1), c1);
      let dp = dst.as_mut_ptr().cast::<u8>();
      let d0 = vld1q_u8(dp);
      let d1 = vld1q_u8(dp.add(16));
      vst1q_u8(dp, source_over_u8x16(d0, s0, alpha_shuf));
      vst1q_u8(dp.add(16), source_over_u8x16(d1, s1, alpha_shuf));
    }
  }

  #[inline(always)]
  pub(crate) fn blend_masked_over_run(
    dst: &mut [[u8; 4]; 8],
    src: &[[u8; 4]; 8],
    alphas: &[u8; 8],
  ) {
    // SAFETY: NEON is baseline on aarch64 and `dst`/`src` hold 32 bytes.
    unsafe {
      let alpha_shuf = vld1q_u8(ALPHA_BROADCAST.as_ptr());
      let expand_shuf = vld1q_u8(MASK_EXPAND.as_ptr());
      let m0 = expand_4_alphas([alphas[0], alphas[1], alphas[2], alphas[3]], expand_shuf);
      let m1 = expand_4_alphas([alphas[4], alphas[5], alphas[6], alphas[7]], expand_shuf);
      let sp = src.as_ptr().cast::<u8>();
      let dp = dst.as_mut_ptr().cast::<u8>();
      let s0 = mul_div_255_u8x16(vld1q_u8(sp), m0);
      let s1 = mul_div_255_u8x16(vld1q_u8(sp.add(16)), m1);
      let d0 = vld1q_u8(dp);
      let d1 = vld1q_u8(dp.add(16));
      vst1q_u8(dp, source_over_u8x16(d0, s0, alpha_shuf));
      vst1q_u8(dp.add(16), source_over_u8x16(d1, s1, alpha_shuf));
    }
  }

  #[inline]
  pub(crate) fn intersect_bytes(dst: &mut [u8], rhs: &[u8]) {
    let len = dst.len().min(rhs.len());
    let (dst_16, dst_rem) = dst[..len].as_chunks_mut::<16>();
    let (rhs_16, rhs_rem) = rhs[..len].as_chunks::<16>();

    // SAFETY: NEON is baseline on aarch64 and each chunk is 16 or 8 bytes.
    unsafe {
      for (d, r) in dst_16.iter_mut().zip(rhs_16) {
        let dp = d.as_mut_ptr();
        let dv = vld1q_u8(dp);
        let rv = vld1q_u8(r.as_ptr());
        vst1q_u8(dp, mul_div_255_u8x16(dv, rv));
      }
      let (dst_8, dst_tail) = dst_rem.as_chunks_mut::<8>();
      let (rhs_8, rhs_tail) = rhs_rem.as_chunks::<8>();
      for (d, r) in dst_8.iter_mut().zip(rhs_8) {
        let dp = d.as_mut_ptr();
        vst1_u8(dp, mul_div_255_u8x8(vld1_u8(dp), vld1_u8(r.as_ptr())));
      }
      scalar::intersect_bytes(dst_tail, rhs_tail);
    }
  }

  #[inline]
  pub(crate) fn intersect_bytes_into(dst: &mut [u8], lhs: &[u8], rhs: &[u8]) {
    let len = dst.len().min(lhs.len()).min(rhs.len());
    let (dst_16, dst_rem) = dst[..len].as_chunks_mut::<16>();
    let (lhs_16, lhs_rem) = lhs[..len].as_chunks::<16>();
    let (rhs_16, rhs_rem) = rhs[..len].as_chunks::<16>();

    // SAFETY: NEON is baseline on aarch64 and each chunk is 16 or 8 bytes.
    unsafe {
      for ((d, l), r) in dst_16.iter_mut().zip(lhs_16).zip(rhs_16) {
        let lv = vld1q_u8(l.as_ptr());
        let rv = vld1q_u8(r.as_ptr());
        vst1q_u8(d.as_mut_ptr(), mul_div_255_u8x16(lv, rv));
      }
      let (dst_8, dst_tail) = dst_rem.as_chunks_mut::<8>();
      let (lhs_8, lhs_tail) = lhs_rem.as_chunks::<8>();
      let (rhs_8, rhs_tail) = rhs_rem.as_chunks::<8>();
      for ((d, l), r) in dst_8.iter_mut().zip(lhs_8).zip(rhs_8) {
        vst1_u8(
          d.as_mut_ptr(),
          mul_div_255_u8x8(vld1_u8(l.as_ptr()), vld1_u8(r.as_ptr())),
        );
      }
      scalar::intersect_bytes_into(dst_tail, lhs_tail, rhs_tail);
    }
  }

  #[inline]
  pub(crate) fn attenuate_bytes(dst: &mut [u8], mask: &[u8]) {
    let len = dst.len().min(mask.len());
    let (dst_16, dst_rem) = dst[..len].as_chunks_mut::<16>();
    let (mask_16, mask_rem) = mask[..len].as_chunks::<16>();

    // SAFETY: NEON is baseline on aarch64 and each chunk is 16 or 8 bytes.
    unsafe {
      for (d, m) in dst_16.iter_mut().zip(mask_16) {
        let mv = vld1q_u8(m.as_ptr());
        if vmaxvq_u8(mv) == 0 {
          continue;
        }
        let dp = d.as_mut_ptr();
        let dv = vld1q_u8(dp);
        vst1q_u8(dp, mul_div_255_u8x16(dv, vmvnq_u8(mv)));
      }
      let (dst_8, dst_tail) = dst_rem.as_chunks_mut::<8>();
      let (mask_8, mask_tail) = mask_rem.as_chunks::<8>();
      for (d, m) in dst_8.iter_mut().zip(mask_8) {
        let dp = d.as_mut_ptr();
        let mv = vld1_u8(m.as_ptr());
        vst1_u8(dp, mul_div_255_u8x8(vld1_u8(dp), vmvn_u8(mv)));
      }
      scalar::attenuate_bytes(dst_tail, mask_tail);
    }
  }

  #[inline]
  pub(crate) fn union_bytes(dst: &mut [u8], rhs: &[u8]) {
    let len = dst.len().min(rhs.len());
    let (dst_16, dst_rem) = dst[..len].as_chunks_mut::<16>();
    let (rhs_16, rhs_rem) = rhs[..len].as_chunks::<16>();

    // SAFETY: NEON is baseline on aarch64 and each chunk is 16 or 8 bytes.
    unsafe {
      for (d, r) in dst_16.iter_mut().zip(rhs_16) {
        let dp = d.as_mut_ptr();
        let dv = vld1q_u8(dp);
        let rv = vld1q_u8(r.as_ptr());
        let prod = mul_div_255_u8x16(dv, rv);
        vst1q_u8(dp, vaddq_u8(dv, vsubq_u8(rv, prod)));
      }
      let (dst_8, dst_tail) = dst_rem.as_chunks_mut::<8>();
      let (rhs_8, rhs_tail) = rhs_rem.as_chunks::<8>();
      for (d, r) in dst_8.iter_mut().zip(rhs_8) {
        let dp = d.as_mut_ptr();
        let dv = vld1_u8(dp);
        let rv = vld1_u8(r.as_ptr());
        let prod = mul_div_255_u8x8(dv, rv);
        vst1_u8(dp, vadd_u8(dv, vsub_u8(rv, prod)));
      }
      scalar::union_bytes(dst_tail, rhs_tail);
    }
  }

  pub(crate) fn scale_pixels_by_alphas(pixels: &mut [[u8; 4]], alphas: &[u8]) {
    let len = pixels.len().min(alphas.len());
    let (px_4, px_tail) = pixels[..len].as_chunks_mut::<4>();
    let (al_4, al_tail) = alphas[..len].as_chunks::<4>();

    // SAFETY: NEON is baseline on aarch64 and each chunk is 16 bytes / 4 alphas.
    unsafe {
      let expand_shuf = vld1q_u8(MASK_EXPAND.as_ptr());
      for (p, a) in px_4.iter_mut().zip(al_4) {
        let dp = p.as_mut_ptr().cast::<u8>();
        let m = expand_4_alphas(*a, expand_shuf);
        vst1q_u8(dp, mul_div_255_u8x16(vld1q_u8(dp), m));
      }
    }
    scalar::scale_pixels_by_alphas(px_tail, al_tail);
  }

  pub(crate) fn extract_alpha_channel(rgba: &[u8], out: &mut [u8]) {
    let (rgba_64, rgba_tail) = rgba.as_chunks::<64>();
    let (out_16, out_tail) = out.as_chunks_mut::<16>();

    // SAFETY: NEON is baseline on aarch64 and each chunk is 64 / 16 bytes.
    unsafe {
      for (dst, src) in out_16.iter_mut().zip(rgba_64) {
        let channels = vld4q_u8(src.as_ptr());
        vst1q_u8(dst.as_mut_ptr(), channels.3);
      }
    }
    scalar::extract_alpha_channel(rgba_tail, out_tail);
  }

  pub(crate) fn extract_scaled_alpha_channel(rgba: &[u8], alpha: u8, out: &mut [u8]) {
    let (rgba_64, rgba_tail) = rgba.as_chunks::<64>();
    let (out_16, out_tail) = out.as_chunks_mut::<16>();

    // SAFETY: NEON is baseline on aarch64 and each chunk is 64 / 16 bytes.
    unsafe {
      let v_alpha = vdupq_n_u8(alpha);
      for (dst, src) in out_16.iter_mut().zip(rgba_64) {
        let channels = vld4q_u8(src.as_ptr());
        vst1q_u8(dst.as_mut_ptr(), mul_div_255_u8x16(channels.3, v_alpha));
      }
    }
    scalar::extract_scaled_alpha_channel(rgba_tail, alpha, out_tail);
  }

  /// Bit-exact NEON demultiplication: for every `c in 0..=255` and `a in 1..=254`,
  /// `0.5 ULP((c * 255) / a) <= (1 / 256) / a << 1 / (2 * a)` and exact half-integers
  /// `(2k + 1) / 2` with `2k + 1 <= 130051 < 2^24` are exact in IEEE 754 `f32`, so
  /// `vrndaq_f32(vdivq_f32(c * 255.0, a))` matches `((c * 510 + a) / (2 * a)) as u8` identically.
  pub(crate) fn demultiply_rgba_in_place(data: &mut [u8]) {
    let (runs, tail) = data.as_chunks_mut::<64>();

    // SAFETY: NEON is baseline on aarch64 and each run is 64 bytes (16 RGBA pixels).
    unsafe {
      let v255 = vdupq_n_f32(255.0);

      #[inline(always)]
      unsafe fn demul_channel(
        c: uint8x16_t,
        a0: float32x4_t,
        a1: float32x4_t,
        a2: float32x4_t,
        a3: float32x4_t,
        v255: float32x4_t,
      ) -> uint8x16_t {
        // SAFETY: NEON is baseline on aarch64.
        unsafe {
          let c_lo = vmovl_u8(vget_low_u8(c));
          let c_hi = vmovl_high_u8(c);
          let f0 = vcvtq_f32_u32(vmovl_u16(vget_low_u16(c_lo)));
          let f1 = vcvtq_f32_u32(vmovl_high_u16(c_lo));
          let f2 = vcvtq_f32_u32(vmovl_u16(vget_low_u16(c_hi)));
          let f3 = vcvtq_f32_u32(vmovl_high_u16(c_hi));

          let q0 = vcvtq_u32_f32(vrndaq_f32(vdivq_f32(vmulq_f32(f0, v255), a0)));
          let q1 = vcvtq_u32_f32(vrndaq_f32(vdivq_f32(vmulq_f32(f1, v255), a1)));
          let q2 = vcvtq_u32_f32(vrndaq_f32(vdivq_f32(vmulq_f32(f2, v255), a2)));
          let q3 = vcvtq_u32_f32(vrndaq_f32(vdivq_f32(vmulq_f32(f3, v255), a3)));

          let u01 = vcombine_u16(vmovn_u32(q0), vmovn_u32(q1));
          let u23 = vcombine_u16(vmovn_u32(q2), vmovn_u32(q3));
          vcombine_u8(vmovn_u16(u01), vmovn_u16(u23))
        }
      }

      for run in runs {
        let p = run.as_mut_ptr();
        let channels = vld4q_u8(p);
        let a = channels.3;
        if vminvq_u8(a) == 0xFF || vmaxvq_u8(a) == 0 {
          continue;
        }

        // Map alpha == 0 to 255 so `(c * 255.0) / 255.0 == c` leaves both alpha == 0 and
        // alpha == 255 pixels unchanged without extra masking.
        let safe_a = vorrq_u8(a, vceqzq_u8(a));
        let a_lo = vmovl_u8(vget_low_u8(safe_a));
        let a_hi = vmovl_high_u8(safe_a);
        let a0 = vcvtq_f32_u32(vmovl_u16(vget_low_u16(a_lo)));
        let a1 = vcvtq_f32_u32(vmovl_high_u16(a_lo));
        let a2 = vcvtq_f32_u32(vmovl_u16(vget_low_u16(a_hi)));
        let a3 = vcvtq_f32_u32(vmovl_high_u16(a_hi));

        let r = demul_channel(channels.0, a0, a1, a2, a3, v255);
        let g = demul_channel(channels.1, a0, a1, a2, a3, v255);
        let b = demul_channel(channels.2, a0, a1, a2, a3, v255);
        vst4q_u8(p, uint8x16x4_t(r, g, b, a));
      }
    }

    tail
      .as_chunks_mut::<4>()
      .0
      .iter_mut()
      .for_each(takumi_core::resources::image_buffer::demultiply_pixel);
  }

  pub(crate) fn strip_alpha_row(rgba: &[u8], rgb: &mut [u8]) {
    let (rgba_64, rgba_tail) = rgba.as_chunks::<64>();
    let (rgb_48, rgb_tail) = rgb.as_chunks_mut::<48>();

    // SAFETY: NEON is baseline on aarch64 and each chunk is 64 / 48 bytes.
    unsafe {
      for (dst, src) in rgb_48.iter_mut().zip(rgba_64) {
        let channels = vld4q_u8(src.as_ptr());
        vst3q_u8(
          dst.as_mut_ptr(),
          uint8x16x3_t(channels.0, channels.1, channels.2),
        );
      }
    }
    scalar::strip_alpha_row(rgba_tail, rgb_tail);
  }
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
pub(crate) mod simd128 {
  use std::arch::wasm32::*;

  use super::{PixelRun, scalar};

  #[inline(always)]
  pub(crate) fn alpha_is_uniform(run: &PixelRun) -> bool {
    // SAFETY: the unaligned loads stay inside `run`.
    unsafe {
      let p = run.as_ptr() as *const v128;
      let (v0, v1, v2, v3) = (
        v128_load(p),
        v128_load(p.add(1)),
        v128_load(p.add(2)),
        v128_load(p.add(3)),
      );
      let all = v128_and(v128_and(v0, v1), v128_and(v2, v3));
      let any = v128_or(v128_or(v0, v1), v128_or(v2, v3));
      u32x4_all_true(u32x4_eq(u32x4_shr(all, 24), u32x4_splat(0xFF)))
        || !v128_any_true(u32x4_shr(any, 24))
    }
  }

  /// `f32x4_nearest` rounds half to even; for non-negative inputs
  /// `trunc + (frac >= 0.5)` equals `f32::round`.
  #[inline(always)]
  pub(crate) fn linear_lut_indices(
    projections: [f32; 4],
    axis_length: f32,
    scale: f32,
    max_index: u32,
  ) -> [u32; 4] {
    // SAFETY: the load and store use owned arrays.
    unsafe {
      let projections = v128_load(projections.as_ptr() as *const v128);
      let position = f32x4_min(
        f32x4_max(projections, f32x4_splat(0.0)),
        f32x4_splat(axis_length),
      );
      let scaled = f32x4_mul(position, f32x4_splat(scale));
      let truncated = f32x4_trunc(scaled);
      let round_up = v128_and(
        f32x4_ge(f32x4_sub(scaled, truncated), f32x4_splat(0.5)),
        f32x4_splat(1.0),
      );
      let indices = u32x4_min(
        u32x4_trunc_sat_f32x4(f32x4_add(truncated, round_up)),
        u32x4_splat(max_index),
      );
      let mut out = [0u32; 4];
      v128_store(out.as_mut_ptr() as *mut v128, indices);
      out
    }
  }

  #[inline(always)]
  pub(crate) fn radial_lut_indices(
    dx2: [f32; 4],
    dy2: f32,
    radius_scale: f32,
    scale: f32,
    max_index: u32,
  ) -> [u32; 4] {
    // SAFETY: loads and stores use owned arrays.
    unsafe {
      let vdx2 = v128_load(dx2.as_ptr() as *const v128);
      let dist = f32x4_mul(
        f32x4_sqrt(f32x4_add(vdx2, f32x4_splat(dy2))),
        f32x4_splat(radius_scale),
      );
      let mut arr = [0.0f32; 4];
      v128_store(arr.as_mut_ptr() as *mut v128, dist);
      linear_lut_indices(arr, radius_scale, scale, max_index)
    }
  }

  pub(crate) use scalar::{
    attenuate_bytes, blend_masked_over_run, blend_repeated_premultiplied, composite_over_clear_row,
    composite_over_row, composite_scaled_over_row, conic_unit_angles, constant_clipped_run_over,
    constant_run_over, extract_alpha_channel, extract_scaled_alpha_channel, intersect_bytes,
    intersect_bytes_into, scale_pixels_by_alphas, strip_alpha_row, union_bytes,
  };
}

#[cfg(target_arch = "x86_64")]
pub(crate) mod sse2 {
  use std::arch::x86_64::*;

  use super::{PixelRun, scalar};

  /// Movemask bits of the alpha byte in each of 4 pixels.
  const ALPHA_LANES: i32 = 0x8888;

  #[inline(always)]
  pub(crate) fn alpha_is_uniform(run: &PixelRun) -> bool {
    // SAFETY: SSE2 is baseline on x86_64 and the unaligned loads stay inside `run`.
    unsafe {
      let p = run.as_ptr() as *const __m128i;
      let (v0, v1, v2, v3) = (
        _mm_loadu_si128(p),
        _mm_loadu_si128(p.add(1)),
        _mm_loadu_si128(p.add(2)),
        _mm_loadu_si128(p.add(3)),
      );
      let all = _mm_and_si128(_mm_and_si128(v0, v1), _mm_and_si128(v2, v3));
      let any = _mm_or_si128(_mm_or_si128(v0, v1), _mm_or_si128(v2, v3));
      let all_opaque = _mm_movemask_epi8(_mm_cmpeq_epi8(all, _mm_set1_epi8(-1))) & ALPHA_LANES;
      let all_clear = _mm_movemask_epi8(_mm_cmpeq_epi8(any, _mm_setzero_si128())) & ALPHA_LANES;
      all_opaque == ALPHA_LANES || all_clear == ALPHA_LANES
    }
  }

  /// SSE2 has no round instruction; for non-negative inputs `trunc + (frac >= 0.5)`
  /// equals `f32::round`.
  #[inline(always)]
  pub(crate) fn linear_lut_indices(
    projections: [f32; 4],
    axis_length: f32,
    scale: f32,
    max_index: u32,
  ) -> [u32; 4] {
    // SAFETY: SSE2 is baseline on x86_64; loads and stores use owned arrays.
    unsafe {
      let projections = _mm_loadu_ps(projections.as_ptr());
      let position = _mm_min_ps(
        _mm_max_ps(projections, _mm_set1_ps(0.0)),
        _mm_set1_ps(axis_length),
      );
      let scaled = _mm_mul_ps(position, _mm_set1_ps(scale));
      let truncated = _mm_cvtepi32_ps(_mm_cvttps_epi32(scaled));
      let round_up = _mm_and_ps(
        _mm_cmpge_ps(_mm_sub_ps(scaled, truncated), _mm_set1_ps(0.5)),
        _mm_set1_ps(1.0),
      );
      let mut rounded = [0i32; 4];
      _mm_storeu_si128(
        rounded.as_mut_ptr().cast(),
        _mm_cvttps_epi32(_mm_add_ps(truncated, round_up)),
      );
      rounded.map(|value| (value as u32).min(max_index))
    }
  }

  #[inline(always)]
  pub(crate) fn radial_lut_indices(
    dx2: [f32; 4],
    dy2: f32,
    radius_scale: f32,
    scale: f32,
    max_index: u32,
  ) -> [u32; 4] {
    // SAFETY: SSE2 is baseline on x86_64; loads and stores use owned arrays.
    unsafe {
      let vdx2 = _mm_loadu_ps(dx2.as_ptr());
      let dist = _mm_mul_ps(
        _mm_sqrt_ps(_mm_add_ps(vdx2, _mm_set1_ps(dy2))),
        _mm_set1_ps(radius_scale),
      );
      let mut arr = [0.0f32; 4];
      _mm_storeu_ps(arr.as_mut_ptr(), dist);
      linear_lut_indices(arr, radius_scale, scale, max_index)
    }
  }

  pub(crate) use scalar::{
    attenuate_bytes, blend_masked_over_run, blend_repeated_premultiplied, composite_over_clear_row,
    composite_over_row, composite_scaled_over_row, conic_unit_angles, constant_clipped_run_over,
    constant_run_over, extract_alpha_channel, extract_scaled_alpha_channel, intersect_bytes,
    intersect_bytes_into, scale_pixels_by_alphas, strip_alpha_row, union_bytes,
  };
}

#[cfg(target_arch = "x86_64")]
pub(crate) mod avx2 {
  use std::arch::{is_x86_feature_detected, x86_64::*};

  use super::{PixelRun, edit_runs_unless};

  /// Movemask bits of the alpha byte in each of 8 pixels.
  const ALPHA_LANES: u32 = 0x8888_8888;

  /// Proof of AVX2 support; only [`Avx2::detect`] constructs it.
  #[derive(Clone, Copy)]
  pub(crate) struct Avx2(());

  impl Avx2 {
    pub(crate) fn detect() -> Option<Self> {
      is_x86_feature_detected!("avx2").then_some(Self(()))
    }

    pub(crate) fn edit_mixed_alpha_runs(self, pixels: &mut [u8], edit: impl FnMut(&mut [[u8; 4]])) {
      // SAFETY: `self` exists only after AVX2 was detected.
      unsafe { edit_mixed_alpha_runs(pixels, edit) }
    }
  }

  #[target_feature(enable = "avx2")]
  fn edit_mixed_alpha_runs(pixels: &mut [u8], edit: impl FnMut(&mut [[u8; 4]])) {
    edit_runs_unless(pixels, edit, |run| alpha_is_uniform(run));
  }

  #[target_feature(enable = "avx2")]
  #[inline]
  pub(super) fn alpha_is_uniform(run: &PixelRun) -> bool {
    // SAFETY: the unaligned loads stay inside `run`.
    unsafe {
      let p = run.as_ptr() as *const __m256i;
      let (v0, v1) = (_mm256_loadu_si256(p), _mm256_loadu_si256(p.add(1)));
      let all = _mm256_and_si256(v0, v1);
      let any = _mm256_or_si256(v0, v1);
      let all_opaque = _mm256_movemask_epi8(_mm256_cmpeq_epi8(all, _mm256_set1_epi8(-1))) as u32;
      let all_clear = _mm256_movemask_epi8(_mm256_cmpeq_epi8(any, _mm256_setzero_si256())) as u32;
      all_opaque & ALPHA_LANES == ALPHA_LANES || all_clear & ALPHA_LANES == ALPHA_LANES
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn runs() -> Vec<PixelRun> {
    let mut runs = vec![[0u8; 64], [0xFF; 64]];

    for (fill, salt) in [(0xFF, 37), (0, 53)] {
      let mut rgb_noise = [fill; 64];

      for (i, byte) in rgb_noise.iter_mut().enumerate() {
        if i % 4 != 3 {
          *byte = (i * salt) as u8;
        }
      }

      runs.push(rgb_noise);
    }

    for pixel in 0..16 {
      for alpha in [0u8, 1, 0x80, 0xFE, 0xFF] {
        for fill in [0xFF, 0] {
          let mut run = [fill; 64];
          run[pixel * 4 + 3] = alpha;
          runs.push(run);
        }
      }
    }

    runs
  }

  fn assert_matches_scalar(name: &str, backend: impl Fn(&PixelRun) -> bool) {
    for run in runs() {
      assert_eq!(
        backend(&run),
        scalar::alpha_is_uniform(&run),
        "{name} disagrees with scalar on {run:?}"
      );
    }
  }

  #[cfg(target_arch = "x86_64")]
  impl Avx2 {
    fn alpha_is_uniform(self, run: &PixelRun) -> bool {
      // SAFETY: `self` exists only after AVX2 was detected.
      unsafe { avx2::alpha_is_uniform(run) }
    }
  }

  #[test]
  fn scalar_reference() {
    assert!(scalar::alpha_is_uniform(&[0xFF; 64]));
    assert!(scalar::alpha_is_uniform(&[0; 64]));
    let mut mixed = [0xFF; 64];
    mixed[3] = 0x80;
    assert!(!scalar::alpha_is_uniform(&mixed));
    let mut one_visible = [0; 64];
    one_visible[63] = 1;
    assert!(!scalar::alpha_is_uniform(&one_visible));
  }

  #[test]
  fn baseline_lut_indices_match_scalar() {
    let cases = [
      [0.0f32, -3.5, 12.49999, 12.5],
      [12.500001, 4299.9, 4300.0, 9999.0],
      [0.49999997, 0.5, 1.5, 2.5],
      [1e-3, 2149.5, 3.4999998, 1234.5678],
    ];

    for projections in cases {
      assert_eq!(
        baseline::linear_lut_indices(projections, 4300.0, 4095.0 / 4300.0, 4095),
        scalar::linear_lut_indices(projections, 4300.0, 4095.0 / 4300.0, 4095),
        "{projections:?}"
      );
    }

    assert_eq!(
      baseline::linear_lut_indices([0.499_999_97, 0.5, 1.5, 2.5], 8.0, 1.0, 8),
      [0, 1, 2, 3]
    );
    let scale = 1023.0 / 2000.0;

    for step in 0..200_000u32 {
      let base = step as f32 * 0.0100003 - 50.0;
      let projections = [base, base + 0.25, base + 0.5, base + 0.75];
      assert_eq!(
        baseline::linear_lut_indices(projections, 2000.0, scale, 1023),
        scalar::linear_lut_indices(projections, 2000.0, scale, 1023),
        "{projections:?}"
      );
    }
  }

  #[test]
  fn baseline_matches_scalar() {
    assert_matches_scalar("baseline", baseline::alpha_is_uniform);
  }

  #[cfg(target_arch = "x86_64")]
  #[test]
  fn avx2_matches_scalar() {
    if let Some(avx2) = Avx2::detect() {
      assert_matches_scalar("avx2", |run| avx2.alpha_is_uniform(run));
    }
  }

  #[test]
  fn edits_mixed_runs_and_tail() {
    let mut pixels = vec![0xFF; 64 * 3 + 8];
    pixels[64 + 3] = 0x80;
    let mut edited = Vec::new();
    Simd::detect().edit_mixed_alpha_runs(&mut pixels, |run| edited.push(run.len()));
    assert_eq!(edited, [16, 2]);
  }

  fn noisy_pixels(count: usize, salt: u32) -> Vec<[u8; 4]> {
    (0..count)
      .map(|i| {
        let mut h = (i as u32).wrapping_mul(2_654_435_761) ^ salt;
        h ^= h >> 13;
        let alpha = match i % 7 {
          0 => 0,
          1 => 255,
          _ => (h >> 24) as u8,
        };
        [h as u8, (h >> 8) as u8, (h >> 16) as u8, alpha]
      })
      .collect()
  }

  #[test]
  fn baseline_compositors_match_scalar() {
    for count in [0, 1, 3, 4, 7, 8, 15, 16, 17, 33, 64, 97] {
      let dst = noisy_pixels(count, 11);
      let src = noisy_pixels(count, 29);

      let mut expected = dst.clone();
      let mut actual = dst.clone();
      scalar::composite_over_row(&mut expected, &src);
      baseline::composite_over_row(&mut actual, &src);
      assert_eq!(actual, expected, "composite_over_row count={count}");

      let mut expected_clear = vec![[0u8; 4]; count];
      let mut actual_clear = vec![[0u8; 4]; count];
      scalar::composite_over_row(&mut expected_clear, &src);
      baseline::composite_over_clear_row(&mut actual_clear, &src);
      assert_eq!(
        actual_clear, expected_clear,
        "composite_over_clear_row count={count}"
      );

      for alpha in [0u8, 1, 128, 254, 255] {
        let mut expected = dst.clone();
        let mut actual = dst.clone();
        scalar::composite_scaled_over_row(&mut expected, &src, alpha);
        baseline::composite_scaled_over_row(&mut actual, &src, alpha);
        assert_eq!(
          actual, expected,
          "composite_scaled_over_row count={count} alpha={alpha}"
        );
      }

      for color in [[0, 0, 0, 0], [100, 50, 25, 128], [10, 20, 30, 255]] {
        let mut expected = dst.clone();
        let mut actual = dst.clone();
        scalar::blend_repeated_premultiplied(&mut expected, color);
        baseline::blend_repeated_premultiplied(&mut actual, color);
        assert_eq!(
          actual, expected,
          "blend_repeated_premultiplied count={count} color={color:?}"
        );
      }

      let alphas: Vec<u8> = (0..count).map(|i| ((i * 73 + 17) % 256) as u8).collect();
      let mut expected = dst.clone();
      let mut actual = dst.clone();
      scalar::scale_pixels_by_alphas(&mut expected, &alphas);
      baseline::scale_pixels_by_alphas(&mut actual, &alphas);
      assert_eq!(actual, expected, "scale_pixels_by_alphas count={count}");

      let rgba: Vec<u8> = src.iter().flatten().copied().collect();
      let mut expected_a = vec![0u8; count];
      let mut actual_a = vec![0u8; count];
      scalar::extract_alpha_channel(&rgba, &mut expected_a);
      baseline::extract_alpha_channel(&rgba, &mut actual_a);
      assert_eq!(actual_a, expected_a, "extract_alpha_channel count={count}");

      for scale in [0u8, 1, 128, 254, 255] {
        let mut expected_sa = vec![0u8; count];
        let mut actual_sa = vec![0u8; count];
        scalar::extract_scaled_alpha_channel(&rgba, scale, &mut expected_sa);
        baseline::extract_scaled_alpha_channel(&rgba, scale, &mut actual_sa);
        assert_eq!(
          actual_sa, expected_sa,
          "extract_scaled_alpha_channel count={count} scale={scale}"
        );
      }

      let mut expected_rgb = vec![0u8; count * 3];
      let mut actual_rgb = vec![0u8; count * 3];
      scalar::strip_alpha_row(&rgba, &mut expected_rgb);
      baseline::strip_alpha_row(&rgba, &mut actual_rgb);
      assert_eq!(actual_rgb, expected_rgb, "strip_alpha_row count={count}");
    }
  }

  #[test]
  fn baseline_mask_runs_and_bytes_match_scalar() {
    let dst_vec = noisy_pixels(8, 5);
    let src_vec = noisy_pixels(8, 19);
    let dst: [[u8; 4]; 8] = dst_vec.try_into().unwrap();
    let src: [[u8; 4]; 8] = src_vec.try_into().unwrap();
    let mask = [0, 1, 77, 128, 200, 254, 255, 13];
    let clip = [255, 0, 128, 255, 77, 1, 254, 199];

    for color in [[0, 0, 0, 0], [100, 50, 25, 128], [255, 10, 20, 255]] {
      let mut expected = dst;
      let mut actual = dst;
      scalar::constant_run_over(&mut expected, &mask, color);
      baseline::constant_run_over(&mut actual, &mask, color);
      assert_eq!(actual, expected, "constant_run_over {color:?}");

      let mut expected = dst;
      let mut actual = dst;
      scalar::constant_clipped_run_over(&mut expected, &mask, &clip, color);
      baseline::constant_clipped_run_over(&mut actual, &mask, &clip, color);
      assert_eq!(actual, expected, "constant_clipped_run_over {color:?}");
    }

    let mut expected = dst;
    let mut actual = dst;
    scalar::blend_masked_over_run(&mut expected, &src, &mask);
    baseline::blend_masked_over_run(&mut actual, &src, &mask);
    assert_eq!(actual, expected, "blend_masked_over_run");

    for len in [0, 1, 7, 16, 17, 63, 64] {
      let a: Vec<u8> = (0..len).map(|i| ((i * 53 + 7) % 256) as u8).collect();
      let b: Vec<u8> = (0..len).map(|i| ((i * 97 + 19) % 256) as u8).collect();

      let (mut e, mut r) = (a.clone(), a.clone());
      scalar::intersect_bytes(&mut e, &b);
      baseline::intersect_bytes(&mut r, &b);
      assert_eq!(r, e, "intersect_bytes len={len}");

      let mut into_e = vec![0xAA; len];
      let mut into_r = vec![0xAA; len];
      scalar::intersect_bytes_into(&mut into_e, &a, &b);
      baseline::intersect_bytes_into(&mut into_r, &a, &b);
      assert_eq!(into_r, into_e, "intersect_bytes_into len={len}");

      let (mut e, mut r) = (a.clone(), a.clone());
      scalar::attenuate_bytes(&mut e, &b);
      baseline::attenuate_bytes(&mut r, &b);
      assert_eq!(r, e, "attenuate_bytes len={len}");

      let (mut e, mut r) = (a.clone(), a.clone());
      scalar::union_bytes(&mut e, &b);
      baseline::union_bytes(&mut r, &b);
      assert_eq!(r, e, "union_bytes len={len}");
    }
  }

  #[test]
  fn baseline_radial_and_conic_match_scalar() {
    for dy in [-1.5f32, -0.5, 0.0, 0.25, 0.75, 1.2] {
      let dy2 = dy * dy;
      for step in -20..20 {
        let base = step as f32 * 0.13;
        let dx2 = [
          base * base,
          (base + 0.05) * (base + 0.05),
          (base + 0.1) * (base + 0.1),
          (base + 0.15) * (base + 0.15),
        ];
        assert_eq!(
          baseline::radial_lut_indices(dx2, dy2, 400.0, 1023.0 / 400.0, 1023),
          scalar::radial_lut_indices(dx2, dy2, 400.0, 1023.0 / 400.0, 1023),
          "radial dy={dy} dx2={dx2:?}"
        );
      }
    }

    for x in [-10.0f32, -0.5, -0.0, 0.0, 0.5, 10.0] {
      for step in -20..20 {
        let base = step as f32 * 0.37;
        let y = [base, base + 0.25, 0.0, -base];
        let actual = baseline::conic_unit_angles(x, y);
        let expected = scalar::conic_unit_angles(x, y);
        for i in 0..4 {
          assert_eq!(
            actual[i].to_bits(),
            expected[i].to_bits(),
            "conic x={x} y={} actual={} expected={}",
            y[i],
            actual[i],
            expected[i]
          );
        }
      }
    }
  }

  #[test]
  fn demultiply_rgba_in_place_matches_scalar_for_every_channel_alpha_pair() {
    let mut expected = Vec::with_capacity(256 * 256 * 4);
    for alpha in 0..=255u8 {
      for ch in 0..=255u8 {
        expected.extend_from_slice(&[ch, ch.wrapping_add(37), 255 - ch, alpha]);
      }
    }
    let mut actual = expected.clone();
    expected
      .as_chunks_mut::<4>()
      .0
      .iter_mut()
      .for_each(takumi_core::resources::image_buffer::demultiply_pixel);
    Simd::detect().demultiply_rgba_in_place(&mut actual);
    assert_eq!(actual, expected);
  }
}
