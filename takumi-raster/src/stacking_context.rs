use takumi_core::{
  geometry::{ComputedLayout as Layout, Placement, Point},
  paint_chunk::{ChunkPart, ConversionContext, PaintChunk, PropertySink},
  paint_property::{ClipId, ClipKind, ClipNode, EffectId, EffectKind, EffectNode},
  painter::{BoxPainter, OwnContent, TableDecorations, TextClip, paint_collapsed_borders},
  scene::{NodePaint, Scene, SceneBounds, SceneView},
};

use crate::{
  Backdrop, BorderProperties, Canvas, CanvasDevice, CanvasSubcanvas, CanvasViewport, Error,
  FilterImage, NodeMask, PlacedMask, RasterContext, Result, draw_background, draw_debug_border,
  draw_table_box_shell, filter_image,
  inline_drawing::{draw_inline_outlines, draw_own_content},
  layout::tree::RenderNode,
  style::{
    Affine, BlendMode, Filter, ImageScalingAlgorithm, MapDirection, map_filter_bounds,
    map_filter_bounds_in_layer,
  },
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
      space: Affine::IDENTITY,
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
enum OpenEffect<'s> {
  Hidden,
  Group(Box<EffectGroup<'s>>),
}

struct EffectGroup<'s> {
  layer: CanvasSubcanvas,
  /// Keeps nested effects from sampling the already filtered backdrop.
  content_layer: Option<CanvasSubcanvas>,
  masks: usize,
  context: RasterContext<'s>,
  kind: EffectKind,
  /// Where the group's layer sits in the space it draws in.
  origin: Point<i32>,
  /// What the group's content paints in the space its filters run in, Blink's
  /// `FilterReferenceBox`, which a reference filter resolves its units against.
  reference_box: Option<SceneBounds>,
  /// The layer space the group draws in when its filters cannot run in its parent's.
  layer_space: Option<LayerSpace>,
}

/// A filtered group drawn into a layer of its own, as cc draws a render surface at its contents
/// scale and places it through the transform left over, so the filters run in the element's own
/// axes. A group whose transform scales and moves only draws in its parent's space instead.
struct LayerSpace {
  /// The space the parent draws in, which resumes once the layer composites.
  outer: Affine,
  /// The layer's scale, which the filters run at.
  scale: Point<f32>,
  /// The layer's space to the parent's.
  to_parent: Affine,
  /// The part of the parent's viewport the layer's space reaches, which its filters write toward.
  visible: Option<SceneBounds>,
  /// What the group's content paints, in the layer's space.
  reference_box: Option<SceneBounds>,
}

/// Paints chunks and enters their clips and effects on one canvas.
struct ScenePainter<'s, 'c> {
  scene: SceneView<'s>,
  canvas: &'c mut Canvas,
  owners: &'c [Option<&'s NodePaint>],
  effects: Vec<OpenEffect<'s>>,
  /// Device space to the space the open layers draw in.
  space: Affine,
  error: Option<Error>,
}

