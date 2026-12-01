use crate::{div_255, mul_div_255, resources::image_buffer::premultiply_pixel, style::BlendMode};

/// A unit-range value as a byte, rounded half up and saturating, with NaN as 0, as Skia's lowp
/// `from_float` turns a paint value into a byte.
#[inline(always)]
pub(crate) fn unorm_to_byte(value: f32) -> u8 {
  (value * 255.0 + 0.5) as u8
}

/// A unit-range value as a byte, rounded with ties to even and saturating, with NaN as 0, as
/// Skia's highp `to_unorm` stores a pixel on the SIMD targets Chrome ships, where `round` is
/// `_mm_cvtps_epi32` or `vcvtnq_u32_f32`.
#[inline(always)]
pub(crate) fn unorm_to_stored_byte(value: f32) -> u8 {
  (value * 255.0).round_ties_even() as u8
}

#[inline(always)]
fn composited_alpha(bottom_alpha: u8, top_alpha: u8) -> u32 {
  u32::from(top_alpha) + u32::from(bottom_alpha) - u32::from(mul_div_255(bottom_alpha, top_alpha))
}

#[inline(always)]
fn blend_plus_lighter(bottom: &mut [u8; 4], top: [u8; 4]) {
  let result_alpha = top[3].saturating_add(bottom[3]);
  if result_alpha == 0 {
    return;
  }

  for i in 0..3 {
    let top_premul = mul_div_255(top[i], top[3]);
    let bottom_premul = mul_div_255(bottom[i], bottom[3]);
    bottom[i] = top_premul.saturating_add(bottom_premul);
  }

  bottom[3] = result_alpha;
}

/// Blends straight-alpha pixels in `normal`, `plus-lighter`, or `plus-darker`.
pub(crate) fn blend_pixel(bottom: &mut [u8; 4], top: [u8; 4], mode: BlendMode) {
  if top[3] == 0 {
    return;
  }

  let top_alpha = top[3];
  let bottom_alpha = bottom[3];

  if bottom_alpha == 0 {
    *bottom = top;
    return;
  }

  match mode {
    BlendMode::Normal => {
      if top_alpha == 255 {
        *bottom = top;
        return;
      }

      if bottom_alpha == 255 {
        let inverse_alpha = 255 - top_alpha;

        for i in 0..3 {
          bottom[i] = div_255(
            u16::from(top[i]) * u16::from(top_alpha)
              + u16::from(bottom[i]) * u16::from(inverse_alpha),
          );
        }
      } else {
        blend_normal_partial_transparency(bottom, top);
      }
    }
    BlendMode::PlusLighter => {
      blend_plus_lighter(bottom, top);
    }
    _ => {
      blend_with_float(bottom, top, mode);
    }
  }
}

#[inline(always)]
fn blend_normal_partial_transparency(bottom: &mut [u8; 4], top: [u8; 4]) {
  let top_alpha = top[3] as u32;
  let bottom_alpha = bottom[3] as u32;

  let result_alpha = composited_alpha(bottom[3], top[3]);

  if result_alpha == 0 {
    return;
  }

  let inverse_top_alpha = 255 - top_alpha;

  for i in 0..3 {
    let top_premul = top[i] as u32 * top_alpha;
    let bottom_premul = bottom[i] as u32 * bottom_alpha;
    let result_premul = top_premul + ((bottom_premul * inverse_top_alpha + 127) / 255);

    bottom[i] = ((result_premul + result_alpha / 2) / result_alpha).min(255) as u8;
  }

  bottom[3] = result_alpha.min(255) as u8;
}

#[inline(always)]
fn blend_with_float(bottom: &mut [u8; 4], top: [u8; 4], mode: BlendMode) {
  let top_normalized = normalize_rgba(top);
  let bottom_normalized = normalize_rgba(*bottom);

  let result_alpha = top_normalized.alpha + bottom_normalized.alpha * (1.0 - top_normalized.alpha);

  if result_alpha <= 0.0 {
    *bottom = [0; 4];
    return;
  }

  let blended = compute_blend_float(mode, &bottom_normalized, &top_normalized);
  let composited = composite_float(&bottom_normalized, &top_normalized, &blended);

  for (pixel, composited_pixel) in bottom.iter_mut().zip(composited.iter()) {
    *pixel = (composited_pixel / result_alpha * 255.0)
      .round()
      .clamp(0.0, 255.0) as u8;
  }

  bottom[3] = (result_alpha * 255.0).round() as u8;
}

