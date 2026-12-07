//! Skia's two raster pipelines, whose stages share their formulas but not how `mad` rounds, and
//! the lanes each stage runs over.

use crate::simd::FusedMulAdd;
use takumi_core::style::Affine;

/// How many pixels a stage runs over before the next stage starts, as each of Skia's stages runs
/// over `N` lanes, which it also picks per instruction set. Wider than a register, so a stage
/// matches on its kind once per chunk. WebAssembly's 128-bit vectors spill at more than 8.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const LANES: usize = 32;
#[cfg(target_arch = "wasm32")]
pub(crate) const LANES: usize = 8;

/// One float per lane, Skia's `F`.
pub(crate) type F = [f32; LANES];

/// Each lane's `value`, as [`std::array::from_fn`] builds them but always inlined, so the loop
/// vectorizes.
#[inline(always)]
pub(crate) fn lanes<T: Copy + Default>(mut value: impl FnMut(usize) -> T) -> [T; LANES] {
  let mut lanes = [T::default(); LANES];

  for (lane, slot) in lanes.iter_mut().enumerate() {
    *slot = value(lane);
  }
  lanes
}

/// The color registers Skia's stages pass along: `r`, `g`, `b` and `a`.
#[derive(Clone, Copy)]
pub(crate) struct Rgba {
  pub(crate) r: F,
  pub(crate) g: F,
  pub(crate) b: F,
  pub(crate) a: F,
}

impl Rgba {
  /// `color` in every lane.
  #[cfg(test)]
  pub(crate) fn splat([r, g, b, a]: [f32; 4]) -> Self {
    Self {
      r: [r; LANES],
      g: [g; LANES],
      b: [b; LANES],
      a: [a; LANES],
    }
  }

  /// Channel `channel`'s value in lane `lane` from `value`, `r` being channel 0.
  #[inline(always)]
  pub(crate) fn from_channels(value: impl Fn(usize, usize) -> f32) -> Self {
    let mut channels = [[0.0; LANES]; 4];

    for (channel, lanes) in channels.iter_mut().enumerate() {
      for (lane, slot) in lanes.iter_mut().enumerate() {
        *slot = value(channel, lane);
      }
    }

    let [r, g, b, a] = channels;

    Self { r, g, b, a }
  }

  /// Lane `lane`'s color.
  #[inline(always)]
  pub(crate) fn lane(&self, lane: usize) -> [f32; 4] {
    [self.r[lane], self.g[lane], self.b[lane], self.a[lane]]
  }

  /// Each lane's `r`, `g` and `b` under `convert`.
  #[inline(always)]
  pub(crate) fn convert_rgb(&mut self, convert: impl Fn([f32; 3]) -> [f32; 3]) {
    for lane in 0..LANES {
      [self.r[lane], self.g[lane], self.b[lane]] =
        convert([self.r[lane], self.g[lane], self.b[lane]]);
    }
  }

  /// `clamp_01`.
  #[inline(always)]
  pub(crate) fn clamp_01(&mut self) {
    for channel in [&mut self.r, &mut self.g, &mut self.b, &mut self.a] {
      for value in channel {
        *value = value.clamp(0.0, 1.0);
      }
    }
  }

  /// `apply_vector_mask`: every channel of each lane `mask` leaves out set to 0.
  #[inline(always)]
  pub(crate) fn apply_mask(&mut self, mask: &[bool; LANES]) {
    for channel in [&mut self.r, &mut self.g, &mut self.b, &mut self.a] {
      for (value, &kept) in channel.iter_mut().zip(mask) {
        *value = if kept { *value } else { 0.0 };
      }
    }
  }

  /// `stage` on each of `r`, `g` and `b`, given the lane's alpha.
  #[inline(always)]
  pub(crate) fn map_rgb(&mut self, stage: impl Fn(f32, f32) -> f32) {
    for channel in [&mut self.r, &mut self.g, &mut self.b] {
      for (value, &alpha) in channel.iter_mut().zip(&self.a) {
        *value = stage(*value, alpha);
      }
    }
  }
}

/// One of Skia's raster pipelines: the 8-bit `lowp` stages or the float `highp` ones.
pub(crate) trait Pipeline: Copy {
  /// `mad`: `f * m + a`.
  fn mad(self, f: f32, m: f32, a: f32) -> f32;

  /// `matrix_2x3`: `(x, y)` under `matrix`. `matrix_translate` and `matrix_scale_translate` give
  /// the same results for the matrices they take.
  #[inline(always)]
  fn map_point(self, matrix: &Affine, x: f32, y: f32) -> (f32, f32) {
    (
      self.mad(x, matrix.a, self.mad(y, matrix.c, matrix.x)),
      self.mad(x, matrix.b, self.mad(y, matrix.d, matrix.y)),
    )
  }

  /// `seed_shader` then [`Self::map_point`]: the centers of the [`LANES`] pixels from `(x, y)`
  /// along a row.
  #[inline(always)]
  fn seed_and_map(self, matrix: &Affine, x: i32, y: i32) -> (F, F) {
    let y = y as f32 + 0.5;
    let row_x = self.mad(y, matrix.c, matrix.x);
    let row_y = self.mad(y, matrix.d, matrix.y);
    let xs: F = lanes(|lane| x as f32 + lane as f32 + 0.5);

    (
      lanes(|lane| self.mad(xs[lane], matrix.a, row_x)),
      lanes(|lane| self.mad(xs[lane], matrix.b, row_y)),
    )
  }
}

/// The `lowp` pipeline, whose `mad` rounds the product first, since Chromium builds Skia with
/// `-ffp-contract=off`.
#[derive(Clone, Copy)]
pub(crate) struct Lowp;

impl Pipeline for Lowp {
  #[inline(always)]
  fn mad(self, f: f32, m: f32, a: f32) -> f32 {
    f * m + a
  }
}

/// The `highp` pipeline, whose `mad` fuses the multiply and add with `M`, as Skia's NEON and AVX2
/// stages do, on every platform.
#[derive(Clone, Copy)]
pub(crate) struct Highp<M>(pub(crate) M);

impl<M: FusedMulAdd> Pipeline for Highp<M> {
  #[inline(always)]
  fn mad(self, f: f32, m: f32, a: f32) -> f32 {
    self.0.fused_mul_add(f, m, a)
  }
}
