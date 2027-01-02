//! Scene-driven SVG emission: the paint chunks takumi-core flattens a scene into — the same paint
//! order, clips and effects the raster backend consumes — written as nested groups.
//!
//! Each chunk is placed by its transform relative to the groups open around it, so a pure
//! translation folds into the draw origin to keep the output compact, and a rotation or scale
//! becomes a group's `transform`.

use std::{io, slice};

#[cfg(feature = "native-motion")]
use takumi_core::diagnostics::WarningKind;
use takumi_core::{
  geometry::Point,
  paint_chunk::{ChunkPart, ConversionContext, PaintChunk, PropertySink},
  paint_property::{ClipId, ClipKind, ClipNode, EffectId, EffectKind, EffectNode},
  painter::{
    BoxFrame, BoxPainter, OwnContent, TableDecorations, TextClip, paint_collapsed_borders,
  },
  scene::{NodePaint, PageWindow, SceneView},
  style::{Affine, FillRule, Filter},
};

use crate::{
  Frame, SvgDocument,
  render::{DocumentDevice, PlacedBox, emit_background, open_effect_stage},
};

/// A scene, emitted in paint order.
pub(crate) struct SceneEmitter<'a> {
  pub(crate) scene: SceneView<'a>,
  /// Transform from scene space to page space (`Affine::IDENTITY` for standalone renders).
  pub(crate) base: Affine,
  /// Page window filtering which chunks, lines, and foreign bleed this emit shows.
  pub(crate) window: PageWindow,
}

impl<'a> SceneEmitter<'a> {
  pub(crate) fn emit(&self, doc: &mut SvgDocument) -> io::Result<()> {
    let chunks = PaintChunk::in_paint_order(self.scene.contexts);
    let owners = PaintChunk::effect_owners(&chunks, self.scene.properties);
    let visible = self.window.visible_chunks(&chunks, &owners, self.scene);
    let foreign_clip = self
      .window
      .area()
      .and_then(|area| area.transformed(self.base))
      .map(|rect| (rect.left, rect.top, rect.width(), rect.height()));
    let mut conversion = ConversionContext::new(self.scene.properties);
    let mut writer = ChunkWriter {
      emitter: self,
      owners,
      layers: vec![Layer::new(
        doc,
        doc.depth(),
        doc.out.len(),
        #[cfg(feature = "native-motion")]
        Affine::IDENTITY,
      )],
      #[cfg(feature = "native-motion")]
      space: Affine::IDENTITY,
      doc,
    };

    let mut clipped = false;
    for (index, chunk) in chunks.iter().enumerate() {
      let Some(chunk_window) = visible.window_for(index) else {
        continue;
      };
      let foreign = self.window.is_foreign_node(chunk.node);
      if let Some(rect) = foreign_clip
        && foreign != clipped
      {
        conversion.switch_to(Default::default(), &mut writer);
        if foreign {
          writer.push_rect_clip(rect);
        } else {
          writer.close();
        }
        clipped = foreign;
      }
      conversion.switch_to(chunk.state(), &mut writer);
      writer.emit(chunk, chunk_window)?;
    }

    conversion.finish(&mut writer);
    if clipped {
      writer.close();
    }
    Ok(())
  }

  /// The box `paint` names, placed relative to `current`, with the transform its group needs
  /// beyond a translation.
  fn place(
    &self,
    paint: &NodePaint,
    current: Affine,
    #[cfg(feature = "native-motion")] space: Affine,
  ) -> Option<(PlacedBox<'a>, Affine)> {
    let node = paint.resolve(self.scene.boxes);
    let layout = paint.layout(self.scene.results).ok()?;
    #[cfg(feature = "native-motion")]
    let world = space * paint.transform;
    #[cfg(not(feature = "native-motion"))]
    let world = paint.transform;
    let relative = current.invert().unwrap_or(Affine::IDENTITY) * self.base * world;
    let (origin, group_transform) = if relative.only_translation() {
      (
        Point {
          x: relative.x,
          y: relative.y,
        },
        Affine::IDENTITY,
      )
    } else {
      (Point::ZERO, relative)
    };

    Some((
      PlacedBox::new(node, BoxFrame::new(layout, origin)),
      group_transform,
    ))
  }
}

