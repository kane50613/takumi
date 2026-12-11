use takumi_core::{
  blur::{blur_alpha_axes, blur_alpha_region, blur_rgba_axes},
  geometry::{Placement, Point, Size},
};

use crate::{Error, Result, checked_area};

pub(crate) use takumi_core::style::BlurType;

/// Blurs an alpha mask in place by a CSS blur `radius` along each device axis.
pub(crate) fn apply_blur_alpha_bytes(
  data: &mut [u8],
  width: u32,
  height: u32,
  radius: Point<f32>,
  blur_type: BlurType,
) -> Result<()> {
  let Some(expected) = checked_area(width, height, 1) else {
    return Ok(());
  };

  if data.len() != expected {
    return Err(Error::InvalidAlphaBufferLength {
      actual: data.len(),
      expected,
    });
  }
  blur_alpha_axes(
    data,
    width as usize,
    height as usize,
    radius.map(|radius| blur_type.to_sigma(radius)),
  );
  Ok(())
}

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

/// Blurs premultiplied RGBA pixels in place by a CSS blur `radius` along each device axis.
pub(crate) fn apply_blur_rgba_bytes(
  data: &mut [u8],
  width: u32,
  height: u32,
  radius: Point<f32>,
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
  blur_rgba_axes(
    data.as_chunks_mut::<4>().0,
    width as usize,
    height as usize,
    radius.map(|radius| blur_type.to_sigma(radius)),
  );
  Ok(())
}

#[cfg(test)]
mod tests {
  use std::assert_matches;

  use takumi_core::geometry::Point;

  use super::{BlurType, apply_blur_rgba_bytes};
  use crate::Error;

  #[test]
  fn apply_blur_rgba_bytes_returns_error_for_invalid_buffer_length() {
    let mut data = vec![0u8; 3];

    assert_matches!(
      apply_blur_rgba_bytes(&mut data, 1, 1, Point { x: 4.0, y: 4.0 }, BlurType::Filter),
      Err(Error::InvalidRgbaBufferLength {
        actual: 3,
        expected: 4
      })
    );
  }
}
