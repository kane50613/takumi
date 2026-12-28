//! WebP images and animations, whose [container](https://developers.google.com/speed/webp/docs/riff_container)
//! holds lossy or lossless pictures.

mod lossless;
pub(crate) mod lossy;
mod scale;

use super::canvas::{Canvas, Dispose};
#[cfg(feature = "webp")]
use super::image_decoder::{
  AnimationInfo, FrameInfo, MAX_ANIMATION_FRAMES, MAX_ANIMATION_TOTAL_PIXELS,
};
use lossless::Pixel;

use crate::resources::image_decoder::DecodeFailure::{self, Malformed, TooLarge, Truncated};

/// The most pixels a canvas has: 1 GiB of RGBA.
const MAX_PIXELS: usize = 1 << 28;

/// A WebP file, which gives the images of its frames one after another. A still has one.
#[non_exhaustive]
pub struct WebpReader<'a> {
  width: usize,
  height: usize,
  /// Whether the file says it has pixels that are not opaque.
  pub has_alpha: bool,
  /// The embedded ICC profile, if present.
  pub icc_profile: Option<&'a [u8]>,
  plays: Option<u16>,
  frames: Vec<Frame<'a>>,
  next_frame: usize,
  canvas: Canvas,
}

/// Where a frame's picture goes on the canvas.
#[derive(Clone, Copy)]
struct Frame<'a> {
  x: usize,
  y: usize,
  width: usize,
  height: usize,
  /// Whether the picture blends with what the canvas holds.
  blends: bool,
  /// Whether the frame's area is cleared before the next frame.
  clears: bool,
  #[cfg(feature = "webp")]
  duration_ms: u32,
  picture: &'a [u8],
}

impl Frame<'_> {
  fn area(&self) -> (u32, u32, u32, u32) {
    (
      self.x as u32,
      self.y as u32,
      self.width as u32,
      self.height as u32,
    )
  }
  fn dispose(&self) -> Dispose {
    if self.clears {
      Dispose::Background
    } else {
      Dispose::Keep
    }
  }
}

impl<'a> WebpReader<'a> {
  /// Reads the canvas size, color profile and frame headers.
  pub fn new(input: &'a [u8]) -> Result<Self, DecodeFailure> {
    let header = input.first_chunk::<12>().ok_or(Truncated)?;

    if !header.starts_with(b"RIFF") || !header.ends_with(b"WEBP") {
      return Err(Malformed);
    }

    let riff_size = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
    let input = &input[12..];
    let mut reader = Self {
      width: 0,
      height: 0,
      has_alpha: false,
      icc_profile: None,
      plays: None,
      frames: Vec::new(),
      next_frame: 0,
      canvas: Canvas::default(),
    };
    let mut is_animated = false;

    for (id, data) in Chunks(input) {
      match &id {
        b"VP8X" => {
          let &[flags, _, _, _, w0, w1, w2, h0, h1, h2] = data.first_chunk().ok_or(Truncated)?;

          is_animated = flags & 2 != 0;
          if is_animated && riff_size > input.len() + 4 {
            return Err(Truncated);
          }
          reader.has_alpha = flags & 16 != 0;
          reader.width = number([w0, w1, w2]) + 1;
          reader.height = number([h0, h1, h2]) + 1;
        }
        b"ICCP" => reader.icc_profile = Some(data),
        b"ANIM" if is_animated => {
          let &[_, _, _, _, lo, hi] = data.first_chunk().ok_or(Truncated)?;
          reader.plays = Some(u16::from_le_bytes([lo, hi]));
        }
        b"ANMF" if is_animated => {
          if reader.plays.is_none() {
            return Err(Malformed);
          }
          let Some((
            &[
              x0,
              x1,
              x2,
              y0,
              y1,
              y2,
              w0,
              w1,
              w2,
              h0,
              h1,
              h2,
              _d0,
              _d1,
              _d2,
              flags,
            ],
            picture,
          )) = data.split_first_chunk()
          else {
            return Err(Truncated);
          };

          let frame = Frame {
            x: number([x0, x1, x2]) * 2,
            y: number([y0, y1, y2]) * 2,
            width: number([w0, w1, w2]) + 1,
            height: number([h0, h1, h2]) + 1,
            blends: flags & 2 == 0,
            clears: flags & 1 != 0,
            #[cfg(feature = "webp")]
            duration_ms: number([_d0, _d1, _d2]) as u32,
            picture,
          };
          if frame.x + frame.width > reader.width || frame.y + frame.height > reader.height {
            return Err(Malformed);
          }
          reader.frames.push(frame);
        }
        b"VP8 " | b"VP8L" if !is_animated => {
          let (width, height) = if &id == b"VP8 " {
            lossy::size(data)?
          } else {
            let (header, _) = lossless::Header::read(data)?;

            reader.has_alpha |= header.has_alpha;
            (header.width, header.height)
          };

          if reader.width == 0 {
            (reader.width, reader.height) = (width, height);
          }
          reader.frames.push(Frame {
            x: 0,
            y: 0,
            width,
            height,
            blends: false,
            clears: false,
            #[cfg(feature = "webp")]
            duration_ms: 0,
            picture: input,
          });
          break;
        }
        b"ALPH" => reader.has_alpha = true,
        _ => {}
      }
    }

    if reader.frames.is_empty() {
      return Err(Malformed);
    }
    if reader
      .width
      .checked_mul(reader.height)
      .is_none_or(|pixels| pixels > MAX_PIXELS)
    {
      return Err(TooLarge);
    }
    Ok(reader)
  }