impl<'s> ScenePainter<'s, '_> {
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
    if let Some(bounds) = chunk
      .node
      .paint_bounds
      .and_then(|bounds| self.in_space(bounds))
      && !self.canvas.viewport().intersects(bounds)
    {
      return;
    }

    let result = placed(self.scene, chunk.node, self.space)
      .and_then(|(node, layout, context)| self.paint_part(chunk, node, context, layout));

    self.record(result);
  }

  /// Draws `chunk`'s part of its box, laid out at `layout`.
  fn paint_part(
    &mut self,
    chunk: &PaintChunk<'_>,
    node: &RenderNode,
    context: RasterContext<'_>,
    layout: Layout,
  ) -> Result<()> {
    let SceneView { root, results, .. } = self.scene;
    let canvas = &mut *self.canvas;

    match chunk.part {
      ChunkPart::Canvas => match BoxPainter::of_canvas(chunk.node, node) {
        Some(painter) => draw_background(
          &painter,
          RasterContext {
            render: painter.context(),
            ..context
          },
          canvas,
          None,
        ),
        None => Ok(()),
      },
      ChunkPart::Decorations if node.paints_own_box() => {
        let text_clip = TextClip::of(root, results, chunk.node, context.render)?;
        let table = TableDecorations::of(root, results, chunk.node)?;

        draw_table_box_shell(
          &BoxPainter::of(results, chunk.node, context.render)?,
          context,
          canvas,
          text_clip.as_ref(),
          table,
        )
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
      ),
      ChunkPart::InlineOutlines(range) => draw_inline_outlines(
        (OwnContent::of_paint(root, node, chunk.node), range),
        context,
        canvas,
        layout,
      ),
      ChunkPart::Outline => context.draw_outline(layout, canvas),
    }
  }

  /// Device-space `bounds` in the space the open layers draw in.
  fn in_space(&self, bounds: SceneBounds) -> Option<SceneBounds> {
    // Mapping goes through `f32`, which would round bounds past 2^24.
    if self.space == Affine::IDENTITY {
      Some(bounds)
    } else {
      bounds.mapped(self.space)
    }
  }

  fn record(&mut self, result: Result<()>) {
    if let Err(error) = result {
      self.error.get_or_insert(error);
    }
  }

  /// Opens the group's source layer inside its output clips and masks.
  fn open_effect(&mut self, paint: &NodePaint, effect: &EffectNode) -> Result<OpenEffect<'s>> {
    if self.error.is_some() {
      return Ok(OpenEffect::Hidden);
    }

    // The masks read the owner's paint offset, which differs between its fragments.
    let (_, layout, context) = placed(self.scene, paint, self.space)?;
    let bounds = effect.bounds.and_then(|bounds| self.in_space(bounds));
    let content = effect
      .content_bounds
      .and_then(|bounds| self.in_space(bounds));
    let layer_space = (effect.kind == EffectKind::Filter)
      .then(|| context.transform.decompose_layer())
      .filter(|(_, residual)| !residual.is_translation());
    let canvas = &mut *self.canvas;
    let style = &context.render.style;
    let viewport = canvas.viewport();
    let visible = bounds.and_then(|bounds| viewport.clamp_bounds(bounds));

    // A backdrop and a reference filter can draw where the group's content does not.
    if bounds.is_some()
      && visible.is_none()
      && style.misc1_data.backdrop_filter.is_empty()
      && !style
        .misc1_data
        .filter
        .iter()
        .any(|filter| matches!(filter, Filter::Url(_)))
    {
      return Ok(OpenEffect::Hidden);
    }

    let backdrop =
      if effect.kind == EffectKind::Group && !style.misc1_data.backdrop_filter.is_empty() {
        let border = BorderProperties::from_context(context.render, layout.size, layout.border);

        Backdrop::new(
          canvas,
          border,
          layout.size,
          context.transform,
          context.render,
        )?
      } else {
        None
      };

    let surface = match layer_space {
      Some((scale, _)) => match layer_space_surface(viewport, content, context, scale) {
        None => return Ok(OpenEffect::Hidden),
        surface => surface,
      },
      None => None,
    };
    let placement = match surface {
      Some(surface) => surface.placement(),
      None if effect.kind == EffectKind::Filter => content
        .and_then(|content| layer_placement(viewport, content, context))
        .unwrap_or_else(|| viewport.placement()),
      None => visible.unwrap_or_else(|| viewport.placement()),
    };
    let mut count = 0;

    if effect.kind == EffectKind::Group {
      match NodeMask::of(context, layout, canvas)? {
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

    let layer_space = layer_space.map(|(scale, residual)| {
      let outer = self.space;
      let to_layer = context.transform.invert_layer_residual();

      if let Some(to_layer) = to_layer {
        self.space = to_layer * outer;
      }

      LayerSpace {
        outer,
        scale,
        to_parent: residual,
        visible: to_layer.and_then(|to_layer| viewport.bounds().mapped(to_layer)),
        reference_box: to_layer
          .zip(content)
          .and_then(|(to_layer, content)| content.mapped(to_layer)),
      }
    });
    let reference_box = match &layer_space {
      Some(space) => space.reference_box,
      None => content,
    };

    Ok(OpenEffect::Group(Box::new(EffectGroup {
      layer,
      content_layer,
      masks: count,
      context,
      kind: effect.kind,
      origin: Point {
        x: placement.left,
        y: placement.top,
      },
      reference_box,
      layer_space,
    })))
  }

  /// Filters the source before compositing it through the group's output masks.
  fn close_effect(&mut self, effect: OpenEffect<'_>) -> Result<()> {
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
      origin,
      reference_box,
      layer_space,
    } = *group;
    if let Some(content) = content_layer {
      canvas.composite_subcanvas(content, BlendMode::Normal, 1.0);
    }
    if kind == EffectKind::Filter {
      let image = FilterImage {
        pixmap: canvas.take_subcanvas(layer),
        origin,
      };
      let filters = &context.render.style.misc1_data.filter;
      let (scale, to_parent, desired) = match &layer_space {
        Some(space) => (space.scale, space.to_parent, space.visible),
        None => (
          context.transform.decompose_layer().0,
          Affine::IDENTITY,
          Some(canvas.viewport().bounds()),
        ),
      };
      let reference_box = reference_box.unwrap_or_else(|| image.bounds());

      if let Some(LayerSpace { outer, .. }) = layer_space {
        self.space = outer;
      }

      let result = match desired {
        Some(desired) => filter_image(
          image,
          filters,
          context.render,
          scale,
          reference_box,
          desired,
          &canvas.budget,
        ),
        None => Ok(None),
      };

      if let Ok(Some(filtered)) = &result {
        canvas.overlay_image(
          filtered.pixmap.as_ref(),
          BorderProperties::default(),
          to_parent * Affine::translation(filtered.origin.x as f32, filtered.origin.y as f32),
          ImageScalingAlgorithm::Auto,
          BlendMode::Normal,
        );
      }
      for _ in 0..masks {
        canvas.pop_mask();
      }

      return result.map(|_| ());
    }
    canvas.composite_subcanvas(
      layer,
      context.render.style.misc_data.mix_blend_mode,
      context.render.style.svg_data.opacity.0,
    );

    for _ in 0..masks {
      canvas.pop_mask();
    }

    Ok(())
  }
}

