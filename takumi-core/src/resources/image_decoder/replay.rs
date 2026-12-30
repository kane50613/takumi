//! Draws the frames of an animation one onto another, going on from where an earlier replay stopped.

use std::{
  mem::replace,
  sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use super::{Canvas, DecodeResult, DecodeTarget, fit_to_target, rgba_buffer};
use crate::resources::image_buffer::ImageBuffer;

/// The frames of an animated file, read in order.
pub(crate) trait FrameStream {
  fn size(&self) -> (u32, u32);

  /// Passes over the next frame, which an earlier replay read.
  fn skip(&mut self);

  /// Draws the next frame, or when it is not `shown` at least what it leaves for the frames after
  /// it. `false` after the last intact frame.
  fn draw(&mut self, canvas: &mut Canvas, shown: bool) -> DecodeResult<bool>;

  /// The picture `pixels` of a canvas show.
  fn picture(&self, pixels: Vec<u8>) -> DecodeResult<ImageBuffer> {
    rgba_buffer(pixels, self.size())
  }
}

/// Where a replay stopped: the canvas after `drawn` frames.
#[derive(Clone, Debug, Default)]
struct Stop {
  canvas: Canvas,
  drawn: usize,
  /// Whether the canvas still shows the last of them, not only what it left.
  is_shown: bool,
}

impl Stop {
  /// Whether a replay to frame `index` can go on from here.
  fn leads_to(&self, index: usize) -> bool {
    self.drawn <= index || (self.is_shown && self.drawn == index + 1)
  }
}

#[derive(Debug, Default)]
struct Stops {
  last: Option<Arc<Stop>>,
  /// Stops a batch of threads apart, the older first. Threads that draw a batch of frames at once
  /// finish in any order, and `last` can lie past a frame that is still to be drawn.
  #[cfg(feature = "rayon")]
  batches: [Option<Arc<Stop>>; 2],
}

impl Stops {
  fn iter(&self) -> impl Iterator<Item = &Arc<Stop>> {
    #[cfg(feature = "rayon")]
    let batches = self.batches.iter().flatten();
    #[cfg(not(feature = "rayon"))]
    let batches = [].iter();

    self.last.iter().chain(batches)
  }
}

/// The canvases replays of one animation left, for later ones to go on from. Several threads can
/// replay at once: none holds the lock while it decodes or copies pixels.
#[derive(Debug, Default)]
pub(crate) struct Replays(Mutex<Stops>);

impl Replays {
  /// The most canvases it keeps.
  pub(crate) const CANVASES: usize = if cfg!(feature = "rayon") { 3 } else { 1 };

  /// Frame `index` of `stream` resampled to `target`, or `None` when the stream ends first.
  pub(crate) fn frame(
    &self,
    mut stream: impl FrameStream,
    index: usize,
    target: Option<DecodeTarget>,
  ) -> DecodeResult<Option<ImageBuffer>> {
    let kept = self
      .stops()
      .iter()
      .filter(|stop| stop.leads_to(index))
      .max_by_key(|stop| stop.drawn)
      .cloned();
    let mut stop = kept.map(Arc::unwrap_or_clone).unwrap_or_default();

    for _ in 0..stop.drawn {
      stream.skip();
    }
    while stop.drawn <= index {
      #[cfg(feature = "rayon")]
      self.keep_batch(&stop, index);
      let is_shown = stop.drawn == index;

      if !stream.draw(&mut stop.canvas, is_shown)? {
        self.keep(stop);
        return Ok(None);
      }
      stop.is_shown = is_shown;
      stop.drawn += 1;
    }

    // The first frame starts no replay, so showing it leaves the stops of the others alone.
    let pixels = if index == 0 {
      stop.canvas.pixels
    } else {
      let pixels = stop.canvas.pixels.clone();

      self.keep(stop);
      pixels
    };

    fit_to_target(stream.picture(pixels.into_flattened())?, target).map(Some)
  }

  fn stops(&self) -> MutexGuard<'_, Stops> {
    self.0.lock().unwrap_or_else(PoisonError::into_inner)
  }

  fn keep(&self, mut stop: Stop) {
    if stop.canvas.undo() {
      stop.drawn -= 1;
      stop.is_shown = false;
    }

    let stop = Some(Arc::new(stop));
    let replaced = replace(&mut self.stops().last, stop);

    drop(replaced);
  }

  /// Keeps a stop on the way to frame `index` when it lies between two batches, and no other frame
  /// of the batch of `index` can come before both of those kept.
  #[cfg(feature = "rayon")]
  fn keep_batch(&self, stop: &Stop, index: usize) {
    // Outside of a pool this would start the global one.
    let batch = rayon::current_thread_index().map_or(1, |_| rayon::current_num_threads());

    if batch == 1
      || stop.drawn == 0
      || !stop.drawn.is_multiple_of(batch)
      || stop.drawn + 2 * batch <= index
      || self.has_batch(stop.drawn)
    {
      return;
    }

    let stop = Arc::new(stop.clone());
    let mut stops = self.stops();

    if !stops
      .batches
      .iter()
      .flatten()
      .any(|kept| kept.drawn == stop.drawn)
    {
      stops.batches.rotate_left(1);
      stops.batches[1] = Some(stop);
    }
  }

  #[cfg(feature = "rayon")]
  fn has_batch(&self, drawn: usize) -> bool {
    let stops = self.stops();

    stops
      .batches
      .iter()
      .flatten()
      .any(|kept| kept.drawn == drawn)
  }
}

