#[cfg(any(target_arch = "wasm32", test))]
use std::borrow::Cow;
use std::{borrow::Borrow, io::Write, mem, ops::Range};

use crate::{
  Result,
  error::{Error, WebPError},
  write::{AnimatedWebpOptions, Bitmap, FrameRegion},
};

#[cfg(not(target_arch = "wasm32"))]
mod libwebp;
#[cfg(target_arch = "wasm32")]
mod portable;

#[cfg(not(target_arch = "wasm32"))]
pub use libwebp::write_animated_webp;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use libwebp::{encode_animated_webp, write_webp_lossless, write_webp_lossy};
#[cfg(target_arch = "wasm32")]
pub use portable::write_animated_webp;
#[cfg(target_arch = "wasm32")]
pub(crate) use portable::{encode_animated_webp, write_webp_lossless, write_webp_lossy};

pub(super) const U24_MAX: u32 = 0xffffff;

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

  fn can_diff(
    previous: &Bitmap,
    current: &Bitmap,
    canvas: (u32, u32),
    options: &AnimatedWebpOptions,
  ) -> bool {
    !options.dispose && previous.dimensions() == canvas && current.dimensions() == canvas
  }

  #[cfg(any(target_arch = "wasm32", test))]
  fn preserve_unchanged(&mut self, previous: &Bitmap, source: &mut Cow<'_, Bitmap>) {
    let region = self.region;
    let width = previous.width() as usize;
    let above = || {
      previous
        .pixels()
        .chunks_exact(width)
        .skip(region.y as usize)
        .flat_map(|row| &row[region.x as usize..][..region.width as usize])
    };
    let mut unchanged = false;
    for (before, after) in above().zip(source.pixels()) {
      if pixels_visibly_equal(before, after) {
        unchanged = true;
      } else if after[3] != 255 {
        // Blending cannot replace a pixel with a more transparent one.
        return;
      }
    }
    if unchanged {
      for (before, after) in above().zip(source.to_mut().pixels_mut()) {
        if pixels_visibly_equal(before, after) {
          after[3] = 0;
        }
      }
      self.blend = true;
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
    if Self::can_diff(previous, current, (canvas_width, canvas_height), options) {
      let region = changed_region(previous, current)?;

      // No-blend so the rectangle replaces the canvas; blending would compose the
      // two alphas instead of matching the source frame.
      return Some(Self {
        region,
        blend: false,
      });
    }

    if previous.dimensions() == current.dimensions() && previous.as_raw() == current.as_raw() {
      return None;
    }

    Some(Self {
      region: FrameRegion::full(current.width(), current.height()),
      blend: options.blend,
    })
  }
}

/// A run of identical frames merged into one, with where it lands on the canvas.
pub(super) struct UniqueFrame<T> {
  pub image: T,
  pub placement: FramePlacement,
  pub duration_ms: u64,
}

impl<T: Borrow<Bitmap>> UniqueFrame<T> {
  pub(super) fn first(image: T, duration_ms: u32, options: &AnimatedWebpOptions) -> Self {
    Self {
      placement: FramePlacement::first(image.borrow(), options),
      duration_ms: u64::from(duration_ms),
      image,
    }
  }

  /// Lengthens this frame when `image` looks the same, or starts the next frame
  /// from `image` and returns this one finished.
  pub(super) fn push(
    &mut self,
    image: T,
    duration_ms: u32,
    canvas_width: u32,
    canvas_height: u32,
    options: &AnimatedWebpOptions,
  ) -> Option<Self> {
    let duration_ms = u64::from(duration_ms);
    let Some(placement) = FramePlacement::next(
      self.image.borrow(),
      image.borrow(),
      canvas_width,
      canvas_height,
      options,
    ) else {
      self.duration_ms = self.duration_ms.saturating_add(duration_ms);
      return None;
    };

    Some(mem::replace(
      self,
      Self {
        image,
        placement,
        duration_ms,
      },
    ))
  }
}

