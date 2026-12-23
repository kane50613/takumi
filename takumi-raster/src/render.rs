#[cfg(feature = "rayon")]
use rayon::prelude::*;
#[cfg(feature = "rayon")]
use std::iter::once;
use std::{collections::HashMap, iter::from_fn, mem, rc::Rc, sync::Arc};
#[cfg(feature = "rayon")]
use takumi_core::diagnostics;

pub use takumi_core::layout::{
  measure::{MeasuredNode, MeasuredTextRun},
  needs::RenderNeeds,
};
#[cfg(feature = "pages")]
use takumi_core::{
  layout::page_sizes::PageSizer,
  page_stream::{PageStream, SETTLED_PAGES, Settle, Settled},
};
use takumi_core::{
  scene::Scene,
  style::{ComputedStyle, Lang},
};
use typed_builder::TypedBuilder;

#[cfg(feature = "pages")]
use crate::stacking_context::ScenePaint;

use crate::{
  AnimationFrame, Bitmap, Canvas, DitheringAlgorithm, Error, Fonts, RenderContext, Result,
  layout::{
    inline::GraphemeImages,
    node::Node,
    tree::{LayoutResults, RenderNode},
  },
  resources::{cache::Cache, font::FontsSnapshot, image::ImageSource},
  stacking_context::paint_scene,
  style::{FontFamily, SizingContext, StyleSheet},
  viewport::Viewport,
};

#[derive(Clone, TypedBuilder)]
/// Options for rendering a node, built with [`RenderOptions::builder`].
pub struct RenderOptions<'g> {
  /// The viewport to render the node in.
  pub(crate) viewport: Viewport,
  /// The font context.
  pub(crate) fonts: &'g Fonts,
  /// The node to render.
  pub(crate) node: Node,
  /// Whether to draw debug borders.
  #[builder(default = false)]
  pub(crate) draw_debug_border: bool,
  /// Pre-decoded images keyed by `src`, resolved when a node references that URL.
  #[builder(default)]
  pub(crate) images: HashMap<Arc<str>, ImageSource>,
  /// The image `src` each grapheme cluster draws as.
  #[builder(default)]
  pub(crate) grapheme_images: GraphemeImages,
  /// What the render keeps for the renders after it, [`Cache::shared`] unless it has its own.
  #[builder(
    via_mutators(init = Cache::shared()),
    mutators(
      /// Keeps what the render reuses in `cache` instead of [`Cache::shared`].
      pub fn cache(&mut self, cache: Cache) {
        self.cache = cache;
      }
    )
  )]
  pub(crate) cache: Cache,
  /// CSS stylesheets to apply before layout/rendering.
  #[builder(default)]
  pub(crate) stylesheet: Arc<StyleSheet>,
  /// Global animation time in milliseconds.
  #[builder(default = 0)]
  pub(crate) time_ms: u64,
  /// Dithers gradient fills before they quantize to 8-bit.
  #[builder(default)]
  pub(crate) dithering: DitheringAlgorithm,
  /// Per-render font fallback chain (family names in order). `None` uses all
  /// registered families in registration order.
  #[builder(default)]
  pub(crate) font_families: Option<FontFamily>,
  /// Default BCP-47 language tag applied to the root, inherited by nodes without
  /// their own `lang`. Drives locale-aware shaping and line-breaking.
  #[builder(default)]
  pub(crate) lang: Option<Lang>,
}

impl<'g> RenderOptions<'g> {
  /// Returns a reference to the viewport.
  pub fn viewport(&self) -> &Viewport {
    &self.viewport
  }

  /// Returns a reference to the root node.
  pub fn node(&self) -> &Node {
    &self.node
  }

  /// Returns the font context.
  pub fn fonts(&self) -> &'g Fonts {
    self.fonts
  }

  /// Returns the CSS stylesheet applied before layout.
  pub fn stylesheet(&self) -> &Arc<StyleSheet> {
    &self.stylesheet
  }

  /// Returns the pre-decoded images keyed by `src`.
  pub fn images(&self) -> &HashMap<Arc<str>, ImageSource> {
    &self.images
  }

  /// Returns the image `src` each grapheme cluster draws as.
  pub fn grapheme_images(&self) -> &GraphemeImages {
    &self.grapheme_images
  }
}

