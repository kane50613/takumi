//! The PDF surface as the device takumi-core's painters draw on.

use std::{collections::hash_map::Entry, mem::take, ptr};

use rustc_hash::FxHashMap;

use takumi_core::{
  geometry::{PathCommand, Point, Rect, Size},
  layout::{
    border::BorderProperties,
    inline::{ImageGlyph, TextFragment},
    tree::BoxRef,
  },
  painter::{
    BoxBorderPainter, BoxFrame, FillShape, GlyphDevice, GlyphFill, LayerBounds, LineItem,
    PaintDevice, ShadowShape, StripBackground, StrokeStyle, UNBOUNDED, page_area,
  },
  path::{Path, Stroke as PathStroke},
  shadow::SizedShadow,
  style::{Affine, Color, FillRule, MaskType},
};

use crate::{
  emitter::Emitter,
  glyph::{GlyphRun, background_stroke, push_oblique, readable, run_glyphs_into, synthetic_stroke},
  options::PT_PER_PX,
  paint::{draw_stream, fill_from_rgba, normalized, pdf_path, shape_path},
  shadow::Band,
  writer::{
    mask::{AlphaMask, Mask},
    num::NormalizedF32,
    paint::{Fill, PDF_MITER_LIMIT, Paint, Stroke},
    surface::Surface,
    tagging::ContentTag,
  },
};
#[cfg(feature = "images")]
use crate::{
  image::{draw_blurred_silhouettes, draw_silhouettes},
  writer::text::bitmap::check_pictures,
};

/// The PDF surface as a [`PaintDevice`], with a block's glyphs drawn as extractable text.
/// Approximate: a blurred `text-shadow` steps through [`Band`]s.
pub(crate) struct PdfDevice<'e, 'x, 'a, 'pdf> {
  emitter: &'e mut Emitter<'x>,
  surface: &'e mut Surface<'a, 'pdf>,
  /// Whether each fill opens an artifact region of its own.
  artifact: bool,
  /// Each open clip and layer, innermost last.
  stack: Vec<Saved>,
  /// Where the glyphs come from, unless they only draw a mask.
  content: Option<BoxRef<'e>>,
  /// The shadow every draw becomes while one is open.
  shadow: Option<SizedShadow>,
  /// One device paints one block at one origin. Its text items stay in place, and each
  /// fixes its own stroke width and synthetic bold. Only the blur can change the silhouette.
  silhouettes: FxHashMap<(usize, u32), AlphaMask>,
  /// While a `background-clip: text` mask draws, the fills each of its shapes and glyphs shows
  /// in place of its own paint.
  through: Option<&'e [GlyphBackground]>,
}

/// A clip or layer the device holds open.
#[derive(Clone, Copy, PartialEq)]
enum Saved {
  Clip,
  /// A clip with no area, which hides every draw until it is popped.
  EmptyClip,
  Layer,
}

/// A paint glyphs show under `background-clip: text`, and the rectangle it shows in.
pub(crate) struct GlyphBackground {
  pub(crate) fill: Fill,
  pub(crate) clip: Option<Path>,
}

