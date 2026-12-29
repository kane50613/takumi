use std::{collections::HashMap, mem, rc::Rc, sync::Arc};

use takumi_core::diagnostics::{Warning, Warnings};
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
    omissions,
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
    self.context_with_warnings(&Warnings::log())
  }
  fn context_with_warnings(&mut self, warnings: &Warnings) -> RenderContext {
    let images = Rc::new(mem::take(&mut self.images));

    self.render_context(self.fonts_snapshot(), images, self.time_ms, warnings)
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
    warnings: &Warnings,
  ) -> RenderContext {
    RenderContext::builder()
      .warnings(warnings.clone())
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
  measure_with_warnings(options, &Warnings::log())
}
/// Like [`measure`], reporting to the current binding call.
#[doc(hidden)]
pub fn measure_with_warnings<'g>(
  mut options: RenderOptions<'g>,
  warnings: &Warnings,
) -> Result<MeasuredNode> {
  let render_context = options.context_with_warnings(warnings);
  let root = RenderNode::from_node(&render_context, options.node);
  let layout_results = LayoutResults::compute_document(&root, options.viewport.into());

  MeasuredNode::of(&root, &layout_results)
}

/// The characters of a node's text that no registered font it can use draws, each once. They
/// render as the font's missing-glyph box.
pub fn uncovered_characters<'g>(mut options: RenderOptions<'g>) -> Result<Vec<char>> {
  let render_context = options.take_render_context();
  let root = RenderNode::from_node(&render_context, options.node);

  Ok(
    Scene::lay_out(root, options.viewport, false)?
      .view()
      .uncovered_characters(),
  )
}

/// What a node needs before it renders: the images it looks up by URL and the pending fonts its text loads.
pub fn needs(options: RenderOptions<'_>) -> RenderNeeds {
  needs_with_warnings(options, &Warnings::log())
}
/// Like [`needs`], reporting to the current binding call.
#[doc(hidden)]
pub fn needs_with_warnings(mut options: RenderOptions<'_>, warnings: &Warnings) -> RenderNeeds {
  let render_context = options.context_with_warnings(warnings);

  RenderNode::from_node(&render_context, options.node).needs()
}

/// Renders a node to an image.
pub fn render<'g>(options: RenderOptions<'g>) -> Result<Bitmap> {
  render_with_warnings(options, &Warnings::log())
}
/// Like [`render`], reporting to the current binding call.
#[doc(hidden)]
pub fn render_with_warnings<'g>(
  mut options: RenderOptions<'g>,
  warnings: &Warnings,
) -> Result<Bitmap> {
  let render_context = options.context_with_warnings(warnings);

  render_with_context(&render_context, options.node, options.viewport)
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

  omissions::report(&root);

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

/// Rasterizes `node` under a [`RenderContext`] frames share.
fn render_with_context(
  render_context: &RenderContext,
  node: Node,
  viewport: Viewport,
) -> Result<Bitmap> {
  let root = RenderNode::from_node(render_context, node);

  omissions::report(&root);

  let scene = Scene::lay_out(root, viewport, true)?;

  render_scene(&scene)
}

/// A scene with the state its frames share built once.
pub(crate) struct PreparedScene<'a, 'g> {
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

  fn render_at_time(&self, time_ms: u64, warnings: &Warnings) -> Result<Sample> {
    let options = &self.scene.options;
    let render_context =
      options.render_context(self.fonts.clone(), self.images.clone(), time_ms, warnings);
    let image = render_with_context(&render_context, options.node.clone(), options.viewport)?;

    Ok(Sample {
      image,
      valid_until_ms: render_context.valid_until_ms(),
    })
  }
}

/// Precomputes the per-frame-invariant state for every scene in a timeline.
pub(crate) fn prepare_scenes<'a, 'g>(
  scenes: &'a [SequentialScene<'g>],
) -> Vec<PreparedScene<'a, 'g>> {
  scenes.iter().map(PreparedScene::new).collect()
}

/// A frame's scene, the time into it, and how long it shows. Computed from the timeline and
/// frame rate without rendering any pixels.
#[derive(Clone, Copy)]
pub(crate) struct FrameSpan {
  scene: usize,
  local_time_ms: u64,
  duration_ms: u32,
}

/// The frame schedule for a timeline at a fixed frame rate: one [`FrameSpan`] per
/// visible frame, dropping any that round to a zero-millisecond duration.
pub(crate) fn frame_spans<'g>(scenes: &[SequentialScene<'g>], fps: u32) -> Vec<FrameSpan> {
  if scenes.is_empty() || fps == 0 {
    return Vec::new();
  }

  let total_duration_ms = total_sequence_duration(scenes);
  if total_duration_ms == 0 {
    return Vec::new();
  }

  let frame_count = total_duration_ms
    .saturating_mul(u64::from(fps))
    .div_ceil(1000);

  (0..frame_count)
    .filter_map(|frame_index| {
      let start_ms = frame_index * 1000 / u64::from(fps);
      let end_ms = ((frame_index + 1) * 1000 / u64::from(fps)).min(total_duration_ms);
      let duration_ms = end_ms.saturating_sub(start_ms);
      if duration_ms == 0 {
        return None;
      }

      let (scene, local_time_ms) =
        resolve_at_time(scenes.len(), |index| scenes[index].duration_ms, start_ms)?;

      Some(FrameSpan {
        scene,
        local_time_ms,
        duration_ms: duration_ms as u32,
      })
    })
    .collect()
}

