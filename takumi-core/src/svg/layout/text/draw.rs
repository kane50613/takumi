//! Paint directly from CSS shape views. Only ordinary adjacent outlines can share a path.
use std::ptr;

use skrifa::{MetadataProvider, raw::types::F2Dot14};

use super::{Bounds, LINES, Scope, Span, SvgLayout, owner, position::Run};
use crate::{
  fonts::simple_font_data::SimpleFontData,
  geometry::{PathCommand, Rect},
  layout::inline::decorations::{DecoratingBox, DecorationFont},
  resources::{
    cache::Cache,
    font::RunFace,
    glyph::ResolvedGlyph,
    image::{SvgFill, SvgImageData, SvgOp, SvgOpPaint, SvgStrokeStyle},
    image_buffer::{ImageBuffer, rgba_len},
  },
  style::{
    Affine, Color, ImageScalingAlgorithm, LineCap, LineJoin, SizedTextDecorationThickness,
    TextDecorationLines, TextUnderlinePosition,
  },
  svg::layout::joined,
};

/// The fill and stroke of a span on the text's bounds.
type Paints = (Option<SvgFill>, Option<SvgStrokeStyle>);

struct Ink<'a, 'l> {
  layout: &'a mut SvgLayout<'l>,
  scope: &'a Scope<'a>,
  span: &'a Span,
  paints: &'a Paints,
  /// The bounds of the text, which every part of it paints in.
  text: Rect<f32>,
  drawn: Bounds,
  outlines: Vec<PathCommand>,
}

impl SvgLayout<'_> {
  pub(super) fn draw_text(
    &mut self,
    runs: &[Run<'_>],
    spans: &[Span],
    text: Rect<f32>,
    scope: &Scope,
  ) -> Bounds {
    let cache = self.styles.root_context().resources.cache().clone();
    let mut fonts = Vec::new();
    let mut drawn = None;
    let paints: Vec<Paints> = spans
      .iter()
      .map(|span| {
        let fill = span.fill.as_ref();
        let stroke = span.stroke.as_ref();

        (
          fill.and_then(|fill| self.place_fill(fill, text, scope.to_canvas)),
          stroke.and_then(|stroke| self.place_stroke(stroke, text, scope.to_canvas)),
        )
      })
      .collect();

    for group in runs.chunk_by(|a, b| owner(&a.node) == owner(&b.node)) {
      let id = owner(&group[0].node);
      let span = &spans[id];

      if span.opacity <= 0. {
        continue;
      }

      if span.opacity < 1. {
        self.push(SvgOp::PushOpacity {
          opacity: span.opacity,
          bounds: None,
        });
      }

      let mut ink = Ink {
        layout: self,
        scope,
        span,
        paints: &paints[id],
        text,
        drawn: None,
        outlines: Vec::new(),
      };
      let complete = ink.paint(group, &paints, &cache, &mut fonts).is_some();

      drawn = joined(drawn, ink.drawn);

      if span.opacity < 1. {
        self.pop(1);
      }

      if !complete {
        break;
      }
    }

    drawn
  }
}