impl PropertySink for ScenePainter<'_, '_> {
  fn push_clip(&mut self, _id: ClipId, clip: &ClipNode) {
    if matches!(clip.kind, ClipKind::PixelMovingFilter(_)) {
      return;
    }
    let viewport = self.canvas.viewport();

    match PlacedMask::of_clip(clip, self.space * clip.transform, viewport) {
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
  space: Affine,
) -> Result<(&'r RenderNode, Layout, RasterContext<'r>)> {
  let Some(node) = scene.root.node_at_path(&paint.path) else {
    return Err(Error::InvalidLayoutNode(paint.node_id.into()));
  };
  let layout = paint.layout(scene.results)?;

  Ok((
    node,
    layout,
    RasterContext {
      render: &node.context,
      transform: space * paint.transform,
    },
  ))
}

/// cc's `RenderSurfaceImpl::CalculateClippedAccumulatedContentRect`: the group's source
/// `content` within the viewport its filters read from
/// (`CalculateExpandedClipForFilters`), clamped to the max texture size.
/// <https://source.chromium.org/chromium/chromium/src/+/main:cc/layers/render_surface_impl.cc>
fn layer_placement(
  viewport: CanvasViewport,
  content: SceneBounds,
  context: RasterContext<'_>,
) -> Option<Placement> {
  let read = map_filter_bounds(
    &context.render.style.misc1_data.filter,
    viewport.bounds(),
    content,
    &context.render.sizing,
    context.transform,
    MapDirection::Reverse,
  );

  CanvasViewport::render_surface(read, content).map(CanvasViewport::placement)
}

/// cc's render surface for a group drawn in its own layer space: the group's `content`, in its
/// parent's space, in the layer's, within what its filters read to fill the part of the parent's
/// `viewport` the layer reaches, clamped to the max texture size.
fn layer_space_surface(
  viewport: CanvasViewport,
  content: Option<SceneBounds>,
  context: RasterContext<'_>,
  scale: Point<f32>,
) -> Option<CanvasViewport> {
  let to_layer = context.transform.invert_layer_residual()?;
  let visible = viewport.bounds().mapped(to_layer)?;
  let content = content
    .and_then(|content| content.mapped(to_layer))
    .unwrap_or(visible);
  let read = map_filter_bounds_in_layer(
    &context.render.style.misc1_data.filter,
    visible,
    &context.render.sizing,
    scale,
    content,
    MapDirection::Reverse,
  );

  CanvasViewport::render_surface(read, content)
}

/// Paints `content`, a node's own, and its debug border, an inline formatting context over the
/// border.
fn draw_node_content(
  node: &RenderNode,
  content: OwnContent<'_>,
  context: RasterContext<'_>,
  canvas: &mut Canvas,
  layout: Layout,
) -> Result<()> {
  let debug = context.render.draw_debug_border();
  let inline = node.should_create_inline_layout();
  if debug && inline {
    draw_debug_border(canvas, layout, context.transform);
  }
  draw_own_content(node, content, context, canvas, layout)?;
  if debug && !inline {
    draw_debug_border(canvas, layout, context.transform);
  }
  Ok(())
}

#[cfg(test)]
mod tests {
  use std::error::Error;

  use crate::{
    Bitmap, Fonts, RenderOptions, canvas::LAYER_PIXELS, layout::node::Node, mul_div_255, render,
    viewport::Viewport,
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
    Ok(render(
      options,
      &takumi_core::diagnostics::Warnings::empty(),
    )?)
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

  /// A group's layer holds the last column and row a snapped box paints once scaled, which its
  /// bounds enclose in the box's own space before the scale.
  #[test]
  fn a_scaled_group_keeps_its_snapped_edge() -> TestResult {
    let image = render_json(
      r##"{
        "type": "container",
        "style": {"display": "flex", "position": "relative", "width": "100%", "height": "100%"},
        "children": [{
          "type": "container",
          "style": {
            "position": "absolute", "left": "0", "top": "0", "width": "10.625px",
            "height": "10.625px", "backgroundColor": "red", "opacity": 0.5,
            "transform": "scale(3)", "transformOrigin": "0 0"
          },
          "children": []
        }]
      }"##,
    )?;

    assert_ne!(image.get_pixel(32, 16)[3], 0);
    assert_ne!(image.get_pixel(16, 32)[3], 0);
    assert_eq!(image.get_pixel(33, 16)[3], 0);

    Ok(())
  }

  /// A backdrop wider than the max texture size, on a canvas the pixmap budget still allows,
  /// filters all of it.
  #[test]
  fn a_backdrop_wider_than_the_max_texture_size_filters_whole() -> TestResult {
    let fonts = Fonts::default();
    let node: Node = serde_json::from_str(
      r##"{
        "type": "container",
        "style": {
          "display": "flex", "position": "relative", "width": "100%", "height": "100%",
          "backgroundColor": "white"
        },
        "children": [{
          "type": "container",
          "style": {
            "position": "absolute", "left": "0", "top": "0", "width": "100%",
            "height": "100%", "backdropFilter": "brightness(0)"
          },
          "children": []
        }]
      }"##,
    )?;
    let image = render(
      RenderOptions::builder()
        .viewport(Viewport::new((9000, 100)))
        .node(node)
        .fonts(&fonts)
        .build(),
      &takumi_core::diagnostics::Warnings::empty(),
    )?;

    assert_eq!(image.get_pixel(8999, 50)[..3], [0, 0, 0]);

    Ok(())
  }

  /// A backdrop blur whose padding passes the max texture size still filters the backdrop under
  /// the element, the padding giving way rather than the element.
  #[test]
  fn a_huge_backdrop_blur_keeps_the_element() -> TestResult {
    let image = render_json(
      r##"{
        "type": "container",
        "style": {
          "display": "flex", "position": "relative", "width": "100%", "height": "100%",
          "backgroundImage": "linear-gradient(to right, red 30px, blue 30px)"
        },
        "children": [{
          "type": "container",
          "style": {
            "position": "absolute", "left": "10px", "top": "10px", "width": "40px",
            "height": "40px", "backdropFilter": "blur(20000px)"
          },
          "children": []
        }]
      }"##,
    )?;
    let [red, _, blue, _] = *image.get_pixel(20, 30);

    assert!(red > 40 && blue > 40, "{red} {blue}");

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

  /// A transform scale past `f32`, infinite, or not a number leaves a filter's reach unbounded,
  /// which renders the box rather than overflowing its padding or allocating past the budget.
  #[test]
  fn a_filter_under_an_unbounded_scale_renders() -> TestResult {
    let filters = [
      r#""filter": "blur(4px) drop-shadow(3px 2px 2px red) blur(2px)""#,
      r#""backdropFilter": "blur(4px) grayscale(1)""#,
      r#""filter": "drop-shadow(30000px 0 0 black)""#,
    ];

    for transform in [
      "scale(1e30)",
      "scale(calc(infinity))",
      "scale(calc(NaN))",
      "rotate(30deg) scale(1e30, 1e-30)",
      "matrix(1e30, 1e30, -1e30, 1e30, 0, 0)",
      "scale(100000, 1)",
      "scale(1e-30)",
    ] {
      for filter in filters {
        let fill = format!(r#""backgroundColor": "red", {filter}"#);

        assert_eq!(
          render_json(&transformed_box(transform, &fill))?.dimensions(),
          (100, 100),
          "{transform} {filter}"
        );
      }
    }

    Ok(())
  }

  /// A layer whose visible part is past the max texture size draws the part cc's clamp keeps
  /// rather than nothing, so a box skewed almost flat still shows.
  #[test]
  fn a_filtered_layer_past_the_max_texture_size_still_draws() -> TestResult {
    let skewed = r##"{
      "type": "container",
      "style": {"display": "flex", "position": "relative", "width": "100%", "height": "100%"},
      "children": [{
        "type": "container",
        "style": {
          "position": "absolute", "left": "0px", "top": "0px", "width": "100px",
          "height": "100px", "backgroundColor": "red", "transformOrigin": "0 0",
          "transform": "skewX(89deg)", "filter": "brightness(1)"
        },
        "children": []
      }]
    }"##;

    assert!(alphas(&render_json(skewed)?).iter().any(|&alpha| alpha > 0));
    Ok(())
  }

  /// A shadow cast far off the canvas widens the filter's bounds past the max texture size, and
  /// the surface still keeps the source the canvas shows, as cc clamps the source alone.
  #[test]
  fn a_shadow_cast_far_off_the_canvas_keeps_its_source() -> TestResult {
    let fill = r#""backgroundColor": "red", "filter": "drop-shadow(-10000px 0 0 black)""#;
    let alpha = alphas(&render_json(&transformed_box("none", fill))?);

    assert_eq!(alpha[(20 * 100) + 20], 255, "the box is drawn");
    Ok(())
  }

  /// A source far off the canvas still casts the shadow that lands on it, since the filter writes
  /// a new image over what reaches the canvas, as Skia's `FilterResult` does.
  #[test]
  fn a_source_far_off_the_canvas_casts_its_shadow_onto_it() -> TestResult {
    let offscreen = r##"{
      "type": "container",
      "style": {"display": "flex", "position": "relative", "width": "100%", "height": "100%"},
      "children": [{
        "type": "container",
        "style": {
          "position": "absolute", "left": "-9990px", "top": "10px", "width": "20px",
          "height": "20px", "backgroundColor": "red",
          "filter": "drop-shadow(10000px 0 0 black)"
        },
        "children": []
      }]
    }"##;
    let image = render_json(offscreen)?;
    let pixel = image.as_raw().as_chunks::<4>().0[(20 * 100) + 20];

    assert_eq!(pixel, [0, 0, 0, 255], "the shadow is drawn");
    Ok(())
  }