impl<'x> Emitter<'x> {
  /// The PDF surface as a [`PaintDevice`] in this subtree's colors.
  pub(crate) fn device<'e, 'a, 'pdf>(
    &'e mut self,
    surface: &'e mut Surface<'a, 'pdf>,
  ) -> PdfDevice<'e, 'x, 'a, 'pdf> {
    PdfDevice {
      artifact: self.tagged,
      emitter: self,
      surface,
      stack: Vec::new(),
      content: None,
      shadow: None,
      silhouettes: FxHashMap::default(),
      through: None,
    }
  }

  /// The alpha mask `border` paints on a box of `size` at `origin`, which no filter changes.
  pub(crate) fn border_mask(
    &mut self,
    border: &BorderProperties,
    size: Size<f32>,
    origin: Point<f32>,
    surface: &mut Surface,
  ) -> Mask {
    let filter = self.color_filter.take();
    let stream = draw_stream(surface, |surface| {
      BoxBorderPainter::new(border, size).paint(
        origin,
        &mut PdfDevice {
          artifact: false,
          ..self.device(surface)
        },
      );
    });

    self.color_filter = filter;
    Mask::new(stream, MaskType::Alpha)
  }

  /// A run this page draws at `(x, y)`, with extractable text when `extract_text`, or `None`
  /// when it has no glyphs, no font, or this page does not show it in its block at `line_y`.
  fn glyph_run<'r>(
    &mut self,
    run: &TextFragment<'r>,
    extract_text: bool,
    frame: BoxFrame,
    line_y: f32,
  ) -> Option<GlyphRun<'r>> {
    let BoxFrame {
      layout,
      origin: Point { x, y },
    } = frame;

    // A zero-sized run shows nothing, and its glyph positions divide by the size.
    if run.glyphs().len() == 0 || run.font_size == 0.0 {
      return None;
    }
    let font = self.document.cached_font(run)?;
    let offset = layout.content_box_offset();
    let item = LineItem::of_run(run, layout)?.below(line_y);

    if !self.window.shows_line_item(item) {
      return None;
    }
    let text = if extract_text { run.text() } else { "" };
    #[cfg(feature = "images")]
    check_pictures(&font, run);
    let mut glyphs = take(&mut self.document.glyph_buf);
    run_glyphs_into(run, &font, text, &mut self.document.uncovered, &mut glyphs);

    Some(GlyphRun {
      font,
      text: readable(text),
      glyphs,
      font_size: run.font_size,
      origin: Point::new(x + offset.x, y + offset.y),
      owned: !self.window.disowns_line(item),
    })
  }
}

impl<'e> PdfDevice<'e, '_, '_, '_> {
  /// The device for the runs of `node`, whose glyphs carry extractable text. The caller tags them.
  pub(crate) fn with_content(self, node: BoxRef<'e>) -> Self {
    Self {
      artifact: false,
      content: Some(node),
      ..self
    }
  }
}

impl PdfDevice<'_, '_, '_, '_> {
  /// Clips later draws to `path`, or hides them when the clip has no area.
  fn open_clip(&mut self, path: Option<Path>, rule: FillRule) {
    let saved = match &path {
      Some(_) => Saved::Clip,
      None => Saved::EmptyClip,
    };

    self.open(saved);

    if let Some(path) = path {
      self.surface.push_clip_path(&path, &rule);
    }
  }

  /// Records `saved`, opening the artifact the whole outermost state shares, since marked content
  /// does not nest.
  fn open(&mut self, saved: Saved) {
    if self.artifact && self.stack.is_empty() {
      self.surface.start_tagged(ContentTag::Artifact);
    }

    self.stack.push(saved);
  }

  /// Pops the innermost clip or layer.
  fn close(&mut self) {
    let Some(saved) = self.stack.pop() else {
      return;
    };

    if saved != Saved::EmptyClip {
      self.surface.pop();
    }
    if self.artifact && self.stack.is_empty() {
      self.surface.end_tagged();
    }
  }

  /// Draws the path `build` makes, folding a pure translation into it.
  fn draw(
    &mut self,
    transform: Affine,
    build: impl FnOnce(Point<f32>) -> Option<Path>,
    paint: impl FnOnce(&mut Surface, &Path),
  ) {
    let flat = transform.only_translation();
    let origin = if flat {
      Point {
        x: transform.x,
        y: transform.y,
      }
    } else {
      Point::ZERO
    };
    if self.stack.contains(&Saved::EmptyClip) {
      return;
    }
    let Some(path) = build(origin) else {
      return;
    };
    let artifact = self.artifact && self.stack.is_empty();

    if !flat {
      self.surface.push_transform(&transform);
    }
    if artifact {
      self.surface.start_tagged(ContentTag::Artifact);
    }
    paint(self.surface, &path);
    if !flat {
      self.surface.pop();
    }
    if artifact {
      self.surface.end_tagged();
    }
  }

