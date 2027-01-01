//! An animated image kept as its encoded bytes plus frame timing: a GIF, APNG or animated WebP
//! decoded one frame at a time, at the size it is drawn.

use std::sync::{
  Arc, OnceLock,
  atomic::{AtomicU64, Ordering},
};

#[cfg(feature = "png")]
use super::image_decoder::{ApngFrames, apng_frame_infos, decode_apng_frame_alone, is_apng};
#[cfg(feature = "gif")]
use super::image_decoder::{
  GifFrames, decode_gif_frame_alone, gif_first_frame_size, gif_frame_infos, is_gif,
};
#[cfg(feature = "webp")]
use super::image_decoder::{
  WebpFrames, decode_webp_frame_alone, is_animated_webp, webp_frame_infos,
};
use super::{
  cache::{ARC_COUNTS, Cache, HeapSize},
  image::{ImageError, ImageLimits},
  image_buffer::ImageBuffer,
  image_decoder::{
    DecodeError, DecodeTarget, FrameInfo, Orientation, Replays, needs_previous_frame,
  },
};
use crate::{
  content_key::ContentKey,
  diagnostics::{WarningKind, Warnings},
  style::ImageScalingAlgorithm,
};

/// An animated image kept encoded, each frame decoding at draw size on demand.
#[derive(Debug, Clone)]
pub struct AnimatedSource {
  inner: Arc<AnimatedInner>,
}

/// Animation container an [`AnimatedSource`] decodes its frames from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AnimatedFormat {
  #[cfg(feature = "gif")]
  Gif,
  #[cfg(feature = "png")]
  Apng,
  #[cfg(feature = "webp")]
  WebP,
}

impl AnimatedFormat {
  /// The animation container these bytes carry, if they carry one.
  pub(crate) fn detect(bytes: &[u8]) -> Option<Self> {
    #[cfg(feature = "gif")]
    if is_gif(bytes) {
      return Some(Self::Gif);
    }

    #[cfg(feature = "png")]
    if is_apng(bytes) {
      return Some(Self::Apng);
    }

    #[cfg(feature = "webp")]
    if is_animated_webp(bytes) {
      return Some(Self::WebP);
    }

    None
  }

  fn validated_dimensions(
    self,
    bytes: &[u8],
    limits: ImageLimits,
  ) -> Result<Option<(u32, u32)>, DecodeError> {
    #[cfg(feature = "gif")]
    if matches!(self, Self::Gif) {
      return gif_first_frame_size(bytes, limits);
    }
    Ok(
      self
        .frame(bytes, 0, None, limits, &Replays::default())?
        .map(|frame| (frame.width(), frame.height())),
    )
  }

  /// Frame `index` resampled to `target`, going on from the frames `replays` drew before it, or
  /// `None` when the stream ends first.
  pub(crate) fn frame(
    self,
    bytes: &[u8],
    index: usize,
    target: Option<DecodeTarget>,
    limits: ImageLimits,
    replays: &Replays,
  ) -> Result<Option<ImageBuffer>, DecodeError> {
    match self {
      #[cfg(feature = "gif")]
      Self::Gif => replays.frame(GifFrames::new(bytes, limits)?, index, target),
      #[cfg(feature = "png")]
      Self::Apng => replays.frame(ApngFrames::new(bytes, limits)?, index, target),
      #[cfg(feature = "webp")]
      Self::WebP => replays.frame(WebpFrames::new(bytes, limits)?, index, target),
    }
  }

  /// Decodes one frame without replaying the frames before it. `None` when the
  /// container shows the frame depends on them.
  pub(crate) fn decode_frame_alone(
    self,
    bytes: &[u8],
    index: usize,
    target: DecodeTarget,
    limits: ImageLimits,
  ) -> Option<ImageBuffer> {
    #[cfg(not(any(feature = "gif", feature = "webp")))]
    let _ = limits;
    match self {
      #[cfg(feature = "gif")]
      Self::Gif => decode_gif_frame_alone(bytes, limits, index, Some(target)),
      #[cfg(feature = "png")]
      Self::Apng => decode_apng_frame_alone(bytes, index, Some(target)),
      #[cfg(feature = "webp")]
      Self::WebP => decode_webp_frame_alone(bytes, limits, index, Some(target)),
    }
  }

