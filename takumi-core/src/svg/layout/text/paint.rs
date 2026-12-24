//! Text as the shapes and pictures it paints, after Blink's `TextFragmentPainter` for SVG.

use std::{iter::once, mem, ptr, rc::Rc, sync::Arc};

use skrifa::{FontRef, MetadataProvider, raw::types::F2Dot14};

use super::{
  Container, DecorationStyle, Fill, Stroke, SvgLayout, TextElement,
  layout_algorithm::{LaidOutText, PlacedFragment},
};
use crate::{
  fonts::{font_custom_platform_data::FontCustomPlatformData, simple_font_data::SimpleFontData},
  geometry::{PathCommand, Rect, Size},
  layout::inline::decorations::{DecoratingBox, DecorationFont},
  resources::{
    cache::Cache,
    color_glyph::ColorGlyph,
    font::{RunFace, RunSynthesis},
    glyph::{ResolvedBitmapGlyph, ResolvedGlyph, ResolvedOutlineGlyph},
    image::{SvgImageData, SvgOp},
  },
  style::{
    Affine, Color, ImageScalingAlgorithm, LineCap, LineJoin, SizedTextDecorationThickness,
    TextDecorationLines, TextUnderlinePosition,
  },
  svg::layout::{
    budget::Budget,
    object::{LayoutObject, Paint, Picture, PictureContent, Shape},
  },
};

/// The miter limit of the outline of a synthetic bold glyph.
const BOLD_MITER_LIMIT: f32 = 4.0;

/// A face at the size and variation coordinates a glyph was shaped with.
struct ResolvedFont {
  typeface: Arc<FontCustomPlatformData>,
  normalized_coords: Vec<F2Dot14>,
  size: f32,
  synthesis: RunSynthesis,
}

impl ResolvedFont {
  fn new(font_data: &SimpleFontData) -> Self {
    Self {
      typeface: Arc::clone(&font_data.face.typeface),
      normalized_coords: font_data.normalized_coords(),
      size: font_data.size,
      synthesis: font_data.synthesis(),
    }
  }

  /// The face its glyphs resolve against, filled with `foreground`.
  fn face(&self, foreground: Color) -> RunFace<'_> {
    RunFace {
      font_id: self.typeface.id,
      font_index: self.typeface.index,
      font_size: self.size,
      normalized_coords: &self.normalized_coords,
      synthesis: self.synthesis,
      foreground,
    }
  }
}

/// A glyph and where it is drawn.
struct PositionedGlyph {
  transform: Affine,
  id: u32,
  font: Rc<ResolvedFont>,
}

/// The glyphs of the consecutive fragments of one element, which paint together.
struct LaidOutSpan<'e> {
  element: &'e TextElement,
  glyphs: Vec<PositionedGlyph>,
  /// Painted before the glyphs.
  underline: Option<DecorationLine<'e>>,
  /// Painted before the glyphs.
  overline: Option<DecorationLine<'e>>,
  /// Painted after the glyphs.
  line_through: Option<DecorationLine<'e>>,
}

/// A decoration line to paint with the paint of the element that declared it.
struct DecorationLine<'e> {
  commands: Vec<PathCommand>,
  style: &'e DecorationStyle,
}

/// The objects the spans of a text paint, in paint order. Each path command is charged to the
/// budget before it is kept, so what a text may allocate is bounded as what it may paint is.
struct TextPainter<'b> {
  budget: &'b mut Budget,
  /// Whether the budget ran out, which ends the painting.
  exhausted: bool,
  objects: Vec<LayoutObject>,
  /// The box of the text, which every object reports as its bounds.
  bounds: Rect<f32>,
  abs_transform: Affine,
  cache: Cache,
}

impl SvgLayout<'_> {
  /// Paints the laid out text into `parent`.
  pub(super) fn paint_text(&mut self, text: &LaidOutText<'_, '_>, parent: &mut Container) {
    let cache = self.styles.root_context().cache().clone();
    let mut painter = TextPainter {
      budget: &mut self.budget,
      exhausted: false,
      objects: Vec::new(),
      bounds: text.bounds,
      abs_transform: parent.abs_transform,
      cache,
    };

    for span in LaidOutSpan::of(text) {
      painter.paint_span(&span);
    }

    parent.children.append(&mut painter.objects);
  }
}

