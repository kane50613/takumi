//! GIF sizing and timelines, composited the way browsers do.

#![cfg_attr(not(test), deny(clippy::indexing_slicing, clippy::string_slice))]
mod reader;

use std::mem::replace;

use self::reader::{Frame, Gif, Lzw};
use super::{
  Canvas, DecodeError, DecodeFailure, DecodeResult, DecodeTarget, DetectedImageFormat, Dispose,
  FrameInfo, FrameStream, ImageLimits, detect_image_format, fit_to_target,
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
  let mut reader = Gif::new(bytes, limits)?;
  let Some(frame) = reader.next()? else {
    return Ok(None);
  };
  Lzw::default().decode(&frame, reader.size)?;
  Ok(Some(reader.size))
}

#[cfg(feature = "svg")]
pub(crate) fn gif_dimensions(bytes: &[u8], limits: ImageLimits) -> DecodeResult<(u32, u32)> {
  Ok(Gif::new(bytes, limits)?.size)
}

pub(crate) fn gif_frame_infos(bytes: &[u8], limits: ImageLimits) -> DecodeResult<Box<[FrameInfo]>> {
  let mut reader = Gif::new(bytes, limits)?;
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
  #[allow(
    clippy::indexing_slicing,
    reason = "clipped rows fit the canvas and each byte selects one of 256 colors"
  )]
  fn draw(&self, pixels: &mut [[u8; 4]], size: (u32, u32), indices: &[u8]) {
    // An index outside the table is opaque black unless it is the transparent index.
    let mut colors = [[0, 0, 0, 255]; 256];
    for (color, &[r, g, b]) in colors.iter_mut().zip(self.palette.as_chunks().0) {
      *color = [r, g, b, 255];
    }
    if let Some(index) = self.transparent {
      colors[usize::from(index)] = [0; 4];
    }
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
}

/// The frames of a GIF, whose pixels are opaque or clear and so premultiplied as they are.
pub(crate) struct GifFrames<'a> {
  reader: Gif<'a>,
  lzw: Lzw,
  is_first: bool,
}

impl<'a> GifFrames<'a> {
  pub(crate) fn new(bytes: &'a [u8], limits: ImageLimits) -> DecodeResult<Self> {
    Ok(Self {
      reader: Gif::new(bytes, limits)?,
      lzw: Lzw::default(),
      is_first: true,
    })
  }
}

impl FrameStream for GifFrames<'_> {
  fn size(&self) -> (u32, u32) {
    self.reader.size
  }

  fn skip(&mut self) {
    self.is_first = false;
    // A frame that ends the stream ends it again when it is drawn.
    let _ = self.reader.next();
  }

  fn draw(&mut self, canvas: &mut Canvas, shown: bool) -> DecodeResult<bool> {
    let is_first = replace(&mut self.is_first, false);
    let size = self.reader.size;
    let frame = match self.reader.next() {
      Ok(Some(frame)) => frame,
      Err(error) if is_first => return Err(error),
      _ => return Ok(false),
    };
    let indices = match self.lzw.decode(&frame, size) {
      Ok(indices) => indices,
      Err(error) if is_first => return Err(error),
      Err(_) => return Ok(false),
    };

    canvas.draw_frame(size, &frame.info, shown, |pixels| {
      frame.draw(pixels, size, indices);
    });
    Ok(true)
  }

  fn picture(&self, pixels: Vec<u8>) -> DecodeResult<ImageBuffer> {
    let (width, height) = self.reader.size;

    ImageBuffer::from_premultiplied_rgba(pixels, width, height).ok_or(DecodeError::InvalidBuffer)
  }
}

pub(crate) fn decode_gif_frame_alone(
  bytes: &[u8],
  limits: ImageLimits,
  index: usize,
  target: Option<DecodeTarget>,
) -> Option<ImageBuffer> {
  let mut stream = GifFrames::new(bytes, limits).ok()?;
  for _ in 0..index {
    stream.reader.next_info().ok()??;
  }
  let mut canvas = Canvas::default();
  if !stream.draw(&mut canvas, true).ok()? {
    return None;
  }
  fit_to_target(stream.picture(canvas.pixels.into_flattened()).ok()?, target).ok()
}

#[cfg(test)]
mod tests {
  use std::thread;

  use super::*;
  use crate::resources::image_decoder::Replays;

  /// Frame `index` drawn from the first on.
  fn decode_gif_frame(
    bytes: &[u8],
    limits: ImageLimits,
    index: usize,
    target: Option<DecodeTarget>,
  ) -> DecodeResult<Option<ImageBuffer>> {
    Replays::default().frame(GifFrames::new(bytes, limits)?, index, target)
  }

