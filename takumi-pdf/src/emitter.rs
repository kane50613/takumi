//! Walks a scene and draws its boxes, text and images onto a writer surface.

use std::{mem::replace, rc::Rc};

#[cfg(feature = "images")]
use takumi_core::layout::node::NodeKind;
use takumi_core::{
  diagnostics::WarningKind,
  geometry::Point,
  layout::tree::{NodeOrigin, RenderNode},
  paint_chunk::{ChunkPart, ConversionContext, PropertySink},
  paint_property::{ClipId, ClipKind, ClipNode, EffectId, EffectKind, EffectNode},
  painter::{
    BoxFrame, BoxPainter, FillShape, InlineOutlines, LineItem, OwnContent, PaintedInline,
    PendingOutline, TableDecorations, TextClip, paint_collapsed_borders,
  },
  scene::{NodePaint, SceneView},
  style::{Affine, BlendMode, Color, ComputedStyle, Display, Isolation, Lang},
};

#[cfg(feature = "images")]
use crate::image::drawn_source;
use crate::{
  background::within_cell,
  chunks::{ResolvedChunk, SceneChunks},
  document::DocumentState,
  filter::{ColorFilter, filtered, omitted_filters, unsupported_filter},
  inline::visit_inline_layout,
  options::PdfError,
  paint::{empty_path, normalized, pop_transforms, shape_path},
  tags::{TagCollector, image_alt, is_image},
  tree::draws,
  window::{LineFrame, Window},
  writer::{surface::Surface, tagging::ContentTag},
};

pub(crate) struct Emitter<'a> {
  pub(crate) scene: SceneView<'a>,
  pub(crate) document: &'a mut DocumentState,
  /// Pre-resolved chunks for the content tree; other trees resolve theirs per walk.
  pub(crate) chunks: Option<&'a SceneChunks<'a>>,
  /// The page window this walk paints through.
  pub(crate) window: Window,
  /// Whether this walk records marked content for the structure tree.
  pub(crate) tagged: bool,
  /// Color transform from the `filter` properties of the enclosing stacking contexts, applied to
  /// every color this subtree paints.
  pub(crate) color_filter: Option<ColorFilter>,
}

impl<'a> Emitter<'a> {
  pub(crate) fn new(
    scene: SceneView<'a>,
    document: &'a mut DocumentState,
    chunks: Option<&'a SceneChunks<'a>>,
    tagged: bool,
  ) -> Self {
    Self {
      scene,
      chunks,
      window: Window::default(),
      tagged: tagged && document.tags.is_some(),
      document,
      color_filter: None,
    }
  }
}

