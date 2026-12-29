//! End-to-end SVG rendering: run takumi-core layout, walk the tree, emit SVG.

use std::{collections::HashMap, io, rc::Rc, slice, sync::Arc};

use takumi_core::diagnostics::Warnings;
use takumi_core::{
  Fonts,
  context::RenderContext,
  error::Result,
  font_style::SizedFontStyle,
  geometry::{ComputedLayout, Point, Rect, Size},
  layout::{
    background_image_geometry::BackgroundLayer,
    border::BorderProperties,
    inline::{GraphemeImages, ImageGlyph, InlineBoxItem, PositionedInlineRun, VisualInlineBox},
    inline_box::{ReplacedInlineBox, resolve_inline_box},
    node::Node,
    omissions::Omissions,
    tree::RenderNode,
  },
  paint_chunk::OutlineRange,
  paint_property::EffectKind,
  painter::{
    BackgroundClipArea, BoxBackground, BoxBorderPainter, BoxFrame, BoxPainter, CellArea,
    CellBackground, FillShape, GlyphDevice, GlyphFill, LayerBounds, MaskPaint, MaskStroke,
    OverflowClip, OwnContent, PaintDevice, ShadowShape, StripBackground, StrokeStyle,
    TableDecorations, TextClip, UNBOUNDED,
  },
  path_data::{edges_path_data, path_data},
  resources::{cache::Cache, image::ImageSource},
  scene::Scene,
  shadow::SizedShadow,
  style::{
    Affine, BackgroundImage, BlendMode, Color, ComputedStyle, FillRule, FontFamily, Isolation,
    Lang, PaintPhase, SizingContext, StyleSheet, ToCss,
  },
  viewport::Viewport,
};
use typed_builder::TypedBuilder;

use crate::{
  Frame, GlyphStroke, GroupToken, Rgba, SvgDocument,
  box_model::{rounded_rect_path_data, shape_path_data},
  gradient::LayerEmitter,
  image::{Drawing, PRESERVE_ASPECT_NONE, emit_image},
  scene_emit::SceneEmitter,
  text::{emit_inline_content, emit_run_glyphs, emit_run_strokes, run_stroke},
};

/// Inputs for [`render`], built with [`SvgOptions::builder`].
#[derive(TypedBuilder)]
pub struct SvgOptions<'g> {
  /// The viewport to render in.
  pub(crate) viewport: Viewport,
  /// The font context.
  pub(crate) fonts: &'g Fonts,
  /// The root node to render.
  pub(crate) node: Node,
  /// Resources fetched externally, keyed by URL.
  #[builder(default)]
  pub(crate) images: HashMap<Arc<str>, ImageSource>,
  /// The image `src` each grapheme cluster draws as.
  #[builder(default)]
  pub(crate) grapheme_images: GraphemeImages,
  /// What the render keeps for the renders after it, [`Cache::shared`] unless it has its own.
  #[builder(default = Cache::shared())]
  pub(crate) cache: Cache,
  /// CSS stylesheets to apply before layout.
  #[builder(default)]
  pub(crate) stylesheet: Arc<StyleSheet>,
  /// Global animation time in milliseconds.
  #[builder(default = 0)]
  pub(crate) time_ms: u64,
  /// Per-render font fallback chain (family names in order).
  #[builder(default)]
  pub(crate) font_families: Option<FontFamily>,
  /// Default BCP-47 language tag applied to the root, inherited by nodes without their own `lang`.
  #[builder(default)]
  pub(crate) lang: Option<Lang>,
}

/// Renders a node tree to a vector SVG string.
pub fn render(options: SvgOptions<'_>) -> Result<String> {
  render_with_warnings(options, &Warnings::default())
}
/// Render with the current call's diagnostics.
#[doc(hidden)]
pub fn render_with_warnings(options: SvgOptions<'_>, warnings: &Warnings) -> Result<String> {
  let viewport = options.viewport;

  let context = RenderContext::builder()
    .warnings(warnings.clone())
    .fonts(
      options
        .fonts
        .snapshot_with_fallbacks(options.font_families.as_ref()),
    )
    .sizing(SizingContext::builder().viewport(viewport).build())
    .images(Rc::new(options.images))
    .grapheme_images(options.grapheme_images)
    .cache(options.cache)
    .stylesheet(options.stylesheet)
    .time_ms(options.time_ms)
    .style(Box::new(ComputedStyle::root(
      options.lang,
      options.font_families,
    )))
    .build();

  let root = RenderNode::from_node(&context, options.node);

  Omissions::default().report(&root);

  let scene = Scene::lay_out(root, viewport, true)?;
  let mut doc = SvgDocument::new(scene.size.width, scene.size.height)?;

  SceneEmitter { scene: &scene }.emit(&mut doc)?;

  Ok(doc.finish()?)
}

/// A render node laid out at its [`BoxFrame`].
pub(crate) struct PlacedBox<'n> {
  pub node: &'n RenderNode,
  pub frame: BoxFrame,
  painter: BoxPainter<'n>,
}

impl<'n> PlacedBox<'n> {
  pub(crate) fn new(node: &'n RenderNode, frame: BoxFrame) -> Self {
    Self {
      node,
      frame,
      painter: BoxPainter::new(&node.context, frame.layout),
    }
  }

  /// The box's border geometry, corners included.
  pub(crate) fn border(&self) -> &BorderProperties {
    self.painter.border()
  }

