#[cfg(feature = "rayon")]
use rayon::prelude::*;
#[cfg(feature = "rayon")]
use std::{collections::VecDeque, sync::LazyLock};

#[cfg(feature = "pages")]
use takumi_core::{
  Cache,
  geometry::{Point, Rect, Size},
  layout::page_sizes::PageSizer,
  page_stream::{PageStream, SETTLED_PAGES, Settle, Settled},
  scene::SceneView,
  style::{Affine, Color},
};
pub use takumi_core::{
  DitheringAlgorithm, RenderOptions,
  layout::{
    measure::{MeasuredNode, MeasuredTextRun},
    needs::RenderNeeds,
  },
};
use takumi_core::{
  budget::{Budget, MAX_FRAMES},
  diagnostics::{Warning, Warnings},
  scene::Scene,
};
use typed_builder::TypedBuilder;

#[cfg(feature = "pages")]
use crate::stacking_context::ScenePaint;

#[cfg(feature = "pages")]
use crate::canvas::PlacedMask;
use crate::{
  AnimationFrame, Bitmap, Canvas, Error, Result,
  canvas::{FrameBackground, frame_background},
  layout::{omissions, tree::LayoutResults},
  stacking_context::paint_scene,
};

#[derive(Clone, TypedBuilder)]
/// A single scene in a sequential animation timeline.
pub struct SequentialScene<'g> {
  /// Render options used when this scene is active.
  pub(crate) options: RenderOptions<'g>,
  /// Duration of this scene in milliseconds.
  pub(crate) duration_ms: u32,
}

/// Measures the layout of a node.
pub fn measure(options: RenderOptions<'_>) -> Result<MeasuredNode> {
  let viewport = options.viewport;
  let boxes = options.into_render_tree();
  let layout_results = LayoutResults::compute_document(&boxes, viewport.into());
  layout_results.check_limits()?;

  Ok(MeasuredNode::of(&boxes, &layout_results))
}

/// The characters of a node's text that no registered font it can use draws, each once. They
/// render as the font's missing-glyph box.
pub fn uncovered_characters(options: RenderOptions<'_>) -> Result<Vec<char>> {
  let viewport = options.viewport;

  Ok(
    Scene::lay_out(options.into_render_tree(), viewport, false)?
      .view()
      .uncovered_characters(),
  )
}

/// What a node needs before it renders: the images it looks up by URL and the pending fonts its text loads.
pub fn needs(options: RenderOptions<'_>) -> RenderNeeds {
  options.into_render_tree().needs()
}

/// Renders a node to an image.
pub fn render(options: RenderOptions<'_>) -> Result<Bitmap> {
  Ok(FrameRenderer::default().sample(options)?.image)
}

/// Paints a laid-out scene to an image the size of `scene.size`.
pub fn render_scene(scene: &Scene) -> Result<Bitmap> {
  FrameRenderer::default().paint(scene)
}

/// A collecting render can hold one opaque background until its last frame.
/// Standalone and streaming renders keep only the frame they are painting.
#[derive(Default)]
struct FrameRenderer {
  background: Option<FrameBackground>,
}

#[cfg(all(test, feature = "rayon"))]
thread_local! { static PAINTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

impl FrameRenderer {
  fn paint(&mut self, scene: &Scene) -> Result<Bitmap> {
    #[cfg(all(test, feature = "rayon"))]
    PAINTS.set(PAINTS.get() + 1);

    let size = scene.size.map(|length| length.round() as u32);

    if size.width == 0 || size.height == 0 {
      return Err(Error::InvalidViewport);
    }

    let mut canvas = Canvas::try_new(size, scene.boxes.root().context.resources.cache().clone())
      .ok_or(Error::InvalidViewport)?;

    canvas.background = self.background.take();
    paint_scene(scene, &mut canvas)?;
    self.background = canvas.background.take();
    canvas.into_inner()
  }
}

/// Renders a node across at most `max_pages` pages, each the page area `pages` gives it, handing
/// each page's image to `page` in order, so a long document holds one page's pixels and scene at a
/// time. A `Size<f32>` gives every page the same area, and
/// [`PageRules`](takumi_core::layout::page_sizes::PageRules) the area the stylesheet's `@page`
/// rules give each.
///
/// A page is handed over as soon as no page still to lay out can paint onto it, which a box the
/// tree does not bound, such as one with a transform, delays until it is laid out. Layout runs
/// while the pages go out, so [`Error::TooManyPages`] and any other layout error can follow pages
/// `page` has already received.
#[cfg(feature = "pages")]
pub fn render_pages<'g>(
  options: RenderOptions<'g>,
  pages: impl Into<PageSizer>,
  max_pages: usize,
  page: impl FnMut(Bitmap) -> Result<()>,
) -> Result<()> {
  render_pages_settling(options, pages.into(), max_pages, SETTLED_PAGES, page)
}

/// [`render_pages`] with `settle` saying how many of the first pages are safe to hand over.
#[cfg(feature = "pages")]
pub(crate) fn render_pages_settling<'g>(
  options: RenderOptions<'g>,
  pages: PageSizer,
  max_pages: usize,
  settle: Settle<'_>,
  mut page: impl FnMut(Bitmap) -> Result<()>,
) -> Result<()> {
  let boxes = options.into_render_tree();

  omissions::report(&boxes);

  let mut stream = PageStream::new(&boxes, pages, max_pages);

  loop {
    let Settled { pages, laid } = stream.advance(settle)?;

    for index in pages {
      let sizes = stream.sizes();
      let size = sizes.size(index).map(|length| length.round() as u32);
      let origin = sizes.origin(index).map(|length| length.round() as i32);
      let scene = stream.window(index)?;
      let mut canvas = Canvas::try_new(
        size,
        scene.view().boxes.root().context.resources.cache().clone(),
      )
      .ok_or(Error::InvalidViewport)?
      .with_origin(origin);

      ScenePaint::new(scene.view()).paint(&mut canvas)?;
      page(canvas.into_inner()?)?;
    }
    if !laid {
      return Ok(());
    }
  }
}

