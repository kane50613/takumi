//! The lanes Skia's raster pipeline stages run over, and the stages gradients and images share.

use takumi_core::{resources::image_buffer::premultiply_pixel, style::Affine};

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

  /// Channel `channel`'s lanes from `channel_lanes`, `r` being channel 0.
  #[inline(always)]
  pub(crate) fn from_channels(channel_lanes: impl Fn(usize) -> F) -> Self {
    Self {
      r: channel_lanes(0),
      g: channel_lanes(1),
      b: channel_lanes(2),
      a: channel_lanes(3),
    }
  }

  /// Lane `lane`'s color.
  #[inline(always)]
  pub(crate) fn lane(&self, lane: usize) -> [f32; 4] {
    [self.r[lane], self.g[lane], self.b[lane], self.a[lane]]
  }

  /// Writes the active lanes, quantizing a whole channel at a time.
  #[inline(always)]
  pub(crate) fn store(&self, pixels: &mut [[u8; 4]], quantize: impl Fn(f32) -> u8, premul: bool) {
    let channel = |values: &F| lanes(|lane| quantize(values[lane]));
    let (r, g, b, a) = (
      channel(&self.r),
      channel(&self.g),
      channel(&self.b),
      channel(&self.a),
    );
    let mut packed = lanes(|lane| [r[lane], g[lane], b[lane], a[lane]]);

    if premul {
      for pixel in &mut packed {
        *pixel = premultiply_pixel(*pixel);
      }
    }

    // One pixel at a time, which vectorizes for a whole chunk. As two copies the branches would
    // merge into one of any length, which calls `memcpy`.
    if let Some(pixels) = pixels.first_chunk_mut::<LANES>() {
      for (pixel, packed) in pixels.iter_mut().zip(packed) {
        *pixel = packed;
      }
    } else {
      for (pixel, packed) in pixels.iter_mut().zip(packed) {
        *pixel = packed;
      }
    }
  }

  /// Each lane's `r`, `g` and `b` under `convert`.
  #[inline(always)]
  pub(crate) fn convert_rgb(&mut self, convert: impl Fn([f32; 3]) -> [f32; 3]) {
    for lane in 0..LANES {
      [self.r[lane], self.g[lane], self.b[lane]] =
        convert([self.r[lane], self.g[lane], self.b[lane]]);
    }
  }

  /// Skia's `dither` stage clamps each offset channel to the lane's alpha.
  #[inline(always)]
  pub(crate) fn dither(&mut self, offsets: &F) {
    let dithered = |values: &F| {
      lanes(|i| {
        let channel = values[i] + offsets[i];
        let alpha = self.a[i];
        // These comparisons let LLVM vectorize min and max with their NaN behavior.
        let capped = if (channel < alpha) | alpha.is_nan() {
          channel
        } else {
          alpha
        };

        if capped > 0.0 { capped } else { 0.0 }
      })
    };

    self.r = dithered(&self.r);
    self.g = dithered(&self.g);
    self.b = dithered(&self.b);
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

/// `matrix_2x3`: `(x, y)` under `matrix`. `matrix_translate` and `matrix_scale_translate` give the
/// same results for the matrices they take. Each `mad` rounds its product first, as Chromium's
/// SSE and WebAssembly builds do. Its NEON and AVX2 builds fuse them.
#[inline(always)]
pub(crate) fn map_point(matrix: &Affine, x: f32, y: f32) -> (f32, f32) {
  (
    x * matrix.a + (y * matrix.c + matrix.x),
    x * matrix.b + (y * matrix.d + matrix.y),
  )
}

/// `seed_shader` then [`map_point`]: the centers of the [`LANES`] pixels from `(x, y)` along a
/// row.
#[inline(always)]
pub(crate) fn seed_and_map(matrix: &Affine, x: i32, y: i32) -> (F, F) {
  let y = y as f32 + 0.5;
  let row_x = y * matrix.c + matrix.x;
  let row_y = y * matrix.d + matrix.y;
  let xs: F = lanes(|lane| x as f32 + lane as f32 + 0.5);

  (
    lanes(|lane| xs[lane] * matrix.a + row_x),
    lanes(|lane| xs[lane] * matrix.b + row_y),
  )
}