#[derive(Copy, Clone)]
struct NormalizedColor {
  channels: [f32; 3],
  alpha: f32,
}

impl NormalizedColor {
  #[inline(always)]
  fn red(&self) -> f32 {
    self.channels[0]
  }

  #[inline(always)]
  fn green(&self) -> f32 {
    self.channels[1]
  }

  #[inline(always)]
  fn blue(&self) -> f32 {
    self.channels[2]
  }
}

#[inline(always)]
fn normalize_rgba(color: [u8; 4]) -> NormalizedColor {
  const INV_255: f32 = 1.0 / 255.0;
  let [r, g, b, a] = color;
  NormalizedColor {
    channels: [r as f32 * INV_255, g as f32 * INV_255, b as f32 * INV_255],
    alpha: a as f32 * INV_255,
  }
}

#[inline(always)]
fn compute_blend_float(
  mode: BlendMode,
  bottom: &NormalizedColor,
  top: &NormalizedColor,
) -> [f32; 3] {
  match mode {
    BlendMode::PlusDarker => [
      (bottom.red() + top.red() - 1.0).max(0.0),
      (bottom.green() + top.green() - 1.0).max(0.0),
      (bottom.blue() + top.blue() - 1.0).max(0.0),
    ],
    _ => top.channels,
  }
}

#[inline(always)]
fn composite_float(
  bottom: &NormalizedColor,
  top: &NormalizedColor,
  blended: &[f32; 3],
) -> [f32; 3] {
  let inv_top_alpha = 1.0 - top.alpha;
  let inv_bottom_alpha = 1.0 - bottom.alpha;
  let alpha_product = top.alpha * bottom.alpha;

  let mut result = [0.0; 3];
  for i in 0..3 {
    result[i] = inv_top_alpha * bottom.alpha * bottom.channels[i]
      + inv_bottom_alpha * top.alpha * top.channels[i]
      + alpha_product * blended[i];
  }
  result
}

const DEMUL: [f32; 256] = {
  let mut t = [0.0f32; 256];
  let mut i = 1usize;
  while i < 256 {
    t[i] = 255.0 / i as f32;
    i += 1;
  }
  t
};

/// `pixel` scaled by `alpha`, without a branch so a loop over pixels vectorizes.
#[inline(always)]
pub(crate) fn scale_premultiplied_pixel(pixel: [u8; 4], alpha: u8) -> [u8; 4] {
  pixel.map(|channel| mul_div_255(channel, alpha))
}

#[inline(always)]
pub(crate) fn composite_premultiplied_over(dst: &mut [u8; 4], src: [u8; 4]) {
  let src_alpha = src[3];
  if src_alpha == 0 {
    return;
  }

  let dst_alpha = dst[3];
  if src_alpha == u8::MAX || dst_alpha == 0 {
    *dst = src;
    return;
  }

  let inverse_alpha = u8::MAX - src_alpha;
  dst[0] = src[0].saturating_add(mul_div_255(dst[0], inverse_alpha));
  dst[1] = src[1].saturating_add(mul_div_255(dst[1], inverse_alpha));
  dst[2] = src[2].saturating_add(mul_div_255(dst[2], inverse_alpha));
  dst[3] = src_alpha.saturating_add(mul_div_255(dst_alpha, inverse_alpha));
}

#[inline(always)]
pub(crate) fn blend_premultiplied_pixel(dst: &mut [u8; 4], src: [u8; 4], mode: BlendMode) {
  if src[3] == 0 {
    return;
  }

  if mode == BlendMode::Normal {
    composite_premultiplied_over(dst, src);
    return;
  }

  blend_premultiplied_pixel_slow(dst, src, mode);
}