  /// Per-frame metadata in stream order, read without decoding pixels.
  fn frame_infos(self, bytes: &[u8], limits: ImageLimits) -> Result<Box<[FrameInfo]>, DecodeError> {
    match self {
      #[cfg(feature = "gif")]
      Self::Gif => gif_frame_infos(bytes, limits),
      #[cfg(feature = "png")]
      Self::Apng => apng_frame_infos(bytes, limits),
      #[cfg(feature = "webp")]
      Self::WebP => webp_frame_infos(bytes, limits),
    }
  }
}

#[derive(Debug)]
struct AnimatedInner {
  limits: ImageLimits,
  id: u64,
  format: AnimatedFormat,
  bytes: Box<[u8]>,
  /// The canvas as the file stores it, which frames decode and composite in.
  width: u32,
  height: u32,
  orientation: Orientation,
  /// The key a cache keeps the frames drawn from it under, none for a source no cache holds.
  key: Option<ContentKey>,
  timing: OnceLock<AnimationTiming>,
  replays: Replays,
}

/// Per-frame metadata for the whole animation, read once without pixels.
#[derive(Debug)]
struct AnimationTiming {
  /// Every frame in stream order, first frame included.
  frames: Box<[FrameInfo]>,
  /// Duration of the whole loop.
  total_ms: u64,
}

impl AnimationTiming {
  /// Stream index of the frame shown at the given playback time, looping over
  /// the total duration, and the playback time the next frame replaces it.
  fn frame_at(&self, time_ms: u64) -> (usize, u64) {
    if self.total_ms == 0 || self.frames.len() <= 1 {
      return (0, u64::MAX);
    }

    let target_time = time_ms % self.total_ms;
    let mut elapsed_ms = 0_u64;
    for (index, frame) in self.frames.iter().enumerate() {
      elapsed_ms += frame.duration_ms as u64;
      if target_time < elapsed_ms {
        return (index, time_ms.saturating_add(elapsed_ms - target_time));
      }
    }

    (self.frames.len() - 1, 0)
  }
}

impl AnimatedSource {
  /// The file it decodes its frames from.
  pub(crate) fn bytes(&self) -> &[u8] {
    &self.inner.bytes
  }

  pub(crate) fn from_bytes(
    format: AnimatedFormat,
    bytes: &[u8],
    limits: ImageLimits,
    key: Option<ContentKey>,
  ) -> Result<Self, ImageError> {
    let (width, height) = format
      .validated_dimensions(bytes, limits)
      .map_err(ImageError::decode)?
      .ok_or(ImageError::InvalidAnimation)?;

    static NEXT: AtomicU64 = AtomicU64::new(0);
    Ok(Self {
      inner: Arc::new(AnimatedInner {
        limits,
        id: NEXT.fetch_add(1, Ordering::Relaxed),
        format,
        bytes: bytes.into(),
        width,
        height,
        orientation: Orientation::read(bytes),
        key,
        timing: OnceLock::new(),
        replays: Replays::default(),
      }),
    })
  }

  /// The animation canvas dimensions in pixels, upright.
  pub fn dimensions(&self) -> (u32, u32) {
    self
      .inner
      .orientation
      .orient((self.inner.width, self.inner.height))
  }

  /// Per-frame timing, read once (pixel-free) and memoized. Falls back to a
  /// single-frame loop if the stream can't be re-read.
  fn timing(&self) -> &AnimationTiming {
    self.inner.timing.get_or_init(|| {
      let frames = self
        .inner
        .format
        .frame_infos(&self.inner.bytes, self.inner.limits)
        .ok()
        .filter(|frames| !frames.is_empty())
        .unwrap_or_else(|| Box::from([FrameInfo::still()]));
      let total_ms = frames.iter().map(|frame| frame.duration_ms as u64).sum();

      AnimationTiming { frames, total_ms }
    })
  }

