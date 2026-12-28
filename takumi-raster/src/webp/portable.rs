use std::{borrow::Cow, io::Write};

use takumi_core::resources::webp_writer::{MAX_SIDE, encode_webp_lossless, encode_webp_lossy};

use crate::{
  Result,
  error::WebPError,
  webp::{
    EncodedFrame, FramePlacement, U24_MAX, UniqueFrame, has_any_alpha_pixel, write_riff_container,
  },
  write::{AnimatedWebpOptions, AnimationFrame, Bitmap, Quality},
};

fn encode(image: &Bitmap, quality: Option<Quality>) -> Result<Vec<u8>> {
  let max = if quality.is_some() {
    MAX_SIDE - 1
  } else {
    MAX_SIDE
  };
  for (name, value) in [
    ("WebP width", image.width()),
    ("WebP height", image.height()),
  ] {
    if !(1..=max).contains(&value) {
      return Err(WebPError::InvalidDimension { name, value, max }.into());
    }
  }

  if let Some(quality) = quality {
    encode_webp_lossy(image.as_raw(), image.dimensions(), quality.get())
  } else {
    encode_webp_lossless(
      image.as_raw(),
      image.dimensions(),
      has_any_alpha_pixel(image),
    )
  }
  .ok_or_else(|| WebPError::EncodeFailed.into())
}

pub(crate) fn write_webp_lossy(
  image: Cow<'_, Bitmap>,
  destination: &mut impl Write,
  quality: Quality,
) -> Result<()> {
  destination.write_all(&encode(&image, Some(quality))?)?;
  Ok(())
}

pub(crate) fn write_webp_lossless(
  image: Cow<'_, Bitmap>,
  destination: &mut impl Write,
) -> Result<()> {
  destination.write_all(&encode(&image, None)?)?;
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

/// Encode a sequence of RGBA frames into an animated WebP and write to `destination`.
pub fn write_animated_webp<W: Write>(
  frames: Cow<'_, [AnimationFrame]>,
  destination: &mut W,
  options: AnimatedWebpOptions,
) -> Result<()> {
  encode_frames(
    &mut frames
      .iter()
      .map(|frame| Ok((Cow::Borrowed(&frame.image), frame.duration_ms))),
    destination,
    options,
  )
}

/// Encodes frames into an animated WebP as they arrive, holding the pending and next raw frames
/// and every encoded frame until the container is written.
pub(crate) fn encode_animated_webp<W, I>(
  frames: I,
  destination: &mut W,
  options: AnimatedWebpOptions,
) -> Result<()>
where
  W: Write,
  I: Iterator<Item = Result<AnimationFrame>>,
{
  encode_frames(
    &mut frames.map(|item| item.map(|frame| (Cow::Owned(frame.image), frame.duration_ms))),
    destination,
    options,
  )
}

fn encode_frames<'a, W: Write>(
  frames: &mut dyn Iterator<Item = Result<(Cow<'a, Bitmap>, u32)>>,
  destination: &mut W,
  options: AnimatedWebpOptions,
) -> Result<()> {
  let Some((first, duration)) = frames.next().transpose()? else {
    return Err(WebPError::EmptyAnimation.into());
  };

  let canvas_width = first.width();
  let canvas_height = first.height();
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

  let quality = (!options.lossless).then(|| Quality::new(options.quality));
  let encode_frame = |frame: &UniqueFrame<Cow<'_, Bitmap>>,
                      previous: Option<&Bitmap>|
   -> Result<EncodedFrame<Vec<u8>>> {
    let mut placement = frame.placement;
    let region = placement.region;
    let mut source = if region.covers(&frame.image) {
      Cow::Borrowed(frame.image.as_ref())
    } else {
      Cow::Owned(region.crop(&frame.image))
    };
    if quality.is_some()
      && let Some(previous) = previous
      && FramePlacement::can_diff(
        previous,
        &frame.image,
        (canvas_width, canvas_height),
        &options,
      )
    {
      placement.preserve_unchanged(previous, &mut source);
    }
    EncodedFrame::new(encode(&source, quality)?, placement, frame.duration_ms)
      .ok_or_else(|| WebPError::InvalidEncodedData.into())
  };

  validate_frame(&first, 0)?;
  let mut encoded = Vec::new();
  let mut pending = UniqueFrame::first(first, duration, &options);

  let mut picture = encode_frame(&pending, None)?;
  for (offset, frame) in frames.enumerate() {
    let (image, duration) = frame?;
    validate_frame(&image, offset + 1)?;

    if let Some(finished) = pending.push(image, duration, canvas_width, canvas_height, &options) {
      picture.duration_ms = finished.duration_ms;
      encoded.push(picture);
      picture = encode_frame(&pending, Some(&finished.image))?;
    }
  }
  picture.duration_ms = pending.duration_ms;
  encoded.push(picture);

  write_riff_container(&encoded, canvas_width, canvas_height, destination, &options)?;
  destination.flush()?;

  Ok(())
}
