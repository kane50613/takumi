//! `FilterResult::Builder::blur` and `FilterResult::rescale` in
//! [`SkImageFilterTypes.cpp`](https://skia.googlesource.com/skia/+/refs/heads/main/src/core/SkImageFilterTypes.cpp):
//! a sigma past `Raster8888BlurAlgorithm::maxSigma` blurs a copy of the image downscaled about its
//! centre, by halves and then the rest, until that sigma reaches 135, and the blur is drawn back
//! up. Every resample is the raster pipeline's lowp `bilerp_clamp_8888` in
//! [`SkRasterPipeline_opts.h`](https://skia.googlesource.com/skia/+/refs/heads/main/src/opts/SkRasterPipeline_opts.h),
//! which samples an 8888 image between its four nearest pixels in 16-bit fixed point.
//!
//! Approximate: the layer bounds are the whole image, where Chrome's are those of the layer that
//! holds the filtered content, which the downscaled grid aligns to, and the matrices compose in
//! single precision in an order that can differ from Skia's in the last bit.

use std::{array, borrow::Cow};

use super::{ImageBlur, MAX_BOX_SIGMA, Source, Span, TripleBox, blur_separable};

/// `kRoundEpsilon` in `SkImageFilterTypes.cpp`.
const ROUND_EPSILON: f32 = 1e-3;

/// The pixels of `region` once `image` is blurred by `blur`, row by row.
#[inline]
pub(super) fn blur<const N: usize>(
  image: Source<'_, N>,
  blur: ImageBlur,
  region: [Span; 2],
) -> Vec<[u8; N]> {
  let layer = image.window;
  let outset = blur.outset();
  let radii = [outset.x, outset.y];
  let output: [Span; 2] = array::from_fn(|a| region[a].intersect(layer[a].grow(radii[a])));
  let mut out = vec![[0; N]; region[0].len() * region[1].len()];

  if output.iter().any(|span| span.is_empty()) {
    return out;
  }

  let scale = blur.sigma.map(|sigma| {
    if sigma > MAX_BOX_SIGMA {
      MAX_BOX_SIGMA / sigma
    } else {
      1.0
    }
  });
  let steps = scale.map(downscale_steps);
  let (pixels, at) = if steps == [0; 2] {
    let boxes = blur
      .sigma
      .map(|sigma| TripleBox::of_image_filter(sigma.min(MAX_BOX_SIGMA)));

    (blur_separable(image, boxes, 0, output), output)
  } else {
    let sample: [Span; 2] = array::from_fn(|a| output[a].grow(radii[a]).intersect(layer[a]));

    match Downscaled::new(image, sample, scale, steps).blur(blur.sigma, output) {
      Some(blurred) => blurred,
      None => return out,
    }
  };

  let columns = at[0].offset_in(region[0]);

  for (row, line) in pixels.chunks_exact(at[0].len()).zip(
    out
      .chunks_exact_mut(region[0].len())
      .skip(at[1].offset_in(region[1]).start),
  ) {
    line[columns.clone()].copy_from_slice(row);
  }

  out
}

/// `downscale_step_count`: how many times the image is resampled to reach `scale`, all but the
/// last by half.
fn downscale_steps(scale: f32) -> u32 {
  // `SkNextLog2`
  let steps = ((1.0 / scale).ceil() as u32)
    .next_power_of_two()
    .trailing_zeros();

  if steps == 0 {
    return 0;
  }

  let last = scale * (1u32 << (steps - 1)) as f32;
  let limit = if steps == 1 { 1.0 - ROUND_EPSILON } else { 0.9 };

  if last >= limit { steps - 1 } else { steps }
}

/// A scale and a translation along one axis, a row or column of an `SkMatrix` that only scales
/// and translates.
#[derive(Clone, Copy, Debug)]
struct Scale {
  scale: f32,
  translate: f32,
}

impl Scale {
  /// `SkMatrix::RectToRect` along one axis.
  fn rect_to_rect(from: (f32, f32), to: (f32, f32)) -> Self {
    let scale = (to.1 - to.0) / (from.1 - from.0);

    Self {
      scale,
      translate: to.0 - from.0 * scale,
    }
  }

  /// This after a translation by `by`.
  fn after_translate(self, by: f32) -> Self {
    Self {
      scale: self.scale,
      translate: self.scale * by + self.translate,
    }
  }

  /// `SkMatrix::invert`.
  fn inverse(self) -> Self {
    let scale = 1.0 / self.scale;

    Self {
      scale,
      translate: -self.translate * scale,
    }
  }

  /// Where the raster pipeline samples for device pixel `pixel`: its centre through the inverse
  /// of this matrix, as `seed_shader` and `matrix_scale_translate` place it.
  fn sample_at(self, pixel: i64) -> f32 {
    let inverse = self.inverse();

    (pixel as f32 + 0.5).mul_add(inverse.scale, inverse.translate)
  }