  /// The element's paint transform moved into absolute space, or `None` when
  /// it has none.
  fn element_transform(&self) -> Option<Affine> {
    let context = &self.node.context;
    let Point { x, y } = self.frame.origin;
    let size = self.frame.layout.size;
    let local = context
      .style
      .local_transform(size.width, size.height, &context.sizing);

    if local.is_identity() {
      return None;
    }
    // Children are emitted in absolute coordinates; move the local transform into
    // that space: M_abs = T(x, y) * local * T(-x, -y).
    Some(Affine::translation(x, y) * local * Affine::translation(-x, -y))
  }

  /// Absolute SVG path `d` for the rounded border box.
  pub(crate) fn border_box_path_data(&self) -> String {
    rounded_rect_path_data(self.border(), self.frame.layout.size, self.frame.origin)
  }

  /// Absolute SVG path `d` the box clips its children to, or `None` when
  /// overflow is visible.
  fn overflow_clip_path_data(&self) -> Option<String> {
    Some(
      match OverflowClip::of(
        &self.node.context,
        self.frame.layout,
        self.node.context.box_paint_offset(self.frame.layout),
      )? {
        OverflowClip::Rounded(clip) => shape_path_data(&(*clip).into(), self.frame.origin),
        OverflowClip::Axes(edges) => edges_path_data(Rect {
          left: self.frame.origin.x + edges.left,
          top: self.frame.origin.y + edges.top,
          right: self.frame.origin.x + edges.right,
          bottom: self.frame.origin.y + edges.bottom,
        }),
      },
    )
  }

  /// Emits the element's background (color then image layers) clipped to the
  /// region selected by `background-clip`, or through `text_clip` when it has one.
  fn emit_background(&self, text_clip: Option<&TextClip>, doc: &mut SvgDocument) -> io::Result<()> {
    emit_background(&self.painter, self.frame, text_clip, doc)
  }

  /// Emits the element's `mask-image` as an SVG `<mask>` painted into the border
  /// box and opens the masked group wrapping the element.
  pub(crate) fn begin_mask_group(&self, doc: &mut SvgDocument) -> io::Result<Option<GroupToken>> {
    let style = &self.node.context.style;
    let Some(images) = style.misc2_data.mask_image.as_deref() else {
      return Ok(None);
    };
    if !images.iter().any(BackgroundImage::paints) {
      return Ok(None);
    }
    let size = self.frame.layout.size;
    if size.width <= 0.0 || size.height <= 0.0 {
      return Ok(None);
    }

    let border = *self.painter.border();
    let mask = BoxBackground::mask(
      &self.node.context,
      self.frame.layout,
      border,
      self.node.context.box_paint_offset(self.frame.layout),
    );

    if !mask.layers.iter().all(BackgroundLayer::is_plain_mask) {
      let (token, reference) = doc.begin_mask(true)?;

      self.emit_composite_mask(&mask, doc)?;
      doc.end_mask(token)?;
      return Ok(Some(doc.begin_masked_group(&reference)?));
    }

    let (token, reference) = doc.begin_mask(false)?;
    let border_box = Frame::border_box(self.frame);
    let clip = if border.is_zero() {
      None
    } else if let Some(shape) = BackgroundClipArea::BorderBox(border).shape(size) {
      let clip = doc.clip_shape(&shape, self.frame.translation())?;

      Some(doc.begin_group(Affine::IDENTITY, 1.0, Some(&clip), None)?)
    } else {
      None
    };

    LayerEmitter::new(&self.node.context, doc).layers(&mask.layers, border_box)?;
    if let Some(clip) = clip {
      doc.end_group(clip)?;
    }
    doc.end_mask(token)?;
    Ok(Some(doc.begin_masked_group(&reference)?))
  }

  /// Emits `mask`'s layers as one luminance picture, each blended onto those before it.
  fn emit_composite_mask(&self, mask: &BoxBackground<'_>, doc: &mut SvgDocument) -> io::Result<()> {
    let border_box = Frame::border_box(self.frame);

    doc.rect(border_box, Rgba([0, 0, 0, 255]))?;
    for layer in &mask.layers {
      let area = BackgroundClipArea::mask(
        layer.clip,
        self.frame.layout,
        *self.painter.border(),
        self.node.context.box_paint_offset(self.frame.layout),
      );
      let Some(shape) = area.shape(mask.size) else {
        continue;
      };
      let clip = doc.clip_shape(&shape, self.frame.translation())?;

      for stroke in MaskStroke::of(layer.composite) {
        // The blend goes outside the clip, since a clipped group may be isolated.
        let blended = if stroke.blend_mode == BlendMode::Normal {
          None
        } else {
          Some(doc.begin_blend_group(&stroke.blend_mode.to_css_string())?)
        };
        let clipped = doc.begin_group(Affine::IDENTITY, 1.0, Some(&clip), None)?;

        if stroke.paint == MaskPaint::Gray {
          doc.rect(border_box, Rgba([0, 0, 0, 255]))?;
        }
        let shaped = if stroke.paint == MaskPaint::Black {
          None
        } else {
          let (token, reference) = doc.begin_mask(false)?;

          LayerEmitter::new(&self.node.context, doc).layers(slice::from_ref(layer), border_box)?;
          doc.end_mask(token)?;
          Some(doc.begin_masked_group(&reference)?)
        };
        let level = stroke.paint.level();

        doc.rect(border_box, Rgba([level, level, level, 255]))?;
        if let Some(shaped) = shaped {
          doc.end_group(shaped)?;
        }
        doc.end_group(clipped)?;
        if let Some(blended) = blended {
          doc.end_group(blended)?;
        }
      }
    }
    Ok(())
  }

