//! CSS animation timeline inspection, time parsing, and parallel deduplicating frame streaming.

use std::{
  collections::VecDeque,
  error::Error,
  num::NonZeroUsize,
  sync::{
    Arc, Condvar, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc,
  },
  thread,
};

use takumi::{
  prelude::{
    AnimationDirection, AnimationIterationCount, AnimationPlayState, AnimationTime, Bitmap, Fonts,
    FromCssStr, ImageSource, ImageSourceInput, Node, NodeKind, RENDER_STACK_SIZE, Viewport,
  },
  unstable::raster::render,
};
use takumi_core::budget::MAX_FRAMES;

use crate::{document::Document, input::UsageError, logger, product::Images};

/// Summary of running CSS animations discovered on a document's styled box tree.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct TimelineSummary {
  /// Whether any element has a running CSS animation with positive duration.
  pub(crate) has_running_animation: bool,
  /// Latest end time (`delay + duration * iterations`) among finite running animations.
  pub(crate) max_finite_end_ms: Option<u64>,
  /// Longest single full cycle among infinite running animations (`2 * duration` for alternating).
  pub(crate) max_infinite_period_ms: Option<u64>,
  /// Full cycle periods (in milliseconds) of zero-delay infinite running animations.
  pub(crate) infinite_cycles_ms: Vec<u64>,
  /// Conservative `[start_ms, end_ms)` intervals where a running CSS animation can change state.
  /// Infinite animations use `u64::MAX` as `end_ms`.
  pub(crate) active_intervals: Vec<(u64, u64)>,
}

/// Largest millisecond timestamp represented exactly in `f32` (`2^24` ms ≈ 4.6 hours).
const MAX_EXACT_F32_MS: u64 = 1 << 24;

fn gcd(mut a: u64, mut b: u64) -> u64 {
  while b != 0 {
    let r = a % b;
    a = b;
    b = r;
  }
  a
}

fn lcm_bounded(a: u64, b: u64, max: u64) -> Option<u64> {
  if a == 0 || b == 0 {
    return None;
  }
  let g = gcd(a, b);
  (a / g).checked_mul(b).filter(|&v| v <= max)
}

impl TimelineSummary {
  /// Automatic clip length when `--duration` and `--to` are omitted.
  ///
  /// Finite animations govern the clip's end so an accompanying decorative loop does not cut off
  /// or stretch a reveal. Endless-only documents run for one full period of the longest loop.
  pub(crate) fn auto_duration_ms(&self) -> Option<u64> {
    self.max_finite_end_ms.or(self.max_infinite_period_ms)
  }

  /// Default timestamp for still pictures and PDFs when `--at` is omitted.
  ///
  /// Lands at or after the end of every finite animation so fade-in elements are visible as a
  /// visitor sees them, while aligning endless loops back to the start of their period (`0ms` when
  /// no finite animations exist).
  pub(crate) fn settled_time_ms(&self) -> u64 {
    let Some(finite_end) = self.max_finite_end_ms else {
      return 0;
    };
    if self.infinite_cycles_ms.is_empty() {
      return finite_end;
    }

    let mut cycle_lcm: Option<u64> = Some(1);
    for &cycle in &self.infinite_cycles_ms {
      if let Some(current) = cycle_lcm {
        cycle_lcm = lcm_bounded(current, cycle, MAX_EXACT_F32_MS);
      }
    }

    match cycle_lcm {
      Some(lcm) if lcm > 1 => finite_end
        .div_ceil(lcm)
        .checked_mul(lcm)
        .filter(|&t| t <= MAX_EXACT_F32_MS)
        .unwrap_or(finite_end),
      _ => finite_end,
    }
  }

  /// True when every running CSS animation evaluates to the exact same state at `prev_ms` and
  /// `next_ms` (`prev_ms <= next_ms`).
  pub(crate) fn is_same_frame(&self, prev_ms: u64, next_ms: u64) -> bool {
    if next_ms < prev_ms {
      return false;
    }
    self
      .active_intervals
      .iter()
      .all(|&(start_ms, end_ms)| next_ms < start_ms || prev_ms >= end_ms)
  }
}

/// A resolved `[start_ms, start_ms + duration_ms]` window sampled at `fps`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TimelineWindow {
  pub(crate) start_ms: u64,
  pub(crate) duration_ms: u64,
  pub(crate) fps: u32,
  pub(crate) frame_count: u32,
}

