//! Skia's analytic rect blur, `SkBlurMask::BlurRect` in
//! [`SkBlurMask.cpp`](https://skia.googlesource.com/skia/+/refs/heads/main/src/core/SkBlurMask.cpp):
//! a profile of a blurred half-plane, from the integral of three convolved boxes, looked up across
//! each axis and multiplied.

use takumi_core::geometry::Rect;

use crate::{int_rect::IntRect, mul_div_255};

/// `SkBlurMask::BlurRect` at a sigma: its profile and the margin it grows a rect by.
pub(crate) struct RectBlur {
  sigma: f32,
  profile: Vec<u8>,
  pad: i32,
}

impl RectBlur {
  /// The blur at `sigma`, or none where its profile is empty.
  pub(crate) fn new(sigma: f32) -> Option<Self> {
    let size = profile_size(sigma)?;

    Some(Self {
      sigma,
      profile: compute_blur_profile(size, sigma),
      pad: size / 2,
    })
  }

  /// The pixels the blur of `rect` covers, its edges grown by the margin and rounded.
  pub(crate) fn bounds(&self, rect: Rect<f32>) -> Option<IntRect> {
    let pad = self.pad as f32;

    IntRect::checked_from_edges(
      round_to_int(rect.left - pad),
      round_to_int(rect.top - pad),
      round_to_int(rect.right + pad),
      round_to_int(rect.bottom + pad),
    )
  }

  /// The blurred coverage over `bounds`, row by row: a profile across each axis, multiplied as
  /// `SkMulDiv255Round` does.
  pub(crate) fn render(&self, bounds: IntRect) -> Vec<u8> {
    let horizontal = self.scanline(bounds.width());
    let vertical = self.scanline(bounds.height());

    vertical
      .iter()
      .flat_map(|&row| {
        horizontal
          .iter()
          .map(move |&column| mul_div_255(column, row))
      })
      .collect()
  }

  /// `SkBlurMask::ComputeBlurredScanline`: the profile across `width` pixels, looked up from both
  /// edges when it fits and integrated afresh when the edges' profiles overlap.
  fn scanline(&self, width: u32) -> Vec<u8> {
    let profile_size = self.profile.len() as u32;
    // Skia keeps these unsigned, so a width short of the profile wraps.
    let sharp = width.wrapping_sub(profile_size);
    let center = (profile_size & !1) as i32 - 1;
    let sharp_width = sharp.wrapping_sub(center as u32) as i32;
    let two_sigma = 2.0 * self.sigma;

    (0..width)
      .map(|x| {
        if profile_size <= sharp {
          self.lookup(x as i32, width as i32, sharp_width)
        } else {
          let span = sharp as f32 / two_sigma;
          let gi_x = 1.5 - (x as f32 + 0.5) / two_sigma;

          (255.0 * (gaussian_integral(gi_x) - gaussian_integral(gi_x + span))) as u8
        }
      })
      .collect()
  }

  /// `SkBlurMask::ProfileLookup`: the profile at how far `location` lies outside the sharp edge.
  fn lookup(&self, location: i32, blurred_width: i32, sharp_width: i32) -> u8 {
    let dx = (((location << 1) + 1) - blurred_width).abs() - sharp_width;

    self.profile[(dx >> 1).max(0) as usize]
  }
}

/// `SkScalarCeilToInt(6 * sigma)`, or none where it is not positive.
fn profile_size(sigma: f32) -> Option<i32> {
  let size = (6.0 * sigma).ceil() as i32;

  (size > 0).then_some(size)
}

/// `SkBlurMask::ComputeBlurProfile`: the coverage a blurred half-plane leaves at each pixel past
/// its edge, from full at the first.
fn compute_blur_profile(size: i32, sigma: f32) -> Vec<u8> {
  let center = size >> 1;
  let inverse = 1.0 / (2.0 * sigma);

  (0..size)
    .map(|x| {
      if x == 0 {
        return 255;
      }

      let scaled_x = ((center - x) as f32 - 0.5) * inverse;

      255 - (255.0 * gaussian_integral(scaled_x)) as u8
    })
    .collect()
}

/// `gaussianIntegral` in `SkBlurMask.cpp`: how much of three convolved unit boxes lies past `x`.
fn gaussian_integral(x: f32) -> f32 {
  if x > 1.5 {
    return 0.0;
  }
  if x < -1.5 {
    return 1.0;
  }

  let x2 = x * x;
  let x3 = x2 * x;

  if x > 0.5 {
    return 0.5625 - (x3 / 6.0 - 3.0 * x2 * 0.25 + 1.125 * x);
  }
  if x > -0.5 {
    return 0.5 - (0.75 * x - x3 / 3.0);
  }

  0.4375 + (-x3 / 6.0 - 3.0 * x2 * 0.25 - 1.125 * x)
}

/// `SkScalarRoundToInt`: `floor(x + 0.5)`.
fn round_to_int(x: f32) -> i32 {
  (x + 0.5).floor() as i32
}
