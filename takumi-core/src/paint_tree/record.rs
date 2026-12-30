//! A paint device that records what the shared painters draw as drawables.

use std::mem;

use super::{
  document::{
    Drawable, FillRuleName, ImageSource, LineCapName, LineJoinName, Paint, PaintPoint, PaintRect,
    Role, Sampling, ShadowSide, Shape, Stroke,
  },
  runs::GlyphPaint,
};
use crate::layout::inline::ImageGlyph;
#[cfg(feature = "png")]
use crate::resources::image::to_data_url;
use crate::{
  context::BoxStyle,
  error::Result,
  geometry::{ComputedLayout, PathCommand, Point, Rect, Size},
  layout::{border::BorderProperties, inline::TextFragment},
  painter::{
    BoxBorderPainter, BoxFrame, BoxPainter, CellArea, CellBackground, FillShape, GlyphDevice,
    GlyphFill, LayerBounds, PaintDevice, PaintRole, ShadowShape, StripBackground, StrokeStyle,
    TableDecorations, TextClip, page_area,
  },
  path_data::path_data,
  resources::glyph::ResolvedBitmapGlyph,
  shadow::SizedShadow,
  style::{Affine, Color, LineJoin, PaintPhase},
};

/// A clip the painters pushed.
struct Clip {
  region: Shape,
  /// The complement of an exclusion clip, when the inside is cut out.
  outside: Option<Shape>,
}

/// The paint a mask's drawables take, which shows its content wherever they draw.
const MASK_INK: [u8; 4] = [0, 0, 0, 255];

/// Records draws in a node's local space as [`Drawable`]s.
///
/// Approximate: an aliased clip records as an antialiased one.
pub(super) struct Recorder {
  drawables: Vec<Drawable>,
  role: Role,
  clips: Vec<Clip>,
  /// The open layers, innermost last: each one's opacity and the drawables outside it.
  layers: Vec<(f32, Vec<Drawable>)>,
  shadow: Option<SizedShadow>,
  /// The block's index of each run of the text node it records, in order; empty for any other
  /// node, which draws no glyph runs.
  runs: Vec<usize>,
  /// Maps the node's space onto the page.
  transform: Affine,
  /// The size of the page.
  page: Size<f32>,
}

impl Recorder {
  /// A recorder for a box or image whose space `transform` maps onto a page of `page` pixels.
  pub(super) fn new(page: Size<f32>, transform: Affine) -> Self {
    Self {
      transform,
      page,
      drawables: Vec::new(),
      role: Role::Background,
      clips: Vec::new(),
      layers: Vec::new(),
      shadow: None,
      runs: Vec::new(),
    }
  }

  /// A recorder for a text node holding the block's runs `runs`, in order, its space mapped onto
  /// a page of `page` pixels by `transform`.
  pub(super) fn text(page: Size<f32>, transform: Affine, runs: Vec<usize>) -> Self {
    Self {
      runs,
      ..Self::new(page, transform)
    }
  }

  /// The recorded drawables, bottom first.
  pub(super) fn finish(self) -> Vec<Drawable> {
    self.drawables
  }

  /// `color`, or `None` when it shows nothing.
  fn visible(&self, color: Color) -> Option<[u8; 4]> {
    (color.0[3] > 0).then_some(color.0)
  }

  /// `transform` moved by the open text shadow's offset. A clip opened inside a text shadow clips
  /// what casts it, as Blink draws a text shadow's content into a `DropShadowPaintFilter` layer.
  fn shadow_moved(&self, transform: Affine) -> Affine {
    match self.shadow {
      Some(shadow) => Affine::translation(shadow.offset_x, shadow.offset_y) * transform,
      None => transform,
    }
  }

  /// The open clips, as shapes to clip to at once.
  fn clips(&self) -> Vec<Shape> {
    self
      .clips
      .iter()
      .map(|clip| clip.outside.as_ref().unwrap_or(&clip.region).clone())
      .collect()
  }