impl Emitter<'_> {
  /// `node`'s filter chain as colors, warning about what is left out and keeping the first
  /// filter that stops the render.
  fn composed_filter(&mut self, node: &RenderNode) -> Option<ColorFilter> {
    let filters = &node.context.style.misc1_data.filter;

    for filter in omitted_filters(filters, &node.context.sizing) {
      self.warn_omitted_filter(filter, node);
    }

    if let Some(unsupported) = unsupported_filter(filters) {
      self.document.fail(PdfError::UnsupportedFilter(unsupported));
    }

    ColorFilter::compose(self.color_filter.as_ref(), filters)
  }

  /// Warns that `filter` is left out, once for the document.
  fn warn_omitted_filter(&self, filter: String, node: &RenderNode) {
    node
      .context
      .resources
      .warnings()
      .push_once(("filter", &filter), || {
        let owner = node
          .node
          .as_ref()
          .and_then(|node| node.tag_name())
          .map_or_else(|| "an element".to_owned(), |tag| format!("<{tag}>"));

        WarningKind::UnsupportedValue {
          message: format!(
            "left out `{filter}` of the `filter` of {owner}, since a PDF cannot draw it."
          ),
        }
      });
  }

  /// The marked-content identifiers this walk records into, if it tags.
  fn tags(&mut self) -> Option<&mut TagCollector> {
    self.document.tags.as_mut().filter(|_| self.tagged)
  }

  /// What generated content with `alternative` text reads as where it draws now, `None` when the
  /// walk does not tag.
  pub(crate) fn read_alternative<'t>(&mut self, alternative: &'t Rc<str>) -> Option<&'t str> {
    Some(self.tags()?.read(alternative))
  }

  /// The marked-content tag a node's own content opens.
  fn content_tag<'t>(&self, node: &'t RenderNode) -> ContentTag<'t> {
    match node.context.style.lang.as_ref().map(Lang::as_str) {
      Some(lang) if Some(lang) != self.document.lang.as_ref().map(Lang::as_str) => {
        ContentTag::Span(lang)
      }
      _ => ContentTag::Other,
    }
  }

  /// A color as this subtree's `filter` leaves it.
  pub(crate) fn filtered(&self, color: Color) -> [u8; 4] {
    filtered(self.color_filter.as_ref(), color)
  }

  /// Emits the scene chunk by chunk, entering each chunk's clips and effects.
  pub(crate) fn emit(&mut self, surface: &mut Surface) -> Result<(), PdfError> {
    let scene = self.scene;
    let resolved;
    let chunks = match self.chunks {
      Some(chunks) => chunks,
      None => {
        resolved = SceneChunks::new(scene);
        &resolved
      }
    };
    let visible = chunks.visible(self.window);
    let mut conversion = ConversionContext::new(scene.properties);
    let mut writer = ChunkWriter {
      emitter: self,
      surface,
      owners: &chunks.owners,
      current: Affine::IDENTITY,
      entries: Vec::new(),
      error: None,
    };

    for chunk in visible {
      conversion.switch_to(chunk.chunk.state(), &mut writer);
      writer.emit(chunk);
    }

    conversion.finish(&mut writer);
    writer.error.map_or(Ok(()), Err)
  }

  /// Pushes the box's mask, returning how many states went on.
  fn push_mask(&mut self, node: &RenderNode, frame: BoxFrame, surface: &mut Surface) -> usize {
    if let Some(mask) = self.mask(node, frame, surface) {
      surface.push_mask(mask);
      1
    } else {
      0
    }
  }

  /// Paints the shadows, backgrounds, and borders of the box `painter` paints, in CSS order.
  fn emit_decorations(
    &mut self,
    node: &RenderNode,
    painter: &BoxPainter<'_>,
    frame: BoxFrame,
    text_clip: Option<&TextClip>,
    table: TableDecorations,
    surface: &mut Surface,
  ) {
    if !node.paints_own_box() {
      return;
    }

    match table {
      TableDecorations::None => self.emit_box(node, painter, frame, text_clip, true, surface),
      TableDecorations::Cell {
        paints_border,
        clip: None,
      } => {
        self.emit_box(node, painter, frame, text_clip, paints_border, surface);
      }
      TableDecorations::Cell {
        paints_border,
        clip: Some(clip),
      } => {
        within_cell(frame.origin, clip, surface, |surface| {
          self.emit_box(node, painter, frame, text_clip, paints_border, surface);
        });
      }
      TableDecorations::Table {
        grid,
        grid_offset,
        paints_border,
        columns,
      } => {
        let grid_frame = BoxFrame::new(grid.layout(), frame.origin + grid_offset);

        self.emit_box(
          node,
          &BoxPainter::of_fragment(&node.context, grid),
          grid_frame,
          text_clip,
          paints_border,
          surface,
        );
        for column in columns {
          for background in column.cells {
            self.emit_cell_background(column.node, frame, background, surface);
          }
        }
      }
      TableDecorations::Part { cells } => {
        painter.paint_normal_box_shadows(frame.origin, &mut self.device(surface));
        for background in cells {
          self.emit_cell_background(node, frame, background, surface);
        }
        painter.paint_inset_box_shadows(frame.origin, &mut self.device(surface));
      }
    }
  }

  /// Emits the shadows, background, through `text_clip` when it has one, and border when
  /// `paints_border` of the box `painter` paints.
  fn emit_box(
    &mut self,
    node: &RenderNode,
    painter: &BoxPainter<'_>,
    frame: BoxFrame,
    text_clip: Option<&TextClip>,
    paints_border: bool,
    surface: &mut Surface,
  ) {
    painter.paint_normal_box_shadows(frame.origin, &mut self.device(surface));
    self.emit_background(node, painter, frame, surface);
    if let Some(text_clip) = text_clip {
      let painted = text_clip.paint_background(frame.origin, &mut self.device(surface));

      if let Err(error) = painted {
        self.document.fail(error.into());
      }
    }
    painter.paint_inset_box_shadows(frame.origin, &mut self.device(surface));
    if paints_border {
      painter.paint_border(frame.origin, &mut self.device(surface));
    }
  }

  /// Emits the box's own content inside its structure tag when tagging is on.
  fn emit_tagged_content(
    &mut self,
    node: &RenderNode,
    content: &OwnContent<'_>,
    paint: &NodePaint,
    frame: BoxFrame,
    surface: &mut Surface,
  ) -> Result<(), PdfError> {
    // A repeated table header is an artifact: the occurrence where the table begins carries the
    // tags, and a second marked one would double the reading order.
    let is_repeated = self
      .scene
      .results
      .is_repeated_fragment(paint.node_id, paint.fragment_index);
    let tagged = self.tagged && draws(content) && !is_repeated;
    let artifact = self.tagged && is_repeated;

    if tagged {
      self.start_tagged_node(node, surface);
    } else if artifact {
      surface.start_tagged(ContentTag::Artifact);
    }
    // Nothing inside the artifact is tagged, the replaced boxes on its lines included.
    let tagging = self.tagged;

    self.tagged = tagging && !is_repeated;
    let emitted = self.emit_own_content(node, content, frame, surface);

    self.tagged = tagging;
    emitted?;
    if tagged || artifact {
      surface.end_tagged();
    }

    Ok(())
  }

  fn paint_outline(&mut self, pending: Option<&PendingOutline>, surface: &mut Surface) {
    if let Some(pending) = pending {
      pending.paint(&mut self.device(surface));
    }
  }

  /// Paints `outlines` on the lines this page shows, the box painting them at `frame`.
  fn paint_inline_outlines(
    &mut self,
    outlines: &InlineOutlines,
    frame: BoxFrame,
    surface: &mut Surface,
  ) {
    let y = outlines.block_origin(frame.origin).y;

    let window = self.window;

    outlines.paint(
      frame.origin,
      |item| window.shows_line_item(item.below(y)),
      &mut self.device(surface),
    );
  }

  fn emit_own_content(
    &mut self,
    node: &RenderNode,
    content: &OwnContent<'_>,
    frame: BoxFrame,
    surface: &mut Surface,
  ) -> Result<(), PdfError> {
    match *content {
      OwnContent::Inline(..) | OwnContent::InlineLayer(..) => {
        self.emit_node_text((node, *content), frame, surface)
      }
      #[cfg(feature = "images")]
      OwnContent::Image(image) => {
        self.emit_image(image, &node.image_context(&node.context), frame, surface);
        Ok(())
      }
      _ => Ok(()),
    }
  }

  /// Draws a text-bearing box's runs and the replaced boxes among them.
  fn emit_node_text(
    &mut self,
    (node, content): (&RenderNode, OwnContent<'_>),
    frame: BoxFrame,
    surface: &mut Surface,
  ) -> Result<(), PdfError> {
    visit_inline_layout((node, content), frame.layout, |painted| {
      self.draw_runs(node, painted, frame, surface);

      if let OwnContent::Inline(..) = content {
        self.emit_inline_boxes(node, painted, frame, surface);
      }
    })?;
    Ok(())
  }

  /// Paints the runs on the lines this page owns through takumi-core's text painter, the box
  /// painting them at `frame`.
  fn draw_runs(
    &mut self,
    node: &RenderNode,
    painted: &PaintedInline<'_>,
    frame: BoxFrame,
    surface: &mut Surface,
  ) {
    let frame = painted.frame(frame.origin);
    let y = frame.origin.y;
    let window = self.window;
    let lines = painted.lines(|item| window.shows_line_item(item.below(y)));
    let mut device = self.device(surface).with_text(node, painted.text());

    lines.paint(frame, &mut device);
  }

  /// Paints the inline layout's replaced boxes.
  fn emit_inline_boxes(
    &mut self,
    owner: &RenderNode,
    painted: &PaintedInline<'_>,
    frame: BoxFrame,
    surface: &mut Surface,
  ) {
    let BoxFrame {
      layout,
      origin: Point { y, .. },
    } = frame;

    // Marked content does not nest, so each box takes the caller's region over and hands it back.
    let owner_tagged = self.tagged && draws(&OwnContent::of(owner));

    for (positioned, replaced) in painted.replaced_boxes() {
      let node = replaced.node;
      // An in-flow box belongs to the page that owns its line, like the glyph
      // runs beside it.
      if positioned.line_baseline.is_some_and(|baseline| {
        let content_y = y + layout.content_box_offset().y;
        let top = content_y + positioned.y;

        !self.window.shows_line_item(LineItem::spanning(
          content_y + baseline,
          top,
          top + positioned.height,
        ))
      }) {
        continue;
      }
      // The opacity and `filter` `emit_box` would apply.
      let opacity = node.context.style.svg_data.opacity.0;
      let faded = opacity < 1.0;
      // Marked content cannot nest, so the region wraps the whole box only inside an opacity group.
      let box_tagged = cfg!(feature = "images") && self.tagged;
      let box_wrapped = box_tagged && faded;

      if owner_tagged {
        surface.end_tagged();
      }
      if box_wrapped {
        self.start_tagged_node(node, surface);
      }

      if faded {
        surface.push_opacity(normalized(opacity));
      }
      let filter = self.composed_filter(node);
      let outer_filter = replace(&mut self.color_filter, filter);

      #[cfg(feature = "images")]
      self.emit_inline_replaced(
        replaced.node,
        BoxFrame::new(replaced.layout, frame.origin + replaced.offset),
        box_tagged && !box_wrapped,
        surface,
      );
      #[cfg(not(feature = "images"))]
      let _ = replaced;

      self.color_filter = outer_filter;
      if faded {
        surface.pop();
      }
      if box_wrapped {
        surface.end_tagged();
      }
      if owner_tagged {
        self.start_tagged_node(owner, surface);
      }
    }
  }

  /// Paints a replaced inline box: its decorations, then its content, which
  /// `tagged` wraps in the box's own region.
  #[cfg(feature = "images")]
  fn emit_inline_replaced(
    &mut self,
    node: &RenderNode,
    frame: BoxFrame,
    tagged: bool,
    surface: &mut Surface,
  ) {
    self.emit_decorations(
      node,
      &BoxPainter::new(&node.context, frame.layout),
      frame,
      None,
      TableDecorations::None,
      surface,
    );
    if tagged {
      self.start_tagged_node(node, surface);
    }
    if let Some(NodeKind::Image(image)) = node.node.as_ref().map(|source| &source.kind) {
      self.emit_image(image, &node.image_context(&node.context), frame, surface);
    }
    if tagged {
      surface.end_tagged();
    }
    self.paint_outline(
      BoxPainter::new(&node.context, frame.layout)
        .pending_outline(frame.origin)
        .as_ref(),
      surface,
    );
  }

  /// Opens the marked-content region for a box or a decorative image.
  pub(crate) fn start_tagged_node(&mut self, node: &RenderNode, surface: &mut Surface) {
    // An image in `content` is one box of it, and another may have read the alternative.
    let reads_nothing = match &node.alternative_text {
      Some(alternative) if is_image(node) => {
        !image_draws(node) || self.read_alternative(alternative) == Some("")
      }
      _ => decorative_image(node),
    };
    if reads_nothing {
      surface.start_tagged(ContentTag::Artifact);
      return;
    }
    let identifier = surface.start_tagged(self.content_tag(node));

    if !self.tagged {
      return;
    }
    if node.origin == NodeOrigin::Marker {
      let mut parent = None;
      let mut item = None;
      for ancestor in self
        .scene
        .root
        .box_path(node.order)
        .take_while(|ancestor| ancestor.order != node.order)
      {
        parent = Some(ancestor);
        if ancestor.context.style.base_data.display == Display::ListItem {
          item = parent;
        }
      }
      if let Some(owner) = item.or(parent) {
        if let Some(tags) = self.tags() {
          tags.record_label(owner.order, identifier);
        }
        return;
      }
    }
    if let Some(tags) = self.tags() {
      tags.record(node.order, identifier);
    }
  }
}

