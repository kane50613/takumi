//! Animation frames: per-frame metadata, what the canvas keeps between frames, and the size a
//! decoded frame resamples down to.

/// What a container says about one frame, read without decoding pixels.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FrameInfo {
  /// Frame rectangle within the canvas, as `(x, y, width, height)`.
  pub(crate) rect: (u32, u32, u32, u32),
  pub(crate) duration_ms: u32,
  /// Composites onto what is under it rather than replacing it.
  pub(crate) blends: bool,
  pub(crate) dispose: Dispose,
}

/// What the canvas holds once a frame has been shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Dispose {
  /// Leave the frame in place.
  Keep,
  /// Clear the frame rectangle.
  Background,
  /// Restore what was there before the frame.
  Previous,
}

impl FrameInfo {
  /// A single frame standing in for a stream whose metadata could not be read.
  pub(crate) fn still() -> Self {
    Self {
      rect: (0, 0, u32::MAX, u32::MAX),
      duration_ms: 1,
      blends: false,
      dispose: Dispose::Keep,
    }
  }

  fn covers(&self, canvas: (u32, u32)) -> bool {
    covers_canvas(self.rect, canvas)
  }
}

/// Whether frame `index` needs an earlier frame, as Blink's `FindRequiredPreviousFrame` decides.
pub(crate) fn needs_previous_frame(
  frames: &[FrameInfo],
  mut index: usize,
  canvas: (u32, u32),
) -> bool {
  loop {
    let Some(frame) = frames.get(index) else {
      return false;
    };
    if index == 0 || (!frame.blends && frame.covers(canvas)) {
      return false;
    }

    // A frame restoring what came before it leaves the canvas as it found it, so
    // it is not the starting state for anything after it.
    let Some((previous, prior)) = frames
      .split_at(index)
      .0
      .iter()
      .enumerate()
      .rfind(|(_, frame)| frame.dispose != Dispose::Previous)
    else {
      return false;
    };

    if prior.dispose == Dispose::Keep {
      return true;
    }
    if prior.covers(canvas) {
      return false;
    }
    index = previous;
  }
}

/// Whether a frame rectangle spans the entire canvas.
pub(crate) fn covers_canvas(rect: (u32, u32, u32, u32), canvas: (u32, u32)) -> bool {
  let (x, y, width, height) = rect;
  x == 0 && y == 0 && width == canvas.0 && height == canvas.1
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn a_long_run_of_cleared_frames_is_walked_without_recursion() {
    let cleared = FrameInfo {
      rect: (0, 0, 1, 1),
      duration_ms: 1,
      blends: true,
      dispose: Dispose::Background,
    };
    let mut frames = vec![cleared; 1_000_000];

    assert!(!needs_previous_frame(&frames, frames.len() - 1, (4, 4)));

    frames[0].dispose = Dispose::Keep;
    assert!(needs_previous_frame(&frames, frames.len() - 1, (4, 4)));
  }
}
