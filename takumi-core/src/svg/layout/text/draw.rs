//! Paint directly from CSS shape views. Only ordinary adjacent outlines can share a path.
use std::{ptr, rc::Rc};

use skrifa::{MetadataProvider, raw::types::F2Dot14};

use super::{Container, Fill, LINES, Span, Stroke, SvgLayout, owner, position::Run};
use crate::{
  fonts::simple_font_data::SimpleFontData,
  geometry::{PathCommand, Rect},
  layout::inline::decorations::{DecoratingBox, DecorationFont},
  resources::{cache::Cache, font::RunFace, glyph::ResolvedGlyph, image::SvgImageData},
  style::{
    Affine, Color, ImageScalingAlgorithm, LineCap, LineJoin, SizedTextDecorationThickness,
    TextDecorationLines, TextUnderlinePosition,
  },
  svg::layout::{
    budget::Budget,
    object::{LayoutObject, Paint, Picture, PictureContent, Shape},
  },
};

struct Ink<'a> {
  parent: &'a mut Container,
  span: &'a Span,
  budget: &'a mut Budget,
  bounds: Rect<f32>,
  outlines: Vec<PathCommand>,
}

impl SvgLayout<'_> {
  pub(super) fn draw_text(
    &mut self,
    runs: &[Run<'_>],
    spans: &[Span],
    bounds: Rect<f32>,
    parent: &mut Container,
  ) {
    let cache = self.styles.root_context().resources.cache();
    let mut fonts = Vec::new();
    for group in runs.chunk_by(|a, b| owner(a.node) == owner(b.node)) {
      let span = &spans[owner(group[0].node)];
      if span.opacity <= 0. {
        continue;
      }
      let first = parent.children.len();
      let mut ink = Ink {
        parent,
        span,
        budget: &mut self.budget,
        bounds,
        outlines: Vec::new(),
      };
      let complete = ink.paint(group, spans, cache, &mut fonts).is_some();
      if span.opacity < 1. && parent.children.len() > first {
        let mut layer = Container::new(parent.abs_transform);
        layer.opacity = span.opacity;
        layer.children = parent.children.split_off(first);
        layer.finish();
        parent
          .children
          .push(LayoutObject::Container(Box::new(layer)));
      }
      if !complete {
        break;
      }
    }
  }
}