/// What entering a clip or an effect replaced, restored when it is left.
enum Entered {
  /// A clip or a group, with the surface states it pushed.
  Space {
    pushed: usize,
    current: Affine,
    window: Window,
  },
  /// A `filter`, with the one around it.
  Filter(Option<ColorFilter>),
}

/// A [`PropertySink`] writing chunks onto a writer surface.
struct ChunkWriter<'w, 'a, 's, 'pdf> {
  emitter: &'w mut Emitter<'a>,
  surface: &'w mut Surface<'s, 'pdf>,
  owners: &'w [Option<&'a NodePaint>],
  /// The transform the pushed surface states add to the scene's space.
  current: Affine,
  entries: Vec<Entered>,
  error: Option<PdfError>,
}

impl<'a> ChunkWriter<'_, 'a, '_, '_> {
  /// The box `paint` names and its offset, pushing a transform when needed; returns how many.
  fn place(
    &mut self,
    node: Option<&'a RenderNode>,
    paint: &NodePaint,
  ) -> Option<(&'a RenderNode, BoxFrame, usize)> {
    let node = node?;
    let layout = paint.layout(self.emitter.scene.results).ok()?;
    let relative = self.current.invert().unwrap_or(Affine::IDENTITY) * paint.transform;

    if relative.only_translation() {
      let origin = Point {
        x: relative.x,
        y: relative.y,
      };

      return Some((node, BoxFrame::new(layout, origin), 0));
    }

    self.surface.push_transform(&relative);
    Some((node, BoxFrame::new(layout, Point::ZERO), 1))
  }

  /// How the lines of the box `paint` places at `frame` map into the window: through its own
  /// transform when placing it pushed one, or through the transform a clip pushed around it.
  fn line_frame(&self, paint: &NodePaint, frame: BoxFrame, pushed: usize) -> Option<LineFrame> {
    let (transform, left) = if pushed > 0 {
      (paint.transform, 0.0)
    } else if self.current.is_identity() {
      return None;
    } else {
      (self.current, frame.origin.x)
    };

    Some(LineFrame {
      transform,
      left,
      right: left + frame.layout.size.width,
    })
  }

  /// Writes one chunk under the states already pushed.
  fn emit(&mut self, resolved: &ResolvedChunk<'a>) {
    let chunk = &resolved.chunk;

    // Skipping a chunk that paints outside the window only saves work; the page's own clip would
    // drop it anyway.
    if self.error.is_some() || self.emitter.window.excludes_bounds(chunk.node.paint_bounds) {
      return;
    }

    let Some((node, frame, pushed)) = self.place(resolved.node, chunk.node) else {
      return;
    };
    let outer_frame = self.emitter.window.frame;

    self.emitter.window.frame = self.line_frame(chunk.node, frame, pushed);

    let emitter = &mut *self.emitter;
    let surface = &mut *self.surface;
    let result = match chunk.part {
      ChunkPart::Canvas => {
        if let Some(canvas) = node.canvas_background.as_deref()
          && let Some(painter) = BoxPainter::of_canvas(chunk.node, node)
        {
          emitter.emit_background(canvas, &painter, frame, surface);
        }
        Ok(())
      }
      ChunkPart::Decorations => {
        let scene = emitter.scene;

        TextClip::of(scene.root, scene.results, chunk.node, &node.context)
          .and_then(|text_clip| {
            let table = TableDecorations::of(scene.root, scene.results, chunk.node)?;
            let painter = BoxPainter::of(scene.results, chunk.node, &node.context)?;

            emitter.emit_decorations(node, &painter, frame, text_clip.as_ref(), table, surface);
            Ok(())
          })
          .map_err(PdfError::from)
      }
      ChunkPart::CollapsedBorders if node.paints_collapsed_borders() => {
        // The window maps onto the table only while no transform was pushed for it.
        let visible = (pushed == 0)
          .then_some(emitter.window.y)
          .flatten()
          .map(|(top, bottom)| (top - frame.origin.y, bottom - frame.origin.y));

        paint_collapsed_borders(
          emitter.scene.results,
          chunk.node,
          frame.translation(),
          visible,
          &mut emitter.device(surface),
        )
        .map_err(PdfError::from)
      }
      ChunkPart::CollapsedBorders => Ok(()),
      ChunkPart::Content => {
        emitter.emit_tagged_content(node, &resolved.content, chunk.node, frame, surface)
      }
      ChunkPart::InlineOutlines(range) => {
        let font_style = resolved.content.font_style(&node.context);

        if let Some(outlines) = resolved.content.inline_outlines(&font_style, range) {
          emitter.paint_inline_outlines(&outlines, frame, surface);
        }
        Ok(())
      }
      ChunkPart::Outline => {
        let outline = BoxPainter::new(&node.context, frame.layout).pending_outline(frame.origin);

        emitter.paint_outline(outline.as_ref(), surface);
        Ok(())
      }
    };

    pop_transforms(surface, pushed);
    self.emitter.window.frame = outer_frame;

    if let Err(error) = result {
      self.error.get_or_insert(error);
    }
  }

  fn leave(&mut self) {
    match self.entries.pop() {
      Some(Entered::Space {
        pushed,
        current,
        window,
      }) => {
        pop_transforms(self.surface, pushed);
        self.current = current;
        self.emitter.window = window;
      }
      Some(Entered::Filter(outer)) => self.emitter.color_filter = outer,
      None => {}
    }
  }
}

