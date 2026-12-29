//! GIF sizing and timelines, composited the way browsers do.

mod reader;

use std::{mem::take, sync::Arc};

use self::reader::{Frame, Lzw, Reader};
use super::{
  DecodeError, DecodeFailure, DecodeResult, DecodeTarget, DetectedImageFormat, Dispose, FrameInfo,
  ImageLimits, detect_image_format, fit_to_target,
};
use crate::resources::image_buffer::ImageBuffer;

pub(crate) fn is_gif(bytes: &[u8]) -> bool {
  matches!(detect_image_format(bytes), Some(DetectedImageFormat::Gif))
}

/// Checks that the first frame decodes, without drawing a canvas only to discard it.
pub(crate) fn gif_first_frame_size(
  bytes: &[u8],
  limits: ImageLimits,
) -> DecodeResult<Option<(u32, u32)>> {
  let mut reader = Reader::new(bytes, limits)?;
  let Some(frame) = reader.next()? else {
    return Ok(None);
  };
  Lzw::default().decode(&frame)?;
  Ok(Some(reader.size))
}

#[cfg(feature = "svg")]
pub(crate) fn gif_dimensions(bytes: &[u8], limits: ImageLimits) -> DecodeResult<(u32, u32)> {
  Ok(Reader::new(bytes, limits)?.size)
}

pub(crate) fn gif_frame_infos(bytes: &[u8], limits: ImageLimits) -> DecodeResult<Box<[FrameInfo]>> {
  let mut reader = Reader::new(bytes, limits)?;
  let mut frames = Vec::new();
  loop {
    match reader.next_info() {
      Ok(Some(info)) => frames.push(info),
      Err(error) if frames.is_empty() => return Err(error),
      _ => break,
    }
  }
  Ok(frames.into())
}

impl Frame<'_> {
  fn rows(&self, (width, height): (u32, u32)) -> impl Iterator<Item = (usize, usize, usize)> {
    let (x, y, w, h) = self.info.rect;
    let columns = w.min(width.saturating_sub(x)) as usize;
    let passes: &[(u32, usize)] = if self.interlaced {
      &[(0, 8), (4, 8), (2, 4), (1, 2)]
    } else {
      &[(0, 1)]
    };
    passes
      .iter()
      .flat_map(move |&(first, step)| (first..h).step_by(step))
      .enumerate()
      .filter(move |&(_, row)| columns != 0 && y + row < height)
      .map(move |(source, row)| {
        (
          source * w as usize,
          ((y + row) * width + x) as usize,
          columns,
        )
      })
  }

  #[optimize(speed)]
  fn draw(&self, canvas: &mut [u8], size: (u32, u32), indices: &[u8]) {
    // An index outside the table is opaque black unless it is the transparent index.
    let mut colors = [[0, 0, 0, 255]; 256];
    for (color, &[r, g, b]) in colors.iter_mut().zip(self.palette.as_chunks().0) {
      *color = [r, g, b, 255];
    }
    if let Some(index) = self.transparent {
      colors[usize::from(index)] = [0; 4];
    }
    let pixels = canvas.as_chunks_mut::<4>().0;
    for (source, destination, len) in self.rows(size) {
      let target = &mut pixels[destination..][..len];
      let row = &indices[source..][..len];
      if self.transparent.is_some() {
        for (pixel, &index) in target.iter_mut().zip(row) {
          let color = colors[usize::from(index)];
          *pixel = if color[3] == 0 { *pixel } else { color };
        }
      } else {
        for (pixel, &index) in target.iter_mut().zip(row) {
          *pixel = colors[usize::from(index)];
        }
      }
    }
  }

  fn clear(&self, canvas: &mut [u8], size: (u32, u32)) {
    for (_, start, len) in self.rows(size) {
      canvas[start * 4..][..len * 4].fill(0);
    }
  }
}

