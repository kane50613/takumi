//! A COLR glyph recorded from skrifa's painter callbacks as the drawing ops an SVG image flattens
//! to, so every backend that draws those draws color glyphs.

use std::{iter::once, mem::take, rc::Rc};

use skrifa::{
  FontRef, GlyphId, MetadataProvider,
  color::{
    Brush, ColorGlyph as FontColorGlyph, ColorPainter, ColorPalette, ColorPalettes,
    ColorStop as FontColorStop, CompositeMode, Extend, Transform,
  },
  instance::{LocationRef, Size},
  outline::DrawSettings,
  raw::types::BoundingBox,
};

use crate::{
  geometry::{PathCommand, Point, Rect},
  paint::SpreadMethod,
  path::{Path, PathBuilder},
  resources::glyph::draw_outline,
  style::{Affine, BlendMode, Color},
  svg_vector::{SvgFill, SvgGradient, SvgGradientStop, SvgOp, SvgOpPaint},
};

/// The most one glyph records in units of [`SvgOp::weight`], since each fill copies the clips around
/// it and a mode that draws a layer twice doubles what is under it.
const MAX_WEIGHT: usize = 1 << 17;

/// A COLR glyph's drawing, and the box its clips bound.
#[derive(Clone, Debug)]
pub struct ColorGlyph {
  /// What the glyph draws, in paint order.
  pub ops: Vec<SvgOp>,
  /// The union of the glyph's clips, or `None` when it has no clip and so draws nothing.
  pub bounds: Option<Rect<f32>>,
}

impl ColorGlyph {
  /// The drawing of `glyph` under `base`, which maps the y-up font units, with `foreground` as the
  /// opaque text color. `None` when the glyph is malformed or unbounded, as a fill with no clip is.
  pub fn record(
    font: &FontRef<'_>,
    location: LocationRef<'_>,
    glyph: &FontColorGlyph<'_>,
    foreground: Color,
    base: Affine,
  ) -> Option<Self> {
    let palettes = font.color_palettes();
    let mut recorder = Recorder::new(font, location, &palettes, foreground, base);

    glyph.paint(location, &mut recorder).ok()?;
    recorder.finish()
  }
}

/// What a layer has drawn so far.
#[derive(Clone, Default)]
struct Drawn {
  ops: Vec<SvgOp>,
  /// The [`SvgOp::total_weight`] of the ops.
  weight: usize,
  /// Whether one of the ops blends with what lies below the layer.
  blends: bool,
}

impl Drawn {
  fn push(&mut self, op: SvgOp) {
    self.weight += op.weight();
    self.ops.push(op);
  }

  /// `op` around these ops, which keeps their blend modes inside.
  fn within(self, op: SvgOp) -> Self {
    Self {
      weight: self.weight + 2,
      ops: once(op).chain(self.ops).chain(once(SvgOp::Pop)).collect(),
      blends: false,
    }
  }

  /// These ops, isolated where they would otherwise blend with what lies below.
  fn isolated(self) -> Self {
    if self.blends {
      self.within(SvgOp::PushIsolation { bounds: None })
    } else {
      self
    }
  }

  /// These ops with `above` drawn over them.
  fn under(mut self, above: Self) -> Self {
    let above = above.isolated();

    self.ops.extend(above.ops);
    self.weight += above.weight;
    self
  }

  /// These ops with `above` blended onto them.
  fn blended(mut self, above: Self, blend: BlendMode) -> Self {
    let above = above
      .within(SvgOp::PushIsolation { bounds: None })
      .within(SvgOp::PushBlend {
        blend,
        bounds: None,
      });

    self.ops.extend(above.ops);
    self.weight += above.weight;
    self.blends = true;
    self
  }

  /// These ops where `mask` draws.
  fn inside(self, mask: Self) -> Self {
    let weight = self.weight + mask.weight;
    let masked = self.isolated().within(SvgOp::PushMask {
      ops: mask.ops,
      luminance: false,
    });

    Self {
      weight: weight + 2,
      ..masked
    }
  }

