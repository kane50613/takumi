//! What Chrome's CPU raster draws for a bitmap image. cc's `SoftwareImageDecodeCache` scales a
//! minified image to the mip level `MipMapUtil` picks with `SkPixmap::scalePixels`, which samples a
//! level of Skia's own mipmap built by `SkMipmapHQDownSampler`, and the page then draws that level
//! bilinearly.
//! <https://chromium.googlesource.com/chromium/src/+/refs/heads/main/cc/tiles/software_image_decode_cache_utils.cc>
//! <https://skia.googlesource.com/skia/+/refs/heads/main/src/core/SkMipmapHQDownSampler.cpp>

use takumi_core::{
  geometry::{Rect, Size},
  math::{NEARLY_ZERO, nearly_zero},
  style::{Affine, ImageScalingAlgorithm},
};

use crate::{
  int_rect::IntRect,
  pixmap::{Pixmap, PixmapRef},
  sampler::{Bilerp, BilinearAxis, BilinearColumns},
};

/// The pixels cc's `SoftwareImageDecodeCache` hands a draw of an image, after
/// `CacheKey::FromDrawImage`. Approximate where cc starts elsewhere: an image past cc's subrect
/// threshold still draws whole at level 0, where cc copies the drawn subset out first. A JPEG
/// decodes from its full-size pixels, where cc has libjpeg decode it scaled. A buffer takumi-core
/// decoded pre-scaled to its box decodes from that buffer, where cc starts from the full image.
pub(crate) enum DecodedImage {
  /// The image itself.
  Original,
  /// The drawn subset of the image scaled to a mip level.
  MipLevel {
    pixmap: Pixmap,
    /// Maps the image's pixels onto `pixmap`'s.
    image_to_level: Affine,
  },
  /// Nothing, for a draw that rounds to no pixels, as cc's software cache skips it. cc's GPU
  /// cache rounds the size up instead and draws the 1×1 level.
  Empty,
}

impl DecodedImage {
  /// What cc decodes for a draw of the `subset` of `image` under `image_to_device`.
  pub(crate) fn new(
    image: PixmapRef<'_>,
    subset: IntRect,
    image_to_device: Affine,
    algorithm: ImageScalingAlgorithm,
  ) -> Self {
    let Some(subset) = image.bounds().intersection(&subset) else {
      return Self::Empty;
    };
    let source = subset.size();
    let Some((scale_x, scale_y)) = draw_scale(image_to_device) else {
      return Self::Original;
    };
    // `SkScalarRoundToInt`.
    let target = |extent: u32, scale: f32| ((extent as f32 * scale).abs() + 0.5).floor() as u32;
    let target = Size::new(
      target(source.width, scale_x),
      target(source.height, scale_y),
    );

    if target.width == 0 || target.height == 0 {
      return Self::Empty;
    }

    let level = decode_level(source, target);

    if level == 0 || algorithm == ImageScalingAlgorithm::Pixelated {
      return Self::Original;
    }

    let size = decode_size(source, level);
    let pixmap = if subset == image.bounds() {
      scale_pixels(image, size)
    } else {
      image
        .clone_rect(subset)
        .and_then(|cropped| scale_pixels(cropped.as_ref(), size))
    };
    // A level whose byte length overflows, or a subset that comes out empty, leaves the image to
    // draw itself.
    let Some(pixmap) = pixmap else {
      return Self::Original;
    };

    Self::MipLevel {
      pixmap,
      image_to_level: Affine::scale(
        size.width as f32 / source.width as f32,
        size.height as f32 / source.height as f32,
      ) * Affine::translation(-subset.left as f32, -subset.top as f32),
    }
  }

  /// The pixels a draw of `image` samples, none where it draws nothing.
  pub(crate) fn pixmap<'a>(&'a self, image: PixmapRef<'a>) -> Option<PixmapRef<'a>> {
    match self {
      Self::Original => Some(image),
      Self::MipLevel { pixmap, .. } => Some(pixmap.as_ref()),
      Self::Empty => None,
    }
  }