/// A frame's scene, the time into it, and how long it shows. Computed from the timeline and
/// frame rate without rendering any pixels.
#[derive(Clone, Copy)]
struct FrameSpan {
  scene: usize,
  local_time_ms: u64,
  duration_ms: u32,
}

/// The frames that show some scenes one after the other at a fixed rate, each worked out when it is
/// asked for.
pub(crate) struct Timeline<'a, 'g> {
  scenes: &'a [SequentialScene<'g>],
  /// The time each scene ends at.
  ends: Vec<u64>,
  /// Above a frame for each millisecond the others would show for none.
  fps: u32,
  len: u32,
}

impl<'a, 'g> Timeline<'a, 'g> {
  pub(crate) fn new(scenes: &'a [SequentialScene<'g>], fps: u32) -> Result<Self> {
    let fps = fps.min(1000);
    let ends: Vec<_> = scenes
      .iter()
      .scan(0, |end, scene| {
        *end += u64::from(scene.duration_ms);
        Some(*end)
      })
      .collect();
    let len = (ends.last().unwrap_or(&0) * u64::from(fps)).div_ceil(1000);

    if Budget::new(MAX_FRAMES).spend(len).is_err() {
      return Err(Error::TooManyAnimationFrames {
        frames: len,
        max: MAX_FRAMES,
      });
    }

    Ok(Self {
      scenes,
      ends,
      fps,
      len: len as u32,
    })
  }

  pub(crate) fn len(&self) -> u32 {
    self.len
  }

  /// The frame at `index`, or `None` past the last.
  fn span(&self, index: u32) -> Option<FrameSpan> {
    if index >= self.len {
      return None;
    }

    let start = |index: u32| u64::from(index) * 1000 / u64::from(self.fps);
    let end = start(index + 1).min(*self.ends.last()?);
    let (scene, local_time_ms) = self.at(start(index))?;

    Some(FrameSpan {
      scene,
      local_time_ms,
      duration_ms: (end - start(index)) as u32,
    })
  }

  /// The scene shown at `time_ms` and the time into it, clamped to the last scene.
  fn at(&self, time_ms: u64) -> Option<(usize, u64)> {
    let time_ms = time_ms.min(self.ends.last()?.saturating_sub(1));
    let scene = self
      .ends
      .partition_point(|&end| end <= time_ms)
      .min(self.ends.len() - 1);
    let start = scene.checked_sub(1).map_or(0, |before| self.ends[before]);
    let base = self.scenes[scene].options.time_ms;

    Some((scene, base.saturating_add(time_ms - start)))
  }
}

impl Timeline<'_, '_> {
  fn options(&self, span: FrameSpan) -> RenderOptions<'_> {
    let mut options = self.scenes[span.scene].options.clone();
    options.time_ms = span.local_time_ms;
    options.warnings = Warnings::default();
    options
  }
}

impl FrameRenderer {
  fn frame(
    &mut self,
    timeline: &Timeline<'_, '_>,
    span: FrameSpan,
  ) -> (Result<Sample>, Vec<Warning>) {
    let options = timeline.options(span);
    let warnings = options.warnings.clone();
    (self.sample(options), warnings.take())
  }

  fn sample(&mut self, options: RenderOptions<'_>) -> Result<Sample> {
    let viewport = options.viewport;
    let root = options.into_render_tree();

    omissions::report(&root);

    let scene = Scene::lay_out(root, viewport, true)?;

    Ok(Sample {
      image: self.paint(&scene)?,
      valid_until_ms: scene.boxes.root().context.resources.valid_until_ms(),
    })
  }
}

/// A painted scene and the time into it at which it can paint differently.
struct Sample {
  image: Bitmap,
  valid_until_ms: u64,
}

impl Sample {
  /// The frame of `span` showing this sample.
  fn into_frame(self, span: FrameSpan) -> AnimationFrame {
    AnimationFrame::new(self.image, span.duration_ms)
  }
}

/// The last painted sample, shown again while its scene paints the same.
#[derive(Default)]
struct HeldSample(Option<(usize, Sample)>);

impl HeldSample {
  /// The frame of `span`, if the held sample still paints it.
  fn frame(&self, span: FrameSpan) -> Option<AnimationFrame> {
    let (scene, sample) = self.0.as_ref()?;

    (*scene == span.scene && span.local_time_ms < sample.valid_until_ms)
      .then(|| AnimationFrame::new(sample.image.clone(), span.duration_ms))
  }

  /// The frame of the `sample` painted for `span`, held if it also paints `next`, which saves a copy
  /// of the pixels where it does not.
  fn keep(&mut self, span: FrameSpan, sample: Sample, next: Option<FrameSpan>) -> AnimationFrame {
    let holds = next
      .is_some_and(|next| next.scene == span.scene && next.local_time_ms < sample.valid_until_ms);

    if !holds {
      self.0 = None;

      return sample.into_frame(span);
    }

    let frame = AnimationFrame::new(sample.image.clone(), span.duration_ms);

    self.0 = Some((span.scene, sample));
    frame
  }
}