  /// The side of the innermost clip a shadow shows on, or everywhere when nothing clips it.
  fn shadow_side(&self) -> (ShadowSide, Shape) {
    match self.clips.last() {
      Some(clip) => (
        if clip.outside.is_some() {
          ShadowSide::Outside
        } else {
          ShadowSide::Inside
        },
        clip.region.clone(),
      ),
      None => (
        ShadowSide::Outside,
        Shape::Rect {
          rect: PaintRect::sized(Point::ZERO, Size::ZERO),
        },
      ),
    }
  }

  /// Records `shape`, filled or stroked, cast as `shadow`'s blurred shadow.
  fn cast(&mut self, shape: Shape, stroke: Option<Stroke>, shadow: &SizedShadow) {
    let Some(color) = self.visible(shadow.color) else {
      return;
    };
    let (visible, region) = self.shadow_side();

    self.drawables.push(Drawable::Shadow {
      role: self.role,
      shape,
      stroke,
      offset: shadow_offset(shadow),
      blur: shadow.blur_radius / 2.0,
      color,
      visible,
      region,
    });
  }

  /// Records the glyphs of the run at `run`, filled with `paint` and moved by `offset`.
  fn glyphs(
    &mut self,
    role: Role,
    run: usize,
    paint: Paint,
    offset: PaintPoint,
    blur: f32,
    stroke: Option<Stroke>,
  ) {
    self.drawables.push(Drawable::Glyphs {
      role,
      run,
      paint,
      offset,
      blur,
      stroke,
    });
  }
}

impl From<PaintRole> for Role {
  fn from(role: PaintRole) -> Self {
    match role {
      PaintRole::Background => Self::Background,
      PaintRole::Border => Self::Border,
      PaintRole::BoxShadow => Self::BoxShadow,
      PaintRole::Outline => Self::Outline,
      PaintRole::Image => Self::Image,
      PaintRole::Text => Self::Text,
      PaintRole::TextShadow => Self::TextShadow,
      PaintRole::TextDecoration => Self::TextDecoration,
      PaintRole::InlineBackground => Self::InlineBackground,
    }
  }
}

impl From<LineJoin> for LineJoinName {
  fn from(join: LineJoin) -> Self {
    match join {
      LineJoin::Miter => Self::Miter,
      LineJoin::Round => Self::Round,
      LineJoin::Bevel => Self::Bevel,
    }
  }
}

impl Stroke {
  /// An outline stroke of `width` joined as `join`, as text strokes and faux bold draw.
  fn outline(width: f32, join: LineJoin) -> Self {
    Self {
      width,
      dash: None,
      cap: LineCapName::Butt,
      join: join.into(),
    }
  }
}

fn shadow_offset(shadow: &SizedShadow) -> PaintPoint {
  PaintPoint {
    x: shadow.offset_x,
    y: shadow.offset_y,
  }
}

impl PaintDevice for Recorder {
  fn transform(&self) -> Affine {
    self.transform
  }

  fn visible_area(&self, transform: Affine) -> Option<Rect<f32>> {
    page_area(self.page, self.transform * self.shadow_moved(transform))
  }

  fn set_role(&mut self, role: PaintRole) {
    self.role = role.into();
  }

  fn fill_shape(&mut self, shape: &FillShape, color: Color, transform: Affine) {
    let shape = Shape::of(shape, transform);

    if let Some(shadow) = self.shadow {
      return self.cast(shape, None, &shadow);
    }

    let Some(color) = self.visible(color) else {
      return;
    };

    self.drawables.push(Drawable::Fill {
      role: self.role,
      shape,
      paint: Paint::Color { color },
      blend_mode: None,
      clips: self.clips(),
    });
  }