  #[cfg(feature = "webp")]
  pub(crate) fn animation_info(&self) -> AnimationInfo {
    let limit = MAX_ANIMATION_TOTAL_PIXELS / (self.width as u64 * self.height as u64);
    let frames = self
      .frames
      .iter()
      .take(MAX_ANIMATION_FRAMES.min(limit as usize))
      .map(|frame| FrameInfo {
        rect: frame.area(),
        duration_ms: frame.duration_ms,
        blends: frame.blends,
        dispose: frame.dispose(),
      })
      .collect();
    AnimationInfo {
      frames,
      plays: self.plays.map_or(1, u32::from),
    }
  }

  /// The width and height of the canvas.
  pub fn size(&self) -> (u32, u32) {
    (self.width as u32, self.height as u32)
  }

  /// Reads the next frame and returns the canvas with it as RGBA, `None` after the last.
  pub fn next_frame(&mut self) -> Option<Result<&[u8], DecodeFailure>> {
    let frame = *self.frames.get(self.next_frame)?;

    Some(match self.draw(frame) {
      Ok(()) => {
        self.next_frame += 1;
        Ok(self.canvas.pixels.as_flattened())
      }
      Err(failure) => Err(failure),
    })
  }

  /// Reads the first frame as rows of RGBA.
  pub fn read_rgba(self) -> Result<Vec<u8>, DecodeFailure> {
    self.read_frame_alone(0)
  }

  #[cfg(feature = "webp")]
  pub(crate) fn scaled(&self, target: (usize, usize)) -> Result<Vec<u8>, DecodeFailure> {
    let frame = self.frames[0];
    if (frame.width, frame.height) != (self.width, self.height) {
      return Err(Malformed);
    }
    Ok(read_picture(frame.picture, (self.width, self.height), Some(target))?.into_flattened())
  }

  pub(crate) fn read_frame_alone(mut self, index: usize) -> Result<Vec<u8>, DecodeFailure> {
    let frame = *self.frames.get(index).ok_or(Malformed)?;
    self.canvas = Canvas::default();
    self.next_frame = 0;
    self.draw(frame)?;
    Ok(self.canvas.pixels.into_flattened())
  }