impl<'e> LaidOutSpan<'e> {
  /// The spans of `text`, each the consecutive fragments of one element.
  fn of(text: &LaidOutText<'e, '_>) -> Vec<Self> {
    let mut faces: Vec<(&SimpleFontData, Rc<ResolvedFont>)> = Vec::new();
    let mut spans: Vec<(Self, Vec<&PlacedFragment<'_, '_>>)> = Vec::new();

    for placed in &text.fragments {
      let element = text.content.element(placed.fragment.node);
      let mut glyphs = Vec::new();
      let (x, y) = placed.origin;

      placed
        .fragment
        .shape
        .for_each_glyph(0.0, |_, glyph, offset, advance, font_data| {
          let Some(font_data) = font_data else {
            return;
          };
          let font = match faces.iter().find(|(cached, _)| ptr::eq(*cached, font_data)) {
            Some((_, font)) => Rc::clone(font),
            None => {
              let font = Rc::new(ResolvedFont::new(font_data));

              faces.push((font_data, Rc::clone(&font)));
              font
            }
          };

          glyphs.push(PositionedGlyph {
            transform: placed.transform * Affine::translation(x + advance + offset.x, y + offset.y),
            id: u32::from(glyph),
            font,
          });
        });

      match spans.last_mut() {
        Some((span, fragments)) if ptr::eq(span.element, element) => {
          span.glyphs.extend(glyphs);
          fragments.push(placed);
        }
        _ => spans.push((
          Self {
            element,
            glyphs,
            underline: None,
            overline: None,
            line_through: None,
          },
          vec![placed],
        )),
      }
    }

    spans
      .into_iter()
      .map(|(mut span, fragments)| {
        let decorations = &span.element.decorations;

        span.underline = decoration_line(
          &fragments,
          TextDecorationLines::UNDERLINE,
          &decorations.underline,
        );
        span.overline = decoration_line(
          &fragments,
          TextDecorationLines::OVERLINE,
          &decorations.overline,
        );
        span.line_through = decoration_line(
          &fragments,
          TextDecorationLines::LINE_THROUGH,
          &decorations.line_through,
        );
        span
      })
      .collect()
  }
}

/// The `line` under each of `fragments`, as Blink's `TextDecorationInfo` places it in the font of
/// each, painted in `style`.
fn decoration_line<'e>(
  fragments: &[&PlacedFragment<'_, '_>],
  line: TextDecorationLines,
  style: &'e Option<Rc<DecorationStyle>>,
) -> Option<DecorationLine<'e>> {
  let style = style.as_deref()?;
  let mut commands = Vec::new();

  for placed in fragments {
    let Some(metrics) = placed.fragment.metrics else {
      continue;
    };
    let (x, y) = placed.origin;
    let font = DecorationFont::new(metrics, placed.fragment.node.context.sizing.font_size);
    let thickness = font.thickness(SizedTextDecorationThickness::Auto);
    let top = DecoratingBox::new(font, 0.0).line_top(
      line,
      (TextUnderlinePosition::Auto, None),
      -metrics.ascent,
      thickness,
    );

    if Rect::positive_from_xywh(x, y + top, placed.width, thickness).is_some() {
      commands.extend(
        PathCommand::rectangle(x, y + top, placed.width, thickness)
          .into_iter()
          .map(|command| command.transformed(placed.transform)),
      );
    }
  }

  Some(DecorationLine {
    commands: PathCommand::normalize(&commands)?.commands,
    style,
  })
}