/// The frames of `timeline` in order, painting only where one can differ from the last painted.
#[cfg_attr(target_arch = "wasm32", optimize(size))]
#[cfg(any(test, not(feature = "rayon")))]
pub(crate) fn sequential_frames<'a>(
  timeline: &'a Timeline<'a, '_>,
  warnings: &'a Warnings,
) -> impl Iterator<Item = Result<AnimationFrame>> + 'a {
  frames(timeline, warnings, |span, _| {
    FrameRenderer::default().frame(timeline, span)
  })
}

fn frames<'a>(
  timeline: &'a Timeline<'a, '_>,
  warnings: &'a Warnings,
  mut paint: impl FnMut(FrameSpan, bool) -> (Result<Sample>, Vec<Warning>) + 'a,
) -> impl Iterator<Item = Result<AnimationFrame>> + 'a {
  let mut held = HeldSample::default();

  (0..timeline.len()).map_while(move |index| {
    let span = timeline.span(index)?;

    if let Some(frame) = held.frame(span) {
      return Some(Ok(frame));
    }

    let (sample, frame) = paint(span, index + 1 == timeline.len());
    warnings.replay(&frame);

    Some(sample.map(|sample| held.keep(span, sample, timeline.span(index + 1))))
  })
}

/// Frames rendered or quantized at once: one for each `rayon` thread.
#[cfg(feature = "rayon")]
pub(crate) fn frame_batch_len() -> usize {
  rayon::current_num_threads()
}

#[cfg(feature = "rayon")]
type FrameResult = (Result<AnimationFrame>, Vec<Warning>);

#[cfg(feature = "rayon")]
struct FrameWork<'a, 'g> {
  span: FrameSpan,
  next: Option<FrameSpan>,
  expires: bool,
  timeline: &'a Timeline<'a, 'g>,
  renderer: &'a mut FrameRenderer,
}

#[cfg(feature = "rayon")]
impl FrameWork<'_, '_> {
  fn paint(self, held: &mut HeldSample) -> FrameResult {
    let (sample, warnings) = self.renderer.frame(self.timeline, self.span);
    (
      sample.map(|sample| held.keep(self.span, sample, self.next)),
      warnings,
    )
  }
}

#[cfg(feature = "rayon")]
fn paint_run(mut work: VecDeque<FrameWork<'_, '_>>) -> (Vec<FrameResult>, HeldSample) {
  let mut frames = Vec::with_capacity(work.len());
  let mut held = HeldSample::default();
  while !work.is_empty() {
    // A held sample belongs to this scene. Discard prepared successors before painting them.
    while let Some(frame) = work.front().and_then(|job| held.frame(job.span)) {
      work.pop_front();
      frames.push((Ok(frame), Vec::new()));
    }

    // The first sample that might hold its successor must paint before that successor.
    let independent = work.iter().take_while(|job| job.expires).count();
    frames.par_extend(
      work
        .par_drain(..independent)
        .map(|job| job.paint(&mut HeldSample::default())),
    );
    if let Some(job) = work.pop_front() {
      frames.push(job.paint(&mut held));
    }
  }
  (frames, held)
}

/// Renders one ordered batch when the previous batch has been consumed and the held sample expires.
#[cfg(feature = "rayon")]
pub(crate) struct ChunkedFrames<'a, 'g> {
  warnings: &'a Warnings,
  timeline: &'a Timeline<'a, 'g>,
  next: u32,
  ready: VecDeque<FrameResult>,
  held: HeldSample,
  /// Each slot keeps its background for the corresponding frame in the next batch.
  renderers: Vec<FrameRenderer>,
}

#[cfg(feature = "rayon")]
impl<'a, 'g> ChunkedFrames<'a, 'g> {
  pub(crate) fn new(timeline: &'a Timeline<'a, 'g>, warnings: &'a Warnings) -> Self {
    Self::with_renderers(
      timeline,
      warnings,
      frame_batch_len(),
      FrameRenderer::default,
    )
  }

  fn collecting(timeline: &'a Timeline<'a, 'g>, warnings: &'a Warnings, threads: usize) -> Self {
    Self::with_renderers(timeline, warnings, threads, || FrameRenderer {
      background: Some(frame_background()),
    })
  }

  fn with_renderers(
    timeline: &'a Timeline<'a, 'g>,
    warnings: &'a Warnings,
    threads: usize,
    mut make: impl FnMut() -> FrameRenderer,
  ) -> Self {
    Self {
      warnings,
      timeline,
      next: 0,
      ready: VecDeque::new(),
      held: HeldSample::default(),
      renderers: (0..threads.min(timeline.len() as usize))
        .map(|_| make())
        .collect(),
    }
  }
}

#[cfg(feature = "rayon")]
impl Iterator for ChunkedFrames<'_, '_> {
  type Item = Result<AnimationFrame>;

