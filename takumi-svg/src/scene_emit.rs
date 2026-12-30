//! Scene-driven SVG emission: the paint chunks takumi-core flattens a scene into — the same paint
//! order, clips and effects the raster backend consumes — written as nested groups.
//!
//! Each chunk is placed by its transform relative to the groups open around it, so a pure
//! translation folds into the draw origin to keep the output compact, and a rotation or scale
//! becomes a group's `transform`.

use std::io;

use takumi_core::{
  geometry::Point,
  paint_chunk::{ChunkPart, ConversionContext, PaintChunk, PropertySink},
  paint_property::{ClipId, ClipKind, ClipNode, EffectId, EffectKind, EffectNode},
  painter::{
    BoxFrame, BoxPainter, OwnContent, TableDecorations, TextClip, paint_collapsed_borders,
  },
  scene::{NodePaint, Scene},
  style::{Affine, Filter},
};

use crate::{
  SvgDocument,
  render::{DocumentDevice, PlacedBox, emit_background, open_effect_stage},
};

/// A scene, emitted in paint order.
pub(crate) struct SceneEmitter<'a> {
  pub(crate) scene: &'a Scene,
}

impl<'a> SceneEmitter<'a> {
  pub(crate) fn emit(&self, doc: &mut SvgDocument) -> io::Result<()> {
    let chunks = PaintChunk::in_paint_order(&self.scene.contexts);
    let owners = PaintChunk::effect_owners(&chunks, &self.scene.properties);

    self.emit_chunks(&chunks, &chunks, &owners, true, doc)
  }

