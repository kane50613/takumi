//! A picture halved as its rows arrive, as Skia builds a level of its mipmap with
//! `SkMipmapHQDownSampler::buildLevel`.
//! <https://skia.googlesource.com/skia/+/refs/heads/main/src/core/SkMipmapHQDownSampler.cpp>

use std::mem::{swap, take};

use crate::{geometry::Size, resources::image_buffer::ImageBuffer};

/// Builds one level of a picture's mipmap from the picture's rows, top first. It holds a row of
/// each level above and never the picture.
pub struct MipLevel {
  halvings: Vec<Halving>,
  pixels: Vec<u8>,
  size: Size<u32>,
}

impl MipLevel {
  /// Level `level` of a `source`-sized picture, where level 0 is the picture itself.
  pub fn new(source: Size<u32>, level: u32) -> Self {
    let mut size = source;
    let halvings = (0..level)
      .map(|_| {
        let halving = Halving::new(size);

        size = Size::new((size.width >> 1).max(1), (size.height >> 1).max(1));
        halving
      })
      .collect();

    Self {
      halvings,
      pixels: Vec::with_capacity(size.width as usize * size.height as usize * 4),
      size,
    }
  }

  /// The level of a picture of `size` that `SkMipmapAccessor` samples under a scale of `scale_x` by
  /// `scale_y`, or 0 past its mipmap's last one, where it samples the picture itself.
  pub fn for_scale(size: Size<u32>, scale_x: f32, scale_y: f32) -> u32 {
    let level = mip_level(scale_x, scale_y);

    if level > size.width.max(size.height).max(1).ilog2() {
      0
    } else {
      level
    }
  }

  /// Takes the next row of the picture, premultiplied.
  pub fn push_row(&mut self, row: &[[u8; 4]]) {
    push(&mut self.halvings, &mut self.pixels, row);
  }

  /// The level, `None` when rows are missing.
  pub fn finish(self) -> Option<ImageBuffer> {
    ImageBuffer::from_premultiplied_rgba(self.pixels, self.size.width, self.size.height)
  }
}

/// The mipmap level `SkMipmapAccessor` samples under `SkMipmapMode::kNearest` for a scale of
/// `scale_x` by `scale_y`: `SkMipmap::ComputeLevel` rounded, where level 0 is the image itself. It
/// takes the geometric mean of the scales, as Chrome builds Skia with
/// `SK_SUPPORT_LEGACY_ANISOTROPIC_MIPMAP_SCALE`.
fn mip_level(scale_x: f32, scale_y: f32) -> u32 {
  let scale = (scale_x * scale_y).sqrt();

  if scale >= 1.0 || scale <= 0.0 || !scale.is_finite() {
    return 0;
  }

  // The -0.5 bias emulates the GPU's sharpening mipmap option.
  let level = (-scale.log2() - 0.5).max(0.0);

  // `sk_float_round2int`.
  (level + 0.5).floor() as u32
}

fn push(halvings: &mut [Halving], pixels: &mut Vec<u8>, row: &[[u8; 4]]) {
  let Some((halving, rest)) = halvings.split_first_mut() else {
    pixels.extend_from_slice(row.as_flattened());
    return;
  };

  if halving.push_row(row) {
    let half = take(&mut halving.half);

    push(rest, pixels, &half);
    halving.half = half;
  }
}

/// One halving: size rounded down and at least 1. Along an axis an extent of 1 reads its one texel,
/// an odd one a 1-2-1 triangle over three, and an even one a 2x box. The eight `downsample_*`
/// kernels are the products of two of these.
struct Halving {
  source: Size<u32>,
  /// The rows taken so far.
  rows: u32,
  /// The last row filtered along x.
  across: Vec<[u16; 4]>,
  /// The rows of the next destination row, filtered along both axes.
  sums: Vec<[u16; 4]>,
  half: Vec<[u8; 4]>,
}

impl Halving {
  fn new(source: Size<u32>) -> Self {
    let width = (source.width >> 1).max(1) as usize;

    Self {
      source,
      rows: 0,
      across: vec![[0; 4]; width],
      sums: vec![[0; 4]; width],
      half: vec![[0; 4]; width],
    }
  }

  /// The power of two that the weights along an axis `extent` texels long add up to.
  fn shift(extent: u32) -> u32 {
    match extent {
      1 => 0,
      extent if extent % 2 == 1 => 2,
      _ => 1,
    }
  }