impl TimelineWindow {
  /// Resolves `--from`, `--to`, `--duration`, and `--fps` against the document's CSS animations.
  pub(crate) fn resolve(
    from_ms: u64,
    to_ms: Option<u64>,
    duration_ms: Option<u64>,
    fps: u32,
    summary: &TimelineSummary,
  ) -> Result<Self, Box<dyn Error>> {
    let length_ms = match (duration_ms, to_ms) {
      (Some(_), Some(_)) => {
        return Err(UsageError("use either `--duration` or `--to`, not both.".into()).into());
      }
      (Some(duration), None) => duration,
      (None, Some(end)) => {
        if end <= from_ms {
          return Err(
            UsageError(format!(
              "`--to` ({}) must be later than `--from` ({}).",
              format_duration(end),
              format_duration(from_ms)
            ))
            .into(),
          );
        }
        end - from_ms
      }
      (None, None) => {
        let Some(auto_end) = summary.auto_duration_ms() else {
          return Err(
            UsageError(
              "no running CSS animation was found in the document. Pass `--duration`, such as `--duration 3s`, or write a still image."
                .into(),
            )
            .into(),
          );
        };
        if auto_end <= from_ms {
          return Err(
            UsageError(format!(
              "`--from` ({}) is at or past the end of the animation ({}).",
              format_duration(from_ms),
              format_duration(auto_end)
            ))
            .into(),
          );
        }
        auto_end - from_ms
      }
    };

    if length_ms == 0 {
      return Err(UsageError("the animation duration must be longer than 0ms.".into()).into());
    }

    let clamped_fps = fps.clamp(1, 1000);
    let count = length_ms
      .saturating_mul(u64::from(clamped_fps))
      .div_ceil(1000);
    if count == 0 {
      return Err(UsageError("the animation has no frames to render.".into()).into());
    }
    if count > MAX_FRAMES {
      return Err(
        UsageError(format!(
          "the animation has {count} frames, over the limit of {MAX_FRAMES}. Lower `--fps` or shorten `--duration`."
        ))
        .into(),
      );
    }

    Ok(Self {
      start_ms: from_ms,
      duration_ms: length_ms,
      fps: clamped_fps,
      frame_count: count as u32,
    })
  }

  /// Timeline timestamp in milliseconds for frame `index`.
  pub(crate) fn frame_time_ms(self, index: u32) -> u64 {
    self
      .start_ms
      .saturating_add(u64::from(index) * 1000 / u64::from(self.fps))
  }

  /// Display duration in milliseconds for frame `index`; durations across `0..frame_count` sum to
  /// `duration_ms`.
  pub(crate) fn frame_duration_ms(self, index: u32) -> u32 {
    let start = u64::from(index) * 1000 / u64::from(self.fps);
    let end = (u64::from(index + 1) * 1000 / u64::from(self.fps)).min(self.duration_ms);
    end.saturating_sub(start) as u32
  }
}

/// Parses a non-negative CSS `<time>` value such as `1.5s` or `500ms` into milliseconds.
pub(crate) fn parse_time(value: &str) -> Result<u64, String> {
  let trimmed = value.trim();
  let parsed = AnimationTime::from_css_str(trimmed).map_err(|_| {
    format!("`{value}` is not a time. Use a CSS time with a unit, such as `1.5s` or `500ms`.")
  })?;

  let ms = match parsed {
    AnimationTime::Milliseconds(ms) => f64::from(ms),
    AnimationTime::Seconds(seconds) => f64::from(seconds) * 1000.0,
    AnimationTime::Math(_) => {
      return Err(format!(
        "`{value}` uses a math expression; pass a plain time such as `1.5s` or `500ms`."
      ));
    }
  };

  if !ms.is_finite() || ms < 0.0 {
    return Err(format!(
      "`{value}` must be 0 or longer, such as `0s`, `500ms`, or `1.5s`."
    ));
  }
  if ms > f64::from(u32::MAX) {
    return Err(format!("`{value}` is too long."));
  }

  Ok(ms.round() as u64)
}

/// Parses a strictly positive CSS `<time>` value into milliseconds.
pub(crate) fn parse_positive_time(value: &str) -> Result<u64, String> {
  let ms = parse_time(value)?;
  if ms == 0 {
    return Err(format!("`{value}` must be longer than 0ms."));
  }
  Ok(ms)
}

/// Formats milliseconds as a compact human-readable duration (`0s`, `250ms`, `1.5s`, `10s`).
pub(crate) fn format_duration(ms: u64) -> String {
  if ms == 0 {
    return "0s".to_owned();
  }
  if ms < 1000 {
    return format!("{ms}ms");
  }
  if ms.is_multiple_of(1000) {
    return format!("{}s", ms / 1000);
  }
  let raw = format!("{:.2}", ms as f64 / 1000.0);
  let trimmed = raw.trim_end_matches('0').trim_end_matches('.');
  format!("{trimmed}s")
}

