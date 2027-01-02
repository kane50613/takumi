//! Walks a scene and draws its boxes, text and images onto a writer surface.

use std::{mem::replace, rc::Rc};

#[cfg(feature = "images")]
use takumi_core::layout::node::NodeKind;
use takumi_core::{
  diagnostics::WarningKind,
  geometry::Point,
  layout::tree::{BoxRef, NodeOrigin},
  paint_chunk::{ChunkPart, ConversionContext, PaintChunk, PropertySink},
  paint_property::{ClipId, ClipKind, ClipNode, EffectId, EffectKind, EffectNode},
  painter::{
    BoxFrame, BoxPainter, FillShape, InlineOutlines, OwnContent, PaintedInline, PendingOutline,
    TableDecorations, TextClip, paint_collapsed_borders,
  },
  path::Path,
  scene::{NodePaint, SceneView},
  style::FillRule,
  style::{Affine, BlendMode, Color, ComputedStyle, Display, Isolation, Lang},
};

#[cfg(feature = "images")]
use crate::image::drawn_source;
use crate::{
  background::within_cell,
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
  /// The page window this walk paints through.
  pub(crate) window: Window,
  /// Bleed outset applied to the page background fragment.
  pub(crate) background_bleed: f32,
  /// Whether this walk records marked content for the structure tree.
  pub(crate) tagged: bool,
  /// Color transform from the `filter` properties of the enclosing stacking contexts, applied to
  /// every color this subtree paints.
  pub(crate) color_filter: Option<ColorFilter>,
}

impl<'a> Emitter<'a> {
  pub(crate) fn new(scene: SceneView<'a>, document: &'a mut DocumentState, tagged: bool) -> Self {
    Self {
      scene,
      window: Window::default(),
      background_bleed: 0.0,
      tagged: tagged && document.tags.is_some(),
      document,
      color_filter: None,
    }
  }
}

impl Emitter<'_> {
  /// `node`'s filter chain as colors, warning about what is left out and keeping the first
  /// filter that stops the render.
  fn composed_filter(&mut self, node: BoxRef<'_>) -> Option<ColorFilter> {
    let filters = &node.context.style.misc1_data.filter;

    for filter in omitted_filters(filters, node.context.zoom()) {
      self.warn_omitted_filter(filter, node);
    }

    if let Some(unsupported) = unsupported_filter(filters) {
      self.document.fail(PdfError::UnsupportedFilter(unsupported));
    }

    ColorFilter::compose(self.color_filter.as_ref(), filters)
  }

  /// Warns that `filter` is left out, once for the document.
  fn warn_omitted_filter(&self, filter: String, node: BoxRef<'_>) {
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
  fn content_tag<'t>(&self, node: BoxRef<'t>) -> ContentTag<'t> {
    match node.get().context.style.lang.as_ref().map(Lang::as_str) {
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
    let chunks = PaintChunk::in_paint_order(scene.contexts);
    let owners = PaintChunk::effect_owners(&chunks, scene.properties);
    let window = self.window;
    let mut conversion = ConversionContext::new(scene.properties);
    let mut writer = ChunkWriter {
      emitter: self,
      surface,
      owners: &owners,
      current: Affine::IDENTITY,
      #[cfg(feature = "native-motion")]
      space: Affine::IDENTITY,
      entries: Vec::new(),
      error: None,
    };

    let mut clipped = false;
    for chunk in &chunks {
      if window.excludes_bounds(chunk.node.paint_bounds) || window.skips_bleed(chunk.node) {
        continue;
      }
      let foreign = window.is_foreign(chunk.node.page_top);
      if let Some(area) = window.area
        && foreign != clipped
      {
        conversion.switch_to(Default::default(), &mut writer);
        if foreign {
          writer
            .surface
            .push_clip_path(&Path::from_rect(area), &FillRule::NonZero);
        } else {
          writer.surface.pop();
        }
        clipped = foreign;
      }
      conversion.switch_to(chunk.state(), &mut writer);
      writer.emit(chunk);
    }

    conversion.finish(&mut writer);
    if clipped {
      writer.surface.pop();
    }
    writer.error.map_or(Ok(()), Err)
  }

  /// Pushes the box's mask, returning how many states went on.
  fn push_mask(&mut self, node: BoxRef<'_>, frame: BoxFrame, surface: &mut Surface) -> usize {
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
    node: BoxRef<'_>,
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
    node: BoxRef<'_>,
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
    node: BoxRef<'_>,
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
    node: BoxRef<'_>,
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

  /// Draws a text-bearing box's runs.
  fn emit_node_text(
    &mut self,
    (node, content): (BoxRef<'_>, OwnContent<'_>),
    frame: BoxFrame,
    surface: &mut Surface,
  ) -> Result<(), PdfError> {
    visit_inline_layout((node, content), frame.layout, |painted| {
      self.draw_runs(node, painted, frame, surface);
    })?;
    Ok(())
  }

  /// Paints the runs on the lines this page owns through takumi-core's text painter, the box
  /// painting them at `frame`.
  fn draw_runs(
    &mut self,
    node: BoxRef<'_>,
    painted: &PaintedInline<'_>,
    frame: BoxFrame,
    surface: &mut Surface,
  ) {
    let y = painted.frame(frame.origin).origin.y;
    let window = self.window;
    let mut device = self.device(surface).with_content(node);

    painted.paint_filtered(
      frame.origin,
      |item| window.shows_line_item(item.below(y)),
      &mut device,
    );
  }

  /// Opens the marked-content region for a box or a decorative image.
  pub(crate) fn start_tagged_node(&mut self, node: BoxRef<'_>, surface: &mut Surface) {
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
      let item = node
        .ancestors()
        .find(|ancestor| ancestor.context.style.base_data.display == Display::ListItem);

      if let Some(owner) = item.or(node.parent()) {
        if let Some(tags) = self.tags() {
          tags.record_label(owner.id, identifier);
        }
        return;
      }
    }
    if let Some(tags) = self.tags() {
      tags.record(node.id, identifier);
    }
  }
}