  /// Strokes `shape` under `transform` as `stroke` says, in `paint` at `opacity`.
  fn stroke_path(
    &mut self,
    shape: &FillShape,
    stroke: &StrokeStyle,
    paint: Paint,
    opacity: NormalizedF32,
    transform: Affine,
  ) {
    let stroke = Stroke {
      paint,
      opacity,
      outline: PathStroke {
        miter_limit: PDF_MITER_LIMIT,
        ..PathStroke::from(stroke)
      },
    };

    self.draw(
      transform,
      |origin| pdf_path(&shape.to_commands(), origin),
      |surface, path| {
        surface.set_fill(None);
        surface.set_stroke(Some(stroke));
        surface.draw_path(path);
        surface.set_stroke(None);
      },
    );
  }

  fn fill_plain(&mut self, shape: &FillShape, color: Color, transform: Affine) {
    let fill = Fill {
      rule: shape.rule(),
      ..fill_from_rgba(self.emitter.filtered(color), 1.0)
    };

    self.draw(
      transform,
      |origin| shape_path(shape, origin),
      |surface, path| {
        surface.set_fill(Some(fill));
        surface.draw_path(path);
      },
    );
  }

  fn stroke_plain(&mut self, shape: &FillShape, stroke: &StrokeStyle, transform: Affine) {
    if stroke.color.0[3] == 0 || stroke.width <= 0.0 {
      return;
    }
    let fill = fill_from_rgba(self.emitter.filtered(stroke.color), 1.0);

    self.stroke_path(shape, stroke, fill.paint, fill.opacity, transform);
  }

  /// Fills `shape` under `transform` with each of `fills` in turn, within its clip.
  fn fill_shape_with(&mut self, shape: &FillShape, fills: &[GlyphBackground], transform: Affine) {
    for background in fills {
      self.within(background, |device| {
        let fill = Fill {
          rule: shape.rule(),
          ..background.fill.clone()
        };

        device.draw(
          transform,
          |origin| shape_path(shape, origin),
          |surface, path| {
            surface.set_fill(Some(fill));
            surface.draw_path(path);
          },
        );
      });
    }
  }

  /// Strokes `shape` under `transform` as `stroke` says, with each of `fills` in turn, within its
  /// clip.
  fn stroke_shape_with(
    &mut self,
    shape: &FillShape,
    stroke: &StrokeStyle,
    fills: &[GlyphBackground],
    transform: Affine,
  ) {
    if stroke.width <= 0.0 {
      return;
    }
    for background in fills {
      self.within(background, |device| {
        let fill = &background.fill;

        device.stroke_path(shape, stroke, fill.paint.clone(), fill.opacity, transform);
      });
    }
  }

  /// Runs `draw` within `background`'s clip.
  fn within(&mut self, background: &GlyphBackground, draw: impl FnOnce(&mut Self)) {
    if let Some(clip) = &background.clip {
      self.surface.push_clip_path(clip, &FillRule::NonZero);
    }
    draw(self);
    if background.clip.is_some() {
      self.surface.pop();
    }
  }

  fn clip_to(&mut self, shape: &FillShape, transform: Affine) {
    let path = if transform.only_translation() {
      shape_path(
        shape,
        Point {
          x: transform.x,
          y: transform.y,
        },
      )
    } else {
      pdf_path(&device_commands(shape, transform), Point::ZERO)
    };

    self.open_clip(path, shape.rule());
  }

  fn clip_out_to(&mut self, shape: &FillShape, transform: Affine) {
    let mut commands = Vec::with_capacity(BorderProperties::PATH_COMMANDS_AMOUNT * 2);

    BorderProperties::default().append_mask_commands(
      &mut commands,
      Size {
        width: UNBOUNDED * 2.0,
        height: UNBOUNDED * 2.0,
      },
      Point {
        x: -UNBOUNDED,
        y: -UNBOUNDED,
      },
    );
    commands.extend(device_commands(shape, transform));
    self.open_clip(pdf_path(&commands, Point::ZERO), FillRule::EvenOdd);
  }

  /// Paints `fill` through the alpha of `glyph`'s image stretched over `size` at `transform`.
  #[cfg(feature = "images")]
  fn through_image_glyph(
    &mut self,
    glyph: &ImageGlyph,
    size: Size<f32>,
    transform: Affine,
    fill: impl FnOnce(&mut Self),
  ) {
    // The mask takes the image's own alpha, and the fill it shows takes the filter.
    let filter = self.emitter.color_filter.take();
    let mask = draw_stream(self.surface, |content| {
      content.push_transform(&transform);
      self.emitter.draw_image_glyph(glyph, size, content);
      content.pop();
    });

    self.emitter.color_filter = filter;
    self.surface.push_mask(Mask::new(mask, MaskType::Alpha));
    fill(self);
    self.surface.pop();
  }