/// Emits the canvas after each requested frame, before disposal.
pub(crate) fn decode_gif_frames(
  bytes: &[u8],
  limits: ImageLimits,
  skip: usize,
  limit: Option<usize>,
  target: Option<DecodeTarget>,
  push: &mut dyn FnMut(Arc<ImageBuffer>),
) -> DecodeResult<bool> {
  let mut reader = Reader::new(bytes, limits)?;
  let (width, height) = reader.size;
  let target = target.filter(|target| target.shrinks(width, height));
  let mut canvas = vec![0; (width * height * 4) as usize];
  let mut lzw = Lzw::default();
  let mut pushed = 0;
  let mut index = 0;
  loop {
    if limit == Some(pushed) {
      return Ok(false);
    }
    let frame = match reader.next() {
      Ok(Some(frame)) => frame,
      Err(error) if index == 0 => return Err(error),
      _ => return Ok(true),
    };
    let indices = match lzw.decode(&frame) {
      Ok(indices) => indices,
      Err(error) if index == 0 => return Err(error),
      Err(_) => return Ok(true),
    };
    let dispose = frame.info.dispose;
    index += 1;
    if index <= skip {
      match dispose {
        Dispose::Keep => frame.draw(&mut canvas, reader.size, indices),
        Dispose::Background => frame.clear(&mut canvas, reader.size),
        Dispose::Previous => {}
      }
      continue;
    }

    let last = limit == Some(pushed + 1) || reader.at_end();
    let saved = if !last && dispose == Dispose::Previous {
      Some(canvas.clone())
    } else {
      None
    };
    frame.draw(&mut canvas, reader.size, indices);
    let buffer = if let Some(target) = target {
      target.resample(&canvas, reader.size)
    } else {
      let output = if last || saved.is_some() {
        take(&mut canvas)
      } else {
        canvas.clone()
      };
      ImageBuffer::from_premultiplied_rgba(output, width, height)
    };
    push(Arc::new(buffer.ok_or(DecodeError::InvalidBuffer)?));
    pushed += 1;
    if last {
      return Ok(limit != Some(pushed));
    }
    if let Some(previous) = saved {
      canvas = previous;
    } else if dispose == Dispose::Background {
      frame.clear(&mut canvas, reader.size);
    }
  }
}

