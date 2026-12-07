use takumi_core::{
  blur::{blur_alpha_region, blur_rgba, blur_rgba_mirrored_region, blur_rgba_region},
  geometry::{Placement, Size},
};

use crate::{Error, Result, checked_area};

pub(crate) use takumi_core::style::BlurType;

/// The pixels of `region` once a CSS blur `radius` blurs `mask` at `mask_at` in a transparent
/// `image`, which are all that is allocated of it.
pub(crate) fn blur_alpha_region_bytes(
  mask: &[u8],
  mask_at: Placement,
  image: Size<u32>,
  region: Placement,
  radius: f32,
  blur_type: BlurType,
) -> Vec<u8> {
  blur_alpha_region(mask, mask_at, image, region, blur_type.to_sigma(radius))
}

/// The pixels of `region` once a CSS blur `radius` blurs `source` at `source_at` in a transparent
/// `image`, which are all that is allocated of it.
pub(crate) fn blur_rgba_region_bytes(
  source: &[[u8; 4]],
  source_at: Placement,
  image: Size<u32>,
  region: Placement,
  radius: f32,
  blur_type: BlurType,
) -> Vec<u8> {
  blur_rgba_region(source, source_at, image, region, blur_type.to_sigma(radius)).into_flattened()
}

/// The pixels of `region` once a CSS blur `radius` blurs `region` from `canvas` (stride
/// `canvas_width`) as if mirrored by `padding` pixels on every side, without allocating the
/// padded intermediate buffer.
pub(crate) fn blur_rgba_mirrored_region_bytes(
  canvas: &[[u8; 4]],
  canvas_width: usize,
  region: Placement,
  padding: u32,
  radius: f32,
  blur_type: BlurType,
) -> Vec<u8> {
  blur_rgba_mirrored_region(
    canvas,
    canvas_width,
    region,
    padding,
    blur_type.to_sigma(radius),
  )
  .into_flattened()
}

/// Blurs premultiplied RGBA pixels in place by a CSS blur `radius`.
pub(crate) fn apply_blur_rgba_bytes(
  data: &mut [u8],
  width: u32,
  height: u32,
  radius: f32,
  blur_type: BlurType,
) -> Result<()> {
  let Some(expected) = checked_area(width, height, 4) else {
    return Ok(());
  };

  if data.len() != expected {
    return Err(Error::InvalidRgbaBufferLength {
      actual: data.len(),
      expected,
    });
  }
  blur_rgba(
    data.as_chunks_mut::<4>().0,
    width as usize,
    height as usize,
    blur_type.to_sigma(radius),
  );
  Ok(())
}

#[cfg(test)]
mod tests {
  use std::assert_matches;

  use super::{BlurType, apply_blur_rgba_bytes};
  use crate::Error;

  #[test]
  fn apply_blur_rgba_bytes_returns_error_for_invalid_buffer_length() {
    let mut data = vec![0u8; 3];

    assert_matches!(
      apply_blur_rgba_bytes(&mut data, 1, 1, 4.0, BlurType::Filter),
      Err(Error::InvalidRgbaBufferLength {
        actual: 3,
        expected: 4
      })
    );
  }
}