  /// Runs `draw` once, or once per shadow [`Band`] while a blurred shadow is open.
  fn in_shadow_bands(&mut self, color: Color, mut draw: impl FnMut(&mut Self, Color, f32)) {
    let Some(shadow) = self.shadow.filter(|shadow| shadow.blur_radius > 0.0) else {
      return draw(self, color, 0.0);
    };
    let alpha = color.0[3];
    let opaque = Color([color.0[0], color.0[1], color.0[2], u8::MAX]);

    if alpha < u8::MAX {
      self.begin_layer(f32::from(alpha) / f32::from(u8::MAX), None);
    }
    for band in Band::of(shadow.blur_radius) {
      self.begin_layer(band.alpha, None);
      draw(self, opaque, 2.0 * band.spread);
      self.end_layer();
    }
    if alpha < u8::MAX {
      self.end_layer();
    }
  }

  fn shadowed(&self, color: Color, transform: Affine) -> (Color, Affine) {
    match self.shadow {
      Some(shadow) => (shadow.color, self.shadow_moved(transform)),
      None => (color, transform),
    }
  }

  /// `transform` moved by the open shadow's offset. A clip opened inside a shadow clips what casts
  /// it, as Blink draws a text shadow's content into a `DropShadowPaintFilter` layer.
  fn shadow_moved(&self, transform: Affine) -> Affine {
    match self.shadow {
      Some(shadow) => Affine::translation(shadow.offset_x, shadow.offset_y) * transform,
      None => transform,
    }
  }

  /// A run's visible `-webkit-text-stroke`, in `color` when a shadow recolours it.
  fn text_stroke(&self, shaped: &TextFragment<'_>, color: Option<Color>) -> Option<Stroke> {
    let text_style = &shaped.style;

    if text_style.stroke_width <= 0.0 || text_style.text_stroke_color.0[3] == 0 {
      return None;
    }

    let stroke_fill = fill_from_rgba(
      self
        .emitter
        .filtered(color.unwrap_or(text_style.text_stroke_color)),
      1.0,
    );

    Some(Stroke::solid(
      stroke_fill.paint,
      stroke_fill.opacity,
      text_style.stroke_width,
    ))
  }

  /// Runs `draw`, which draws `run`, read as the alternative text of the run's content: an empty
  /// one makes the run an artifact. Only a run that `speaks` carries it, so a shadow does not.
  fn read_run(&mut self, run: &TextFragment<'_>, speaks: bool, draw: impl FnOnce(&mut Self)) {
    let alternative = self.content.zip(
      run
        .text_node()
        .and_then(|node| node.get().alternative_text.as_ref()),
    );
    let Some((owner, alternative)) = alternative.filter(|_| self.emitter.tagged) else {
      return draw(self);
    };

    // An artifact may not sit in tagged content, so it takes the owner's region over. A group
    // is a stream of its own that cannot, and reads the run as nothing instead.
    if alternative.is_empty() && self.stack.is_empty() && self.surface.in_marked_content() {
      self.surface.end_tagged();
      self.surface.start_tagged(ContentTag::Artifact);
      draw(self);
      self.surface.end_tagged();
      self.emitter.start_tagged_node(owner, self.surface);
      return;
    }

    let text = speaks
      .then(|| self.emitter.read_alternative(alternative))
      .flatten();

    self.surface.start_actual_text(text.unwrap_or(""));
    draw(self);
    self.surface.end_actual_text();
  }

