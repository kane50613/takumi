#[cfg(feature = "rayon")]
use rayon::prelude::*;

use super::Turbulence;
use crate::blend::unorm_to_byte;
use takumi_core::geometry::Rect;

/// Skia's `SkPerlinNoiseShader::kBlockSize`, the lattice points per axis before it repeats.
const BLOCK: usize = 256;

/// `2^31 - 1`, the modulus of the specification's random number generator.
const RAND_MAXIMUM: i32 = i32::MAX;

/// Where the pixels of the layer sit in the user space the noise is sampled in.
pub(super) struct Canvas {
  /// Where the user space origin sits, in the layer's pixels.
  pub(super) offset: (f32, f32),
  /// The layer's pixels per unit of user space.
  pub(super) scale: (f32, f32),
}

/// What Skia's `SkPerlinNoiseShader::PaintingData` derives from the seed, base frequency, and tile.
struct Noise {
  lattice: [u8; BLOCK],
  /// The unit gradients at each lattice point, permuted by `lattice`: every channel's `x`, then
  /// every channel's `y`, decoded from the 16 bits Skia stores them in.
  gradients: [[[f32; 4]; 2]; BLOCK],
  frequency: (f32, f32),
  /// The noise coordinates a stitched tile wraps at, or none without stitching.
  stitch: Option<(f32, f32)>,
}

/// Blink's `FETurbulence` as Skia's `perlin_noise` runs it, stitching at `tile`.
pub(super) fn apply(
  turbulence: &Turbulence,
  canvas: &Canvas,
  tile: (f32, f32),
  dest: &mut [[u8; 4]],
  width: usize,
  window: Rect<usize>,
) {
  let noise = Noise::new(turbulence, tile);
  let rows = &mut dest[window.top * width..window.bottom * width];
  let octaves = turbulence.num_octaves;
  let fractal = turbulence.fractal_noise;
  let has_stitch = noise.stitch.is_some();
  let inv_scale_x = 1.0 / canvas.scale.0;
  let inv_scale_y = 1.0 / canvas.scale.1;

  let fill_row = |(row, line): (usize, &mut [[u8; 4]])| {
    // The shader reads each pixel at its center, in user space.
    let y = ((window.top + row) as f32 + 0.5 - canvas.offset.1) * inv_scale_y;
    let slice = &mut line[window.left..window.right];

    match (has_stitch, fractal) {
      (false, false) => {
        noise.fill_row::<false, false>(octaves, window.left, canvas.offset.0, inv_scale_x, y, slice)
      }
      (false, true) => {
        noise.fill_row::<false, true>(octaves, window.left, canvas.offset.0, inv_scale_x, y, slice)
      }
      (true, false) => {
        noise.fill_row::<true, false>(octaves, window.left, canvas.offset.0, inv_scale_x, y, slice)
      }
      (true, true) => {
        noise.fill_row::<true, true>(octaves, window.left, canvas.offset.0, inv_scale_x, y, slice)
      }
    }
  };

  #[cfg(feature = "rayon")]
  if rows.len() >= 65_536 {
    rows
      .par_chunks_mut(width)
      .with_min_len(16)
      .enumerate()
      .for_each(fill_row);
    return;
  }
  rows.chunks_mut(width).enumerate().for_each(fill_row);
}