/// A painted scene and the time into it at which it can paint differently.
pub(crate) struct Sample {
  image: Bitmap,
  valid_until_ms: u64,
}

impl Sample {
  /// The frame of `span` showing this sample.
  pub(crate) fn into_frame(self, span: FrameSpan) -> AnimationFrame {
    AnimationFrame::new(self.image, span.duration_ms)
  }
}

/// The last painted sample, shown again while its scene paints the same.
#[derive(Default)]
pub(crate) struct HeldSample(Option<(usize, Sample)>);

impl HeldSample {
  /// The frame of `span`, if the held sample still paints it.
  pub(crate) fn frame(&self, span: FrameSpan) -> Option<AnimationFrame> {
    let (scene, sample) = self.0.as_ref()?;

    (*scene == span.scene && span.local_time_ms < sample.valid_until_ms)
      .then(|| AnimationFrame::new(sample.image.clone(), span.duration_ms))
  }

  /// The frame of the `sample` painted for `span`, held if it also paints `next`, which saves a copy
  /// of the pixels where it does not.
  pub(crate) fn keep(
    &mut self,
    span: FrameSpan,
    sample: Sample,
    next: Option<&FrameSpan>,
  ) -> AnimationFrame {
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

/// Renders the scene of the given [`FrameSpan`] at its time.
pub(crate) fn render_span(
  prepared: &[PreparedScene<'_, '_>],
  span: FrameSpan,
) -> (Result<Sample>, Vec<Warning>) {
  Warnings::collect(|warnings| prepared[span.scene].render_at_time(span.local_time_ms, warnings))
}

/// The frames of `spans` in order, painting only where one can differ from the last painted.
pub(crate) fn sequential_frames<'a>(
  scenes: &'a [SequentialScene<'_>],
  spans: &'a [FrameSpan],
  warnings: &'a Warnings,
) -> impl Iterator<Item = Result<AnimationFrame>> + 'a {
  let prepared = prepare_scenes(scenes);
  let mut held = HeldSample::default();

  spans.iter().enumerate().map(move |(index, &span)| {
    if let Some(frame) = held.frame(span) {
      return Ok(frame);
    }

    let (sample, frame) = render_span(&prepared, span);
    warnings.replay(&frame);
    let sample = sample?;

    Ok(held.keep(span, sample, spans.get(index + 1)))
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
  sequential_frames(scenes, &frame_spans(scenes, fps), &Warnings::log()).collect()
}

fn total_sequence_duration<'g>(scenes: &[SequentialScene<'g>]) -> u64 {
  scenes
    .iter()
    .map(|scene| u64::from(scene.duration_ms))
    .sum::<u64>()
}

/// The scene active at `time_ms` and the time into it, clamped to the last scene.
fn resolve_at_time(
  count: usize,
  duration_ms: impl Fn(usize) -> u32,
  time_ms: u64,
) -> Option<(usize, u64)> {
  if count == 0 {
    return None;
  }

  let total_ms = (0..count)
    .map(|index| u64::from(duration_ms(index)))
    .sum::<u64>();
  let clamped_time_ms = time_ms.min(total_ms.saturating_sub(1));
  let mut elapsed_ms = 0_u64;

  for index in 0..count {
    let next_elapsed_ms = elapsed_ms + u64::from(duration_ms(index));
    if clamped_time_ms < next_elapsed_ms {
      return Some((index, clamped_time_ms - elapsed_ms));
    }
    elapsed_ms = next_elapsed_ms;
  }

  let last = count - 1;
  Some((last, u64::from(duration_ms(last).saturating_sub(1))))
}

#[cfg(test)]
mod tests {

  use takumi_core::{
    Cache,
    diagnostics::{Warning, Warnings},
  };

  use super::{
    RenderOptions, SequentialScene, frame_spans, render, render_animation, resolve_at_time,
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
    resolve_at_time(scenes.len(), |index| scenes[index].duration_ms, time_ms)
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
    let spans = frame_spans(scenes, 20);

    Warnings::collect(|warnings| {
      for frame in sequential_frames(scenes, &spans, warnings) {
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
    let frames = render_animation(&scenes, 50).unwrap();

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
      AnimatedGifOptions, AnimatedPngOptions, AnimatedWebpOptions, AnimationFormat,
      write_animated_gif, write_animated_png, write_animated_webp, write_animation,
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
