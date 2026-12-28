//! What a path fill paints with, after Skia's shaders: a solid color, a gradient, or an image as
//! `SkImageShader` samples one.

use takumi_core::style::BlendMode;

use crate::{
  blend::{blends_in_lowp, unit_pixel},
  gradient::{ConstantAxis, Gradient},
  pipeline::{Rgba, lanes, round_byte, store_pixels},
  sampler::ImageShader,
};

/// What a fill paints each pixel with.
pub(crate) enum Shader<'a> {
  /// One premultiplied color.
  Solid([u8; 4]),
  /// A gradient.
  Gradient(Gradient),
  /// An image.
  Image(ImageShader<'a>),
}

/// A pixel a shader's row holds: the bytes a draw stores, or the floats Skia's `highp` color
/// pipeline hands the blend after `clamp_01`.
pub(crate) trait ShadedPixel: Copy + Default {
  /// [`Shader::shade_row`] or [`Shader::shade_row_highp`].
  fn shade_row(shader: &Shader<'_>, x: i32, y: i32, out: &mut [Self]);

  /// The `highp` colors of the lanes `pixels` covers.
  fn store_highp(color: Rgba, pixels: &mut [Self]);
}

impl ShadedPixel for [u8; 4] {
  #[optimize(speed)]
  fn shade_row(shader: &Shader<'_>, x: i32, y: i32, out: &mut [Self]) {
    shader.shade_row(x, y, out);
  }

  /// `store_8888`.
  #[inline(always)]
  fn store_highp(color: Rgba, pixels: &mut [Self]) {
    let bytes = [&color.r, &color.g, &color.b, &color.a]
      .map(|channel| lanes(|lane| round_byte(channel[lane] * 255.0)));

    store_pixels(bytes, pixels);
  }
}

impl ShadedPixel for [f32; 4] {
  #[optimize(speed)]
  fn shade_row(shader: &Shader<'_>, x: i32, y: i32, out: &mut [Self]) {
    shader.shade_row_highp(x, y, out);
  }

  /// `clamp_01`, which ends the color pipeline.
  #[inline(always)]
  fn store_highp(mut color: Rgba, pixels: &mut [Self]) {
    color.clamp_01();

    for (lane, pixel) in pixels.iter_mut().enumerate() {
      *pixel = color.lane(lane);
    }
  }
}

impl Shader<'_> {
  /// The premultiplied colors of the `out.len()` pixels that start at `(x, y)` along a row, as a
  /// draw onto transparent pixels stores them.
  #[optimize(speed)]
  pub(crate) fn shade_row(&self, x: i32, y: i32, out: &mut [[u8; 4]]) {
    match self {
      Self::Solid(color) => out.fill(*color),
      Self::Gradient(gradient) => gradient.shade_row(x, y, out),
      Self::Image(image) => image.shade_row(x, y, out),
    }
  }

  /// [`Self::shade_row`] as the `highp` color pipeline hands the colors to the blend, unrounded and
  /// clamped by `clamp_01`.
  pub(crate) fn shade_row_highp(&self, x: i32, y: i32, out: &mut [[f32; 4]]) {
    match self {
      Self::Solid(color) => out.fill(unit_pixel(*color)),
      Self::Gradient(gradient) => gradient.shade_row_highp(x, y, out),
      Self::Image(image) => image.shade_row_highp(x, y, out),
    }
  }

  /// Whether Skia draws this shader in `mode` on its float `highp` pipeline, which it picks when a
  /// stage has no 8-bit `lowp` form.
  pub(crate) fn draws_in_highp(&self, mode: BlendMode) -> bool {
    let shader_needs_highp = match self {
      Self::Gradient(gradient) => gradient.needs_highp(),
      Self::Image(image) => image.needs_highp(),
      Self::Solid(_) => false,
    };

    shader_needs_highp || !blends_in_lowp(mode)
  }

  /// Whether every pixel the shader paints is opaque, Skia's `isOpaque`. An image never counts,
  /// as Skia's does only for an image whose alpha type is opaque.
  pub(crate) fn is_opaque(&self) -> bool {
    match self {
      Self::Solid(color) => color[3] == u8::MAX,
      Self::Gradient(gradient) => gradient.is_opaque(),
      Self::Image(_) => false,
    }
  }

  /// Whether the `dither` stage follows the shader.
  pub(crate) fn dithers(&self) -> bool {
    matches!(self, Self::Gradient(gradient) if gradient.dithers())
  }

  /// The axis along which the colors stay constant, if any, with the period they repeat at there.
  pub(crate) fn constant_axis(&self) -> Option<(ConstantAxis, usize)> {
    match self {
      Self::Solid(_) => Some((ConstantAxis::Vertical, 1)),
      Self::Gradient(gradient) => gradient.constant_axis(),
      Self::Image(_) => None,
    }
  }
}