impl Noise {
  /// `PaintingData::init` and `stitch` in `SkPerlinNoiseShaderImpl.h`.
  fn new(turbulence: &Turbulence, tile: (f32, f32)) -> Self {
    let mut seed = turbulence.seed;

    if seed <= 0 {
      seed = -(seed % (RAND_MAXIMUM - 1)) + 1;
    }
    seed = seed.min(RAND_MAXIMUM - 1);

    // https://www.w3.org/TR/SVG11/filters.html#feTurbulenceElement
    let mut random = || {
      let result = 16807 * (seed % 127_773) - 2836 * (seed / 127_773);

      seed = if result <= 0 {
        result + RAND_MAXIMUM
      } else {
        result
      };
      seed
    };
    let mut lattice: [u8; BLOCK] = std::array::from_fn(|index| index as u8);
    let mut drawn = [[[0_u16; 2]; BLOCK]; 4];

    for channel in &mut drawn {
      for point in channel.iter_mut() {
        point[0] = (random() % (2 * BLOCK as i32)) as u16;
        point[1] = (random() % (2 * BLOCK as i32)) as u16;
      }
    }

    for index in (1..BLOCK).rev() {
      let other = (random() % BLOCK as i32) as usize;

      lattice.swap(index, other);
    }

    let gradients = std::array::from_fn(|index| {
      let channels = drawn.map(|channel| {
        let [x, y] = channel[usize::from(lattice[index])];
        let scale = 1.0 / BLOCK as f32;
        let (x, y) = unit(
          (f32::from(x) - BLOCK as f32) * scale,
          (f32::from(y) - BLOCK as f32) * scale,
        );
        // `compute_perlin_vector` reads back the 16 bits `init` stores.
        let round_trip = |component: f32| {
          let stored = ((component + 1.0) * 32767.5 + 0.5).floor() as u16;

          f32::from(stored) * (2.0 / 65535.0) - 1.0
        };

        (round_trip(x), round_trip(y))
      });

      [channels.map(|(x, _)| x), channels.map(|(_, y)| y)]
    });
    let mut frequency = (turbulence.base_frequency_x, turbulence.base_frequency_y);
    let stitch = turbulence.stitch_tiles.then(|| {
      // Blink truncates the subregion's size to whole units.
      let (tile_width, tile_height) = (tile.0 as i32 as f32, tile.1 as i32 as f32);

      frequency = (
        stitched_frequency(frequency.0, tile_width),
        stitched_frequency(frequency.1, tile_height),
      );
      (
        (tile_width * frequency.0).round(),
        (tile_height * frequency.1).round(),
      )
    });

    Self {
      lattice,
      gradients,
      frequency,
      stitch,
    }
  }

  fn fill_row<const STITCH: bool, const FRACTAL: bool>(
    &self,
    num_octaves: u32,
    left: usize,
    offset_x: f32,
    inv_scale_x: f32,
    y: f32,
    out: &mut [[u8; 4]],
  ) {
    let base_y = (y + 0.5) * self.frequency.1;

    // Precompute the row-invariant Y coordinates, stitch wrap, smoothstep, and ratio once per
    // octave instead of once per pixel.
    const MAX_STACK_OCTAVES: usize = 16;
    let octaves = num_octaves as usize;
    if octaves <= MAX_STACK_OCTAVES {
      let mut y_octaves = [OctaveY::ZERO; MAX_STACK_OCTAVES];
      let mut vy = base_y;
      let mut stitch = self.stitch;
      let mut ratio = 1.0_f32;
      for slot in &mut y_octaves[..octaves] {
        let mut floor_y = vy.floor();
        let fract_y = vy - floor_y;
        let mut ceil_y = floor_y + 1.0;
        let stitch_w = if STITCH && let Some((width, height)) = stitch {
          if floor_y >= height {
            floor_y -= height;
          }
          if ceil_y >= height {
            ceil_y -= height;
          }
          width
        } else {
          0.0
        };
        let fast_y = floor_y.abs() <= 16_776_960.0;
        *slot = OctaveY {
          floor_y,
          ceil_y,
          fract_y,
          smooth_y: fract_y * fract_y * (3.0 - 2.0 * fract_y),
          ratio,
          stitch_w,
          fy_u8: floor_y as i32 as u8,
          cy_u8: ceil_y as i32 as u8,
          fast_y,
        };
        vy *= 2.0;
        if STITCH {
          stitch = stitch.map(|(w, h)| (w * 2.0, h * 2.0));
        }
        ratio *= 0.5;
      }

      let pre = &y_octaves[..octaves];
      for (col, pixel) in out.iter_mut().enumerate() {
        let x = ((left + col) as f32 + 0.5 - offset_x) * inv_scale_x;
        *pixel = self.sample_with_row_y::<STITCH, FRACTAL>(pre, (x + 0.5) * self.frequency.0);
      }
      return;
    }

    for (col, pixel) in out.iter_mut().enumerate() {
      let x = ((left + col) as f32 + 0.5 - offset_x) * inv_scale_x;
      *pixel = self.sample_specialized::<STITCH, FRACTAL>(
        num_octaves,
        (x + 0.5) * self.frequency.0,
        base_y,
      );
    }
  }