#[derive(Clone, TypedBuilder)]
/// A single scene in a sequential animation timeline.
pub struct SequentialScene<'g> {
  /// Render options used when this scene is active.
  pub(crate) options: RenderOptions<'g>,
  /// Duration of this scene in milliseconds.
  pub(crate) duration_ms: u32,
}

impl RenderOptions<'_> {
  /// The render context a node lays out under, taking these options' images.
  pub fn take_render_context(&mut self) -> RenderContext {
    let images = Rc::new(mem::take(&mut self.images));

    self.render_context(self.fonts_snapshot(), images, self.time_ms)
  }

  /// The styled tree of these options' node, which [`render_tree`] draws and [`measure_tree`]
  /// measures.
  pub fn into_tree(mut self) -> RenderNode {
    let render_context = self.take_render_context();

    RenderNode::from_node(&render_context, self.node)
  }

  fn fonts_snapshot(&self) -> FontsSnapshot {
    self
      .fonts
      .snapshot_with_fallbacks(self.font_families.as_ref())
  }

  /// Builds the render context for these options at `time_ms`, from a font
  /// snapshot and image table the caller may share across frames.
  fn render_context(
    &self,
    fonts: FontsSnapshot,
    images: Rc<HashMap<Arc<str>, ImageSource>>,
    time_ms: u64,
  ) -> RenderContext {
    RenderContext::builder()
      .fonts(fonts)
      .sizing(SizingContext::builder().viewport(self.viewport).build())
      .images(images)
      .grapheme_images(self.grapheme_images.clone())
      .cache(self.cache.clone())
      .stylesheet(self.stylesheet.clone())
      .time_ms(time_ms)
      .draw_debug_border(self.draw_debug_border)
      .dither_gradients(self.dithering != DitheringAlgorithm::None)
      .style(Box::new(ComputedStyle::root(
        self.lang,
        self.font_families.clone(),
      )))
      .build()
  }
}

/// Measures the layout of a node.
pub fn measure<'g>(options: RenderOptions<'g>) -> Result<MeasuredNode> {
  let viewport = options.viewport;

  measure_tree(&options.into_tree(), viewport)
}

/// Measures the layout of `root` in `viewport`.
pub fn measure_tree(root: &RenderNode, viewport: Viewport) -> Result<MeasuredNode> {
  let layout_results = LayoutResults::compute_document(root, viewport.into());

  MeasuredNode::of(root, &layout_results)
}

/// The characters of a node's text that no registered font it can use draws, each once. They
/// render as the font's missing-glyph box.
pub fn uncovered_characters<'g>(options: RenderOptions<'g>) -> Result<Vec<char>> {
  let viewport = options.viewport;

  Ok(
    Scene::lay_out(options.into_tree(), viewport, false)?
      .view()
      .uncovered_characters(),
  )
}

/// What a node needs before it renders: the images it looks up by URL and the pending fonts its text loads.
pub fn needs(options: RenderOptions<'_>) -> RenderNeeds {
  options.into_tree().needs()
}

/// Renders a node to an image.
pub fn render<'g>(options: RenderOptions<'g>) -> Result<Bitmap> {
  let viewport = options.viewport;

  render_tree(options.into_tree(), viewport)
}

/// Renders a styled tree to an image the size of `viewport`.
pub fn render_tree(root: RenderNode, viewport: Viewport) -> Result<Bitmap> {
  render_scene(&Scene::lay_out(root, viewport, true)?)
}