impl TextPainter<'_> {
  fn paint_span(&mut self, span: &LaidOutSpan<'_>) {
    let opacity = span.element.opacity;

    if self.exhausted || opacity <= 0.0 {
      return;
    }

    let first = self.objects.len();

    self.paint_span_objects(span);

    if opacity < 1.0 && self.objects.len() > first {
      let mut group = Container::new(self.abs_transform);

      group.opacity = opacity;
      group.children = self.objects.split_off(first);
      group.finish();
      self.objects.push(LayoutObject::Container(Box::new(group)));
    }
  }

  /// The decorations and glyphs of `span`, in paint order.
  fn paint_span_objects(&mut self, span: &LaidOutSpan<'_>) {
    let visible = span.element.visible;

    self.paint_line(span.overline.as_ref(), visible);
    self.paint_line(span.underline.as_ref(), visible);

    let mut outlines = Vec::new();

    for glyph in &span.glyphs {
      if self.exhausted {
        return;
      }

      self.paint_glyph(span, glyph, &mut outlines);
    }

    self.flush(span, &mut outlines);
    self.paint_line(span.line_through.as_ref(), visible);
  }

  fn paint_line(&mut self, line: Option<&DecorationLine<'_>>, visible: bool) {
    if let Some(line) = line {
      self.push(
        visible,
        line.style.fill.clone(),
        line.style.stroke.clone(),
        false,
        line.commands.clone(),
      );
    }
  }

  fn push(
    &mut self,
    visible: bool,
    fill: Option<Fill>,
    stroke: Option<Stroke>,
    stroke_first: bool,
    commands: Vec<PathCommand>,
  ) {
    if !self.charge(commands.len()) {
      return;
    }

    self.emit(visible, fill, stroke, stroke_first, commands);
  }

  /// Takes `commands` of the budget, false once it is spent.
  fn charge(&mut self, commands: usize) -> bool {
    self.exhausted = self.exhausted || !self.budget.spend_painted(commands);
    !self.exhausted
  }

  /// Keeps a shape of commands that have been charged already.
  fn emit(
    &mut self,
    visible: bool,
    fill: Option<Fill>,
    stroke: Option<Stroke>,
    stroke_first: bool,
    commands: Vec<PathCommand>,
  ) {
    if fill.is_none() && stroke.is_none() {
      return;
    }

    // A path with a point that is not finite draws nothing.
    let Some(outline) = PathCommand::normalize(&commands) else {
      return;
    };

    let mut shape = Shape {
      commands: outline.commands,
      bounds: self.bounds,
      visible,
      fill,
      stroke,
      stroke_first,
      anti_alias: true,
      abs_transform: self.abs_transform,
      rectangle: false,
    };

    shape.settle_paints(None);
    self.objects.push(LayoutObject::Shape(Box::new(shape)));
  }

  /// Paints the plain outlines collected so far as one shape in the paint of the span.
  fn flush(&mut self, span: &LaidOutSpan<'_>, outlines: &mut Vec<PathCommand>) {
    let element = span.element;

    self.emit(
      element.visible,
      element.text_fill(),
      element.stroke.clone(),
      element.stroke_first,
      mem::take(outlines),
    );
  }

  /// Paints `glyph`, collecting a plain outline into `outlines` so that consecutive ones share a
  /// shape.
  fn paint_glyph(
    &mut self,
    span: &LaidOutSpan<'_>,
    glyph: &PositionedGlyph,
    outlines: &mut Vec<PathCommand>,
  ) {
    let Some(font) = glyph.font.typeface.font_ref() else {
      return;
    };
    let Some(resolved) = self.cache.glyphs().resolve(
      glyph.font.face(span.element.foreground()),
      font.clone(),
      glyph.id,
    ) else {
      return;
    };
    let transform = glyph.transform;
    let outline = match resolved.as_ref() {
      ResolvedGlyph::Outline(outline) => outline,
      ResolvedGlyph::Bitmap(bitmap) => {
        self.flush(span, outlines);
        self.paint_bitmap(span, bitmap, transform);

        return;
      }
      ResolvedGlyph::Drawing(drawing) => {
        self.flush(span, outlines);
        self.paint_drawing(span, drawing, transform);

        return;
      }
    };
    let path = place(outline.paths(), transform);
    let element = span.element;
    let layers = element.color_layer_fills(outline, &font);
    // Synthetic bold strokes the glyph in its own fill, as the raster backend does.
    let bold = outline
      .embolden()
      .filter(|width| *width > 0.0)
      .zip(element.fill.as_ref())
      .map(|(width, fill)| Stroke {
        paint: fill.paint.clone(),
        opacity: fill.opacity,
        width,
        miter_limit: BOLD_MITER_LIMIT,
        cap: LineCap::Butt,
        join: LineJoin::Miter,
        dash: None,
        context: fill.context,
        user_space: None,
      });

    if layers.is_empty() && bold.is_none() {
      if self.charge(path.len()) {
        outlines.extend(path);
      }

      return;
    }

    self.flush(span, outlines);

    let (visible, stroke_first) = (element.visible, element.stroke_first);

    self.push(
      visible,
      None,
      element.stroke.clone().filter(|_| stroke_first),
      stroke_first,
      path.clone(),
    );

    for (fill, layer) in layers {
      self.push(visible, Some(fill), None, false, place(&layer, transform));
    }

    let fill = element.text_fill().filter(|_| bold.is_some());

    self.push(visible, fill, bold, stroke_first, path.clone());
    self.push(
      visible,
      None,
      element.stroke.clone().filter(|_| !stroke_first),
      stroke_first,
      path,
    );
  }

  /// Paints `bitmap` in the span's fill opacity.
  fn paint_bitmap(
    &mut self,
    span: &LaidOutSpan<'_>,
    bitmap: &ResolvedBitmapGlyph,
    transform: Affine,
  ) {
    // Each glyph keeps its own copy of the pixels, so they are charged as decoded image bytes.
    if !self.charge(1) || !self.budget.spend_image_bytes(bitmap.image.data().len()) {
      self.exhausted = true;
      return;
    }

    self.paint_picture(
      span,
      PictureContent::Bitmap(Some(Rc::new(SvgImageData::Bitmap(bitmap.image.clone())))),
      Size::new(bitmap.image.width() as f32, bitmap.image.height() as f32),
      transform * bitmap.image_transform(),
    );
  }

  /// Paints `drawing` in the span's fill opacity.
  fn paint_drawing(&mut self, span: &LaidOutSpan<'_>, drawing: &ColorGlyph, transform: Affine) {
    let Some(bounds) = drawing.bounds else {
      return;
    };

    if !self.charge(drawing.ops.len()) {
      self.exhausted = true;
      return;
    }

    // A picture's box starts at its origin.
    let ops = once(SvgOp::PushTransform(Affine::translation(
      -bounds.left,
      -bounds.top,
    )))
    .chain(drawing.ops.iter().cloned())
    .chain(once(SvgOp::Pop))
    .collect();

    self.paint_picture(
      span,
      PictureContent::Drawing(ops),
      Size::new(bounds.width(), bounds.height()),
      transform * Affine::translation(bounds.left, bounds.top),
    );
  }

  /// Paints a color glyph as a picture in the span's fill opacity, as Skia draws one.
  fn paint_picture(
    &mut self,
    span: &LaidOutSpan<'_>,
    content: PictureContent,
    size: Size<f32>,
    placement: Affine,
  ) {
    let Some(fill) = &span.element.fill else {
      return;
    };
    let mut group = Container::new(self.abs_transform * placement);

    group.transform = placement;
    group.opacity = fill.opacity;
    group.children.push(LayoutObject::Picture(Box::new(Picture {
      content,
      width: size.width,
      height: size.height,
      visible: span.element.visible,
      rendering: ImageScalingAlgorithm::Auto,
    })));
    group.finish();
    self.objects.push(LayoutObject::Container(Box::new(group)));
  }
}

