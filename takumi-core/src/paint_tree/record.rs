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
#[cfg(feature = "zlib")]
use crate::resources::image::to_data_url;
use crate::{
  font_style::SizedFontStyle,
  geometry::{PathCommand, Point, Size},
  layout::{border::BorderProperties, inline::PositionedInlineRun},
  painter::{
    BoxBorderPainter, BoxFrame, FillShape, GlyphDevice, GlyphFill, LayerBounds, PaintDevice,
    PaintRole, ShadowShape, StripBackground, StrokeStyle,
  },
  path_data::path_data,
  resources::{color_glyph::ColorGlyph, glyph::ResolvedBitmapGlyph, image::SvgOp},
  shadow::SizedShadow,
  style::{Affine, Color, LineJoin, PaintPhase},
};

/// A clip the painters pushed.
struct Clip {
  /// The region it keeps, as a shape to clip to.
  shape: Shape,
  /// The shape it keeps the inside or outside of.
  region: Shape,
  /// Whether it keeps the outside of `region`.
  outside: bool,
}

/// The paint a mask's drawables take, which shows its content wherever they draw.
const MASK_PAINT: Paint = Paint::Color {
  color: [0, 0, 0, 255],
};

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
}

impl Recorder {
  /// A recorder for a box or image whose space `transform` maps onto the page.
  pub(super) fn new(transform: Affine) -> Self {
    Self {
      transform,
      drawables: Vec::new(),
      role: Role::Background,
      clips: Vec::new(),
      layers: Vec::new(),
      shadow: None,
      runs: Vec::new(),
    }
  }

  /// A recorder for a text node holding the block's runs `runs`, in order, its space mapped onto
  /// the page by `transform`.
  pub(super) fn text(transform: Affine, runs: Vec<usize>) -> Self {
    Self {
      runs,
      ..Self::new(transform)
    }
  }

  /// The recorded drawables, bottom first.
  pub(super) fn finish(self) -> Vec<Drawable> {
    self.drawables
  }

