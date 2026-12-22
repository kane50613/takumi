use std::{borrow::Cow, io::Write};

use image_webp::{ColorType, EncoderParams, WebPEncoder};

use crate::{
  Result,
  error::{Error, WebPError},
  webp::{EncodedFrame, U24_MAX, UniqueFrame, has_any_alpha_pixel, write_riff_container},
  write::{AnimatedWebpOptions, AnimationFrame, Bitmap},
};

fn predictor_encoder<W: Write>(destination: W) -> WebPEncoder<W> {
  let mut encoder = WebPEncoder::new(destination);
  let mut params = EncoderParams::default();
  params.use_predictor_transform = true;
  encoder.set_params(params);
  encoder
}

pub(crate) fn write_webp_lossless(
  image: Cow<'_, Bitmap>,
  destination: &mut impl Write,
) -> Result<()> {
  let encoder = predictor_encoder(destination);
  let width = image.width();
  let height = image.height();
  let has_alpha = has_any_alpha_pixel(&image);

  let image_data = if has_alpha {
    Cow::Borrowed(image.as_raw())
  } else {
    Cow::Owned(strip_alpha_channel(image))
  };

  encoder
    .encode(
      &image_data,
      width,
      height,
      if has_alpha {
        ColorType::Rgba8
      } else {
        ColorType::Rgb8
      },
    )
    .map_err(Error::encode)?;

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

    let mut buf = Vec::new();
    predictor_encoder(&mut buf)
      .encode(
        source.as_raw(),
        region.width,
        region.height,
        ColorType::Rgba8,
      )
      .map_err(|_| WebPError::EncodeFailed)?;

    EncodedFrame::new(buf, frame.placement, frame.duration_ms)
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

fn strip_alpha_channel(image: Cow<'_, Bitmap>) -> Vec<u8> {
  match image {
    Cow::Owned(image) => {
      let mut rgba = image.into_raw();
      let pixels = rgba.len() / 4;

      for pixel_index in 0..pixels {
        let src_offset = pixel_index * 4;
        let dst_offset = pixel_index * 3;
        rgba[dst_offset] = rgba[src_offset];
        rgba[dst_offset + 1] = rgba[src_offset + 1];
        rgba[dst_offset + 2] = rgba[src_offset + 2];
      }

      rgba.truncate(pixels * 3);
      rgba
    }
    Cow::Borrowed(image) => {
      let pixels = bytemuck::cast_slice::<u8, [u8; 4]>(image.as_raw());
      let mut rgb = Vec::with_capacity(pixels.len() * 3);

      for [r, g, b, _] in pixels {
        rgb.extend_from_slice(&[*r, *g, *b]);
      }

      rgb
    }
  }
}
