//! Walks the stacking-context scene in paint order, recording each node and the steps that
//! paint it.

use super::{
  document::{
    DrawPart, Drawable, Effects, ElementInfo, ImageSource, NodeKind, Paint, PaintFilter,
    PaintGlyph, PaintNode, PaintRect, PaintStep, Role, Sampling, Shape, TextRun, Unpainted,
    UnpaintedReason,
  },
  fonts::FontTable,
  outlines::Outlines,
  record::Recorder,
};
use crate::{
  context::{BoxStyle, ResolvedStyle},
  error::{Error, Result},
  geometry::{ComputedLayout, Point, Size},
  layout::{
    background_image_geometry::{BoxBackgroundPaintContext, FillLayers},
    inline::InlineBackgroundFragment,
    inline_box::ReplacedInlineBox,
    node::{ImageData, ImageSourceInput},
    tree::RenderNode,
  },
  paint_chunk::{ChunkPart, ConversionContext, OutlineRange, PaintChunk, PropertySink},
  paint_property::{ClipId, ClipKind, ClipNode, EffectId, EffectKind, EffectNode},
  painter::{
    BackgroundClipArea, BoxFrame, BoxPainter, CellBackground, FillShape, InlineLines, OverflowClip,
    OwnContent, PaintDevice, PaintedInline, TableDecorations, TextClip, paint_collapsed_borders,
  },
  resources::image::{ImageSource as LoadedImage, sniff_mime, to_data_url},
  scene::{NodePaint, Scene},
  sort_key::sort_by,
  style::{Affine, BackgroundImage, Display, Filter, Isolation, TextAlign, ToCss},
};
use rustc_hash::FxHashMap;

/// What one box paints of a block's inline text, as the walker records it: the block, the lines,
/// where the block sits, and the baselines that number its lines.
#[derive(Clone, Copy)]
struct InlineText<'t> {
  block: &'t RenderNode,
  lines: &'t InlineLines<'t>,
  /// Maps the block's border box onto the page.
  transform: Affine,
  /// The block, at its border box's origin.
  frame: BoxFrame,
  baselines: &'t [f32],
}

/// A render node placed in the document, inside the box `parent`.
#[derive(Clone, Copy)]
struct Placed<'n> {
  node: &'n RenderNode,
  layout: ComputedLayout,
  transform: Affine,
  parent: usize,
}

/// Builds a document's nodes and steps from laid-out scenes.
pub(super) struct Walker<'s> {
  scene: &'s Scene,
  pub(super) fonts: FontTable,
  pub(super) nodes: Vec<PaintNode>,
  pub(super) steps: Vec<PaintStep>,
  pub(super) outlines: Outlines,
  /// Preorder of the box that determines each node's place among its siblings.
  orders: Vec<Option<usize>>,
}

impl<'s> Walker<'s> {
  /// A walker with `root` as its first node.
  pub(super) fn new(scene: &'s Scene, root: Option<PaintNode>) -> Self {
    let mut walker = Self {
      fonts: FontTable::default(),
      nodes: Vec::new(),
      steps: Vec::new(),
      outlines: Outlines::default(),
      scene,
      orders: Vec::new(),
    };

    if let Some(root) = root {
      walker.add(root, None);
    }
    walker
  }

  /// Records the chunks under their clips and effects.
  pub(super) fn walk(&mut self) -> Result<()> {
    let scene = self.scene;
    let chunks = PaintChunk::in_paint_order(&scene.contexts);
    let owners = PaintChunk::effect_owners(&chunks, &scene.properties);
    let paints: FxHashMap<usize, &NodePaint> = chunks
      .iter()
      .map(|chunk| (chunk.node.subtree.start, chunk.node))
      .collect();
    let mut conversion = ConversionContext::new(&scene.properties);
    let mut writer = StepWriter {
      walker: self,
      owners: &owners,
      paints: &paints,
      boxes: FxHashMap::default(),
      open: Vec::new(),
      error: None,
    };

    for chunk in &chunks {
      conversion.switch_to(chunk.state(), &mut writer);
      writer.chunk(chunk);
    }

    conversion.finish(&mut writer);
    writer.error.map_or(Ok(()), Err)
  }