  fn next(&mut self) -> Option<Self::Item> {
    if let Some((frame, warnings)) = self.ready.pop_front() {
      self.warnings.replay(&warnings);
      return Some(frame);
    }

    let timeline = self.timeline;
    let span = timeline.span(self.next)?;

    if let Some(frame) = self.held.frame(span) {
      self.next += 1;

      return Some(Ok(frame));
    }

    let end = timeline.len().min(self.next + self.renderers.len() as u32);
    let spans: Vec<_> = (self.next..end)
      .filter_map(|index| Some((timeline.span(index)?, timeline.span(index + 1))))
      .collect();
    // A frame alone in its batch has nothing to paint beside.
    let alone = spans.len() == 1;
    let jobs: Vec<_> = self
      .renderers
      .par_iter_mut()
      .zip(spans)
      .map(|(renderer, (span, next))| {
        let expires = next.is_none_or(|next| {
          next.scene != span.scene
            || !alone && {
              // The styled tree stays on this worker. Later phases can shorten its validity
              // (such as by sampling an animated image), so only a known expiry is conclusive.
              let boxes = timeline.options(span).into_render_tree();
              next.local_time_ms >= boxes.root().context.resources.valid_until_ms()
            }
        });
        FrameWork {
          span,
          next,
          expires,
          timeline,
          renderer,
        }
      })
      .collect();

    let mut jobs = jobs.into_iter().peekable();
    let mut runs = Vec::new();
    while let Some(first) = jobs.next() {
      let scene = first.span.scene;
      let mut run = VecDeque::from([first]);
      while jobs.peek().is_some_and(|job| job.span.scene == scene) {
        run.extend(jobs.next());
      }
      runs.push(run);
    }

    for (frames, held) in runs.into_par_iter().map(paint_run).collect::<Vec<_>>() {
      self.ready.extend(frames);
      self.held = held;
    }
    self.next = end;
    if self.next == timeline.len() {
      self.renderers.clear();
    }
    self.next()
  }
}

#[cfg(feature = "rayon")]
fn animation_pool() -> Option<&'static rayon::ThreadPool> {
  // Rayon does not expose a caller pool's stack size. Share workers whose stacks fit deep renders.
  static POOL: LazyLock<Option<rayon::ThreadPool>> = LazyLock::new(|| {
    rayon::ThreadPoolBuilder::new()
      .stack_size(takumi_core::layout::node::RENDER_STACK_SIZE)
      .build()
      .ok()
  });
  POOL.as_ref().filter(|pool| pool.current_num_threads() > 1)
}

/// Renders all frames for a sequential animation timeline at a fixed frame rate.
///
/// With Rayon, frames can render together on shared threads with a render-sized stack.
///
/// Holds every frame in memory. To bound memory, stream straight into an encoder
/// with [`write_animation`](crate::write_animation) instead.
pub fn render_animation<'g>(
  scenes: &[SequentialScene<'g>],
  fps: u32,
  warnings: &Warnings,
) -> Result<Vec<AnimationFrame>> {
  let timeline = Timeline::new(scenes, fps)?;
  #[cfg(feature = "rayon")]
  if timeline.len() > 1 {
    let threads = frame_batch_len().min(timeline.len() as usize);
    if threads > 1
      && let Some(pool) = animation_pool()
    {
      let threads = threads.min(pool.current_num_threads());
      return pool.install(|| ChunkedFrames::collecting(&timeline, warnings, threads).collect());
    }
  }
  let mut renderer = FrameRenderer {
    background: Some(frame_background()),
  };
  frames(&timeline, warnings, |span, last| {
    // Release the spare pixels before allocating the last frame.
    if last {
      renderer.background = None;
    }
    renderer.frame(&timeline, span)
  })
  .collect()
}

/// Composes multiple laid-out page layers (background, `@page` boxes, headers, footers, content)
/// onto a single page bitmap at device pixel ratio `dpr`.
#[cfg(feature = "pages")]
pub struct PageCanvas {
  canvas: Canvas,
  dpr: f32,
}

#[cfg(feature = "pages")]
impl PageCanvas {
  /// Allocates a page canvas sized `size * dpr` and fills `background` when set.
  pub fn try_new(
    size: Size<f32>,
    dpr: f32,
    background: Option<Color>,
    cache: Cache,
  ) -> Result<Self> {
    let pixel = |length: f32| {
      (f64::from(length) * f64::from(dpr))
        .round()
        .clamp(1.0, f64::from(u32::MAX)) as u32
    };
    let mut canvas = Canvas::try_new(Size::new(pixel(size.width), pixel(size.height)), cache)
      .ok_or(Error::InvalidViewport)?;
    if let Some(color) = background {
      canvas.fill_color(color);
    }
    Ok(Self { canvas, dpr })
  }

  /// Paints `scene` clipped to `clip` `(x, y, width, height)` and translated by `translate`, both
  /// in page CSS px.
  pub fn paint_layer(
    &mut self,
    scene: SceneView<'_>,
    clip: (f32, f32, f32, f32),
    translate: Point<f32>,
    page_top: Option<f32>,
    foreign_clip: Option<(f32, f32, f32, f32)>,
  ) -> Result<()> {
    if clip.2 <= 0.0 || clip.3 <= 0.0 {
      return Ok(());
    }
    let to_device = |(x, y, w, h): (f32, f32, f32, f32)| Rect {
      left: x * self.dpr,
      top: y * self.dpr,
      right: (x + w) * self.dpr,
      bottom: (y + h) * self.dpr,
    };
    let mask =
      PlacedMask::of_rect(to_device(clip), self.canvas.viewport()).ok_or(Error::InvalidViewport)?;
    self.canvas.push_mask(mask);
    let space = Affine::scale(self.dpr, self.dpr) * Affine::translation(translate.x, translate.y);
    let result = ScenePaint::new(scene).paint_in_space(
      &mut self.canvas,
      space,
      page_top,
      foreign_clip.map(to_device),
    );
    self.canvas.pop_mask();
    result
  }