  /// Maps the image's pixels onto [`Self::pixmap`]'s.
  pub(crate) fn image_to_pixmap(&self) -> Affine {
    match self {
      Self::MipLevel { image_to_level, .. } => *image_to_level,
      Self::Original | Self::Empty => Affine::IDENTITY,
    }
  }
}

/// cc's `ExtractScale` of `image_to_device`: its diagonal when it only scales and translates, else
/// the column lengths `SkMatrix::decomposeScale` finds, none where those are nearly zero.
fn draw_scale(image_to_device: Affine) -> Option<(f32, f32)> {
  let Affine { a, b, c, d, .. } = image_to_device;

  if b == 0.0 && c == 0.0 {
    return Some((a, d));
  }

  // `SkPoint::Length`.
  let (x, y) = ((a * a + b * b).sqrt(), (c * c + d * d).sqrt());

  (x.is_finite() && y.is_finite() && !nearly_zero(x, NEARLY_ZERO) && !nearly_zero(y, NEARLY_ZERO))
    .then_some((x, y))
}

/// `MipMapUtil::GetLevelForSize`: the deepest level whose next one is still no smaller than
/// `target` on either axis.
fn decode_level(source: Size<u32>, target: Size<u32>) -> u32 {
  (0..u32::BITS - 1)
    .find(|&level| {
      let next = decode_size(source, level + 1);
      let current = decode_size(source, level);

      next.width < target.width
        || next.height < target.height
        || (current.width == 1 && current.height == 1)
    })
    .unwrap_or(0)
}

/// `MipMapUtil::GetSizeForLevel`: each axis divided by `2^level`, rounded up, and at least 1.
fn decode_size(source: Size<u32>, level: u32) -> Size<u32> {
  let axis = |extent: u32| (extent.saturating_add((1 << level) - 1) >> level).max(1);

  Size::new(axis(source.width), axis(source.height))
}

/// `SkPixmap::scalePixels` of `image` into `size` under `SkSamplingOptions(SkFilterMode::kLinear,
/// SkMipmapMode::kNearest)`: each pixel sampled with `bilerp_clamp_8888` from the level of
/// `image`'s mipmap that `SkMipmapAccessor` picks.
fn scale_pixels(image: PixmapRef<'_>, size: Size<u32>) -> Option<Pixmap> {
  if size.width == image.width() && size.height == image.height() {
    return Some(image.to_owned());
  }

  // The inverse of `SkMatrix::RectToRect` from the image onto `size`, which `SkMipmapAccessor`
  // takes the scale back out of.
  let inverse_x = 1.0 / (size.width as f32 / image.width() as f32);
  let inverse_y = 1.0 / (size.height as f32 / image.height() as f32);
  let level = accessor_level(image, 1.0 / inverse_x, 1.0 / inverse_y);
  let upper = mipmap_level_pixels(image, level)?;
  let upper = upper.as_ref().map_or(image, Pixmap::as_ref);
  // `fUpperInv` concatenated after the shader's inverse matrix.
  let to_upper_x = upper.width() as f32 / image.width() as f32 * inverse_x;
  let to_upper_y = upper.height() as f32 / image.height() as f32 * inverse_y;
  let bilerp = Bilerp::for_draw(
    Rect::from_xywh(0.0, 0.0, size.width as f32, size.height as f32),
    Affine::scale(to_upper_x, to_upper_y),
  );
  let columns = (0..size.width)
    .map(|x| BilinearAxis::new((x as f32 + 0.5) * to_upper_x, upper.width(), bilerp))
    .collect();
  let columns = BilinearColumns::new(upper, columns);
  let mut scaled = Pixmap::new(size)?;

  for (y, row) in scaled
    .pixels_mut()
    .chunks_exact_mut(size.width as usize)
    .enumerate()
  {
    let axis = BilinearAxis::new((y as f32 + 0.5) * to_upper_y, upper.height(), bilerp);

    columns.fill(axis, row);
  }

  Some(scaled)
}