  /// Records a box as a node without steps, its background shown through `text_clip` when it has
  /// one, and returns the node.
  fn record_box(
    &mut self,
    node: &RenderNode,
    (layout, inline_layer): (ComputedLayout, bool),
    transform: Affine,
    text_clip: Option<&TextClip>,
    table: &TableDecorations,
  ) -> Result<usize> {
    let context = &node.context;
    let painter = BoxPainter::new(context, layout);
    let size = layout.size;
    // An inline layer's fragments paint its backgrounds, borders, and outline as its content, and
    // its `display: inline` box has no overflow to clip.
    let drawables = if node.paints_own_box() && !inline_layer {
      decorations(&painter, layout, transform, text_clip, table)?
    } else {
      Vec::new()
    };
    let outline = painter
      .pending_outline(Point::ZERO)
      .filter(|_| !inline_layer)
      .map(|pending| {
        let mut recorder = Recorder::new(transform);

        pending.paint(&mut recorder);
        recorder.finish()
      })
      .unwrap_or_default();
    let effects = context
      .style
      .needs_offscreen_compositing()
      .then(|| Box::new(effects(&painter, layout)));
    let overflow_clip = OverflowClip::of(context, layout, layout.location)
      .filter(|_| !inline_layer)
      .map(|clip| {
        let (shape, origin) = clip.shape();

        Shape::of(&shape, Affine::translation(origin.x, origin.y))
      });
    let id = self.nodes.len();

    self.add(
      PaintNode {
        id,
        parent: None,
        element: ElementInfo::of(&self.scene.root, node),
        transform: transform.to_cols_array(),
        width: size.width,
        height: size.height,
        bounds: PaintRect::bounding(size.width, size.height, transform),
        drawables,
        children: Vec::new(),
        kind: NodeKind::Box {
          content_box: PaintRect::sized(
            layout.content_box_offset(),
            Size {
              width: layout.content_box_width(),
              height: layout.content_box_height(),
            },
          ),
          outline,
          effects,
          overflow_clip,
        },
      },
      Some(node.order),
    );

    Ok(id)
  }

  /// Records `content`, the text or image the node at `placed` paints.
  fn own_content(&mut self, placed: Placed<'_>, content: OwnContent<'_>) -> Result<()> {
    match content {
      OwnContent::Inline(..) | OwnContent::InlineLayer(..) => self.inline(placed, content),
      OwnContent::Image(image) => {
        self.image(image, placed);
        Ok(())
      }
      OwnContent::None => Ok(()),
    }
  }

  /// Records a replaced image in the node's content box.
  fn image(&mut self, image: &ImageData, placed: Placed<'_>) {
    let Placed {
      node,
      layout,
      transform,
      parent,
    } = placed;
    let context = &node.context;
    let offset = layout.content_box_offset();
    let content = Size {
      width: layout.content_box_width(),
      height: layout.content_box_height(),
    };

    if content.width <= 0.0 || content.height <= 0.0 {
      return;
    }

    let src = match &image.src {
      ImageSourceInput::Url(url) => url.to_string(),
      ImageSourceInput::Buffer(bytes) => to_data_url(sniff_mime(bytes), bytes),
      #[cfg(feature = "svg-sizing")]
      ImageSourceInput::Loaded(LoadedImage::Svg(svg)) => {
        to_data_url("image/svg+xml", svg.source().as_bytes())
      }
      _ => return,
    };
    let intrinsic = image
      .src
      .resolve(context)
      .ok()
      .map(|source| source.size(&context.sizing))
      .filter(|(width, height)| *width > 0.0 && *height > 0.0);
    let painter = BoxPainter::new(context, layout);
    let content_rect = PaintRect::sized(Point::ZERO, content);
    let (source, rect, clip) = match intrinsic {
      Some((width, height)) => {
        let replaced = painter.replaced_content(Size { width, height });
        // The clip is a border-box `ClipBox`; the content box it falls back to is already local.
        let clip = replaced
          .clip
          .map_or(Shape::Rect { rect: content_rect }, |clip| {
            Shape::of(
              &FillShape::from(clip),
              Affine::translation(-offset.x, -offset.y),
            )
          });

        (
          ImageSource { src, width, height },
          PaintRect::sized(replaced.placement.offset, replaced.placement.size),
          clip,
        )
      }
      None => (
        ImageSource {
          src,
          width: content.width,
          height: content.height,
        },
        content_rect,
        Shape::Rect { rect: content_rect },
      ),
    };
    let placed = transform * Affine::translation(offset.x, offset.y);
    let id = self.nodes.len();

    self.add(
      PaintNode {
        id,
        parent: Some(parent),
        element: self.nodes[parent].element.clone(),
        transform: placed.to_cols_array(),
        width: content.width,
        height: content.height,
        bounds: PaintRect::bounding(content.width, content.height, placed),
        drawables: vec![Drawable::Image {
          role: Role::Image,
          image: source.clone(),
          rect,
          clip,
          sampling: Sampling::of(context.style.misc_inherited_data.image_rendering),
        }],
        children: Vec::new(),
        kind: NodeKind::Image { image: source },
      },
      None,
    );
    self.draw(id);
  }