/// Paints a laid-out scene to an image the size of `scene.size`.
pub fn render_scene(scene: &Scene) -> Result<Bitmap> {
  let size = scene.size.map(|length| length.round() as u32);

  if size.width == 0 || size.height == 0 {
    return Err(Error::InvalidViewport);
  }

  let mut canvas =
    Canvas::try_new(size, scene.root.context.cache().clone()).ok_or(Error::InvalidViewport)?;

  paint_scene(scene, &mut canvas)?;
  canvas.into_inner()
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
  mut options: RenderOptions<'g>,
  pages: PageSizer,
  max_pages: usize,
  settle: Settle<'_>,
  mut page: impl FnMut(Bitmap) -> Result<()>,
) -> Result<()> {
  let render_context = options.take_render_context();
  let root = RenderNode::from_node(&render_context, options.node);
  let mut stream = PageStream::new(&root, pages, max_pages);

  loop {
    let Settled { pages, laid } = stream.advance(settle)?;

    for index in pages {
      let scene = stream.window(index)?;
      let sizes = stream.sizes();
      let size = sizes.size(index).map(|length| length.round() as u32);
      let origin = sizes.origin(index).map(|length| length.round() as i32);
      let mut canvas = Canvas::try_new(size, scene.view().root.context.cache().clone())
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

/// A scene with the state its frames share built once.
struct PreparedScene<'a, 'g> {
  scene: &'a SequentialScene<'g>,
  fonts: FontsSnapshot,
  images: Rc<HashMap<Arc<str>, ImageSource>>,
}

impl<'a, 'g> PreparedScene<'a, 'g> {
  fn new(scene: &'a SequentialScene<'g>) -> Self {
    Self {
      fonts: scene.options.fonts_snapshot(),
      images: Rc::new(scene.options.images.clone()),
      scene,
    }
  }

  fn render_at_time(&self, time_ms: u64) -> Result<Sample> {
    let options = &self.scene.options;
    let context = options.render_context(self.fonts.clone(), self.images.clone(), time_ms);
    let image = render_tree(
      RenderNode::from_node(&context, options.node.clone()),
      options.viewport,
    )?;

    Ok(Sample {
      image,
      valid_until_ms: context.valid_until_ms(),
    })
  }
}

#[derive(Clone)]
struct Sample {
  image: Bitmap,
  valid_until_ms: u64,
}

/// The active scene for successive samples in playback order.
#[derive(Default)]
struct SceneCursor {
  index: usize,
  start_ms: u64,
}

impl SceneCursor {
  fn advance(&mut self, scenes: &[SequentialScene<'_>], time_ms: u64) -> Option<(usize, u64)> {
    while let Some(scene) = scenes.get(self.index) {
      let duration = u64::from(scene.duration_ms);
      let elapsed = time_ms - self.start_ms;

      if elapsed < duration || self.index + 1 == scenes.len() {
        return Some((self.index, elapsed.min(duration.saturating_sub(1))));
      }

      self.index += 1;
      self.start_ms += duration;
    }

    None
  }
}

#[derive(Clone, Copy)]
struct FrameSpan {
  scene: usize,
  local_ms: u64,
  duration_ms: u32,
}

/// Only one sample per millisecond can have a nonzero duration.
fn frame_spans<'a>(
  scenes: &'a [SequentialScene<'_>],
  fps: u32,
) -> impl Iterator<Item = FrameSpan> + 'a {
  let total_ms = scenes
    .iter()
    .map(|scene| u64::from(scene.duration_ms))
    .sum::<u64>();
  let fps = u64::from(fps.min(1000));
  let frame_count = total_ms.saturating_mul(fps).div_ceil(1000);
  let mut cursor = SceneCursor::default();

  (0..frame_count).filter_map(move |frame| {
    let start_ms = frame * 1000 / fps;
    let end_ms = ((frame + 1) * 1000 / fps).min(total_ms);
    let (scene, local_ms) = cursor.advance(scenes, start_ms)?;

    Some(FrameSpan {
      scene,
      local_ms,
      duration_ms: (end_ms - start_ms) as u32,
    })
  })
}

#[cfg(feature = "rayon")]
pub(crate) fn frame_batch_len() -> usize {
  rayon::current_num_threads().max(1)
}

#[derive(Default)]
struct HeldScene {
  sample: Option<(usize, Sample)>,
}

#[cfg(feature = "rayon")]
struct PaintedSample {
  span: FrameSpan,
  sample: Result<Sample>,
  warnings: Vec<diagnostics::Warning>,
}

impl HeldScene {
  fn get(&self, span: FrameSpan) -> Option<AnimationFrame> {
    let (scene, sample) = self.sample.as_ref()?;

    (*scene == span.scene && span.local_ms < sample.valid_until_ms)
      .then(|| AnimationFrame::new(sample.image.clone(), span.duration_ms))
  }

  #[cfg(feature = "rayon")]
  fn receive(&mut self, painted: PaintedSample) -> Result<AnimationFrame> {
    if let Some(frame) = self.get(painted.span) {
      return Ok(frame);
    }

    // Diagnostics are thread-local. Only a sample the caller consumes can issue warnings.
    for warning in painted.warnings {
      diagnostics::warn(warning);
    }
    self.finish(painted.span, painted.sample)
  }

  fn finish(&mut self, span: FrameSpan, sample: Result<Sample>) -> Result<AnimationFrame> {
    let sample = sample?;

    self.sample = (sample.valid_until_ms > 0).then(|| (span.scene, sample.clone()));

    Ok(AnimationFrame::new(sample.image, span.duration_ms))
  }
}

/// Streams samples in playback order, reusing the image until the first change in the scene.
pub(crate) fn animation_frames<'a>(
  scenes: &'a [SequentialScene<'_>],
  fps: u32,
) -> impl Iterator<Item = Result<AnimationFrame>> + 'a {
  let mut spans = frame_spans(scenes, fps);
  let mut held = HeldScene::default();
  #[cfg(feature = "rayon")]
  let mut ready = Vec::new().into_iter();
  #[cfg(not(feature = "rayon"))]
  let mut prepared: Option<(usize, PreparedScene<'_, '_>)> = None;

  from_fn(move || {
    #[cfg(feature = "rayon")]
    if let Some(painted) = ready.next() {
      return Some(held.receive(painted));
    }

    let span = spans.next()?;

    if let Some(frame) = held.get(span) {
      return Some(Ok(frame));
    }

    #[cfg(feature = "rayon")]
    {
      let batch: Vec<_> = once(span)
        .chain(spans.by_ref())
        .take(frame_batch_len())
        .collect();

      ready = batch
        .into_par_iter()
        .map(|span| {
          let (sample, warnings) = diagnostics::collect(|| {
            PreparedScene::new(&scenes[span.scene]).render_at_time(span.local_ms)
          });
          PaintedSample {
            span,
            sample,
            warnings,
          }
        })
        .collect::<Vec<_>>()
        .into_iter();
      Some(held.receive(ready.next()?))
    }
    #[cfg(not(feature = "rayon"))]
    {
      if prepared
        .as_ref()
        .is_some_and(|(index, _)| *index != span.scene)
      {
        prepared = None;
      }

      let (_, scene) =
        prepared.get_or_insert_with(|| (span.scene, PreparedScene::new(&scenes[span.scene])));

      Some(held.finish(span, scene.render_at_time(span.local_ms)))
    }
  })
}