  #[inline(always)]
  fn sample_with_row_y<const STITCH: bool, const FRACTAL: bool>(
    &self,
    y_octaves: &[OctaveY],
    mut vx: f32,
  ) -> [u8; 4] {
    #[cfg(target_arch = "aarch64")]
    {
      use std::arch::aarch64::*;
      // SAFETY: NEON is baseline on aarch64; separate `vmulq_f32` and `vaddq_f32` preserve exact
      // IEEE-754 rounding parity with the scalar expression.
      unsafe {
        let mut sum = vdupq_n_f32(0.0);

        for oy in y_octaves {
          let mut floor_x = vx.floor();
          let fract_x = vx - floor_x;
          let mut ceil_x = floor_x + 1.0;

          if STITCH {
            if floor_x >= oy.stitch_w {
              floor_x -= oy.stitch_w;
            }
            if ceil_x >= oy.stitch_w {
              ceil_x -= oy.stitch_w;
            }
          }

          let fx = floor_x as i32;
          let cx = ceil_x as i32;
          let lx = self.lattice[(fx as u32 & 0xFF) as usize];
          let ly = self.lattice[(cx as u32 & 0xFF) as usize];
          let (c0, c1, c2, c3) = if oy.fast_y {
            (
              lx.wrapping_add(oy.fy_u8) as usize,
              ly.wrapping_add(oy.fy_u8) as usize,
              lx.wrapping_add(oy.cy_u8) as usize,
              ly.wrapping_add(oy.cy_u8) as usize,
            )
          } else {
            let lx_f = f32::from(lx);
            let ly_f = f32::from(ly);
            (
              ((lx_f + oy.floor_y) as i32 as u32 & 0xFF) as usize,
              ((ly_f + oy.floor_y) as i32 as u32 & 0xFF) as usize,
              ((lx_f + oy.ceil_y) as i32 as u32 & 0xFF) as usize,
              ((ly_f + oy.ceil_y) as i32 as u32 & 0xFF) as usize,
            )
          };

          let smooth_x = fract_x * fract_x * (3.0 - 2.0 * fract_x);
          let val =
            self.bilerp_gradients_neon(c0, c1, c2, c3, fract_x, oy.fract_y, smooth_x, oy.smooth_y);
          let contrib = if FRACTAL { val } else { vabsq_f32(val) };
          sum = vaddq_f32(sum, vmulq_f32(contrib, vdupq_n_f32(oy.ratio)));
          vx *= 2.0;
        }

        if FRACTAL {
          let half = vdupq_n_f32(0.5);
          sum = vaddq_f32(vmulq_f32(sum, half), half);
        }

        let mut out = [0.0f32; 4];
        vst1q_f32(out.as_mut_ptr(), sum);
        let alpha = out[3].clamp(0.0, 1.0);
        [
          unorm_to_byte(out[0].clamp(0.0, 1.0) * alpha),
          unorm_to_byte(out[1].clamp(0.0, 1.0) * alpha),
          unorm_to_byte(out[2].clamp(0.0, 1.0) * alpha),
          unorm_to_byte(alpha),
        ]
      }
    }

    #[cfg(not(target_arch = "aarch64"))]
    {
      let mut sum = [0.0_f32; 4];
      for oy in y_octaves {
        let mut floor_x = vx.floor();
        let fract_x = vx - floor_x;
        let mut ceil_x = floor_x + 1.0;

        if STITCH {
          if floor_x >= oy.stitch_w {
            floor_x -= oy.stitch_w;
          }
          if ceil_x >= oy.stitch_w {
            ceil_x -= oy.stitch_w;
          }
        }

        let fx = floor_x as i32;
        let cx = ceil_x as i32;
        let lx = self.lattice[(fx as u32 & 0xFF) as usize];
        let ly = self.lattice[(cx as u32 & 0xFF) as usize];
        let (c0, c1, c2, c3) = if oy.fast_y {
          (
            lx.wrapping_add(oy.fy_u8) as usize,
            ly.wrapping_add(oy.fy_u8) as usize,
            lx.wrapping_add(oy.cy_u8) as usize,
            ly.wrapping_add(oy.cy_u8) as usize,
          )
        } else {
          let lx_f = f32::from(lx);
          let ly_f = f32::from(ly);
          (
            ((lx_f + oy.floor_y) as i32 as u32 & 0xFF) as usize,
            ((ly_f + oy.floor_y) as i32 as u32 & 0xFF) as usize,
            ((lx_f + oy.ceil_y) as i32 as u32 & 0xFF) as usize,
            ((ly_f + oy.ceil_y) as i32 as u32 & 0xFF) as usize,
          )
        };

        let smooth_x = fract_x * fract_x * (3.0 - 2.0 * fract_x);
        let value =
          self.bilerp_gradients(c0, c1, c2, c3, fract_x, oy.fract_y, smooth_x, oy.smooth_y);
        if FRACTAL {
          for i in 0..4 {
            sum[i] += value[i] * oy.ratio;
          }
        } else {
          for i in 0..4 {
            sum[i] += value[i].abs() * oy.ratio;
          }
        }
        vx *= 2.0;
      }

      if FRACTAL {
        for slot in &mut sum {
          *slot = *slot * 0.5 + 0.5;
        }
      }
      let alpha = sum[3].clamp(0.0, 1.0);
      [
        unorm_to_byte(sum[0].clamp(0.0, 1.0) * alpha),
        unorm_to_byte(sum[1].clamp(0.0, 1.0) * alpha),
        unorm_to_byte(sum[2].clamp(0.0, 1.0) * alpha),
        unorm_to_byte(alpha),
      ]
    }
  }