impl Ink<'_, '_> {
  fn paint<'a>(
    &mut self,
    runs: &'a [Run<'_>],
    paints: &[Paints],
    cache: &Cache,
    fonts: &mut Vec<(&'a SimpleFontData, Vec<F2Dot14>)>,
  ) -> Option<()> {
    for (i, line) in LINES.into_iter().enumerate() {
      if line == TextDecorationLines::LINE_THROUGH {
        for run in runs {
          let (x, y) = run.origin;
          for span in run.shape.font_spans() {
            let Some(data) = run.shape.span_font(&span) else {
              continue;
            };
            let coords = match fonts.iter().find(|(f, _)| ptr::eq(*f, data)) {
              Some((_, coords)) => coords,
              None => &fonts.push_mut((data, data.normalized_coords())).1,
            };
            for glyph in run.shape.span_glyphs(&span) {
              let transform = run.transform
                * Affine::translation(x + glyph.advance + glyph.offset.x, y + glyph.offset.y);
              self.glyph(cache, data, coords, u32::from(glyph.glyph), transform)?;
            }
          }
        }
        self.flush();
      }
      let Some(owner) = self.span.lines[i] else {
        continue;
      };
      let mut path = Vec::new();
      for run in runs {
        let Some(m) = run.metrics else {
          continue;
        };
        let font = DecorationFont::new(m, run.node.context.font_size());
        let h = font.thickness(SizedTextDecorationThickness::Auto);
        let (x, y) = run.origin;
        let y = y
          + DecoratingBox::new(font, 0.).line_top(
            line,
            (TextUnderlinePosition::Auto, None),
            -m.ascent,
            h,
          );
        if Rect::positive_from_xywh(x, y, run.width, h).is_some() {
          path.extend(place(
            &PathCommand::rectangle(x, y, run.width, h),
            run.transform,
          ));
        }
      }
      if let Some(outline) = PathCommand::normalize(&path) {
        let (fill, stroke) = paints[owner].clone();

        self.layer(&outline.commands, fill, stroke, false)?;
      }
    }
    Some(())
  }

  fn emit(
    &mut self,
    path: &[PathCommand],
    fill: Option<SvgFill>,
    stroke: Option<SvgStrokeStyle>,
    stroke_first: bool,
  ) {
    if fill.is_none() && stroke.is_none() {
      return;
    }
    let Some(outline) = PathCommand::normalize(path) else {
      return;
    };
    self.drawn = joined(self.drawn, Some(self.text));
    self.layout.reach(self.text, self.scope);
    if !self.span.visible {
      return;
    }
    let (first, second) = if stroke_first && fill.is_some() && stroke.is_some() {
      ((None, stroke), Some((fill, None)))
    } else {
      ((fill, stroke), None)
    };
    let draw = |path, (fill, stroke)| SvgOp::Draw {
      path,
      fill,
      stroke,
      anti_alias: true,
      rect: false,
    };

    if let Some(second) = second {
      self.layout.push(draw(outline.commands.clone(), first));
      self.layout.push(draw(outline.commands, second));
    } else {
      self.layout.push(draw(outline.commands, first));
    }
  }

  fn layer(
    &mut self,
    path: &[PathCommand],
    fill: Option<SvgFill>,
    stroke: Option<SvgStrokeStyle>,
    first: bool,
  ) -> Option<()> {
    self.layout.budget.spend_painted(path.len()).then_some(())?;
    self.emit(path, fill, stroke, first);
    Some(())
  }

  fn flush(&mut self) {
    let path = std::mem::take(&mut self.outlines);
    let stroke = self.paints.1.clone();
    self.emit(&path, self.glyph_fill(), stroke, self.span.stroke_first);
  }

  fn glyph_fill(&self) -> Option<SvgFill> {
    self.paints.0.as_ref().map(|fill| SvgFill {
      evenodd: false,
      ..fill.clone()
    })
  }

  fn glyph(
    &mut self,
    cache: &Cache,
    data: &SimpleFontData,
    coords: &[F2Dot14],
    id: u32,
    transform: Affine,
  ) -> Option<()> {
    let face = RunFace {
      font_id: data.typeface.id,
      font_index: data.typeface.index,
      font_size: data.size,
      normalized_coords: coords,
      synthesis: data.synthesis(),
    };
    let Some(font) = data.font_ref() else {
      return Some(());
    };
    let Some(glyph) = cache.glyphs().resolve(face, font.clone(), id) else {
      return Some(());
    };
    let span = self.span;
    let (fill, stroke_style) = self.paints;
    let ResolvedGlyph::Outline(outline) = glyph.as_ref() else {
      self.flush();
      if let ResolvedGlyph::Bitmap(bitmap) = glyph.as_ref()
        && let Some(fill) = fill
      {
        self.layout.budget.spend_painted(1).then_some(())?;
        self
          .layout
          .budget
          .spend_image_bytes(rgba_len(bitmap.size.width, bitmap.size.height)?)
          .then_some(())?;
        let Some(image) = bitmap.level(font.data().as_bytes(), 0, cache.glyphs(), |_| true) else {
          return Some(());
        };
        let (width, height) = (image.width() as f32, image.height() as f32);
        let layer = self.layout.layer(
          transform * bitmap.image_transform(),
          None,
          self.scope,
          |layout, _| {
            if span.visible {
              let fades = fill.opacity < 1.;
              if fades {
                layout.push(SvgOp::PushOpacity {
                  opacity: fill.opacity,
                  bounds: None,
                });
              }
              layout.push(SvgOp::Image {
                data: SvgImageData::Bitmap(ImageBuffer::clone(&image)),
                width,
                height,
                rendering: ImageScalingAlgorithm::Auto,
              });
              layout.pop(usize::from(fades));
            }
            Rect::from_xywh(0., 0., width, height)
          },
        );
        self.drawn = joined(self.drawn, layer);
      }
      return Some(());
    };
    let bold = outline
      .embolden()
      .filter(|w| *w > 0.)
      .zip(fill.as_ref())
      .map(|(width, fill)| SvgStrokeStyle {
        paint: fill.paint.clone(),
        opacity: fill.opacity,
        width,
        miter_limit: 4.,
        cap: LineCap::Butt,
        join: LineJoin::Miter,
        dash: None,
      });
    let mut layers = Vec::new();
    if let Some(colors) = outline.color_layers()
      && let Some(fill) = self.glyph_fill()
    {
      let palettes = font.color_palettes();
      let palette = palettes.get(0);
      let alpha = (fill.opacity * 255.).round() as u8;
      let foreground = match fill.paint {
        SvgOpPaint::Color(Color([r, g, b, _])) => Color([r, g, b, alpha]),
        _ => Color([0, 0, 0, alpha]),
      };
      for layer in colors {
        let ink = if layer.is_foreground() {
          SvgFill {
            opacity: (fill.opacity * layer.alpha).clamp(0., 1.),
            ..fill.clone()
          }
        } else if let Some(Color([r, g, b, a])) = layer.color(palette.as_ref(), foreground) {
          SvgFill {
            paint: SvgOpPaint::Color(Color([r, g, b, 255])),
            opacity: f32::from(a) / 255.,
            evenodd: false,
          }
        } else {
          continue;
        };
        layers.push((ink, &layer.paths));
      }
    }
    if layers.is_empty() && bold.is_none() {
      self
        .layout
        .budget
        .spend_painted(outline.paths().len())
        .then_some(())?;
      self.outlines.extend(place(outline.paths(), transform));
      return Some(());
    }
    self.flush();
    let path = place(outline.paths(), transform).collect::<Vec<_>>();
    let first = span.stroke_first;
    let stroke = |before| stroke_style.as_ref().filter(|_| before == first).cloned();
    self.layer(&path, None, stroke(true), first)?;
    for (fill, commands) in layers {
      let color = place(commands, transform).collect::<Vec<_>>();
      self.layer(&color, Some(fill), None, false)?;
    }
    self.layer(
      &path,
      bold.as_ref().and_then(|_| self.glyph_fill()),
      bold,
      first,
    )?;
    self.layer(&path, None, stroke(false), first)
  }
}

fn place(commands: &[PathCommand], transform: Affine) -> impl Iterator<Item = PathCommand> + '_ {
  commands.iter().map(move |cmd| cmd.transformed(transform))
}