  /// Opens a group clipping the element and its descendants to its `clip-path`.
  fn begin_clip_path_group(&self, doc: &mut SvgDocument) -> io::Result<Option<GroupToken>> {
    let Some(shape) = self.painter.clip_path() else {
      return Ok(None);
    };
    let clip = doc.clip_shape(&shape, self.frame.translation())?;

    doc
      .begin_group(Affine::IDENTITY, 1.0, Some(&clip), None)
      .map(Some)
  }

  /// Emits the outer `box-shadow`s behind the element.
  fn emit_box_shadows(&self, doc: &mut SvgDocument) -> io::Result<()> {
    DocumentDevice::paint(doc, |device| {
      self
        .painter
        .paint_normal_box_shadows(self.frame.origin, device);
    })
  }

  /// Emits the inset `box-shadow`s inside the element's padding box.
  fn emit_inset_box_shadows(&self, doc: &mut SvgDocument) -> io::Result<()> {
    DocumentDevice::paint(doc, |device| {
      self
        .painter
        .paint_inset_box_shadows(self.frame.origin, device);
    })
  }

  /// Emits the box's shadows, background, through `text_clip` when it has one, and border, as
  /// its part in a table, if any, paints them.
  pub(crate) fn emit_decorations(
    &self,
    text_clip: Option<&TextClip>,
    table: TableDecorations,
    doc: &mut SvgDocument,
  ) -> io::Result<()> {
    if !self.node.paints_own_box() {
      return Ok(());
    }

    match table {
      TableDecorations::None => self.emit_box(text_clip, true, doc),
      TableDecorations::Cell {
        paints_border,
        clip: None,
      } => self.emit_box(text_clip, paints_border, doc),
      TableDecorations::Cell {
        paints_border,
        clip: Some(clip),
      } => within_cell(doc, self.frame.origin, clip, |doc| {
        self.emit_box(text_clip, paints_border, doc)
      }),
      TableDecorations::Table {
        grid,
        grid_offset,
        paints_border,
        columns,
      } => {
        PlacedBox::new(
          self.node,
          BoxFrame::new(grid.layout(), self.frame.origin + grid_offset),
        )
        .emit_box(text_clip, paints_border, doc)?;
        for column in columns {
          for background in column.cells {
            emit_cell_background(&column.context, self.frame, background, doc)?;
          }
        }
        Ok(())
      }
      TableDecorations::Part { cells } => {
        self.emit_box_shadows(doc)?;
        for background in cells {
          emit_cell_background(&self.node.context, self.frame, background, doc)?;
        }
        self.emit_inset_box_shadows(doc)
      }
    }
  }

  /// Emits the box's shadows, background, through `text_clip` when it has one, and its border
  /// when `paints_border`.
  fn emit_box(
    &self,
    text_clip: Option<&TextClip>,
    paints_border: bool,
    doc: &mut SvgDocument,
  ) -> io::Result<()> {
    self.emit_box_shadows(doc)?;
    // `background-clip` picks the shape a background fills, never when it paints:
    // the border draws over the ring, as it does in Blink.
    self.emit_background(text_clip, doc)?;
    self.emit_inset_box_shadows(doc)?;
    if !paints_border {
      return Ok(());
    }
    DocumentDevice::paint(doc, |device| {
      self.painter.paint_border(self.frame.origin, device);
    })
  }

  /// Emits the box's outline.
  pub(crate) fn emit_outline(&self, doc: &mut SvgDocument) -> io::Result<()> {
    match self.painter.pending_outline(self.frame.origin) {
      Some(outline) => DocumentDevice::paint(doc, |device| outline.paint(device)),
      None => Ok(()),
    }
  }

  /// Emits the outlines in `range` of the elements in `content`, the box's inline content.
  pub(crate) fn emit_inline_outlines(
    &self,
    content: OwnContent<'_>,
    range: OutlineRange,
    doc: &mut SvgDocument,
  ) -> io::Result<()> {
    let font_style = content.font_style(&self.node.context);

    match content.inline_outlines(&font_style, self.frame.layout, range) {
      Some(outlines) => DocumentDevice::paint(doc, |device| {
        outlines.paint(self.frame.origin, |_| true, device);
      }),
      None => Ok(()),
    }
  }

  /// Emits `content`, the node's own: its inline content or its image. Block children are
  /// painted separately.
  pub(crate) fn emit_own_content(
    &self,
    content: OwnContent<'_>,
    doc: &mut SvgDocument,
  ) -> io::Result<()> {
    match content {
      OwnContent::Inline(_) | OwnContent::InlineLayer(..) => {
        emit_inline_content(content, &self.node.context, self.frame, doc)
      }
      OwnContent::Image(image) => emit_image(
        image,
        &self.node.image_context(self.painter.context()),
        &self.painter,
        self.frame,
        doc,
      ),
      OwnContent::None => Ok(()),
    }
  }
}

/// The groups a box's effects open around everything it and its descendants paint.
pub(crate) struct EffectGroups(Vec<GroupToken>);