  /// Records the inline `content` the node at `placed` paints: its text, then the block's own
  /// inline boxes.
  fn inline(&mut self, placed: Placed<'_>, content: OwnContent<'_>) -> Result<()> {
    let Placed {
      node,
      layout,
      transform,
      ..
    } = placed;
    let block = match content {
      OwnContent::InlineLayer(block, ..) => block,
      _ => node,
    };
    let font_style = content.font_style(&node.context);
    let Some(painted) = content.lay_out_inline(&font_style, layout) else {
      return Ok(());
    };
    let painted = painted?;

    self.text(placed, block, &painted);

    if !matches!(content, OwnContent::Inline(..)) {
      return Ok(());
    }

    for (
      _,
      ReplacedInlineBox {
        node: child,
        offset,
        layout,
      },
    ) in painted.replaced_boxes()
    {
      let node = child;

      let local = node.context.style.local_transform(
        layout.size.width,
        layout.size.height,
        &node.context.sizing,
      );
      let placed = transform * Affine::translation(offset.x, offset.y) * local;
      let id = self.record_box(node, (layout, false), placed, None, &TableDecorations::None)?;
      let (group, clip, outline) = match &self.nodes[id].kind {
        NodeKind::Box {
          effects,
          overflow_clip,
          outline,
          ..
        } => (
          effects.is_some(),
          overflow_clip.is_some(),
          !outline.is_empty(),
        ),
        _ => (false, false, false),
      };

      if group {
        self.steps.push(PaintStep::BeginGroup { node: id });
      }
      if !self.nodes[id].drawables.is_empty() {
        self.draw(id);
      }
      if clip {
        self.steps.push(PaintStep::BeginClip { node: id });
      }
      self.own_content(
        Placed {
          node,
          layout,
          transform: placed,
          parent: id,
        },
        OwnContent::of(node),
      )?;
      if clip {
        self.steps.push(PaintStep::EndClip { node: id });
      }
      if outline {
        self.steps.push(PaintStep::Draw {
          node: id,
          part: DrawPart::Outline,
        });
      }
      if group {
        self.steps.push(PaintStep::EndGroup { node: id });
      }
    }
    Ok(())
  }

  /// Records each painted inline box and then the text of the block.
  fn text(&mut self, placed: Placed<'_>, block: &RenderNode, painted: &PaintedInline<'_>) {
    let lines = painted.lines(|_| true);
    let (transform, frame) = painted.block_placement(placed.transform);
    let baselines = painted.line_baselines();
    let inline = InlineText {
      block,
      lines: &lines,
      transform,
      frame,
      baselines: &baselines,
    };
    let mut fragments = Vec::new();

    for &fragment in lines.background_fragments() {
      let parent = enclosing_fragment(block, fragment, &fragments).unwrap_or(placed.parent);

      if let Some(id) = self.inline_fragment(&inline, fragment, parent) {
        fragments.push((fragment, id));
      }
    }

    self.text_node(&inline, placed.parent);
  }

  /// Records an inline span's background and border on one line as a box node under the box
  /// `parent`, draws it, and returns it.
  ///
  /// Blink paints each line's fragment of an inline box on its own, in
  /// `InlineBoxFragmentPainter::Paint`, so each fragment is a box here.
  fn inline_fragment(
    &mut self,
    inline: &InlineText<'_>,
    fragment: &InlineBackgroundFragment<'_>,
    parent: usize,
  ) -> Option<usize> {
    let InlineText {
      lines,
      transform,
      frame,
      ..
    } = *inline;
    let local = transform * Affine::translation(fragment.x, fragment.y);
    let mut recorder = Recorder::new(local);

    // The fragment draws at the block's origin, so shift the frame to put it at its own.
    lines.paint_background(
      fragment,
      BoxFrame::new(frame.layout, Point::new(-fragment.x, -fragment.y)),
      &mut recorder,
    );

    let drawables = recorder.finish();

    if drawables.is_empty() {
      return None;
    }

    let element = ElementInfo::of(&self.scene.root, fragment.owner());
    let size = Size {
      width: fragment.width,
      height: fragment.height,
    };
    let fragment_box =
      ComputedLayout::new(Point::ZERO, size, fragment.border.width, fragment.padding);
    let id = self.nodes.len();

    self.add(
      PaintNode {
        id,
        parent: Some(parent),
        element,
        transform: local.to_cols_array(),
        width: fragment.width,
        height: fragment.height,
        bounds: PaintRect::bounding(fragment.width, fragment.height, local),
        drawables,
        children: Vec::new(),
        kind: NodeKind::Box {
          content_box: PaintRect::sized(
            fragment_box.content_box_offset(),
            Size {
              width: fragment_box.content_box_width(),
              height: fragment_box.content_box_height(),
            },
          ),
          outline: Vec::new(),
          effects: None,
          overflow_clip: None,
        },
      },
      Some(fragment.owner().order),
    );
    self.draw(id);

    Some(id)
  }

