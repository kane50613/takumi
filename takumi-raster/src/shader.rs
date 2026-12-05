//! What a path fill paints with, after Skia's shaders: a solid color, a gradient, or an image as
//! `SkImageShader` samples one.

use takumi_core::{paint::SpreadMethod, style::Affine};

#[cfg(feature = "svg")]
use crate::gradient::Gradient;
use crate::{
  blend::{scale_premultiplied_pixel, unorm_to_byte},
  pixmap::PixmapRef,
};

/// What a fill paints each pixel with.
pub(crate) enum Shader<'a> {
  /// One premultiplied color.
  #[cfg(feature = "svg")]
  Solid([u8; 4]),
  /// A gradient.
  #[cfg(feature = "svg")]
  Gradient(Gradient),
  /// An image.
  Image(ImageShader<'a>),
}

impl Shader<'_> {
  /// The premultiplied colors of the `out.len()` pixels that start at `(x, y)` along a row.
  pub(crate) fn shade_row(&self, x: i32, y: i32, out: &mut [[u8; 4]]) {
    match self {
      #[cfg(feature = "svg")]
      Self::Solid(color) => out.fill(*color),
      #[cfg(feature = "svg")]
      Self::Gradient(gradient) => gradient.shade_row(x, y, out),
      Self::Image(image) => image.shade_row(x, y, out),
    }
  }
}

/// How an image is sampled between its pixels, Skia's `SkFilterMode`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ImageFilter {
  #[cfg(feature = "svg")]
  Nearest,
  Linear,
}

/// An image shader, `SkImageShader` under a `Pad` (clamp) or `Repeat` tile mode.
pub(crate) struct ImageShader<'a> {
  pixels: &'a [[u8; 4]],
  width: u32,
  height: u32,
  /// Maps a device pixel center onto the image's pixel grid.
  device_to_image: Affine,
  spread: SpreadMethod,
  filter: ImageFilter,
  /// The paint alpha the samples scale by, `scale_1_float`.
  alpha: u8,
}

impl<'a> ImageShader<'a> {
  /// `image` drawn under `transform` from image pixels to device pixels at `opacity`. `None` for a
  /// transform that does not invert.
  pub(crate) fn new(
    image: PixmapRef<'a>,
    transform: Affine,
    spread: SpreadMethod,
    filter: ImageFilter,
    opacity: f32,
  ) -> Option<Self> {
    Some(Self {
      pixels: image.pixels(),
      width: image.width(),
      height: image.height(),
      device_to_image: transform.skia_invert()?,
      spread,
      filter,
      alpha: unorm_to_byte(opacity),
    })
  }

  fn shade_row(&self, x: i32, y: i32, out: &mut [[u8; 4]]) {
    match (self.filter, self.spread) {
      #[cfg(feature = "svg")]
      (ImageFilter::Nearest, SpreadMethod::Repeat) => {
        self.sample_row(x, y, out, |u, v| self.nearest(u, v))
      }
      #[cfg(feature = "svg")]
      (ImageFilter::Nearest, _) => self.sample_row(x, y, out, |u, v| self.nearest(u, v)),
      (ImageFilter::Linear, SpreadMethod::Repeat) => self.sample_bilinear_repeat(x, y, out),
      (ImageFilter::Linear, _) => self.sample_bilinear_pad(x, y, out),
    }
  }

  /// `sample` at each pixel center of the row from `(x, y)`, mapped onto the image.
  #[cfg(feature = "svg")]
  #[inline(always)]
  fn sample_row(&self, x: i32, y: i32, out: &mut [[u8; 4]], sample: impl Fn(f32, f32) -> [u8; 4]) {
    let m = self.device_to_image;
    let py = y as f32 + 0.5;
    let c_py = m.c * py;
    let d_py = m.d * py;

    if self.alpha == u8::MAX {
      for (offset, pixel) in out.iter_mut().enumerate() {
        let px = x as f32 + offset as f32 + 0.5;
        *pixel = sample((m.a * px + c_py) + m.x, (m.b * px + d_py) + m.y);
      }
    } else {
      for (offset, pixel) in out.iter_mut().enumerate() {
        let px = x as f32 + offset as f32 + 0.5;
        *pixel = scale_premultiplied_pixel(
          sample((m.a * px + c_py) + m.x, (m.b * px + d_py) + m.y),
          self.alpha,
        );
      }
    }
  }

