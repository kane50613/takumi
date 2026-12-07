use crate::pixmap::{Pixmap, PixmapMut};
use takumi_core::{
  geometry::{ComputedLayout as Layout, Placement, Point, Size},
  paint_chunk::{ChunkPart, ConversionContext, PaintChunk, PropertySink},
  paint_property::{ClipId, ClipKind, ClipNode, EffectId, EffectKind, EffectNode},
  painter::{OwnContent, TableDecorations, TextClip, paint_collapsed_borders},
  scene::{NodePaint, Scene, SceneBounds, SceneView},
};

use crate::{
  Backdrop, BlurType, BorderProperties, Canvas, CanvasDevice, CanvasSubcanvas, CanvasViewport,
  DeferredOutline, Error, NodeMask, RenderContext, Result, apply_filters_to_pixmap,
  blur_rgba_region_bytes, draw_debug_border, draw_table_box_shell,
  inline_drawing::draw_own_content,
  layout::tree::RenderNode,
  placement_overlap,
  style::{Affine, BlendMode, Filter, SizingContext, expand_filter_bounds},
  within_pixmap_pixel_budget,
};

/// Paints `scene` onto `canvas` chunk by chunk, entering each chunk's clips and effects.
pub(crate) fn paint_scene(scene: &Scene, canvas: &mut Canvas) -> Result<()> {
  ScenePaint::new(scene.view()).paint(canvas)
}

pub(crate) struct ScenePaint<'s> {
  scene: SceneView<'s>,
  chunks: Vec<PaintChunk<'s>>,
  owners: Vec<Option<&'s NodePaint>>,
}

impl<'s> ScenePaint<'s> {
  pub(crate) fn new(scene: SceneView<'s>) -> Self {
    let chunks = PaintChunk::in_paint_order(scene.contexts);
    let owners = PaintChunk::effect_owners(&chunks, scene.properties);

    Self {
      scene,
      chunks,
      owners,
    }
  }

  /// Paints the chunks reaching `canvas`'s viewport.
  pub(crate) fn paint(&self, canvas: &mut Canvas) -> Result<()> {
    let mut conversion = ConversionContext::new(self.scene.properties);
    let mut painter = ScenePainter {
      scene: self.scene,
      canvas,
      owners: &self.owners,
      effects: Vec::new(),
      error: None,
    };

    for chunk in &self.chunks {
      conversion.switch_to(chunk.state(), &mut painter);
      painter.paint(chunk);
    }

    conversion.finish(&mut painter);
    painter.error.map_or(Ok(()), Err)
  }
}

/// An effect group open on the canvas.
enum OpenEffect {
  Hidden,
  Group(Box<EffectGroup>),
}

struct SingleBlurPlan {
  radius: f32,
  full_placement: Placement,
  content_placement: Placement,
  visible_placement: Placement,
  parent_origin: Point<i32>,
}

struct EffectGroup {
  layer: CanvasSubcanvas,
  /// Keeps nested effects from sampling the already filtered backdrop.
  content_layer: Option<CanvasSubcanvas>,
  masks: usize,
  context: RenderContext,
  kind: EffectKind,
  filter_bounds: Option<SceneBounds>,
  single_blur: Option<SingleBlurPlan>,
}

/// Paints chunks and enters their clips and effects on one canvas.
struct ScenePainter<'s, 'c> {
  scene: SceneView<'s>,
  canvas: &'c mut Canvas,
  owners: &'c [Option<&'s NodePaint>],
  effects: Vec<OpenEffect>,
  error: Option<Error>,
}

impl ScenePainter<'_, '_> {
  /// Draws one chunk under the clips and effects already entered.
  fn paint(&mut self, chunk: &PaintChunk<'_>) {
    if self.error.is_some()
      || self
        .effects
        .iter()
        .any(|effect| matches!(effect, OpenEffect::Hidden))
    {
      return;
    }
    if let Some(bounds) = chunk.node.paint_bounds
      && !self.canvas.viewport().intersects(bounds)
    {
      return;
    }

    let result = placed(self.scene, chunk.node)
      .and_then(|(node, layout, context)| self.paint_part(chunk, node, &context, layout));

    self.record(result);
  }