/// A frame's encoded WebP file, located down to the VP8 or VP8L chunk an ANMF
/// frame wraps.
pub(super) struct EncodedFrame<B> {
  encoded: B,
  payload_range: Range<usize>,
  placement: FramePlacement,
  duration_ms: u64,
}

struct FrameChunk<'a> {
  payload: &'a [u8],
  placement: FramePlacement,
  duration_ms: u32,
}

impl<B: AsRef<[u8]>> EncodedFrame<B> {
  /// `None` when `encoded` holds no VP8 or VP8L chunk.
  pub(super) fn new(encoded: B, placement: FramePlacement, duration_ms: u64) -> Option<Self> {
    let payload_range = picture_chunks(encoded.as_ref())?;

    Some(Self {
      encoded,
      payload_range,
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
          payload: &self.encoded.as_ref()[self.payload_range.clone()],
          placement: self.placement,
          duration_ms,
        }
      } else {
        // A transparent pixel holds the canvas without applying the source alpha again.
        // https://github.com/webmproject/libwebp/blob/5beb026c077b220c619f3942036370460e9a7fd6/src/mux/anim_encode.c#L1143-L1190
        FrameChunk {
          payload: b"VP8L\x08\0\0\0\x2f\0\0\0\x10\x88\x88\x08",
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

/// The complete image chunks, including ALPH and RIFF padding, for an ANMF payload.
fn picture_chunks(buf: &[u8]) -> Option<Range<usize>> {
  let mut offset = 12;
  let mut alpha = None;
  while let Some(header) = buf.get(offset..)?.first_chunk::<8>() {
    let len = u32::from_le_bytes(header[4..].try_into().ok()?) as usize;
    let end = (offset + 8).checked_add(len)?.checked_add(len & 1)?;
    if end > buf.len() {
      return None;
    }
    match &header[..4] {
      b"ALPH" => alpha = Some(offset),
      b"VP8 " => return Some(alpha.unwrap_or(offset)..end),
      b"VP8L" => return Some(offset..end),
      _ => alpha = None,
    }
    offset = end;
  }
  None
}

const VP8X_CHUNK_BYTES: usize = 18;
const ANIM_CHUNK_BYTES: usize = 14;

fn anmf_chunk_bytes(vp8_len: usize) -> Result<usize> {
  8usize
    .checked_add(16)
    .and_then(|v| v.checked_add(vp8_len))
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
    destination.write_all(frame.payload)?;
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
  fn picture_includes_chunk_header() {
    let encoded = [
      b'R', b'I', b'F', b'F', 16, 0, 0, 0, b'W', b'E', b'B', b'P', b'V', b'P', b'8', b' ', 4, 0, 0,
      0, 1, 2, 3, 4,
    ];

    assert_eq!(picture_chunks(&encoded), Some(12..24));
  }

  #[test]
  fn lossy_animation_preserves_static_pixels_inside_the_crop() {
    let previous = Bitmap::from_pixel(8, 8, [40, 60, 80, 255]);
    let mut source: Cow<'_, Bitmap> = Cow::Owned(Bitmap::from_pixel(3, 1, [40, 60, 80, 255]));
    let mut placement = FramePlacement {
      region: FrameRegion {
        x: 2,
        y: 4,
        width: 3,
        height: 1,
      },
      blend: false,
    };
    source.to_mut().put_pixel(0, 0, [255, 0, 0, 255]);
    source.to_mut().put_pixel(2, 0, [0, 0, 255, 128]);
    placement.preserve_unchanged(&previous, &mut source);
    assert!(!placement.blend);
    assert_eq!(source.get_pixel(1, 0)[3], 255);
    source.to_mut().put_pixel(2, 0, [0, 0, 255, 255]);
    placement.preserve_unchanged(&previous, &mut source);
    assert!(placement.blend);
    assert_eq!(
      source.pixels(),
      &[[255, 0, 0, 255], [40, 60, 80, 0], [0, 0, 255, 255]]
    );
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