/// Decodes a frame whose pixels do not depend on earlier frames.
pub(crate) fn decode_gif_frame_alone(
  bytes: &[u8],
  limits: ImageLimits,
  index: usize,
  target: Option<DecodeTarget>,
) -> Option<ImageBuffer> {
  let mut reader = Reader::new(bytes, limits).ok()?;
  for _ in 0..index {
    reader.next_info().ok()??;
  }
  let frame = reader.next().ok()??;
  let (width, height) = reader.size;
  let mut canvas = vec![0; (width * height * 4) as usize];
  frame.draw(
    &mut canvas,
    reader.size,
    Lzw::default().decode(&frame).ok()?,
  );
  let buffer = ImageBuffer::from_premultiplied_rgba(canvas, width, height)?;
  fit_to_target(buffer, target).ok()
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn frames_starting_outside_the_canvas_clear_nothing() {
    let bytes = encode_test_gif(
      4,
      4,
      &[
        test_frame(4, 4, (0, 0), rgba_patch(4, 4, [255; 4]), Dispose::Keep, 1),
        test_frame(
          2,
          2,
          (6, 3),
          rgba_patch(2, 2, [0; 4]),
          Dispose::Background,
          1,
        ),
        test_frame(2, 2, (6, 3), rgba_patch(2, 2, [0; 4]), Dispose::Keep, 1),
      ],
    );
    assert!(
      our_frames(&bytes, 0)
        .iter()
        .all(|(canvas, _)| canvas.iter().all(|byte| *byte == 255))
    );
  }

  /// A 1x1 logical screen holding one 65535x65535 frame.
  fn oversized_frame_gif() -> Vec<u8> {
    let mut bytes = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff".to_vec();

    bytes.extend_from_slice(b"\x2c\x00\x00\x00\x00\xff\xff\xff\xff\x00\x02\x02\x44\x01\x00\x3b");
    bytes
  }

  #[test]
  fn a_frame_larger_than_the_screen_counts_in_full() {
    let mut bytes = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff".to_vec();

    for _ in 0..6 {
      bytes.extend_from_slice(b"\x2c\x00\x00\x00\x00\x00\x20\x00\x20\x00\x02\x02\x44\x01\x00");
    }
    bytes.push(b'\x3b');
    assert_eq!(
      gif_frame_infos(&bytes, ImageLimits::default())
        .unwrap()
        .len(),
      4
    );
  }

  #[test]
  fn frames_over_the_dimension_limit_fail_before_decoding() {
    let bytes = oversized_frame_gif();

    assert!(matches!(
      decode_gif_frames(&bytes, ImageLimits::default(), 0, None, None, &mut |_| {}),
      Err(DecodeError::OverBudget(65535, 65535))
    ));
    assert!(matches!(
      gif_frame_infos(&bytes, ImageLimits::default()),
      Err(DecodeError::OverBudget(65535, 65535))
    ));
    assert!(decode_gif_frame_alone(&bytes, ImageLimits::default(), 0, None).is_none());
  }

  #[test]
  fn timeline_requires_the_complete_frame_before_checking_dimensions() {
    let bytes = oversized_frame_gif();
    let truncated = &bytes[..bytes.len() - 2];
    assert_eq!(
      gif_frame_infos(truncated, ImageLimits::default())
        .unwrap_err()
        .failure(),
      Some(DecodeFailure::Truncated)
    );
    assert!(matches!(
      decode_gif_frames(
        truncated,
        ImageLimits::default(),
        0,
        None,
        None,
        &mut |_| {}
      ),
      Err(DecodeError::OverBudget(65535, 65535))
    ));
  }

  #[test]
  fn validation_reads_only_the_first_frame_and_returns_the_canvas_size() {
    let mut bytes = b"GIF89a\x04\0\x02\0\x80\0\0\0\0\0\xff\xff\xff".to_vec();
    bytes.extend(b"\x2c\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0");
    bytes.push(0x2c);
    assert_eq!(
      gif_first_frame_size(&bytes, ImageLimits::default()).unwrap(),
      Some((4, 2))
    );
    bytes.truncate(bytes.len() - 4);
    assert!(gif_first_frame_size(&bytes, ImageLimits::default()).is_err());
  }

  #[test]
  fn lzw_strings_cross_sub_blocks_and_grow_in_width() {
    let mut bytes =
      b"GIF87a\x04\0\x04\0\x80\0\0\x12\x34\x56\0\0\0\x2c\0\0\0\0\x04\0\x04\0\0\x02".to_vec();
    for byte in [0x84, 0x8f, 0x09, 0x05] {
      bytes.extend([1, byte]);
    }
    bytes.extend([0, 0x3b]);
    assert_eq!(
      our_frames(&bytes, 0),
      [(rgba_patch(4, 4, [0x12, 0x34, 0x56, 255]), 1)]
    );
  }

  #[test]
  fn an_lzw_string_crosses_interlaced_rows() {
    let bytes = b"GIF89a\x03\0\x04\0\x80\0\0\x12\x34\x56\0\0\0\
      \x2c\0\0\0\0\x03\0\x04\0\x40\x02\x03\x84\x8f\x56\0\x3b";
    assert_eq!(
      our_frames(bytes, 0),
      [(rgba_patch(3, 4, [0x12, 0x34, 0x56, 255]), 1)]
    );
  }

  #[test]
  fn missing_pixels_differ_from_a_missing_sub_block() {
    let mut bytes =
      b"GIF89a\x02\0\x01\0\x80\0\0\0\0\0\xff\xff\xff\x2c\0\0\0\0\x02\0\x01\0\0\x02\x02\x44\x01"
        .to_vec();
    let failure = |data: &[u8]| {
      decode_gif_frames(data, ImageLimits::default(), 0, None, None, &mut |_| {})
        .unwrap_err()
        .failure()
    };
    assert_eq!(failure(&bytes), Some(DecodeFailure::Truncated));
    bytes.extend([0, 0x3b]);
    assert_eq!(failure(&bytes), Some(DecodeFailure::Malformed));
    assert_eq!(
      gif_frame_infos(&bytes, ImageLimits::default())
        .unwrap()
        .len(),
      1
    );
  }

  #[test]
  fn a_complete_picture_survives_a_missing_terminator() {
    let bytes =
      b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff\x2c\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01";
    assert_eq!(
      gif_first_frame_size(bytes, ImageLimits::default()).unwrap(),
      Some((1, 1))
    );
    assert!(decode_gif_frame_alone(bytes, ImageLimits::default(), 0, None).is_some());
  }

  #[test]
  fn interlaced_rows_need_every_pixel() {
    let head = b"GIF89a\x01\0\x03\0\x80\0\0\0\0\0\xff\xff\xff\x2c\0\0\0\0\x01\0\x03\0\x40\x02";
    let two_pixels = [&head[..], b"\x01\0"].concat();
    let three_pixels = [&head[..], b"\x02\0\x0a"].concat();

    assert_eq!(
      decode_gif_frames(
        &two_pixels,
        ImageLimits::default(),
        0,
        None,
        None,
        &mut |_| {}
      )
      .unwrap_err()
      .failure(),
      Some(DecodeFailure::Truncated)
    );
    assert!(decode_gif_frame_alone(&three_pixels, ImageLimits::default(), 0, None).is_some());
  }

  #[test]
  fn a_later_broken_frame_keeps_the_first() {
    let bytes =
      b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff\x2c\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0\
      \x2c\0\0\0\0\x01\0\x01\0\0\x02\x01\x3c\0\x3b";
    assert_eq!(
      gif_frame_infos(bytes, ImageLimits::default())
        .unwrap()
        .len(),
      2
    );
    assert_eq!(our_frames(bytes, 0), [(vec![0, 0, 0, 255], 1)]);
    assert!(decode_gif_frame_alone(bytes, ImageLimits::default(), 1, None).is_none());
  }

  fn rgba_patch(width: u16, height: u16, rgba: [u8; 4]) -> Vec<u8> {
    rgba.repeat(width as usize * height as usize)
  }

  struct Patch {
    width: u16,
    height: u16,
    left: u16,
    top: u16,
    buffer: Vec<u8>,
    dispose: Dispose,
    delay: u16,
    interlaced: bool,
  }

  fn test_frame(
    width: u16,
    height: u16,
    (left, top): (u16, u16),
    buffer: Vec<u8>,
    dispose: Dispose,
    delay: u16,
  ) -> Patch {
    Patch {
      width,
      height,
      left,
      top,
      buffer,
      dispose,
      delay,
      interlaced: false,
    }
  }

  // A clear code before every literal keeps all codes four bits wide.
  fn encode_test_gif(width: u16, height: u16, frames: &[Patch]) -> Vec<u8> {
    let mut bytes = b"GIF89a".to_vec();
    bytes.extend(width.to_le_bytes());
    bytes.extend(height.to_le_bytes());
    bytes.extend([0; 3]);
    for frame in frames {
      let pixels = frame.buffer.as_chunks::<4>().0;
      let mut colors = pixels.to_vec();
      colors.sort_unstable();
      colors.dedup();

      let indices: Vec<u8> = pixels
        .iter()
        .map(|pixel| colors.binary_search(pixel).unwrap() as u8)
        .collect();
      let transparent = colors.iter().position(|pixel| pixel[3] == 0);
      let disposal = match frame.dispose {
        Dispose::Keep => 1,
        Dispose::Background => 2,
        Dispose::Previous => 3,
      };
      bytes.extend([
        0x21,
        0xf9,
        4,
        disposal << 2 | u8::from(transparent.is_some()),
      ]);
      bytes.extend(frame.delay.to_le_bytes());
      bytes.extend([transparent.unwrap_or(0) as u8, 0, 0x2c]);
      for n in [frame.left, frame.top, frame.width, frame.height] {
        bytes.extend(n.to_le_bytes());
      }
      bytes.push(if frame.interlaced { 0xc2 } else { 0x82 });
      assert!(colors.len() <= 8);
      colors.resize(8, [0; 4]);
      for [r, g, b, _] in colors {
        bytes.extend([r, g, b]);
      }
      bytes.extend([3, (indices.len() + 1) as u8]);
      let rows: Vec<_> = indices.chunks_exact(usize::from(frame.width)).collect();
      if frame.interlaced {
        for row in [0, 4, 2, 6, 1, 3, 5, 7] {
          bytes.extend(rows[row].iter().map(|i| 8 | i << 4));
        }
      } else {
        bytes.extend(indices.iter().map(|i| 8 | i << 4));
      }
      bytes.extend([9, 0]);
    }
    bytes.push(0x3b);
    bytes
  }

  fn reference_frames(width: u16, height: u16, patches: &[Patch]) -> Vec<(Vec<u8>, u32)> {
    let (width, height) = (usize::from(width), usize::from(height));
    let mut canvas = vec![0_u8; width * height * 4];
    let mut frames = Vec::new();

    for frame in patches {
      let previous = canvas.clone();
      let (left, top) = (usize::from(frame.left), usize::from(frame.top));
      let (frame_width, frame_height) = (usize::from(frame.width), usize::from(frame.height));
      let inside = |x: usize, y: usize| x < width && y < height;

      for (index, pixel) in frame.buffer.as_chunks::<4>().0.iter().enumerate() {
        let (x, y) = (left + index % frame_width, top + index / frame_width);

        if pixel[3] != 0 && inside(x, y) {
          canvas[(y * width + x) * 4..][..4].copy_from_slice(pixel);
        }
      }

      let buffer =
        ImageBuffer::from_rgba_bytes(canvas.clone(), width as u32, height as u32).unwrap();

      frames.push((buffer.data().to_vec(), (u32::from(frame.delay) * 10).max(1)));

      match frame.dispose {
        Dispose::Background => {
          for y in top..top + frame_height {
            for x in (left..left + frame_width).filter(|&x| inside(x, y)) {
              canvas[(y * width + x) * 4..][..4].fill(0);
            }
          }
        }
        Dispose::Previous => canvas = previous,
        _ => {}
      }
    }

    frames
  }

  fn our_frames(bytes: &[u8], skip: usize) -> Vec<(Vec<u8>, u32)> {
    let infos = gif_frame_infos(bytes, ImageLimits::default()).unwrap();
    let mut frames = Vec::new();
    let ended = decode_gif_frames(
      bytes,
      ImageLimits::default(),
      skip,
      None,
      None,
      &mut |buffer| {
        frames.push((
          buffer.data().to_vec(),
          infos[skip + frames.len()].duration_ms,
        ));
      },
    )
    .unwrap();
    assert!(ended);
    frames
  }

  fn assert_matches_reference(width: u16, height: u16, frames: &[Patch]) -> Vec<u8> {
    let bytes = encode_test_gif(width, height, frames);
    let reference = reference_frames(width, height, frames);
    assert_eq!(our_frames(&bytes, 0), reference);
    assert_eq!(our_frames(&bytes, 1), reference[1..]);
    bytes
  }

  #[test]
  fn gif_compositing_matches_the_reference_for_keep_disposal() {
    assert_matches_reference(
      4,
      4,
      &[
        test_frame(
          4,
          4,
          (0, 0),
          rgba_patch(4, 4, [255, 0, 0, 255]),
          Dispose::Keep,
          1,
        ),
        test_frame(
          2,
          2,
          (1, 1),
          rgba_patch(2, 2, [0, 255, 0, 255]),
          Dispose::Keep,
          2,
        ),
        test_frame(
          2,
          2,
          (2, 2),
          rgba_patch(2, 2, [0, 0, 255, 255]),
          Dispose::Keep,
          3,
        ),
      ],
    );
  }

  #[test]
  fn gif_compositing_matches_the_reference_for_transparent_patches() {
    let mut patch = rgba_patch(2, 2, [0, 255, 0, 255]);
    patch[4..8].fill(0);

    assert_matches_reference(
      4,
      4,
      &[
        test_frame(
          4,
          4,
          (0, 0),
          rgba_patch(4, 4, [255, 0, 0, 255]),
          Dispose::Keep,
          1,
        ),
        test_frame(2, 2, (1, 1), patch, Dispose::Keep, 1),
      ],
    );
  }

  #[test]
  fn gif_compositing_matches_the_reference_for_background_disposal() {
    assert_matches_reference(
      4,
      4,
      &[
        test_frame(
          4,
          4,
          (0, 0),
          rgba_patch(4, 4, [255, 0, 0, 255]),
          Dispose::Background,
          1,
        ),
        test_frame(
          2,
          2,
          (1, 1),
          rgba_patch(2, 2, [0, 255, 0, 255]),
          Dispose::Background,
          1,
        ),
        test_frame(
          2,
          2,
          (2, 2),
          rgba_patch(2, 2, [0, 0, 255, 255]),
          Dispose::Keep,
          1,
        ),
      ],
    );
  }

  #[test]
  fn gif_compositing_matches_the_reference_for_previous_disposal() {
    assert_matches_reference(
      4,
      4,
      &[
        test_frame(
          4,
          4,
          (0, 0),
          rgba_patch(4, 4, [255, 0, 0, 255]),
          Dispose::Keep,
          1,
        ),
        test_frame(
          2,
          2,
          (1, 1),
          rgba_patch(2, 2, [0, 255, 0, 255]),
          Dispose::Previous,
          1,
        ),
        test_frame(
          2,
          2,
          (2, 2),
          rgba_patch(2, 2, [0, 0, 255, 255]),
          Dispose::Keep,
          1,
        ),
      ],
    );
  }

  #[test]
  fn gif_compositing_matches_the_reference_for_interlaced_frames() {
    let mut striped = Vec::new();
    for row in 0..8_u8 {
      let shade = row * 32;
      striped.extend(rgba_patch(8, 1, [shade, 255 - shade, row, 255]));
    }
    let mut interlaced = test_frame(8, 8, (0, 0), striped, Dispose::Keep, 1);
    interlaced.interlaced = true;

    assert_matches_reference(
      8,
      8,
      &[
        test_frame(
          8,
          8,
          (0, 0),
          rgba_patch(8, 8, [255, 0, 0, 255]),
          Dispose::Keep,
          1,
        ),
        interlaced,
      ],
    );
  }

  /// Pillow writes the transparent index one past the color table.
  #[test]
  fn an_index_past_the_color_table_is_transparent_or_black() {
    let bytes = b"GIF89a\x03\0\x01\0\x80\0\0\xff\0\0\0\xff\0\
      \x2c\0\0\0\0\x03\0\x01\0\0\x03\x04\x08\x18\x08\x09\0\
      \x21\xf9\x04\x05\0\0\x02\0\x2c\0\0\0\0\x03\0\x01\0\0\x03\x04\x28\x08\x38\x09\0\x3b";
    let (red, green, black) = ([255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 0, 255]);
    let frames: Vec<_> = our_frames(bytes, 0)
      .into_iter()
      .map(|(pixels, _)| pixels)
      .collect();

    assert_eq!(
      frames,
      [[red, green, red].concat(), [red, red, black].concat()]
    );
  }

  #[test]
  fn gif_zero_delay_clamps_to_one_ms() {
    let bytes = assert_matches_reference(
      2,
      2,
      &[
        test_frame(
          2,
          2,
          (0, 0),
          rgba_patch(2, 2, [255, 0, 0, 255]),
          Dispose::Keep,
          0,
        ),
        test_frame(
          2,
          2,
          (0, 0),
          rgba_patch(2, 2, [0, 255, 0, 255]),
          Dispose::Keep,
          0,
        ),
      ],
    );
    assert!(our_frames(&bytes, 0).iter().all(|(_, ms)| *ms == 1));
  }

  #[test]
  fn gif_limit_stops_before_decoding_later_frames() {
    let bytes = encode_test_gif(
      2,
      2,
      &[
        test_frame(
          2,
          2,
          (0, 0),
          rgba_patch(2, 2, [255, 0, 0, 255]),
          Dispose::Keep,
          1,
        ),
        test_frame(
          2,
          2,
          (0, 0),
          rgba_patch(2, 2, [0, 255, 0, 255]),
          Dispose::Keep,
          1,
        ),
      ],
    );

    let mut frames = Vec::new();
    let ended = decode_gif_frames(
      &bytes,
      ImageLimits::default(),
      0,
      Some(1),
      None,
      &mut |frame| frames.push(frame),
    )
    .unwrap();
    assert!(!ended);
    assert_eq!(frames.len(), 1);
  }
}