#[cfg(all(test, feature = "gif"))]
mod tests {
  use std::sync::atomic::{AtomicUsize, Ordering};

  use super::*;
  use crate::resources::image_decoder::{Dispose, FrameInfo};

  const SIZE: (u32, u32) = (3, 1);

  /// Frames that write their number, disposed of in turn in every way, and how often one was read.
  struct Numbered<'a> {
    next: usize,
    end: usize,
    reads: &'a AtomicUsize,
  }

  impl FrameStream for Numbered<'_> {
    fn size(&self) -> (u32, u32) {
      SIZE
    }

    fn skip(&mut self) {
      self.next += 1;
    }

    fn draw(&mut self, canvas: &mut Canvas, shown: bool) -> DecodeResult<bool> {
      self.reads.fetch_add(1, Ordering::Relaxed);
      if self.next == self.end {
        return Ok(false);
      }

      let at = self.next % 3;
      let frame = FrameInfo {
        rect: (at as u32, 0, 1, 1),
        duration_ms: 1,
        blends: false,
        dispose: [
          Dispose::Keep,
          Dispose::Background,
          Dispose::Previous,
          Dispose::Keep,
        ][self.next % 4],
      };
      let color = [self.next as u8, (self.next >> 8) as u8, 0, 255];

      canvas.draw_frame(SIZE, &frame, shown, |pixels| pixels[at] = color);
      self.next += 1;
      Ok(true)
    }
  }

  fn show(replays: &Replays, index: usize, end: usize, reads: &AtomicUsize) -> Option<Vec<u8>> {
    let stream = Numbered {
      next: 0,
      end,
      reads,
    };

    replays
      .frame(stream, index, None)
      .unwrap()
      .map(|frame| frame.data().to_vec())
  }

  /// The frame a replay from the first on shows.
  fn alone(index: usize) -> Option<Vec<u8>> {
    show(
      &Replays::default(),
      index,
      usize::MAX,
      &AtomicUsize::default(),
    )
  }

  #[test]
  fn frames_in_order_are_read_once_and_again_after_a_restore() {
    let (replays, reads) = (Replays::default(), AtomicUsize::default());

    for index in 0..400 {
      for _ in 0..2 {
        assert_eq!(show(&replays, index, 400, &reads), alone(index), "{index}");
      }
    }
    // Showing a frame that is taken back afterwards leaves it to be read again.
    assert!(reads.into_inner() <= 2 * 400);
  }

  #[test]
  fn an_earlier_frame_starts_over() {
    let (replays, reads) = (Replays::default(), AtomicUsize::default());

    for index in (0..60).rev().chain([59, 3, 58, 4]) {
      assert_eq!(show(&replays, index, 60, &reads), alone(index), "{index}");
    }
  }

  #[test]
  fn frames_after_a_broken_one_do_not_replay_the_ones_before() {
    let (replays, reads) = (Replays::default(), AtomicUsize::default());

    assert_eq!(show(&replays, 200, 100, &reads), None);
    assert_eq!(reads.load(Ordering::Relaxed), 101);
    for index in 201..300 {
      assert_eq!(show(&replays, index, 100, &reads), None);
      assert!(show(&replays, 0, 100, &reads).is_some());
    }
    assert_eq!(reads.into_inner(), 101 + 2 * 99);
  }

  /// The threads of a pool draw batches of neighbouring frames, in any order within a batch.
  #[cfg(feature = "rayon")]
  #[test]
  fn a_batch_of_threads_goes_on_from_the_batches_before() {
    use rayon::prelude::*;

    const THREADS: usize = 8;
    let pool = rayon::ThreadPoolBuilder::new()
      .num_threads(THREADS)
      .build()
      .unwrap();
    let (replays, reads) = (Replays::default(), AtomicUsize::default());

    pool.install(|| {
      for start in (0..4000).step_by(THREADS) {
        (start..start + THREADS).into_par_iter().for_each(|index| {
          assert_eq!(show(&replays, index, 4000, &reads), alone(index), "{index}");
        });
      }
    });
    // At worst a frame goes on from the older of the two stops, two batches back.
    assert!(reads.into_inner() <= 4000 * 3 * THREADS);
  }
}