// Outlined so per-pixel loops only inline the normal-mode fast path; keeps one
// copy of the non-normal blend machinery in the binary (wasm size).
#[inline(never)]
fn blend_premultiplied_pixel_slow(dst: &mut [u8; 4], src: [u8; 4], mode: BlendMode) {
  // Blink paints `plus-lighter` as Skia's `kPlus`, a premultiplied sum.
  if mode == BlendMode::PlusLighter {
    for (channel, source) in dst.iter_mut().zip(src) {
      *channel = channel.saturating_add(source);
    }

    return;
  }

  *dst = match mode {
    // Chromium has no `plus-darker`, so it keeps the straight-alpha formula.
    BlendMode::PlusDarker => {
      let mut current = demultiplied(*dst);

      blend_pixel(&mut current, demultiplied(src), mode);
      premultiply_pixel(current)
    }
    _ => highp_blend(*dst, src, mode),
  };
}

/// The `highp` blend stages of Skia's `SkRasterPipeline_opts.h`, on premultiplied bytes loaded as
/// fractions of 255. Approximate, so every platform blends the same: `rcp_fast` is an exact
/// reciprocal and `mad` an unfused multiply and add here, where Skia estimates the reciprocal and
/// fuses the add on CPUs that can, and a half rounds to even, as Skia's SIMD `round` does, where
/// its scalar `round` rounds it up. Skia also runs the 8-bit `lowp` stages instead when a pipeline
/// has them for every stage, which covers multiply, screen, overlay, darken, lighten, difference,
/// exclusion, and hard light, and their integer rounding can land a level away from these stages.
fn highp_blend(dst: [u8; 4], src: [u8; 4], mode: BlendMode) -> [u8; 4] {
  let unit = |pixel: [u8; 4]| pixel.map(|channel| f32::from(channel) * (1.0 / 255.0));
  let [r, g, b, a] = unit(src);
  let [dr, dg, db, da] = unit(dst);
  let inv = |value: f32| 1.0 - value;
  let separable = |s: f32, d: f32, sa: f32, da: f32| match mode {
    BlendMode::Multiply => s * d + (s * inv(da) + d * inv(sa)),
    BlendMode::Screen => (s + d) - s * d,
    BlendMode::Darken => s + d - (s * da).max(d * sa),
    BlendMode::Lighten => s + d - (s * da).min(d * sa),
    BlendMode::Difference => s + d - 2.0 * (s * da).min(d * sa),
    BlendMode::Exclusion => s + d - 2.0 * (s * d),
    BlendMode::HardLight | BlendMode::Overlay => {
      let dark = if mode == BlendMode::HardLight {
        2.0 * s <= sa
      } else {
        2.0 * d <= da
      };

      s * inv(da)
        + d * inv(sa)
        + if dark {
          2.0 * (s * d)
        } else {
          sa * da - 2.0 * ((da - d) * (sa - s))
        }
    }
    BlendMode::ColorBurn => {
      if d == da {
        d + s * inv(da)
      } else if s == 0.0 {
        d * inv(sa)
      } else {
        sa * (da - da.min((da - d) * sa * s.recip())) + s * inv(da) + d * inv(sa)
      }
    }
    BlendMode::ColorDodge => {
      if d == 0.0 {
        s * inv(da)
      } else if s == sa {
        s + d * inv(sa)
      } else {
        sa * da.min((d * sa) * (sa - s).recip()) + s * inv(da) + d * inv(sa)
      }
    }
    BlendMode::SoftLight => {
      let m = if da > 0.0 { d / da } else { 0.0 };
      let s2 = 2.0 * s;
      let m4 = 2.0 * (2.0 * m);
      let dark_src = d * (sa + (s2 - sa) * (1.0 - m));
      let dark_dst = (m4 * m4 + m4) * (m - 1.0) + 7.0 * m;
      let lite_dst = m.sqrt() - m;
      let lite_src = d * sa
        + da
          * (s2 - sa)
          * if 2.0 * (2.0 * d) <= da {
            dark_dst
          } else {
            lite_dst
          };

      s * inv(da) + d * inv(sa) + if s2 <= sa { dark_src } else { lite_src }
    }
    _ => s,
  };
  let blended = match mode {
    BlendMode::Hue | BlendMode::Saturation | BlendMode::Color | BlendMode::Luminosity => {
      non_separable([r, g, b, a], [dr, dg, db, da], mode)
    }
    _ => {
      // `blend_fn` runs the colour formula on alpha too, and `blend_fn2` composites alpha over.
      let alpha = match mode {
        BlendMode::Multiply | BlendMode::Screen => separable(a, da, a, da),
        _ => da * inv(a) + a,
      };

      [
        separable(r, dr, a, da),
        separable(g, dg, a, da),
        separable(b, db, a, da),
        alpha,
      ]
    }
  };

  // `store_8888`'s `to_unorm`: clamped, scaled, and rounded.
  blended.map(|value| (value.clamp(0.0, 1.0) * 255.0).round_ties_even() as u8)
}