  /// Draws `chunk`'s part of its box, laid out at `layout`.
  fn paint_part(
    &mut self,
    chunk: &PaintChunk<'_>,
    node: &RenderNode,
    context: &RenderContext,
    layout: Layout,
  ) -> Result<()> {
    let SceneView { root, results, .. } = self.scene;
    let canvas = &mut *self.canvas;

    match chunk.part {
      ChunkPart::Decorations if node.paints_own_box() => {
        let text_clip = TextClip::of(root, results, chunk.node, context)?;
        let table = TableDecorations::of(root, results, chunk.node)?;

        draw_table_box_shell(context, canvas, layout, text_clip.as_ref(), table)
      }
      ChunkPart::CollapsedBorders if node.paints_collapsed_borders() => {
        let mut result = Ok(());

        CanvasDevice::paint(canvas, context, |device| {
          result = paint_collapsed_borders(results, chunk.node, Affine::IDENTITY, None, device);
        })?;
        result
      }
      ChunkPart::Decorations | ChunkPart::CollapsedBorders => Ok(()),
      ChunkPart::Content => draw_node_content(
        node,
        OwnContent::of_paint(root, node, chunk.node),
        context,
        canvas,
        layout,
        chunk.node.transform,
      ),
      ChunkPart::Outline => {
        DeferredOutline::of(context, layout).map_or(Ok(()), |outline| outline.paint(canvas))
      }
    }
  }

  fn record(&mut self, result: Result<()>) {
    if let Err(error) = result {
      self.error.get_or_insert(error);
    }
  }

  /// Opens the group's source layer inside its output clips and masks.
  fn open_effect(&mut self, paint: &NodePaint, effect: &EffectNode) -> Result<OpenEffect> {
    // The masks read the owner's paint offset, which differs between its fragments.
    let (_, layout, context) = placed(self.scene, paint)?;
    let canvas = &mut *self.canvas;
    let style = &context.style;

    let backdrop =
      if effect.kind == EffectKind::Group && !style.misc1_data.backdrop_filter.is_empty() {
        let border = BorderProperties::from_context(&context, layout.size, layout.border);

        Backdrop::new(canvas, border, layout.size, paint.transform, &context)?
      } else {
        None
      };

    let viewport = canvas.viewport();
    let full_placement = effect
      .bounds
      .and_then(|bounds| {
        if effect.kind == EffectKind::Filter {
          layer_placement(viewport, bounds, &context, paint.transform)
        } else {
          viewport.clamp_bounds(bounds, 2)
        }
      })
      .unwrap_or_else(|| viewport.placement());

    let single_blur = if effect.kind == EffectKind::Filter
      && style.misc1_data.filter.len() == 1
      && let Filter::Blur(blur) = style.misc1_data.filter[0]
      && let (Some(grown_bounds), Some(content_bounds)) = (effect.bounds, effect.content_bounds)
      && let Some(full_viewport) = CanvasViewport::covering(SceneBounds {
        left: full_placement.left,
        top: full_placement.top,
        right: full_placement.right(),
        bottom: full_placement.bottom(),
      })
      && let Some(content_placement) = full_viewport.clamp_bounds(content_bounds, 2)
      && let Some(visible_overlap) = placement_overlap(full_placement, viewport.placement())
      && {
        let padding = filter_padding(&style.misc1_data.filter, &context.sizing, paint.transform);
        let filter_region = full_viewport
          .clamp_bounds(grown_bounds, padding)
          .map(|region| region.translate(-full_placement.left, -full_placement.top));
        filter_region == Some(CanvasViewport::local(full_viewport.size).placement())
          && (content_placement != full_placement || visible_overlap.placement != full_placement)
      } {
      Some(SingleBlurPlan {
        radius: blur.to_px(&context.sizing, 1.0),
        full_placement,
        content_placement,
        visible_placement: visible_overlap.placement,
        parent_origin: viewport.origin,
      })
    } else {
      None
    };

    let placement = single_blur
      .as_ref()
      .map_or(full_placement, |plan| plan.content_placement);
    let mut count = 0;

    if effect.kind == EffectKind::Group {
      match NodeMask::of(&context, layout, canvas)? {
        Some(NodeMask::Hidden) => return Ok(OpenEffect::Hidden),
        Some(NodeMask::Masked(mask)) => {
          canvas.push_mask(mask);
          count = 1;
        }
        None => {}
      }
    }

    let layer = match canvas.begin_effect_subcanvas(placement) {
      Ok(layer) => layer,
      Err(error) => {
        for _ in 0..count {
          canvas.pop_mask();
        }

        return Err(error);
      }
    };

    let content_layer = if let Some(backdrop) = backdrop {
      backdrop.paint(canvas);

      match canvas.begin_effect_subcanvas(placement) {
        Ok(content) => Some(content),
        Err(error) => {
          canvas.composite_subcanvas(layer, BlendMode::Normal, 0.0);
          for _ in 0..count {
            canvas.pop_mask();
          }

          return Err(error);
        }
      }
    } else {
      None
    };

    Ok(OpenEffect::Group(Box::new(EffectGroup {
      layer,
      content_layer,
      masks: count,
      context,
      kind: effect.kind,
      filter_bounds: effect.bounds,
      single_blur,
    })))
  }

