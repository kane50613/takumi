use std::{borrow::Cow, io::Write};

use takumi_core::resources::webp_writer::{MAX_SIDE, encode_webp_lossless};

use crate::{
  Result,
  error::WebPError,
  webp::{EncodedFrame, U24_MAX, UniqueFrame, has_any_alpha_pixel, write_riff_container},
  write::{AnimatedWebpOptions, AnimationFrame, Bitmap},
};

fn encode(image: &Bitmap, has_alpha: bool) -> Result<Vec<u8>> {
  for (name, value) in [
    ("WebP width", image.width()),
    ("WebP height", image.height()),
  ] {
    if !(1..=MAX_SIDE).contains(&value) {
      return Err(
        WebPError::InvalidDimension {
          name,
          value,
          max: MAX_SIDE,
        }
        .into(),
      );
    }
  }

  encode_webp_lossless(image.as_raw(), image.dimensions(), has_alpha)
    .ok_or_else(|| WebPError::InvalidEncodedData.into())
}

pub(crate) fn write_webp_lossless(
  image: Cow<'_, Bitmap>,
  destination: &mut impl Write,
) -> Result<()> {
  destination.write_all(&encode(&image, has_any_alpha_pixel(&image))?)?;
  Ok(())
}

fn validate_u24_dimension(name: &'static str, value: u32) -> Result<()> {
  if (1..=U24_MAX + 1).contains(&value) {
    return Ok(());
  }

  Err(
    WebPError::InvalidDimension {
      name,
      value,
      max: U24_MAX + 1,
    }
    .into(),
  )
}

/// Encodes frames into an animated WebP as they arrive, holding the pending and next raw frames
/// and every encoded frame until the container is written.
pub(crate) fn encode_animated_webp<W, I>(
  mut frames: I,
  destination: &mut W,
  options: AnimatedWebpOptions,
) -> Result<()>
where
  W: Write,
  I: Iterator<Item = Result<AnimationFrame>>,
{
  let Some(first) = frames.next().transpose()? else {
    return Err(WebPError::EmptyAnimation.into());
  };

  let canvas_width = first.image.width();
  let canvas_height = first.image.height();
  validate_u24_dimension("WebP canvas width", canvas_width)?;
  validate_u24_dimension("WebP canvas height", canvas_height)?;

  let validate_frame = |image: &Bitmap, index: usize| -> Result<()> {
    let width = image.width();
    let height = image.height();
    validate_u24_dimension("WebP frame width", width)?;
    validate_u24_dimension("WebP frame height", height)?;
    if width > canvas_width || height > canvas_height {
      return Err(
        WebPError::FrameExceedsCanvas {
          index,
          frame_width: width,
          frame_height: height,
          canvas_width,
          canvas_height,
        }
        .into(),
      );
    }
    Ok(())
  };

  let encode_frame = |frame: UniqueFrame| -> Result<EncodedFrame<Vec<u8>>> {
    let region = frame.placement.region;
    let cropped;
    let source = if region.covers(&frame.image) {
      &frame.image
    } else {
      cropped = region.crop(&frame.image);
      &cropped
    };

    EncodedFrame::new(encode(source, true)?, frame.placement, frame.duration_ms)
      .ok_or_else(|| WebPError::InvalidEncodedData.into())
  };

  validate_frame(&first.image, 0)?;

  let frames = frames.enumerate().map(|(offset, frame)| {
    let frame = frame?;

    validate_frame(&frame.image, offset + 1)?;

    Ok(frame)
  });
  let encoded = UniqueFrame::coalesce(first, frames, options)
    .map(|frame| encode_frame(frame?))
    .collect::<Result<Vec<_>>>()?;

  write_riff_container(&encoded, canvas_width, canvas_height, destination, &options)?;
  destination.flush()?;

  Ok(())
}