/// The page, or a clip or effect open on it, and what it has drawn.
///
/// SVG has no backdrop to filter, so a backdrop draws everything before it once more. What the
/// layers drew since the backdrop before it is wrapped in groups with ids where it stands, and
/// each backdrop puts the layers together again from `<use>` elements.
struct Layer {
  /// How deep the document was before its groups.
  depth: usize,
  /// Where its groups start.
  start: usize,
  /// The start tags of its groups.
  tags: Vec<String>,
  /// Where what it drew without an id yet starts.
  unnamed: usize,
  /// What it drew before that, in order.
  drawings: Vec<Drawing>,
  /// Whether a chunk painted in it.
  painted: bool,
  /// Whether a backdrop stands in it, which later backdrops leave out.
  holds_backdrop: bool,
  #[cfg(feature = "native-motion")]
  saved_space: Affine,
}

/// A group drawn again by its id.
struct Drawing {
  id: u32,
  /// How many drawings it joins. Two that join as many become one, so a layer keeps few.
  joined: usize,
}

impl Layer {
  /// The layer of the groups opened since the document was `depth` deep and ended at `start`.
  fn new(
    doc: &SvgDocument,
    depth: usize,
    start: usize,
    #[cfg(feature = "native-motion")] saved_space: Affine,
  ) -> Self {
    Self {
      depth,
      start,
      tags: doc.start_tags(depth).map(str::to_owned).collect(),
      unnamed: doc.content_start(depth),
      drawings: Vec::new(),
      painted: false,
      holds_backdrop: false,
      #[cfg(feature = "native-motion")]
      saved_space,
    }
  }

  /// Adds the drawing `id` names after the others.
  fn add_drawing(&mut self, id: u32, doc: &mut SvgDocument) {
    let mut drawing = Drawing { id, joined: 1 };

    while let Some(before) = self
      .drawings
      .pop_if(|before| before.joined == drawing.joined)
    {
      drawing = Drawing {
        id: doc.define_drawing(|doc| {
          doc.use_drawing(before.id);
          doc.use_drawing(drawing.id);
        }),
        joined: before.joined + drawing.joined,
      };
    }

    self.drawings.push(drawing);
  }

  /// Draws `layers`, each inside the one before it, once more.
  fn draw_again(layers: &[Self], doc: &mut SvgDocument) {
    let depth = doc.depth();

    for layer in layers {
      for tag in &layer.tags {
        doc.open_again(tag);
      }
      for drawing in &layer.drawings {
        doc.use_drawing(drawing.id);
      }
    }

    doc.close_to(depth);
  }
}

/// A [`PropertySink`] writing chunks into an [`SvgDocument`].
struct ChunkWriter<'e, 'a, 'd> {
  emitter: &'e SceneEmitter<'a>,
  owners: Vec<Option<&'a NodePaint>>,
  doc: &'d mut SvgDocument,
  /// The page and each clip and effect open on it, innermost last.
  layers: Vec<Layer>,
  #[cfg(feature = "native-motion")]
  space: Affine,
}