impl EffectGroups {
  /// Opens the normal and filter effect stages of an inline box.
  pub(crate) fn open(
    placed: &PlacedBox,
    group_transform: Affine,
    doc: &mut SvgDocument,
  ) -> io::Result<Self> {
    let mut groups = Self::open_stage(placed, group_transform, EffectKind::Group, doc)?.0;

    groups.extend(placed.begin_clip_path_group(doc)?);

    if !placed.node.context.style.misc1_data.filter.is_empty() {
      groups.extend(Self::open_stage(placed, Affine::IDENTITY, EffectKind::Filter, doc)?.0);
    }

    Ok(Self(groups))
  }

  /// Opens one property-tree effect stage.
  pub(crate) fn open_stage(
    placed: &PlacedBox,
    group_transform: Affine,
    kind: EffectKind,
    doc: &mut SvgDocument,
  ) -> io::Result<Self> {
    let context = &placed.node.context;
    let style = &context.style;
    let mut groups = Vec::new();

    if !group_transform.is_identity() {
      groups.push(doc.begin_group(group_transform, 1.0, None, None)?);
    }

    if kind == EffectKind::Group {
      if style.misc_data.mix_blend_mode != BlendMode::Normal {
        groups.push(doc.begin_blend_group(&style.misc_data.mix_blend_mode.to_css_string())?);
      }
      if style.misc_data.isolation == Isolation::Isolate {
        groups.push(doc.begin_isolate_group()?);
      }
      groups.extend(placed.begin_mask_group(doc)?);

      if style.svg_data.opacity.0 < 1.0 {
        groups.push(doc.begin_group(Affine::IDENTITY, style.svg_data.opacity.0, None, None)?);
      }

      return Ok(Self(groups));
    }

    let filter_refs = doc.filter(
      &style.misc1_data.filter,
      context,
      placed.frame.layout.size,
      false,
    )?;

    groups.extend(doc.begin_filter_wrappers(&filter_refs)?);

    if !filter_refs.is_empty() {
      groups.push(doc.begin_group(
        Affine::IDENTITY,
        1.0,
        None,
        filter_refs.first().map(String::as_str),
      )?);
    }

    // An invisible rect anchors the filter region to the border box when nothing paints.
    if !filter_refs.is_empty() {
      doc.rect(Frame::border_box(placed.frame), Rgba::TRANSPARENT)?;
    }

    Ok(Self(groups))
  }

  /// The groups, outermost first.
  pub(crate) fn into_tokens(self) -> Vec<GroupToken> {
    self.0
  }

  /// Closes the groups, innermost first.
  pub(crate) fn close(self, doc: &mut SvgDocument) -> io::Result<()> {
    for group in self.0.into_iter().rev() {
      doc.end_group(group)?;
    }
    Ok(())
  }
}

/// A [`PaintDevice`] writing into an [`SvgDocument`], keeping the first write error.
pub(crate) struct DocumentDevice<'d> {
  doc: &'d mut SvgDocument,
  groups: Vec<GroupToken>,
  /// The shadow every draw becomes while one is open: its colour and offset.
  shadow: Option<(Color, Point<f32>)>,
  error: Option<io::Error>,
}

impl<'d> DocumentDevice<'d> {
  pub(crate) fn new(doc: &'d mut SvgDocument) -> Self {
    Self {
      doc,
      groups: Vec::new(),
      shadow: None,
      error: None,
    }
  }

  /// Surfaces the first write error.
  pub(crate) fn finish(self) -> io::Result<()> {
    self.error.map_or(Ok(()), Err)
  }

  /// Runs `paint` against `doc`, surfacing the first write error.
  pub(crate) fn paint(doc: &'d mut SvgDocument, paint: impl FnOnce(&mut Self)) -> io::Result<()> {
    let mut device = Self::new(doc);

    paint(&mut device);
    device.finish()
  }

  /// Runs `write` against the document unless an earlier write failed, keeping its error.
  pub(crate) fn write(&mut self, write: impl FnOnce(&mut SvgDocument) -> io::Result<()>) {
    if self.error.is_some() {
      return;
    }
    if let Err(error) = write(self.doc) {
      self.error = Some(error);
    }
  }

  /// Opens the group `open` writes, keeping the first write error.
  fn open_group(&mut self, open: impl FnOnce(&mut SvgDocument) -> io::Result<GroupToken>) {
    if self.error.is_some() {
      return;
    }

    match open(self.doc) {
      Ok(group) => self.groups.push(group),
      Err(error) => self.error = Some(error),
    }
  }

  /// Closes the most recent group, keeping the first write error.
  fn close_group(&mut self) {
    if let Some(group) = self.groups.pop() {
      self.write(|doc| doc.end_group(group));
    }
  }

  /// Opens a group clipped to `data`.
  fn begin_clip(&mut self, data: &str, rule: FillRule) {
    self.open_group(|doc| {
      let clip = doc.clip_path(data, rule, None)?;

      doc.begin_group(Affine::IDENTITY, 1.0, Some(&clip), None)
    });
  }

  /// `color` and `transform`, or the open shadow's colour and `transform` moved by its offset.
  fn shadowed(&self, color: Color, transform: Affine) -> (Color, Affine) {
    match self.shadow {
      Some((shadow, _)) => (shadow, self.shadow_moved(transform)),
      None => (color, transform),
    }
  }

  /// `transform` moved by the open shadow's offset. A clip opened inside a shadow clips what casts
  /// it, as Blink draws a text shadow's content into a `DropShadowPaintFilter` layer.
  fn shadow_moved(&self, transform: Affine) -> Affine {
    match self.shadow {
      Some((_, offset)) => Affine::translation(offset.x, offset.y) * transform,
      None => transform,
    }
  }
}