/// Renders all frames for a sequential animation timeline at a fixed frame rate.
///
/// Holds every frame in memory. To bound memory, stream straight into an encoder
/// with [`write_animation`](crate::write_animation) instead.
pub fn render_animation<'g>(
  scenes: &[SequentialScene<'g>],
  fps: u32,
) -> Result<Vec<AnimationFrame>> {
  animation_frames(scenes, fps).collect()
}

#[cfg(test)]
mod tests {
  use takumi_core::{
    diagnostics::{self, Warning},
    style::FontFamily,
  };

  use super::{RenderOptions, SceneCursor, SequentialScene, render, render_animation};
  use crate::{
    AnimatedPngOptions, AnimationFrame, Bitmap, Fonts,
    layout::node::Node,
    measure,
    resources::image::ImageSource,
    style::{
      AnimationFillMode, AnimationTime, AnimationTimingFunction, Color, ColorInput, Display,
      FromCssStr, KeyframeRule, KeyframesRule, Length, Length::Px, Position, Style,
      StyleDeclaration, StyleSheet,
    },
    viewport::Viewport,
    write_animated_png,
  };

  fn resolve_scene_at_time<'a, 'g>(
    scenes: &'a [SequentialScene<'g>],
    time_ms: u64,
  ) -> Option<(&'a SequentialScene<'g>, u64)> {
    SceneCursor::default()
      .advance(scenes, time_ms)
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

    let plain = render_animation(&scene(crate::DitheringAlgorithm::None), 10).unwrap();
    let dithered = render_animation(&scene(crate::DitheringAlgorithm::OrderedBayer), 10).unwrap();

    assert_ne!(
      plain[0].image.as_raw(),
      dithered[0].image.as_raw(),
      "the dithering option must reach animation frames"
    );
  }

  #[test]
  fn resolve_scene_at_time_uses_cumulative_durations() {
    let fonts = Fonts::default();
    let scenes = vec![make_scene(&fonts, 100), make_scene(&fonts, 200)];

    let scene = resolve_scene_at_time(&scenes, 50);
    assert!(scene.is_some());
    let local_time = scene.map_or(0, |(_, local_time)| local_time);
    assert_eq!(local_time, 50);

    let scene = resolve_scene_at_time(&scenes, 150);
    assert!(scene.is_some());
    let local_time = scene.map_or(0, |(_, local_time)| local_time);
    assert_eq!(local_time, 50);
  }

  #[test]
  fn resolve_scene_at_time_clamps_to_last_scene() {
    let fonts = Fonts::default();
    let scenes = vec![make_scene(&fonts, 100), make_scene(&fonts, 200)];

    let scene = resolve_scene_at_time(&scenes, 500);
    assert!(scene.is_some());
    let local_time = scene.map_or(0, |(_, local_time)| local_time);
    assert_eq!(local_time, 199);
  }

  #[test]
  fn render_sequence_animation_returns_no_frames_for_zero_duration_timelines() {
    let fonts = Fonts::default();
    let scenes = vec![make_scene(&fonts, 0)];

    let frames_result = render_animation(&scenes, 30);
    assert!(frames_result.is_ok());
    let frames = frames_result.unwrap_or_default();

    assert!(frames.is_empty());
  }

  #[test]
  fn oversized_viewport_errors_instead_of_silent_1x1() {
    let fonts = Fonts::default();
    // A width whose row byte length (width * 4) overflows u32, so the backing
    // pixmap cannot allocate.
    let options = RenderOptions::builder()
      .fonts(&fonts)
      .viewport(Viewport::new((2_000_000_000, 1)))
      .node(Node::container([]))
      .build();

    assert!(matches!(
      render(options),
      Err(crate::Error::InvalidViewport)
    ));
  }

  #[test]
  fn viewport_over_pixel_budget_errors_before_allocating() {
    let fonts = Fonts::default();
    let options = RenderOptions::builder()
      .fonts(&fonts)
      .viewport(Viewport::new((8193, 8192)))
      .node(Node::container([]))
      .build();

    assert!(matches!(
      render(options),
      Err(crate::Error::InvalidViewport)
    ));
  }

  #[test]
  fn ordinary_viewport_still_renders() {
    let fonts = Fonts::default();
    let options = RenderOptions::builder()
      .fonts(&fonts)
      .viewport(Viewport::new((100, 100)))
      .node(Node::container([]))
      .build();

    let bitmap = render(options).unwrap();
    assert_eq!((bitmap.width(), bitmap.height()), (100, 100));
  }

  #[test]
  fn write_animation_streams_the_same_bytes_as_render_then_encode() -> crate::Result<()> {
    use std::borrow::Cow;

    use crate::{
      AnimatedGifOptions, AnimatedWebpOptions, AnimationFormat, write_animated_gif,
      write_animated_webp, write_animation,
    };

    let fonts = Fonts::default();
    let scenes = vec![make_scene(&fonts, 100), make_scene(&fonts, 100)];
    let fps = 30;
    let frames = render_animation(&scenes, fps)?;
    assert!(!frames.is_empty());

    let mut eager = Vec::new();
    write_animated_gif(
      Cow::Owned(frames.clone()),
      &mut eager,
      AnimatedGifOptions::default(),
    )?;
    let mut streamed = Vec::new();
    write_animation(
      &scenes,
      fps,
      AnimationFormat::Gif(AnimatedGifOptions::default()),
      &mut streamed,
    )?;
    assert_eq!(eager, streamed, "gif");

    let mut eager = Vec::new();
    write_animated_png(&frames, &mut eager, AnimatedPngOptions::default())?;
    let mut streamed = Vec::new();
    write_animation(
      &scenes,
      fps,
      AnimationFormat::Apng(AnimatedPngOptions::default()),
      &mut streamed,
    )?;
    assert_eq!(eager, streamed, "apng");

    let mut eager = Vec::new();
    write_animated_webp(
      Cow::Owned(frames.clone()),
      &mut eager,
      AnimatedWebpOptions::default(),
    )?;
    let mut streamed = Vec::new();
    write_animation(
      &scenes,
      fps,
      AnimationFormat::WebP(AnimatedWebpOptions::default()),
      &mut streamed,
    )?;
    assert_eq!(eager, streamed, "webp");

    Ok(())
  }

  #[test]
  fn write_animation_rejects_frame_rate_above_format_cap() {
    use crate::{AnimatedGifOptions, AnimatedWebpOptions, AnimationFormat, Error, write_animation};

    let fonts = Fonts::default();
    let scenes = vec![make_scene(&fonts, 100)];

    let mut sink = Vec::new();
    let over_webp = write_animation(
      &scenes,
      91,
      AnimationFormat::WebP(AnimatedWebpOptions::default()),
      &mut sink,
    );
    assert!(matches!(
      over_webp,
      Err(Error::AnimationFrameRateTooHigh {
        fps: 91,
        max_fps: 90
      })
    ));
    assert!(sink.is_empty(), "cap must reject before writing bytes");

    let mut sink = Vec::new();
    let over_gif = write_animation(
      &scenes,
      51,
      AnimationFormat::Gif(AnimatedGifOptions::default()),
      &mut sink,
    );
    assert!(matches!(
      over_gif,
      Err(Error::AnimationFrameRateTooHigh {
        fps: 51,
        max_fps: 50
      })
    ));

    let mut sink = Vec::new();
    let at_cap = write_animation(
      &scenes,
      90,
      AnimationFormat::WebP(AnimatedWebpOptions::default()),
      &mut sink,
    );
    assert!(at_cap.is_ok());
    assert!(!sink.is_empty());
  }

  #[test]
  fn delayed_animation_keeps_sampling_after_identical_frames() {
    let fonts = Fonts::default();
    let mut animated = make_scene(&fonts, 400);

    animated.options.node = Node::container([]).with_tag_name("div");
    animated.options.stylesheet = StyleSheet::parse_list_loosy([
      "@keyframes tint { from { background-color: red } to { background-color: blue } }
       div { width: 10px; height: 10px; animation: tint 200ms linear 100ms both }"
        .to_owned(),
    ])
    .into();

    let scenes = [
      make_scene(&fonts, 41),
      make_scene(&fonts, 0),
      animated,
      make_scene(&fonts, 39),
    ];
    let frames = render_animation(&scenes, 50).unwrap();

    assert_eq!(frames.len(), 24);
    assert_eq!(frames[3].image.as_raw(), frames[6].image.as_raw());
    assert_ne!(frames[3].image.as_raw(), frames[18].image.as_raw());

    for (index, frame) in frames.iter().enumerate() {
      let start_ms = index as u64 * 20;
      let (scene, local_ms) = match start_ms {
        0..41 => (&scenes[0], start_ms),
        41..441 => (&scenes[2], start_ms - 41),
        _ => (&scenes[3], start_ms - 441),
      };
      let mut options = scene.options.clone();

      options.time_ms = local_ms;

      assert_eq!(frame.duration_ms, 20);
      assert_eq!(
        frame.image.as_raw(),
        render(options).unwrap().as_raw(),
        "frame {index}"
      );
    }
  }

  #[test]
  fn animation_warnings_reach_the_calling_thread() {
    let fonts = Fonts::default();
    let scenes = ["First", "Second"].map(|name| {
      let mut scene = make_scene(&fonts, 200);
      let family = FontFamily::from_css_str(name).unwrap();

      scene.options.node = Node::container([Node::text("a")])
        .with_style(Style::default().with(StyleDeclaration::font_family(family)));
      scene
    });

    let (result, warnings) = diagnostics::collect(|| render_animation(&scenes, 10));

    assert_eq!(result.unwrap().len(), 4);
    assert_eq!(
      warnings,
      ["First", "Second"].map(|family| Warning::UnresolvedFontFamily {
        family: family.into()
      })
    );
  }

  #[test]
  fn the_first_image_to_change_ends_a_hold_across_loops() {
    let fonts = Fonts::default();
    let image = |duration_ms| {
      let frames = [[255, 0, 0, 255], [0, 0, 255, 255]]
        .map(|color| AnimationFrame::new(Bitmap::from_pixel(4, 4, color), duration_ms));
      let mut bytes = Vec::new();

      write_animated_png(&frames, &mut bytes, AnimatedPngOptions::default()).unwrap();

      Node::image(ImageSource::from_bytes(&bytes).unwrap())
    };
    let mut scene = make_scene(&fonts, 500);

    scene.options.node = Node::container([image(100), image(60)])
      .with_style(Style::default().with(StyleDeclaration::display(Display::Flex)));

    let frames = render_animation(&[scene], 50).unwrap();

    assert_eq!(frames.len(), 25);
    for (index, pair) in frames.windows(2).enumerate() {
      let time_ms = (index + 1) * 20;
      let changed = time_ms.is_multiple_of(60) || time_ms.is_multiple_of(100);
      let before = pair[0].image.as_raw();
      let after = pair[1].image.as_raw();

      assert_eq!(before != after, changed, "{time_ms}ms");
      assert_eq!(before.as_ptr() != after.as_ptr(), changed, "{time_ms}ms");
    }
  }

  #[test]
  fn a_static_scene_shares_pixels_without_merging_frame_times() {
    let fonts = Fonts::default();
    let scene = make_scene(&fonts, 5000);
    let frames = render_animation(&[scene], 30).unwrap();

    assert_eq!(frames.len(), 150);
    assert_eq!(frames[148].duration_ms, 33);
    assert_eq!(frames[149].duration_ms, 34);
    for frame in &frames[1..] {
      assert_eq!(
        frame.image.as_raw().as_ptr(),
        frames[0].image.as_raw().as_ptr()
      );
    }
  }

  #[test]
  fn only_samples_with_a_nonzero_duration_produce_frames() {
    let fonts = Fonts::default();
    let scenes = [make_scene(&fonts, 7)];

    assert!(render_animation(&scenes, 0).unwrap().is_empty());

    for fps in [1000, 1001, 2400, 10_000] {
      let frames = render_animation(&scenes, fps).unwrap();

      assert_eq!(frames.len(), 7);
      assert!(frames.iter().all(|frame| frame.duration_ms == 1));
    }
  }

  #[test]
  fn render_sequence_animation_uses_per_frame_integer_durations() {
    let fonts = Fonts::default();
    let scenes = vec![make_scene(&fonts, 150)];

    let frames_result = render_animation(&scenes, 30);
    assert!(frames_result.is_ok());
    let frames = frames_result.unwrap_or_default();
    let durations = frames
      .iter()
      .map(|frame| frame.duration_ms)
      .collect::<Vec<_>>();

    assert_eq!(durations, vec![33, 33, 34, 33, 17]);
    assert_eq!(
      durations
        .iter()
        .map(|duration| u64::from(*duration))
        .sum::<u64>(),
      150
    );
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
}