  /// These ops where `mask` does not draw, through the luminance of `mask` in black over white.
  fn outside(self, mask: Self) -> Self {
    let weight = self.weight + mask.weight;
    let ops = once(everywhere(solid(Color::white(), 1.0)))
      .chain(mask.isolated().ops.into_iter().map(blackened))
      .collect();
    let masked = self.isolated().within(SvgOp::PushMask {
      ops,
      luminance: true,
    });

    Self {
      weight: weight + 3,
      ..masked
    }
  }

  /// `source` drawn over these ops with a COLR `mode`.
  /// <https://learn.microsoft.com/en-us/typography/opentype/spec/colr#format-32-paintcomposite>
  fn composite(self, source: Self, mode: CompositeMode) -> Self {
    match mode {
      CompositeMode::Clear => Self::default(),
      CompositeMode::Src => source,
      CompositeMode::Dest => self,
      CompositeMode::DestOver => source.under(self),
      CompositeMode::SrcIn => source.inside(self),
      CompositeMode::DestIn => self.inside(source),
      CompositeMode::SrcOut => source.outside(self),
      CompositeMode::DestOut => self.outside(source),
      // Approximate: exact where the layer below is opaque or empty, which leaves its antialiased
      // edges a little more solid.
      CompositeMode::SrcAtop => self.clone().under(source.inside(self)),
      CompositeMode::DestAtop => source.clone().under(self.inside(source)),
      CompositeMode::Xor => self
        .clone()
        .outside(source.clone())
        .under(source.outside(self)),
      _ => match blend_mode(mode) {
        Some(blend) => self.blended(source, blend),
        None => self.under(source),
      },
    }
  }
}

fn blend_mode(mode: CompositeMode) -> Option<BlendMode> {
  Some(match mode {
    CompositeMode::Plus => BlendMode::PlusLighter,
    CompositeMode::Screen => BlendMode::Screen,
    CompositeMode::Overlay => BlendMode::Overlay,
    CompositeMode::Darken => BlendMode::Darken,
    CompositeMode::Lighten => BlendMode::Lighten,
    CompositeMode::ColorDodge => BlendMode::ColorDodge,
    CompositeMode::ColorBurn => BlendMode::ColorBurn,
    CompositeMode::HardLight => BlendMode::HardLight,
    CompositeMode::SoftLight => BlendMode::SoftLight,
    CompositeMode::Difference => BlendMode::Difference,
    CompositeMode::Exclusion => BlendMode::Exclusion,
    CompositeMode::Multiply => BlendMode::Multiply,
    CompositeMode::HslHue => BlendMode::Hue,
    CompositeMode::HslSaturation => BlendMode::Saturation,
    CompositeMode::HslColor => BlendMode::Color,
    CompositeMode::HslLuminosity => BlendMode::Luminosity,
    _ => return None,
  })
}

fn solid(color: Color, opacity: f32) -> SvgFill {
  SvgFill {
    paint: SvgOpPaint::Color(color),
    opacity,
    evenodd: false,
  }
}

fn draw(path: Vec<PathCommand>, fill: SvgFill) -> SvgOp {
  SvgOp::Draw {
    path,
    fill: Some(fill),
    stroke: None,
    anti_alias: true,
    rect: false,
  }
}

/// `fill` over the whole glyph, whose empty path [`cover`] replaces once the bounds are known.
fn everywhere(fill: SvgFill) -> SvgOp {
  draw(Vec::new(), fill)
}

/// Gives each op [`everywhere`] made the glyph's `bounds`.
fn cover(ops: &mut [SvgOp], bounds: &[PathCommand]) {
  for op in ops {
    match op {
      SvgOp::Draw { path, .. } if path.is_empty() => path.extend_from_slice(bounds),
      SvgOp::PushMask { ops, .. } => cover(ops, bounds),
      _ => {}
    }
  }
}

/// `op` drawing in black at the same opacity.
fn blackened(mut op: SvgOp) -> SvgOp {
  if let SvgOp::Draw {
    fill: Some(SvgFill { paint, .. }),
    ..
  } = &mut op
  {
    match paint {
      SvgOpPaint::Color(color) => *color = Color::black(),
      SvgOpPaint::Linear { gradient, .. }
      | SvgOpPaint::Radial { gradient, .. }
      | SvgOpPaint::Sweep { gradient, .. } => {
        for stop in &mut gradient.stops {
          stop.color = Color::black();
        }
      }
      SvgOpPaint::Pattern { .. } => {}
    }
  }

  op
}