/// Formats milliseconds with fixed two-decimal seconds for contact sheet labels (`0.00s`, `1.50s`).
pub(crate) fn format_timestamp(ms: u64) -> String {
  format!("{:.2}s", ms as f64 / 1000.0)
}

/// Resolves the document's styled tree once and summarizes every running CSS animation.
pub(crate) fn inspect_timeline(
  document: &Document,
  viewport: Viewport,
  fonts: &Fonts,
  images: &Images,
) -> TimelineSummary {
  let options = document.render_options(viewport, fonts, images.clone());
  let boxes = options.into_render_tree();
  let mut summary = TimelineSummary::default();

  let canvas_iter = boxes.root().canvas_background().into_iter();
  for box_ref in canvas_iter.chain(boxes.root().descendants()) {
    let animation = &box_ref.context.style.misc1_data;
    for (index, name) in animation.animation_name.iter().enumerate() {
      if name.is_none() {
        continue;
      }
      if repeated(&animation.animation_play_state, index) == AnimationPlayState::Paused {
        continue;
      }
      let duration_ms = animation_time_ms(&repeated(&animation.animation_duration, index));
      let delay_ms = animation_time_ms(&repeated(&animation.animation_delay, index));
      if !duration_ms.is_finite() || !delay_ms.is_finite() || duration_ms < 0.0 {
        continue;
      }

      let start_ms = delay_ms.max(0.0).floor().min(f64::from(u32::MAX)) as u64;

      if duration_ms == 0.0 {
        // A zero-duration animation with a positive delay snaps at `delay_ms`.
        if delay_ms > 0.0 {
          let snap_end = delay_ms.ceil().min(f64::from(u32::MAX)) as u64;
          summary.active_intervals.push((start_ms, snap_end));
        }
        continue;
      }

      summary.has_running_animation = true;

      match repeated(&animation.animation_iteration_count, index) {
        AnimationIterationCount::Number(count) if count.is_finite() && count > 0.0 => {
          let end = delay_ms + duration_ms * f64::from(count);
          if end > 0.0 {
            let end_ms = end.ceil().min(f64::from(u32::MAX)) as u64;
            summary.max_finite_end_ms = Some(
              summary
                .max_finite_end_ms
                .map_or(end_ms, |cur| cur.max(end_ms)),
            );
            summary.active_intervals.push((start_ms, end_ms));
          }
        }
        AnimationIterationCount::Infinite => {
          let multiplier = match repeated(&animation.animation_direction, index) {
            AnimationDirection::Alternate | AnimationDirection::AlternateReverse => 2.0,
            _ => 1.0,
          };
          let cycle_ms = (duration_ms * multiplier).round().min(f64::from(u32::MAX)) as u64;
          if delay_ms.abs() <= f64::EPSILON && cycle_ms > 0 {
            summary.infinite_cycles_ms.push(cycle_ms);
          }
          let period = delay_ms.max(0.0) + duration_ms * multiplier;
          let period_ms = period.ceil().min(f64::from(u32::MAX)) as u64;
          summary.max_infinite_period_ms = Some(
            summary
              .max_infinite_period_ms
              .map_or(period_ms, |cur| cur.max(period_ms)),
          );
          summary.active_intervals.push((start_ms, u64::MAX));
        }
        _ => {}
      }
    }
  }

  summary
}

fn animation_time_ms(time: &AnimationTime) -> f64 {
  match time {
    AnimationTime::Milliseconds(ms) => f64::from(*ms),
    AnimationTime::Seconds(seconds) => f64::from(*seconds) * 1000.0,
    AnimationTime::Math(_) => 0.0,
  }
}

fn repeated<T: Clone + Default>(values: &[T], index: usize) -> T {
  if values.is_empty() {
    T::default()
  } else {
    values[index % values.len()].clone()
  }
}

/// Whether the document holds animated bitmap images or SVGs whose appearance can change with
/// `time_ms` during paint independently of HTML CSS animations.
pub(crate) fn has_dynamic_media(node: &Node, images: &Images) -> bool {
  if images
    .values()
    .any(|source| matches!(source, ImageSource::Animated(_) | ImageSource::Svg(_)))
  {
    return true;
  }

  node_has_dynamic_media(node)
}

fn node_has_dynamic_media(node: &Node) -> bool {
  match &node.kind {
    NodeKind::Container { children } => children.iter().any(node_has_dynamic_media),
    NodeKind::Image(image) => match &image.src {
      ImageSourceInput::Loaded(ImageSource::Animated(_) | ImageSource::Svg(_)) => true,
      ImageSourceInput::Url(url) => url.starts_with("data:"),
      _ => false,
    },
    _ => false,
  }
}