impl ChunkWriter<'_, '_, '_> {
  /// Writes one chunk under the groups already open.
  fn emit(&mut self, chunk: &PaintChunk<'_>, window: PageWindow) -> io::Result<()> {
    let Some((placed, group_transform)) = self.emitter.place(
      chunk.node,
      self.doc.transform(),
      #[cfg(feature = "native-motion")]
      self.space,
    ) else {
      return Ok(());
    };
    let scene = self.emitter.scene;
    let doc = &mut *self.doc;
    let depth = doc.depth();

    if group_transform.is_identity() && chunk.is_empty_table_decoration(scene.boxes) {
      return Ok(());
    }
    doc.open_transformed(group_transform);
    match chunk.part {
      ChunkPart::Canvas => {
        if let Some(painter) = BoxPainter::of_canvas(chunk.node, placed.node) {
          emit_background(&painter, placed.frame, None, doc).map_err(io::Error::other)?;
        }
      }
      ChunkPart::Decorations => {
        let text_clip = TextClip::of(scene.boxes, scene.results, chunk.node, &placed.node.context)
          .map_err(io::Error::other)?;
        let table =
          TableDecorations::of(scene.boxes, scene.results, chunk.node).map_err(io::Error::other)?;

        placed.emit_decorations(text_clip.as_ref(), table, doc)?;
      }
      ChunkPart::CollapsedBorders => paint_collapsed_borders(
        placed.node,
        scene.results,
        chunk.node,
        placed.frame.translation(),
        window.local_y_range(chunk.node.transform),
        &mut DocumentDevice::new(doc),
      )
      .map_err(io::Error::other)?,
      ChunkPart::Content => placed.emit_own_content(
        OwnContent::of_paint(scene, placed.node, chunk.node),
        chunk.node.transform,
        window,
        doc,
      )?,
      ChunkPart::InlineOutlines(range) => placed.emit_inline_outlines(
        OwnContent::of_paint(scene, placed.node, chunk.node),
        range,
        chunk.node.transform,
        window,
        doc,
      ),
      ChunkPart::Outline => placed.emit_outline(doc),
    }
    doc.close_to(depth);
    if let Some(layer) = self.layers.last_mut() {
      layer.painted = true;
    }
    Ok(())
  }

  /// Emits `placed`'s backdrop: everything drawn before it, filtered and clipped to its border box,
  /// since SVG has no backdrop source of its own. The backdrops before it are left out, since each
  /// would draw those before it again.
  fn emit_backdrop(&mut self, placed: &PlacedBox, group_transform: Affine) {
    let context = &placed.node.context;
    let size = placed.frame.layout.size;
    let filters: Vec<Filter> = context
      .style
      .misc1_data
      .backdrop_filter
      .iter()
      .filter(|f| !f.is_drop_shadow())
      .cloned()
      .collect();

    if filters.is_empty() || size.width <= 0.0 || size.height <= 0.0 {
      return;
    }

    self.name_drawings();
    for layer in &mut self.layers {
      layer.holds_backdrop = true;
    }

    let doc = &mut *self.doc;
    let depth = doc.depth();
    let border_box_path = placed.border_box_path_data();

    doc.open_transformed(group_transform);
    doc.open_clipped_to(&border_box_path);
    placed.open_mask_group(doc);

    // Restore the alpha a blur feathers at the backdrop's edges, except for `opacity()`.
    let restore_alpha = !filters.iter().any(|f| matches!(f, Filter::Opacity(_)));
    let filter_refs = doc.filter(&filters, context, restore_alpha);

    doc.open_filtered(&filter_refs);
    // The filter reads only the backdrop inside the border box, as browsers do.
    doc.open_clipped_to(&border_box_path);
    // What is drawn again stands in the scene's space, so the groups open around it are cancelled.
    doc.open_transformed(doc.transform().invert().unwrap_or(Affine::IDENTITY));

    // A layer nothing painted in yet, such as the element's own filter, is no part of the backdrop.
    let painted = self.layers.iter().rposition(|layer| layer.painted);

    Layer::draw_again(&self.layers[..painted.map_or(0, |last| last + 1)], doc);
    doc.close_to(depth);
    if let Some(layer) = self.layers.last_mut() {
      layer.unnamed = doc.out.len();
    }
  }

  /// Gives what each layer drew since the last backdrop an id.
  fn name_drawings(&mut self) {
    let doc = &mut *self.doc;
    let end = doc.out.len();
    let ends: Vec<usize> = self
      .layers
      .iter()
      .skip(1)
      .map(|layer| layer.start)
      .chain([end])
      .collect();
    let Some(first) = self
      .layers
      .iter()
      .zip(&ends)
      .position(|(layer, &end)| layer.unnamed < end)
    else {
      return;
    };
    let from = self.layers[first].unnamed;
    let mut text = String::with_capacity(end - from);
    let mut written = from;
    let mut named = Vec::new();

    for (index, (layer, &end)) in self.layers.iter_mut().zip(&ends).enumerate().skip(first) {
      if index > first {
        layer.start = from + text.len();
      }

      text.push_str(&doc.out[written..layer.unnamed]);

      if layer.unnamed < end {
        named.push((index, doc.name_drawing(layer.unnamed..end, &mut text)));
      }

      layer.unnamed = from + text.len();
      written = end;
    }

    doc.out.truncate(from);
    doc.out.push_str(&text);

    for (index, id) in named {
      self.layers[index].add_drawing(id, doc);
    }
  }

  /// Closes the innermost clip or effect. One that holds a backdrop is drawn again without it.
  fn close(&mut self) {
    let holds_backdrop = self.layers.last().is_some_and(|layer| layer.holds_backdrop);

    if holds_backdrop {
      self.name_drawings();
    }

    let Some(layer) = self.layers.pop() else {
      return;
    };
    #[cfg(feature = "native-motion")]
    {
      self.space = layer.saved_space;
    }
    let drawing = (holds_backdrop && layer.painted).then(|| {
      self
        .doc
        .define_drawing(|doc| Layer::draw_again(slice::from_ref(&layer), doc))
    });

    self.doc.close_to(layer.depth);

    let Some(outer) = self.layers.last_mut() else {
      return;
    };

    outer.painted |= layer.painted;
    if let Some(id) = drawing {
      outer.add_drawing(id, self.doc);
    }
    if holds_backdrop {
      outer.unnamed = self.doc.out.len();
    }
  }

  fn push_rect_clip(&mut self, (x, y, width, height): (f32, f32, f32, f32)) {
    let (depth, start) = (self.doc.depth(), self.doc.out.len());
    let path = Frame::new(x, y, width, height).path_data();
    let reference = self.doc.clip_path(&path, FillRule::NonZero, false);

    self.doc.open_clipped(&reference);
    self.layers.push(Layer::new(
      self.doc,
      depth,
      start,
      #[cfg(feature = "native-motion")]
      self.space,
    ));
  }
}