  /// A turned backdrop filter reads the canvas mirrored past its edge, so a blur at the canvas's
  /// edge samples the backdrop there rather than the transparency past it.
  #[test]
  fn a_turned_backdrop_blur_mirrors_the_canvas_edge() -> TestResult {
    let turned = r##"{
      "type": "container",
      "style": {"display": "flex", "position": "relative", "width": "100%", "height": "100%",
        "backgroundColor": "white"},
      "children": [{
        "type": "container",
        "style": {
          "position": "absolute", "left": "-30px", "top": "30px", "width": "60px",
          "height": "40px", "transform": "rotate(45deg)",
          "backdropFilter": "blur(4px) brightness(0)"
        },
        "children": []
      }]
    }"##;
    let image = render_json(turned)?;
    let pixel = image.as_raw().as_chunks::<4>().0[(50 * 100) + 2];

    assert_eq!(pixel, [0, 0, 0, 255], "the edge is black");
    Ok(())
  }

  /// A drop shadow pads each axis by its own blur, so a blur stretched far along one axis keeps
  /// the narrow one's shadow.
  #[test]
  fn a_stretched_drop_shadow_keeps_its_narrow_axis() -> TestResult {
    let fill = r#""backgroundColor": "red", "filter": "drop-shadow(0 0 4px black)""#;
    let image = render_json(&transformed_box("scale(200, 1)", fill))?;
    let alpha = alphas(&image);

    // Just below the box, inside the vertical blur.
    assert!(alpha[(31 * 100) + 20] > 0, "the vertical blur is drawn");
    Ok(())
  }

  /// A huge element under a scale and a turn reads only the backdrop the canvas shows, so its
  /// upright layer stays within the pixmap budget.
  #[test]
  fn a_huge_turned_backdrop_filter_keeps_to_the_viewport() -> TestResult {
    let huge = r##"{
      "type": "container",
      "style": {"display": "flex", "position": "relative", "width": "100%", "height": "100%",
        "backgroundColor": "blue"},
      "children": [{
        "type": "container",
        "style": {
          "position": "absolute", "left": "0px", "top": "0px", "width": "100000px",
          "height": "100000px", "transform": "rotate(30deg) scale(40, 0.5)",
          "backdropFilter": "blur(20000px)", "filter": "blur(3px)"
        },
        "children": []
      }]
    }"##;

    assert_eq!(render_json(huge)?.dimensions(), (100, 100));
    Ok(())
  }

  /// A box turned and stretched runs its blur upright in its own layer, so the blur follows the
  /// stretched axis rather than the canvas's.
  #[test]
  fn a_turned_stretched_blur_follows_the_element() -> TestResult {
    let fill = r#""backgroundColor": "red", "filter": "blur(2px)""#;
    let turned = alphas(&render_json(&transformed_box(
      "translate(50px, 20px) rotate(90deg) scale(3, 1)",
      fill,
    ))?);
    let upright = alphas(&render_json(&transformed_box(
      "translate(30px, 20px) scale(1, 3)",
      fill,
    ))?);
    let differing = turned
      .iter()
      .zip(&upright)
      .filter(|(turned, upright)| turned.abs_diff(**upright) > 2)
      .count();

    assert!(differing < 40, "{differing} pixels differ");
    Ok(())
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
  fn a_group_that_paints_nothing_on_the_canvas_takes_no_layer() -> TestResult {
    for style in [
      r#""opacity": 0.5, "width": "0px", "height": "0px""#,
      r##""opacity": 0.5, "width": "9px", "height": "9px", "backgroundColor": "#ff0000""##,
      r##""filter": "blur(2px)", "width": "9px", "height": "9px", "backgroundColor": "#ff0000""##,
    ] {
      LAYER_PIXELS.set(0);

      let image = render_json(&format!(
        r#"{{"type": "container", "style": {{"display": "flex", "width": "100%", "height": "100%"}}, "children": [
          {{"type": "container", "style": {{"position": "absolute", "left": "-50px", "top": "0px", {style}}}, "children": []}}
        ]}}"#
      ))?;

      assert!(image.as_raw().iter().all(|&byte| byte == 0));
      assert_eq!(LAYER_PIXELS.get(), 0, "{style}");
    }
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