  /// Whether the frame can be drawn without the frames before it.
  pub(crate) fn stands_alone(&self, index: usize) -> bool {
    index > 0
      && index < self.timing().frames.len()
      && !needs_previous_frame(
        &self.timing().frames,
        index,
        (self.inner.width, self.inner.height),
      )
  }

  /// Frame shown at the given playback time, looping over total duration.
  #[cfg(test)]
  pub(crate) fn frame_at_time(&self, time_ms: u64) -> Arc<ImageBuffer> {
    let (width, height) = self.dimensions();
    self
      .sample(
        time_ms,
        width,
        height,
        ImageScalingAlgorithm::Auto,
        None,
        &crate::diagnostics::Warnings::empty(),
      )
      .0
  }

  /// The frame at this playback time, decoded to cover the draw box, and the time of the next frame.
  pub fn sample(
    &self,
    time_ms: u64,
    width: u32,
    height: u32,
    algorithm: ImageScalingAlgorithm,
    cache: Option<&Cache>,
    warnings: &Warnings,
  ) -> (Arc<ImageBuffer>, u64) {
    let (index, until) = self.timing().frame_at(time_ms);
    let target = DecodeTarget::covering(self.dimensions(), (width, height), algorithm);
    let frame = |index| {
      target
        .cached(
          cache,
          self.inner.key,
          index,
          self.inner.orientation,
          |stored| {
            self
              .decode_frame(index, stored)
              .map_err(ImageError::decode)?
              .map(|image| image.kept_under(self.inner.key))
              .ok_or(ImageError::InvalidAnimation)
          },
        )
        // Outside the decode, which renders that waited for another's did not run.
        .inspect_err(|error| {
          if let ImageError::DecodeError(source) = error {
            warnings.push_once(("frame", self.inner.id, Some(index)), || {
              WarningKind::ImageDecodeFailed {
                src: None,
                frame: Some(index),
                error: source.to_string(),
              }
            });
          }
        })
    };
    let image = frame(index).or_else(|_| frame(0)).unwrap_or_else(|_| {
      warnings.push_once(("frame", self.inner.id, None::<usize>), || {
        WarningKind::ImageDecodeFailed {
          src: None,
          frame: None,
          error: String::new(),
        }
      });
      Arc::new(ImageBuffer::transparent_pixel())
    });

    (image, until)
  }

  /// Decodes frame `index` resampled to `target`, replaying the earlier frames it depends on.
  fn decode_frame(
    &self,
    index: usize,
    target: DecodeTarget,
  ) -> Result<Option<ImageBuffer>, DecodeError> {
    if self.stands_alone(index)
      && let Some(frame) =
        self
          .inner
          .format
          .decode_frame_alone(&self.inner.bytes, index, target, self.inner.limits)
    {
      return Ok(Some(frame));
    }

    // A decoder can stop at the last intact frame even when the timeline lists more.
    self.inner.format.frame(
      &self.inner.bytes,
      index,
      Some(target),
      self.inner.limits,
      &self.inner.replays,
    )
  }
}

impl HeapSize for AnimatedSource {
  /// Counts the canvases its replays can come to keep. A cache weighs the frames it keeps on their
  /// own.
  fn heap_bytes(&self) -> usize {
    let frames = &self.timing().frames;
    let canvases = if frames.len() > 1 {
      Replays::CANVASES
    } else {
      0
    };

    ARC_COUNTS
      + size_of::<AnimatedInner>()
      + self.inner.bytes.len()
      + size_of_val(&**frames)
      + canvases * self.inner.width as usize * self.inner.height as usize * 4
  }
}