  /// Records the outlines in `range` of the elements in the inline `content` the box `node` paints
  /// at `layout` as the outline of a node under the box `parent`, and draws it.
  fn inline_outlines(
    &mut self,
    content: OwnContent<'_>,
    (node, layout, range): (&RenderNode, ComputedLayout, OutlineRange),
    transform: Affine,
    parent: usize,
  ) {
    let font_style = content.font_style(&node.context);
    let Some(outlines) = content.inline_outlines(&font_style, range) else {
      return;
    };
    let mut recorder = Recorder::new(transform);

    outlines.paint(Point::ZERO, |_| true, &mut recorder);

    let outline = recorder.finish();

    if outline.is_empty() {
      return;
    }

    let id = self.nodes.len();
    let size = layout.size;

    self.add(
      PaintNode {
        id,
        parent: Some(parent),
        element: self.nodes[parent].element.clone(),
        transform: transform.to_cols_array(),
        width: size.width,
        height: size.height,
        bounds: PaintRect::bounding(size.width, size.height, transform),
        drawables: Vec::new(),
        children: Vec::new(),
        kind: NodeKind::Box {
          content_box: PaintRect::sized(Point::ZERO, size),
          outline,
          effects: None,
          overflow_clip: None,
        },
      },
      None,
    );
    self.steps.push(PaintStep::Draw {
      node: id,
      part: DrawPart::Outline,
    });
  }

  /// Records a text node of the runs `inline` paints under the box `parent`, and draws it.
  fn text_node(&mut self, inline: &InlineText<'_>, parent: usize) {
    let InlineText {
      block,
      lines,
      transform,
      frame,
      baselines,
    } = *inline;
    let layout = frame.layout;
    let context = &block.context;
    let runs = lines.runs();
    let mut recorder = Recorder::text(transform, runs.iter().map(|run| run.index).collect());

    lines.paint_glyphs(frame, &mut recorder);

    let drawables = recorder.finish();

    if drawables.is_empty() && runs.is_empty() {
      return;
    }

    let text_runs = runs
      .iter()
      .map(|run| {
        let origin = run.origin(layout);
        let line_scale = run.transform(Affine::IDENTITY);
        let style = &run.style;

        TextRun {
          text: run.text(),
          element: ElementInfo::authored(&self.scene.root, block, run.element()),
          x: origin.x,
          y: origin.y,
          width: run.advance,
          line: baselines
            .iter()
            .position(|baseline| (baseline - run.baseline).abs() < 0.01)
            .unwrap_or_default(),
          ascent: run.metrics.ascent,
          descent: run.metrics.descent,
          font: self.fonts.intern(context.resources.fonts(), run),
          font_size: run.font_size,
          line_height: run.metrics.line_height,
          letter_spacing: style.letter_spacing,
          glyphs: run
            .glyphs()
            .zip(run.glyph_clusters())
            .map(|(glyph, cluster)| PaintGlyph {
              id: glyph.id,
              x: glyph.x - run.offset,
              y: glyph.y - run.baseline,
              cluster,
            })
            .collect(),
          transform: (!line_scale.is_identity()).then(|| {
            (Affine::translation(-origin.x, -origin.y)
              * line_scale
              * Affine::translation(origin.x, origin.y))
            .to_cols_array()
          }),
        }
      })
      .collect();
    let id = self.nodes.len();
    let size = layout.size;

    self
      .outlines
      .insert(id, runs.iter().map(|run| run.outline(layout)).collect());
    self.add(
      PaintNode {
        id,
        parent: Some(parent),
        element: self.nodes[parent].element.clone(),
        transform: transform.to_cols_array(),
        width: size.width,
        height: size.height,
        bounds: PaintRect::bounding(size.width, size.height, transform),
        drawables,
        children: Vec::new(),
        kind: NodeKind::Text {
          text_align: text_align(context),
          runs: text_runs,
        },
      },
      None,
    );
    self.draw(id);
  }

  fn add(&mut self, node: PaintNode, order: Option<usize>) {
    self.orders.push(order);
    self.nodes.push(node);
  }

  /// Records what the box `owner` paints apart from its own decorations, such as a table's
  /// collapsed borders, as a node of its own inside the box's, and draws it.
  fn record_drawables(
    &mut self,
    owner: usize,
    drawables: Vec<Drawable>,
    (size, transform): (Size<f32>, Affine),
  ) {
    let id = self.nodes.len();
    let Size { width, height } = size;

    self.add(
      PaintNode {
        id,
        parent: Some(owner),
        element: None,
        transform: transform.to_cols_array(),
        width,
        height,
        bounds: PaintRect::bounding(width, height, transform),
        drawables,
        children: Vec::new(),
        kind: NodeKind::Box {
          content_box: PaintRect::sized(Point::ZERO, Size::ZERO),
          outline: Vec::new(),
          effects: None,
          overflow_clip: None,
        },
      },
      None,
    );
    self.draw(id);
  }