impl PropertySink for ChunkWriter<'_, '_, '_, '_> {
  fn push_clip(&mut self, _id: ClipId, clip: &ClipNode) {
    let (current, window) = (self.current, self.emitter.window);
    let relative = current.invert().unwrap_or(Affine::IDENTITY) * clip.transform;
    let mut pushed = 0;
    let (ClipKind::Shape(shape) | ClipKind::ClipPath(shape)) = &clip.kind else {
      return;
    };
    let origin = if relative.only_translation() {
      Point {
        x: relative.x,
        y: relative.y,
      }
    } else {
      self.surface.push_transform(&relative);
      pushed += 1;
      self.current = clip.transform;
      Point::ZERO
    };

    // A clip keeps content off the page but not out of the text layer, so what it cuts away must
    // never be emitted; only a clip in page space maps onto the window's axis.
    if current == Affine::IDENTITY
      && relative.only_translation()
      && let Some((top, bottom)) = vertical_extent(shape)
    {
      self
        .emitter
        .window
        .narrow(origin.y + top, origin.y + bottom);
    }
    if let Some(path) = shape_path(shape, origin).or_else(|| empty_path(origin)) {
      self.surface.push_clip_path(&path, &shape.rule());
      pushed += 1;
    }

    self.entries.push(Entered::Space {
      pushed,
      current,
      window,
    });
  }