  /// Emits `emitted`, a prefix of the scene's `chunks`, entering their clips and effects. Only a
  /// top-level pass replays backdrops, since a replay would replay again for each nested one.
  fn emit_chunks(
    &self,
    chunks: &[PaintChunk<'a>],
    emitted: &[PaintChunk<'a>],
    owners: &[Option<&'a NodePaint>],
    backdrops: bool,
    doc: &mut SvgDocument,
  ) -> io::Result<()> {
    let base = doc.transform();
    let mut conversion = ConversionContext::new(&self.scene.properties);
    let mut writer = ChunkWriter {
      emitter: self,
      chunks,
      owners,
      backdrops,
      base,
      doc,
      depths: Vec::new(),
      result: Ok(()),
    };

    for chunk in emitted {
      conversion.switch_to(chunk.state(), &mut writer);
      if writer.result.is_ok() {
        writer.result = writer.emit(chunk);
      }
    }

    conversion.finish(&mut writer);
    writer.result
  }

  /// The box `paint` names, placed relative to `current`, with the transform its group needs
  /// beyond a translation.
  fn place(&self, paint: &NodePaint, current: Affine) -> Option<(PlacedBox<'a>, Affine)> {
    let node = paint.resolve(&self.scene.boxes);
    let layout = paint.layout(&self.scene.results).ok()?;
    let relative = current.invert().unwrap_or(Affine::IDENTITY) * paint.transform;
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

/// A [`PropertySink`] writing chunks into an [`SvgDocument`].
struct ChunkWriter<'e, 'a, 'd> {
  emitter: &'e SceneEmitter<'a>,
  chunks: &'e [PaintChunk<'a>],
  owners: &'e [Option<&'a NodePaint>],
  backdrops: bool,
  /// The document transform the scene's transforms are relative to.
  base: Affine,
  doc: &'d mut SvgDocument,
  /// How deep the document was before each open clip and effect.
  depths: Vec<usize>,
  /// The first error.
  result: io::Result<()>,
}

impl ChunkWriter<'_, '_, '_> {
  /// The transform the open groups add to the scene's space.
  fn current(&self) -> Affine {
    self.base.invert().unwrap_or(Affine::IDENTITY) * self.doc.transform()
  }

  /// Writes one chunk under the groups already open.
  fn emit(&mut self, chunk: &PaintChunk<'_>) -> io::Result<()> {
    let Some((placed, group_transform)) = self.emitter.place(chunk.node, self.current()) else {
      return Ok(());
    };
    let scene = self.emitter.scene;
    let doc = &mut *self.doc;
    let depth = doc.depth();

    doc.open_transformed(group_transform);
    match chunk.part {
      ChunkPart::Canvas => {
        if let Some(painter) = BoxPainter::of_canvas(chunk.node, placed.node) {
          emit_background(&painter, placed.frame, None, doc)?;
        }
      }
      ChunkPart::Decorations => {
        let text_clip = TextClip::of(
          &scene.boxes,
          &scene.results,
          chunk.node,
          &placed.node.context,
        )
        .map_err(io::Error::other)?;
        let table = TableDecorations::of(&scene.boxes, &scene.results, chunk.node)
          .map_err(io::Error::other)?;

        placed.emit_decorations(text_clip.as_ref(), table, doc)?;
      }
      ChunkPart::CollapsedBorders => paint_collapsed_borders(
        placed.node,
        &scene.results,
        chunk.node,
        placed.frame.translation(),
        None,
        &mut DocumentDevice::new(doc),
      )
      .map_err(io::Error::other)?,
      ChunkPart::Content => placed.emit_own_content(
        OwnContent::of_paint(scene.view(), placed.node, chunk.node),
        doc,
      )?,
      ChunkPart::InlineOutlines(range) => placed.emit_inline_outlines(
        OwnContent::of_paint(scene.view(), placed.node, chunk.node),
        range,
        doc,
      ),
      ChunkPart::Outline => placed.emit_outline(doc),
    }
    doc.close_to(depth);
    Ok(())
  }

  /// Emits the backdrop before opening effect groups, which SVG does not apply to it.
  fn open_effect(&mut self, paint: &NodePaint, kind: EffectKind) {
    let Some((placed, group_transform)) = self.emitter.place(paint, self.current()) else {
      return;
    };

    if kind == EffectKind::Group
      && self.backdrops
      && !placed
        .node
        .context
        .style
        .misc1_data
        .backdrop_filter
        .is_empty()
    {
      self.emit_backdrop(&placed, paint, group_transform);
    }
    open_effect_stage(&placed, group_transform, kind, self.doc);
  }

  /// Emits `placed`'s backdrop: the chunks before its own, filtered and clipped to its border box,
  /// since SVG has no backdrop source of its own.
  fn emit_backdrop(&mut self, placed: &PlacedBox, paint: &NodePaint, group_transform: Affine) {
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
    // The replay is emitted in the scene's space; cancel the groups open around it.
    doc.open_transformed(
      (self.base.invert().unwrap_or(Affine::IDENTITY) * doc.transform())
        .invert()
        .unwrap_or(Affine::IDENTITY),
    );

    let start = self
      .chunks
      .iter()
      .position(|chunk| chunk.node.subtree == paint.subtree)
      .unwrap_or(self.chunks.len());

    let result =
      self
        .emitter
        .emit_chunks(self.chunks, &self.chunks[..start], self.owners, false, doc);

    doc.close_to(depth);
    if self.result.is_ok() {
      self.result = result;
    }
  }

  fn close(&mut self) {
    if let Some(depth) = self.depths.pop() {
      self.doc.close_to(depth);
    }
  }
}

impl PropertySink for ChunkWriter<'_, '_, '_> {
  fn push_clip(&mut self, _id: ClipId, clip: &ClipNode) {
    let (ClipKind::Shape(shape) | ClipKind::ClipPath(shape)) = &clip.kind else {
      return;
    };
    let relative = self.current().invert().unwrap_or(Affine::IDENTITY) * clip.transform;

    self.depths.push(self.doc.depth());

    let reference = self.doc.clip_shape(shape, relative);

    self.doc.open_clipped(&reference);
  }

  fn pop_clip(&mut self, clip: &ClipNode) {
    if !matches!(clip.kind, ClipKind::PixelMovingFilter(_)) {
      self.close();
    }
  }

  fn begin_effect(&mut self, id: EffectId, effect: &EffectNode) {
    self.depths.push(self.doc.depth());
    if let Some(owner) = self.owners[id.index()] {
      self.open_effect(owner, effect.kind);
    }
  }

  fn end_effect(&mut self) {
    self.close();
  }
}
