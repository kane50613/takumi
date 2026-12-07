//! What a path fill paints with, after Skia's shaders: a solid color, a gradient, or an image as
//! `SkImageShader` samples one.

use takumi_core::{
  geometry::Point,
  paint::SpreadMethod,
  style::{Affine, BlendMode},
};

use crate::{
  blend::{
    blends_in_lowp, clamp_01, scale_premultiplied_pixel, store_unorm, unit_pixel, unorm_to_byte,
  },
  canvas::BilinearAxis,
  gradient::{ConstantAxis, Gradient},
  pipeline::{Highp, Lowp, Pipeline, Rgba},
  pixmap::PixmapRef,
  simd::Baseline,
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
  fn shade_row(shader: &Shader<'_>, x: i32, y: i32, out: &mut [Self]) {
    shader.shade_row(x, y, out);
  }

  /// `store_8888`.
  #[inline(always)]
  fn store_highp(color: Rgba, pixels: &mut [Self]) {
    for (lane, pixel) in pixels.iter_mut().enumerate() {
      *pixel = store_unorm(color.lane(lane));
    }
  }
}

impl ShadedPixel for [f32; 4] {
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
      Self::Solid(_) | Self::Image(_) => false,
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
  opacity: f32,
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
      opacity,
    })
  }

  fn shade_row(&self, x: i32, y: i32, out: &mut [[u8; 4]]) {
    let alpha = unorm_to_byte(self.opacity);
    let scaled = |pixel| scale_premultiplied_pixel(pixel, alpha);

    match self.filter {
      #[cfg(feature = "svg")]
      ImageFilter::Nearest => self.sample_row(x, y, out, Lowp, |u, v| scaled(self.nearest(u, v))),
      ImageFilter::Linear => match self.spread {
        SpreadMethod::Repeat => self.sample_row(x, y, out, Lowp, |u, v| {
          scaled(self.bilinear(u - 0.5, v - 0.5))
        }),
        SpreadMethod::Pad | SpreadMethod::Reflect => {
          self.sample_row(x, y, out, Lowp, |u, v| scaled(self.bilinear_clamped(u, v)))
        }
      },
    }
  }

  /// [`Self::shade_row`] as the `highp` stages carry the samples to the blend, unrounded and
  /// clamped by `clamp_01`.
  fn shade_row_highp(&self, x: i32, y: i32, out: &mut [[f32; 4]]) {
    let scaled = |pixel: [f32; 4]| clamp_01(pixel.map(|channel| channel * self.opacity));

    match self.filter {
      #[cfg(feature = "svg")]
      ImageFilter::Nearest => self.sample_row(x, y, out, Highp(Baseline), |u, v| {
        scaled(unit_pixel(self.nearest(u, v)))
      }),
      ImageFilter::Linear => self.sample_row(x, y, out, Highp(Baseline), |u, v| {
        scaled(self.bilinear_highp(u - 0.5, v - 0.5))
      }),
    }
  }

  /// `sample` at each pixel center of the row from `(x, y)`, mapped onto the image by `pipeline`.
  #[inline(always)]
  fn sample_row<P>(
    &self,
    x: i32,
    y: i32,
    out: &mut [P],
    pipeline: impl Pipeline,
    sample: impl Fn(f32, f32) -> P,
  ) {
    for (offset, pixel) in out.iter_mut().enumerate() {
      let (u, v) = pipeline.map_point(
        &self.device_to_image,
        x as f32 + offset as f32 + 0.5,
        y as f32 + 0.5,
      );

      *pixel = sample(u, v);
    }
  }

  /// `bilerp_clamp_8888`, which Skia's lowp pipeline runs for a clamped image: the four texels
  /// around the sample point `(u, v)`.
  fn bilinear_clamped(&self, u: f32, v: f32) -> [u8; 4] {
    let column = BilinearAxis::new(u, self.width);
    let row = BilinearAxis::new(v, self.height);
    let tap = |x: usize, y: usize| self.pixels[y * self.width as usize + x];

    column.mix_taps(
      row,
      [
        tap(column.floor(), row.floor()),
        tap(column.ceil(), row.floor()),
        tap(column.floor(), row.ceil()),
        tap(column.ceil(), row.ceil()),
      ],
    )
  }

  /// The highp `bilinear` sampler Skia runs for a repeated image: the four texels around `(u, v)`
  /// weighted by distance, in floats.
  fn bilinear(&self, u: f32, v: f32) -> [u8; 4] {
    let corners = self.bilinear_corners(u, v);

    std::array::from_fn(|channel| {
      let value: f32 = corners
        .iter()
        .map(|(texel, weight)| f32::from(texel[channel]) * weight)
        .sum();

      (value + 0.5) as u8
    })
  }

  /// `highp`'s `bilerp_clamp_8888`: [`Self::bilinear`] summed in fractions of 1, unrounded.
  fn bilinear_highp(&self, u: f32, v: f32) -> [f32; 4] {
    let corners = self.bilinear_corners(u, v);

    std::array::from_fn(|channel| {
      corners.iter().fold(0.0, |sum, (texel, weight)| {
        sum + weight * unit_pixel(*texel)[channel]
      })
    })
  }

  /// The four texels around `(u, v)` with their weights by distance.
  fn bilinear_corners(&self, u: f32, v: f32) -> [([u8; 4], f32); 4] {
    let origin = Point::new(u.floor(), v.floor());
    let fraction = Point::new(u - origin.x, v - origin.y);
    let left = self.column(origin.x);
    let right = self.column(origin.x + 1.0);
    let top = self.row_start(origin.y);
    let bottom = self.row_start(origin.y + 1.0);

    [
      (
        self.pixels[top + left],
        (1.0 - fraction.x) * (1.0 - fraction.y),
      ),
      (self.pixels[top + right], fraction.x * (1.0 - fraction.y)),
      (self.pixels[bottom + left], (1.0 - fraction.x) * fraction.y),
      (self.pixels[bottom + right], fraction.x * fraction.y),
    ]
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