  /// Takes a row, and says whether it completed one in [`Self::half`].
  fn push_row(&mut self, row: &[[u8; 4]]) -> bool {
    let index = self.rows;
    let is_odd = self.source.height % 2 == 1;

    self.rows += 1;
    self.filter_across(row);

    let weight = 1 + u16::from(is_odd && index % 2 == 1);

    for (sum, across) in self.sums.iter_mut().zip(&self.across) {
      for (sum, across) in sum.iter_mut().zip(across) {
        *sum += weight * across;
      }
    }

    let is_complete = match self.source.height {
      1 => true,
      _ if is_odd => index > 0 && index.is_multiple_of(2),
      _ => index % 2 == 1,
    };

    if !is_complete {
      return false;
    }

    let shift = Self::shift(self.source.width) + Self::shift(self.source.height);

    for (half, sum) in self.half.iter_mut().zip(&self.sums) {
      *half = sum.map(|sum| (sum >> shift) as u8);
    }

    // The last row of a triangle is the first of the next.
    if is_odd {
      swap(&mut self.sums, &mut self.across);
    } else {
      self.sums.fill([0; 4]);
    }
    true
  }

  fn filter_across(&mut self, row: &[[u8; 4]]) {
    let wide = |texel: [u8; 4]| texel.map(u16::from);

    if self.source.width == 1 {
      self.across[0] = wide(row[0]);
    } else if self.source.width % 2 == 1 {
      for (across, texels) in self.across.iter_mut().zip(row.windows(3).step_by(2)) {
        let (left, middle, right) = (wide(texels[0]), wide(texels[1]), wide(texels[2]));

        for (channel, across) in across.iter_mut().enumerate() {
          *across = left[channel] + 2 * middle[channel] + right[channel];
        }
      }
    } else {
      for (across, [left, right]) in self.across.iter_mut().zip(row.as_chunks::<2>().0) {
        for (channel, across) in across.iter_mut().enumerate() {
          *across = u16::from(left[channel]) + u16::from(right[channel]);
        }
      }
    }
  }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
  use super::*;

  fn level(width: u32, height: u32, level: u32, pixels: &[[u8; 4]]) -> ImageBuffer {
    let mut mip = MipLevel::new(Size::new(width, height), level);

    for row in pixels.chunks_exact(width as usize) {
      mip.push_row(row);
    }
    mip.finish().unwrap()
  }

  /// `downsample_2_2` averages four texels with a truncating shift, and `downsample_3_3` weights
  /// nine by 1-2-1 on each axis.
  #[test]
  fn halving_matches_the_hq_kernels() {
    let even = [1, 2, 3, 5].map(|red| [red, 0, 0, 255]);

    assert_eq!(level(2, 2, 1, &even).data(), [2, 0, 0, 255]);

    let odd: [[u8; 4]; 9] = std::array::from_fn(|index| [index as u8 * 16, 0, 0, 255]);

    // (0 + 2*16 + 32 + 2*48 + 4*64 + 2*80 + 96 + 2*112 + 128) / 16.
    assert_eq!(level(3, 3, 1, &odd).data(), [64, 0, 0, 255]);
    // `downsample_1_3`: (0 + 2*255 + 255) / 4, truncated.
    assert_eq!(
      level(1, 3, 1, &[[0; 4], [255; 4], [255; 4]]).data(),
      [191; 4]
    );
  }

  /// A quarter scale rounds `-log2(1/4) - 0.5` to level 2, and a scale just under a half to 1.
  #[test]
  fn the_mip_level_rounds_the_biased_log() {
    assert_eq!(mip_level(0.25, 0.25), 2);
    assert_eq!(mip_level(0.45, 0.45), 1);
    assert_eq!(mip_level(0.8, 0.8), 0);
    assert_eq!(mip_level(1.0, 0.25), 1);
  }

  /// A row between two triangles counts in both.
  #[test]
  fn odd_rows_share_the_one_between_them() {
    let column = [0, 0, 64, 0, 0].map(|value| [value; 4]);
    let halved = level(1, 5, 1, &column);

    assert_eq!((halved.width(), halved.height()), (1, 2));
    assert_eq!(halved.data(), [16; 8]);
  }

  #[test]
  fn a_level_is_the_level_above_halved() {
    let picture: Vec<[u8; 4]> = (0..13 * 10)
      .map(|index| [index as u8, (index * 7) as u8, (index * 31) as u8, 255])
      .collect();
    let first = level(13, 10, 1, &picture);

    assert_eq!(
      level(13, 10, 2, &picture).data(),
      level(6, 5, 1, first.data().as_chunks().0).data()
    );
  }

  #[test]
  fn missing_rows_make_no_level() {
    let mut mip = MipLevel::new(Size::new(2, 4), 1);

    mip.push_row(&[[0; 4]; 2]);
    assert!(mip.finish().is_none());
  }
}