impl TextElement {
  /// The fill of its glyphs, whose fill rule does not apply to text.
  /// <https://www.w3.org/TR/SVG2/text.html#TextRenderingOrder>
  fn text_fill(&self) -> Option<Fill> {
    self.fill.clone().map(|fill| Fill {
      evenodd: false,
      ..fill
    })
  }

  /// The color a COLR glyph's foreground takes: the fill's, or black where a gradient or a pattern
  /// fills the text.
  fn foreground(&self) -> Color {
    match self.fill.as_ref().map(|fill| &fill.paint) {
      Some(Paint::Color(color)) => *color,
      _ => Color::black(),
    }
  }

  /// The fills of a COLR v0 glyph's layers, as the raster backend paints them.
  fn color_layer_fills(
    &self,
    outline: &ResolvedOutlineGlyph,
    font: &FontRef<'_>,
  ) -> Vec<(Fill, Vec<PathCommand>)> {
    let (Some(layers), Some(fill)) = (outline.color_layers(), self.text_fill()) else {
      return Vec::new();
    };
    let palettes = font.color_palettes();
    let palette = palettes.get(0);
    let opacity = (fill.opacity * 255.0).round() as u8;
    let Color([red, green, blue, _]) = self.foreground();
    let foreground = Color([red, green, blue, opacity]);

    layers
      .iter()
      .filter_map(|layer| {
        let layer_fill = if layer.is_foreground() {
          Fill {
            opacity: (fill.opacity * layer.alpha).clamp(0.0, 1.0),
            ..fill.clone()
          }
        } else {
          let Color([red, green, blue, alpha]) = layer.color(palette.as_ref(), foreground)?;

          Fill {
            paint: Paint::Color(Color([red, green, blue, 255])),
            opacity: f32::from(alpha) / 255.0,
            evenodd: false,
            context: None,
          }
        };

        Some((layer_fill, layer.paths.clone()))
      })
      .collect()
  }
}

/// `commands` under `transform`.
fn place(commands: &[PathCommand], transform: Affine) -> Vec<PathCommand> {
  commands
    .iter()
    .map(|command| command.transformed(transform))
    .collect()
}