  fn pop_clip(&mut self, clip: &ClipNode) {
    if !matches!(clip.kind, ClipKind::PixelMovingFilter(_)) {
      self.leave();
    }
  }

  fn begin_effect(&mut self, id: EffectId, effect: &EffectNode) {
    let owner = self.owners[id.index()];
    let node = owner.and_then(|owner| owner.resolve(self.emitter.scene.root));

    if effect.kind != EffectKind::Group
      && let Some(node) = node
    {
      let filter = self.emitter.composed_filter(node);
      let outer = replace(&mut self.emitter.color_filter, filter);

      return self.entries.push(Entered::Filter(outer));
    }
    let (current, window) = (self.current, self.emitter.window);
    let mut pushed = 0;

    if let (Some(owner), Some(node)) = (owner, node) {
      pushed += push_compositing(&node.context.style, self.surface);

      if let Some((_, frame, transformed)) = self.place(Some(node), owner) {
        if transformed > 0 {
          self.current = owner.transform;
        }
        pushed += transformed + self.emitter.push_mask(node, frame, self.surface);
      }
    }
    self.entries.push(Entered::Space {
      pushed,
      current,
      window,
    });
  }

  fn end_effect(&mut self) {
    self.leave();
  }
}

/// How far `shape` reaches down from its origin, as `(top, bottom)`.
pub(crate) fn vertical_extent(shape: &FillShape) -> Option<(f32, f32)> {
  match shape {
    FillShape::Rect(size) => Some((0.0, size.height)),
    FillShape::RoundedRect { size, offset, .. } => Some((offset.y, offset.y + size.height)),
    FillShape::Ellipse { center, radius } => Some((center.y - radius.y, center.y + radius.y)),
    FillShape::Contoured(clip) => Some((clip.offset.y, clip.offset.y + clip.size.height)),
    FillShape::Path { .. } => None,
  }
}

