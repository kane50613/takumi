use std::{borrow::Cow, io::Write, iter::from_fn, mem, ops::Range};

use crate::{
  Result,
  error::{Error, WebPError},
  write::{AnimatedWebpOptions, AnimationFrame, Bitmap, FrameRegion},
};

#[cfg(target_arch = "wasm32")]
mod image_webp;
#[cfg(not(target_arch = "wasm32"))]
mod libwebp;

#[cfg(target_arch = "wasm32")]
pub(crate) use image_webp::{encode_animated_webp, write_webp_lossless};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use libwebp::{encode_animated_webp, write_webp_lossless, write_webp_lossy};

pub(super) const U24_MAX: u32 = 0xffffff;

/// Encodes a sequence of RGBA frames into an animated WebP.
pub fn write_animated_webp<W: Write>(
  frames: Cow<'_, [AnimationFrame]>,
  destination: &mut W,
  options: AnimatedWebpOptions,
) -> Result<()> {
  encode_animated_webp(
    frames.into_owned().into_iter().map(Ok),
    destination,
    options,
  )
}

fn pixels_visibly_equal(a: &[u8; 4], b: &[u8; 4]) -> bool {
  a == b || (a[3] == 0 && b[3] == 0)
}

/// The bounding box of visibly differing pixels between two images of equal size, with its origin
/// rounded down to even as the ANMF container stores offsets halved, `None` when none differ.
fn changed_region(previous: &Bitmap, current: &Bitmap) -> Option<FrameRegion> {
  let changed = FrameRegion::changed(previous, current, pixels_visibly_equal)?;
  let x = changed.x & !1;
  let y = changed.y & !1;

  Some(FrameRegion {
    x,
    y,
    width: changed.x + changed.width - x,
    height: changed.y + changed.height - y,
  })
}

#[cfg(target_arch = "wasm32")]
impl FrameRegion {
  pub(super) fn covers(&self, image: &Bitmap) -> bool {
    self.x == 0 && self.y == 0 && self.width == image.width() && self.height == image.height()
  }

  pub(super) fn crop(&self, image: &Bitmap) -> Bitmap {
    image.crop_inside(self.x, self.y, self.width, self.height)
  }
}

/// Where an encoded frame lands on the canvas and whether it blends over it.
#[derive(Debug, Clone, Copy)]
pub(super) struct FramePlacement {
  pub region: FrameRegion,
  pub blend: bool,
}

impl FramePlacement {
  pub(super) fn first(image: &Bitmap, options: &AnimatedWebpOptions) -> Self {
    Self {
      region: FrameRegion::full(image.width(), image.height()),
      blend: options.blend,
    }
  }

  /// Placement for `current` relative to `previous`, or `None` when the frames
  /// are identical and should merge into one longer frame.
  pub(super) fn next(
    previous: &Bitmap,
    current: &Bitmap,
    canvas_width: u32,
    canvas_height: u32,
    options: &AnimatedWebpOptions,
  ) -> Option<Self> {
    let same_dimensions = previous.dimensions() == current.dimensions();
    // Diffing needs the canvas to keep holding the previous frame: dispose clears
    // the rectangle, and a sub-canvas frame never wrote the pixels around it.
    let diffable =
      same_dimensions && current.dimensions() == (canvas_width, canvas_height) && !options.dispose;

    if diffable {
      let region = changed_region(previous, current)?;

      // No-blend so the rectangle replaces the canvas; blending would compose the
      // two alphas instead of matching the source frame.
      return Some(Self {
        region,
        blend: false,
      });
    }

    if previous == current {
      return None;
    }

    Some(Self {
      region: FrameRegion::full(current.width(), current.height()),
      blend: options.blend,
    })
  }
}

/// Frames that differ from the preceding image, with identical runs held for their total delay.
pub(super) struct UniqueFrame {
  pub image: Bitmap,
  pub placement: FramePlacement,
  pub duration_ms: u64,
}

impl UniqueFrame {
  fn new(frame: AnimationFrame, placement: FramePlacement) -> Self {
    Self {
      image: frame.image,
      placement,
      duration_ms: u64::from(frame.duration_ms),
    }
  }

  pub(super) fn coalesce(
    first: AnimationFrame,
    mut frames: impl Iterator<Item = Result<AnimationFrame>>,
    options: AnimatedWebpOptions,
  ) -> impl Iterator<Item = Result<Self>> {
    let (width, height) = first.image.dimensions();
    let placement = FramePlacement::first(&first.image, &options);
    let mut pending = Some(Self::new(first, placement));

    from_fn(move || {
      let current = pending.as_mut()?;

      for frame in frames.by_ref() {
        let frame = match frame {
          Ok(frame) => frame,
          Err(error) => return Some(Err(error)),
        };

        if let Some(placement) =
          FramePlacement::next(&current.image, &frame.image, width, height, &options)
        {
          return Some(Ok(mem::replace(current, Self::new(frame, placement))));
        }

        current.duration_ms = current
          .duration_ms
          .saturating_add(u64::from(frame.duration_ms));
      }

      pending.take().map(Ok)
    })
  }
}