impl PaintDevice for DocumentDevice<'_> {
  fn transform(&self) -> Affine {
    self.doc.transform()
  }

  fn fill_shape(&mut self, shape: &FillShape, color: Color, transform: Affine) {
    let (color, transform) = self.shadowed(color, transform);

    self.write(|doc| match shape {
      FillShape::Rect(size) if transform.only_translation() => doc.rect(
        Frame::new(transform.x, transform.y, size.width, size.height),
        Rgba(color.0),
      ),
      _ => doc.fill_path_commands(&shape.to_commands(), transform, Rgba(color.0), shape.rule()),
    });
  }

  fn stroke_shape(&mut self, shape: &FillShape, stroke: &StrokeStyle, transform: Affine) {
    let (color, transform) = self.shadowed(stroke.color, transform);
    let stroke = StrokeStyle { color, ..*stroke };

    self.write(|doc| doc.stroke_path_commands(&shape.to_commands(), transform, &stroke));
  }

  fn push_clip(&mut self, shape: &FillShape, transform: Affine) {
    let transform = self.shadow_moved(transform);

    self.open_group(|doc| {
      let clip = doc.clip_shape(shape, transform)?;

      doc.begin_group(Affine::IDENTITY, 1.0, Some(&clip), None)
    });
  }

  fn push_clip_out(&mut self, shape: &FillShape, transform: Affine) {
    let everywhere = edges_path_data(Rect {
      left: -UNBOUNDED,
      top: -UNBOUNDED,
      right: UNBOUNDED,
      bottom: UNBOUNDED,
    });
    let data = format!(
      "{everywhere}{}",
      path_data(&shape.to_commands(), self.shadow_moved(transform))
    );

    self.begin_clip(&data, FillRule::EvenOdd);
  }

  fn push_aliased_clip_out(&mut self, shape: &FillShape, transform: Affine) {
    let everywhere = edges_path_data(Rect {
      left: -UNBOUNDED,
      top: -UNBOUNDED,
      right: UNBOUNDED,
      bottom: UNBOUNDED,
    });
    let data = format!(
      "{everywhere}{}",
      path_data(&shape.to_commands(), self.shadow_moved(transform))
    );

    self.open_group(|doc| {
      let clip = doc.aliased_clip_path(&data, FillRule::EvenOdd)?;

      doc.begin_group(Affine::IDENTITY, 1.0, Some(&clip), None)
    });
  }

  fn push_aliased_clip(&mut self, shape: &FillShape, transform: Affine) {
    let data = path_data(&shape.to_commands(), self.shadow_moved(transform));

    self.open_group(|doc| {
      let clip = doc.aliased_clip_path(&data, shape.rule())?;

      doc.begin_group(Affine::IDENTITY, 1.0, Some(&clip), None)
    });
  }

  fn pop_clip(&mut self) {
    self.close_group();
  }

  fn with_border_mask(
    &mut self,
    border: &BorderProperties,
    size: Size<f32>,
    origin: Point<f32>,
    content: impl FnOnce(&mut Self),
  ) {
    self.with_painted_mask(
      |device| BoxBorderPainter::new(border, size).paint(origin, device),
      content,
    );
  }

  fn begin_layer(&mut self, opacity: f32, _bounds: Option<LayerBounds>) {
    self.open_group(|doc| doc.begin_group(Affine::IDENTITY, opacity, None, None));
  }

  fn end_layer(&mut self) {
    self.close_group();
  }

  fn fill_shadow(&mut self, shape: &ShadowShape, shadow: &SizedShadow, transform: Affine) {
    let fill = shape.fill_shape();
    let data = path_data(
      &fill.to_commands(),
      Affine::translation(shadow.offset_x, shadow.offset_y) * transform,
    );

    self.write(|doc| {
      doc.with_blur(shadow.blur_radius, |doc| {
        doc.fill_path(&data, Rgba(shadow.color.0), fill.rule())
      })
    });
  }
}

