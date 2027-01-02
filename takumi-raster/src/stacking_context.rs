use std::{
  collections::{BTreeMap, BTreeSet},
  iter::successors,
  mem::replace,
  ops::Range,
};

use takumi_core::{
  geometry::{ComputedLayout as Layout, Placement, Point, Size},
  paint_chunk::{ChunkPart, ConversionContext, PaintChunk, PropertySink},
  paint_property::{ClipId, ClipKind, ClipNode, EffectId, EffectKind, EffectNode},
  painter::{BoxPainter, OwnContent, TableDecorations, TextClip, paint_collapsed_borders},
  scene::{ChunkWindows, NodePaint, PageWindow, Scene, SceneBounds, SceneView},
};

#[cfg(feature = "native-motion")]
use crate::projective::{ProjectiveOutput, open_projective_effect};
use crate::{
  BAND_PIXELS, Backdrop, BorderProperties, BoxStyle, Canvas, CanvasDevice, CanvasSubcanvas,
  CanvasViewport, Error, FilterImage, LayerFilters, NodeMask, PlacedMask, Result, draw_background,
  draw_debug_border, draw_table_box_shell, filter_image, is_color_filter,
  layout::tree::BoxRef,
  pixel_budget::{PixelBudget, area},
  sampled_bounds,
  style::{
    Affine, BlendMode, Filter, MapDirection, map_filter_bounds_at, map_filter_bounds_in_layer_at,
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
    self.paint_in_bands(canvas, BAND_PIXELS)
  }

  /// Paints the chunks reaching `canvas`'s viewport under `space`, filtered by `window`.
  #[cfg(feature = "pages")]
  pub(crate) fn paint_in_space(
    &self,
    canvas: &mut Canvas,
    space: Affine,
    window: PageWindow,
  ) -> Result<()> {
    self.paint_in_bands_in_space(canvas, BAND_PIXELS, space, window)
  }

  /// [`Self::paint`], a blurred layer past `band_pixels` painted in bands of that many.
  fn paint_in_bands(&self, canvas: &mut Canvas, band_pixels: u32) -> Result<()> {
    self.paint_in_bands_in_space(canvas, band_pixels, Affine::IDENTITY, PageWindow::default())
  }

  fn paint_in_bands_in_space(
    &self,
    canvas: &mut Canvas,
    band_pixels: u32,
    space: Affine,
    window: PageWindow,
  ) -> Result<()> {
    let visible = window.visible_chunks(&self.chunks, &self.owners, self.scene);
    let foreign_clip = window.area().and_then(|area| area.transformed(space));
    let mut conversion = ConversionContext::new(self.scene.properties);
    let mut painter = ScenePainter {
      scene: self.scene,
      viewport: canvas.viewport(),
      canvas,
      chunks: &self.chunks,
      owners: &self.owners,
      visible: &visible,
      at: 0,
      effects: Vec::new(),
      space,
      window,
      bands: &mut Bands::new(band_pixels),
      error: None,
    };

    let mut clipped = false;
    for (at, chunk) in self.chunks.iter().enumerate() {
      let Some(chunk_window) = visible.window_for(at) else {
        continue;
      };
      let foreign = window.is_foreign_node(chunk.node);
      if let Some(rect) = foreign_clip
        && foreign != clipped
      {
        conversion.switch_to(Default::default(), &mut painter);
        if foreign {
          if let Some(mask) = PlacedMask::of_rect(rect, painter.canvas.viewport()) {
            painter.canvas.push_mask(mask);
            clipped = true;
          }
        } else {
          painter.canvas.pop_mask();
          clipped = false;
        }
      }
      painter.at = at;
      painter.window = chunk_window;
      conversion.switch_to(chunk.state(), &mut painter);
      painter.paint(chunk);
    }
    conversion.finish(&mut painter);
    if clipped {
      painter.canvas.pop_mask();
    }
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
  /// The viewport of the layer it opened in.
  viewport: CanvasViewport,
  render: &'s BoxStyle,
  output: Output,
}

enum Output {
  Composite {
    masked: bool,
    // Keep nested effects from sampling the filtered backdrop.
    content: Option<CanvasSubcanvas>,
  },
  Filter {
    outer: Affine,
    scale: Point<f32>,
    to_parent: Affine,
    visible: SceneBounds,
    reference_box: Option<SceneBounds>,
    origin: Point<i32>,
    in_band: bool,
  },
  #[cfg(feature = "native-motion")]
  Projective(Box<ProjectiveOutput>),
}

/// Paints chunks and enters their clips and effects on one canvas.
struct ScenePainter<'s, 'c> {
  scene: SceneView<'s>,
  canvas: &'c mut Canvas,
  /// What the open layer covers, of which the canvas holds a band inside a layer painted in bands.
  viewport: CanvasViewport,
  chunks: &'c [PaintChunk<'s>],
  owners: &'c [Option<&'s NodePaint>],
  visible: &'c ChunkWindows,
  /// The chunk it paints.
  at: usize,
  effects: Vec<OpenEffect<'s>>,
  /// Device space to the space the open layers draw in.
  space: Affine,
  window: PageWindow,
  bands: &'c mut Bands,
  error: Option<Error>,
}

struct BandSource {
  chunks: Range<usize>,
  reach: Point<i32>,
}

/// What the bands of a layer share, by effect and the first chunk in it.
struct Bands {
  /// How many pixels a band holds.
  pixels: u32,
  /// The filter chains shared by all bands of the layer.
  chains: BTreeMap<(usize, usize), (BandSource, LayerFilters)>,
  /// The filters inside the layer that the canvas's budget has paid for.
  spent: BTreeSet<(usize, usize)>,
}