  fn draw(&mut self, frame: Frame<'a>) -> Result<(), DecodeFailure> {
    if frame.x + frame.width > self.width || frame.y + frame.height > self.height {
      return Err(Malformed);
    }

    let pixels = read_picture(frame.picture, (frame.width, frame.height), None)?;
    let covers = (frame.width, frame.height) == (self.width, self.height);

    // Over nothing, blending would only round the colors.
    let blends = frame.blends && !self.canvas.is_blank();
    let area = frame.area();
    let dispose = frame.dispose();
    if covers && !blends {
      self.canvas.replace(pixels, area, dispose);
      return Ok(());
    }
    self
      .canvas
      .draw(self.size(), area, dispose, |y, row, cleared| {
        let source = &pixels[y * frame.width..][..row.len()];
        if !blends {
          row.copy_from_slice(source);
          return;
        }
        for (x, (below, &pixel)) in row.iter_mut().zip(source).enumerate() {
          let empty = cleared.is_some_and(|(left, top, w, h)| {
            (left..left + w).contains(&(area.0 + x as u32))
              && (top..top + h).contains(&(area.1 + y as u32))
          });
          *below = if empty { pixel } else { blend(pixel, *below) };
        }
      });
    Ok(())
  }
}

/// The identifier and data of each chunk of a file. The last may be cut short.
struct Chunks<'a>(&'a [u8]);

impl<'a> Iterator for Chunks<'a> {
  type Item = ([u8; 4], &'a [u8]);

  fn next(&mut self) -> Option<Self::Item> {
    let (id, rest) = self.0.split_first_chunk()?;
    let (size, rest) = rest.split_first_chunk()?;
    let size = u32::from_le_bytes(*size) as usize;
    let (data, _) = rest.split_at(size.min(rest.len()));

    // A chunk of odd size has a byte of padding after it.
    self.0 = rest
      .get(size.saturating_add(size & 1)..)
      .unwrap_or_default();
    Some((*id, data))
  }
}

fn number([a, b, c]: [u8; 3]) -> usize {
  u32::from_le_bytes([a, b, c, 0]) as usize
}

/// Reads the picture among `chunks`, with the alpha that may come before it.
fn read_picture(
  chunks: &[u8],
  size: (usize, usize),
  target: Option<(usize, usize)>,
) -> Result<Vec<Pixel>, DecodeFailure> {
  let mut alpha = None;

  for (id, data) in Chunks(chunks) {
    match &id {
      b"ALPH" => alpha = Some(data),
      b"VP8L" => {
        let pixels = lossless::read(data, size)?;
        return Ok(if let Some(target) = target {
          scale::rgba(&pixels, size.0, target)
        } else {
          pixels
        });
      }
      b"VP8 " => {
        let mut pixels = lossy::read(data, size, target)?;

        if let Some(alpha) = alpha {
          if let Some(target) = target {
            let mut mask = vec![[0; 4]; size.0 * size.1];
            read_alpha(alpha, size, &mut mask)?;
            let samples: Vec<_> = mask.iter().map(|pixel| pixel[3]).collect();
            for (pixel, a) in pixels
              .iter_mut()
              .zip(scale::plane(&samples, size.0, target))
            {
              pixel[3] = a;
            }
          } else {
            read_alpha(alpha, size, &mut pixels)?;
          }
        }
        return Ok(pixels);
      }
      _ => {}
    }
  }
  Err(Truncated)
}

/// Fills in the alpha that an `ALPH` chunk holds.
fn read_alpha(
  data: &[u8],
  (width, height): (usize, usize),
  pixels: &mut [Pixel],
) -> Result<(), DecodeFailure> {
  let (&header, data) = data.split_first().ok_or(Truncated)?;

  match header & 3 {
    0 => {
      let data = data.get(..width * height).ok_or(Truncated)?;

      for (pixel, &alpha) in pixels.iter_mut().zip(data) {
        pixel[3] = alpha;
      }
    }
    1 => {
      for (pixel, levels) in pixels
        .iter_mut()
        .zip(lossless::read_bare(data, (width, height))?)
      {
        pixel[3] = levels[1];
      }
    }
    _ => return Err(Malformed),
  }

  let filter = (header >> 2) & 3;

  if filter > 0 {
    add_predicted_alpha(pixels, width, filter);
  }
  Ok(())
}

/// Adds to the alpha of each pixel what `filter` predicts from the one to the left, the one above,
/// or the gradient of both.
#[optimize(speed)]
fn add_predicted_alpha(pixels: &mut [Pixel], width: usize, filter: u8) {
  let (first, rows) = pixels.split_at_mut(width);
  let mut left = 0;

  for pixel in &mut *first {
    left = pixel[3].wrapping_add(left);
    pixel[3] = left;
  }

  let mut above = &*first;

  for row in rows.chunks_exact_mut(width) {
    let mut corner = above[0][3];
    let mut left = corner;

    for (pixel, above) in row.iter_mut().zip(above) {
      let above = above[3];
      let predicted = match filter {
        1 => left,
        2 => above,
        _ => (i16::from(left) + i16::from(above) - i16::from(corner)).clamp(0, 255) as u8,
      };

      left = pixel[3].wrapping_add(predicted);
      pixel[3] = left;
      corner = above;
    }
    above = row;
  }
}

/// A pixel over the one below, neither multiplied by its alpha, as
/// [libwebp](https://github.com/webmproject/libwebp/blob/e4f7a9f0c7c9fbfae1568bc7fa5c94b989b50872/src/demux/anim_decode.c#L215-L267)
/// blends them.
fn blend(pixel: Pixel, below: Pixel) -> Pixel {
  let alpha = u32::from(pixel[3]);

  if alpha == 255 {
    return pixel;
  }
  if alpha == 0 {
    return below;
  }

  let rest = (u32::from(below[3]) * (256 - alpha)) >> 8;
  let sum = alpha + rest;
  let scale = (1 << 24) / sum;
  let channel = |index: usize| {
    (((u32::from(pixel[index]) * alpha + u32::from(below[index]) * rest) * scale) >> 24) as u8
  };

  [channel(0), channel(1), channel(2), sum as u8]
}

/// The files here come from libwebp, whose decoder gives the pixels to expect.
#[cfg(all(test, feature = "webp", not(target_arch = "wasm32")))]
mod tests {
  mod flat;
  use std::{mem::MaybeUninit, ptr, slice};