  /// `Mapping::map<SkIRect>` of `span` in double precision, rounded out past `kRoundEpsilon`.
  fn map_span(self, span: Span) -> Span {
    let map = |at: i64| f64::from(self.scale) * at as f64 + f64::from(self.translate);
    let (a, b) = (map(span.start), map(span.end));
    let epsilon = f64::from(ROUND_EPSILON);

    Span::new(
      (a.min(b) + epsilon).floor() as i64,
      (a.max(b) - epsilon).ceil() as i64,
    )
  }

  /// `LayerSpace<SkMatrix>::inverseMapRect` of `span`.
  fn inverse_map_span(self, span: Span) -> Span {
    let map = |at: i64| (at as f64 - f64::from(self.translate)) / f64::from(self.scale);
    let (a, b) = (map(span.start), map(span.end));
    let epsilon = f64::from(ROUND_EPSILON);

    Span::new(
      (a.min(b) + epsilon).floor() as i64,
      (a.max(b) - epsilon).ceil() as i64,
    )
  }
}

/// The image `FilterResult::rescale` leaves, and the matrix from its pixels back to the layer's.
struct Downscaled<const N: usize> {
  pixels: Vec<[u8; N]>,
  size: [usize; 2],
  to_layer: [Scale; 2],
}

impl<const N: usize> Downscaled<N> {
  /// `image` within `sample` resampled by `steps` steps along each axis to `scale`.
  fn new(image: Source<'_, N>, sample: [Span; 2], scale: [f32; 2], mut steps: [u32; 2]) -> Self {
    let source = sample.map(|span| (span.start as f32, span.end as f32));
    let mut bounds = source;
    let mut pixels = Cow::Borrowed(image.pixels);
    let mut size = image.at.map(Span::len);
    let mut origin = image.at.map(|span| span.start);

    loop {
      let factor: [f32; 2] = array::from_fn(|a| match steps[a] {
        0 => 1.0,
        1 => sample[a].len() as f32 * scale[a] / (bounds[a].1 - bounds[a].0),
        _ => 0.5,
      });

      steps = steps.map(|steps| steps.saturating_sub(1));

      let scaled: [(f32, f32); 2] = array::from_fn(|a| scale_about_center(bounds[a], factor[a]));
      let target = scaled.map(round_out);
      // The surface sits one transparent pixel out from `target`, and the image it samples at
      // its own origin.
      let taps: [Vec<Tap>; 2] = array::from_fn(|a| {
        let to_device = Scale::rect_to_rect(bounds[a], scaled[a]);
        let device = Scale {
          scale: to_device.scale,
          translate: to_device.translate - (target[a].start - 1) as f32,
        }
        .after_translate(origin[a] as f32);

        (target[a].start..target[a].end)
          .map(|pixel| Tap::new(device.sample_at(pixel - (target[a].start - 1))))
          .collect()
      });

      pixels = Cow::Owned(resample(&pixels, size, &taps, Edge::Transparent));
      size = target.map(Span::len);
      origin = target.map(|span| span.start);
      bounds = scaled;

      if steps == [0; 2] {
        break;
      }
    }

    Self {
      pixels: pixels.into_owned(),
      size,
      to_layer: array::from_fn(|a| {
        Scale::rect_to_rect(bounds[a], source[a]).after_translate(origin[a] as f32)
      }),
    }
  }

  /// `FilterResult::Builder::blur` past the rescale: the image blurred at `sigma` mapped into its
  /// pixels, then drawn back up into the layer's pixels of `output`. Returns the pixels and where
  /// they lie, or none when nothing of the blur lands in `output`.
  fn blur(self, sigma: [f32; 2], output: [Span; 2]) -> Option<(Vec<[u8; N]>, [Span; 2])> {
    let sigma: [f32; 2] =
      array::from_fn(|a| (sigma[a] * (1.0 / self.to_layer[a].scale)).min(MAX_BOX_SIGMA));
    let blurred: [Span; 2] = array::from_fn(|a| {
      let reach = (3.0 * sigma[a]).ceil() as i64;

      Span::new(0, self.size[a] as i64)
        .grow(reach)
        .intersect(self.to_layer[a].inverse_map_span(output[a]))
    });

    if blurred.iter().any(|span| span.is_empty()) {
      return None;
    }

    let spans = self.size.map(|len| Span::new(0, len as i64));
    let pixels = blur_separable(
      Source {
        pixels: &self.pixels,
        at: spans,
        window: spans,
      },
      sigma.map(TripleBox::of_image_filter),
      0,
      blurred,
    );
    // Skia blurs one more pixel on each side and insets the result from it again, but the bitmap
    // device draws that inset image clamped to its own edges, through its transform.
    let to_layer: [Scale; 2] =
      array::from_fn(|a| self.to_layer[a].after_translate(blurred[a].start as f32));
    let at: [Span; 2] = array::from_fn(|a| {
      output[a].intersect(to_layer[a].map_span(Span::new(0, blurred[a].len() as i64)))
    });

    if at.iter().any(|span| span.is_empty()) {
      return None;
    }

    let taps: [Vec<Tap>; 2] = array::from_fn(|a| {
      (at[a].start..at[a].end)
        .map(|pixel| Tap::new(to_layer[a].sample_at(pixel)))
        .collect()
    });
    let size = blurred.map(Span::len);

    Some((resample(&pixels, size, &taps, Edge::Clamp), at))
  }
}