/// Number of worker threads to use for frame rendering, respecting `RAYON_NUM_THREADS` and CPU
/// affinity (`available_parallelism`).
pub(crate) fn worker_count(frame_count: usize) -> usize {
  let configured = std::env::var("RAYON_NUM_THREADS")
    .ok()
    .and_then(|value| value.parse::<usize>().ok())
    .filter(|&count| count > 0);
  let threads = configured.unwrap_or_else(|| {
    thread::available_parallelism()
      .map(NonZeroUsize::get)
      .unwrap_or(1)
  });

  threads.clamp(1, frame_count.max(1))
}

/// Returns the default settled timestamp for still images and PDFs.
pub(crate) fn settled_time_ms(
  document: &Document,
  viewport: Viewport,
  fonts: &Fonts,
  images: &Images,
) -> u64 {
  inspect_timeline(document, viewport, fonts, images).settled_time_ms()
}

/// Shared state for rendering frames of an animated document across one resolved timeline window.
pub(crate) struct AnimationJob<'a> {
  pub(crate) document: &'a Document,
  pub(crate) viewport: Viewport,
  pub(crate) fonts: &'a Fonts,
  pub(crate) images: &'a Images,
  pub(crate) window: TimelineWindow,
  pub(crate) summary: TimelineSummary,
}

/// Statistics returned after streaming an animation's frames.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct StreamStats {
  pub(crate) drawn_frames: u32,
}

type FrameOutcome<T> = Result<Arc<T>, String>;
type FrameSlot<T> = Arc<(Mutex<Option<FrameOutcome<T>>>, Condvar)>;

struct RenderTask<T> {
  time_ms: u64,
  slot: FrameSlot<T>,
}

enum OrderedFrame<T> {
  Rendered {
    index: u32,
    duration_ms: u32,
    slot: FrameSlot<T>,
  },
  Reuse {
    index: u32,
    duration_ms: u32,
  },
}

struct WorkQueue<T> {
  jobs: Mutex<(VecDeque<RenderTask<T>>, bool)>,
  ready: Condvar,
}

impl<T> WorkQueue<T> {
  fn new() -> Self {
    Self {
      jobs: Mutex::new((VecDeque::new(), false)),
      ready: Condvar::new(),
    }
  }

  fn push(&self, task: RenderTask<T>) {
    let rejected = {
      let Ok(mut guard) = self.jobs.lock() else {
        finish_slot(&task.slot, Err("render worker state poisoned".to_owned()));
        return;
      };
      if guard.1 {
        Some(task)
      } else {
        guard.0.push_back(task);
        self.ready.notify_one();
        None
      }
    };
    if let Some(task) = rejected {
      finish_slot(&task.slot, Err("render cancelled".to_owned()));
    }
  }

  /// Marks the queue as having no more tasks to push; workers drain what is already queued.
  fn finish(&self) {
    if let Ok(mut guard) = self.jobs.lock() {
      guard.1 = true;
      self.ready.notify_all();
    }
  }

  /// Closes the queue immediately and fails any unpopped tasks so no waiting slot can hang.
  fn cancel(&self) {
    let remaining = {
      let Ok(mut guard) = self.jobs.lock() else {
        return;
      };
      guard.1 = true;
      self.ready.notify_all();
      std::mem::take(&mut guard.0)
    };
    for task in remaining {
      finish_slot(&task.slot, Err("render cancelled".to_owned()));
    }
  }

  fn pop(&self, cancelled: &AtomicBool) -> Option<RenderTask<T>> {
    let mut guard = self.jobs.lock().ok()?;
    loop {
      if cancelled.load(Ordering::Relaxed) {
        return None;
      }
      if let Some(task) = guard.0.pop_front() {
        return Some(task);
      }
      if guard.1 {
        return None;
      }
      guard = self.ready.wait(guard).ok()?;
    }
  }
}

fn finish_slot<T>(slot: &FrameSlot<T>, outcome: FrameOutcome<T>) {
  if let Ok(mut guard) = slot.0.lock() {
    *guard = Some(outcome);
    slot.1.notify_one();
  }
}

struct SlotGuard<T> {
  slot: Option<FrameSlot<T>>,
}

impl<T> SlotGuard<T> {
  fn new(slot: FrameSlot<T>) -> Self {
    Self { slot: Some(slot) }
  }

  fn finish(mut self, outcome: FrameOutcome<T>) {
    if let Some(slot) = self.slot.take() {
      finish_slot(&slot, outcome);
    }
  }
}