  fn draw(&mut self, node: usize) {
    self.steps.push(PaintStep::Draw {
      node,
      part: DrawPart::Drawables,
    });
  }

  /// A box belongs to the closest recorded ancestor, or to the first box for the same
  /// element when several paint it. Inline fragments already name their parent.
  pub(super) fn link(&mut self) {
    let mut boxes = FxHashMap::default();
    for (node, &order) in self.nodes.iter().zip(&self.orders) {
      if let Some(order) = order
        && node.parent.is_none()
      {
        boxes.entry(order).or_insert(node.id);
      }
    }

    let root = &self.scene.root;
    for id in 1..self.nodes.len() {
      let parent = self.nodes[id].parent.unwrap_or_else(|| {
        root
          .box_path(self.orders[id].unwrap_or(root.order))
          .filter_map(|node| boxes.get(&node.order).copied())
          .filter(|&owner| owner != id)
          .last()
          .unwrap_or_default()
      });
      self.nodes[id].parent = Some(parent);
      self.nodes[parent].children.push(id);
    }

    for node in &mut self.nodes {
      let fallback = self.orders[node.id].unwrap_or(root.order);
      let order = |id: &usize| self.orders[*id].unwrap_or(fallback);
      sort_by(&mut node.children, |a, b| order(a).cmp(&order(b)));
    }
  }
}

/// A [`PropertySink`] turning a scene's chunks into steps.
struct StepWriter<'w, 's> {
  walker: &'w mut Walker<'s>,
  owners: &'w [Option<&'s NodePaint>],
  /// Every box the chunks paint, by preorder.
  paints: &'w FxHashMap<usize, &'s NodePaint>,
  /// The node each box recorded as, by preorder.
  boxes: FxHashMap<usize, Option<usize>>,
  /// The node each open clip or effect belongs to, when it was recorded.
  open: Vec<Option<usize>>,
  error: Option<Error>,
}

impl StepWriter<'_, '_> {
  /// The node `paint` records as, recording it the first time.
  fn node(&mut self, paint: &NodePaint) -> Option<usize> {
    if let Some(&node) = self.boxes.get(&paint.subtree.start) {
      return node;
    }

    let scene = self.walker.scene;
    let node = recorded(scene, paint)
      .and_then(|recorded| {
        let Some((node, layout)) = recorded else {
          return Ok(None);
        };
        let text_clip = TextClip::of(&scene.root, scene.results.view(), paint, &node.context)?;
        let table = TableDecorations::of(&scene.root, scene.results.view(), paint)?;

        self
          .walker
          .record_box(
            node,
            (layout, paint.inline_layer.is_some()),
            paint.transform,
            text_clip.as_ref(),
            &table,
          )
          .map(Some)
      })
      .unwrap_or_else(|error| {
        self.error.get_or_insert(error);
        None
      });

    self.boxes.insert(paint.subtree.start, node);
    node
  }