  /// Paints `fills` seen through `run`'s glyphs in the block at `frame`, then the glyphs themselves
  /// `with_paint`, or their shadow while one is open.
  fn paint_glyph_run(
    &mut self,
    run: &TextFragment<'_>,
    frame: BoxFrame,
    fills: &[GlyphBackground],
    with_paint: bool,
  ) {
    if let Some(shadow) = self.shadow
      && with_paint
      && shadow.blur_radius > 0.0
      && run.style.text_shadow.len() > 1
    {
      let fill = fill_from_rgba(self.emitter.filtered(shadow.color), 1.0);
      let spread = self.text_stroke(run, Some(shadow.color)).map_or_else(
        || run.synthetic_bold.unwrap_or_default(),
        |stroke| stroke.outline.width,
      );
      let key = (ptr::from_ref(&**run).addr(), shadow.blur_radius.to_bits());
      let mask = match self.silhouettes.entry(key) {
        Entry::Occupied(entry) => *entry.get(),
        Entry::Vacant(entry) => {
          let Some(mut glyphs) =
            self
              .emitter
              .glyph_run(run, self.content.is_some(), frame, frame.origin.y)
          else {
            return;
          };
          let stream = draw_stream(self.surface, |surface| {
            let oblique = push_oblique(run, glyphs.origin, surface);
            let colors = glyphs.silhouettes(run, surface);
            glyphs.draw_blurred(&colors, &shadow, [255; 4], spread, surface);
            if oblique {
              surface.pop();
            }
          });
          self.emitter.document.glyph_buf = glyphs.glyphs;
          *entry.insert(self.surface.alpha_mask(stream))
        }
      };
      self
        .surface
        .push_transform(&Affine::translation(shadow.offset_x, shadow.offset_y));
      self.surface.fill_mask(mask, &fill);
      self.surface.pop();
      return;
    }
    let shifted = match self.shadow {
      Some(shadow) => frame.shifted(Point {
        x: shadow.offset_x,
        y: shadow.offset_y,
      }),
      None => frame,
    };
    let Some(mut glyphs) =
      self
        .emitter
        .glyph_run(run, self.content.is_some(), shifted, frame.origin.y)
    else {
      return;
    };
    let shadow_color = self.shadow.map(|shadow| shadow.color);
    let rgba = self
      .emitter
      .filtered(shadow_color.unwrap_or(run.style.color));
    let paint = fill_from_rgba(rgba, 1.0);
    let text_stroke = self.text_stroke(run, shadow_color);
    let surface = &mut *self.surface;
    let oblique = push_oblique(run, glyphs.origin, surface);

    match self.shadow {
      Some(shadow) => {
        let colors = glyphs.silhouettes(run, surface);
        let stroke = text_stroke.or_else(|| synthetic_stroke(run, &paint));

        if with_paint && shadow.blur_radius > 0.0 {
          let spread = stroke.map_or(0.0, |stroke| stroke.outline.width);

          glyphs.draw_blurred(&colors, &shadow, rgba, spread, surface);
        } else if with_paint {
          surface.set_fill(Some(paint));
          surface.set_stroke(stroke);
          glyphs.draw(true, surface);
          colors.draw_outlines(surface);
          #[cfg(feature = "images")]
          draw_silhouettes(&colors.bitmaps, colors.font, rgba, surface);
        }
      }
      None => {
        // Outlined, so the text layer holds the text once.
        for background in fills {
          if let Some(clip) = &background.clip {
            surface.push_clip_path(clip, &FillRule::NonZero);
          }
          surface.set_fill(Some(background.fill.clone()));
          surface.set_stroke(background_stroke(run, &background.fill));
          glyphs.draw(true, surface);
          if background.clip.is_some() {
            surface.pop();
          }
        }
        if with_paint {
          glyphs.draw_painted(run, paint, text_stroke, surface);
        }
      }
    }

    if oblique {
      surface.pop();
    }
    surface.set_stroke(None);
    self.emitter.document.glyph_buf = glyphs.glyphs;
  }
}

impl PaintDevice for PdfDevice<'_, '_, '_, '_> {
  fn with_border_mask(
    &mut self,
    border: &BorderProperties,
    size: Size<f32>,
    origin: Point<f32>,
    content: impl FnOnce(&mut Self),
  ) {
    let mask = self.emitter.border_mask(border, size, origin, self.surface);

    self.open(Saved::Layer);
    self.surface.push_mask(mask);
    content(self);
    self.close();
  }

  fn transform(&self) -> Affine {
    Affine::scale(PT_PER_PX.recip(), PT_PER_PX.recip()) * self.surface.page_transform()
  }