  /// The `perlin_noise` stage at user space point `x`, `y`, as premultiplied bytes.
  #[inline(always)]
  fn sample_specialized<const STITCH: bool, const FRACTAL: bool>(
    &self,
    num_octaves: u32,
    mut vx: f32,
    mut vy: f32,
  ) -> [u8; 4] {
    let mut stitch = self.stitch;
    let mut ratio = 1.0_f32;
    let mut sum = [0.0_f32; 4];

    for _ in 0..num_octaves {
      let mut floor_x = vx.floor();
      let mut floor_y = vy.floor();
      let fract_x = vx - floor_x;
      let fract_y = vy - floor_y;
      let mut ceil_x = floor_x + 1.0;
      let mut ceil_y = floor_y + 1.0;

      if STITCH && let Some((width, height)) = stitch {
        if floor_x >= width {
          floor_x -= width;
        }
        if floor_y >= height {
          floor_y -= height;
        }
        if ceil_x >= width {
          ceil_x -= width;
        }
        if ceil_y >= height {
          ceil_y -= height;
        }
      }

      let fx = floor_x as i32;
      let cx = ceil_x as i32;
      let lx = self.lattice[(fx as u32 & 0xFF) as usize];
      let ly = self.lattice[(cx as u32 & 0xFF) as usize];
      // For `|floor_y| <= 2^24 - 256`, `f32::from(lx) + floor_y` and `+ ceil_y` are exact integers
      // in `[-2^24, 2^24]`, matching Skia's float addition before `(value as i32 as u32) & 0xFF`.
      let (c0, c1, c2, c3) = if floor_y.abs() <= 16_776_960.0 {
        let fy = floor_y as i32 as u8;
        let cy = ceil_y as i32 as u8;
        (
          lx.wrapping_add(fy) as usize,
          ly.wrapping_add(fy) as usize,
          lx.wrapping_add(cy) as usize,
          ly.wrapping_add(cy) as usize,
        )
      } else {
        let lx_f = f32::from(lx);
        let ly_f = f32::from(ly);
        (
          ((lx_f + floor_y) as i32 as u32 & 0xFF) as usize,
          ((ly_f + floor_y) as i32 as u32 & 0xFF) as usize,
          ((lx_f + ceil_y) as i32 as u32 & 0xFF) as usize,
          ((ly_f + ceil_y) as i32 as u32 & 0xFF) as usize,
        )
      };

      let smooth_x = fract_x * fract_x * (3.0 - 2.0 * fract_x);
      let smooth_y = fract_y * fract_y * (3.0 - 2.0 * fract_y);

      let value = self.bilerp_gradients(c0, c1, c2, c3, fract_x, fract_y, smooth_x, smooth_y);

      if FRACTAL {
        sum[0] += value[0] * ratio;
        sum[1] += value[1] * ratio;
        sum[2] += value[2] * ratio;
        sum[3] += value[3] * ratio;
      } else {
        sum[0] += value[0].abs() * ratio;
        sum[1] += value[1].abs() * ratio;
        sum[2] += value[2].abs() * ratio;
        sum[3] += value[3].abs() * ratio;
      }

      vx *= 2.0;
      vy *= 2.0;
      if STITCH {
        stitch = stitch.map(|(width, height)| (width * 2.0, height * 2.0));
      }
      ratio *= 0.5;
    }

    if FRACTAL {
      sum[0] = sum[0] * 0.5 + 0.5;
      sum[1] = sum[1] * 0.5 + 0.5;
      sum[2] = sum[2] * 0.5 + 0.5;
      sum[3] = sum[3] * 0.5 + 0.5;
    }

    let alpha = sum[3].clamp(0.0, 1.0);

    [
      unorm_to_byte(sum[0].clamp(0.0, 1.0) * alpha),
      unorm_to_byte(sum[1].clamp(0.0, 1.0) * alpha),
      unorm_to_byte(sum[2].clamp(0.0, 1.0) * alpha),
      unorm_to_byte(alpha),
    ]
  }