  /// Records one chunk's steps.
  fn chunk(&mut self, chunk: &PaintChunk<'_>) {
    if self.error.is_some() {
      return;
    }

    // The canvas belongs to the root element's node, recorded from the paint of its box.
    let owner = if chunk.part == ChunkPart::Canvas {
      self.paints.get(&chunk.node.subtree.start).copied()
    } else {
      Some(chunk.node)
    };
    let Some(node) = owner.and_then(|owner| self.node(owner)) else {
      return;
    };
    let scene = self.walker.scene;
    let walker = &mut *self.walker;

    match chunk.part {
      ChunkPart::Canvas => {
        let Some(painter) = chunk
          .node
          .resolve(&scene.root)
          .and_then(|root| BoxPainter::of_canvas(chunk.node, root))
        else {
          return;
        };
        let mut recorder = Recorder::new(chunk.node.transform);

        if let Err(error) = background(&painter, Point::ZERO, None, &mut recorder) {
          self.error.get_or_insert(error);
          return;
        }

        walker.record_drawables(
          node,
          recorder.finish(),
          (painter.layout().size, chunk.node.transform),
        );
      }
      ChunkPart::Decorations => {
        if !walker.nodes[node].drawables.is_empty() {
          walker.draw(node);
        }
      }
      ChunkPart::Content => {
        let result = recorded(scene, chunk.node).and_then(|recorded| {
          let Some((render_node, layout)) = recorded else {
            return Ok(());
          };

          walker.own_content(
            Placed {
              node: render_node,
              layout,
              transform: chunk.node.transform,
              parent: node,
            },
            OwnContent::of_paint(scene.view(), render_node, chunk.node),
          )
        });

        if let Err(error) = result {
          self.error.get_or_insert(error);
        }
      }
      ChunkPart::CollapsedBorders => {
        if !chunk
          .node
          .resolve(&scene.root)
          .is_some_and(RenderNode::paints_collapsed_borders)
        {
          return;
        }
        let mut recorder = Recorder::new(chunk.node.transform);
        let result = paint_collapsed_borders(
          scene.results.view(),
          chunk.node,
          Affine::IDENTITY,
          None,
          &mut recorder,
        );

        if let Err(error) = result {
          self.error.get_or_insert(error);
          return;
        }
        let drawables = recorder.finish();

        if !drawables.is_empty() {
          let table = &walker.nodes[node];
          let size = Size::new(table.width, table.height);

          walker.record_drawables(node, drawables, (size, chunk.node.transform));
        }
      }
      ChunkPart::InlineOutlines(range) => {
        let result = recorded(scene, chunk.node).map(|recorded| {
          let Some((render_node, layout)) = recorded else {
            return;
          };

          walker.inline_outlines(
            OwnContent::of_paint(scene.view(), render_node, chunk.node),
            (render_node, layout, range),
            chunk.node.transform,
            node,
          );
        });

        if let Err(error) = result {
          self.error.get_or_insert(error);
        }
      }
      ChunkPart::Outline => {
        if let NodeKind::Box { outline, .. } = &walker.nodes[node].kind
          && !outline.is_empty()
        {
          walker.steps.push(PaintStep::Draw {
            node,
            part: DrawPart::Outline,
          });
        }
      }
    }
  }

  /// Opens the step `begin` makes for the box at `owner`.
  fn open(&mut self, owner: Option<&NodePaint>, begin: impl FnOnce(usize) -> PaintStep) {
    let node = owner.and_then(|owner| self.node(owner));

    if let Some(node) = node {
      self.walker.steps.push(begin(node));
    }
    self.open.push(node);
  }

  /// Closes the most recent step pair with what `end` makes.
  fn close(&mut self, end: impl FnOnce(usize) -> PaintStep) {
    if let Some(Some(node)) = self.open.pop() {
      self.walker.steps.push(end(node));
    }
  }
}

impl PropertySink for StepWriter<'_, '_> {
  fn push_clip(&mut self, _id: ClipId, clip: &ClipNode) {
    if matches!(
      clip.kind,
      ClipKind::PixelMovingFilter(_) | ClipKind::ClipPath(_)
    ) {
      return;
    }
    let owner = self.paints.get(&clip.owner.start).copied();

    self.open(owner, |node| PaintStep::BeginClip { node });
  }

  fn pop_clip(&mut self, clip: &ClipNode) {
    if matches!(clip.kind, ClipKind::Shape(_)) {
      self.close(|node| PaintStep::EndClip { node });
    }
  }

  fn begin_effect(&mut self, id: EffectId, effect: &EffectNode) {
    if effect.kind == EffectKind::Filter
      && effect.parent.is_some_and(|parent| {
        let parent = self.walker.scene.properties.effect(parent);

        parent.kind == EffectKind::Group && parent.owner == effect.owner
      })
    {
      self.open.push(None);
      return;
    }

    let owner = self.owners[id.index()];

    self.open(owner, |node| PaintStep::BeginGroup { node });
  }

  fn end_effect(&mut self) {
    self.close(|node| PaintStep::EndGroup { node });
  }
}

/// The render node `paint` places and its layout, or `None` when it paints nothing: it is gone,
/// invisible, or flattened by its transform.
pub(super) fn recorded<'s>(
  scene: &'s Scene,
  paint: &NodePaint,
) -> Result<Option<(&'s RenderNode, ComputedLayout)>> {
  let Some(node) = paint.resolve(&scene.root) else {
    return Ok(None);
  };
  let layout = paint.layout(scene.results.view())?;

  Ok(
    (!node.context.style.is_invisible() && paint.transform.is_invertible())
      .then_some((node, layout)),
  )
}