impl GlyphDevice for DocumentDevice<'_> {
  fn fill_background_layers(
    &mut self,
    background: &StripBackground<'_>,
    clip: &FillShape,
    transform: Affine,
  ) {
    self.push_clip(clip, transform);
    self.write(|doc| {
      LayerEmitter::new(&background.node.context, doc).layers(
        &background.background.layers,
        Frame::border_box(background.strip),
      )
    });
    self.pop_clip();
  }

  fn begin_shadow(&mut self, shadow: &SizedShadow) {
    self.open_group(|doc| {
      let filter = (shadow.blur_radius > 0.0)
        .then(|| doc.blur_filter(shadow.blur_radius / 2.0))
        .transpose()?;

      doc.begin_group(Affine::IDENTITY, 1.0, None, filter.as_deref())
    });
    self.shadow = Some((
      shadow.color,
      Point {
        x: shadow.offset_x,
        y: shadow.offset_y,
      },
    ));
  }

  fn end_shadow(&mut self) {
    self.shadow = None;
    self.close_group();
  }

  fn draw_image_glyph(
    &mut self,
    glyph: &ImageGlyph,
    size: Size<f32>,
    fill: GlyphFill,
    transform: Affine,
  ) {
    // A shadow or a mask takes only the image's alpha, as a bitmap glyph does.
    let silhouette = match (self.shadow, fill) {
      (Some((color, _)), _) => Some(Rgba(color.0)),
      (None, GlyphFill::Mask) => Some(Rgba(Color::black().0)),
      (None, GlyphFill::Text) => None,
    };
    let transform = self.shadow_moved(transform);

    self.write(|doc| {
      let Some(drawing) = Drawing::of_glyph(glyph, size, doc) else {
        return Ok(());
      };
      let silhouette = silhouette
        .map(|color| doc.silhouette_filter(color))
        .transpose()?;
      let group = doc.begin_group(transform, 1.0, None, silhouette.as_deref())?;

      doc.draw(
        &drawing,
        Frame::new(0.0, 0.0, size.width, size.height),
        PRESERVE_ASPECT_NONE,
      )?;
      doc.end_group(group)
    });
  }

  fn draw_glyph_run(
    &mut self,
    run: &PositionedInlineRun,
    style: &SizedFontStyle,
    fill: GlyphFill,
    frame: BoxFrame,
  ) {
    let stroke = run_stroke(&run.glyph_run, style);

    if let Some((color, offset)) = self.shadow {
      let color = Rgba(color.0);
      let stroke = stroke.map(|stroke| GlyphStroke { color, ..stroke });

      return self
        .write(|doc| emit_run_glyphs(run, style, frame.shifted(offset), Some(color), stroke, doc));
    }
    if fill == GlyphFill::Mask {
      let black = Rgba(Color::black().0);
      let brush = &run.glyph_run.brush;
      let stroke = (brush.stroke_width > 0.0).then_some(GlyphStroke {
        color: black,
        width: brush.stroke_width,
        join: style.parent.misc_inherited_data.stroke_linejoin,
      });

      return self.write(|doc| emit_run_glyphs(run, style, frame, Some(black), stroke, doc));
    }

    self.write(|doc| {
      for phase in run.glyph_run.brush.paint_order.text_phases() {
        match (phase, stroke) {
          (PaintPhase::Fill, _) => emit_run_glyphs(run, style, frame, None, None, doc)?,
          (PaintPhase::Stroke, Some(stroke)) => emit_run_strokes(run, frame, stroke, doc)?,
          (PaintPhase::Stroke, None) | (PaintPhase::Markers, _) => {}
        }
      }

      Ok(())
    });
  }

  fn fill_text_clip(
    &mut self,
    background: &StripBackground<'_>,
    clip: &FillShape,
    transform: Affine,
    mask: &mut dyn FnMut(&mut dyn GlyphDevice),
  ) {
    self.with_painted_mask(
      |device| mask(device),
      |device| background.fill(clip, transform, device),
    );
  }
}

impl DocumentDevice<'_> {
  /// Emits what `content` draws in a group masked by the alpha of what `mask` draws.
  fn with_painted_mask(&mut self, mask: impl FnOnce(&mut Self), content: impl FnOnce(&mut Self)) {
    if self.error.is_some() {
      return;
    }
    let (token, reference) = match self.doc.begin_mask(false) {
      Ok(mask) => mask,
      Err(error) => {
        self.error = Some(error);
        return;
      }
    };

    mask(self);
    self.write(|doc| doc.end_mask(token));
    self.open_group(|doc| doc.begin_masked_group(&reference));
    content(self);
    self.close_group();
  }
}

/// Emits an in-flow replaced inline box where the inline layout positioned it.
pub(crate) fn emit_inline_box(
  inline_box: &VisualInlineBox,
  item: &InlineBoxItem<'_>,
  container: BoxFrame,
  doc: &mut SvgDocument,
) -> io::Result<()> {
  let Some(ReplacedInlineBox { node, layout }) =
    resolve_inline_box(inline_box, item, container.layout)
  else {
    return Ok(());
  };
  let placed = PlacedBox::new(
    node,
    BoxFrame::new(layout, container.origin + layout.location),
  );
  let group_transform = placed.element_transform().unwrap_or(Affine::IDENTITY);
  let groups = EffectGroups::open(&placed, group_transform, doc)?;

  placed.emit_decorations(None, TableDecorations::None, doc)?;

  let content_clip = placed
    .overflow_clip_path_data()
    .map(|data| doc.begin_clipped_group(&data))
    .transpose()?;

  placed.emit_own_content(OwnContent::of(placed.node), doc)?;
  if let Some(group) = content_clip {
    doc.end_group(group)?;
  }
  placed.emit_outline(doc)?;
  groups.close(doc)
}

/// The clip path `d` and fill rule for a background's `clip` area. A square border box needs none,
/// since the layers already stay inside it.
fn background_clip_path_data(
  background: &BoxBackground,
  frame: BoxFrame,
) -> Option<(String, FillRule)> {
  match background.clip.shape(background.size)? {
    FillShape::Rect(_) => None,
    shape => Some((
      shape_path_data(&shape, frame.origin + background.offset),
      shape.rule(),
    )),
  }
}

/// Emits the background of `context`, a table part, over `background.area` inside its cell, both
/// relative to `frame`, the box painting it.
fn emit_cell_background(
  context: &RenderContext,
  frame: BoxFrame,
  background: CellBackground,
  doc: &mut SvgDocument,
) -> io::Result<()> {
  let at = background.area.offset;
  let layout = ComputedLayout {
    location: frame.layout.location + at,
    size: background.area.size,
    border: Rect::default(),
    padding: Rect::default(),
  };
  let painter = BoxPainter::new(context, layout);

  within_cell(doc, frame.origin, background.cell, |doc| {
    emit_background(
      &painter,
      BoxFrame::new(layout, frame.origin + at),
      None,
      doc,
    )
  })
}