/// `highp`'s `hue`, `saturation`, `color`, and `luminosity` stages.
fn non_separable(source: [f32; 4], destination: [f32; 4], mode: BlendMode) -> [f32; 4] {
  let [r, g, b, a] = source;
  let [dr, dg, db, da] = destination;
  let source_rgb = [r, g, b];
  let destination_rgb = [dr, dg, db];
  let scaled = |rgb: [f32; 3], by: f32| rgb.map(|channel| channel * by);
  let mixed = match mode {
    BlendMode::Hue => set_lum(
      set_sat(scaled(source_rgb, a), sat(destination_rgb) * a),
      lum(destination_rgb) * a,
    ),
    BlendMode::Saturation => set_lum(
      set_sat(scaled(destination_rgb, a), sat(source_rgb) * da),
      lum(destination_rgb) * a,
    ),
    BlendMode::Color => set_lum(scaled(source_rgb, da), lum(destination_rgb) * a),
    _ => set_lum(scaled(destination_rgb, a), lum(source_rgb) * da),
  };
  let [red, green, blue] = clip_color(mixed, a * da);
  let inv = |value: f32| 1.0 - value;
  let composite = |s: f32, d: f32, mixed: f32| s * inv(da) + (d * inv(a) + mixed);

  [
    composite(r, dr, red),
    composite(g, dg, green),
    composite(b, db, blue),
    a + (da - a * da),
  ]
}

fn sat([r, g, b]: [f32; 3]) -> f32 {
  r.max(g.max(b)) - r.min(g.min(b))
}

fn lum([r, g, b]: [f32; 3]) -> f32 {
  r * 0.30 + (g * 0.59 + b * 0.11)
}

/// Maps the smallest channel to 0 and the largest to `saturation`, scaling the middle one.
fn set_sat(rgb: [f32; 3], saturation: f32) -> [f32; 3] {
  let [r, g, b] = rgb;
  let min = r.min(g.min(b));
  let range = r.max(g.max(b)) - min;
  let scale = if range == 0.0 {
    0.0
  } else {
    saturation * range.recip()
  };

  rgb.map(|channel| (channel - min) * scale)
}

fn set_lum(rgb: [f32; 3], luminosity: f32) -> [f32; 3] {
  let difference = luminosity - lum(rgb);

  rgb.map(|channel| channel + difference)
}

fn clip_color(rgb: [f32; 3], alpha: f32) -> [f32; 3] {
  let [r, g, b] = rgb;
  let min = r.min(g.min(b));
  let max = r.max(g.max(b));
  let l = lum(rgb);
  let min_scale = l * (l - min).recip();
  let max_scale = (alpha - l) * (max - l).recip();
  let clip_low = min < 0.0 && l != min;
  let clip_high = max > alpha && l != max;

  rgb.map(|mut channel| {
    if clip_low {
      channel = min_scale * (channel - l) + l;
    }

    if clip_high {
      channel = max_scale * (channel - l) + l;
    }

    // Sometimes without this the channel dips just below zero.
    channel.max(0.0)
  })
}