  #[cfg(target_arch = "aarch64")]
  #[inline(always)]
  #[allow(clippy::too_many_arguments)]
  unsafe fn bilerp_gradients_neon(
    &self,
    c0: usize,
    c1: usize,
    c2: usize,
    c3: usize,
    fx: f32,
    fy: f32,
    sx: f32,
    sy: f32,
  ) -> std::arch::aarch64::float32x4_t {
    use std::arch::aarch64::*;

    let g0 = &self.gradients[c0];
    let g1 = &self.gradients[c1];
    let g2 = &self.gradients[c2];
    let g3 = &self.gradients[c3];

    // SAFETY: Every `[f32; 4]` has 4 contiguous `f32` lanes. Using separate `vmulq_f32` and
    // `vaddq_f32` (not FMA) preserves exact IEEE-754 rounding parity with the scalar expression.
    unsafe {
      let vfx = vdupq_n_f32(fx);
      let vfy = vdupq_n_f32(fy);
      let vfx1 = vdupq_n_f32(fx - 1.0);
      let vfy1 = vdupq_n_f32(fy - 1.0);
      let vsx = vdupq_n_f32(sx);
      let vsy = vdupq_n_f32(sy);

      let d0 = vaddq_f32(
        vmulq_f32(vld1q_f32(g0[0].as_ptr()), vfx),
        vmulq_f32(vld1q_f32(g0[1].as_ptr()), vfy),
      );
      let d1 = vaddq_f32(
        vmulq_f32(vld1q_f32(g1[0].as_ptr()), vfx1),
        vmulq_f32(vld1q_f32(g1[1].as_ptr()), vfy),
      );
      let d2 = vaddq_f32(
        vmulq_f32(vld1q_f32(g2[0].as_ptr()), vfx),
        vmulq_f32(vld1q_f32(g2[1].as_ptr()), vfy1),
      );
      let d3 = vaddq_f32(
        vmulq_f32(vld1q_f32(g3[0].as_ptr()), vfx1),
        vmulq_f32(vld1q_f32(g3[1].as_ptr()), vfy1),
      );

      let top = vaddq_f32(vmulq_f32(vsubq_f32(d1, d0), vsx), d0);
      let bot = vaddq_f32(vmulq_f32(vsubq_f32(d3, d2), vsx), d2);
      vaddq_f32(vmulq_f32(vsubq_f32(bot, top), vsy), top)
    }
  }