impl PropertySink for ChunkWriter<'_, '_, '_> {
  fn push_clip(&mut self, _id: ClipId, clip: &ClipNode) {
    let Some(shape) = clip.kind.shape() else {
      return;
    };
    #[cfg(feature = "native-motion")]
    let world_clip = self.space * clip.transform;
    #[cfg(not(feature = "native-motion"))]
    let world_clip = clip.transform;
    let relative =
      self.doc.transform().invert().unwrap_or(Affine::IDENTITY) * self.emitter.base * world_clip;

    let (depth, start) = (self.doc.depth(), self.doc.out.len());
    let reference = self.doc.clip_shape(shape, relative);

    self.doc.open_clipped(&reference);
    self.layers.push(Layer::new(
      self.doc,
      depth,
      start,
      #[cfg(feature = "native-motion")]
      self.space,
    ));
  }

  fn pop_clip(&mut self, clip: &ClipNode) {
    if !matches!(clip.kind, ClipKind::PixelMovingFilter(_)) {
      self.close();
    }
  }

  fn begin_effect(&mut self, id: EffectId, effect: &EffectNode) {
    #[cfg(feature = "native-motion")]
    let saved_space = self.space;
    #[cfg(feature = "native-motion")]
    if let EffectKind::Projective(pid) = effect.kind {
      let (depth, start) = (self.doc.depth(), self.doc.out.len());
      if let Some(owner) = self.owners[id.index()] {
        let node = owner.resolve(self.emitter.scene.boxes);
        node
          .context
          .resources
          .warnings()
          .push_once("svg-perspective", || WarningKind::UnsupportedValue {
            message:
              "SVG does not support 3D perspective transforms; using a 2D affine approximation."
                .to_owned(),
          });
      }
      let affine = self
        .emitter
        .scene
        .properties
        .projective(pid)
        .best_affine()
        .unwrap_or(Affine::IDENTITY);
      let world = self.space * affine;
      let relative =
        self.doc.transform().invert().unwrap_or(Affine::IDENTITY) * self.emitter.base * world;
      self.doc.open_transformed(relative);
      self.space = world;
      self
        .layers
        .push(Layer::new(self.doc, depth, start, saved_space));
      return;
    }

    let placed = self.owners[id.index()].and_then(|owner| {
      self.emitter.place(
        owner,
        self.doc.transform(),
        #[cfg(feature = "native-motion")]
        self.space,
      )
    });

    if let Some((placed, group_transform)) = &placed
      && effect.kind == EffectKind::Group
    {
      self.emit_backdrop(placed, *group_transform);
    }

    let (depth, start) = (self.doc.depth(), self.doc.out.len());

    if let Some((placed, group_transform)) = &placed {
      open_effect_stage(placed, *group_transform, effect.kind, self.doc);
    }
    self.layers.push(Layer::new(
      self.doc,
      depth,
      start,
      #[cfg(feature = "native-motion")]
      saved_space,
    ));
  }

  fn end_effect(&mut self) {
    self.close();
  }
}