impl<T> Drop for SlotGuard<T> {
  fn drop(&mut self) {
    if let Some(slot) = self.slot.take() {
      finish_slot(&slot, Err("render worker stopped unexpectedly".to_owned()));
    }
  }
}

struct QueueCloseGuard<'a, T> {
  queue: &'a WorkQueue<T>,
  cancelled: &'a AtomicBool,
}

impl<T> Drop for QueueCloseGuard<'_, T> {
  fn drop(&mut self) {
    self.cancelled.store(true, Ordering::Relaxed);
    self.queue.cancel();
  }
}

fn wait_slot<T>(slot: &FrameSlot<T>) -> FrameOutcome<T> {
  let mut guard = slot
    .0
    .lock()
    .map_err(|_| "render worker state poisoned".to_owned())?;
  while guard.is_none() {
    guard = slot
      .1
      .wait(guard)
      .map_err(|_| "render worker state poisoned".to_owned())?;
  }
  guard
    .take()
    .unwrap_or_else(|| Err("render worker exited without a frame".to_owned()))
}

impl AnimationJob<'_> {
  /// Renders one frame at `time_ms` and reports any render warnings.
  pub(crate) fn render_frame(&self, time_ms: u64) -> Result<Bitmap, Box<dyn Error>> {
    let mut options = self
      .document
      .render_options(self.viewport, self.fonts, self.images.clone());
    options.time_ms = time_ms;
    Ok(logger::report(options, render)?)
  }

  /// Renders `times_ms` in parallel, converting each frame on its worker thread before storing
  /// the result so full-resolution bitmaps do not accumulate in memory.
  pub(crate) fn render_at_times_with<T: Send + 'static>(
    &self,
    times_ms: &[u64],
    convert: impl Fn(Bitmap) -> T + Sync,
  ) -> Result<Vec<T>, Box<dyn Error>> {
    if times_ms.is_empty() {
      return Ok(Vec::new());
    }

    let workers = worker_count(times_ms.len());
    if workers == 1 || times_ms.len() == 1 {
      return times_ms
        .iter()
        .map(|&t| self.render_frame(t).map(&convert))
        .collect();
    }

    let next = Mutex::new(0usize);
    let results: Mutex<Vec<Option<T>>> = Mutex::new((0..times_ms.len()).map(|_| None).collect());
    let first_error: Mutex<Option<String>> = Mutex::new(None);
    let cancelled = AtomicBool::new(false);

    thread::scope(|scope| {
      let mut handles = Vec::with_capacity(workers);
      let convert_ref = &convert;
      for _ in 0..workers {
        let next = &next;
        let results = &results;
        let first_error = &first_error;
        let cancelled = &cancelled;

        let handle = thread::Builder::new()
          .stack_size(RENDER_STACK_SIZE)
          .spawn_scoped(scope, move || {
            loop {
              if cancelled.load(Ordering::Relaxed) {
                return;
              }
              let index = {
                let Ok(mut guard) = next.lock() else {
                  return;
                };
                let current = *guard;
                if current >= times_ms.len() {
                  return;
                }
                *guard = current + 1;
                current
              };
              let time_ms = times_ms[index];
              match self.render_frame(time_ms) {
                Ok(bitmap) => {
                  let converted = convert_ref(bitmap);
                  if let Ok(mut guard) = results.lock() {
                    guard[index] = Some(converted);
                  }
                }
                Err(error) => {
                  cancelled.store(true, Ordering::Relaxed);
                  if let Ok(mut guard) = first_error.lock()
                    && guard.is_none()
                  {
                    *guard = Some(error.to_string());
                  }
                  return;
                }
              }
            }
          });

        match handle {
          Ok(handle) => handles.push(handle),
          Err(error) => {
            cancelled.store(true, Ordering::Relaxed);
            if let Ok(mut guard) = first_error.lock()
              && guard.is_none()
            {
              *guard = Some(format!("could not start a render worker: {error}"));
            }
          }
        }
      }

      for handle in handles {
        let _ = handle.join();
      }
    });

    if let Some(error) = first_error.into_inner().ok().flatten() {
      return Err(error.into());
    }

    let frames = results
      .into_inner()
      .map_err(|_| "render worker state poisoned")?
      .into_iter()
      .collect::<Option<Vec<_>>>()
      .ok_or("a render worker exited before finishing its frame")?;

    Ok(frames)
  }

  /// Streams `window.frame_count` frames in strict timeline order into `on_frame`, starting from
  /// `first_frame` (frame 0, if already rendered). `convert` runs on each worker right after
  /// rendering, and quiet intervals reuse the previous converted frame without re-rendering.
  pub(crate) fn stream_frames<T: Send + Sync + 'static>(
    &self,
    first_frame: Option<Arc<T>>,
    convert: impl Fn(Bitmap) -> Result<T, String> + Sync,
    mut on_frame: impl FnMut(u32, u32, Arc<T>, bool) -> Result<(), Box<dyn Error>>,
  ) -> Result<StreamStats, Box<dyn Error>> {
    let total = self.window.frame_count;
    if total == 0 {
      return Ok(StreamStats::default());
    }

    let can_dedup = !has_dynamic_media(&self.document.node, self.images);
    let workers = worker_count(total as usize);

    if workers == 1 {
      return self.stream_frames_serial(can_dedup, first_frame, convert, on_frame);
    }

    let (begin_index, mut last_frame) = if let Some(frame0) = first_frame {
      on_frame(
        0,
        self.window.frame_duration_ms(0),
        Arc::clone(&frame0),
        true,
      )?;
      if total == 1 {
        return Ok(StreamStats { drawn_frames: 1 });
      }
      (1_u32, Some(frame0))
    } else {
      (0_u32, None)
    };

    let mut drawn_frames: u32 = u32::from(begin_index > 0);
    let queue = WorkQueue::<T>::new();
    let cancelled = AtomicBool::new(false);

    let consumer_result: Result<(), Box<dyn Error>> = thread::scope(|scope| {
      let _close_queue = QueueCloseGuard {
        queue: &queue,
        cancelled: &cancelled,
      };
      let (tx, rx) = mpsc::sync_channel::<OrderedFrame<T>>(workers * 2);
      let mut handles = Vec::with_capacity(workers + 1);
      let convert_ref = &convert;

      for _ in 0..workers {
        let queue = &queue;
        let cancelled = &cancelled;
        let handle = thread::Builder::new()
          .stack_size(RENDER_STACK_SIZE)
          .spawn_scoped(scope, move || {
            while let Some(task) = queue.pop(cancelled) {
              let slot = SlotGuard::new(task.slot);
              let outcome = if cancelled.load(Ordering::Relaxed) {
                Err("render cancelled".to_owned())
              } else {
                self
                  .render_frame(task.time_ms)
                  .map_err(|error| error.to_string())
                  .and_then(convert_ref)
                  .map(Arc::new)
              };
              let failed = outcome.is_err();
              slot.finish(outcome);
              if failed {
                cancelled.store(true, Ordering::Relaxed);
                queue.cancel();
                return;
              }
            }
          })
          .map_err(|error| -> Box<dyn Error> {
            format!("could not start a render worker: {error}").into()
          })?;
        handles.push(handle);
      }

      let queue_ref = &queue;
      let cancelled_ref = &cancelled;
      let planner = thread::Builder::new()
        .stack_size(RENDER_STACK_SIZE)
        .spawn_scoped(scope, move || {
          let mut last_drawn_ms: Option<u64> =
            (begin_index > 0).then(|| self.window.frame_time_ms(0));

          for index in begin_index..total {
            if cancelled_ref.load(Ordering::Relaxed) {
              break;
            }
            let time_ms = self.window.frame_time_ms(index);
            let duration_ms = self.window.frame_duration_ms(index);

            let reuse = can_dedup
              && last_drawn_ms.is_some_and(|prev_ms| self.summary.is_same_frame(prev_ms, time_ms));

            let message = if reuse {
              OrderedFrame::Reuse { index, duration_ms }
            } else {
              last_drawn_ms = Some(time_ms);
              let slot: FrameSlot<T> = Arc::new((Mutex::new(None), Condvar::new()));
              queue_ref.push(RenderTask {
                time_ms,
                slot: Arc::clone(&slot),
              });
              OrderedFrame::Rendered {
                index,
                duration_ms,
                slot,
              }
            };

            if tx.send(message).is_err() {
              cancelled_ref.store(true, Ordering::Relaxed);
              queue_ref.cancel();
              break;
            }
          }
          queue_ref.finish();
        })
        .map_err(|error| -> Box<dyn Error> {
          format!("could not start the frame planner: {error}").into()
        })?;
      handles.push(planner);

      let mut outcome: Result<(), Box<dyn Error>> = Ok(());
      for frame in &rx {
        let step = match frame {
          OrderedFrame::Rendered {
            index,
            duration_ms,
            slot,
          } => match wait_slot(&slot) {
            Ok(converted) => {
              drawn_frames += 1;
              last_frame = Some(Arc::clone(&converted));
              on_frame(index, duration_ms, converted, true)
            }
            Err(error) => Err(error.into()),
          },
          OrderedFrame::Reuse { index, duration_ms } => match last_frame.as_ref() {
            Some(converted) => on_frame(index, duration_ms, Arc::clone(converted), false),
            None => Err("frame reuse requested before frame 0 was rendered".into()),
          },
        };

        if let Err(error) = step {
          cancelled.store(true, Ordering::Relaxed);
          queue.cancel();
          outcome = Err(error);
          break;
        }
      }

      drop(rx);
      queue.finish();
      for handle in handles {
        let _ = handle.join();
      }
      outcome
    });

    consumer_result?;

    Ok(StreamStats { drawn_frames })
  }

  fn stream_frames_serial<T>(
    &self,
    can_dedup: bool,
    first_frame: Option<Arc<T>>,
    convert: impl Fn(Bitmap) -> Result<T, String>,
    mut on_frame: impl FnMut(u32, u32, Arc<T>, bool) -> Result<(), Box<dyn Error>>,
  ) -> Result<StreamStats, Box<dyn Error>> {
    let mut last_frame: Option<Arc<T>> = None;
    let mut last_drawn_ms: Option<u64> = None;
    let mut drawn_frames: u32 = 0;

    for index in 0..self.window.frame_count {
      let time_ms = self.window.frame_time_ms(index);
      let duration_ms = self.window.frame_duration_ms(index);

      if index == 0
        && let Some(frame0) = first_frame.as_ref()
      {
        drawn_frames += 1;
        last_drawn_ms = Some(time_ms);
        last_frame = Some(Arc::clone(frame0));
        on_frame(index, duration_ms, Arc::clone(frame0), true)?;
        continue;
      }

      if can_dedup
        && last_drawn_ms.is_some_and(|prev_ms| self.summary.is_same_frame(prev_ms, time_ms))
        && let Some(converted) = last_frame.as_ref()
      {
        on_frame(index, duration_ms, Arc::clone(converted), false)?;
        continue;
      }

      let bitmap = self.render_frame(time_ms)?;
      let converted = Arc::new(convert(bitmap)?);
      drawn_frames += 1;
      last_drawn_ms = Some(time_ms);
      last_frame = Some(Arc::clone(&converted));
      on_frame(index, duration_ms, converted, true)?;
    }

    Ok(StreamStats { drawn_frames })
  }
}
#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn parses_css_times_and_rejects_invalid_values() {
    assert_eq!(parse_time("0s").unwrap(), 0);
    assert_eq!(parse_time("0ms").unwrap(), 0);
    assert_eq!(parse_time("500ms").unwrap(), 500);
    assert_eq!(parse_time("1.5s").unwrap(), 1500);
    assert_eq!(parse_positive_time("250ms").unwrap(), 250);

    assert!(parse_time("1.5").is_err());
    assert!(parse_time("-1s").is_err());
    assert!(parse_time("abc").is_err());
    assert!(parse_positive_time("0s").is_err());
  }

  #[test]
  fn formats_durations() {
    assert_eq!(format_duration(0), "0s");
    assert_eq!(format_duration(250), "250ms");
    assert_eq!(format_duration(1000), "1s");
    assert_eq!(format_duration(1500), "1.5s");
    assert_eq!(format_duration(2750), "2.75s");
  }

  #[test]
  fn auto_duration_prefers_finite_end_and_falls_back_to_infinite_period() {
    let both = TimelineSummary {
      has_running_animation: true,
      max_finite_end_ms: Some(2600),
      max_infinite_period_ms: Some(1000),
      infinite_cycles_ms: vec![1000],
      active_intervals: vec![(0, 2600), (0, u64::MAX)],
    };
    assert_eq!(both.auto_duration_ms(), Some(2600));
    assert_eq!(both.settled_time_ms(), 3000);

    let infinite_only = TimelineSummary {
      has_running_animation: true,
      max_finite_end_ms: None,
      max_infinite_period_ms: Some(2000),
      infinite_cycles_ms: vec![2000],
      active_intervals: vec![(0, u64::MAX)],
    };
    assert_eq!(infinite_only.auto_duration_ms(), Some(2000));
    assert_eq!(infinite_only.settled_time_ms(), 0);

    let finite_only = TimelineSummary {
      has_running_animation: true,
      max_finite_end_ms: Some(800),
      max_infinite_period_ms: None,
      infinite_cycles_ms: vec![],
      active_intervals: vec![(200, 800)],
    };
    assert_eq!(finite_only.settled_time_ms(), 800);

    let none = TimelineSummary::default();
    assert_eq!(none.auto_duration_ms(), None);
    assert_eq!(none.settled_time_ms(), 0);
  }

  #[test]
  fn active_intervals_dedup_pre_delay_and_post_end_only() {
    let summary = TimelineSummary {
      has_running_animation: true,
      max_finite_end_ms: Some(1000),
      max_infinite_period_ms: None,
      infinite_cycles_ms: vec![],
      active_intervals: vec![(200, 1000)],
    };
    assert!(summary.is_same_frame(0, 100));
    assert!(summary.is_same_frame(100, 199));
    assert!(!summary.is_same_frame(150, 200));
    assert!(!summary.is_same_frame(200, 250));
    assert!(!summary.is_same_frame(966, 1000));
    assert!(summary.is_same_frame(1000, 1033));
    assert!(summary.is_same_frame(1000, 5000));
  }

  #[test]
  fn window_frame_durations_sum_to_total_duration() {
    let window =
      TimelineWindow::resolve(500, None, Some(1000), 30, &TimelineSummary::default()).unwrap();
    assert_eq!(window.start_ms, 500);
    assert_eq!(window.frame_count, 30);
    assert_eq!(window.frame_time_ms(0), 500);
    let total: u32 = (0..window.frame_count)
      .map(|i| window.frame_duration_ms(i))
      .sum();
    assert_eq!(total, 1000);
  }

  fn test_animation_document() -> crate::document::Document {
    use takumi::{
      parse_html,
      prelude::{FromHtmlOptions, StyleSheet},
    };
    let html = r#"<!doctype html><style>
      @keyframes move { from { opacity: 0.1; } to { opacity: 1; } }
      div { width: 16px; height: 16px; background: red; animation: move 1s linear both; }
    </style><div></div>"#;
    let parsed = parse_html(html, FromHtmlOptions::builder().document(true).build()).unwrap();
    crate::document::Document {
      node: parsed.node,
      stylesheet: Arc::new(StyleSheet::parse_owned_list_loosy(parsed.css)),
      base: url::Url::parse("file:///test.html").unwrap(),
      title: None,
      lang: None,
      meta: Vec::new(),
      has_scripts: false,
    }
  }

  fn run_with_timeout(
    work: impl FnOnce() -> Result<(), String> + Send + 'static,
  ) -> Result<(), String> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
      let _ = tx.send(work());
    });
    rx.recv_timeout(std::time::Duration::from_secs(5))
      .expect("stream_frames hung past 5s timeout")
  }

  #[test]
  fn stream_frames_returns_promptly_when_consumer_fails_a_later_frame() {
    let err = run_with_timeout(|| {
      let document = test_animation_document();
      let fonts = Fonts::default();
      let images = Images::new();
      let viewport = Viewport::new((16, 16));
      let summary = inspect_timeline(&document, viewport, &fonts, &images);
      let window = TimelineWindow::resolve(0, None, Some(1000), 16, &summary).unwrap();
      let job = AnimationJob {
        document: &document,
        viewport,
        fonts: &fonts,
        images: &images,
        window,
        summary,
      };
      job
        .stream_frames(None, Ok, |index, _, _, _| {
          if index == 4 {
            return Err("consumer rejected frame 4".into());
          }
          Ok(())
        })
        .map(|_| ())
        .map_err(|error| error.to_string())
    })
    .unwrap_err();
    assert!(err.contains("consumer rejected frame 4"), "{err}");
  }

  #[test]
  fn stream_frames_returns_promptly_when_worker_fails_a_later_frame() {
    let err = run_with_timeout(|| {
      let document = test_animation_document();
      let fonts = Fonts::default();
      let images = Images::new();
      let viewport = Viewport::new((16, 16));
      let summary = inspect_timeline(&document, viewport, &fonts, &images);
      let window = TimelineWindow::resolve(0, None, Some(1000), 16, &summary).unwrap();
      let job = AnimationJob {
        document: &document,
        viewport,
        fonts: &fonts,
        images: &images,
        window,
        summary,
      };
      let calls = std::sync::atomic::AtomicUsize::new(0);
      job
        .stream_frames(
          None,
          |bitmap| {
            let n = calls.fetch_add(1, Ordering::Relaxed);
            if n == 0 {
              thread::sleep(std::time::Duration::from_millis(40));
            }
            if n == 2 {
              return Err("worker failed on later frame".to_owned());
            }
            Ok(bitmap)
          },
          |_, _, _, _| Ok(()),
        )
        .map(|_| ())
        .map_err(|error| error.to_string())
    })
    .unwrap_err();
    assert!(
      err.contains("worker failed on later frame") || err.contains("render cancelled"),
      "{err}"
    );
  }
}