/// What entering a clip or an effect replaced, restored when it is left.
enum Entered {
  /// A clip or a group, with the surface states it pushed.
  Space {
    pushed: usize,
    current: Affine,
    #[cfg(feature = "native-motion")]
    space: Affine,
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
  #[cfg(feature = "native-motion")]
  space: Affine,
  entries: Vec<Entered>,
  error: Option<PdfError>,
}

impl<'a> ChunkWriter<'_, 'a, '_, '_> {
  /// The box `paint` names and its offset, pushing a transform when needed; returns how many.
  fn place(&mut self, paint: &NodePaint) -> Option<(BoxRef<'a>, BoxFrame, usize)> {
    let node = paint.resolve(self.emitter.scene.boxes);
    let layout = paint.layout(self.emitter.scene.results).ok()?;
    #[cfg(feature = "native-motion")]
    let world = self.space * paint.transform;
    #[cfg(not(feature = "native-motion"))]
    let world = paint.transform;
    let relative = self.current.invert().unwrap_or(Affine::IDENTITY) * world;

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
      #[cfg(feature = "native-motion")]
      let world = self.space * paint.transform;
      #[cfg(not(feature = "native-motion"))]
      let world = paint.transform;
      (world, 0.0)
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
  fn emit(&mut self, chunk: &PaintChunk<'a>) {
    #[cfg(feature = "native-motion")]
    let world_bounds = if self.space == Affine::IDENTITY {
      chunk.node.paint_bounds
    } else {
      chunk.node.paint_bounds.and_then(|b| b.mapped(self.space))
    };
    #[cfg(not(feature = "native-motion"))]
    let world_bounds = chunk.node.paint_bounds;
    if self.error.is_some() || self.emitter.window.excludes_bounds(world_bounds) {
      return;
    }
    let Some((node, frame, pushed)) = self.place(chunk.node) else {
      return;
    };
    if pushed == 0 && chunk.is_empty_table_decoration(self.emitter.scene.boxes) {
      return;
    }
    let outer_frame = self.emitter.window.frame;

    self.emitter.window.frame = self.line_frame(chunk.node, frame, pushed);

    let emitter = &mut *self.emitter;
    let surface = &mut *self.surface;
    let content = || OwnContent::of_paint(emitter.scene, node, chunk.node);
    let result = match chunk.part {
      ChunkPart::Canvas => {
        if let Some(canvas) = node.canvas_background()
          && let Some(painter) = BoxPainter::of_canvas(chunk.node, node)
        {
          emitter.emit_background(canvas, &painter, frame, surface);
        }
        Ok(())
      }
      ChunkPart::Decorations => {
        let scene = emitter.scene;

        TextClip::of(scene.boxes, scene.results, chunk.node, &node.context)
          .and_then(|text_clip| {
            let table = TableDecorations::of(scene.boxes, scene.results, chunk.node)?;
            let painter = BoxPainter::of(scene.results, chunk.node, &node.context)?;

            emitter.emit_decorations(node, &painter, frame, text_clip.as_ref(), table, surface);
            Ok(())
          })
          .map_err(PdfError::from)
      }
      ChunkPart::CollapsedBorders => {
        // The window maps onto the table only while no transform was pushed for it.
        let visible = (pushed == 0)
          .then_some(emitter.window.y)
          .flatten()
          .map(|(top, bottom)| (top - frame.origin.y, bottom - frame.origin.y));

        paint_collapsed_borders(
          node,
          emitter.scene.results,
          chunk.node,
          frame.translation(),
          visible,
          &mut emitter.device(surface),
        )
        .map_err(PdfError::from)
      }
      ChunkPart::Content => {
        emitter.emit_tagged_content(node, &content(), chunk.node, frame, surface)
      }
      ChunkPart::InlineOutlines(range) => {
        let content = content();
        let font_style = content.font_style(&node.context);

        if let Some(outlines) = content.inline_outlines(&font_style, range) {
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
        #[cfg(feature = "native-motion")]
        space,
        window,
      }) => {
        pop_transforms(self.surface, pushed);
        self.current = current;
        #[cfg(feature = "native-motion")]
        {
          self.space = space;
        }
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
    #[cfg(feature = "native-motion")]
    let space = self.space;
    #[cfg(feature = "native-motion")]
    let world_clip = space * clip.transform;
    #[cfg(not(feature = "native-motion"))]
    let world_clip = clip.transform;
    let relative = current.invert().unwrap_or(Affine::IDENTITY) * world_clip;
    let mut pushed = 0;
    let Some(shape) = clip.kind.shape() else {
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
      self.current = world_clip;
      Point::ZERO
    };

    // A clip keeps content off the page but not out of the text layer, so what it cuts away must
    // never be emitted; only a clip in page space maps onto the window's axis.
    if current == Affine::IDENTITY
      && relative.only_translation()
      && let Some((top, bottom)) = Window::vertical_extent(shape)
    {
      self
        .emitter
        .window
        .narrow(origin.y + top, origin.y + bottom);
    }
    // A path clip is written out in full for every box, so each time counts as painting it. Past
    // the allowance the clip keeps no area, which leaves the content out.
    let paid = match shape {
      FillShape::Path { commands, .. } => {
        let resources = &self.emitter.scene.boxes.root().context.resources;

        resources.paint(commands.len() as u64)
      }
      _ => true,
    };
    let path = paid.then(|| shape_path(shape, origin)).flatten();

    if let Some(path) = path.or_else(|| empty_path(origin)) {
      self.surface.push_clip_path(&path, &shape.rule());
      pushed += 1;
    }

    self.entries.push(Entered::Space {
      pushed,
      current,
      #[cfg(feature = "native-motion")]
      space,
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

    #[cfg(feature = "native-motion")]
    if let EffectKind::Projective(pid) = effect.kind {
      let (current, space, window) = (self.current, self.space, self.emitter.window);
      if let Some(owner) = owner {
        let node = owner.resolve(self.emitter.scene.boxes);
        node
          .context
          .resources
          .warnings()
          .push_once("pdf-perspective", || WarningKind::UnsupportedValue {
            message:
              "PDF does not support 3D perspective transforms; using a 2D affine approximation."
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
      let world = space * affine;
      let relative = current.invert().unwrap_or(Affine::IDENTITY) * world;
      let mut pushed = 0;
      if relative != Affine::IDENTITY {
        self.surface.push_transform(&relative);
        pushed += 1;
        self.current = world;
      }
      self.space = world;
      self.entries.push(Entered::Space {
        pushed,
        current,
        space,
        window,
      });
      return;
    }

    if effect.kind != EffectKind::Group
      && let Some(owner) = owner
    {
      let filter = self
        .emitter
        .composed_filter(owner.resolve(self.emitter.scene.boxes));
      let outer = replace(&mut self.emitter.color_filter, filter);

      return self.entries.push(Entered::Filter(outer));
    }
    let (current, window) = (self.current, self.emitter.window);
    #[cfg(feature = "native-motion")]
    let space = self.space;
    let mut pushed = 0;

    if let Some(owner) = owner {
      let node = owner.resolve(self.emitter.scene.boxes);

      pushed += push_compositing(&node.context.style, self.surface);

      if let Some((_, frame, transformed)) = self.place(owner) {
        if transformed > 0 {
          #[cfg(feature = "native-motion")]
          {
            self.current = space * owner.transform;
          }
          #[cfg(not(feature = "native-motion"))]
          {
            self.current = owner.transform;
          }
        }
        pushed += transformed + self.emitter.push_mask(node, frame, self.surface);
      }
    }
    self.entries.push(Entered::Space {
      pushed,
      current,
      #[cfg(feature = "native-motion")]
      space,
      window,
    });
  }

  fn end_effect(&mut self) {
    self.leave();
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
fn image_draws(node: BoxRef<'_>) -> bool {
  if let Some(NodeKind::Image(image)) = node.node.as_ref().map(|source| &source.kind) {
    return drawn_source(image, &node.image_context(&node.context)).is_some();
  }

  true
}

#[cfg(not(feature = "images"))]
fn image_draws(_node: BoxRef<'_>) -> bool {
  true
}

/// Whether the node is an image explicitly marked decorative by an empty alternate text, so its
/// content is emitted as an artifact instead of a `Figure` element.
fn decorative_image(node: BoxRef<'_>) -> bool {
  image_alt(node) == Some("")
}