  fn stroke_shape(&mut self, shape: &FillShape, stroke: &StrokeStyle, transform: Affine) {
    let shape = Shape::of(shape, transform);
    let style = Stroke {
      width: stroke.width,
      dash: stroke.dash.map(Vec::from),
      cap: if stroke.round_cap {
        LineCapName::Round
      } else {
        LineCapName::Butt
      },
      join: LineJoinName::Miter,
    };

    if let Some(shadow) = self.shadow {
      return self.cast(shape, Some(style), &shadow);
    }

    let Some(color) = self.visible(stroke.color) else {
      return;
    };

    self.drawables.push(Drawable::Stroke {
      role: self.role,
      shape,
      stroke: style,
      paint: Paint::Color { color },
      clips: self.clips(),
    });
  }

  fn push_clip(&mut self, shape: &FillShape, transform: Affine) {
    let region = Shape::of(shape, self.shadow_moved(transform));

    self.clips.push(Clip {
      region,
      outside: None,
    });
  }

  fn push_clip_out(&mut self, shape: &FillShape, transform: Affine) {
    let transform = self.shadow_moved(transform);

    self.clips.push(Clip {
      outside: Some(Shape::outside(shape, transform)),
      region: Shape::of(shape, transform),
    });
  }

  fn push_aliased_clip(&mut self, shape: &FillShape, transform: Affine) {
    self.push_clip(shape, transform);
  }

  fn push_aliased_clip_out(&mut self, shape: &FillShape, transform: Affine) {
    self.push_clip_out(shape, transform);
  }

  fn pop_clip(&mut self) {
    self.clips.pop();
  }

  fn with_border_mask(
    &mut self,
    border: &BorderProperties,
    size: Size<f32>,
    origin: Point<f32>,
    content: impl FnOnce(&mut Self),
  ) {
    self.with_painted_mask(
      |mask| BoxBorderPainter::new(border, size).paint(origin, mask),
      content,
    );
  }

  fn begin_layer(&mut self, opacity: f32, _bounds: Option<LayerBounds>) {
    let outside = mem::take(&mut self.drawables);

    self.layers.push((opacity, outside));
  }

  fn end_layer(&mut self) {
    let Some((opacity, outside)) = self.layers.pop() else {
      return;
    };
    let inside = mem::replace(&mut self.drawables, outside);

    if !inside.is_empty() {
      self.drawables.push(Drawable::Group {
        opacity,
        drawables: inside,
      });
    }
  }

  fn fill_shadow(&mut self, shape: &ShadowShape, shadow: &SizedShadow, transform: Affine) {
    self.cast(Shape::of(&shape.fill_shape(), transform), None, shadow);
  }
}

impl GlyphDevice for Recorder {
  fn draw_image_glyph(
    &mut self,
    glyph: &ImageGlyph,
    size: Size<f32>,
    _fill: GlyphFill,
    transform: Affine,
  ) {
    let (width, height) = glyph.image().dimensions();

    // A drawable image has no shadow form, as a bitmap glyph's shadow has none in a run's outlines.
    if self.shadow.is_some() || width <= 0.0 || height <= 0.0 {
      return;
    }

    let src = glyph.src().to_string();
    let placed = transform * Affine::scale(size.width / width, size.height / height);
    let rect = PaintRect::bounding(width, height, placed);

    self.drawables.push(Drawable::Image {
      role: self.role,
      image: ImageSource { src, width, height },
      rect,
      clip: Shape::Rect { rect },
      sampling: Sampling::Smooth,
    });
  }

  fn fill_background_layers(
    &mut self,
    background: &StripBackground<'_>,
    clip: &FillShape,
    transform: Affine,
  ) {
    let layers = Paint::layers(
      &background.background.layers,
      background.strip.origin,
      &background.node.context,
    );
    self.layers(self.role, Shape::of(clip, transform), layers);
  }