/// `scale_about_center`: `bounds` scaled by `factor` about its centre, which lands on zero.
fn scale_about_center(bounds: (f32, f32), factor: f32) -> (f32, f32) {
  let center = if factor == 1.0 {
    0.0
  } else {
    0.5 * bounds.0 + 0.5 * bounds.1
  };

  ((bounds.0 - center) * factor, (bounds.1 - center) * factor)
}

/// `RoundOut`: the pixels `bounds` touches past `kRoundEpsilon`.
fn round_out(bounds: (f32, f32)) -> Span {
  Span::new(
    (bounds.0 + ROUND_EPSILON).floor() as i64,
    (bounds.1 - ROUND_EPSILON).ceil() as i64,
  )
}

/// What a resample reads past an image's edges.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Edge {
  /// Transparent pixels, the one-pixel transparent ring Skia keeps around a layer.
  Transparent,
  /// The nearest edge pixel.
  Clamp,
}

/// One axis of a `bilerp_clamp_8888` sample: the first of the two pixels it reads, and how far
/// toward the second it lies, as a Q15 number from -1 to 1.
#[derive(Clone, Copy, Debug)]
struct Tap {
  first: i64,
  weight: i16,
}

impl Tap {
  /// The sample at `coordinate`, quantized to 16.16 fixed point half a pixel back.
  fn new(coordinate: f32) -> Self {
    let quantized = (65536.0 * coordinate + 0.5).floor() as i32 - 32768;

    Self {
      first: i64::from(quantized >> 16),
      weight: (quantized ^ 0x8000) as i16,
    }
  }
}

/// `pixels`, `size` wide and high, sampled at each pair of `taps`, row by row.
fn resample<const N: usize>(
  pixels: &[[u8; N]],
  size: [usize; 2],
  taps: &[Vec<Tap>; 2],
  edge: Edge,
) -> Vec<[u8; N]> {
  let [columns, rows] = taps;
  let index = |at: i64, len: usize| match edge {
    Edge::Clamp => Some(at.clamp(0, len as i64 - 1) as usize),
    Edge::Transparent => usize::try_from(at).ok().filter(|&at| at < len),
  };
  let pixel = |x: Option<usize>, y: Option<usize>| match (x, y) {
    (Some(x), Some(y)) => pixels[y * size[0] + x],
    _ => [0; N],
  };
  let mut out = Vec::with_capacity(columns.len() * rows.len());

  for row in rows {
    let [top, bottom] = [row.first, row.first + 1].map(|y| index(y, size[1]));

    for column in columns {
      let [left, right] = [column.first, column.first + 1].map(|x| index(x, size[0]));
      let [top_left, top_right, bottom_left, bottom_right] = [
        pixel(left, top),
        pixel(right, top),
        pixel(left, bottom),
        pixel(right, bottom),
      ];

      out.push(array::from_fn(|channel| {
        let lerp =
          |left: [u8; N], right: [u8; N]| lerp_x(column.weight, left[channel], right[channel]);

        lerp_y(
          row.weight,
          lerp(top_left, top_right),
          lerp(bottom_left, bottom_right),
        )
      }));
    }
  }

  out
}

/// `scaled_mult`: `_mm_mulhrs_epi16`, a Q15 product rounded.
fn scaled_mult(a: i16, b: i16) -> i32 {
  (i32::from(a) * i32::from(b) + 0x4000) >> 15
}

/// `lerpX` in `bilerp_clamp_8888_impl`: the two bytes lerped into a value 128 times as large.
fn lerp_x(weight: i16, left: u8, right: u8) -> u16 {
  let width = (i16::from(right) - i16::from(left)) << 7;
  let middle = (i32::from(right) + i32::from(left)) << 7;

  ((scaled_mult(weight, width) + middle + 1) as u16) >> 1
}

/// `lerpY` in `bilerp_clamp_8888_impl`: two `lerpX` values lerped back into a byte.
fn lerp_y(weight: i16, top: u16, bottom: u16) -> u8 {
  let width = bottom as i16 - top as i16;
  let middle = i32::from(bottom) + i32::from(top);

  (((scaled_mult(weight, width) + middle + 0x80) as u16) >> 8) as u8
}