  /// Filters the source before compositing it through the group's output masks.
  fn close_effect(&mut self, effect: OpenEffect) -> Result<()> {
    let canvas = &mut *self.canvas;

    let OpenEffect::Group(group) = effect else {
      return Ok(());
    };
    let EffectGroup {
      layer,
      content_layer,
      masks,
      context,
      kind,
      filter_bounds,
      single_blur,
    } = *group;
    if let Some(content) = content_layer {
      canvas.composite_subcanvas(content, BlendMode::Normal, 1.0);
    }

    if let Some(plan) = single_blur {
      let painted = canvas.take_subcanvas(layer);
      let source_at = Placement {
        left: plan.content_placement.left - plan.full_placement.left,
        top: plan.content_placement.top - plan.full_placement.top,
        width: plan.content_placement.width,
        height: plan.content_placement.height,
      };
      let region = Placement {
        left: plan.visible_placement.left - plan.full_placement.left,
        top: plan.visible_placement.top - plan.full_placement.top,
        width: plan.visible_placement.width,
        height: plan.visible_placement.height,
      };
      let blurred = blur_rgba_region_bytes(
        painted.pixels(),
        source_at,
        Size::new(plan.full_placement.width, plan.full_placement.height),
        region,
        plan.radius,
        BlurType::Filter,
      );
      canvas.recycle_offscreen(painted);
      if let Some(size) = Pixmap::checked_size(region.width, region.height)
        && let Some(pixmap) = Pixmap::from_vec(blurred, size)
      {
        canvas.composite_filtered_pixmap(
          pixmap,
          Point {
            x: plan.visible_placement.left - plan.parent_origin.x,
            y: plan.visible_placement.top - plan.parent_origin.y,
          },
        );
      }
      for _ in 0..masks {
        canvas.pop_mask();
      }
      return Ok(());
    }

    let result = if kind == EffectKind::Filter {
      apply_filters(canvas, &context, filter_bounds)
    } else {
      Ok(())
    };
    let opacity = if result.is_err() {
      0.0
    } else if kind == EffectKind::Group {
      context.style.svg_data.opacity.0
    } else {
      1.0
    };
    let blend = if kind == EffectKind::Group {
      context.style.misc_data.mix_blend_mode
    } else {
      BlendMode::Normal
    };

    canvas.composite_subcanvas(layer, blend, opacity);

    for _ in 0..masks {
      canvas.pop_mask();
    }

    result
  }
}