  /// Finishes the page and returns its rendered bitmap.
  pub fn into_bitmap(self) -> Result<Bitmap> {
    self.canvas.into_inner()
  }
}

#[cfg(test)]
mod tests {

  #[cfg(feature = "svg")]
  use takumi_core::Cache;
  use takumi_core::diagnostics::{Warning, Warnings};

  use super::{
    MAX_FRAMES, RenderOptions, SequentialScene, Timeline, render, render_animation,
    sequential_frames,
  };
  use crate::{
    Fonts,
    layout::node::Node,
    measure,
    style::{
      AnimationFillMode, AnimationTime, AnimationTimingFunction, Color, ColorInput, Display,
      FromCssStr, KeyframeRule, KeyframesRule, Length, Length::Px, Position, Style,
      StyleDeclaration, StyleSheet,
    },
    viewport::Viewport,
  };

  fn resolve_scene_at_time<'a, 'g>(
    scenes: &'a [SequentialScene<'g>],
    time_ms: u64,
  ) -> Option<(&'a SequentialScene<'g>, u64)> {
    Timeline::new(scenes, 0)
      .unwrap()
      .at(time_ms)
      .map(|(index, local_time_ms)| (&scenes[index], local_time_ms))
  }

  fn make_scene<'g>(fonts: &'g Fonts, duration_ms: u32) -> SequentialScene<'g> {
    let options = RenderOptions::builder()
      .fonts(fonts)
      .viewport(Viewport::new((10, 10)))
      .node(Node::container([]))
      .build();

    SequentialScene::builder()
      .duration_ms(duration_ms)
      .options(options)
      .build()
  }

  fn animation_warnings(scenes: &[SequentialScene<'_>]) -> Vec<Warning> {
    let timeline = Timeline::new(scenes, 20).unwrap();

    Warnings::collect(|warnings| {
      for frame in sequential_frames(&timeline, warnings) {
        frame.unwrap();
      }
    })
    .1
  }

  #[test]
  fn scenes_that_miss_one_image_warn_once() {
    let fonts = Fonts::default();
    let scenes = ["div", "main"].map(|tag| {
      let mut scene = make_scene(&fonts, 200);

      scene.options.node = Node::container([Node::image("logo.png").with_tag_name(tag)]);
      scene
    });
    let warnings = animation_warnings(&scenes);

    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].to_string().contains("a <div>"));
  }

  #[cfg(feature = "svg")]
  #[test]
  fn a_cached_svg_prints_its_warnings_for_one_animation() {
    let fonts = Fonts::default();
    let cache = Cache::default();
    let svg = "data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='4' height='4'><rect style='unknown-attr: 1'/></svg>";
    let printed = || {
      let mut scene = make_scene(&fonts, 200);

      scene.options.cache = cache.clone();
      scene.options.node = Node::image(svg);

      let warnings = animation_warnings(&[scene]);

      assert_eq!(warnings.len(), 1, "{warnings:?}");
      warnings
        .iter()
        .filter(|warning| warning.claim_print())
        .count()
    };

    assert_eq!([printed(), printed()], [1, 0]);
  }

  #[cfg(feature = "rayon")]
  #[test]
  fn parallel_batch_paints_each_static_scene_once() {
    use super::{ChunkedFrames, PAINTS};

    let pool = rayon::ThreadPoolBuilder::new()
      .num_threads(8)
      .build()
      .unwrap();
    let fonts = Fonts::default();
    for count in [1, 4] {
      pool.broadcast(|_| PAINTS.set(0));
      let scenes: Vec<_> = (0..count).map(|_| make_scene(&fonts, 300)).collect();
      let timeline = Timeline::new(&scenes, 10).unwrap();
      let frames = pool.install(|| {
        ChunkedFrames::collecting(&timeline, &Warnings::empty(), 8)
          .collect::<crate::Result<Vec<_>>>()
          .unwrap()
      });
      assert_eq!(frames.len(), count * 3);
      assert_eq!(
        pool.broadcast(|_| PAINTS.get()).into_iter().sum::<usize>(),
        count
      );
    }
  }

  #[test]
  fn a_frame_reuses_only_the_same_opaque_background() {
    let fonts = Fonts::default();
    let scene = |declarations: &str| {
      let mut scene = make_scene(&fonts, 100);
      scene.options.node = Node::container([]).with_tag_name("div");
      let css = format!(
        "div {{ width: 10px; height: 10px; background: linear-gradient(37deg, red, blue); {declarations} }}"
      );
      scene.options.stylesheet = StyleSheet::parse_list_loosy([css]).into();
      scene
    };
    let scenes = [
      "",
      "",
      "background: linear-gradient(37deg, green, white)",
      "transform: translateX(2px)",
      "border-radius: 4px",
      "background: linear-gradient(transparent, blue)",
      "",
    ]
    .map(scene);
    let draw = || {
      crate::canvas::BACKGROUND_HITS.set(0);
      let frames = render_animation(&scenes, 10, &Warnings::empty()).unwrap();
      assert_eq!(crate::canvas::BACKGROUND_HITS.get(), 1);
      frames
    };
    #[cfg(feature = "rayon")]
    let draw = || {
      rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .unwrap()
        .install(draw)
    };
    let frames = draw();
    assert_eq!(frames.len(), scenes.len());
    assert_ne!(frames[0].image.as_raw(), frames[2].image.as_raw());
    for (frame, scene) in frames.iter().zip(scenes) {
      assert_eq!(
        frame.image.as_raw(),
        render(scene.options).unwrap().as_raw()
      );
    }
  }

  #[test]
  fn animation_frames_dither_gradients_under_the_option() {
    let fonts = Fonts::default();
    let scene = |dithering| {
      let node = Node::container([]).with_style(
        Style::default()
          .with(StyleDeclaration::display(Display::Flex))
          .with(StyleDeclaration::width(Length::Percentage(100.0)))
          .with(StyleDeclaration::height(Length::Percentage(100.0)))
          .with(StyleDeclaration::background_image(Some(
            crate::style::BackgroundImages::from_css_str(
              "linear-gradient(37deg, #101010, #131313)",
            )
            .unwrap(),
          ))),
      );
      let options = RenderOptions::builder()
        .fonts(&fonts)
        .viewport(Viewport::new((64, 64)))
        .dithering(dithering)
        .node(node)
        .build();

      vec![
        SequentialScene::builder()
          .duration_ms(100)
          .options(options)
          .build(),
      ]
    };

    let plain = render_animation(
      &scene(crate::DitheringAlgorithm::None),
      10,
      &Warnings::empty(),
    )
    .unwrap();
    let dithered = render_animation(
      &scene(crate::DitheringAlgorithm::OrderedBayer),
      10,
      &Warnings::empty(),
    )
    .unwrap();

    assert_ne!(
      plain[0].image.as_raw(),
      dithered[0].image.as_raw(),
      "the dithering option must reach animation frames"
    );
  }

  #[cfg(feature = "svg")]
  #[test]
  fn held_frames_match_the_frames_rendered_alone() {
    use crate::{
      AnimatedPngOptions, AnimationFrame, Bitmap, resources::image::ImageSource, write_animated_png,
    };

    let fonts = Fonts::default();
    let image = |duration_ms| {
      let frames = [[255, 0, 0, 255], [0, 0, 255, 255]]
        .map(|color| AnimationFrame::new(Bitmap::from_pixel(4, 4, color), duration_ms));
      let mut bytes = Vec::new();

      write_animated_png(&frames, &mut bytes, AnimatedPngOptions::default()).unwrap();

      Node::image(ImageSource::from_bytes(&bytes).unwrap())
    };
    let scene = |duration_ms, node: Node, css: &str| {
      let mut scene = make_scene(&fonts, duration_ms);

      scene.options.node = node;
      scene.options.stylesheet = StyleSheet::parse_list_loosy([css.to_owned()]).into();
      scene
    };
    let tinted = "@keyframes tint { from { background-color: red } to { background-color: blue } }
      div { width: 10px; height: 10px; animation: tint 200ms linear 100ms both }";
    let filled = "@keyframes fill { from { opacity: 0 } to { opacity: 1 } }
      rect { animation: fill 200ms linear both }";
    let svg = takumi_core::html::from_html(
      r#"<svg viewBox="0 0 10 10" width="10" height="10"><rect width="10" height="10"/></svg>"#,
      Default::default(),
    )
    .unwrap();
    let scenes = [
      scene(100, Node::container([]), ""),
      scene(400, Node::container([]).with_tag_name("div"), tinted),
      scene(
        400,
        Node::container([image(100), image(60)])
          .with_style(Style::default().with(StyleDeclaration::display(Display::Flex))),
        "",
      ),
      scene(200, svg, filled),
    ];
    let frames = render_animation(&scenes, 50, &Warnings::empty()).unwrap();

    for (index, frame) in frames.iter().enumerate() {
      let (scene, local_time_ms) = resolve_scene_at_time(&scenes, index as u64 * 20).unwrap();
      let mut options = scene.options.clone();

      options.time_ms = local_time_ms;

      assert_eq!(
        frame.image.as_raw(),
        render(options).unwrap().as_raw(),
        "frame {index}"
      );
    }

    assert_eq!(frames.len(), 55);
    // The inline SVG's animation reaches the host's clock.
    assert_ne!(frames[45].image.as_raw(), frames[54].image.as_raw());
  }

  #[test]
  fn resolve_scene_at_time_uses_cumulative_durations_and_clamps_to_the_last_scene() {
    let fonts = Fonts::default();
    let scenes = [make_scene(&fonts, 100), make_scene(&fonts, 200)];

    for (time_ms, scene, local_time_ms) in [(50, 0, 50), (150, 1, 50), (500, 1, 199)] {
      let (resolved, local) = resolve_scene_at_time(&scenes, time_ms).unwrap();

      assert!(std::ptr::eq(resolved, &scenes[scene]), "{time_ms}");
      assert_eq!(local, local_time_ms, "{time_ms}");
    }
  }

  #[test]
  fn render_sequence_animation_uses_per_frame_integer_durations() {
    let fonts = Fonts::default();

    // The frames of 150ms sum up to it, and a timeline of no length has none.
    for (duration_ms, durations) in [(0, &[][..]), (150, &[33, 33, 34, 33, 17])] {
      let frames =
        render_animation(&[make_scene(&fonts, duration_ms)], 30, &Warnings::empty()).unwrap();

      assert_eq!(
        frames
          .iter()
          .map(|frame| frame.duration_ms)
          .collect::<Vec<_>>(),
        durations
      );
    }
  }

  /// Above a frame for each millisecond, the ones that would show for none are left out.
  #[test]
  fn a_frame_shows_for_a_millisecond_at_least() {
    let fonts = Fonts::default();
    let scenes = [
      make_scene(&fonts, 3),
      make_scene(&fonts, 0),
      make_scene(&fonts, 2),
    ];

    for fps in [1000, 1500, u32::MAX] {
      let timeline = Timeline::new(&scenes, fps).unwrap();
      let spans: Vec<_> = (0..timeline.len())
        .map(|index| timeline.span(index).unwrap())
        .map(|span| (span.scene, span.local_time_ms, span.duration_ms))
        .collect();

      assert_eq!(
        spans,
        [(0, 0, 1), (0, 1, 1), (0, 2, 1), (2, 0, 1), (2, 1, 1)],
        "{fps}"
      );
      assert!(timeline.span(timeline.len()).is_none());
    }
  }

  #[test]
  fn a_timeline_of_too_many_frames_errors() {
    let fonts = Fonts::default();
    let frames =
      |scenes: &[SequentialScene], fps| Timeline::new(scenes, fps).map(|line| line.len());

    assert_eq!(
      frames(&[make_scene(&fonts, MAX_FRAMES as u32)], 1000).unwrap(),
      MAX_FRAMES as u32
    );
    for scenes in [
      vec![make_scene(&fonts, MAX_FRAMES as u32 + 1)],
      vec![make_scene(&fonts, u32::MAX); 3],
    ] {
      assert!(matches!(
        frames(&scenes, 1000),
        Err(crate::Error::TooManyAnimationFrames { .. })
      ));
    }
  }

  #[test]
  fn a_viewport_past_the_pixel_budget_errors() {
    let fonts = Fonts::default();
    let render_at = |size: (u32, u32)| {
      render(
        RenderOptions::builder()
          .fonts(&fonts)
          .viewport(Viewport::new(size))
          .node(Node::container([]))
          .build(),
      )
    };

    // The row byte length of the first, width * 4, overflows u32.
    for size in [(2_000_000_000, 1), (8193, 8192)] {
      assert!(matches!(
        render_at(size),
        Err(crate::Error::InvalidViewport)
      ));
    }
    assert_eq!(render_at((100, 100)).unwrap().dimensions(), (100, 100));
  }

  #[test]
  fn write_animation_streams_the_same_bytes_as_render_then_encode() -> crate::Result<()> {
    use std::borrow::Cow;

    use crate::{
      AnimatedGifOptions, AnimatedPngOptions, AnimatedWebpOptions, AnimationFormat,
      write_animated_gif, write_animated_png, write_animated_webp, write_animation,
    };

    let fonts = Fonts::default();
    let scenes = [make_scene(&fonts, 100), make_scene(&fonts, 100)];
    let frames = render_animation(&scenes, 30, &Warnings::empty())?;
    let owned = || Cow::Owned(frames.clone());
    let [mut gif, mut apng, mut webp] = [const { Vec::new() }; 3];

    assert!(!frames.is_empty());
    write_animated_gif(owned(), &mut gif, AnimatedGifOptions::default())?;
    write_animated_png(&frames, &mut apng, AnimatedPngOptions::default())?;
    write_animated_webp(owned(), &mut webp, AnimatedWebpOptions::default())?;

    for (name, eager, format) in [
      (
        "gif",
        gif,
        AnimationFormat::Gif(AnimatedGifOptions::default()),
      ),
      (
        "apng",
        apng,
        AnimationFormat::Apng(AnimatedPngOptions::default()),
      ),
      (
        "webp",
        webp,
        AnimationFormat::WebP(AnimatedWebpOptions::default()),
      ),
    ] {
      let mut streamed = Vec::new();

      write_animation(&scenes, 30, format, &mut streamed, &Warnings::empty())?;
      assert_eq!(eager, streamed, "{name}");
    }

    Ok(())
  }

  #[test]
  fn write_animation_rejects_frame_rate_above_format_cap() {
    use crate::{AnimatedGifOptions, AnimatedWebpOptions, AnimationFormat, Error, write_animation};

    let fonts = Fonts::default();
    let scenes = [make_scene(&fonts, 100)];
    let webp = || AnimationFormat::WebP(AnimatedWebpOptions::default());
    let gif = AnimationFormat::Gif(AnimatedGifOptions::default());

    for (fps, format, cap) in [(91, webp(), 90), (51, gif, 50)] {
      let mut sink = Vec::new();
      let result = write_animation(&scenes, fps, format, &mut sink, &Warnings::empty());

      assert!(matches!(
        result,
        Err(Error::AnimationFrameRateTooHigh { fps: rejected, max_fps })
          if rejected == fps && max_fps == cap
      ));
      assert!(sink.is_empty(), "cap must reject before writing bytes");
    }

    let mut sink = Vec::new();

    write_animation(&scenes, 90, webp(), &mut sink, &Warnings::empty()).unwrap();
    assert!(!sink.is_empty());
  }

  #[test]
  fn measure_layout_supports_structured_keyframes() {
    let fonts = Fonts::default();
    let node = Node::container([]).with_tag_name("div").with_style(
      Style::default()
        .with(StyleDeclaration::width(Px(100.0)))
        .with(StyleDeclaration::animation_name(
          [Some("grow".to_string())].into(),
        ))
        .with(StyleDeclaration::animation_duration(
          [AnimationTime::from_milliseconds(1000.0)].into(),
        ))
        .with(StyleDeclaration::animation_timing_function(
          [AnimationTimingFunction::Linear].into(),
        ))
        .with(StyleDeclaration::animation_fill_mode(
          [AnimationFillMode::Both].into(),
        )),
    );

    let options = RenderOptions::builder()
      .fonts(&fonts)
      .viewport(Viewport::new((200, 100)))
      .node(node)
      .stylesheet(
        StyleSheet::from(vec![KeyframesRule {
          name: "grow".to_string(),
          keyframes: vec![
            KeyframeRule::builder()
              .offsets([0.0])
              .declarations(
                Style::default()
                  .with(StyleDeclaration::width(Px(100.0)))
                  .into(),
              )
              .build(),
            KeyframeRule::builder()
              .offsets([1.0])
              .declarations(
                Style::default()
                  .with(StyleDeclaration::width(Px(200.0)))
                  .into(),
              )
              .build(),
          ],
          media_queries: Vec::new(),
        }])
        .into(),
      )
      .time_ms(500)
      .build();

    let layout = measure(options).unwrap();

    assert_eq!(layout.width, 150.0);
  }

  #[test]
  fn measure_resolves_absolute_against_relative_skipping_static() {
    // root(relative) > mid(static, offset by margin) > abs(absolute).
    // The absolute's containing block is the relative root, not the static
    // middle, so its transform must resolve against the root's origin (0, 0)
    // plus its own insets — independent of the static middle's offset.
    let fonts = Fonts::default();
    let abs = Node::container([]).with_style(
      Style::default()
        .with(StyleDeclaration::position(Position::Absolute))
        .with(StyleDeclaration::left(Px(40.0)))
        .with(StyleDeclaration::top(Px(30.0)))
        .with(StyleDeclaration::width(Px(10.0)))
        .with(StyleDeclaration::height(Px(10.0))),
    );
    let mid = Node::container([abs]).with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Block))
        .with(StyleDeclaration::position(Position::Static))
        .with(StyleDeclaration::margin_left(Px(50.0)))
        .with(StyleDeclaration::margin_top(Px(50.0)))
        .with(StyleDeclaration::width(Px(100.0)))
        .with(StyleDeclaration::height(Px(100.0))),
    );
    let root = Node::container([mid]).with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Block))
        .with(StyleDeclaration::position(Position::Relative))
        .with(StyleDeclaration::width(Px(200.0)))
        .with(StyleDeclaration::height(Px(200.0))),
    );

    let options = RenderOptions::builder()
      .fonts(&fonts)
      .viewport(Viewport::new((200, 200)))
      .node(root)
      .build();

    let layout = measure(options).unwrap();
    let mid_node = &layout.children[0];
    let abs_node = &mid_node.children[0];

    // mid (static, in-flow) carries the margin offset; abs (absolute) resolves
    // against the relative root, so it sits at its own insets, not mid's offset.
    assert_eq!((mid_node.transform[4], mid_node.transform[5]), (50.0, 50.0));
    assert_eq!((abs_node.transform[4], abs_node.transform[5]), (40.0, 30.0));
  }

  #[test]
  fn absolute_positioned_children_paint_over_in_flow_background() {
    // CSS 2.1 paint order requires positioned descendants with z-index:auto/0
    // to paint above in-flow non-positioned descendants in the same stacking context.
    // Ref: https://www.w3.org/TR/CSS22/zindex.html#painting-order
    let node = Node::container([Node::container([]).with_style(
      Style::default()
        .with(StyleDeclaration::position(Position::Absolute))
        .with(StyleDeclaration::left(Length::Px(0.0)))
        .with(StyleDeclaration::top(Length::Px(0.0)))
        .with(StyleDeclaration::width(Length::Px(128.0)))
        .with(StyleDeclaration::height(Length::Px(128.0)))
        .with(StyleDeclaration::background_color(ColorInput::from(
          Color::from_rgb(0xff0000),
        ))),
    )])
    .with_style(
      Style::default()
        .with(StyleDeclaration::position(Position::Relative))
        .with(StyleDeclaration::width(Length::Px(256.0)))
        .with(StyleDeclaration::height(Length::Px(256.0)))
        .with(StyleDeclaration::background_color(ColorInput::from(
          Color::from_rgb(0x0b1020),
        ))),
    );
    let fonts = Fonts::default();
    let options = RenderOptions::builder()
      .fonts(&fonts)
      .viewport(Viewport::new((256, 256)))
      .node(node.clone())
      .build();
    let measured = measure(options.clone()).unwrap();
    assert_eq!(measured.children.len(), 1);
    assert_eq!(measured.children[0].width, 128.0);
    assert_eq!(measured.children[0].height, 128.0);

    let rendered = render(options).unwrap();

    let top_left = rendered.get_pixel(10, 10);
    let bottom_right = rendered.get_pixel(220, 220);

    assert_eq!(top_left, &[255, 0, 0, 255]);
    assert_eq!(bottom_right, &[11, 16, 32, 255]);
  }

  #[test]
  fn timeline_offsets_scene_frames_by_options_time_ms() {
    let fonts = Fonts::default();
    let mut options = RenderOptions::builder()
      .viewport(Viewport::new((4, 4)))
      .fonts(&fonts)
      .node(Node::container([]))
      .build();
    options.time_ms = 500;
    let scenes = [SequentialScene::builder()
      .options(options)
      .duration_ms(1000)
      .build()];
    let timeline = Timeline::new(&scenes, 10).unwrap();

    assert_eq!(timeline.at(0), Some((0, 500)));
    assert_eq!(timeline.at(300), Some((0, 800)));
    assert_eq!(timeline.span(0).unwrap().local_time_ms, 500);
    assert_eq!(timeline.span(3).unwrap().local_time_ms, 800);
  }
}