impl Ink<'_> {
  fn paint<'a>(
    &mut self,
    runs: &'a [Run<'_>],
    spans: &[Span],
    cache: &Cache,
    fonts: &mut Vec<(&'a SimpleFontData, Vec<F2Dot14>)>,
  ) -> Option<()> {
    for (i, line) in LINES.into_iter().enumerate() {
      if line == TextDecorationLines::LINE_THROUGH {
        for run in runs {
          let (x, y) = run.origin;
          let mut result = Some(());
          run
            .shape
            .for_each_glyph(0., |_, id, offset, advance, font| {
              if let Some(data) = font
                && result.is_some()
              {
                let transform =
                  run.transform * Affine::translation(x + advance + offset.x, y + offset.y);
                let coords = match fonts.iter().find(|(f, _)| ptr::eq(*f, data)) {
                  Some((_, coords)) => coords,
                  None => &fonts.push_mut((data, data.normalized_coords())).1,
                };
                result = self.glyph(cache, data, coords, u32::from(id), transform);
              }
            });
          result?;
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
        let font = DecorationFont::new(m, run.node.context.sizing.font_size);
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
        let style = &spans[owner];
        self.layer(
          &outline.commands,
          style.fill.clone(),
          style.stroke.clone(),
          false,
        )?;
      }
    }
    Some(())
  }

  fn emit(
    &mut self,
    path: &[PathCommand],
    fill: Option<Fill>,
    stroke: Option<Stroke>,
    stroke_first: bool,
  ) {
    if fill.is_none() && stroke.is_none() {
      return;
    }
    let Some(outline) = PathCommand::normalize(path) else {
      return;
    };
    let mut shape = Shape {
      commands: outline.commands,
      bounds: self.bounds,
      visible: self.span.visible,
      fill,
      stroke,
      stroke_first,
      anti_alias: true,
      abs_transform: self.parent.abs_transform,
      rectangle: false,
    };
    shape.settle_paints(None);
    self
      .parent
      .children
      .push(LayoutObject::Shape(Box::new(shape)));
  }

  fn layer(
    &mut self,
    path: &[PathCommand],
    fill: Option<Fill>,
    stroke: Option<Stroke>,
    first: bool,
  ) -> Option<()> {
    self.budget.spend_painted(path.len()).then_some(())?;
    self.emit(path, fill, stroke, first);
    Some(())
  }

  fn flush(&mut self) {
    let path = std::mem::take(&mut self.outlines);
    self.emit(
      &path,
      self.span.glyph_fill(),
      self.span.stroke.clone(),
      self.span.stroke_first,
    );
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
      font_id: data.face.typeface.id,
      font_index: data.face.typeface.index,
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
    let ResolvedGlyph::Outline(outline) = glyph.as_ref() else {
      self.flush();
      if let ResolvedGlyph::Bitmap(bitmap) = glyph.as_ref()
        && let Some(fill) = &span.fill
      {
        let image = &bitmap.image;
        self.budget.spend_painted(1).then_some(())?;
        self
          .budget
          .spend_image_bytes(image.data().len())
          .then_some(())?;
        let placement = transform * bitmap.image_transform();
        let mut group = Container::new(self.parent.abs_transform * placement);
        group.transform = placement;
        group.opacity = fill.opacity;
        group.children.push(LayoutObject::Picture(Box::new(Picture {
          content: PictureContent::Bitmap(Some(Rc::new(SvgImageData::Bitmap(image.clone())))),
          width: image.width() as f32,
          height: image.height() as f32,
          visible: span.visible,
          rendering: ImageScalingAlgorithm::Auto,
        })));
        group.finish();
        self
          .parent
          .children
          .push(LayoutObject::Container(Box::new(group)));
      }
      return Some(());
    };
    let bold = outline
      .embolden()
      .filter(|w| *w > 0.)
      .zip(span.fill.as_ref())
      .map(|(width, fill)| Stroke {
        paint: fill.paint.clone(),
        opacity: fill.opacity,
        width,
        miter_limit: 4.,
        cap: LineCap::Butt,
        join: LineJoin::Miter,
        dash: None,
        context: fill.context,
        user_space: None,
      });
    let mut layers = Vec::new();
    if let Some(colors) = outline.color_layers()
      && let Some(fill) = span.glyph_fill()
    {
      let palettes = font.color_palettes();
      let palette = palettes.get(0);
      let alpha = (fill.opacity * 255.).round() as u8;
      let foreground = match fill.paint {
        Paint::Color(Color([r, g, b, _])) => Color([r, g, b, alpha]),
        _ => Color([0, 0, 0, alpha]),
      };
      for layer in colors {
        let ink = if layer.is_foreground() {
          Fill {
            opacity: (fill.opacity * layer.alpha).clamp(0., 1.),
            ..fill.clone()
          }
        } else if let Some(Color([r, g, b, a])) = layer.color(palette.as_ref(), foreground) {
          Fill {
            paint: Paint::Color(Color([r, g, b, 255])),
            opacity: f32::from(a) / 255.,
            evenodd: false,
            context: None,
          }
        } else {
          continue;
        };
        layers.push((ink, &layer.paths));
      }
    }
    if layers.is_empty() && bold.is_none() {
      self
        .budget
        .spend_painted(outline.paths().len())
        .then_some(())?;
      self.outlines.extend(place(outline.paths(), transform));
      return Some(());
    }
    self.flush();
    let path = place(outline.paths(), transform).collect::<Vec<_>>();
    let first = span.stroke_first;
    let stroke = |before| span.stroke.as_ref().filter(|_| before == first).cloned();
    self.layer(&path, None, stroke(true), first)?;
    for (fill, commands) in layers {
      let color = place(commands, transform).collect::<Vec<_>>();
      self.layer(&color, Some(fill), None, false)?;
    }
    self.layer(
      &path,
      bold.as_ref().and_then(|_| span.glyph_fill()),
      bold,
      first,
    )?;
    self.layer(&path, None, stroke(false), first)
  }
}

impl Span {
  fn glyph_fill(&self) -> Option<Fill> {
    self.fill.as_ref().map(|f| Fill {
      evenodd: false,
      ..f.clone()
    })
  }
}

fn place(commands: &[PathCommand], transform: Affine) -> impl Iterator<Item = PathCommand> + '_ {
  commands.iter().map(move |cmd| cmd.transformed(transform))
}