/// A frame's encoded WebP file, located down to the VP8 or VP8L chunk an ANMF
/// frame wraps.
pub(super) struct EncodedFrame<B> {
  encoded: B,
  payload_range: Range<usize>,
  tag: [u8; 4],
  placement: FramePlacement,
  duration_ms: u64,
}

struct FrameChunk<'a> {
  tag: [u8; 4],
  payload: &'a [u8],
  placement: FramePlacement,
  duration_ms: u32,
}

impl<B: AsRef<[u8]>> EncodedFrame<B> {
  /// `None` when `encoded` holds no VP8 or VP8L chunk.
  pub(super) fn new(encoded: B, placement: FramePlacement, duration_ms: u64) -> Option<Self> {
    let (tag, payload_range) = vp8_chunk(encoded.as_ref())?;

    Some(Self {
      encoded,
      payload_range,
      tag,
      placement,
      duration_ms,
    })
  }

  fn chunks(&self, dispose: bool) -> impl Iterator<Item = FrameChunk<'_>> {
    // Spread the delay evenly. A short final delay can be rounded up by players.
    let count = self.duration_ms.div_ceil(u64::from(U24_MAX)).max(1);
    let delay = (self.duration_ms / count) as u32;
    let extra = self.duration_ms % count;

    (0..count).map(move |index| {
      let duration_ms = delay + u32::from(index < extra);

      if index == 0 || dispose {
        FrameChunk {
          tag: self.tag,
          payload: &self.encoded.as_ref()[self.payload_range.clone()],
          placement: self.placement,
          duration_ms,
        }
      } else {
        // A transparent pixel holds the canvas without applying the source alpha again.
        // https://github.com/webmproject/libwebp/blob/5beb026c077b220c619f3942036370460e9a7fd6/src/mux/anim_encode.c#L1143-L1190
        FrameChunk {
          tag: *b"VP8L",
          payload: &[0x2f, 0, 0, 0, 0x10, 0x88, 0x88, 0x08],
          placement: FramePlacement {
            region: FrameRegion::full(1, 1),
            blend: true,
          },
          duration_ms,
        }
      }
    })
  }
}

/// Finds the VP8 or VP8L chunk of a single-image WebP file.
fn vp8_chunk(buf: &[u8]) -> Option<([u8; 4], Range<usize>)> {
  const RIFF_HEADER_SIZE: usize = 12;

  if buf.len() < RIFF_HEADER_SIZE {
    return None;
  }

  let mut offset = RIFF_HEADER_SIZE;
  while offset + 8 <= buf.len() {
    let tag: [u8; 4] = buf[offset..offset + 4].try_into().ok()?;
    let len = u32::from_le_bytes(buf[offset + 4..offset + 8].try_into().ok()?) as usize;
    if &tag == b"VP8 " || &tag == b"VP8L" {
      let payload_start = offset + 8;
      let payload_end = payload_start.checked_add(len)?;
      if payload_end > buf.len() {
        return None;
      }

      return Some((tag, payload_start..payload_end));
    }

    let padding = len & 1;
    offset = (offset + 8).checked_add(len + padding)?;
  }

  None
}

const VP8X_CHUNK_BYTES: usize = 18;
const ANIM_CHUNK_BYTES: usize = 14;

fn anmf_chunk_bytes(vp8_len: usize) -> Result<usize> {
  8usize
    .checked_add(16)
    .and_then(|v| v.checked_add(8))
    .and_then(|v| v.checked_add(vp8_len))
    .and_then(|v| v.checked_add(vp8_len & 1))
    .ok_or(WebPError::ContainerSizeOverflow.into())
}

fn write_le24<W: Write>(destination: &mut W, value: u32) -> Result<()> {
  destination.write_all(&value.to_le_bytes()[..3])?;
  Ok(())
}

