//! WebP images and animations, whose [container](https://developers.google.com/speed/webp/docs/riff_container)
//! holds lossy or lossless pictures.

mod lossless;
pub(crate) mod lossy;
#[cfg(any(feature = "webp", test))]
mod scale;

#[cfg(feature = "webp")]
use std::mem::swap;

#[cfg(feature = "webp")]
use super::image_decoder::{Dispose, FrameInfo};
use lossless::Pixel;

use crate::resources::image_decoder::{
  Canvas,
  DecodeFailure::{self, Malformed, TooLarge, Truncated},
};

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
  frames: Frames<'a>,
  cursor: Frames<'a>,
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

impl<'a> Frame<'a> {
  #[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
  fn anmf(data: &'a [u8]) -> Result<Self, DecodeFailure> {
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

    Ok(Self {
      x: number([x0, x1, x2]) * 2,
      y: number([y0, y1, y2]) * 2,
      width: number([w0, w1, w2]) + 1,
      height: number([h0, h1, h2]) + 1,
      blends: flags & 2 == 0,
      clears: flags & 1 != 0,
      #[cfg(feature = "webp")]
      duration_ms: number([_d0, _d1, _d2]) as u32,
      picture,
    })
  }

  fn area(&self) -> (u32, u32, u32, u32) {
    (
      self.x as u32,
      self.y as u32,
      self.width as u32,
      self.height as u32,
    )
  }
  #[cfg(feature = "webp")]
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
  #[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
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
      frames: Frames::default(),
      cursor: Frames::default(),
      canvas: Canvas::default(),
    };
    let mut is_animated = false;
    let mut has_animation_header = false;

    let mut chunks = Chunks(input);
    while let Some((id, data)) = chunks.next() {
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
          data.first_chunk::<6>().ok_or(Truncated)?;
          has_animation_header = true;
        }
        b"ANMF" if is_animated => {
          if !has_animation_header {
            return Err(Malformed);
          }
          let frame = Frame::anmf(data)?;
          if frame.x + frame.width > reader.width || frame.y + frame.height > reader.height {
            return Err(Malformed);
          }
          if reader.frames.first.is_none() {
            reader.frames = Frames {
              first: Some(frame),
              rest: chunks,
            };
          }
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
          } else if (reader.width, reader.height) != (width, height) {
            return Err(Malformed);
          }
          reader.frames.first = Some(Frame {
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

    if reader.frames.first.is_none() {
      return Err(Malformed);
    }
    if reader
      .width
      .checked_mul(reader.height)
      .is_none_or(|pixels| pixels > MAX_PIXELS)
    {
      return Err(TooLarge);
    }
    reader.cursor = reader.frames;
    Ok(reader)
  }

  #[cfg(feature = "webp")]
  pub(crate) fn frame_infos(&self) -> impl Iterator<Item = FrameInfo> {
    self.frames.map(|frame| FrameInfo {
      rect: frame.area(),
      duration_ms: frame.duration_ms.max(1),
      blends: frame.blends,
      dispose: frame.dispose(),
    })
  }

  /// The width and height of the canvas.
  pub fn size(&self) -> (u32, u32) {
    (self.width as u32, self.height as u32)
  }

  /// Reads the next frame and returns the canvas with it as RGBA, `None` after the last.
  pub fn next_frame(&mut self) -> Option<Result<&[u8], DecodeFailure>> {
    let mut cursor = self.cursor;
    let frame = cursor.next()?;

    Some(match self.draw(frame) {
      Ok(()) => {
        self.cursor = cursor;
        Ok(self.canvas.pixels.as_flattened())
      }
      Err(failure) => Err(failure),
    })
  }

  /// Passes over the next frame, whose canvas the caller holds.
  #[cfg(feature = "webp")]
  pub(crate) fn skip_frame(&mut self) {
    self.cursor.next();
  }

  /// Draws the next frame onto `canvas`, `None` after the last.
  #[cfg(feature = "webp")]
  pub(crate) fn draw_next(&mut self, canvas: &mut Canvas) -> Option<Result<(), DecodeFailure>> {
    swap(&mut self.canvas, canvas);
    let drawn = self.next_frame().map(|frame| frame.map(|_| ()));
    swap(&mut self.canvas, canvas);
    drawn
  }

  /// Reads the first frame as rows of RGBA.
  pub fn read_rgba(self) -> Result<Vec<u8>, DecodeFailure> {
    self.read_frame_alone(0)
  }

  #[cfg(feature = "webp")]
  pub(crate) fn scaled(&self, target: (usize, usize)) -> Result<Vec<u8>, DecodeFailure> {
    let frame = self.frames.first.ok_or(Malformed)?;
    if (frame.width, frame.height) != (self.width, self.height) {
      return Err(Malformed);
    }
    Ok(read_picture(frame.picture, (self.width, self.height), Some(target))?.into_flattened())
  }

  pub(crate) fn read_frame_alone(mut self, index: usize) -> Result<Vec<u8>, DecodeFailure> {
    let frame = self.frames.nth(index).ok_or(Malformed)?;
    self.canvas = Canvas::default();
    self.draw(frame)?;
    Ok(self.canvas.pixels.into_flattened())
  }

  #[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
  fn draw(&mut self, frame: Frame<'a>) -> Result<(), DecodeFailure> {
    if frame.x + frame.width > self.width || frame.y + frame.height > self.height {
      return Err(Malformed);
    }

    let pixels = read_picture(
      frame.picture,
      (frame.width, frame.height),
      #[cfg(any(feature = "webp", test))]
      None,
    )?;
    let covers = (frame.width, frame.height) == (self.width, self.height);

    // Over nothing, blending would only round the colors.
    let blends = frame.blends && !self.canvas.is_blank();
    let area = frame.area();
    if covers && !blends {
      self.canvas.replace(pixels, area, frame.clears);
      return Ok(());
    }
    self
      .canvas
      .draw(self.size(), area, frame.clears, |y, row, cleared| {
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

/// Only the first frame and a slice of the validated remaining chunks are retained.
#[derive(Clone, Copy, Default)]
struct Frames<'a> {
  first: Option<Frame<'a>>,
  rest: Chunks<'a>,
}
impl<'a> Iterator for Frames<'a> {
  type Item = Frame<'a>;
  fn next(&mut self) -> Option<Self::Item> {
    if let Some(frame) = self.first.take() {
      return Some(frame);
    }
    let (_, data) = self.rest.find(|(id, _)| id == b"ANMF")?;
    Frame::anmf(data).ok()
  }
}

/// The identifier and data of each chunk of a file. The last may be cut short.
#[derive(Clone, Copy, Default)]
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
#[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
fn read_picture(
  chunks: &[u8],
  size: (usize, usize),
  #[cfg(any(feature = "webp", test))] target: Option<(usize, usize)>,
) -> Result<Vec<Pixel>, DecodeFailure> {
  let mut alpha = None;

  for (id, data) in Chunks(chunks) {
    match &id {
      b"ALPH" => alpha = Some(data),
      b"VP8L" => {
        let pixels = lossless::read(data, size)?;
        #[cfg(any(feature = "webp", test))]
        if let Some(target) = target {
          return Ok(scale::rgba(&pixels, size.0, target));
        }
        return Ok(pixels);
      }
      b"VP8 " => {
        let mut pixels = lossy::read(
          data,
          size,
          #[cfg(any(feature = "webp", test))]
          target,
        )?;

        if let Some(alpha) = alpha {
          #[cfg(any(feature = "webp", test))]
          if let Some(target) = target {
            let mut scaler = scale::Scaler::new(size, target);
            let mut rows = pixels.chunks_exact_mut(target.0);
            read_alpha(alpha, size, &mut |row| {
              scaler.push_row(row, &mut |scaled| {
                if let Some(dst) = rows.next() {
                  for (pixel, &a) in dst.iter_mut().zip(scaled) {
                    pixel[3] = a;
                  }
                }
              });
            })?;
            return Ok(pixels);
          }
          let mut rows = pixels.chunks_exact_mut(size.0);
          read_alpha(alpha, size, &mut |row| {
            if let Some(dst) = rows.next() {
              for (pixel, &a) in dst.iter_mut().zip(row) {
                pixel[3] = a;
              }
            }
          })?;
        }
        return Ok(pixels);
      }
      _ => {}
    }
  }
  Err(Truncated)
}

/// Decodes and unfilters an `ALPH` chunk, passing each decoded alpha row to `on_row`.
#[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
fn read_alpha(
  data: &[u8],
  (width, height): (usize, usize),
  on_row: &mut dyn FnMut(&[u8]),
) -> Result<(), DecodeFailure> {
  let (&header, data) = data.split_first().ok_or(Truncated)?;
  let owned;
  let plane = match header & 3 {
    0 => data.get(..width * height).ok_or(Truncated)?,
    1 => {
      owned = lossless::read_alpha(data, (width, height))?;
      &owned
    }
    _ => return Err(Malformed),
  };

  let filter = (header >> 2) & 3;
  if filter == 0 {
    for row in plane.chunks_exact(width) {
      on_row(row);
    }
    return Ok(());
  }

  let mut prev = vec![0u8; width];
  let mut cur = vec![0u8; width];
  let mut rows = plane.chunks_exact(width);

  if let Some(first) = rows.next() {
    let mut left = 0u8;
    for (dst, &src) in cur.iter_mut().zip(first) {
      left = src.wrapping_add(left);
      *dst = left;
    }
    on_row(&cur);
    std::mem::swap(&mut prev, &mut cur);
  }

  for src_row in rows {
    let mut corner = prev[0];
    let mut left = corner;
    for ((dst, &src), &above) in cur.iter_mut().zip(src_row).zip(&prev) {
      let predicted = match filter {
        1 => left,
        2 => above,
        _ => (i16::from(left) + i16::from(above) - i16::from(corner)).clamp(0, 255) as u8,
      };
      left = src.wrapping_add(predicted);
      *dst = left;
      corner = above;
    }
    on_row(&cur);
    std::mem::swap(&mut prev, &mut cur);
  }

  Ok(())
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

#[cfg(all(test, feature = "webp"))]
mod tests {
  mod flat;

  use xxhash_rust::xxh3::xxh3_64;

  use super::{Chunks, Frame, WebpReader};
  use crate::resources::{image_decoder::DecodeFailure, webp_writer::encode_webp_lossy};

  const SIZE: (usize, usize) = (45, 38);

  #[test]
  fn written_vp8_with_alpha() {
    let rgba = pixels(SIZE, |x, y| (x * 31 + y * 7) as u8);
    let file = encode_webp_lossy(&rgba, (45, 38), 75).unwrap();
    assert_eq!(file, include_bytes!("../../../tests/webp/encoded-vp8.webp"));
  }

  // Files and row-major RGBA hashes recorded before replacing the native decoder.
  macro_rules! fixture {
    ($name:literal) => {
      include_bytes!(concat!("../../../tests/webp/reference/", $name)).as_slice()
    };
  }

  #[test]
  fn reference_pictures() {
    for (file, hash) in [
      (fixture!("q0-filtered.webp"), 0x6795_2af2_55b7_2fbd),
      (fixture!("q30-simple.webp"), 0x5959_4f0a_f48a_3f4d),
      (fixture!("q75-sharp.webp"), 0xba27_9154_be35_f919),
      (fixture!("q100-unfiltered.webp"), 0x6918_024e_8d14_c31d),
      (fixture!("one-pixel.webp"), 0xedba_192a_97d0_a5d6),
      (fixture!("two-by-three.webp"), 0xb087_c98b_0b25_c419),
      (fixture!("one-row.webp"), 0x54ff_f071_8e50_2912),
      (fixture!("one-column.webp"), 0xfefa_d47c_f57c_894c),
      (fixture!("odd-31x17.webp"), 0x0a08_43a6_021f_40cc),
      (fixture!("odd-33x49.webp"), 0xc8c5_165b_ed28_141a),
      (fixture!("odd-65x63.webp"), 0x0bd5_6dcd_d179_96e2),
      (fixture!("alpha-raw-q20.webp"), 0xa66b_cf1e_1429_7e6a),
      (fixture!("alpha-raw-q100.webp"), 0xd864_8b8e_d821_6c0d),
      (fixture!("alpha-compressed-q20.webp"), 0xa66b_cf1e_1429_7e6a),
      (
        fixture!("alpha-compressed-q100.webp"),
        0xd864_8b8e_d821_6c0d,
      ),
      (fixture!("alpha-filtered-q20.webp"), 0xa66b_cf1e_1429_7e6a),
      (fixture!("rgba-method0.webp"), 0x9421_76ed_caeb_f163),
      (fixture!("noise-method0.webp"), 0x427f_1b94_f9f0_e222),
      (fixture!("solid.webp"), 0x7978_0b5d_0e0c_aab9),
      (fixture!("palette-4.webp"), 0x5b14_246e_cc40_5aa8),
      (fixture!("palette-100.webp"), 0x654f_33e5_9a9f_fd06),
      (fixture!("rgba-method3.webp"), 0x9421_76ed_caeb_f163),
      (fixture!("rgba-method6.webp"), 0x9421_76ed_caeb_f163),
      (fixture!("noise-method6.webp"), 0x427f_1b94_f9f0_e222),
      (fixture!("transparent-rgb.webp"), 0x1726_8d2f_17f6_6330),
    ] {
      assert_eq!(xxh3_64(&read(file).unwrap()), hash);
    }
  }

  #[test]
  fn malformed_pictures() {
    for file in [
      fixture!("bad-signature.webp"),
      fixture!("canvas-mismatch.webp"),
      fixture!("truncated.webp"),
    ] {
      assert!(read(file).is_err());
    }
  }

  #[test]
  fn scaled_planes() {
    let reader = WebpReader::new(fixture!("scaled-lossy.webp")).unwrap();
    for (size, hash) in [
      ((1, 1), 0x1a48_64b4_2721_b580),
      ((13, 9), 0x9fb1_c546_6b3e_2327),
      ((22, 19), 0x1672_3206_0cec_810d),
      ((31, 12), 0x14b0_a7e5_1ccf_12d0),
      ((40, 37), 0x6c9c_6478_73c3_0cea),
    ] {
      assert_eq!(xxh3_64(&reader.scaled(size).unwrap()), hash, "{size:?}");
    }
    let reader = WebpReader::new(fixture!("scaled-lossless.webp")).unwrap();
    for (size, hash) in [
      ((1, 1), 0x28c6_2619_0368_0c20),
      ((13, 9), 0xa46d_a0a3_04b1_9246),
      ((22, 19), 0x8dea_991d_1a6e_e611),
      ((31, 12), 0x98cb_a648_34c1_2be4),
      ((40, 37), 0x9c78_7d7c_0dc5_5839),
    ] {
      assert_eq!(xxh3_64(&reader.scaled(size).unwrap()), hash, "{size:?}");
    }
  }

  #[test]
  fn frames_draw_over_and_clear() {
    assert_animation(
      fixture!("offsets.webp"),
      &[
        0x2c18_9196_a45b_bafd,
        0x614c_9a35_d335_0c81,
        0xd319_e7a5_1cbe_226b,
        0x966c_d249_37cd_dd17,
        0x01bf_62d4_8e53_3741,
        0xecb0_87f0_e739_c211,
        0x3e38_c1e0_af77_704e,
      ],
    );
    assert_animation(
      fixture!("blend-and-clear.webp"),
      &[
        0xde88_624b_6440_7cc8,
        0xdc62_9d54_720d_f726,
        0x753c_3c04_b7a8_26f3,
        0x7332_ee60_6eab_3695,
      ],
    );
  }

  #[track_caller]
  fn assert_animation(bytes: &[u8], hashes: &[u64]) {
    let mut reader = WebpReader::new(bytes).unwrap();
    for (i, &hash) in hashes.iter().enumerate() {
      let canvas = reader.next_frame().unwrap().unwrap();
      assert_eq!(xxh3_64(canvas), hash, "frame {i}");
    }
    assert!(reader.next_frame().is_none());
    assert_eq!(xxh3_64(&reader.read_rgba().unwrap()), hashes[0]);
  }

  #[test]
  fn written_vp8_matches_reference() {
    // Size, alpha and quality follow the loop order below.
    let mut expected = [
      0x2925_09e8_0c4d_9804,
      0x2925_09e8_0c4d_9804,
      0x2925_09e8_0c4d_9804,
      0x2925_09e8_0c4d_9804,
      0x2925_09e8_0c4d_9804,
      0x858f_28e7_b4a8_416e,
      0x858f_28e7_b4a8_416e,
      0x858f_28e7_b4a8_416e,
      0x858f_28e7_b4a8_416e,
      0x858f_28e7_b4a8_416e,
      0x8ea2_87e7_f3ed_da16,
      0xdbee_9d42_f97a_b4bf,
      0x6646_6bbc_f19e_7e69,
      0x43da_18c2_2d2d_8532,
      0x3dc7_dfd7_edb0_6434,
      0x58df_39e3_51da_f631,
      0x3aaa_6d68_7aaa_d329,
      0x447b_9196_5ecc_d01e,
      0x8bf0_8f75_e079_11c5,
      0x10c3_8eb4_9eb3_7e72,
      0xe4a4_0d6a_91f1_502f,
      0xfd6b_5384_2059_48f7,
      0x3ea7_c147_d8f2_5265,
      0xeea7_b088_ebd9_306f,
      0x9f5f_6fc6_b860_a649,
      0x73ea_b34d_f11e_f919,
      0x9102_6aeb_57ac_23e2,
      0x38cb_0fc1_1d87_e206,
      0xc428_4f28_fceb_4ad0,
      0x33b5_ed1f_5ceb_7263,
      0x730a_6803_9e5f_94a7,
      0x653e_ffa7_d6b8_a775,
      0xc04d_1eee_6130_dd9e,
      0x0fb3_0852_e269_47ec,
      0xceb2_787c_c9d5_b680,
      0xa27f_33b6_02b9_f8b4,
      0x0f43_2adc_1a39_4a5e,
      0xcdac_e825_c012_26b6,
      0x23f2_39ee_7000_85c6,
      0x9895_2f5c_6e38_c02d,
      0x1bde_172c_95fa_6b77,
      0xb3f4_88b0_505e_3031,
      0x6d2c_9010_ac06_15ef,
      0xf422_b013_37cc_27b2,
      0x690c_67b3_a435_c680,
      0x8d70_a29b_5c82_bde9,
      0xdf6b_14b1_dbec_e8f8,
      0xbfba_7869_8145_9650,
      0xb849_4c65_f2d7_de28,
      0xb380_a582_b1b9_23af,
    ]
    .into_iter();
    for size in [(1, 1), (1, 19), (16, 16), SIZE, (129, 67)] {
      for alpha in [false, true] {
        let rgba = pixels(
          size,
          |x, y| if alpha { (x * 31 + y * 7) as u8 } else { 255 },
        );
        for quality in [0, 50, 75, 90, 100] {
          let file = encode_webp_lossy(&rgba, (size.0 as u32, size.1 as u32), quality).unwrap();

          match (size, alpha, quality) {
            ((1, 19), true, 50) => assert_eq!(xxh3_64(&file), 0x587c_1b12_20b4_7c4b),
            ((16, 16), false, 90) => assert_eq!(xxh3_64(&file), 0xe586_c310_a833_b3e2),
            (SIZE, true, 75) => assert_eq!(xxh3_64(&file), 0xc91b_1568_e2f2_6ac9),
            _ => {}
          }
          let result = read(&file).unwrap();
          assert_eq!(
            Some(xxh3_64(&result)),
            expected.next(),
            "{size:?} alpha={alpha} quality={quality}"
          );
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
  fn written_vp8_animation_matches_reference() {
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
    assert_animation(
      &animation(&frames),
      &[0xc04d_1eee_6130_dd9e, 0x908e_861e_ea5f_0b40],
    );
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

  fn read(bytes: &[u8]) -> Result<Vec<u8>, DecodeFailure> {
    WebpReader::new(bytes)?.read_rgba()
  }

  #[test]
  fn refuses_a_still_of_another_size_than_its_canvas() {
    // libwebp refuses this file too.
    let bytes = include_bytes!("../../../tests/webp/reference/canvas-mismatch.webp");

    assert!(matches!(read(bytes), Err(DecodeFailure::Malformed)));
  }

  #[test]
  fn lossy_dequantization_keeps_the_low_sixteen_bits() {
    let bytes = include_bytes!("../../../tests/webp/vp8-coefficients.webp");
    let pixels = read(bytes).unwrap();

    assert_eq!(&pixels[79 * 4..80 * 4], &[127, 114, 191, 255]);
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
  fn data_cut_short_is_truncated() {
    for bytes in [
      fixture!("scaled-lossy.webp"),
      fixture!("scaled-lossless.webp"),
    ] {
      for end in 0..bytes.len() - 8 {
        assert!(read(&bytes[..end]).is_err(), "cut at {end}");
      }
    }
  }

  #[test]
  fn a_canvas_too_large_to_address_is_an_error() {
    let picture = fixture!("scaled-lossy.webp");
    let mut bytes = animation(&[Frame {
      x: 0,
      y: 0,
      width: SIZE.0,
      height: SIZE.1,
      blends: false,
      clears: false,
      duration_ms: 40,
      picture,
    }]);

    bytes[24..30].fill(0xFF);
    assert_eq!(read(&bytes), Err(DecodeFailure::TooLarge));
  }

  #[test]
  fn scaled_lossy_alpha_matches_full_decode_and_plane_scale() {
    for file in [
      fixture!("alpha-raw-q20.webp"),
      fixture!("alpha-raw-q100.webp"),
      fixture!("alpha-compressed-q20.webp"),
      fixture!("alpha-compressed-q100.webp"),
      fixture!("alpha-filtered-q20.webp"),
    ] {
      let reader = WebpReader::new(file).unwrap();
      let full = read(file).unwrap();
      let full_alpha: Vec<u8> = full.as_chunks::<4>().0.iter().map(|p| p[3]).collect();
      let (w, h) = (reader.width, reader.height);

      for target in [(1, 1), (13, 9), (22, 19), (w, h), (w + 7, h + 5)] {
        let scaled = reader.scaled(target).unwrap();
        let actual_alpha: Vec<u8> = scaled.as_chunks::<4>().0.iter().map(|p| p[3]).collect();
        let expected_alpha = super::scale::plane(&full_alpha, w, target);
        assert_eq!(actual_alpha, expected_alpha, "target={target:?}");
      }
    }
  }
}