/// Straight alpha from a premultiplied pixel, through the `DEMUL` reciprocal table.
#[inline(always)]
fn demultiplied([red, green, blue, alpha]: [u8; 4]) -> [u8; 4] {
  match alpha {
    0 => [0, 0, 0, 0],
    u8::MAX => [red, green, blue, alpha],
    _ => {
      let inverse = DEMUL[alpha as usize];
      let scale = |channel: u8| (channel as f32 * inverse + 0.5) as u8;

      [scale(red), scale(green), scale(blue), alpha]
    }
  }
}

#[inline(always)]
pub(crate) fn blend_premultiplied_pixel_normal(dst: &mut [u8; 4], src: [u8; 4]) {
  let src_a = src[3];
  if src_a == 0 {
    return;
  }

  if src_a == u8::MAX {
    *dst = src;
    return;
  }

  let inv_src_a = u8::MAX - src_a;
  dst[0] = src[0].saturating_add(mul_div_255(dst[0], inv_src_a));
  dst[1] = src[1].saturating_add(mul_div_255(dst[1], inv_src_a));
  dst[2] = src[2].saturating_add(mul_div_255(dst[2], inv_src_a));
  dst[3] = src_a.saturating_add(mul_div_255(dst[3], inv_src_a));
}

pub(crate) fn composite_premultiplied_over_span(dst: &mut [[u8; 4]], pixels: &[[u8; 4]]) {
  for (dst_pixel, src_pixel) in dst.iter_mut().zip(pixels) {
    let src_a = src_pixel[3];
    let inv_src_a = u8::MAX - src_a;
    dst_pixel[0] = src_pixel[0].saturating_add(mul_div_255(dst_pixel[0], inv_src_a));
    dst_pixel[1] = src_pixel[1].saturating_add(mul_div_255(dst_pixel[1], inv_src_a));
    dst_pixel[2] = src_pixel[2].saturating_add(mul_div_255(dst_pixel[2], inv_src_a));
    dst_pixel[3] = src_a.saturating_add(mul_div_255(dst_pixel[3], inv_src_a));
  }
}

pub(crate) fn blend_repeated_premultiplied_pixel(dst: &mut [[u8; 4]], pixel: [u8; 4]) {
  for dst_pixel in dst {
    blend_premultiplied_pixel_normal(dst_pixel, pixel);
  }
}

pub(crate) fn composite_repeated_premultiplied_pixel_normal(dst: &mut [[u8; 4]], pixel: [u8; 4]) {
  let alpha = pixel[3];
  if alpha == 0 {
    return;
  }

  if alpha == u8::MAX {
    dst.fill(pixel);
  } else {
    blend_repeated_premultiplied_pixel(dst, pixel);
  }
}

#[cfg(test)]
mod tests {

  use crate::{
    blend::{blend_pixel, blend_premultiplied_pixel, composite_premultiplied_over},
    resources::image_buffer::composite_premultiplied_over_row,
    style::BlendMode,
  };

  /// Premultiplied pixels with alpha, red, and green from `levels`, and blue at half the alpha.
  fn premultiplied_samples(levels: &[u8]) -> Vec<[u8; 4]> {
    let mut samples = Vec::new();

    for &alpha in levels {
      for &red in levels.iter().filter(|&&red| red <= alpha) {
        for &green in levels.iter().filter(|&&green| green <= alpha) {
          samples.push([red, green, alpha / 2, alpha]);
        }
      }
    }

    samples
  }