/// The shadows, background, and border the box `painter` paints at `layout`, bottom first, as
/// its part in a table, if any, paints them.
fn decorations(
  painter: &BoxPainter<'_>,
  layout: ComputedLayout,
  transform: Affine,
  text_clip: Option<&TextClip>,
  table: &TableDecorations,
) -> Result<Vec<Drawable>> {
  let mut recorder = Recorder::new(transform);
  let context = painter.context();

  match table {
    TableDecorations::None => {
      box_decorations(painter, Point::ZERO, text_clip, true, &mut recorder)?
    }
    TableDecorations::Cell {
      paints_border,
      clip,
    } => {
      if let Some(clip) = clip {
        recorder.push_clip(
          &FillShape::Rect(clip.size),
          Affine::translation(clip.offset.x, clip.offset.y),
        );
      }
      box_decorations(
        painter,
        Point::ZERO,
        text_clip,
        *paints_border,
        &mut recorder,
      )?;
      if clip.is_some() {
        recorder.pop_clip();
      }
    }
    TableDecorations::Table {
      grid,
      grid_offset,
      paints_border,
      columns,
    } => {
      let grid_painter = BoxPainter::of_fragment(context, *grid);

      box_decorations(
        &grid_painter,
        *grid_offset,
        text_clip,
        *paints_border,
        &mut recorder,
      )?;
      for column in columns {
        for cell in &column.cells {
          cell_background(&column.node.context, layout, cell, &mut recorder)?;
        }
      }
    }
    TableDecorations::Part { cells } => {
      painter.paint_normal_box_shadows(Point::ZERO, &mut recorder);
      for cell in cells {
        cell_background(context, layout, cell, &mut recorder)?;
      }
      painter.paint_inset_box_shadows(Point::ZERO, &mut recorder);
    }
  }

  Ok(recorder.finish())
}

/// The background of `context`, a table part, over `background.area` inside its cell, both
/// relative to `layout`, the box painting it.
fn cell_background(
  context: &BoxStyle,
  layout: ComputedLayout,
  background: &CellBackground,
  recorder: &mut Recorder,
) -> Result<()> {
  let cell = background.cell;
  let at = background.area.offset;
  let painter = BoxPainter::new(
    context,
    ComputedLayout {
      location: layout.location + at,
      size: background.area.size,
      border: Default::default(),
      padding: Default::default(),
    },
  );

  recorder.push_clip(
    &FillShape::Rect(cell.size),
    Affine::translation(cell.offset.x, cell.offset.y),
  );
  let painted = self::background(&painter, at, None, recorder);

  recorder.pop_clip();
  painted
}

/// The shadows, background, and border the box `painter` paints with its border box at `origin`,
/// its border only when `paints_border`.
fn box_decorations(
  painter: &BoxPainter<'_>,
  origin: Point<f32>,
  text_clip: Option<&TextClip>,
  paints_border: bool,
  recorder: &mut Recorder,
) -> Result<()> {
  painter.paint_normal_box_shadows(origin, recorder);
  background(painter, origin, text_clip, recorder)?;
  painter.paint_inset_box_shadows(origin, recorder);
  if paints_border {
    painter.paint_border(origin, recorder);
  }
  Ok(())
}

/// The background the box `painter` paints with its border box at `origin`, shown through
/// `text_clip` when it has one.
fn background(
  painter: &BoxPainter<'_>,
  origin: Point<f32>,
  text_clip: Option<&TextClip>,
  recorder: &mut Recorder,
) -> Result<()> {
  let background = painter.background();
  let layers = Paint::layers(&background.layers, painter.context());
  // Blink's `BoxPainterBase::PaintFillLayers` paints a background that blends in a layer of its
  // own, so its layers blend only with its colour and one another.
  let isolated = layers.iter().any(|(_, blend_mode)| blend_mode.is_some());

  if isolated {
    recorder.begin_layer(1.0, None);
  }
  painter.background_color(origin, recorder);
  if let Some(clip) = background.clip.shape(background.size) {
    let mask = background.clip.border_mask();
    let offset = origin + background.offset;
    let shape = Shape::of(
      &mask.map_or(clip, |_| FillShape::Rect(background.size)),
      Affine::translation(offset.x, offset.y),
    );
    let fill = |recorder: &mut Recorder| {
      for (paint, blend_mode) in layers {
        let clips = recorder.clips();

        recorder.push(Drawable::Fill {
          role: Role::Background,
          shape: shape.clone(),
          paint,
          blend_mode,
          clips,
        });
      }
    };

    match mask {
      Some(mask) => recorder.with_border_mask(&mask, background.size, offset, fill),
      None => fill(recorder),
    }
  }
  if let Some(text_clip) = text_clip {
    text_clip.paint_background(origin, recorder)?;
  }
  if isolated {
    recorder.end_layer();
  }
  Ok(())
}