/// Pushes the blend mode, isolation, and opacity a box composites with,
/// returning how many states went on.
fn push_compositing(style: &ComputedStyle, surface: &mut Surface) -> usize {
  let mut pushed = 0;

  if style.misc_data.mix_blend_mode != BlendMode::Normal {
    surface.push_blend_mode(style.misc_data.mix_blend_mode);
    pushed += 1;
  }
  if style.misc_data.isolation == Isolation::Isolate {
    surface.push_isolated();
    pushed += 1;
  }
  let opacity = style.svg_data.opacity.0;

  if opacity < 1.0 {
    surface.push_opacity(normalized(opacity));
    pushed += 1;
  }

  pushed
}

/// Whether the image of a node draws, so that one which is not loaded leaves the alternative text to
/// the next.
#[cfg(feature = "images")]
fn image_draws(node: &RenderNode) -> bool {
  if let Some(NodeKind::Image(image)) = node.node.as_ref().map(|source| &source.kind) {
    return drawn_source(image, &node.image_context(&node.context)).is_some();
  }

  true
}

#[cfg(not(feature = "images"))]
fn image_draws(_node: &RenderNode) -> bool {
  true
}

/// Whether the node is an image explicitly marked decorative by an empty alternate text, so its
/// content is emitted as an artifact instead of a `Figure` element.
fn decorative_image(node: &RenderNode) -> bool {
  image_alt(node) == Some("")
}