/// Emits the background `painter` paints at `frame` (color then image layers) clipped to the
/// region selected by `background-clip`, or through `text_clip` when it has one.
fn emit_background(
  painter: &BoxPainter<'_>,
  frame: BoxFrame,
  text_clip: Option<&TextClip>,
  doc: &mut SvgDocument,
) -> io::Result<()> {
  let background = painter.background();
  if matches!(background.clip, BackgroundClipArea::Text) {
    let Some(text_clip) = text_clip else {
      return Ok(());
    };
    let mut result = Ok(());

    DocumentDevice::paint(doc, |device| {
      result = text_clip.paint_background(frame.origin, device);
    })?;

    return result.map_err(io::Error::other);
  }
  // A blending layer mixes with the layers and color beneath it and nothing behind the box.
  let isolate = background
    .layers
    .iter()
    .any(|layer| layer.blend_mode != BlendMode::Normal)
    .then(|| doc.begin_isolate_group())
    .transpose()?;

  // The colour fill carries the clip shape itself, so it goes outside the
  // group. Only the image layers need the clip.
  if background.color.is_some() {
    DocumentDevice::paint(doc, |device| {
      painter.background_color(frame.origin, device);
    })?;
  }

  if background.layers.is_empty() {
    return Ok(());
  }
  if let Some(mask) = background.clip.border_mask() {
    DocumentDevice::paint(doc, |device| {
      let origin = frame.origin + background.offset;

      device.with_border_mask(&mask, background.size, origin, |device| {
        device.write(|doc| {
          LayerEmitter::new(painter.context(), doc)
            .layers(&background.layers, Frame::border_box(frame))
        });
      });
    })?;
    if let Some(isolate) = isolate {
      doc.end_group(isolate)?;
    }
    return Ok(());
  }
  let group = background_clip_path_data(&background, frame)
    .map(|(data, rule)| {
      let clip = doc.clip_path(&data, rule, None)?;

      doc.begin_group(Affine::IDENTITY, 1.0, Some(&clip), None)
    })
    .transpose()?;
  LayerEmitter::new(painter.context(), doc).layers(&background.layers, Frame::border_box(frame))?;
  if let Some(group) = group {
    doc.end_group(group)?;
  }
  if let Some(isolate) = isolate {
    doc.end_group(isolate)?;
  }
  Ok(())
}

/// Runs `emit` in a group clipped to `cell`, relative to `origin`.
fn within_cell(
  doc: &mut SvgDocument,
  origin: Point<f32>,
  cell: CellArea,
  emit: impl FnOnce(&mut SvgDocument) -> io::Result<()>,
) -> io::Result<()> {
  let at = origin + cell.offset;
  let clip = doc.clip_path(
    &edges_path_data(Rect {
      left: at.x,
      top: at.y,
      right: at.x + cell.size.width,
      bottom: at.y + cell.size.height,
    }),
    FillRule::NonZero,
    None,
  )?;
  let group = doc.begin_group(Affine::IDENTITY, 1.0, Some(&clip), None)?;

  emit(doc)?;
  doc.end_group(group)
}

#[cfg(test)]
mod tests {
  use takumi_core::{
    layout::node::{ImageData, ImageSourceInput},
    resources::image::to_data_url,
    style::{Color, ColorInput, Style, StyleDeclaration},
  };

  use super::*;

  /// Asserts that every tag of `svg` is closed by its own end tag, and that no other markup is in it.
  fn assert_tags_close(svg: &str) {
    let mut open = Vec::new();

    for markup in svg.split('<').skip(1) {
      let (tag, text) = markup.split_once('>').expect("a tag ends");

      assert!(
        !tag.starts_with(['!', '?']) && !text.contains('>'),
        "{markup}"
      );

      if let Some(name) = tag.strip_prefix('/') {
        assert_eq!(open.pop(), Some(name), "{svg}");
      } else if !tag.ends_with('/') {
        open.push(tag.split_whitespace().next().expect("a tag has a name"));
      }
    }
    assert!(open.is_empty(), "{open:?} not closed: {svg}");
  }

  /// Text, attribute values, and numbers built to break the markup leave the document well-formed
  /// XML with no character XML 1.0 forbids.
  #[test]
  fn hostile_input_keeps_the_document_well_formed() {
    let mut fonts = Fonts::default();
    let font = std::fs::read(
      std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../assets/fonts/archivo/Archivo-VariableFont_wdth,wght.ttf"),
    )
    .expect("read test font");

    fonts
      .register(takumi_core::resources::font::FontResource::new(font))
      .expect("load test font");

    let hostile = "&quot;'&lt;&amp;&gt;]]&gt;&lt;![CDATA[x]]&gt;\u{1}\u{8}\u{B}\u{C}\u{1F}\u{7F}\u{FFFE}\u{FFFF}\u{10FFFF}";
    let html = format!(
      r#"<div style="width:300px;height:200px;filter:drop-shadow(1e30px -1e30px 1e-30px red)" title="{hostile}" id="{hostile}" data-x="{hostile}">
        <p style="text-shadow:0 0 1e38px blue;transform:scale(1e30)">{hostile}</p>
        <img src="data:image/svg+xml,&lt;svg xmlns='http://www.w3.org/2000/svg' width='4' height='4'&gt;&lt;text&gt;{hostile}&lt;/text&gt;&lt;/svg&gt;" style="width:20px;height:20px">
        <svg width="40" height="40"><path d="M0 0L1e39 NaN L-1e-45 3.4e38Z" fill="url(&quot;#x&quot;)"/><text>{hostile}</text></svg>
      </div>"#
    );
    let node = takumi_core::html::from_html(&html, Default::default()).expect("parses");
    let svg = render(
      SvgOptions::builder()
        .node(node)
        .viewport(Viewport::new((300, 200)))
        .fonts(&fonts)
        .build(),
    )
    .expect("renders");
    assert_tags_close(&svg);
    assert!(
      svg
        .chars()
        .all(|c| matches!(c, '\t' | '\n' | '\r' | ' '..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..)),
      "{svg}"
    );
  }