/// The level of `image`'s mipmap that `SkMipmapAccessor` samples for a draw under
/// `image_to_device` with `SkMipmapMode::kNearest`, as Skia's font scalers draw a bitmap glyph, and
/// the map from `image`'s pixels onto it. `None` where it samples the image itself.
pub(crate) fn mipmap_level(
  image: PixmapRef<'_>,
  image_to_device: Affine,
) -> Option<(Pixmap, Affine)> {
  let inverse = image_to_device.skia_invert()?;
  // `SkMatrix::decomposeScale` of the inverse, which `SkMipmapAccessor` takes the scale out of.
  let inverse_x = (inverse.a * inverse.a + inverse.b * inverse.b).sqrt();
  let inverse_y = (inverse.c * inverse.c + inverse.d * inverse.d).sqrt();
  let level = mipmap_level_pixels(
    image,
    accessor_level(image, 1.0 / inverse_x, 1.0 / inverse_y),
  )??;
  let image_to_level = Affine::scale(
    level.width() as f32 / image.width() as f32,
    level.height() as f32 / image.height() as f32,
  );

  Some((level, image_to_level))
}

/// [`mip_level`] for `image`, or 0 past its mipmap's last level, where `SkMipmapAccessor` samples
/// the image itself.
fn accessor_level(image: PixmapRef<'_>, scale_x: f32, scale_y: f32) -> u32 {
  let level = mip_level(scale_x, scale_y);

  if level > image.width().max(image.height()).ilog2() {
    0
  } else {
    level
  }
}