  fn fill_text_clip(
    &mut self,
    background: &StripBackground<'_>,
    clip: &FillShape,
    transform: Affine,
    mask: &mut dyn FnMut(&mut dyn GlyphDevice),
  ) {
    self.with_painted_mask(
      |recorder| mask(recorder),
      |recorder| background.fill(clip, transform, recorder),
    );
  }

  fn begin_shadow(&mut self, shadow: &SizedShadow) {
    self.shadow = Some(*shadow);
  }

  fn end_shadow(&mut self) {
    self.shadow = None;
  }

  fn draw_glyph_run(&mut self, run: &TextFragment<'_>, fill: GlyphFill, frame: BoxFrame) {
    match fill {
      GlyphFill::Text => self.record_glyph_run(run, frame),
      GlyphFill::Mask => self.record_glyph_paths(run, frame, fill),
    }
  }
}

impl Recorder {
  /// Records what `content` draws as a [`Drawable::Masked`] showing only where `mask` draws.
  fn with_painted_mask(&mut self, mask: impl FnOnce(&mut Self), content: impl FnOnce(&mut Self)) {
    let role = self.role;
    let mut recorder = Recorder::new(self.page, self.transform);

    mask(&mut recorder);

    let outer = mem::take(&mut self.drawables);

    content(self);

    let content = mem::replace(&mut self.drawables, outer);

    self.drawables.push(Drawable::Masked {
      role,
      mask: recorder.finish(),
      content,
    });
  }

  /// Records `run`'s glyphs, or their shadow while one is open.
  fn record_glyph_run(&mut self, run: &TextFragment<'_>, frame: BoxFrame) {
    let Ok(index) = self.runs.binary_search(&run.index) else {
      return;
    };
    let text_stroke = self.text_stroke(run);

    if let Some(shadow) = self.shadow {
      let Some(color) = self.visible(shadow.color) else {
        return;
      };
      let offset = shadow_offset(&shadow);
      let blur = shadow.blur_radius / 2.0;

      self.glyphs(
        Role::TextShadow,
        index,
        Paint::Color { color },
        offset,
        blur,
        None,
      );
      if let Some((stroke, _)) = text_stroke {
        self.glyphs(
          Role::TextShadow,
          index,
          Paint::Color { color },
          offset,
          blur,
          Some(stroke),
        );
      }
      return;
    }

    self.record_glyph_paint(run, index, frame);
  }

  /// Records `run`'s glyphs in their own paint: the fill and the text stroke each over the whole
  /// run, in the order `paint-order` gives.
  fn record_glyph_paint(&mut self, run: &TextFragment<'_>, index: usize, frame: BoxFrame) {
    for phase in run
      .style
      .parent
      .svg_inherited_data
      .paint_order
      .text_phases()
    {
      match phase {
        PaintPhase::Fill => self.record_glyph_fill(run, index, frame),
        PaintPhase::Stroke => {
          if let Some((stroke, color)) = self.text_stroke(run) {
            self.glyphs(
              Role::TextStroke,
              index,
              Paint::Color { color },
              PaintPoint { x: 0.0, y: 0.0 },
              0.0,
              Some(stroke),
            );
          }
        }
        PaintPhase::Markers => {}
      }
    }
  }

  /// Records `run`'s glyph fills, with any faux bold, color layers, and bitmaps.
  fn record_glyph_fill(&mut self, run: &TextFragment<'_>, index: usize, frame: BoxFrame) {
    let text_style = &run.style;
    let join = run.style.parent.misc_inherited_data.stroke_linejoin;
    let origin = PaintPoint { x: 0.0, y: 0.0 };

    if let Some(color) = self.visible(text_style.color) {
      self.glyphs(self.role, index, Paint::Color { color }, origin, 0.0, None);
      if let Some(embolden) = run.embolden(frame.layout) {
        self.glyphs(
          self.role,
          index,
          Paint::Color { color },
          origin,
          0.0,
          Some(Stroke::outline(embolden, join)),
        );
      }
    }

    self.record_glyph_paths(run, frame, GlyphFill::Text);
  }