/// A layer being drawn, and the mode it joins the one below with.
struct Layer {
  mode: CompositeMode,
  drawn: Drawn,
  /// Whether every fill in it is bounded.
  bounded: bool,
}

impl Layer {
  fn new(mode: CompositeMode) -> Self {
    Self {
      mode,
      drawn: Drawn::default(),
      bounded: true,
    }
  }
}

/// Builds a [`ColorGlyph`] from skrifa's painter callbacks.
struct Recorder<'a> {
  font: &'a FontRef<'a>,
  location: LocationRef<'a>,
  /// The font's first palette.
  palette: Option<ColorPalette<'a>>,
  foreground: Color,
  clips: Vec<Vec<Rc<Path>>>,
  layers: Vec<Layer>,
  bounds: Option<Rect<f32>>,
  transforms: Vec<Affine>,
  /// What is left of [`MAX_WEIGHT`].
  budget: usize,
  /// Whether the glyph is malformed or past its budget, which ends the recording.
  error: bool,
}

impl<'a> Recorder<'a> {
  fn new(
    font: &'a FontRef<'a>,
    location: LocationRef<'a>,
    palettes: &'a ColorPalettes<'a>,
    foreground: Color,
    base: Affine,
  ) -> Self {
    let [red, green, blue, _] = foreground.0;

    Self {
      font,
      location,
      palette: palettes.get(0),
      foreground: Color([red, green, blue, u8::MAX]),
      clips: vec![vec![]],
      layers: vec![Layer::new(CompositeMode::SrcOver)],
      bounds: None,
      transforms: vec![base],
      budget: MAX_WEIGHT,
      error: false,
    }
  }

  fn finish(mut self) -> Option<ColorGlyph> {
    if self.error {
      return None;
    }

    let layer = self.layers.pop().filter(|layer| layer.bounded)?;
    let mut ops = layer.drawn.isolated().ops;

    if let Some(bounds) = self.bounds {
      cover(
        &mut ops,
        &Path::from_rect(bounds).segments().collect::<Vec<_>>(),
      );
    }

    Some(ColorGlyph {
      ops,
      bounds: self.bounds,
    })
  }

  /// Takes `weight` of the budget, false once it is spent.
  fn spend(&mut self, weight: usize) -> bool {
    match self.budget.checked_sub(weight) {
      Some(left) => self.budget = left,
      None => self.error = true,
    }

    !self.error
  }

  fn push_clip(&mut self, path: Path) {
    let Some(mut clips) = self.clips.last().cloned() else {
      self.error = true;
      return;
    };

    self.bounds = match self.bounds {
      Some(bounds) => bounds.join(&path.bounds()),
      None => Some(path.bounds()),
    };

    if self.bounds.is_none() {
      self.error = true;
      return;
    }

    clips.push(Rc::new(path));
    self.clips.push(clips);
  }

  /// `path` under the current transform.
  fn transformed(&self, path: Option<Path>) -> Option<Path> {
    path?.transform(*self.transforms.last()?)
  }

  /// The opaque color and its opacity, or `None` for a palette index the font's first palette lacks.
  fn color(&self, palette_index: u16, alpha: f32) -> Option<(Color, f32)> {
    let alpha = alpha.clamp(0.0, 1.0);

    if palette_index == u16::MAX {
      return Some((self.foreground, alpha));
    }

    let record = self
      .palette
      .as_ref()?
      .colors()
      .get(usize::from(palette_index))?;

    Some((
      Color([record.red, record.green, record.blue, u8::MAX]),
      alpha * f32::from(record.alpha) / 255.0,
    ))
  }