impl PropertySink for ScenePainter<'_, '_> {
  fn push_clip(&mut self, _id: ClipId, clip: &ClipNode) {
    if matches!(clip.kind, ClipKind::PixelMovingFilter(_)) {
      return;
    }

    match self.canvas.clip_mask(clip) {
      Some(mask) => {
        self.canvas.push_mask(mask);
      }
      None => {
        self.record(Err(Error::InvalidViewport));
      }
    }
  }

  fn pop_clip(&mut self, clip: &ClipNode) {
    if !matches!(clip.kind, ClipKind::PixelMovingFilter(_)) {
      self.canvas.pop_mask();
    }
  }

  fn begin_effect(&mut self, id: EffectId, effect: &EffectNode) {
    let opened = match self.owners[id.index()] {
      Some(owner) => self.open_effect(owner, effect),
      None => Err(Error::InvalidLayoutNode(0)),
    };

    match opened {
      Ok(open) => self.effects.push(open),
      Err(error) => {
        self.effects.push(OpenEffect::Hidden);
        self.record(Err(error));
      }
    }
  }

  fn end_effect(&mut self) {
    if let Some(effect) = self.effects.pop() {
      let result = self.close_effect(effect);

      self.record(result);
    }
  }
}

/// The box `paint` names in `scene`, its layout, and its context set to paint where the scene
/// placed it. The tree stays as it was, as pages still to lay out read it.
fn placed<'r>(
  scene: SceneView<'r>,
  paint: &NodePaint,
) -> Result<(&'r RenderNode, Layout, RenderContext)> {
  let Some(node) = scene.root.node_at_path(&paint.path) else {
    return Err(Error::InvalidLayoutNode(paint.node_id.into()));
  };
  let layout = scene.enter(paint)?;
  let mut context = node.context.clone();

  context.transform = paint.transform;

  Ok((node, layout, context))
}

/// Runs `context`'s filters over the pixels its group painted within `bounds`.
fn apply_filters(
  canvas: &mut Canvas,
  context: &RenderContext,
  bounds: Option<SceneBounds>,
) -> Result<()> {
  let viewport = canvas.viewport();
  let filter_padding = filter_padding(
    &context.style.misc1_data.filter,
    &context.sizing,
    context.transform,
  );
  let filter_region = bounds.and_then(|bounds| {
    viewport
      .clamp_bounds(bounds, filter_padding)
      .map(|region| region.translate(-(viewport.origin.x), -(viewport.origin.y)))
  });

  if let Some(region) = filter_region
    && region != CanvasViewport::local(viewport.size).placement()
  {
    let mut region_raw = canvas.read_region(region);
    let Some(mut region_pixmap) =
      PixmapMut::from_bytes(&mut region_raw, Size::new(region.width, region.height))
    else {
      return Ok(());
    };

    apply_filters_to_pixmap(
      &mut region_pixmap,
      &context.sizing,
      context.current_color,
      context.style.misc1_data.filter.iter(),
    )?;
    canvas.write_region(region, &region_raw);

    return Ok(());
  }

  canvas.with_pixmap(|pixmap| {
    apply_filters_to_pixmap(
      &mut pixmap.as_mut(),
      &context.sizing,
      context.current_color,
      context.style.misc1_data.filter.iter(),
    )
  })
}