  /// Text keeps ordinary glyphs in the run. A mask needs their paths and strokes in black.
  fn record_glyph_paths(&mut self, run: &TextFragment<'_>, frame: BoxFrame, fill: GlyphFill) {
    let role = self.role;
    for glyph in run.placed_glyphs(frame.layout) {
      let placed = frame.place(glyph.transform);
      let shape = |paths: &[PathCommand]| Shape::Path {
        d: path_data(paths, placed),
        fill_rule: FillRuleName::Nonzero,
      };
      let layer = |paths: &[PathCommand], color| Drawable::Fill {
        role,
        shape: shape(paths),
        paint: Paint::Color { color },
        blend_mode: None,
        clips: Vec::new(),
      };
      match glyph.paint {
        GlyphPaint::Outline { paths, embolden } => {
          if fill == GlyphFill::Text {
            continue;
          }
          self.drawables.push(layer(paths, MASK_INK));
          for width in [Some(run.style.stroke_width), embolden]
            .into_iter()
            .flatten()
          {
            if width > 0.0 {
              self.drawables.push(Drawable::Stroke {
                role,
                shape: shape(paths),
                stroke: Stroke::outline(
                  width,
                  run.style.parent.misc_inherited_data.stroke_linejoin,
                ),
                paint: Paint::Color { color: MASK_INK },
                clips: Vec::new(),
              });
            }
          }
        }
        GlyphPaint::Layers(layers) => {
          for (color, paths) in layers {
            if let Some(color) = self.visible(color) {
              self.drawables.push(layer(
                paths,
                if fill == GlyphFill::Mask {
                  MASK_INK
                } else {
                  color
                },
              ));
            }
          }
        }
        GlyphPaint::Bitmap(bitmap) => self.record_bitmap(bitmap, run, placed),
      }
    }
  }

  /// Records a bitmap glyph of `run`, placed by `transform`.
  #[cfg(feature = "png")]
  fn record_bitmap(
    &mut self,
    bitmap: &ResolvedBitmapGlyph,
    run: &TextFragment<'_>,
    transform: Affine,
  ) {
    let Some(png) = bitmap.encode_png(run.font_data(), run.node.context.resources.cache().glyphs())
    else {
      return;
    };
    let [width, height] = [bitmap.size.width, bitmap.size.height].map(|n| n as f32);
    let placed = transform
      * Affine::translation(bitmap.placement.left as f32, -(bitmap.placement.top as f32))
      * Affine::scale(bitmap.scale_x, bitmap.scale_y);
    let rect = PaintRect::bounding(width, height, placed);

    self.drawables.push(Drawable::Image {
      role: self.role,
      image: ImageSource {
        src: to_data_url("image/png", &png),
        width,
        height,
      },
      rect,
      clip: Shape::Rect { rect },
      sampling: Sampling::Smooth,
    });
  }

  /// Approximate: without an encoder for the bitmap, it draws nothing.
  #[cfg(not(feature = "png"))]
  fn record_bitmap(
    &mut self,
    _bitmap: &ResolvedBitmapGlyph,
    _run: &TextFragment<'_>,
    _transform: Affine,
  ) {
  }

  /// The run's `-webkit-text-stroke` and its colour, when it shows.
  fn text_stroke(&self, run: &TextFragment<'_>) -> Option<(Stroke, [u8; 4])> {
    let text_style = &run.style;

    (text_style.stroke_width > 0.0)
      .then(|| {
        Stroke::outline(
          text_style.stroke_width,
          run.style.parent.misc_inherited_data.stroke_linejoin,
        )
      })
      .zip(self.visible(text_style.text_stroke_color))
  }
}