  fn gradient(
    &self,
    stops: &[FontColorStop],
    extend: Extend,
    transform: Affine,
  ) -> Option<SvgGradient> {
    let stops = stops
      .iter()
      .map(|stop| {
        let (color, opacity) = self.color(stop.palette_index, stop.alpha)?;

        Some(SvgGradientStop {
          offset: Some(stop.offset).filter(|offset| (0.0..=1.0).contains(offset))?,
          color,
          opacity,
        })
      })
      .collect::<Option<_>>()?;

    Some(SvgGradient {
      transform,
      spread: match extend {
        Extend::Repeat => SpreadMethod::Repeat,
        Extend::Reflect => SpreadMethod::Reflect,
        Extend::Pad | Extend::Unknown => SpreadMethod::Pad,
      },
      stops,
    })
  }

  fn paint(&self, brush: Brush<'_>) -> Option<SvgFill> {
    let transform = *self.transforms.last()?;
    let paint = match brush {
      Brush::Solid {
        palette_index,
        alpha,
      } => {
        let (color, opacity) = self.color(palette_index, alpha)?;

        return Some(solid(color, opacity));
      }
      Brush::LinearGradient {
        p0,
        p1,
        color_stops,
        extend,
      } => SvgOpPaint::Linear {
        start: Point::new(p0.x, p0.y),
        end: Point::new(p1.x, p1.y),
        gradient: self.gradient(color_stops, extend, transform)?,
      },
      Brush::RadialGradient {
        c0,
        r0,
        c1,
        r1,
        color_stops,
        extend,
      } => SvgOpPaint::Radial {
        center: Point::new(c1.x, c1.y),
        radius: r1,
        focal: Point::new(c0.x, c0.y),
        focal_radius: r0,
        gradient: self.gradient(color_stops, extend, transform)?,
      },
      // skrifa's angles run clockwise with the y-axis pointing up, so the axis flips.
      Brush::SweepGradient {
        c0,
        start_angle,
        end_angle,
        color_stops,
        extend,
      } => SvgOpPaint::Sweep {
        center: Point::new(c0.x, -c0.y),
        start_angle,
        end_angle,
        gradient: self.gradient(color_stops, extend, transform * Affine::scale(1.0, -1.0))?,
      },
    };

    Some(SvgFill {
      paint,
      opacity: 1.0,
      evenodd: false,
    })
  }
}