  /// The W3C compositing formula in doubles, on straight colors.
  fn compositing_reference(dst: [u8; 4], src: [u8; 4], mode: BlendMode) -> [u8; 4] {
    let lum = |[r, g, b]: [f64; 3]| 0.3 * r + 0.59 * g + 0.11 * b;
    let sat = |c: [f64; 3]| c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2]);
    let clip = |c: [f64; 3]| {
      let l = lum(c);
      let n = c[0].min(c[1]).min(c[2]);
      let x = c[0].max(c[1]).max(c[2]);

      c.map(|mut channel| {
        if n < 0.0 {
          channel = l + (channel - l) * l / (l - n);
        }
        if x > 1.0 {
          channel = l + (channel - l) * (1.0 - l) / (x - l);
        }
        channel
      })
    };
    let set_lum = |c: [f64; 3], l: f64| {
      let d = l - lum(c);

      clip(c.map(|channel| channel + d))
    };
    let set_sat = |c: [f64; 3], s: f64| {
      let n = c[0].min(c[1]).min(c[2]);
      let range = sat(c);

      c.map(|channel| {
        if range > 0.0 {
          (channel - n) * s / range
        } else {
          0.0
        }
      })
    };
    let alpha = |pixel: [u8; 4]| f64::from(pixel[3]) / 255.0;
    let straight = |pixel: [u8; 4]| {
      let a = f64::from(pixel[3]);

      [0, 1, 2].map(|channel| {
        if a > 0.0 {
          f64::from(pixel[channel]) / a
        } else {
          0.0
        }
      })
    };
    let sa = alpha(src);
    let da = alpha(dst);
    let cs = straight(src);
    let cb = straight(dst);
    let hard_light = |cb: f64, cs: f64| {
      if cs <= 0.5 {
        cb * 2.0 * cs
      } else {
        let screened = 2.0 * cs - 1.0;

        cb + screened - cb * screened
      }
    };
    let separable = |cb: f64, cs: f64| match mode {
      BlendMode::Multiply => cb * cs,
      BlendMode::Screen => cb + cs - cb * cs,
      BlendMode::Overlay => hard_light(cs, cb),
      BlendMode::Darken => cb.min(cs),
      BlendMode::Lighten => cb.max(cs),
      BlendMode::ColorDodge => {
        if cb == 0.0 {
          0.0
        } else if cs == 1.0 {
          1.0
        } else {
          (cb / (1.0 - cs)).min(1.0)
        }
      }
      BlendMode::ColorBurn => {
        if cb == 1.0 {
          1.0
        } else if cs == 0.0 {
          0.0
        } else {
          1.0 - ((1.0 - cb) / cs).min(1.0)
        }
      }
      BlendMode::HardLight => hard_light(cb, cs),
      BlendMode::SoftLight => {
        if cs <= 0.5 {
          cb - (1.0 - 2.0 * cs) * cb * (1.0 - cb)
        } else {
          let d = if cb <= 0.25 {
            ((16.0 * cb - 12.0) * cb + 4.0) * cb
          } else {
            cb.sqrt()
          };

          cb + (2.0 * cs - 1.0) * (d - cb)
        }
      }
      BlendMode::Difference => (cb - cs).abs(),
      _ => cb + cs - 2.0 * cb * cs,
    };
    let blended = match mode {
      BlendMode::Hue => set_lum(set_sat(cs, sat(cb)), lum(cb)),
      BlendMode::Saturation => set_lum(set_sat(cb, sat(cs)), lum(cb)),
      BlendMode::Color => set_lum(cs, lum(cb)),
      BlendMode::Luminosity => set_lum(cb, lum(cs)),
      _ => [0, 1, 2].map(|index| separable(cb[index], cs[index])),
    };
    let channel = |index: usize| {
      (1.0 - da) * sa * cs[index] + (1.0 - sa) * da * cb[index] + sa * da * blended[index]
    };

    [channel(0), channel(1), channel(2), sa + da - sa * da]
      .map(|value| (value.clamp(0.0, 1.0) * 255.0).round() as u8)
  }

  /// Skia's stages match the formula on every sample, and within a level for the non-separable
  /// modes, whose `clip_color` runs on premultiplied floats.
  #[test]
  fn non_normal_modes_follow_the_compositing_formula() {
    let mut samples = premultiplied_samples(&[0, 1, 32, 77, 128, 200, 254, 255]);

    samples.extend([
      [0, 0, 255, 255],
      [255, 255, 0, 255],
      [0, 0, 128, 128],
      [128, 128, 0, 128],
    ]);

    let modes = [
      (BlendMode::Multiply, 0),
      (BlendMode::Screen, 0),
      (BlendMode::Overlay, 0),
      (BlendMode::Darken, 0),
      (BlendMode::Lighten, 0),
      (BlendMode::ColorDodge, 0),
      (BlendMode::ColorBurn, 0),
      (BlendMode::HardLight, 0),
      (BlendMode::SoftLight, 0),
      (BlendMode::Difference, 0),
      (BlendMode::Exclusion, 0),
      (BlendMode::Hue, 1),
      (BlendMode::Saturation, 1),
      (BlendMode::Color, 1),
      (BlendMode::Luminosity, 1),
    ];

    for (mode, tolerance) in modes {
      for &src in &samples {
        for &dst in &samples {
          let mut actual = dst;

          blend_premultiplied_pixel(&mut actual, src, mode);

          let expected = compositing_reference(dst, src, mode);
          let off = actual
            .iter()
            .zip(expected)
            .map(|(&actual, expected)| actual.abs_diff(expected))
            .max();

          assert!(
            off <= Some(tolerance),
            "{mode:?}: {src:?} over {dst:?} gave {actual:?}, the formula {expected:?}"
          );
        }
      }
    }
  }

  #[test]
  fn multiply_keeps_a_dark_level_under_a_translucent_source() {
    let mut dst = [1, 0, 0, 255];

    blend_premultiplied_pixel(&mut dst, [32, 0, 0, 128], BlendMode::Multiply);

    assert_eq!(dst, [1, 0, 0, 255]);
  }

  #[test]
  fn plus_lighter_adds_translucent_premultiplied_pixels() {
    let mut dst = [64, 64, 64, 64];

    blend_premultiplied_pixel(&mut dst, [64, 64, 64, 64], BlendMode::PlusLighter);

    assert_eq!(dst, [128, 128, 128, 128]);
  }

  #[test]
  fn the_row_compositor_matches_the_pixel_one_for_every_input() {
    let samples = [0, 1, 2, 77, 128, 200, 254, 255];

    for src_alpha in 0..=u8::MAX {
      for dst_alpha in 0..=u8::MAX {
        for &src_red in &samples {
          for &dst_red in &samples {
            let src = [src_red, src_alpha / 2, 255, src_alpha];
            let mut expected = [dst_red, dst_alpha / 3, 0, dst_alpha];
            let mut actual = [expected];

            composite_premultiplied_over(&mut expected, src);
            composite_premultiplied_over_row(&mut actual, &[src]);
            assert_eq!(
              actual[0],
              expected,
              "{src:?} over {:?}",
              [dst_red, dst_alpha]
            );
          }
        }
      }
    }
  }

  // https://github.com/kane50613/takumi/issues/447
  #[test]
  fn plus_lighter_issue_447() {
    let mut bottom = [0xF5, 0xB1, 0x2D, 0xFF];
    let top = [0xFF, 0xFF, 0xFF, 0x7F];

    blend_pixel(&mut bottom, top, BlendMode::PlusLighter);

    assert_eq!(bottom, [0xFF, 0xFF, 0xAC, 0xFF]);
  }

  // https://github.com/kane50613/takumi/issues/501
  #[test]
  fn plus_darker_issue_501() {
    let mut bottom = [0x96, 0x77, 0x00, 0xFF];
    let top = [0xFF, 0xFF, 0xFF, 0xFF];

    blend_pixel(&mut bottom, top, BlendMode::PlusDarker);

    assert_eq!(bottom, [0x96, 0x77, 0x00, 0xFF]);
  }

  // https://github.com/kane50613/takumi/issues/643
  #[test]
  fn plus_darker_preserves_opaque_backdrop_under_partial_white() {
    let mut bottom = [0x96, 0x77, 0x00, 0xFF];
    let top = [0xFF, 0xFF, 0xFF, 0x7F];

    blend_pixel(&mut bottom, top, BlendMode::PlusDarker);

    assert_eq!(bottom, [0x96, 0x77, 0x00, 0xFF]);
  }

  // https://github.com/kane50613/takumi/issues/643
  #[test]
  fn plus_darker_with_low_opacity_black_stays_faint() {
    let mut bottom = [0x96, 0x77, 0x00, 0xFF];
    let top = [0x00, 0x00, 0x00, 0x1A];

    blend_pixel(&mut bottom, top, BlendMode::PlusDarker);

    assert_eq!(bottom, [0x87, 0x6B, 0x00, 0xFF]);
  }
}