  /// Records `drawable` directly.
  pub(super) fn push(&mut self, drawable: Drawable) {
    self.drawables.push(drawable);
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
  pub(super) fn clips(&self) -> Vec<Shape> {
    self.clips.iter().map(|clip| clip.shape.clone()).collect()
  }

  /// The side of the innermost clip a shadow shows on, or everywhere when nothing clips it.
  fn shadow_side(&self) -> (ShadowSide, Shape) {
    match self.clips.last() {
      Some(clip) => (
        if clip.outside {
          ShadowSide::Outside
        } else {
          ShadowSide::Inside
        },
        clip.region.clone(),
      ),
      None => (
        ShadowSide::Outside,
        Shape::Rect {
          rect: PaintRect {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
          },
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
      shape: region.clone(),
      region,
      outside: false,
    });
  }

  fn push_clip_out(&mut self, shape: &FillShape, transform: Affine) {
    let transform = self.shadow_moved(transform);

    self.clips.push(Clip {
      shape: Shape::outside(shape, transform),
      region: Shape::of(shape, transform),
      outside: true,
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
    let shape = Shape::of(clip, transform);

    for (paint, blend_mode) in strip_layers(background) {
      self.drawables.push(Drawable::Fill {
        role: self.role,
        shape: shape.clone(),
        paint,
        blend_mode,
        clips: self.clips(),
      });
    }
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

  fn draw_glyph_run(
    &mut self,
    run: &PositionedInlineRun,
    style: &SizedFontStyle,
    fill: GlyphFill,
    frame: BoxFrame,
  ) {
    match fill {
      GlyphFill::Text => self.record_glyph_run(run, style, frame),
      GlyphFill::Mask => self.record_glyph_mask(run, style, frame),
    }
  }
}

/// `background`'s `background-image` layers, each with its `background-blend-mode`, placed in the block.
fn strip_layers(background: &StripBackground<'_>) -> Vec<(Paint, Option<String>)> {
  Paint::layers(&background.background.layers, &background.node.context)
    .into_iter()
    .map(|(paint, blend_mode)| (paint.shifted(background.strip.origin), blend_mode))
    .collect()
}

impl Recorder {
  /// Records what `content` draws as a [`Drawable::Masked`] showing only where `mask` draws.
  fn with_painted_mask(&mut self, mask: impl FnOnce(&mut Self), content: impl FnOnce(&mut Self)) {
    let role = self.role;
    let mut recorder = Recorder::new(self.transform);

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
  fn record_glyph_run(
    &mut self,
    run: &PositionedInlineRun,
    style: &SizedFontStyle,
    frame: BoxFrame,
  ) {
    let Ok(index) = self.runs.binary_search(&run.index) else {
      return;
    };
    let text_stroke = self.text_stroke(run, style);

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

    self.record_glyph_paint(run, index, style, frame);
  }

  /// Records `run`'s glyphs in their own paint: the fill and the text stroke each over the whole
  /// run, in the order `paint-order` gives.
  fn record_glyph_paint(
    &mut self,
    run: &PositionedInlineRun,
    index: usize,
    style: &SizedFontStyle,
    frame: BoxFrame,
  ) {
    for phase in run.glyph_run.brush.paint_order.text_phases() {
      match phase {
        PaintPhase::Fill => self.record_glyph_fill(run, index, style, frame),
        PaintPhase::Stroke => {
          if let Some((stroke, color)) = self.text_stroke(run, style) {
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
  fn record_glyph_fill(
    &mut self,
    run: &PositionedInlineRun,
    index: usize,
    style: &SizedFontStyle,
    frame: BoxFrame,
  ) {
    let brush = &run.glyph_run.brush;
    let join = style.parent.misc_inherited_data.stroke_linejoin;
    let origin = PaintPoint { x: 0.0, y: 0.0 };

    if let Some(color) = self.visible(brush.color) {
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

    for glyph in run.placed_glyphs(frame.layout) {
      match glyph.paint {
        GlyphPaint::Outline { .. } => {}
        GlyphPaint::Layers(layers) => {
          for (color, paths) in layers {
            let Some(color) = self.visible(color) else {
              continue;
            };

            self.drawables.push(Drawable::Fill {
              role: self.role,
              shape: Shape::Path {
                d: path_data(paths, frame.place(glyph.transform)),
                fill_rule: FillRuleName::Nonzero,
              },
              paint: Paint::Color { color },
              blend_mode: None,
              clips: Vec::new(),
            });
          }
        }
        GlyphPaint::Drawing(drawing) => {
          self.record_drawing(drawing, frame.place(glyph.transform), brush.color.0[3]);
        }
        GlyphPaint::Bitmap(bitmap) => self.record_bitmap(bitmap, frame.place(glyph.transform)),
      }
    }
  }

  /// Records `run`'s glyphs, their stroke and faux bold in opaque black, as outlines any node can
  /// hold, for a mask.
  fn record_glyph_mask(
    &mut self,
    run: &PositionedInlineRun,
    style: &SizedFontStyle,
    frame: BoxFrame,
  ) {
    let join = style.parent.misc_inherited_data.stroke_linejoin;
    let stroke_width = run.glyph_run.brush.stroke_width;

    for glyph in run.placed_glyphs(frame.layout) {
      let placed = frame.place(glyph.transform);
      let shape = |paths: &[PathCommand]| Shape::Path {
        d: path_data(paths, placed),
        fill_rule: FillRuleName::Nonzero,
      };

      match glyph.paint {
        GlyphPaint::Outline { paths, embolden } => {
          self.drawables.push(Drawable::Fill {
            role: self.role,
            shape: shape(paths),
            paint: MASK_PAINT,
            blend_mode: None,
            clips: Vec::new(),
          });
          for width in [Some(stroke_width), embolden].into_iter().flatten() {
            if width > 0.0 {
              self.drawables.push(Drawable::Stroke {
                role: self.role,
                shape: shape(paths),
                stroke: Stroke::outline(width, join),
                paint: MASK_PAINT,
                clips: Vec::new(),
              });
            }
          }
        }
        GlyphPaint::Layers(layers) => {
          for (color, paths) in layers {
            if self.visible(color).is_some() {
              self.drawables.push(Drawable::Fill {
                role: self.role,
                shape: shape(paths),
                paint: MASK_PAINT,
                blend_mode: None,
                clips: Vec::new(),
              });
            }
          }
        }
        GlyphPaint::Drawing(drawing) => self.record_drawing(drawing, placed, u8::MAX),
        GlyphPaint::Bitmap(bitmap) => self.record_bitmap(bitmap, placed),
      }
    }
  }

  /// Records the fills of a color glyph placed by `transform`, faded by the text's `alpha`.
  ///
  /// Approximate: its blend modes and masks do not apply, since a drawable has neither.
  fn record_drawing(&mut self, drawing: &ColorGlyph, transform: Affine, alpha: u8) {
    let shape = |path: &[PathCommand]| Shape::Path {
      d: path_data(path, transform),
      fill_rule: FillRuleName::Nonzero,
    };
    // The open groups, `None` for one that does not clip.
    let mut groups = Vec::new();

    for op in &drawing.ops {
      match op {
        SvgOp::Pop => {
          groups.pop();
        }
        SvgOp::PushClip { path, .. } => groups.push(Some(shape(path))),
        SvgOp::Draw {
          path,
          fill: Some(fill),
          ..
        } => {
          let opacity = fill.opacity * f32::from(alpha) / 255.0;

          if let Some(paint) = Paint::of_op(&fill.paint, transform, opacity) {
            self.drawables.push(Drawable::Fill {
              role: self.role,
              shape: shape(path),
              paint,
              blend_mode: None,
              clips: groups.iter().flatten().cloned().collect(),
            });
          }
        }
        SvgOp::Draw { .. } | SvgOp::Image { .. } => {}
        _ => groups.push(None),
      }
    }
  }

  /// Records a bitmap glyph placed by `transform`.
  #[cfg(feature = "zlib")]
  fn record_bitmap(&mut self, bitmap: &ResolvedBitmapGlyph, transform: Affine) {
    let Some(png) = bitmap.image.encode_png() else {
      return;
    };
    let [width, height] = [bitmap.image.width(), bitmap.image.height()].map(|n| n as f32);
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
  #[cfg(not(feature = "zlib"))]
  fn record_bitmap(&mut self, _bitmap: &ResolvedBitmapGlyph, _transform: Affine) {}

  /// The run's `-webkit-text-stroke` and its colour, when it shows.
  fn text_stroke(
    &self,
    run: &PositionedInlineRun,
    style: &SizedFontStyle,
  ) -> Option<(Stroke, [u8; 4])> {
    let brush = &run.glyph_run.brush;

    (brush.stroke_width > 0.0)
      .then(|| {
        Stroke::outline(
          brush.stroke_width,
          style.parent.misc_inherited_data.stroke_linejoin,
        )
      })
      .zip(self.visible(brush.stroke_color))
  }
}