impl ColorPainter for Recorder<'_> {
  fn push_transform(&mut self, transform: Transform) {
    let Some(last) = self.transforms.last() else {
      self.error = true;
      return;
    };
    let next = *last
      * Affine {
        a: transform.xx,
        b: transform.yx,
        c: transform.xy,
        d: transform.yy,
        x: transform.dx,
        y: transform.dy,
      };

    self.transforms.push(next);
  }

  fn pop_transform(&mut self) {
    if self.transforms.pop().is_none() {
      self.error = true;
    }
  }

  fn push_clip_glyph(&mut self, glyph_id: GlyphId) {
    if self.error {
      return;
    }

    let outline_glyphs = self.font.outline_glyphs();
    let mut builder = PathBuilder::new();
    let drawn = outline_glyphs.get(glyph_id).is_some_and(|outline| {
      draw_outline(
        &outline,
        DrawSettings::unhinted(Size::unscaled(), self.location),
        &mut builder,
      )
      .is_ok()
    });
    let path = drawn.then(|| builder.finish()).flatten();

    match self.transformed(path) {
      Some(path) => self.push_clip(path),
      None => self.error = true,
    }
  }

  fn push_clip_box(&mut self, clip_box: BoundingBox<f32>) {
    let mut builder = PathBuilder::new();

    builder.move_to(clip_box.x_min, clip_box.y_min);
    builder.line_to(clip_box.x_min, clip_box.y_max);
    builder.line_to(clip_box.x_max, clip_box.y_max);
    builder.line_to(clip_box.x_max, clip_box.y_min);
    builder.close();

    match self.transformed(builder.finish()) {
      Some(path) => self.push_clip(path),
      None => self.error = true,
    }
  }

  fn pop_clip(&mut self) {
    if self.clips.pop().is_none() {
      self.error = true;
    }
  }

  fn fill(&mut self, brush: Brush<'_>) {
    let copied = self
      .clips
      .last()
      .into_iter()
      .flatten()
      .map(|clip| 2 + clip.segments().count())
      .sum::<usize>();
    let stops = match &brush {
      Brush::Solid { .. } => 0,
      Brush::LinearGradient { color_stops, .. }
      | Brush::RadialGradient { color_stops, .. }
      | Brush::SweepGradient { color_stops, .. } => color_stops.len(),
    };

    if self.error || !self.spend(1 + copied + stops) {
      return;
    }

    let fill = self.paint(brush);
    let (Some(fill), Some(clips), Some(layer)) = (fill, self.clips.last(), self.layers.last_mut())
    else {
      self.error = true;
      return;
    };
    // The last clip is the filled path, since filling the clipped area whole leaves artifacts in
    // Chrome's PDF viewer when zooming.
    let (filled, outer) = match clips.split_last() {
      Some((filled, outer)) => (draw(filled.segments().collect(), fill), outer),
      None => {
        layer.bounded = false;
        (everywhere(fill), clips.as_slice())
      }
    };

    for clip in outer {
      layer.drawn.push(SvgOp::PushClip {
        path: clip.segments().collect(),
        evenodd: false,
        bounds: Some(clip.bounds()),
      });
    }
    layer.drawn.push(filled);
    for _ in outer {
      layer.drawn.push(SvgOp::Pop);
    }
  }

  fn push_layer(&mut self, composite_mode: CompositeMode) {
    if self.error {
      return;
    }

    self.layers.push(Layer::new(composite_mode));
  }

  fn pop_layer(&mut self) {
    // Past an error nothing is kept, so a glyph over the budget stops growing.
    if self.error {
      return;
    }

    let (Some(source), Some(backdrop)) = (self.layers.pop(), self.layers.last_mut()) else {
      self.error = true;
      return;
    };

    backdrop.bounded = match source.mode {
      CompositeMode::Clear => true,
      CompositeMode::Src | CompositeMode::SrcOut => source.bounded,
      CompositeMode::Dest | CompositeMode::DestOut => backdrop.bounded,
      CompositeMode::SrcIn | CompositeMode::DestIn => source.bounded || backdrop.bounded,
      _ => source.bounded && backdrop.bounded,
    };

    let weight = backdrop.drawn.weight + source.drawn.weight;

    backdrop.drawn = take(&mut backdrop.drawn).composite(source.drawn, source.mode);

    let grown = backdrop.drawn.weight.saturating_sub(weight);

    self.spend(grown);
  }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
  use skrifa::raw::TableProvider;

  use super::*;

  const FONT: &[u8] =
    include_bytes!("../../../assets/fonts/noto-sans/NotoColorEmoji.COLR.subset.ttf");

  const CLIP: BoundingBox<f32> = BoundingBox {
    x_min: 0.0,
    y_min: 0.0,
    x_max: 10.0,
    y_max: 10.0,
  };

  const BLACK: Brush<'static> = Brush::Solid {
    palette_index: u16::MAX,
    alpha: 1.0,
  };

  fn record(paint: impl FnOnce(&mut Recorder<'_>)) -> Option<ColorGlyph> {
    let font = FontRef::new(FONT).unwrap();
    let palettes = font.color_palettes();
    let mut recorder = Recorder::new(
      &font,
      LocationRef::default(),
      &palettes,
      Color([1, 2, 3, 128]),
      Affine::IDENTITY,
    );

    paint(&mut recorder);
    recorder.finish()
  }

  /// The ops of a clipped black layer under another one that `mode` composites onto it.
  fn composited(mode: CompositeMode) -> Vec<SvgOp> {
    record(|recorder| {
      recorder.push_clip_box(CLIP);
      recorder.push_layer(CompositeMode::SrcOver);
      recorder.fill(BLACK);
      recorder.push_layer(mode);
      recorder.fill(BLACK);
      recorder.pop_layer();
      recorder.pop_layer();
    })
    .unwrap()
    .ops
  }

  #[test]
  fn a_palette_index_past_the_palette_fails_the_glyph() {
    assert!(
      record(|recorder| {
        recorder.push_clip_box(CLIP);
        recorder.fill(Brush::Solid {
          palette_index: 60_000,
          alpha: 1.0,
        });
      })
      .is_none()
    );
  }

  #[test]
  fn a_fill_without_a_clip_leaves_the_glyph_unbounded() {
    assert!(record(|recorder| recorder.fill(BLACK)).is_none());
  }

  #[test]
  fn an_unclipped_fill_inside_a_bounded_one_covers_the_glyph() {
    let glyph = record(|recorder| {
      recorder.push_clip_box(CLIP);
      recorder.fill(BLACK);
      recorder.pop_clip();
      recorder.push_layer(CompositeMode::SrcIn);
      recorder.fill(BLACK);
      recorder.pop_layer();
    })
    .unwrap();

    assert!(matches!(
      glyph.ops.as_slice(),
      [SvgOp::PushMask { luminance: false, .. }, SvgOp::Draw { path, .. }, SvgOp::Pop]
        if !path.is_empty()
    ));
  }

  #[test]
  fn the_foreground_fills_opaque_in_the_text_color() {
    let glyph = record(|recorder| {
      recorder.push_clip_box(CLIP);
      recorder.fill(BLACK);
    })
    .unwrap();

    assert!(matches!(
      glyph.ops.as_slice(),
      [SvgOp::Draw { fill: Some(SvgFill { paint: SvgOpPaint::Color(Color([1, 2, 3, 255])), opacity, .. }), .. }]
        if *opacity == 1.0
    ));
  }

  #[test]
  fn a_layer_over_another_needs_no_group_until_it_blends() {
    assert!(matches!(
      composited(CompositeMode::SrcOver).as_slice(),
      [SvgOp::Draw { .. }, SvgOp::Draw { .. }]
    ));
    assert!(matches!(
      composited(CompositeMode::Multiply).as_slice(),
      [
        SvgOp::PushIsolation { .. },
        SvgOp::Draw { .. },
        SvgOp::PushBlend { .. },
        SvgOp::PushIsolation { .. },
        SvgOp::Draw { .. },
        SvgOp::Pop,
        SvgOp::Pop,
        SvgOp::Pop,
      ]
    ));
  }

  #[test]
  fn a_layer_punched_out_masks_by_the_inverse() {
    let ops = composited(CompositeMode::DestOut);
    let [
      SvgOp::PushMask {
        ops,
        luminance: true,
      },
      SvgOp::Draw { .. },
      SvgOp::Pop,
    ] = ops.as_slice()
    else {
      unreachable!("{ops:?}");
    };

    assert!(matches!(
      ops.as_slice(),
      [
        SvgOp::Draw { fill: Some(SvgFill { paint: SvgOpPaint::Color(white), .. }), .. },
        SvgOp::Draw { fill: Some(SvgFill { paint: SvgOpPaint::Color(black), .. }), .. },
      ] if *white == Color::white() && *black == Color::black()
    ));
  }

  #[test]
  fn nested_layers_that_draw_twice_stop_at_the_budget() {
    let glyph = record(|recorder| {
      recorder.push_clip_box(CLIP);
      for _ in 0..64 {
        recorder.push_layer(CompositeMode::Xor);
        recorder.fill(BLACK);
      }
      for _ in 0..64 {
        recorder.pop_layer();
      }
    });

    assert!(glyph.is_none());
  }

  #[test]
  fn clips_copied_into_many_fills_stop_at_the_budget() {
    let glyph = record(|recorder| {
      for _ in 0..64 {
        recorder.push_clip_box(CLIP);
      }
      for _ in 0..1000 {
        recorder.fill(BLACK);
      }
    });

    assert!(glyph.is_none());
  }

  #[test]
  fn a_color_glyph_records_bounded_ops() {
    let font = FontRef::new(FONT).unwrap();
    let glyph = (0..font.maxp().unwrap().num_glyphs())
      .find_map(|id| font.color_glyphs().get(GlyphId::new(u32::from(id))))
      .unwrap();
    let glyph = ColorGlyph::record(
      &font,
      LocationRef::default(),
      &glyph,
      Color::black(),
      Affine::IDENTITY,
    )
    .unwrap();

    assert!(glyph.bounds.is_some());
    assert!(!glyph.ops.is_empty());
  }
}