/// cc's `RenderSurfaceImpl::CalculateClippedAccumulatedContentRect`: the group's `bounds`, with a
/// 2px margin, within the viewport grown by what its filters read and write past it
/// (`CalculateExpandedClipForFilters`), which only a filter that moves pixels grows. Approximate:
/// cc then clamps the surface to the max texture size, where a layer past takumi's pixmap budget
/// keeps to the viewport.
/// <https://source.chromium.org/chromium/chromium/src/+/main:cc/layers/render_surface_impl.cc>
fn layer_placement(
  viewport: CanvasViewport,
  bounds: SceneBounds,
  context: &RenderContext,
  transform: Affine,
) -> Option<Placement> {
  let expanded = expand_filter_bounds(
    &context.style.misc1_data.filter,
    viewport.bounds(),
    &context.sizing,
    transform,
  );

  CanvasViewport::covering(expanded)
    .and_then(|clip| clip.clamp_bounds(bounds, 2))
    .filter(|placement| {
      within_pixmap_pixel_budget(Size {
        width: placement.width,
        height: placement.height,
      })
    })
    .or_else(|| viewport.clamp_bounds(bounds, 2))
}

fn filter_padding(filters: &[Filter], sizing: &SizingContext, transform: Affine) -> i32 {
  let transform_scale = affine_max_scale(transform);

  filters
    .iter()
    .map(|filter| (filter.reach(sizing) * transform_scale).ceil() as i32)
    .sum()
}

fn affine_max_scale(transform: Affine) -> f32 {
  let s1 = transform.a * transform.a + transform.b * transform.b;
  let s2 = transform.c * transform.c + transform.d * transform.d;
  let off = transform.a * transform.c + transform.b * transform.d;
  let trace = s1 + s2;
  let half_trace = trace * 0.5;
  let det = s1 * s2 - off * off;
  let discriminant = (half_trace * half_trace - det).max(0.0);
  let sigma_max = (half_trace + discriminant.sqrt()).sqrt();
  if sigma_max.is_finite() {
    sigma_max.max(1.0)
  } else {
    1.0
  }
}

/// Paints `content`, a node's own, and its debug border, an inline formatting context over the
/// border.
fn draw_node_content(
  node: &RenderNode,
  content: OwnContent<'_>,
  context: &RenderContext,
  canvas: &mut Canvas,
  layout: Layout,
  transform: Affine,
) -> Result<()> {
  let inline = node.should_create_inline_layout();
  let own_context = node.image_context(context);

  if !inline {
    draw_own_content(content, &own_context, canvas, layout)?;
  }
  if context.draw_debug_border() {
    draw_debug_border(canvas, layout, transform);
  }
  if inline {
    draw_own_content(content, &own_context, canvas, layout)?;
  }
  Ok(())
}

#[cfg(test)]
mod tests {
  use std::error::Error;

  use crate::{
    Bitmap, Fonts, RenderOptions, layout::node::Node, mul_div_255, render, viewport::Viewport,
  };

  type TestResult = Result<(), Box<dyn Error>>;

  fn render_json(json: &str) -> Result<Bitmap, Box<dyn Error>> {
    let fonts = Fonts::default();
    let node: Node = serde_json::from_str(json)?;
    let options = RenderOptions::builder()
      .viewport(Viewport::new((100, 100)))
      .node(node)
      .fonts(&fonts)
      .build();
    Ok(render(options)?)
  }

  #[test]
  fn a_filter_reaching_past_the_pixmap_budget_keeps_to_the_canvas() -> TestResult {
    let image = render_json(
      r##"{
        "type": "container",
        "style": {"display": "flex", "position": "relative", "width": "100%", "height": "100%"},
        "children": [{
          "type": "container",
          "style": {
            "position": "absolute", "left": "-50px", "top": "0px", "width": "100px",
            "height": "100px", "backgroundColor": "#ffffff", "filter": "blur(100000px)"
          },
          "children": []
        }]
      }"##,
    )?;