  use libwebp_sys::{
    WebPAnimDecoderDelete, WebPAnimDecoderGetNext, WebPAnimDecoderHasMoreFrames,
    WebPAnimDecoderNew, WebPConfig, WebPData, WebPDecodeRGBA, WebPEncode, WebPFree,
    WebPMemoryWrite, WebPMemoryWriter, WebPMemoryWriterClear, WebPMemoryWriterInit, WebPPicture,
    WebPPictureFree, WebPPictureImportRGBA,
  };

  use super::{Chunks, Frame, WebpReader};
  use crate::resources::{image_decoder::DecodeFailure, webp_writer::encode_webp_lossy};

  const SIZE: (usize, usize) = (45, 38);

  #[test]
  fn written_vp8_with_alpha() {
    let rgba = pixels(SIZE, |x, y| (x * 31 + y * 7) as u8);
    let file = encode_webp_lossy(&rgba, (45, 38), 75).unwrap();
    assert_eq!(file, include_bytes!("../../../tests/webp/encoded-vp8.webp"));
  }

  #[test]
  fn written_vp8_matches_libwebp() {
    for size in [(1, 1), (1, 19), (16, 16), SIZE, (129, 67)] {
      for alpha in [false, true] {
        let rgba = pixels(
          size,
          |x, y| if alpha { (x * 31 + y * 7) as u8 } else { 255 },
        );
        for quality in [0, 50, 75, 90, 100] {
          let file = encode_webp_lossy(&rgba, (size.0 as u32, size.1 as u32), quality).unwrap();
          assert_reads_as_libwebp(&file);
          let result = read(&file).unwrap();
          assert!(
            result
              .iter()
              .skip(3)
              .step_by(4)
              .eq(rgba.iter().skip(3).step_by(4))
          );
        }
      }
    }
  }

  #[test]
  fn written_vp8_animation_matches_libwebp() {
    let rgba = pixels(SIZE, |_, _| 255);
    let whole = encode_webp_lossy(&rgba, (45, 38), 75).unwrap();
    let part = encode_webp_lossy(&pixels((17, 15), |x, y| (x * y) as u8), (17, 15), 90).unwrap();
    let frames = [
      Frame {
        x: 0,
        y: 0,
        width: 45,
        height: 38,
        blends: false,
        clears: false,
        duration_ms: 40,
        picture: &whole,
      },
      Frame {
        x: 4,
        y: 6,
        width: 17,
        height: 15,
        blends: false,
        clears: false,
        duration_ms: 40,
        picture: &part,
      },
    ];
    assert_animation_reads_as_libwebp(&animation(&frames), 2);
  }

