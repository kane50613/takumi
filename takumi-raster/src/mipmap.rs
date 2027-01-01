//! What Chrome's CPU raster draws for a bitmap image. cc's `SoftwareImageDecodeCache` scales a
//! minified image to the mip level `MipMapUtil` picks with `SkPixmap::scalePixels`, which samples a
//! level of Skia's own mipmap built by `SkMipmapHQDownSampler`, and the page then draws that level
//! bilinearly.
//! <https://chromium.googlesource.com/chromium/src/+/refs/heads/main/cc/tiles/software_image_decode_cache_utils.cc>
//! <https://skia.googlesource.com/skia/+/refs/heads/main/src/core/SkMipmapHQDownSampler.cpp>

use std::sync::Arc;
use takumi_core::{
  Cache,
  geometry::{Rect, Size},
  math::{NEARLY_ZERO, nearly_zero},
  resources::{image_buffer::ImageBuffer, mip_level::MipLevel},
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
    pixels: Arc<ImageBuffer>,
    /// Maps the image's pixels onto `pixels`.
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
    Self::decode(image, subset, image_to_device, algorithm, None)
  }

  pub(crate) fn decode(
    image: PixmapRef<'_>,
    subset: IntRect,
    image_to_device: Affine,
    algorithm: ImageScalingAlgorithm,
    cache: Option<(&Cache, &ImageBuffer)>,
  ) -> Self {
    let Some(subset) = image.bounds().intersection(&subset) else {
      return Self::Empty;
    };
    let source = subset.size();
    let Some(size) = sampled_size(source, image_to_device, algorithm) else {
      return Self::Empty;
    };

    if size == source {
      return Self::Original;
    }

    let scale = || scale_pixels(image, subset, size).map(Arc::new);
    let pixels = match cache.filter(|(_, source)| !source.is_one_off()) {
      Some((cache, source)) => {
        let origin = (subset.left as u32, subset.top as u32);
        let drawn = (subset.width(), subset.height());

        cache.encoded_image(source, ((origin, drawn), (size.width, size.height)), scale)
      }
      None => scale(),
    };
    // A level whose byte length overflows, or a subset that comes out empty, leaves the image to
    // draw itself.
    let Some(pixels) = pixels else {
      return Self::Original;
    };

    Self::MipLevel {
      pixels,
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
      Self::MipLevel { pixels, .. } => PixmapRef::try_from(pixels.as_ref()).ok(),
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

/// The size cc decodes a `source`-sized image at for a draw under `image_to_device`: its own where
/// the draw samples the image itself, none where the draw rounds to no pixels.
pub(crate) fn sampled_size(
  source: Size<u32>,
  image_to_device: Affine,
  algorithm: ImageScalingAlgorithm,
) -> Option<Size<u32>> {
  let Some((scale_x, scale_y)) = draw_scale(image_to_device) else {
    return Some(source);
  };
  // `SkScalarRoundToInt`.
  let target = |extent: u32, scale: f32| ((extent as f32 * scale).abs() + 0.5).floor() as u32;
  let target = Size::new(
    target(source.width, scale_x),
    target(source.height, scale_y),
  );

  if target.width == 0 || target.height == 0 {
    return None;
  }

  let level = decode_level(source, target);

  Some(
    if level == 0 || algorithm == ImageScalingAlgorithm::Pixelated {
      source
    } else {
      decode_size(source, level)
    },
  )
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
fn scale_pixels(image: PixmapRef<'_>, subset: IntRect, size: Size<u32>) -> Option<ImageBuffer> {
  let source = subset.size();
  // The inverse of `SkMatrix::RectToRect` from the image onto `size`, which `SkMipmapAccessor`
  // takes the scale back out of.
  let inverse_x = 1.0 / (size.width as f32 / source.width as f32);
  let inverse_y = 1.0 / (size.height as f32 / source.height as f32);
  let level = MipLevel::for_scale(source, 1.0 / inverse_x, 1.0 / inverse_y);
  let pixels;
  let upper = if level == 0 && subset == image.bounds() {
    image
  } else {
    pixels = mipmap_level_pixels(image, subset, level)?;
    PixmapRef::try_from(&pixels).ok()?
  };
  // `fUpperInv` concatenated after the shader's inverse matrix.
  let to_upper_x = upper.width() as f32 / source.width as f32 * inverse_x;
  let to_upper_y = upper.height() as f32 / source.height as f32 * inverse_y;
  let bilerp = Bilerp::for_draw(
    Rect::from_xywh(0.0, 0.0, size.width as f32, size.height as f32),
    Affine::scale(to_upper_x, to_upper_y),
  );
  let columns = (0..size.width)
    .map(|x| BilinearAxis::new((x as f32 + 0.5) * to_upper_x, upper.width(), bilerp))
    .collect();
  let mut columns = BilinearColumns::new(upper, columns);
  let mut scaled = Pixmap::new(size)?;

  for (y, row) in scaled
    .pixels_mut()
    .chunks_exact_mut(size.width as usize)
    .enumerate()
  {
    let axis = BilinearAxis::new((y as f32 + 0.5) * to_upper_y, upper.height(), bilerp);

    columns.fill(axis, row);
  }

  ImageBuffer::from_premultiplied_rgba(scaled.take(), size.width, size.height)
}

/// The level of the mipmap of an image of `size` that `SkMipmapAccessor` samples for a draw under
/// `image_to_device` with `SkMipmapMode::kNearest`, as Skia's font scalers draw a bitmap glyph,
/// where level 0 is the image itself.
pub(crate) fn glyph_level(size: Size<u32>, image_to_device: Affine) -> u32 {
  let Some(inverse) = image_to_device.skia_invert() else {
    return 0;
  };
  // `SkMatrix::decomposeScale` of the inverse, which `SkMipmapAccessor` takes the scale out of.
  let inverse_x = (inverse.a * inverse.a + inverse.b * inverse.b).sqrt();
  let inverse_y = (inverse.c * inverse.c + inverse.d * inverse.d).sqrt();

  MipLevel::for_scale(size, 1.0 / inverse_x, 1.0 / inverse_y)
}

/// Feed the cropped rows directly into the mipmap without copying the crop.
fn mipmap_level_pixels(image: PixmapRef<'_>, subset: IntRect, level: u32) -> Option<ImageBuffer> {
  let mut mip = MipLevel::new(subset.size(), level);

  for row in image
    .pixels()
    .chunks_exact(image.width() as usize)
    .skip(subset.top as usize)
    .take(subset.height() as usize)
  {
    mip.push_row(&row[subset.left as usize..subset.right as usize]);
  }
  mip.finish()
}

#[cfg(test)]
mod tests {
  use super::*;

  fn pixmap(width: u32, height: u32, pixels: &[[u8; 4]]) -> Pixmap {
    let mut pixmap = Pixmap::new(Size::new(width, height)).unwrap();

    pixmap.pixels_mut().copy_from_slice(pixels);
    pixmap
  }

  #[test]
  fn cached_scales_distinguish_the_crop_and_size() {
    let pixels = (0..32).flat_map(|x| [x, 0, 0, 255]).collect();
    let source = ImageBuffer::from_premultiplied_rgba(pixels, 8, 4).unwrap();
    let image = PixmapRef::try_from(&source).unwrap();
    let cache = Cache::default();
    let sample_crop = |x, height, scale| {
      let decoded = DecodedImage::decode(
        image,
        IntRect::from_size(x, 0, 4, height),
        Affine::scale(scale, scale),
        ImageScalingAlgorithm::Auto,
        Some((&cache, &source)),
      );
      decoded.pixmap(image).unwrap().pixels()[0]
    };
    let sample = |x, scale| sample_crop(x, 4, scale);
    assert_eq!(sample(0, 0.5), [4, 0, 0, 255]);
    assert_eq!(sample(0, 0.5), [4, 0, 0, 255]);
    assert_eq!(sample(4, 0.5), [8, 0, 0, 255]);
    assert_eq!(sample(0, 0.25), [13, 0, 0, 255]);
    assert_eq!(cache.stats().images.hits, 1);

    let odd = sample_crop(0, 3, 0.5);
    assert_eq!(sample_crop(0, 3, 0.5), odd);
    assert_eq!(cache.stats().images.hits, 2);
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
    let size = Size::new(16, 16);

    assert_eq!(glyph_level(size, Affine::scale(0.25, 0.25)), 2);
    assert_eq!(glyph_level(size, Affine::scale(0.8, 0.8)), 0);
  }
}