impl Bands {
  fn new(pixels: u32) -> Self {
    Self {
      pixels,
      chains: BTreeMap::new(),
      spent: BTreeSet::new(),
    }
  }
}

/// The space a filter's layer is drawn in.
#[derive(Clone, Copy)]
struct FilterSpace {
  /// How the layer's own pixels scale its lengths.
  scale: Point<f32>,
  /// Device space to the layer's.
  from_device: Affine,
  /// The layer's space to its parent's.
  to_parent: Affine,
}

/// Where a filter's layer sits in the space it is drawn in.
struct FilterLayer {
  placement: Placement,
  /// What its parent shows of it.
  visible: SceneBounds,
  reference_box: Option<SceneBounds>,
}

fn can_band(filter: &Filter) -> bool {
  matches!(
    filter,
    Filter::Blur(_) | Filter::DropShadow(_) | Filter::Url(_)
  ) || is_color_filter(filter)
}

impl<'s> ScenePainter<'s, '_> {
  fn paint_chunks(&mut self, range: Range<usize>, conversion: &mut ConversionContext<'s>) {
    let chunks = self.chunks;

    for at in range {
      let Some(chunk_window) = self.visible.window_for(at) else {
        continue;
      };
      let chunk = &chunks[at];
      self.at = at;
      self.window = chunk_window;
      conversion.switch_to(chunk.state(), self);
      self.paint(chunk);
    }
  }

  fn is_hidden(&self) -> bool {
    self
      .effects
      .iter()
      .any(|effect| matches!(effect, OpenEffect::Hidden))
  }

  /// Whether the canvas holds only a band of the open layer.
  fn is_in_band(&self) -> bool {
    self.viewport.placement() != self.canvas.viewport().placement()
  }

  /// The chunks inside an effect whose descendants can also be painted in bands.
  fn chunks_to_band(&self, id: EffectId, space: Affine, width: u32) -> Option<BandSource> {
    let properties = self.scene.properties;
    let inside = |chunk: &PaintChunk<'_>| {
      let mut chain: Vec<EffectId> = successors(chunk.state().effect, |&effect| {
        properties.effect(effect).parent
      })
      .collect();
      let depth = chain.iter().position(|&effect| effect == id)?;

      chain.truncate(depth);
      Some(chain)
    };
    let mut end = self.at;
    let mut checked = None;
    let mut backdrops = BTreeSet::new();
    let mut reach = Point::new(0i32, 0i32);

    while let Some(chain) = self.chunks.get(end).and_then(inside) {
      if checked != chain.first().copied() {
        for effect in &chain {
          let owner = self.owners[effect.index()]?;
          let context = &owner.resolve(self.scene.boxes).get().context;
          let style = &context.style;
          let kind = properties.effect(*effect).kind;
          let bands = if kind == EffectKind::Filter {
            let filters = &style.misc1_data.filter;
            let (scale, residual) = (space * owner.transform).decompose_layer();
            filters.iter().all(can_band)
              && (residual.is_translation()
                || filters.iter().all(is_color_filter)
                || LayerFilters::reduces(filters, context.zoom(), scale, self.bands.pixels / width))
          } else if kind == EffectKind::Group {
            let backdrop = &style.misc1_data.backdrop_filter;
            if !backdrop.is_empty() && backdrops.insert(effect.index()) {
              let (scale, residual) = (space * owner.transform).decompose_layer();
              if !residual.is_translation() || !backdrop.iter().all(can_band) {
                return None;
              }
              // Every earlier sibling may itself read a backdrop.
              let origin = SceneBounds {
                left: 0,
                top: 0,
                right: 1,
                bottom: 1,
              };
              for filter in backdrop.iter().filter(|f| !f.is_drop_shadow()) {
                let read = filter.map_bounds_at(
                  origin,
                  context.zoom(),
                  scale,
                  origin,
                  MapDirection::Reverse,
                );
                reach.x = reach.x.saturating_sub(read.left);
                reach.y = reach.y.saturating_sub(read.top);
              }
            }
            true
          } else {
            return None;
          };

          if !bands {
            return None;
          }
        }
        checked = chain.first().copied();
      }
      end += 1;
    }
    Some(BandSource {
      chunks: self.at..end,
      reach,
    })
  }

  /// Draws a filter chain in bands, keeping the reduced layers across requests from its parent.
  fn draw_filters(
    &mut self,
    id: EffectId,
    render: &BoxStyle,
    space: FilterSpace,
    whole: &FilterLayer,
    held: &FilterLayer,
  ) -> Result<bool> {
    let filters = &render.style.misc1_data.filter;
    let in_band = self.is_in_band();
    let source = whole.placement;
    let Some(rows) = self.bands.pixels.checked_div(source.width) else {
      return Ok(false);
    };
    if (!in_band && area(Size::new(source.width, source.height)) <= u64::from(self.bands.pixels))
      || !filters.iter().all(can_band)
      || !filters
        .iter()
        .any(|f| matches!(f, Filter::Blur(_) | Filter::DropShadow(_)))
    {
      return Ok(false);
    }
    // A shadow consumes both alpha and foreground. Keep the source in one
    // surface unless a blur can replace it with a reduced plane.
    if !in_band && !LayerFilters::reduces(filters, render.zoom(), space.scale, rows) {
      return Ok(false);
    }
    let key = (id.index(), self.at);
    let (chunks, chain) = if let Some(cached) = self.bands.chains.remove(&key) {
      cached
    } else {
      let Some(chunks) = self.chunks_to_band(id, space.from_device, source.width) else {
        return Ok(false);
      };
      self.spend_in_band(id, whole, render, space.scale)?;

      let scale = space
        .scale
        .map(|axis| if axis.is_finite() { axis } else { 0.0 });
      let Some(chain) = LayerFilters::new(
        filters,
        render,
        scale,
        source,
        whole.visible,
        rows,
        &mut |band| self.paint_band(id, &chunks, space.from_device, source, band),
      )?
      else {
        return Ok(true);
      };
      (chunks, chain)
    };
    // A rotated image is sampled relative to its origin. Keep that origin for
    // outputs that fit in a band, including when the parent asks for a strip.
    let requested = if !space.to_parent.is_translation()
      && (!in_band || area(chain.output().size) <= u64::from(BAND_PIXELS))
    {
      chain.output().bounds()
    } else {
      sampled_bounds(held.visible)
    };
    if let Some(image) = chain.read(requested, &mut |band| {
      self.paint_band(id, &chunks, space.from_device, source, band)
    })? {
      image.draw(self.canvas, space.to_parent);
    }
    if in_band {
      self.bands.chains.insert(key, (chunks, chain));
    } else {
      *self.bands = Bands::new(self.bands.pixels);
    }
    Ok(true)
  }

  /// Takes from the canvas's budget what the filters of the effect `id` draw of its layer, once
  /// for all the bands that draw a part of it.
  fn spend_in_band(
    &mut self,
    id: EffectId,
    whole: &FilterLayer,
    render: &BoxStyle,
    scale: Point<f32>,
  ) -> Result<()> {
    if self.bands.spent.insert((id.index(), self.at)) {
      let size = Size::new(whole.placement.width, whole.placement.height);
      let filters = &render.style.misc1_data.filter;
      self
        .canvas
        .budget
        .spend(LayerFilters::pixels(size, filters, render, scale))?;
    }
    Ok(())
  }

  /// The pixels at `band` of the layer at `placement` that `chunks` paint inside the effect `id`.
  fn paint_band(
    &mut self,
    id: EffectId,
    source: &BandSource,
    space: Affine,
    placement: Placement,
    band: Placement,
  ) -> Result<FilterImage> {
    let chunks = source.chunks.clone();
    let bounds = CanvasViewport::from(band).bounds();
    let reach = source.reach;
    let expanded = CanvasViewport::from(placement)
      .clamp_bounds(SceneBounds {
        left: bounds.left.saturating_sub(reach.x),
        top: bounds.top.saturating_sub(reach.y),
        right: bounds.right.saturating_add(reach.x),
        bottom: bounds.bottom.saturating_add(reach.y),
      })
      .ok_or(Error::InvalidViewport)?;
    let layer = self.canvas.begin_effect_subcanvas(expanded)?;
    let mut conversion = ConversionContext::inside(self.scene.properties, id);
    let mut painter = ScenePainter {
      scene: self.scene,
      canvas: &mut *self.canvas,
      viewport: CanvasViewport::from(placement),
      chunks: self.chunks,
      owners: self.owners,
      visible: self.visible,
      at: chunks.start,
      effects: Vec::new(),
      space,
      window: self.window,
      bands: &mut *self.bands,
      error: None,
    };

    painter.paint_chunks(chunks, &mut conversion);
    conversion.finish(&mut painter);

    let error = painter.error;
    let pixmap = self.canvas.take_subcanvas(layer);

    if let Some(error) = error {
      return Err(error);
    }
    FilterImage {
      pixmap,
      origin: Point::new(expanded.left, expanded.top),
    }
    .reframed(bounds)
    .ok_or(Error::InvalidViewport)
  }

  /// Draws one chunk under the clips and effects already entered.
  fn paint(&mut self, chunk: &PaintChunk<'_>) {
    if self.error.is_some() || self.is_hidden() {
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

    if chunk.is_empty_table_decoration(self.scene.boxes) {
      return;
    }
    let result = self.paint_part(chunk);
    self.record(result);
  }

  fn paint_part(&mut self, chunk: &PaintChunk<'_>) -> Result<()> {
    let (node, layout) = placed(self.scene, chunk.node)?;
    let render = &node.get().context;
    let SceneView { boxes, results, .. } = self.scene;
    let canvas = &mut *self.canvas;
    canvas.transform = self.space * chunk.node.transform;
    let content = || OwnContent::of_paint(self.scene, node, chunk.node);
    match chunk.part {
      ChunkPart::Canvas => BoxPainter::of_canvas(chunk.node, node)
        .map_or(Ok(()), |painter| draw_background(&painter, canvas, None)),
      ChunkPart::Decorations if node.paints_own_box() => draw_table_box_shell(
        &BoxPainter::of(results, chunk.node, render)?,
        canvas,
        TextClip::of(boxes, results, chunk.node, render)?.as_ref(),
        TableDecorations::of(boxes, results, chunk.node)?,
      ),
      ChunkPart::CollapsedBorders => {
        let mut device = CanvasDevice::of(canvas, render);
        let result = paint_collapsed_borders(
          node,
          results,
          chunk.node,
          Affine::IDENTITY,
          self.window.local_y_range(chunk.node.transform),
          &mut device,
        );
        device.finish()?;
        result
      }
      ChunkPart::Decorations => Ok(()),
      ChunkPart::Content => {
        let debug = render.resources.draw_debug_border();
        let inline = node.should_create_inline_layout();
        if debug && inline {
          draw_debug_border(canvas, layout);
        }
        canvas.draw_own_content(node, content(), layout, chunk.node.transform, self.window)?;
        if debug && !inline {
          draw_debug_border(canvas, layout);
        }
        Ok(())
      }
      ChunkPart::InlineOutlines(range) => canvas.draw_inline_outlines(
        render,
        content(),
        range,
        chunk.node.transform,
        layout.size.width,
        self.window,
      ),
      ChunkPart::Outline => canvas.draw_outline(&BoxPainter::new(render, layout)),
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
  fn open_effect(
    &mut self,
    id: EffectId,
    paint: &NodePaint,
    effect: &EffectNode,
  ) -> Result<OpenEffect<'s>> {
    if self.error.is_some() || self.is_hidden() {
      return Ok(OpenEffect::Hidden);
    }

    // The masks read the owner's paint offset, which differs between its fragments.
    let (node, layout) = placed(self.scene, paint)?;
    let render = &node.get().context;
    let transform = self.space * paint.transform;
    self.canvas.transform = transform;
    let bounds = effect.bounds.and_then(|bounds| self.in_space(bounds));
    let content = effect
      .content_bounds
      .and_then(|bounds| self.in_space(bounds));
    let canvas = &mut *self.canvas;
    let style = &render.style;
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

    if effect.kind == EffectKind::Filter {
      return self.open_filter_effect(id, render, transform, content, viewport);
    }
    #[cfg(feature = "native-motion")]
    if let EffectKind::Projective(pid) = effect.kind {
      return open_projective_effect(
        pid,
        self.scene.properties,
        (self.canvas, &mut self.space, &mut self.viewport),
        effect.content_bounds,
        !style.misc1_data.backdrop_filter.is_empty(),
        OpenEffect::Hidden,
        |layer, saved_viewport, output| {
          OpenEffect::Group(Box::new(EffectGroup {
            layer,
            viewport: saved_viewport,
            render,
            output: Output::Projective(output),
          }))
        },
      );
    }

    #[cfg(feature = "native-motion")]
    let projective_backdrop = if !style.misc1_data.backdrop_filter.is_empty() {
      match self.effects.last_mut() {
        Some(OpenEffect::Group(group)) => match &mut group.output {
          Output::Projective(output) => output.take_backdrop(),
          _ => None,
        },
        _ => None,
      }
    } else {
      None
    };
    let backdrop = if style.misc1_data.backdrop_filter.is_empty() {
      None
    } else {
      let border = BorderProperties::from_context(render, layout.size, layout.border);
      #[cfg(feature = "native-motion")]
      let backdrop_tmp = projective_backdrop.map(|(bp_placement, bp_pixmap)| {
        canvas.begin_effect_subcanvas_with(bp_placement, bp_pixmap)
      });
      let res = Backdrop::new(
        canvas,
        self.viewport,
        border,
        layout.size,
        transform,
        render,
      );
      #[cfg(feature = "native-motion")]
      if let Some(tmp) = backdrop_tmp {
        let _ = canvas.take_subcanvas(tmp);
      }
      res?
    };
    let masked = match NodeMask::of(render, layout, canvas)? {
      Some(NodeMask::Hidden) => return Ok(OpenEffect::Hidden),
      Some(NodeMask::Masked(mask)) => {
        canvas.push_mask(mask);
        true
      }
      None => false,
    };
    let placement = visible.unwrap_or_else(|| viewport.placement());
    let whole = bounds
      .and_then(|bounds| self.viewport.clamp_bounds(bounds))
      .map_or(self.viewport, CanvasViewport::from);
    let outer = self.viewport;
    let result = (|| {
      let (layer, content) = if let Some(backdrop) = backdrop {
        let layer = if backdrop.is_upright_for(placement) {
          canvas.begin_effect_subcanvas_with(placement, backdrop.into_pixmap())
        } else {
          let layer = canvas.begin_effect_subcanvas(placement)?;
          backdrop.paint(canvas);
          layer
        };
        match canvas.begin_effect_subcanvas(placement) {
          Ok(content) => (layer, Some(content)),
          Err(error) => {
            canvas.composite_subcanvas(layer, BlendMode::Normal, 0.0);
            return Err(error);
          }
        }
      } else {
        (canvas.begin_effect_subcanvas(placement)?, None)
      };
      Ok(OpenEffect::Group(Box::new(EffectGroup {
        layer,
        viewport: outer,
        render,
        output: Output::Composite { masked, content },
      })))
    })();
    if result.is_ok() {
      self.viewport = whole;
    } else if masked {
      canvas.pop_mask();
    }
    result
  }

  #[cfg_attr(target_arch = "wasm32", inline(never))]
  fn open_filter_effect(
    &mut self,
    id: EffectId,
    render: &'s BoxStyle,
    transform: Affine,
    content: Option<SceneBounds>,
    viewport: CanvasViewport,
  ) -> Result<OpenEffect<'s>> {
    let style = &render.style;
    let (scale, residual) = transform.decompose_layer();
    let outer = self.space;
    // Rotated or skewed content draws in its own axes, and is then placed through the residual.
    let inverse = if residual.is_translation() {
      None
    } else {
      let Some(inverse) = transform.invert_layer_residual() else {
        return Ok(OpenEffect::Hidden);
      };
      Some(inverse)
    };
    let (to_parent, space) = inverse.map_or((Affine::IDENTITY, outer), |inverse| {
      (residual, inverse * outer)
    });
    let layer_in = |viewport: CanvasViewport| {
      let Some(inverse) = inverse else {
        return Some(FilterLayer {
          placement: content
            .and_then(|bounds| layer_placement(viewport, bounds, render, transform))
            .unwrap_or_else(|| viewport.placement()),
          visible: viewport.bounds(),
          reference_box: content,
        });
      };
      let visible = viewport.bounds().mapped(inverse)?;
      let reference_box = content.and_then(|bounds| bounds.mapped(inverse));
      let source = reference_box.unwrap_or(visible);
      let read = map_filter_bounds_in_layer_at(
        &style.misc1_data.filter,
        visible,
        render.zoom(),
        scale,
        source,
        MapDirection::Reverse,
      );

      Some(FilterLayer {
        placement: CanvasViewport::render_surface(read, source)?.placement(),
        visible,
        reference_box,
      })
    };
    let shown = self
      .viewport
      .clamp_bounds(sampled_bounds(viewport.bounds()))
      .map_or(viewport, CanvasViewport::from);
    let (Some(whole), Some(held)) = (layer_in(self.viewport), layer_in(shown)) else {
      return Ok(OpenEffect::Hidden);
    };
    let whole_viewport = CanvasViewport::from(whole.placement);

    let filter_space = FilterSpace {
      scale,
      from_device: space,
      to_parent,
    };

    if self.is_in_band() {
      self.spend_in_band(id, &whole, render, scale)?;
    }
    if self.draw_filters(id, render, filter_space, &whole, &held)? {
      return Ok(OpenEffect::Hidden);
    }

    let FilterLayer {
      placement,
      visible,
      reference_box,
    } = held;
    let in_band = self.is_in_band();
    let layer = self.canvas.begin_effect_subcanvas(placement)?;
    self.space = space;
    Ok(OpenEffect::Group(Box::new(EffectGroup {
      layer,
      viewport: replace(&mut self.viewport, whole_viewport),
      render,
      output: Output::Filter {
        outer,
        scale,
        to_parent,
        visible,
        reference_box,
        origin: Point {
          x: placement.left,
          y: placement.top,
        },
        in_band,
      },
    })))
  }

  fn close_effect(&mut self, effect: OpenEffect<'_>) -> Result<()> {
    let OpenEffect::Group(group) = effect else {
      return Ok(());
    };
    let EffectGroup {
      layer,
      viewport,
      render,
      output,
    } = *group;
    self.viewport = viewport;
    let canvas = &mut *self.canvas;
    match output {
      Output::Composite { masked, content } => {
        if let Some(content) = content {
          canvas.composite_subcanvas(content, BlendMode::Normal, 1.0);
        }
        canvas.composite_subcanvas(
          layer,
          render.style.misc_data.mix_blend_mode,
          render.style.svg_data.opacity.0,
        );
        if masked {
          canvas.pop_mask();
        }
      }
      Output::Filter {
        outer,
        scale,
        to_parent,
        visible,
        reference_box,
        origin,
        in_band,
      } => {
        self.space = outer;
        let image = FilterImage {
          pixmap: canvas.take_subcanvas(layer),
          origin,
        };
        let reference_box = reference_box.unwrap_or_else(|| image.bounds());
        // The whole layer is paid for once, not by each band.
        let paid = PixelBudget::default();
        if let Some(filtered) = filter_image(
          image,
          &render.style.misc1_data.filter,
          render,
          scale,
          reference_box,
          visible,
          if in_band { &paid } else { &canvas.budget },
        )? {
          filtered.draw(canvas, to_parent);
        }
      }
      #[cfg(feature = "native-motion")]
      Output::Projective(output) => {
        self.space = output.outer();
        canvas.finish_projective(layer, *output, render.style.misc_data.mix_blend_mode)?;
      }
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
      Some(owner) => self.open_effect(id, owner, effect),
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
fn placed<'r>(scene: SceneView<'r>, paint: &NodePaint) -> Result<(BoxRef<'r>, Layout)> {
  let node = paint.resolve(scene.boxes);
  let layout = paint.layout(scene.results)?;

  Ok((node, layout))
}

/// cc's `RenderSurfaceImpl::CalculateClippedAccumulatedContentRect`: the group's source
/// `content` within the viewport its filters read from
/// (`CalculateExpandedClipForFilters`), clamped to the max texture size.
/// <https://source.chromium.org/chromium/chromium/src/+/main:cc/layers/render_surface_impl.cc>
fn layer_placement(
  viewport: CanvasViewport,
  content: SceneBounds,
  render: &BoxStyle,
  transform: Affine,
) -> Option<Placement> {
  let read = map_filter_bounds_at(
    &render.style.misc1_data.filter,
    viewport.bounds(),
    content,
    render.zoom(),
    transform,
    MapDirection::Reverse,
  );

  CanvasViewport::render_surface(read, content).map(CanvasViewport::placement)
}

#[cfg(test)]
mod tests {
  use std::error::Error;

  use super::{ScenePaint, paint_scene};
  use crate::{
    Bitmap, Canvas, Fonts, RenderOptions, geometry::Size, layout::node::Node, mul_div_255, render,
    scene::Scene, style::Style, viewport::Viewport,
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

  /// A box styled `css` in a container styled `backdrop` that fills `size`.
  fn boxed<'f>(
    fonts: &'f Fonts,
    size: (u32, u32),
    backdrop: &str,
    css: &str,
  ) -> Result<RenderOptions<'f>, Box<dyn Error>> {
    let element = |css: String, children: Vec<Node>| -> Result<Node, Box<dyn Error>> {
      let style = css
        .parse::<Style>()
        .map_err(|error| format!("{css}: {error:?}"))?;

      Ok(Node::container(children).with_style(style))
    };
    let styled = element(format!("position: absolute; {css}"), vec![])?;
    let root = element(
      format!("display: flex; position: relative; width: 100%; height: 100%; {backdrop}"),
      vec![styled],
    )?;

    Ok(
      RenderOptions::builder()
        .viewport(Viewport::new(size))
        .node(root)
        .fonts(fonts)
        .build(),
    )
  }

  /// [`boxed`] painted on 100 by 100 pixels.
  fn paint(backdrop: &str, css: &str) -> Result<Bitmap, Box<dyn Error>> {
    Ok(render(boxed(
      &Fonts::default(),
      (100, 100),
      backdrop,
      css,
    )?)?)
  }

  #[test]
  fn a_filter_reaching_past_the_pixmap_budget_keeps_to_the_canvas() -> TestResult {
    let image = paint(
      "",
      "left: -50px; top: 0px; width: 100px; height: 100px; background-color: #ffffff; \
         filter: blur(100000px)",
    )?;

    assert_eq!(image.dimensions(), (100, 100));
    Ok(())
  }

  /// A group's layer holds the last column and row a snapped box paints once scaled, which its
  /// bounds enclose in the box's own space before the scale.
  #[test]
  fn a_scaled_group_keeps_its_snapped_edge() -> TestResult {
    let image = paint(
      "",
      "left: 0; top: 0; width: 10.625px; height: 10.625px; background-color: red; \
         opacity: 0.5; transform: scale(3); transform-origin: 0 0",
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
    let image = render(boxed(
      &Fonts::default(),
      (9000, 100),
      "background-color: white",
      "left: 0; top: 0; width: 100%; height: 100%; backdrop-filter: brightness(0)",
    )?)?;

    assert_eq!(image.get_pixel(8999, 50)[..3], [0, 0, 0]);

    Ok(())
  }

  /// A backdrop blur whose padding passes the max texture size still filters the backdrop under
  /// the element, the padding giving way rather than the element.
  #[test]
  fn a_huge_backdrop_blur_keeps_the_element() -> TestResult {
    let image = paint(
      "background-image: linear-gradient(to right, red 30px, blue 30px)",
      "left: 10px; top: 10px; width: 40px; height: 40px; backdrop-filter: blur(20000px)",
    )?;
    let [red, _, blue, _] = *image.get_pixel(20, 30);

    assert!(red > 40 && blue > 40, "{red} {blue}");

    Ok(())
  }

  /// `css` on a 20px box at 10px, 10px under `transform`, painted on 100 by 100 pixels.
  fn paint_transformed(transform: &str, css: &str) -> Result<Bitmap, Box<dyn Error>> {
    paint(
      "",
      &format!(
        "left: 10px; top: 10px; width: 20px; height: 20px; transform: {transform}; \
         transform-origin: 0 0; {css}"
      ),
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
      "filter: blur(4px) drop-shadow(3px 2px 2px red) blur(2px)",
      "backdrop-filter: blur(4px) grayscale(1)",
      "filter: drop-shadow(30000px 0 0 black)",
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
        let fill = format!("background-color: red; {filter}");

        assert_eq!(
          paint_transformed(transform, &fill)?.dimensions(),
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
    let image = paint(
      "",
      "left: 0px; top: 0px; width: 100px; height: 100px; background-color: red; \
         transform-origin: 0 0; transform: skewX(89deg); filter: brightness(1)",
    )?;

    assert!(alphas(&image).iter().any(|&alpha| alpha > 0));
    Ok(())
  }

  /// A shadow cast far off the canvas widens the filter's bounds past the max texture size, and
  /// the surface still keeps the source the canvas shows, as cc clamps the source alone.
  #[test]
  fn a_shadow_cast_far_off_the_canvas_keeps_its_source() -> TestResult {
    let fill = "background-color: red; filter: drop-shadow(-10000px 0 0 black)";
    let alpha = alphas(&paint_transformed("none", fill)?);

    assert_eq!(alpha[(20 * 100) + 20], 255, "the box is drawn");
    Ok(())
  }

  /// A source far off the canvas still casts the shadow that lands on it, since the filter writes
  /// a new image over what reaches the canvas, as Skia's `FilterResult` does.
  #[test]
  fn a_source_far_off_the_canvas_casts_its_shadow_onto_it() -> TestResult {
    let image = paint(
      "",
      "left: -9990px; top: 10px; width: 20px; height: 20px; background-color: red; \
         filter: drop-shadow(10000px 0 0 black)",
    )?;
    let pixel = image.as_raw().as_chunks::<4>().0[(20 * 100) + 20];

    assert_eq!(pixel, [0, 0, 0, 255], "the shadow is drawn");
    Ok(())
  }

  /// A turned backdrop filter reads the canvas mirrored past its edge, so a blur at the canvas's
  /// edge samples the backdrop there rather than the transparency past it.
  #[test]
  fn a_turned_backdrop_blur_mirrors_the_canvas_edge() -> TestResult {
    let image = paint(
      "background-color: white",
      "left: -30px; top: 30px; width: 60px; height: 40px; transform: rotate(45deg); \
         backdrop-filter: blur(4px) brightness(0)",
    )?;
    let pixel = image.as_raw().as_chunks::<4>().0[(50 * 100) + 2];

    assert_eq!(pixel, [0, 0, 0, 255], "the edge is black");
    Ok(())
  }

  /// A drop shadow pads each axis by its own blur, so a blur stretched far along one axis keeps
  /// the narrow one's shadow.
  #[test]
  fn a_stretched_drop_shadow_keeps_its_narrow_axis() -> TestResult {
    let fill = "background-color: red; filter: drop-shadow(0 0 4px black)";
    let image = paint_transformed("scale(200, 1)", fill)?;
    let alpha = alphas(&image);

    // Just below the box, inside the vertical blur.
    assert!(alpha[(31 * 100) + 20] > 0, "the vertical blur is drawn");
    Ok(())
  }

  /// A huge element under a scale and a turn reads only the backdrop the canvas shows, so its
  /// upright layer stays within the pixmap budget.
  #[test]
  fn a_huge_turned_backdrop_filter_keeps_to_the_viewport() -> TestResult {
    let image = paint(
      "background-color: blue",
      "left: 0px; top: 0px; width: 100000px; height: 100000px; \
         transform: rotate(30deg) scale(40, 0.5); backdrop-filter: blur(20000px); \
         filter: blur(3px)",
    )?;

    assert_eq!(image.dimensions(), (100, 100));
    Ok(())
  }

  /// A box turned and stretched runs its blur upright in its own layer, so the blur follows the
  /// stretched axis rather than the canvas's.
  #[test]
  fn a_turned_stretched_blur_follows_the_element() -> TestResult {
    let fill = "background-color: red; filter: blur(2px)";
    let turned = alphas(&paint_transformed(
      "translate(50px, 20px) rotate(90deg) scale(3, 1)",
      fill,
    )?);
    let upright = alphas(&paint_transformed(
      "translate(30px, 20px) scale(1, 3)",
      fill,
    )?);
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
        Ok(alphas(&paint_transformed(transform, fill)?))
      };
      let masked = render_fill(&format!("background-color: white; mask-image: {gradient}"))?;
      let painted = render_fill(&format!("background-image: {gradient}"))?;
      let coverage = render_fill("background-color: white")?;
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
      Ok(alphas(&paint_transformed(
        "none",
        &format!("background-color: white; mask-image: {mask}"),
      )?))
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

  /// Blurs of a few sigmas around, inside and beside each other, groups and clips among them.
  #[test]
  fn blurred_layers_paint_the_same_in_bands() -> TestResult {
    let fonts = Fonts::default();
    let blur = |css: &str, children: Vec<Node>| -> Result<Node, Box<dyn Error>> {
      let style = format!("position: absolute; {css}")
        .parse::<Style>()
        .map_err(|error| format!("{css}: {error:?}"))?;

      Ok(Node::container(children).with_style(style))
    };
    let square = |left: i32, top: i32, color: &str| {
      blur(
        &format!(
          "left: {left}px; top: {top}px; width: 37px; height: 41px; background-color: {color}"
        ),
        vec![],
      )
    };
    let inner = |filter: &str, more: &str| {
      blur(
        &format!(
          "left: 11px; top: 7px; width: 90px; height: 130px; background-color: #3b82f680; filter: {filter}; {more}"
        ),
        vec![square(5, 60, "#ef4444")?, square(70, 90, "#22c55e80")?],
      )
    };

    for (outer, first, second, more) in [
      ("blur(20px)", "blur(9px)", "none", ""),
      ("blur(6px)", "blur(1px)", "blur(5px)", "opacity: 0.6"),
      (
        "blur(12px)",
        "blur(7px)",
        "blur(3px)",
        "overflow: hidden; border-radius: 20px",
      ),
      ("blur(8px)", "blur(5px)", "none", "transform: rotate(20deg)"),
      ("blur(8px)", "drop-shadow(9px 9px 4px red)", "blur(5px)", ""),
      ("none", "blur(9px)", "blur(30px)", ""),
      (
        "blur(20px)",
        "blur(5px)",
        "none",
        "backdrop-filter: blur(3px)",
      ),
      (
        "blur(8px) blur(4px)",
        "none",
        "blur(9px)",
        "backdrop-filter: blur(1px) brightness(.5) blur(4px)",
      ),
      (
        "blur(20px)",
        "blur(5px)",
        "none",
        "backdrop-filter: brightness(.5)",
      ),
      (
        "blur(13px)",
        "blur(5px) drop-shadow(-3px 6px 4px red)",
        "none",
        "transform: rotate(3deg)",
      ),
      ("blur(20px) blur(1px)", "blur(9px) blur(7px)", "none", ""),
      (
        "blur(1px) blur(20px)",
        "blur(9px)",
        "none",
        "mask-image: linear-gradient(red, transparent)",
      ),
      (
        "blur(13px) drop-shadow(5px 3px 4px red)",
        "blur(9px)",
        "none",
        "overflow: hidden",
      ),
      (
        "drop-shadow(-5px 3px 4px red) blur(13px)",
        "blur(9px)",
        "none",
        "transform: rotate(11deg)",
      ),
      (
        "blur(12px)",
        "drop-shadow(-3px -9px 10px red)",
        "blur(5px)",
        "opacity: .6",
      ),
      (
        "blur(20px) saturate(180%)",
        "invert(1) blur(3px) opacity(0.5)",
        "grayscale(1)",
        "",
      ),
      (
        "contrast(2) blur(9px)",
        "blur(12px) sepia(1)",
        "blur(1px) invert(1)",
        "",
      ),
    ] {
      let root = blur(
        &format!(
          "left: -30px; top: -20px; width: 170px; height: 190px; background-color: #a855f740; filter: {outer}"
        ),
        vec![
          square(29, 24, "#ef9644b0")?,
          inner(first, more)?,
          inner(second, "left: 60px; opacity: 0.8")?,
        ],
      )?;
      let options = RenderOptions::builder()
        .viewport(Viewport::new((120, 110)))
        .node(root)
        .fonts(&fonts)
        .build();
      let scene = Scene::lay_out(options.into_render_tree(), Viewport::new((120, 110)), true)?;
      let paint = |band_pixels| -> Result<_, Box<dyn Error>> {
        let mut canvas = Canvas::new(Size::new(120, 110));

        ScenePaint::new(scene.view()).paint_in_bands(&mut canvas, band_pixels)?;
        Ok((canvas.largest_layer, canvas.into_inner()?))
      };
      let (whole_layer, whole) = paint(u32::MAX)?;

      assert!(whole.as_raw().iter().any(|&byte| byte != 0));
      for band_pixels in [1, 3_000, 9_000] {
        let (layer, banded) = paint(band_pixels)?;

        assert!(
          banded.as_raw() == whole.as_raw(),
          "{outer} {first} {second} {more} by {band_pixels}"
        );
        assert!(
          layer < whole_layer,
          "{outer} {first} {second} {more} by {band_pixels}"
        );
      }
    }
    Ok(())
  }

  #[test]
  fn filtered_bands_keep_ink_outside_each_edge() -> TestResult {
    let fonts = Fonts::default();
    let style = |css: &str| {
      css
        .parse::<Style>()
        .map_err(|error| format!("{css}: {error:?}"))
    };
    for turn in [0, 3] {
      for dpr in [1, 2] {
        for (left, top, dx, dy) in [
          (-17, 20, 18, 0),
          (65, 20, -18, 0),
          (20, -17, 0, 18),
          (20, 65, 0, -18),
        ] {
          for filters in [
            format!("drop-shadow({dx}px {dy}px 4px red) blur(5px)"),
            format!("blur(5px) drop-shadow({dx}px {dy}px 4px red)"),
            "blur(6px) blur(3px)".to_string(),
          ] {
            let square = Node::container(vec![]).with_style(style(&format!(
              "position: absolute; width: 16px; height: 16px; left: {}px; top: {}px; background: blue",
              left + 32, top + 32,
            ))?);
            let layer = Node::container(vec![square]).with_style(style(&format!(
              "position: absolute; left: -32px; top: -32px; width: 128px; height: 128px; \
               overflow: hidden; transform: rotate({turn}deg); filter: {filters}"
            ))?);
            let root = Node::container(vec![layer])
              .with_style(style("width: 64px; height: 64px; filter: blur(4px)")?);
            let viewport = Viewport::new((64 * dpr, 64 * dpr)).with_device_pixel_ratio(dpr as f32);
            let options = RenderOptions::builder()
              .viewport(viewport)
              .node(root)
              .fonts(&fonts)
              .build();
            let scene = Scene::lay_out(options.into_render_tree(), viewport, true)?;
            let draw = |pixels| -> Result<_, Box<dyn Error>> {
              let mut canvas = Canvas::new(Size::new(64 * dpr, 64 * dpr));
              ScenePaint::new(scene.view()).paint_in_bands(&mut canvas, pixels)?;
              Ok(canvas.into_inner()?)
            };
            let whole = draw(u32::MAX)?;
            let bands = draw(1_024)?;
            assert!(whole.as_raw().as_chunks::<4>().0.iter().any(|p| p[3] > 0));
            assert!(
              whole.as_raw() == bands.as_raw(),
              "{left},{top} {filters} dpr {dpr} rotate {turn}"
            );
          }
        }
      }
    }
    Ok(())
  }

  #[test]
  fn multiple_shadows_read_the_source_once() -> TestResult {
    let fonts = Fonts::default();
    for count in [1, 4, 8] {
      let shadows = "drop-shadow(1px 1px 4px #0f08) ".repeat(count);
      let style = format!("position: absolute; left: -48px; top: -48px; width: 160px; height: 160px; background: red; filter: {shadows}")
        .parse::<Style>().map_err(|error| format!("{error:?}"))?;
      let viewport = Viewport::new((64, 64));
      let options = RenderOptions::builder()
        .viewport(viewport)
        .node(Node::container(vec![]).with_style(style))
        .fonts(&fonts)
        .build();
      let scene = Scene::lay_out(options.into_render_tree(), viewport, true)?;
      let mut canvas = Canvas::new(Size::new(64, 64));
      ScenePaint::new(scene.view()).paint_in_bands(&mut canvas, 1024)?;
      assert!(canvas.largest_layer > 0);
      assert_eq!(canvas.layer_pixels, canvas.largest_layer, "{count} shadows");
    }
    Ok(())
  }

  /// A blur reads far around the canvas, and one inside another reads twice as far.
  #[test]
  fn wide_blurs_hold_no_layer_of_all_they_read() -> TestResult {
    let fonts = Fonts::default();
    let blurred = |at: &str, children: Vec<Node>| -> Result<Node, Box<dyn Error>> {
      let style = format!(
        "position: absolute; left: {at}; top: {at}; width: 8192px; height: 8192px; \
         background-color: red; filter: blur(532px)"
      )
      .parse::<Style>()
      .map_err(|error| format!("{error:?}"))?;

      Ok(Node::container(children).with_style(style))
    };
    let options = RenderOptions::builder()
      .viewport(Viewport::new((32, 32)))
      .node(blurred("-4096px", vec![blurred("0", vec![])?])?)
      .fonts(&fonts)
      .build();
    let scene = Scene::lay_out(options.into_render_tree(), Viewport::new((32, 32)), true)?;
    let mut canvas = Canvas::new(Size::new(32, 32));

    paint_scene(&scene, &mut canvas)?;
    assert!(
      canvas.largest_layer <= 6_000_000,
      "{}",
      canvas.largest_layer
    );
    Ok(())
  }

  #[test]
  fn a_group_that_paints_nothing_on_the_canvas_takes_no_layer() -> TestResult {
    for style in [
      "opacity: 0.5; width: 0px; height: 0px",
      "opacity: 0.5; width: 9px; height: 9px; background-color: #ff0000",
      "filter: blur(2px); width: 9px; height: 9px; background-color: #ff0000",
    ] {
      let fonts = Fonts::default();
      let css = format!("left: -50px; top: 0; {style}");
      let options = boxed(&fonts, (100, 100), "", &css)?;
      let scene = Scene::lay_out(options.into_render_tree(), Viewport::new((100, 100)), true)?;
      let mut canvas = Canvas::new(Size::new(100, 100));

      paint_scene(&scene, &mut canvas)?;
      assert_eq!(canvas.layer_pixels, 0, "{style}");
      assert!(canvas.into_inner()?.as_raw().iter().all(|&byte| byte == 0));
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