  /// Smooth colors with an edge through them, and alpha that `alpha` gives.
  fn pixels((width, height): (usize, usize), alpha: impl Fn(usize, usize) -> u8) -> Vec<u8> {
    (0..width * height)
      .flat_map(|index| {
        let (x, y) = (index % width, index / width);
        let edge = if x > y { 90 } else { 0 };

        [
          (x * 5 + edge) as u8,
          (y * 6 + 40) as u8,
          (x * y / 7 + edge) as u8,
          alpha(x, y),
        ]
      })
      .collect()
  }

  fn encoded(
    rgba: &[u8],
    (width, height): (usize, usize),
    set: impl Fn(&mut WebPConfig),
  ) -> Vec<u8> {
    encode_picture(rgba, (width, height), true, set)
  }

  fn encode_picture(
    rgba: &[u8],
    (width, height): (usize, usize),
    argb: bool,
    set: impl Fn(&mut WebPConfig),
  ) -> Vec<u8> {
    let mut config = WebPConfig::new().unwrap();
    let mut picture = WebPPicture::new().unwrap();
    let mut writer = MaybeUninit::<WebPMemoryWriter>::uninit();

    config.quality = 60.0;
    set(&mut config);
    assert_eq!(rgba.len(), width * height * 4);
    picture.width = width as i32;
    picture.height = height as i32;
    picture.use_argb = i32::from(argb);
    // SAFETY: `rgba` holds the picture's rows, `writer` is initialized before use and outlives the
    // encoder, and its bytes are copied before they are freed.
    unsafe {
      WebPMemoryWriterInit(writer.as_mut_ptr());
      picture.writer = Some(WebPMemoryWrite);
      picture.custom_ptr = writer.as_mut_ptr().cast();
      assert_ne!(
        WebPPictureImportRGBA(&mut picture, rgba.as_ptr(), width as i32 * 4),
        0
      );
      assert_ne!(WebPEncode(&config, &mut picture), 0);

      let mut writer = writer.assume_init();
      let bytes = slice::from_raw_parts(writer.mem, writer.size).to_vec();

      WebPMemoryWriterClear(&mut writer);
      WebPPictureFree(&mut picture);
      bytes
    }
  }

  fn read(bytes: &[u8]) -> Result<Vec<u8>, DecodeFailure> {
    WebpReader::new(bytes)?.read_rgba()
  }

  /// The pixels libwebp reads.
  fn read_by_libwebp(bytes: &[u8]) -> Vec<u8> {
    let (mut width, mut height) = (0, 0);

    // SAFETY: libwebp reads within `bytes`, and its buffer of the size it gives is copied before it
    // is freed.
    unsafe {
      let pixels = WebPDecodeRGBA(bytes.as_ptr(), bytes.len(), &mut width, &mut height);

      assert!(!pixels.is_null());

      let copy = slice::from_raw_parts(pixels, width as usize * height as usize * 4).to_vec();

      WebPFree(pixels.cast());
      copy
    }
  }

  /// The canvas after each frame, as libwebp draws it.
  fn animate_by_libwebp(bytes: &[u8]) -> Vec<Vec<u8>> {
    let data = WebPData {
      bytes: bytes.as_ptr(),
      size: bytes.len(),
    };
    let mut frames = Vec::new();

    // SAFETY: `bytes` outlives the decoder, and each canvas is copied before the next is drawn.
    unsafe {
      let decoder = WebPAnimDecoderNew(&data, ptr::null());

      assert!(!decoder.is_null());
      while WebPAnimDecoderHasMoreFrames(decoder) != 0 {
        let (mut canvas, mut time) = (ptr::null_mut(), 0);

        assert_ne!(WebPAnimDecoderGetNext(decoder, &mut canvas, &mut time), 0);
        frames.push(slice::from_raw_parts(canvas, SIZE.0 * SIZE.1 * 4).to_vec());
      }
      WebPAnimDecoderDelete(decoder);
    }
    frames
  }