/// How the box `painter` paints composites, as a group.
fn effects(painter: &BoxPainter<'_>, layout: ComputedLayout) -> Effects {
  let context = painter.context();
  let style = &context.style;
  let size = layout.size;
  let backdrop: Vec<Filter> = style
    .misc1_data
    .backdrop_filter
    .iter()
    .filter(|filter| !filter.is_drop_shadow())
    .cloned()
    .collect();
  let mask = style
    .misc2_data
    .mask_image
    .as_deref()
    .filter(|images| images.iter().any(BackgroundImage::paints))
    .map(|images| {
      let layers = FillLayers::mask(style).resolve(
        images,
        &BoxBackgroundPaintContext::mask(layout, layout.location),
        context,
      );

      Paint::layers(&layers, context)
        .into_iter()
        .map(|(paint, blend_mode)| Drawable::Fill {
          role: Role::Background,
          shape: Shape::Rect {
            rect: PaintRect::sized(Point::ZERO, size),
          },
          paint,
          blend_mode,
          clips: Vec::new(),
        })
        .collect()
    });

  Effects {
    opacity: style.svg_data.opacity.0,
    blend_mode: style.misc_data.mix_blend_mode.to_css_string(),
    isolation: style.misc_data.isolation == Isolation::Isolate,
    filters: PaintFilter::chain(&style.misc1_data.filter, size, context),
    backdrop_clip: (!backdrop.is_empty()).then(|| {
      Shape::of(
        &BackgroundClipArea::BorderBox(*painter.border())
          .shape(size)
          .unwrap_or(FillShape::Rect(size)),
        Affine::IDENTITY,
      )
    }),
    backdrop_filters: PaintFilter::chain(&backdrop, size, context),
    clip: painter
      .clip_path()
      .map(|shape| Shape::of(&shape, Affine::IDENTITY)),
    mask,
  }
}

/// `text-align` with `start` and `end` resolved against the direction.
fn text_align(context: &ResolvedStyle) -> &'static str {
  match context
    .style
    .inherited_data
    .text_align
    .resolve(context.style.inherited_data.direction)
  {
    TextAlign::Right | TextAlign::WebkitRight => "right",
    TextAlign::Center | TextAlign::InternalCenter | TextAlign::WebkitCenter => "center",
    TextAlign::Justify => "justify",
    TextAlign::Left | TextAlign::WebkitLeft | TextAlign::Start | TextAlign::End => "left",
  }
}

impl ElementInfo {
  /// The public document identifies authored elements by child indices.
  fn of(root: &RenderNode, node: &RenderNode) -> Option<Self> {
    let input = node.node.as_ref()?;
    let path = root.inline_child_path(node.order)?.into_vec();

    Some(Self {
      id: input.id().map(str::to_owned),
      tag_name: input.tag_name().map(str::to_owned),
      class_name: input.class_name().map(str::to_owned),
      path,
    })
  }
}

impl Unpainted {
  /// The outermost elements under `root` that painting skips, in document order.
  pub(super) fn under(root: &RenderNode) -> Vec<Self> {
    let mut unpainted = Vec::new();
    let mut pending = vec![root];

    while let Some(node) = pending.pop() {
      let style = &node.context.style;
      let reason = if style.base_data.display == Display::None {
        Some(UnpaintedReason::DisplayNone)
      } else if style.is_invisible() {
        Some(UnpaintedReason::OpacityZero)
      } else {
        None
      };

      if let Some(reason) = reason {
        unpainted.extend(ElementInfo::of(root, node).map(|element| Self { element, reason }));
        continue;
      }

      let children = node.children.as_deref().unwrap_or_default();

      pending.extend(children.iter().rev());
    }

    unpainted
  }
}

impl ElementInfo {
  /// The element of a text run, omitted when the block itself supplies the text.
  fn authored(root: &RenderNode, block: &RenderNode, source_order: Option<usize>) -> Option<Self> {
    let source_order = source_order?;
    let mut pending = vec![block];
    while let Some(node) = pending.pop() {
      if node.source_order() == Some(source_order) {
        return if node.order == block.order {
          None
        } else {
          Self::of(root, node)
        };
      }
      pending.extend(node.children.iter().flatten().rev());
    }
    None
  }
}

/// The node of the fragment, among `fragments`, of the innermost span around `fragment` on its
/// line, looking no further out than the inline layer `fragment` paints in.
fn enclosing_fragment(
  block: &RenderNode,
  fragment: &InlineBackgroundFragment<'_>,
  fragments: &[(&InlineBackgroundFragment<'_>, usize)],
) -> Option<usize> {
  // A span broken by bidi has several fragments on one line, none inside another.
  let mut parent = None;
  for node in block.inline_ancestors(fragment.owner().order) {
    if node.context.style.paints_inline_layer() {
      parent = None;
    }
    if node.order == fragment.owner().order {
      break;
    }
    if let Some((_, id)) = fragments
      .iter()
      .rev()
      .find(|(outer, _)| outer.owner().order == node.order && outer.line_box == fragment.line_box)
    {
      parent = Some(*id);
    }
  }
  parent
}