  #[test]
  fn frames_starting_outside_the_canvas_clear_nothing() {
    let bytes = encode_test_gif(
      4,
      4,
      &[
        solid(4, (0, 0), [255; 4], Dispose::Keep, 1),
        solid(2, (6, 3), [0; 4], Dispose::Background, 1),
        solid(2, (6, 3), [0; 4], Dispose::Keep, 1),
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
  fn a_frame_past_the_screen_is_decoded_only_to_the_last_shown_pixel() {
    let bytes = assert_matches_reference(4, 4, &[solid(12, (1, 1), [255; 4], Dispose::Keep, 1)]);
    let mut reader = Gif::new(&bytes, ImageLimits::default()).unwrap();
    let frame = reader.next().unwrap().unwrap();
    let mut lzw = Lzw::default();
    let indices = lzw.decode(&frame, reader.size).unwrap();

    assert_eq!(indices.len(), 2 * 12 + 3);
  }

  #[test]
  fn frames_over_the_dimension_limit_fail_before_decoding() {
    let bytes = oversized_frame_gif();

    assert!(matches!(
      decode_gif_frame(&bytes, ImageLimits::default(), 0, None),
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
      decode_gif_frame(truncated, ImageLimits::default(), 0, None),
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
      decode_gif_frame(data, ImageLimits::default(), 0, None)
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
      decode_gif_frame(&two_pixels, ImageLimits::default(), 0, None)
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
  /// A square frame of one color.
  fn solid(side: u16, at: (u16, u16), rgba: [u8; 4], dispose: Dispose, delay: u16) -> Patch {
    test_frame(side, side, at, rgba_patch(side, side, rgba), dispose, delay)
  }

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
    infos
      .iter()
      .enumerate()
      .skip(skip)
      .map_while(|(index, info)| {
        let buffer = decode_gif_frame(bytes, ImageLimits::default(), index, None).unwrap()?;
        Some((buffer.data().to_vec(), info.duration_ms))
      })
      .collect()
  }

  fn assert_matches_reference(width: u16, height: u16, frames: &[Patch]) -> Vec<u8> {
    let bytes = encode_test_gif(width, height, frames);
    let reference = reference_frames(width, height, frames);
    assert_eq!(our_frames(&bytes, 0), reference);
    assert_eq!(our_frames(&bytes, 1), reference[1..]);
    bytes
  }

  #[test]
  fn gif_compositing_matches_the_reference_for_every_disposal() {
    use Dispose::{Background, Keep, Previous};

    for [(first, one), (second, two), (third, three)] in [
      [(Keep, 1), (Keep, 2), (Keep, 3)],
      [(Background, 1), (Background, 1), (Keep, 1)],
      [(Keep, 1), (Previous, 1), (Keep, 1)],
    ] {
      assert_matches_reference(
        4,
        4,
        &[
          solid(4, (0, 0), [255, 0, 0, 255], first, one),
          solid(2, (1, 1), [0, 255, 0, 255], second, two),
          solid(2, (2, 2), [0, 0, 255, 255], third, three),
        ],
      );
    }
  }

  #[test]
  fn gif_compositing_matches_the_reference_for_transparent_patches() {
    let mut patch = rgba_patch(2, 2, [0, 255, 0, 255]);
    patch[4..8].fill(0);

    assert_matches_reference(
      4,
      4,
      &[
        solid(4, (0, 0), [255, 0, 0, 255], Dispose::Keep, 1),
        test_frame(2, 2, (1, 1), patch, Dispose::Keep, 1),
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
        solid(8, (0, 0), [255, 0, 0, 255], Dispose::Keep, 1),
        interlaced,
      ],
    );
  }

  /// Random patches on a canvas they can lie partly or wholly outside of.
  fn random_patches(seed: u64) -> (u16, u16, Vec<Patch>) {
    let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut below = |limit: u64| {
      state ^= state << 13;
      state ^= state >> 7;
      state ^= state << 17;
      (state >> 20) % limit
    };
    let (width, height) = (1 + below(12) as u16, 1 + below(12) as u16);
    let patches = (0..2 + below(40))
      .map(|_| {
        let interlaced = below(4) == 0;
        let (w, h) = (
          1 + below(8) as u16,
          if interlaced { 8 } else { 1 + below(8) as u16 },
        );
        let at = (below(12) as u16, below(12) as u16);
        let colors = [0, 1, 2].map(|_| [below(256) as u8, below(256) as u8, below(256) as u8, 255]);
        let pixels = (0..w * h)
          .flat_map(|_| match below(4) {
            3 => [0; 4],
            color => colors[color as usize],
          })
          .collect();
        let dispose = [Dispose::Keep, Dispose::Background, Dispose::Previous][below(3) as usize];
        let mut patch = test_frame(w, h, at, pixels, dispose, 1);

        patch.interlaced = interlaced;
        patch
      })
      .collect();

    (width, height, patches)
  }

  #[test]
  fn a_shared_replay_shows_the_reference_frames_in_any_order() {
    for seed in 1..=20 {
      let (width, height, patches) = random_patches(seed);
      let bytes = encode_test_gif(width, height, &patches);
      let reference = reference_frames(width, height, &patches);
      let count = reference.len();
      let replays = Replays::default();
      let check = |index: usize| {
        let stream = GifFrames::new(&bytes, ImageLimits::default()).unwrap();
        let frame = replays.frame(stream, index, None).unwrap().unwrap();

        assert_eq!(
          frame.data(),
          reference[index].0,
          "seed {seed}, frame {index}"
        );
      };
      let scattered = |index: usize| (index * 7919 + 3) % count;

      (0..count).for_each(check);
      (0..count).rev().for_each(check);
      (0..count).map(scattered).for_each(check);
      thread::scope(|scope| {
        for thread in 0..8 {
          scope.spawn(move || match thread % 3 {
            0 => (0..count).for_each(check),
            1 => (0..count).rev().for_each(check),
            _ => (0..count).map(scattered).for_each(check),
          });
        }
      });
    }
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
        solid(2, (0, 0), [255, 0, 0, 255], Dispose::Keep, 0),
        solid(2, (0, 0), [0, 255, 0, 255], Dispose::Keep, 0),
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
        solid(2, (0, 0), [255, 0, 0, 255], Dispose::Keep, 1),
        solid(2, (0, 0), [0, 255, 0, 255], Dispose::Keep, 1),
      ],
    );

    let first = decode_gif_frame(
      &bytes,
      ImageLimits {
        max_animation_frames: 1,
        ..ImageLimits::default()
      },
      0,
      None,
    )
    .unwrap()
    .unwrap();
    assert_eq!(first.data(), rgba_patch(2, 2, [255, 0, 0, 255]));
  }
}