  #[track_caller]
  fn assert_reads_as_libwebp(bytes: &[u8]) {
    assert!(read(bytes).unwrap() == read_by_libwebp(bytes));
  }

  #[test]
  fn lossy_dequantization_keeps_the_low_sixteen_bits() {
    let bytes = include_bytes!("../../../tests/webp/vp8-coefficients.webp");
    let pixels = read(bytes).unwrap();

    assert_eq!(&pixels[79 * 4..80 * 4], &[127, 114, 191, 255]);
  }

  #[test]
  fn lossy_pictures_read_as_libwebp_reads_them() {
    let opaque = pixels(SIZE, |_, _| 255);

    for quality in [0.0, 30.0, 75.0, 100.0] {
      for (is_strong, sharpness, strength) in
        [(1, 0, 60), (0, 0, 60), (1, 7, 100), (1, 3, 20), (1, 0, 0)]
      {
        assert_reads_as_libwebp(&encoded(&opaque, SIZE, |config| {
          config.quality = quality;
          config.filter_type = is_strong;
          config.filter_sharpness = sharpness;
          config.filter_strength = strength;
          config.sns_strength = 100;
          config.partitions = (sharpness % 4).min(3);
        }));
      }
    }
    for size in [
      (1, 1),
      (2, 3),
      (16, 16),
      (17, 1),
      (1, 33),
      (31, 17),
      (33, 49),
      (65, 63),
    ] {
      assert_reads_as_libwebp(&encoded(&pixels(size, |_, _| 255), size, |_| {}));
    }
  }

  #[test]
  fn alpha_reads_as_libwebp_reads_it() {
    let translucent = pixels(SIZE, |x, y| (x * 7 + y * 3) as u8);

    for compression in [0, 1] {
      for filtering in [0, 1, 2] {
        for quality in [20, 100] {
          assert_reads_as_libwebp(&encoded(&translucent, SIZE, |config| {
            config.alpha_compression = compression;
            config.alpha_filtering = filtering;
            config.alpha_quality = quality;
          }));
        }
      }
    }
  }

  #[test]
  fn lossless_reader_keeps_rgb_under_transparent_pixels() {
    let rgba = pixels(SIZE, |x, y| (x * y) as u8);
    let bytes = encoded(&rgba, SIZE, |config| {
      config.lossless = 1;
      config.exact = 1;
    });

    assert_eq!(read_by_libwebp(&bytes), rgba);
    assert_eq!(read(&bytes).unwrap(), rgba);
  }

  #[test]
  fn lossless_pictures_read_as_libwebp_reads_them() {
    let translucent = pixels(SIZE, |x, y| (x * 7 + y * 3) as u8);
    let noise: Vec<u8> = (0..SIZE.0 * SIZE.1 * 4)
      .map(|index| (index as u32).wrapping_mul(2_654_435_761).to_be_bytes()[1])
      .collect();

    for method in [0, 3, 6] {
      let set = |config: &mut WebPConfig| {
        config.lossless = 1;
        config.method = method;
        config.exact = 1;
      };

      for pixels in [&translucent, &noise] {
        assert_reads_as_libwebp(&encoded(pixels, SIZE, set));
      }
      for colors in [1, 2, 4, 13, 100] {
        let indexed: Vec<u8> = (0..SIZE.0 * SIZE.1)
          .flat_map(|index| {
            let color = (index * index / 11 % colors) as u8;

            [color * 2, 255 - color, color / 2, 255]
          })
          .collect();

        assert_reads_as_libwebp(&encoded(&indexed, SIZE, set));
      }
    }
  }

  fn chunk(id: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut chunk = id.to_vec();

    chunk.extend((data.len() as u32).to_le_bytes());
    chunk.extend(data);
    chunk.resize(chunk.len().next_multiple_of(2), 0);
    chunk
  }