  fn visible_area(&self, transform: Affine) -> Option<Rect<f32>> {
    page_area(
      self.surface.page_size().map(|side| side / PT_PER_PX),
      self.transform() * self.shadow_moved(transform),
    )
  }

  fn fill_shape(&mut self, shape: &FillShape, color: Color, transform: Affine) {
    if let Some(fills) = self.through {
      return self.fill_shape_with(shape, fills, transform);
    }

    let (color, transform) = self.shadowed(color, transform);

    self.in_shadow_bands(color, |device, color, spread| {
      device.fill_plain(shape, color, transform);

      if spread > 0.0 {
        device.stroke_plain(
          shape,
          &StrokeStyle {
            color,
            width: spread,
            dash: None,
            round_cap: false,
          },
          transform,
        );
      }
    });
  }

  fn stroke_shape(&mut self, shape: &FillShape, stroke: &StrokeStyle, transform: Affine) {
    if let Some(fills) = self.through {
      return self.stroke_shape_with(shape, stroke, fills, transform);
    }

    let (color, transform) = self.shadowed(stroke.color, transform);

    self.in_shadow_bands(color, |device, color, spread| {
      device.stroke_plain(
        shape,
        &StrokeStyle {
          color,
          width: stroke.width + spread,
          ..*stroke
        },
        transform,
      );
    });
  }

  fn push_clip(&mut self, shape: &FillShape, transform: Affine) {
    self.clip_to(shape, self.shadow_moved(transform));
  }

  fn push_clip_out(&mut self, shape: &FillShape, transform: Affine) {
    self.clip_out_to(shape, self.shadow_moved(transform));
  }

  // PDF leaves antialiasing to the viewer, as Skia's PDF backend does.
  fn push_aliased_clip(&mut self, shape: &FillShape, transform: Affine) {
    self.push_clip(shape, transform);
  }

  fn push_aliased_clip_out(&mut self, shape: &FillShape, transform: Affine) {
    self.push_clip_out(shape, transform);
  }

  fn pop_clip(&mut self) {
    self.close();
  }

  fn begin_layer(&mut self, opacity: f32, _bounds: Option<LayerBounds>) {
    self.open(Saved::Layer);
    self.surface.push_opacity(normalized(opacity));
  }

  fn end_layer(&mut self) {
    self.close();
  }

  fn fill_shadow(&mut self, shape: &ShadowShape, shadow: &SizedShadow, transform: Affine) {
    let color = self.emitter.filtered(shadow.color);
    let transform = Affine::translation(shadow.offset_x, shadow.offset_y) * transform;
    let bands = Band::of(shadow.blur_radius);
    // The bands' alphas add up to the blur's coverage for an opaque colour, so a translucent one
    // applies its alpha once, over all of them.
    let grouped = bands.len() > 1 && color[3] < u8::MAX;
    let band_color = if grouped {
      [color[0], color[1], color[2], u8::MAX]
    } else {
      color
    };

    if grouped {
      self.begin_layer(f32::from(color[3]) / f32::from(u8::MAX), None);
    }

    for band in bands {
      let band_shape = shape.spread(band.spread).fill_shape();
      let fill = Fill {
        rule: band_shape.rule(),
        ..fill_from_rgba(band_color, band.alpha)
      };

      self.draw(
        transform,
        |origin| shape_path(&band_shape, origin),
        |surface, path| {
          surface.set_fill(Some(fill));
          surface.draw_path(path);
        },
      );
    }

    if grouped {
      self.end_layer();
    }
  }
}

impl GlyphDevice for PdfDevice<'_, '_, '_, '_> {
  fn fill_background_layers(
    &mut self,
    background: &StripBackground<'_>,
    clip: &FillShape,
    transform: Affine,
  ) {
    self.push_clip(clip, transform);
    self.emitter.paint_background_layers(
      background.node,
      &background.background,
      background.strip,
      self.surface,
    );
    self.pop_clip();
  }

  fn begin_shadow(&mut self, shadow: &SizedShadow) {
    self.shadow = Some(*shadow);
  }

  fn end_shadow(&mut self) {
    self.shadow = None;
  }