  #[test]
  fn renders_svg_wrapper_at_viewport_size() {
    let fonts = Fonts::default();
    let svg = render(
      SvgOptions::builder()
        .node(Node::container([]))
        .viewport(Viewport::new((120, 80)))
        .fonts(&fonts)
        .build(),
    )
    .unwrap();
    assert!(svg.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\""));
    assert!(svg.contains("width=\"120\""));
    assert!(svg.contains("height=\"80\""));
    assert!(!svg.contains("base64"));
  }

  /// An `svg` element embedded as markup, here because a filter keeps its ops from SVG elements,
  /// takes the host color when the viewport it is drawn at, not its own canvas, makes it read the
  /// color.
  #[test]
  fn embedded_svg_markup_reads_the_color_at_the_size_it_is_drawn() {
    let markup = r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><filter id="f"><feGaussianBlur stdDeviation="1"/></filter><style>rect { fill: red } @media (min-width: 8px) { rect { fill: currentColor } }</style><rect width="4" height="4" filter="url(#f)"/></svg>"#;
    let image = Node::image(ImageData {
      src: ImageSourceInput::Buffer(markup.as_bytes().to_vec()),
      width: Some(16.0),
      height: Some(16.0),
    })
    .with_tag_name("svg");
    let blue = Style::default().with(StyleDeclaration::color(ColorInput::from(Color([
      0, 0, 255, 255,
    ]))));
    let fonts = Fonts::default();
    let svg = render(
      SvgOptions::builder()
        .node(Node::container([image]).with_style(blue))
        .viewport(Viewport::new((32, 32)))
        .fonts(&fonts)
        .build(),
    )
    .unwrap();
    let embedded = markup.replacen("<svg", r#"<svg color="rgb(0, 0, 255)""#, 1);

    assert!(svg.contains(&to_data_url("image/svg+xml", embedded.as_bytes())));
  }

  /// An SVG reached by URL and embedded as markup is defined at the size it is drawn, so a viewer
  /// evaluates its media queries where the color probe did.
  #[test]
  fn an_svg_url_embedded_as_markup_is_defined_at_the_size_it_is_drawn() {
    let markup = r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><filter id="f"><feGaussianBlur stdDeviation="1"/></filter><rect width="16" height="16" fill="red" filter="url(#f)"/></svg>"#;
    let url = to_data_url("image/svg+xml", markup.as_bytes());
    let image = Node::image(ImageData {
      src: ImageSourceInput::Url(url.as_str().into()),
      width: Some(4.0),
      height: Some(4.0),
    });
    let fonts = Fonts::default();
    let svg = render(
      SvgOptions::builder()
        .node(Node::container([image]))
        .viewport(Viewport::new((8, 8)))
        .fonts(&fonts)
        .build(),
    )
    .unwrap();
    let definition = svg
      .split("<image")
      .find(|element| element.contains(&url))
      .unwrap_or_default();

    assert!(definition.contains(r#"width="4""#), "{definition}");
    assert!(!definition.contains(r#"width="16""#), "{definition}");
  }

  /// One SVG URL embedded as markup for an `svg` element and for an image gets the markup of each,
  /// whichever draws first.
  #[test]
  fn an_svg_url_embeds_apart_for_an_svg_element_and_an_image() {
    let markup = r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><filter id="f"><feGaussianBlur stdDeviation="1"/></filter><rect width="4" height="4" fill="currentColor" filter="url(#f)"/></svg>"#;
    let url = to_data_url("image/svg+xml", markup.as_bytes());
    let image = || Node::image(url.as_str());
    let red = Style::default().with(StyleDeclaration::color(ColorInput::from(Color([
      255, 0, 0, 255,
    ]))));
    let fonts = Fonts::default();
    let render_both = |first: Node, second: Node| {
      render(
        SvgOptions::builder()
          .node(Node::container([first, second]).with_style(red.clone()))
          .viewport(Viewport::new((16, 8)))
          .fonts(&fonts)
          .build(),
      )
      .unwrap()
    };
    let element = to_data_url(
      "image/svg+xml",
      markup
        .replacen("<svg", r#"<svg color="rgb(255, 0, 0)""#, 1)
        .as_bytes(),
    );

    for svg in [
      render_both(image().with_tag_name("svg"), image()),
      render_both(image(), image().with_tag_name("svg")),
    ] {
      assert!(svg.contains(&format!(r#"href="{element}""#)));
      assert!(svg.contains(&format!(r#"href="{url}""#)));
    }
  }
}