  /// An animation whose frames hold the pictures of whole files.
  fn animation(frames: &[Frame<'_>]) -> Vec<u8> {
    let bytes = |number: usize| (number as u32).to_le_bytes()[..3].to_vec();
    let size = [bytes(SIZE.0 - 1), bytes(SIZE.1 - 1)].concat();
    let mut body = b"WEBP".to_vec();

    body.extend(chunk(b"VP8X", &[&[0x12, 0, 0, 0][..], &size].concat()));
    body.extend(chunk(b"ANIM", &[0; 6]));
    for frame in frames {
      let mut data = [
        bytes(frame.x / 2),
        bytes(frame.y / 2),
        bytes(frame.width - 1),
        bytes(frame.height - 1),
        bytes(frame.duration_ms as usize),
      ]
      .concat();

      data.push(u8::from(!frame.blends) * 2 + u8::from(frame.clears));
      for (id, picture) in Chunks(&frame.picture[12..]) {
        if &id != b"VP8X" {
          data.extend(chunk(&id, picture));
        }
      }
      body.extend(chunk(b"ANMF", &data));
    }
    chunk(b"RIFF", &body)
  }

  #[test]
  fn frames_draw_over_and_clear_as_libwebp_does_it() {
    let whole = encoded(&pixels(SIZE, |_, _| 255), SIZE, |_| {});
    let part = (20, 17);
    let holes = pixels(part, |x, y| if (x / 3 + y / 3) % 2 == 0 { 255 } else { 0 });
    let holes = encoded(&holes, part, |config| config.lossless = 1);
    let lossy = encoded(&pixels(part, |_, _| 255), part, |_| {});
    let glass = pixels(part, |x, y| (x * 12 + y * 3) as u8);
    let glass = encoded(&glass, part, |config| config.lossless = 1);
    let frame = |picture, (x, y), (width, height), blends, clears| Frame {
      x,
      y,
      width,
      height,
      blends,
      clears,
      duration_ms: 40,
      picture,
    };
    let animations = [
      vec![
        frame(&whole, (0, 0), SIZE, true, false),
        frame(&holes, (4, 6), part, true, true),
        frame(&holes, (24, 20), part, false, false),
        frame(&lossy, (2, 2), part, true, false),
        frame(&glass, (6, 4), part, true, false),
        frame(&glass, (12, 10), part, true, true),
        // Partly over the area that the one before leaves cleared.
        frame(&glass, (20, 16), part, true, false),
      ],
      // Frames on an empty canvas, which the first two leave.
      vec![
        frame(&glass, (6, 4), part, true, true),
        frame(&glass, (12, 10), part, true, true),
        frame(&glass, (8, 8), part, true, false),
        frame(&glass, (10, 2), part, true, false),
      ],
    ];

    for frames in animations {
      assert_animation_reads_as_libwebp(&animation(&frames), frames.len());
    }
  }

  #[track_caller]
  fn assert_animation_reads_as_libwebp(bytes: &[u8], count: usize) {
    let expected = animate_by_libwebp(bytes);

    assert_eq!(expected.len(), count);

    let mut reader = WebpReader::new(bytes).unwrap();

    for (index, expected) in expected.iter().enumerate() {
      assert!(reader.next_frame() == Some(Ok(expected)), "frame {index}");
    }
    assert!(reader.next_frame().is_none());
    assert!(reader.read_rgba().as_ref() == Ok(&expected[0]));
  }

  #[test]
  fn data_cut_short_is_truncated() {
    let opaque = pixels(SIZE, |_, _| 255);

    for lossless in [0, 1] {
      let bytes = encoded(&opaque, SIZE, |config| config.lossless = lossless);

      for end in 0..bytes.len() - 8 {
        assert!(read(&bytes[..end]).is_err(), "cut at {end}");
      }
    }
  }

  #[test]
  fn a_canvas_too_large_to_address_is_an_error() {
    let picture = encoded(&pixels(SIZE, |_, _| 255), SIZE, |_| {});
    let mut bytes = animation(&[Frame {
      x: 0,
      y: 0,
      width: SIZE.0,
      height: SIZE.1,
      blends: false,
      clears: false,
      duration_ms: 40,
      picture: &picture,
    }]);

    bytes[24..30].fill(0xFF);
    assert_eq!(read(&bytes), Err(DecodeFailure::TooLarge));
  }
}