  fn sample_bilinear_repeat(&self, x: i32, y: i32, out: &mut [[u8; 4]]) {
    let m = self.device_to_image;
    let py = y as f32 + 0.5;
    let c_py = m.c * py;
    let d_py = m.d * py;
    let w = self.width as i32;
    let h = self.height as i32;
    let w_usize = self.width as usize;
    let pixels = self.pixels;
    let alpha = self.alpha;

    for (offset, pixel) in out.iter_mut().enumerate() {
      let px = x as f32 + offset as f32 + 0.5;
      let u = ((m.a * px + c_py) + m.x) - 0.5;
      let v = ((m.b * px + d_py) + m.y) - 0.5;
      let ox = u.floor();
      let oy = v.floor();
      let fx = u - ox;
      let fy = v - oy;

      let (left, right) = if ox.abs() < 8_388_608.0 {
        let l = (ox as i32).rem_euclid(w) as usize;
        let r = if l + 1 == w_usize { 0 } else { l + 1 };
        (l, r)
      } else {
        (self.column(ox), self.column(ox + 1.0))
      };
      let (top, bottom) = if oy.abs() < 8_388_608.0 {
        let t = (oy as i32).rem_euclid(h) as usize;
        let b = if t + 1 == self.height as usize {
          0
        } else {
          t + 1
        };
        (t * w_usize, b * w_usize)
      } else {
        (self.row_start(oy), self.row_start(oy + 1.0))
      };

      let sampled = bilerp_4(
        pixels[top + left],
        pixels[top + right],
        pixels[bottom + left],
        pixels[bottom + right],
        fx,
        fy,
      );
      *pixel = if alpha == u8::MAX {
        sampled
      } else {
        scale_premultiplied_pixel(sampled, alpha)
      };
    }
  }

  fn sample_bilinear_pad(&self, x: i32, y: i32, out: &mut [[u8; 4]]) {
    let m = self.device_to_image;
    let py = y as f32 + 0.5;
    let c_py = m.c * py;
    let d_py = m.d * py;
    let max_x = self.width as i32 - 1;
    let max_y = self.height as i32 - 1;
    let w_usize = self.width as usize;
    let pixels = self.pixels;
    let alpha = self.alpha;

    for (offset, pixel) in out.iter_mut().enumerate() {
      let px = x as f32 + offset as f32 + 0.5;
      let u = ((m.a * px + c_py) + m.x) - 0.5;
      let v = ((m.b * px + d_py) + m.y) - 0.5;
      let ox = u.floor();
      let oy = v.floor();
      let fx = u - ox;
      let fy = v - oy;
      let ox_i = ox as i32;
      let oy_i = oy as i32;
      let left = ox_i.clamp(0, max_x) as usize;
      let right = ox_i.saturating_add(1).clamp(0, max_x) as usize;
      let top = oy_i.clamp(0, max_y) as usize * w_usize;
      let bottom = oy_i.saturating_add(1).clamp(0, max_y) as usize * w_usize;

      let sampled = bilerp_4(
        pixels[top + left],
        pixels[top + right],
        pixels[bottom + left],
        pixels[bottom + right],
        fx,
        fy,
      );
      *pixel = if alpha == u8::MAX {
        sampled
      } else {
        scale_premultiplied_pixel(sampled, alpha)
      };
    }
  }

  /// The column of the pixel grid at `x`, tiled as `spread` has it.
  fn column(&self, x: f32) -> usize {
    self.tile(x, self.width).clamp(0.0, self.width as f32 - 1.0) as usize
  }

  /// The index of the first texel of the pixel grid's row at `y`, tiled as `spread` has it.
  fn row_start(&self, y: f32) -> usize {
    self
      .tile(y, self.height)
      .clamp(0.0, self.height as f32 - 1.0) as usize
      * self.width as usize
  }