/// Writes the animated WebP container around already-encoded frames.
pub(super) fn write_riff_container<W: Write, B: AsRef<[u8]>>(
  frames: &[EncodedFrame<B>],
  canvas_width: u32,
  canvas_height: u32,
  destination: &mut W,
  options: &AnimatedWebpOptions,
) -> Result<()> {
  let chunks = || {
    frames
      .iter()
      .flat_map(|frame| frame.chunks(options.dispose))
  };
  let frames_total = chunks().try_fold(0usize, |acc, frame| {
    acc
      .checked_add(anmf_chunk_bytes(frame.payload.len())?)
      .ok_or(WebPError::ContainerSizeOverflow)
      .map_err(Error::from)
  })?;
  let riff_payload_usize = 4usize
    .checked_add(VP8X_CHUNK_BYTES)
    .and_then(|v| v.checked_add(ANIM_CHUNK_BYTES))
    .and_then(|v| v.checked_add(frames_total))
    .ok_or(WebPError::ContainerSizeOverflow)?;
  let riff_payload =
    u32::try_from(riff_payload_usize).map_err(|_| WebPError::ContainerSizeOverflow)?;

  destination.write_all(b"RIFF")?;
  destination.write_all(&riff_payload.to_le_bytes())?;
  destination.write_all(b"WEBP")?;

  let vp8x_flags: u8 = (1 << 1) | (1 << 4); // animation + alpha
  destination.write_all(b"VP8X")?;
  destination.write_all(&10u32.to_le_bytes())?;
  destination.write_all(&[vp8x_flags, 0, 0, 0])?;
  write_le24(destination, canvas_width - 1)?;
  write_le24(destination, canvas_height - 1)?;

  destination.write_all(b"ANIM")?;
  destination.write_all(&6u32.to_le_bytes())?;
  destination.write_all(&[0u8; 4])?;
  destination.write_all(&options.loop_count.unwrap_or(0).to_le_bytes())?;

  for frame in chunks() {
    let vp8_len = frame.payload.len();
    let anmf_payload_size = u32::try_from(anmf_chunk_bytes(vp8_len)? - 8)
      .map_err(|_| WebPError::ContainerSizeOverflow)?;

    let region = frame.placement.region;
    let frame_flags: u8 = (u8::from(!frame.placement.blend) << 1) | u8::from(options.dispose);

    destination.write_all(b"ANMF")?;
    destination.write_all(&anmf_payload_size.to_le_bytes())?;
    write_le24(destination, region.x / 2)?;
    write_le24(destination, region.y / 2)?;
    write_le24(destination, region.width - 1)?;
    write_le24(destination, region.height - 1)?;
    write_le24(destination, frame.duration_ms)?;
    destination.write_all(&[frame_flags])?;
    destination.write_all(&frame.tag)?;
    let vp8_len_u32 = u32::try_from(vp8_len).map_err(|_| WebPError::ContainerSizeOverflow)?;
    destination.write_all(&vp8_len_u32.to_le_bytes())?;
    destination.write_all(frame.payload)?;
    if vp8_len & 1 == 1 {
      destination.write_all(&[0u8])?;
    }
  }

  Ok(())
}

pub(super) fn has_any_alpha_pixel(image: &Bitmap) -> bool {
  // An AND over sixteen pixels at a time vectorizes where a per-pixel `any` cannot.
  let opaque = |pixels: &[u8]| {
    let all = pixels
      .as_chunks::<4>()
      .0
      .iter()
      .fold(u32::MAX, |all, pixel| all & u32::from_le_bytes(*pixel));

    all >> 24 == 0xFF
  };
  let (runs, tail) = image.as_raw().as_chunks::<64>();

  !(runs.iter().all(|run| opaque(run)) && opaque(tail))
}

#[cfg(test)]
mod tests {

  use super::*;

  #[test]
  fn any_translucent_pixel_counts_wherever_it_sits() {
    let opaque = Bitmap::from_pixel(9, 5, [10, 20, 30, 255]);

    assert!(!has_any_alpha_pixel(&opaque));
    assert!(!has_any_alpha_pixel(&Bitmap::new(0, 0)));
    for index in [0, 15, 16, 31, 40, 44] {
      let mut translucent = opaque.clone();

      translucent.put_pixel(index % 9, index / 9, [10, 20, 30, 254]);
      assert!(has_any_alpha_pixel(&translucent), "pixel {index}");
    }
  }

  #[test]
  fn vp8_chunk_reads_chunk_tag_not_chunk_size() {
    let encoded = [
      b'R', b'I', b'F', b'F', 16, 0, 0, 0, b'W', b'E', b'B', b'P', b'V', b'P', b'8', b' ', 4, 0, 0,
      0, 1, 2, 3, 4,
    ];

    assert_eq!(vp8_chunk(&encoded), Some((*b"VP8 ", 20..24)));
  }

  #[test]
  fn diff_rounds_origin_down_to_even_and_grows_size() {
    let base = Bitmap::from_pixel(10, 10, [0, 0, 0, 255]);
    let mut changed = base.clone();
    changed.put_pixel(5, 3, [255, 0, 0, 255]);
    changed.put_pixel(7, 7, [0, 255, 0, 255]);

    let region = changed_region(&base, &changed).unwrap();
    assert_eq!(
      region,
      FrameRegion {
        x: 4,
        y: 2,
        width: 4,
        height: 6
      }
    );
  }

  #[test]
  fn diff_of_identical_images_is_none() {
    let base = Bitmap::from_pixel(8, 8, [1, 2, 3, 255]);

    assert_eq!(changed_region(&base, &base.clone()), None);
  }

  #[test]
  fn diff_ignores_rgb_under_alpha_zero() {
    let mut previous = Bitmap::from_pixel(8, 8, [1, 2, 3, 255]);
    let mut current = previous.clone();
    previous.put_pixel(0, 0, [50, 60, 70, 0]);
    current.put_pixel(0, 0, [7, 8, 9, 0]);
    current.put_pixel(6, 6, [9, 9, 9, 255]);

    let region = changed_region(&previous, &current).unwrap();
    assert_eq!(
      region,
      FrameRegion {
        x: 6,
        y: 6,
        width: 1,
        height: 1
      }
    );
  }
}