/// Level `level` of `image`'s mipmap, `Some(None)` for level 0, the image itself.
fn mipmap_level_pixels(image: PixmapRef<'_>, level: u32) -> Option<Option<Pixmap>> {
  let mut upper = None;

  for _ in 0..level {
    upper = Some(downsample(upper.as_ref().map_or(image, Pixmap::as_ref))?);
  }

  Some(upper)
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

/// The next level of `SkMipmap` below `source`, half its size rounded down and at least 1, filtered
/// as `SkMipmapHQDownSampler::buildLevel` filters it.
fn downsample(source: PixmapRef<'_>) -> Option<Pixmap> {
  let size = Size::new((source.width() >> 1).max(1), (source.height() >> 1).max(1));
  let columns = filter_taps(source.width());
  let rows = filter_taps(source.height());
  let shift = (columns.iter().sum::<u16>() * rows.iter().sum::<u16>()).trailing_zeros();
  let stride = source.width() as usize;
  let pixels = source.pixels();
  let mut level = Pixmap::new(size)?;
  let mut sums = vec![[0_u16; 4]; stride];
  // Four 16-bit channels to a word, none of which carries into the next.
  let mut halves = vec![0_u64; size.width as usize];

  for (y, row) in level
    .pixels_mut()
    .chunks_exact_mut(size.width as usize)
    .enumerate()
  {
    sums.fill([0; 4]);
    halves.fill(0);

    for (texels, weight) in pixels[2 * y * stride..].chunks_exact(stride).zip(rows) {
      for (sum, &channel) in sums
        .as_flattened_mut()
        .iter_mut()
        .zip(texels.as_flattened())
      {
        *sum += weight * u16::from(channel);
      }
    }
    for (dx, &weight) in columns.iter().enumerate() {
      for (half, &sum) in halves.iter_mut().zip(sums[dx..].iter().step_by(2)) {
        *half += u64::from(weight) * bytemuck::cast::<[u16; 4], u64>(sum);
      }
    }
    for (out, sum) in row
      .as_flattened_mut()
      .iter_mut()
      .zip(bytemuck::cast_slice::<u64, u16>(&halves))
    {
      *out = (sum >> shift) as u8;
    }
  }

  Some(level)
}

/// The weights `SkMipmapHQDownSampler` gives the texels one destination texel reads along an axis
/// `extent` texels long: the one texel where it is 1, a 1-2-1 triangle over three where it is odd,
/// and a 2x box where it is even. Its eight `downsample_*` kernels are the products of two of these.
fn filter_taps(extent: u32) -> &'static [u16] {
  match extent {
    1 => &[1],
    extent if extent % 2 == 1 => &[1, 2, 1],
    _ => &[1, 1],
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn pixmap(width: u32, height: u32, pixels: &[[u8; 4]]) -> Pixmap {
    let mut pixmap = Pixmap::new(Size::new(width, height)).unwrap();

    pixmap.pixels_mut().copy_from_slice(pixels);
    pixmap
  }

  /// cc rounds a level's size up, so a 101 px image has a 51 px first level.
  #[test]
  fn decode_levels_round_up_and_stop_before_the_target() {
    let source = Size::new(101, 40);

    assert_eq!(decode_size(source, 1), Size::new(51, 20));
    assert_eq!(decode_size(source, 3), Size::new(13, 5));
    assert_eq!(decode_level(source, Size::new(60, 24)), 0);
    assert_eq!(decode_level(source, Size::new(51, 20)), 1);
    assert_eq!(decode_level(source, Size::new(26, 10)), 2);
    assert_eq!(decode_level(source, Size::new(25, 10)), 2);
    assert_eq!(decode_level(Size::new(1, 1), Size::new(1, 1)), 0);
  }

  /// `downsample_2_2` averages four texels with a truncating shift, and `downsample_3_3` weights
  /// nine by 1-2-1 on each axis.
  #[test]
  fn downsampling_matches_the_hq_kernels() {
    let even = pixmap(
      2,
      2,
      &[
        [1, 0, 0, 255],
        [2, 0, 0, 255],
        [3, 0, 0, 255],
        [5, 0, 0, 255],
      ],
    );

    assert_eq!(
      downsample(even.as_ref()).unwrap().as_ref().pixels(),
      &[[2, 0, 0, 255]]
    );

    let odd: Vec<[u8; 4]> = (0..9).map(|index| [index * 16, 0, 0, 255]).collect();
    let odd = pixmap(3, 3, &odd);

    // (0 + 2*16 + 32 + 2*48 + 4*64 + 2*80 + 96 + 2*112 + 128) / 16.
    assert_eq!(
      downsample(odd.as_ref()).unwrap().as_ref().pixels(),
      &[[64, 0, 0, 255]]
    );

    let column = pixmap(1, 3, &[[0; 4], [255; 4], [255; 4]]);

    // `downsample_1_3`: (0 + 2*255 + 255) / 4, truncated.
    assert_eq!(
      downsample(column.as_ref()).unwrap().as_ref().pixels(),
      &[[191; 4]]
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

  /// A 4x4 checkerboard of black and white scaled to a quarter decodes to the average grey.
  #[test]
  fn a_quarter_scale_decodes_a_checkerboard_to_grey() {
    let pixels: Vec<[u8; 4]> = (0..16)
      .map(|index| {
        if (index % 4 + index / 4) % 2 == 0 {
          [0, 0, 0, 255]
        } else {
          [255; 4]
        }
      })
      .collect();
    let image = pixmap(4, 4, &pixels);
    let decoded = DecodedImage::new(
      image.as_ref(),
      image.as_ref().bounds(),
      Affine::scale(0.25, 0.25),
      ImageScalingAlgorithm::Auto,
    );

    assert_eq!(
      decoded.pixmap(image.as_ref()).unwrap().pixels(),
      &[[127, 127, 127, 255]]
    );
  }

  /// A glyph drawn at a quarter samples level 2 of Skia's mipmap, and one at 0.8 the bitmap itself.
  #[test]
  fn a_quarter_scale_draw_samples_the_second_mipmap_level() {
    let image = pixmap(16, 16, &[[255; 4]; 256]);
    let (level, image_to_level) = mipmap_level(image.as_ref(), Affine::scale(0.25, 0.25)).unwrap();

    assert_eq!((level.width(), level.height()), (4, 4));
    assert_eq!(image_to_level, Affine::scale(0.25, 0.25));
    assert!(mipmap_level(image.as_ref(), Affine::scale(0.8, 0.8)).is_none());
  }
}