  /// `gather_8888` under `roundDownAtInteger`, which `SkImageShader` sets for nearest sampling:
  /// `ix_and_ptr` clamps into `(0, size)` and steps one ulp down, so an integer picks the texel
  /// before it.
  #[cfg(feature = "svg")]
  fn nearest(&self, u: f32, v: f32) -> [u8; 4] {
    let index = |coordinate: f32, size: u32| {
      let limit = f32::from_bits((size as f32).to_bits() - 1);
      let clamped = self
        .tile(coordinate, size)
        .max(f32::MIN_POSITIVE)
        .min(limit);

      f32::from_bits(clamped.to_bits() - 1) as usize
    };

    self.pixels[index(v, self.height) * self.width as usize + index(u, self.width)]
  }

  /// `coordinate` tiled across `size` texels as `spread` has it.
  fn tile(&self, coordinate: f32, size: u32) -> f32 {
    match self.spread {
      SpreadMethod::Repeat => coordinate - (coordinate / size as f32).floor() * size as f32,
      SpreadMethod::Pad | SpreadMethod::Reflect => coordinate,
    }
  }
}

#[inline(always)]
fn bilerp_4(tl: [u8; 4], tr: [u8; 4], bl: [u8; 4], br: [u8; 4], fx: f32, fy: f32) -> [u8; 4] {
  let inv_fx = 1.0 - fx;
  let inv_fy = 1.0 - fy;
  let w00 = inv_fx * inv_fy;
  let w10 = fx * inv_fy;
  let w01 = inv_fx * fy;
  let w11 = fx * fy;

  #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
  // SAFETY: NEON is baseline on aarch64.
  unsafe {
    use std::arch::aarch64::*;
    let load_f32 = |px: [u8; 4]| {
      let u8x8 = vreinterpret_u8_u32(vdup_n_u32(u32::from_ne_bytes(px)));
      let u16x8 = vmovl_u8(u8x8);
      vcvtq_f32_u32(vmovl_u16(vget_low_u16(u16x8)))
    };
    let s0 = vmulq_n_f32(load_f32(tl), w00);
    let s1 = vaddq_f32(s0, vmulq_n_f32(load_f32(tr), w10));
    let s2 = vaddq_f32(s1, vmulq_n_f32(load_f32(bl), w01));
    let sum = vaddq_f32(s2, vmulq_n_f32(load_f32(br), w11));
    let rounded = vcvtq_u32_f32(vaddq_f32(sum, vdupq_n_f32(0.5)));
    let narrowed = vmovn_u16(vcombine_u16(vmovn_u32(rounded), vdup_n_u16(0)));
    u32::to_ne_bytes(vget_lane_u32::<0>(vreinterpret_u32_u8(narrowed)))
  }

  #[cfg(not(all(target_arch = "aarch64", target_endian = "little")))]
  {
    [
      (f32::from(tl[0]) * w00
        + f32::from(tr[0]) * w10
        + f32::from(bl[0]) * w01
        + f32::from(br[0]) * w11
        + 0.5) as u8,
      (f32::from(tl[1]) * w00
        + f32::from(tr[1]) * w10
        + f32::from(bl[1]) * w01
        + f32::from(br[1]) * w11
        + 0.5) as u8,
      (f32::from(tl[2]) * w00
        + f32::from(tr[2]) * w10
        + f32::from(bl[2]) * w01
        + f32::from(br[2]) * w11
        + 0.5) as u8,
      (f32::from(tl[3]) * w00
        + f32::from(tr[3]) * w10
        + f32::from(bl[3]) * w01
        + f32::from(br[3]) * w11
        + 0.5) as u8,
    ]
  }
}

#[cfg(all(test, feature = "svg"))]
mod tests {
  use super::*;
  use takumi_core::geometry::Size;

  #[test]
  fn nearest_sampling_on_a_texel_edge_takes_the_texel_before_it() {
    let red = [255, 0, 0, 255];
    let blue = [0, 0, 255, 255];
    let pixels = [red, blue, red, blue];
    let Some(image) = PixmapRef::from_bytes(pixels.as_flattened(), Size::new(4, 1)) else {
      unreachable!("four pixels make a 4 by 1 image");
    };
    let Some(shader) = ImageShader::new(
      image,
      Affine::scale(0.5, 1.0),
      SpreadMethod::Pad,
      ImageFilter::Nearest,
      1.0,
    ) else {
      unreachable!("a half scale inverts");
    };
    let mut row = [[0; 4]; 2];

    shader.shade_row(0, 0, &mut row);

    assert_eq!(row, [red, red]);
  }
}