  #[inline(always)]
  #[allow(clippy::too_many_arguments)]
  fn bilerp_gradients(
    &self,
    c0: usize,
    c1: usize,
    c2: usize,
    c3: usize,
    fx: f32,
    fy: f32,
    sx: f32,
    sy: f32,
  ) -> [f32; 4] {
    #[cfg(target_arch = "aarch64")]
    {
      use std::arch::aarch64::*;
      // SAFETY: NEON is baseline on aarch64.
      unsafe {
        let val = self.bilerp_gradients_neon(c0, c1, c2, c3, fx, fy, sx, sy);
        let mut out = [0.0f32; 4];
        vst1q_f32(out.as_mut_ptr(), val);
        out
      }
    }

    #[cfg(not(target_arch = "aarch64"))]
    {
      let dot = |corner: usize, x: f32, y: f32| -> [f32; 4] {
        let [gx, gy] = &self.gradients[corner];
        [
          gx[0] * x + gy[0] * y,
          gx[1] * x + gy[1] * y,
          gx[2] * x + gy[2] * y,
          gx[3] * x + gy[3] * y,
        ]
      };
      let lerp = |from: [f32; 4], to: [f32; 4], t: f32| -> [f32; 4] {
        [
          (to[0] - from[0]) * t + from[0],
          (to[1] - from[1]) * t + from[1],
          (to[2] - from[2]) * t + from[2],
          (to[3] - from[3]) * t + from[3],
        ]
      };
      let top = lerp(dot(c0, fx, fy), dot(c1, fx - 1.0, fy), sx);
      let bot = lerp(dot(c2, fx, fy - 1.0), dot(c3, fx - 1.0, fy - 1.0), sx);
      lerp(top, bot, sy)
    }
  }
}

#[derive(Clone, Copy)]
struct OctaveY {
  floor_y: f32,
  ceil_y: f32,
  fract_y: f32,
  smooth_y: f32,
  ratio: f32,
  stitch_w: f32,
  fy_u8: u8,
  cy_u8: u8,
  fast_y: bool,
}

impl OctaveY {
  const ZERO: Self = Self {
    floor_y: 0.0,
    ceil_y: 0.0,
    fract_y: 0.0,
    smooth_y: 0.0,
    ratio: 0.0,
    stitch_w: 0.0,
    fy_u8: 0,
    cy_u8: 0,
    fast_y: true,
  };
}

/// The frequency nearest `frequency` that repeats a whole number of times across `tile`, as
/// `PaintingData::stitch` picks it.
fn stitched_frequency(frequency: f32, tile: f32) -> f32 {
  if frequency == 0.0 {
    return frequency;
  }

  let low = (tile * frequency).floor() / tile;
  let high = (tile * frequency).ceil() / tile;

  if frequency / low < high / frequency {
    low
  } else {
    high
  }
}

/// `SkPoint::normalize`, which scales in double precision and leaves a zero vector at zero.
fn unit(x: f32, y: f32) -> (f32, f32) {
  let (x64, y64) = (f64::from(x), f64::from(y));
  let scale = 1.0 / (x64 * x64 + y64 * y64).sqrt();
  let (x, y) = ((f64::from(x) * scale) as f32, (f64::from(y) * scale) as f32);

  if x.is_finite() && y.is_finite() && (x, y) != (0.0, 0.0) {
    (x, y)
  } else {
    (0.0, 0.0)
  }
}