    assert_eq!(image.dimensions(), (100, 100));
    Ok(())
  }

  fn transformed_box(transform: &str, fill: &str) -> String {
    format!(
      r##"{{
        "type": "container",
        "style": {{"display": "flex", "position": "relative", "width": "100%", "height": "100%"}},
        "children": [{{
          "type": "container",
          "style": {{
            "position": "absolute", "left": "10px", "top": "10px", "width": "20px",
            "height": "20px", "transform": "{transform}", "transformOrigin": "0 0", {fill}
          }},
          "children": []
        }}]
      }}"##
    )
  }

  fn alphas(image: &Bitmap) -> Vec<u8> {
    image
      .as_raw()
      .as_chunks::<4>()
      .0
      .iter()
      .map(|pixel| pixel[3])
      .collect()
  }

  #[test]
  fn a_transformed_mask_image_samples_like_a_background_image() -> TestResult {
    let gradient = "linear-gradient(to right, black, transparent)";

    for transform in ["scale(3)", "scale(2.5) rotate(20deg)"] {
      let render_fill = |fill: &str| -> Result<Vec<u8>, Box<dyn Error>> {
        Ok(alphas(&render_json(&transformed_box(transform, fill))?))
      };
      let masked = render_fill(&format!(
        r#""backgroundColor": "white", "maskImage": "{gradient}""#
      ))?;
      let painted = render_fill(&format!(r#""backgroundImage": "{gradient}""#))?;
      let coverage = render_fill(r#""backgroundColor": "white""#)?;
      // The content's edge and the mask's edge each cover a pixel of the box's edge.
      let diffs: Vec<u8> = masked
        .iter()
        .zip(painted.iter().zip(&coverage))
        .map(|(&masked, (&painted, &coverage))| masked.abs_diff(mul_div_255(painted, coverage)))
        .collect();
      let differing = diffs.iter().filter(|&&diff| diff > 1).count();

      assert_eq!(
        differing,
        0,
        "{transform}: max diff {:?}",
        diffs.iter().max()
      );
    }

    Ok(())
  }

  /// A `mask-image` that fails to load is a transparent black layer, which hides the box, while
  /// `none` leaves it unmasked.
  #[test]
  fn a_mask_image_that_fails_to_load_hides_the_box() -> TestResult {
    let render_mask = |mask: &str| -> Result<Vec<u8>, Box<dyn Error>> {
      Ok(alphas(&render_json(&transformed_box(
        "none",
        &format!(r#""backgroundColor": "white", "maskImage": "{mask}""#),
      ))?))
    };

    assert!(
      render_mask("url(missing.png)")?
        .iter()
        .all(|&alpha| alpha == 0)
    );
    assert!(render_mask("none")?.contains(&u8::MAX));
    Ok(())
  }

  #[test]
  fn zero_sized_opacity_node_does_not_change_output() -> TestResult {
    let bar = r##"{"type": "container", "style": {"width": "20px", "height": "50px", "backgroundColor": "#3b82f6", "opacity": 0.9}, "children": []}"##;
    let zero_bar = r##"{"type": "container", "style": {"width": "20px", "height": "0px", "backgroundColor": "#3b82f6", "opacity": 0.9}, "children": []}"##;
    let tree = |bars: &str| {
      format!(
        r##"{{"type": "container", "style": {{"display": "flex", "alignItems": "flex-end", "width": "100%", "height": "100%", "backgroundColor": "#ffffff"}}, "children": [{bars}]}}"##
      )
    };

    let with_zero = render_json(&tree(&format!("{bar}, {zero_bar}")))?;
    let without_zero = render_json(&tree(bar))?;

    assert_eq!(with_zero.as_raw(), without_zero.as_raw());
    Ok(())
  }

  #[test]
  fn zero_sized_opacity_parent_still_paints_overflowing_child() -> TestResult {
    let image = render_json(
      r##"{
        "type": "container",
        "style": {"display": "flex", "width": "0px", "height": "0px", "opacity": 0.5},
        "children": [
          {"type": "container", "style": {"width": "50px", "height": "50px", "flexShrink": 0, "backgroundColor": "#ff0000"}, "children": []}
        ]
      }"##,
    )?;

    let pixel = image.get_pixel(10, 10);
    assert!(
      pixel[0] > 0 && pixel[3] > 0,
      "overflowing child of zero-sized opacity parent must still paint, got {pixel:?}"
    );
    Ok(())
  }
}