  /// A shadow and a `background-clip: text` mask take the image's alpha, as Blink's
  /// `DropShadowPaintFilter` and text clip take a bitmap glyph's.
  #[cfg(feature = "images")]
  fn draw_image_glyph(
    &mut self,
    glyph: &ImageGlyph,
    size: Size<f32>,
    fill: GlyphFill,
    transform: Affine,
  ) {
    let transform = self.shadow_moved(transform);
    let rect = FillShape::Rect(size);

    match (self.shadow, self.through, fill) {
      (Some(shadow), ..) if shadow.blur_radius > 0.0 => {
        let Some(bitmap) = glyph
          .bitmap(size, size.width.ceil() as u32, size.height.ceil() as u32)
          .ok()
          .flatten()
        else {
          return;
        };
        let surface = &mut *self.surface;

        surface.push_transform(&transform);
        draw_blurred_silhouettes(
          &[(&bitmap, Point::ZERO)],
          &[],
          shadow.blur_radius,
          self.emitter.filtered(shadow.color),
          surface,
        );
        surface.pop();
      }
      (Some(shadow), ..) => self.through_image_glyph(glyph, size, transform, |device| {
        device.fill_plain(&rect, shadow.color, transform);
      }),
      (None, Some(fills), GlyphFill::Mask) => {
        self.through_image_glyph(glyph, size, transform, |device| {
          device.fill_shape_with(&rect, fills, transform);
        });
      }
      (None, ..) => {
        let surface = &mut *self.surface;

        surface.push_transform(&transform);
        self.emitter.draw_image_glyph(glyph, size, surface);
        surface.pop();
      }
    }
  }

  /// Approximate: without the `images` feature an image glyph draws nothing.
  #[cfg(not(feature = "images"))]
  fn draw_image_glyph(&mut self, _: &ImageGlyph, _: Size<f32>, _: GlyphFill, _: Affine) {}

  /// Writes the text only when the run holds the text layer's copy.
  fn write_hidden_text(&mut self, run: &TextFragment<'_>, frame: BoxFrame) {
    let Some(glyphs) = self
      .emitter
      .glyph_run(run, self.content.is_some(), frame, frame.origin.y)
    else {
      return;
    };

    if glyphs.owned {
      self.read_run(run, true, |device| {
        device.surface.draw_invisible_glyphs(
          glyphs.origin,
          &glyphs.glyphs,
          &glyphs.font,
          &glyphs.text,
          run.font_size,
        );
      });
    }
    self.emitter.document.glyph_buf = glyphs.glyphs;
  }

  fn draw_glyph_run(&mut self, run: &TextFragment<'_>, fill: GlyphFill, frame: BoxFrame) {
    let fills = self.through.filter(|_| fill == GlyphFill::Mask);
    let with_paint = fills.is_none();

    self.read_run(run, with_paint && self.shadow.is_none(), |device| {
      device.paint_glyph_run(run, frame, fills.unwrap_or_default(), with_paint);
    });
  }

  /// Approximate: each shape of the mask paints the fills itself, since viewers disagree on
  /// patterns in a soft mask.
  fn fill_text_clip(
    &mut self,
    background: &StripBackground<'_>,
    clip: &FillShape,
    transform: Affine,
    mask: &mut dyn FnMut(&mut dyn GlyphDevice),
  ) {
    let fills = self.emitter.background_fills(
      background.node,
      &background.background,
      background.strip,
      self.surface,
    );
    let mut masked = PdfDevice {
      emitter: &mut *self.emitter,
      surface: &mut *self.surface,
      artifact: self.artifact,
      stack: take(&mut self.stack),
      content: self.content,
      shadow: self.shadow,
      silhouettes: FxHashMap::default(),
      through: Some(&fills),
    };

    masked.clip_to(clip, transform);
    mask(&mut masked);
    masked.close();
    self.stack = masked.stack;
  }
}

/// `shape`'s path with every point mapped through `transform`.
fn device_commands(shape: &FillShape, transform: Affine) -> Vec<PathCommand> {
  shape
    .to_commands()
    .into_iter()
    .map(|command| {
      command.map_points(|point| {
        let (x, y) = transform.transform_point(point.x, point.y);

        Point { x, y }
      })
    })
    .collect()
}