impl Recorder {
  pub(super) fn decorations(
    mut self,
    painter: &BoxPainter<'_>,
    text_clip: Option<&TextClip>,
    table: &TableDecorations,
  ) -> Result<Vec<Drawable>> {
    let context = painter.context();
    let location = painter.layout().location;
    let paint_box =
      |device: &mut Self, painter: &BoxPainter<'_>, origin, border: bool| -> Result<()> {
        painter.paint_normal_box_shadows(origin, device);
        device.background(painter, origin, text_clip)?;
        painter.paint_inset_box_shadows(origin, device);
        if border {
          painter.paint_border(origin, device);
        }
        Ok(())
      };
    match table {
      TableDecorations::None => paint_box(&mut self, painter, Point::ZERO, true)?,
      TableDecorations::Cell {
        paints_border,
        clip,
      } => {
        if let Some(clip) = clip {
          self.clip_cell(*clip);
        }
        paint_box(&mut self, painter, Point::ZERO, *paints_border)?;
      }
      TableDecorations::Table {
        grid,
        grid_offset,
        paints_border,
        columns,
      } => {
        let grid = BoxPainter::of_fragment(context, *grid);
        paint_box(&mut self, &grid, *grid_offset, *paints_border)?;
        for column in columns {
          self.cells(&column.node.context, location, &column.cells)?;
        }
      }
      TableDecorations::Part { cells } => {
        painter.paint_normal_box_shadows(Point::ZERO, &mut self);
        self.cells(context, location, cells)?;
        painter.paint_inset_box_shadows(Point::ZERO, &mut self);
      }
    }
    Ok(self.finish())
  }

  fn clip_cell(&mut self, cell: CellArea) {
    self.push_clip(
      &FillShape::Rect(cell.size),
      Affine::translation(cell.offset.x, cell.offset.y),
    );
  }

  fn cells(
    &mut self,
    context: &BoxStyle,
    location: Point<f32>,
    cells: &[CellBackground],
  ) -> Result<()> {
    for &CellBackground { cell, area } in cells {
      let layout = ComputedLayout::new(
        location + area.offset,
        area.size,
        Default::default(),
        Default::default(),
      );
      self.clip_cell(cell);
      self.background(&BoxPainter::new(context, layout), area.offset, None)?;
      self.pop_clip();
    }
    Ok(())
  }

  fn layers(&mut self, role: Role, shape: Shape, layers: Vec<(Paint, Option<String>)>) {
    for (paint, blend_mode) in layers {
      self.drawables.push(Drawable::Fill {
        role,
        shape: shape.clone(),
        paint,
        blend_mode,
        clips: self.clips(),
      });
    }
  }

  /// The background the box `painter` paints with its border box at `origin`, shown through
  /// `text_clip` when it has one.
  pub(super) fn background(
    &mut self,
    painter: &BoxPainter<'_>,
    origin: Point<f32>,
    text_clip: Option<&TextClip>,
  ) -> Result<()> {
    let background = painter.background();
    let layers = Paint::layers(&background.layers, Point::ZERO, painter.context());
    // Blink's `BoxPainterBase::PaintFillLayers` paints a background that blends in a layer of its
    // own, so its layers blend only with its colour and one another.
    let isolated = layers.iter().any(|(_, blend_mode)| blend_mode.is_some());

    if isolated {
      self.begin_layer(1.0, None);
    }
    painter.background_color(origin, self);
    if let Some(clip) = background.clip.shape(background.size) {
      let mask = background.clip.border_mask();
      let offset = origin + background.offset;
      let shape = Shape::of(
        &mask.map_or(clip, |_| FillShape::Rect(background.size)),
        Affine::translation(offset.x, offset.y),
      );
      let fill = |device: &mut Self| device.layers(Role::Background, shape, layers);
      match mask {
        Some(mask) => self.with_border_mask(&mask, background.size, offset, fill),
        None => fill(self),
      }
    }
    if let Some(text_clip) = text_clip {
      text_clip.paint_background(origin, self)?;
    }
    if isolated {
      self.end_layer();
    }
    Ok(())
  }
}
