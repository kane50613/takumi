//! A COLR glyph recorded from skrifa's painter callbacks into [`SvgOp`]s, in font units with the
//! y-axis pointing down, ready for any backend that plays [`SvgOp`].

use std::{iter, sync::Arc};

use skrifa::{
  FontRef, GlyphId, MetadataProvider,
  color::{Brush, ColorPainter, ColorStop as SkrifaColorStop, CompositeMode, Extend},
  instance::{LocationRef, Size},
  raw::{TableProvider, tables::cpal::ColorRecord, types::BoundingBox},
};

use crate::{
  diagnostics::Warnings,
  geometry::{PathCommand, Point, Rect},
  paint::SpreadMethod,
  resources::{
    glyph::{ColorBudget, ColorOutlines},
    image::{SvgFill, SvgGradient, SvgGradientStop, SvgOp, SvgOpPaint},
  },
  style::{Affine, BlendMode, Color},
};

/// A COLR glyph's drawing recorded as [`SvgOp`]s.
pub struct ColorGlyph {
  /// What the glyph draws, in paint order.
  pub ops: Vec<SvgOp>,
}

impl ColorGlyph {
  /// The COLR drawing of `glyph` in `foreground`, or `None` when the font has none for it, or it
  /// is malformed or unbounded, as a fill with no clip is, or draws more than `budget` has left.
  pub fn record(
    font: &FontRef<'_>,
    location: LocationRef<'_>,
    glyph: GlyphId,
    foreground: Color,
    budget: &ColorBudget,
    warnings: &Warnings,
  ) -> Option<Self> {
    let color_glyph = font.color_glyphs().get(glyph)?;
    let mut recorder = Recorder::new(font, location, foreground);
    let painted = color_glyph.paint(location, &mut recorder);

    if recorder.outlines.budget.exhausted() {
      ColorBudget::warn_glyph(warnings);
      return None;
    }
    painted.ok()?;
    budget.spend_glyph(&recorder.outlines.budget, warnings)?;
    recorder.finish()
  }
}

/// One open layer frame: composite mode, emitted ops, boundedness, and a trailing child layer held
/// until another op follows or an enclosing `SrcOver` turns it into a composite over `ops`.
struct Frame {
  mode: CompositeMode,
  ops: Vec<SvgOp>,
  bounded: bool,
  trailing: Option<(CompositeMode, Vec<SvgOp>)>,
}

impl Frame {
  const fn new(mode: CompositeMode) -> Self {
    Self {
      mode,
      ops: Vec::new(),
      bounded: true,
      trailing: None,
    }
  }

  fn flush(&mut self) {
    if let Some((mode, body)) = self.trailing.take() {
      self.ops.push(SvgOp::PushBlend {
        blend: blend_mode(mode).unwrap_or(BlendMode::Normal),
        bounds: None,
      });
      push_isolated(&mut self.ops, body);
      self.ops.push(SvgOp::Pop);
    }
  }
}

/// Builds a [`ColorGlyph`] from skrifa's painter callbacks.
struct Recorder<'a> {
  outlines: ColorOutlines<'a>,
  palette: &'a [ColorRecord],
  foreground: Color,
  clips: Vec<Arc<[PathCommand]>>,
  stack: Vec<Frame>,
  bounds: Option<Rect<f32>>,
  transforms: Vec<Affine>,
  has_unclipped_fill: bool,
  error: bool,
}

impl<'a> Recorder<'a> {
  fn new(font: &'a FontRef<'a>, location: LocationRef<'a>, foreground: Color) -> Self {
    let palette = font
      .cpal()
      .ok()
      .and_then(|cpal| {
        let start = usize::from(cpal.color_record_indices().first()?.get());
        let len = usize::from(cpal.num_palette_entries());
        cpal
          .color_records_array()?
          .ok()?
          .get(start..start.checked_add(len)?)
      })
      .unwrap_or(&[]);

    Self {
      outlines: ColorOutlines::new(font.outline_glyphs(), Size::unscaled(), location),
      palette,
      foreground,
      clips: Vec::new(),
      stack: vec![Frame::new(CompositeMode::SrcOver)],
      bounds: None,
      transforms: vec![Affine::IDENTITY],
      has_unclipped_fill: false,
      error: false,
    }
  }

  fn finish(mut self) -> Option<ColorGlyph> {
    if self.error {
      return None;
    }

    let mut root = self.stack.pop()?;
    if !root.bounded {
      return None;
    }
    root.flush();

    let Some(bounds) = self.bounds.filter(|rect| !rect.is_empty()) else {
      return Some(ColorGlyph { ops: Vec::new() });
    };
    if self.has_unclipped_fill {
      let rect = [
        PathCommand::MoveTo(Point::new(bounds.left, bounds.top)),
        PathCommand::LineTo(Point::new(bounds.right, bounds.top)),
        PathCommand::LineTo(Point::new(bounds.right, bounds.bottom)),
        PathCommand::LineTo(Point::new(bounds.left, bounds.bottom)),
        PathCommand::Close,
      ];
      fill_unclipped_paths(&mut root.ops, &rect);
    }

    let mut ops = Vec::with_capacity(root.ops.len() + 2);
    ops.push(SvgOp::PushTransform(Affine::scale(1.0, -1.0)));
    ops.extend(root.ops);
    ops.push(SvgOp::Pop);
    Some(ColorGlyph { ops })
  }

  fn push_clip(&mut self, commands: &[PathCommand], flip_y: bool) {
    let Some(&transform) = self.transforms.last() else {
      self.error = true;
      return;
    };
    let mut bounds = Rect {
      left: f32::INFINITY,
      top: f32::INFINITY,
      right: f32::NEG_INFINITY,
      bottom: f32::NEG_INFINITY,
    };
    let mut finite = commands.len() >= 2;
    let out: Vec<PathCommand> = commands
      .iter()
      .map(|&command| {
        command.map_points(|point| {
          let y = if flip_y { -point.y } else { point.y };
          let (x, y) = if transform == Affine::IDENTITY {
            (point.x, y)
          } else {
            transform.transform_point(point.x, y)
          };
          finite &= x.is_finite() && y.is_finite();
          bounds.left = bounds.left.min(x);
          bounds.top = bounds.top.min(y);
          bounds.right = bounds.right.max(x);
          bounds.bottom = bounds.bottom.max(y);
          Point::new(x, y)
        })
      })
      .collect();
    if !finite || !bounds.left.is_finite() {
      self.error = true;
      return;
    }
    self.bounds = self.bounds.map_or(Some(bounds), |cur| cur.join(&bounds));
    if self.bounds.is_none() {
      self.error = true;
      return;
    }
    self.clips.push(Arc::from(out));
  }

  fn color(&self, palette_index: u16, alpha: f32) -> Option<(Color, f32)> {
    let alpha = alpha.is_finite().then(|| alpha.clamp(0.0, 1.0))?;
    let [red, green, blue, base_alpha] = if palette_index == u16::MAX {
      self.foreground.0
    } else {
      let record = self.palette.get(usize::from(palette_index))?;
      [record.red, record.green, record.blue, record.alpha]
    };

    Some((
      Color([red, green, blue, u8::MAX]),
      alpha * f32::from(base_alpha) / 255.0,
    ))
  }

  fn gradient(
    &mut self,
    transform: Affine,
    extend: Extend,
    stops: &[SkrifaColorStop],
  ) -> Option<SvgGradient> {
    self.outlines.spend(stops.len())?;
    let stops = stops
      .iter()
      .map(|stop| {
        let (color, opacity) = self.color(stop.palette_index, stop.alpha)?;
        Some(SvgGradientStop {
          offset: (0.0..=1.0).contains(&stop.offset).then_some(stop.offset)?,
          color,
          opacity,
        })
      })
      .collect::<Option<Vec<_>>>()?;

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

  fn fill_of(&mut self, brush: Brush<'_>) -> Option<SvgFill> {
    let transform = *self.transforms.last()?;
    let mut opacity = 1.0;
    let paint = match brush {
      Brush::Solid {
        palette_index,
        alpha,
      } => {
        let (color, solid_opacity) = self.color(palette_index, alpha)?;
        opacity = solid_opacity;
        SvgOpPaint::Color(color)
      }
      Brush::LinearGradient {
        p0,
        p1,
        color_stops,
        extend,
      } => SvgOpPaint::Linear {
        start: Point::new(p0.x, p0.y),
        end: Point::new(p1.x, p1.y),
        gradient: self.gradient(transform, extend, color_stops)?,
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
        gradient: self.gradient(transform, extend, color_stops)?,
      },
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
        // Sweep gradients turn clockwise in y-down space, opposite COLR's y-up space.
        gradient: self.gradient(transform * Affine::scale(1.0, -1.0), extend, color_stops)?,
      },
    };
    Some(SvgFill {
      paint,
      opacity,
      evenodd: false,
    })
  }
}

impl ColorPainter for Recorder<'_> {
  fn push_transform(&mut self, transform: skrifa::color::Transform) {
    let Some(&last) = self.transforms.last() else {
      self.error = true;
      return;
    };
    self.transforms.push(
      last
        * Affine {
          a: transform.xx,
          b: transform.yx,
          c: transform.xy,
          d: transform.yy,
          x: transform.dx,
          y: transform.dy,
        },
    );
  }

  fn pop_transform(&mut self) {
    if self.transforms.pop().is_none() {
      self.error = true;
    }
  }

  fn push_clip_glyph(&mut self, glyph_id: GlyphId) {
    match self.outlines.draw(glyph_id) {
      Some(commands) => self.push_clip(&commands, true),
      None => self.error = true,
    }
  }

  fn push_clip_box(&mut self, clip_box: BoundingBox<f32>) {
    self.push_clip(
      &[
        PathCommand::MoveTo(Point::new(clip_box.x_min, clip_box.y_min)),
        PathCommand::LineTo(Point::new(clip_box.x_min, clip_box.y_max)),
        PathCommand::LineTo(Point::new(clip_box.x_max, clip_box.y_max)),
        PathCommand::LineTo(Point::new(clip_box.x_max, clip_box.y_min)),
        PathCommand::Close,
      ],
      false,
    );
  }

  fn pop_clip(&mut self) {
    if self.clips.pop().is_none() {
      self.error = true;
    }
  }

  fn fill(&mut self, brush: Brush<'_>) {
    let Some(fill) = self.fill_of(brush) else {
      self.error = true;
      return;
    };
    // A fill draws under every clip around it.
    let drawn = self.clips.iter().map(|clip| clip.len()).sum();
    if self.outlines.spend(drawn).is_none() {
      self.error = true;
      return;
    }

    let Some(frame) = self.stack.last_mut() else {
      self.error = true;
      return;
    };

    frame.flush();
    frame.bounded &= !self.clips.is_empty();
    // Every clip but the last applies, and the last is the filled path, since filling the clipped
    // area whole leaves artifacts in Chrome's PDF viewer when zooming.
    let (path, outer_clips) = match self.clips.split_last() {
      Some((filled, outer)) => (filled.to_vec(), outer),
      None => {
        self.has_unclipped_fill = true;
        (Vec::new(), &[][..])
      }
    };

    for clip in outer_clips {
      frame.ops.push(SvgOp::PushClip {
        path: clip.to_vec(),
        evenodd: false,
        bounds: None,
      });
    }
    frame.ops.push(SvgOp::Draw {
      path,
      fill: Some(fill),
      stroke: None,
      anti_alias: true,
      rect: false,
    });
    frame
      .ops
      .extend(iter::repeat_n(SvgOp::Pop, outer_clips.len()));
  }

  fn push_layer(&mut self, composite_mode: CompositeMode) {
    self.stack.push(Frame::new(composite_mode));
  }

  fn pop_layer(&mut self) {
    let Some(mut child) = self.stack.pop() else {
      self.error = true;
      return;
    };
    let Some(parent) = self.stack.last_mut() else {
      self.error = true;
      return;
    };

    parent.bounded = match child.mode {
      CompositeMode::Clear => true,
      CompositeMode::Src | CompositeMode::SrcOut => child.bounded,
      CompositeMode::Dest | CompositeMode::DestOut => parent.bounded,
      CompositeMode::SrcIn | CompositeMode::DestIn => child.bounded || parent.bounded,
      _ => child.bounded && parent.bounded,
    };

    parent.flush();
    // skrifa wraps everything in a `SrcOver` base layer, so a `SrcOver` layer around one layer
    // composites that layer over what came before it.
    // https://github.com/googlefonts/fontations/blob/fd0178ce4ea48301a7f06b35a6fce9879c102292/skrifa/src/color/traversal.rs#L566-L593
    if child.mode == CompositeMode::SrcOver
      && let Some((mode, source)) = child.trailing.take()
    {
      emit_composite(source, mode, child.ops, &mut parent.ops);
      return;
    }

    child.flush();
    parent.trailing = Some((child.mode, child.ops));
  }
}

fn push_isolated(ops: &mut Vec<SvgOp>, body: Vec<SvgOp>) {
  ops.push(SvgOp::PushIsolation { bounds: None });
  ops.extend(body);
  ops.push(SvgOp::Pop);
}

fn emit_composite(
  source: Vec<SvgOp>,
  mode: CompositeMode,
  backdrop: Vec<SvgOp>,
  ops: &mut Vec<SvgOp>,
) {
  match mode {
    CompositeMode::Clear => {}
    CompositeMode::Src => push_isolated(ops, source),
    CompositeMode::Dest => push_isolated(ops, backdrop),
    CompositeMode::SrcIn | CompositeMode::DestIn => {
      let (visible, mask) = if mode == CompositeMode::SrcIn {
        (source, backdrop)
      } else {
        (backdrop, source)
      };
      ops.push(SvgOp::PushMask {
        ops: mask,
        luminance: false,
      });
      ops.extend(visible);
      ops.push(SvgOp::Pop);
    }
    _ => {
      // Approximate: `SrcOut`, `DestOut`, `SrcAtop`, `DestAtop`, `Xor`, `Plus`, and unknown modes
      // have no PDF blend mode, so they draw as `SrcOver`, where Skia composites them exactly.
      ops.push(SvgOp::PushIsolation { bounds: None });
      if mode == CompositeMode::DestOver {
        ops.extend(source);
        ops.extend(backdrop);
      } else {
        ops.extend(backdrop);
        if let Some(blend) = blend_mode(mode) {
          ops.push(SvgOp::PushBlend {
            blend,
            bounds: None,
          });
          push_isolated(ops, source);
          ops.push(SvgOp::Pop);
        } else {
          ops.extend(source);
        }
      }
      ops.push(SvgOp::Pop);
    }
  }
}

fn fill_unclipped_paths(ops: &mut [SvgOp], bounds: &[PathCommand]) {
  for op in ops {
    match op {
      SvgOp::Draw { path, .. } if path.is_empty() => *path = bounds.to_vec(),
      SvgOp::PushMask { ops, .. } => fill_unclipped_paths(ops, bounds),
      _ => {}
    }
  }
}

fn blend_mode(mode: CompositeMode) -> Option<BlendMode> {
  Some(match mode {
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
    CompositeMode::HslColor => BlendMode::Color,
    CompositeMode::HslLuminosity => BlendMode::Luminosity,
    CompositeMode::HslSaturation => BlendMode::Saturation,
    _ => return None,
  })
}

#[cfg(test)]
mod tests {
  use skrifa::{
    FontRef, GlyphId, MetadataProvider,
    color::{Brush, ColorPainter, ColorStop, CompositeMode, Extend},
    instance::LocationRef,
    raw::{TableProvider, types::BoundingBox},
  };

  use super::{Arc, Color, ColorBudget, ColorGlyph, Recorder, SvgOp, SvgOpPaint, Warnings};

  const FONT: &[u8] =
    include_bytes!("../../../assets/fonts/noto-sans/NotoColorEmoji.COLR.subset.ttf");

  const CLIP: BoundingBox<f32> = BoundingBox {
    x_min: 0.0,
    y_min: 0.0,
    x_max: 10.0,
    y_max: 10.0,
  };

  #[test]
  fn a_palette_index_past_the_palette_fails_the_glyph() {
    let font = FontRef::new(FONT).unwrap();
    let mut recorder = Recorder::new(&font, LocationRef::default(), Color::black());

    recorder.push_clip_box(CLIP);
    recorder.fill(Brush::Solid {
      palette_index: 60_000,
      alpha: 1.0,
    });

    assert!(recorder.finish().is_none());
  }

  #[test]
  fn a_fill_without_a_clip_leaves_the_glyph_unbounded() {
    let font = FontRef::new(FONT).unwrap();
    let mut recorder = Recorder::new(&font, LocationRef::default(), Color::black());

    recorder.fill(Brush::Solid {
      palette_index: 0,
      alpha: 1.0,
    });

    assert!(recorder.finish().is_none());
  }

  #[test]
  fn a_color_glyph_records_bounded_instructions() {
    let font = FontRef::new(FONT).unwrap();
    let glyph = (0..font.maxp().unwrap().num_glyphs())
      .map(|id| GlyphId::new(u32::from(id)))
      .find(|&glyph| font.color_glyphs().get(glyph).is_some())
      .unwrap();
    let color_glyph = ColorGlyph::record(
      &font,
      LocationRef::default(),
      glyph,
      Color::black(),
      &ColorBudget::default(),
      &Warnings::empty(),
    )
    .unwrap();

    assert!(!color_glyph.ops.is_empty());
  }

  #[test]
  fn clips_of_the_same_glyph_share_its_outline() {
    let font = FontRef::new(FONT).unwrap();
    let mut recorder = Recorder::new(&font, LocationRef::default(), Color::black());
    let glyph = (0..font.maxp().unwrap().num_glyphs())
      .map(|id| GlyphId::new(u32::from(id)))
      .find(|&glyph| recorder.outlines.draw(glyph).is_some())
      .unwrap();
    let [first, second] = [(); 2].map(|()| recorder.outlines.draw(glyph).unwrap());

    assert!(Arc::ptr_eq(&first, &second));
  }

  #[test]
  fn a_document_draws_every_character_of_a_detailed_font() {
    let font = FontRef::new(include_bytes!(
      "../../../assets/fonts/bitcount/BitcountPropDoubleInk.subset.ttf"
    ))
    .unwrap();
    let budget = ColorBudget::default();
    let warnings = Warnings::empty();

    for (character, glyph) in font.charmap().mappings() {
      if font.color_glyphs().get(glyph).is_some() {
        assert!(
          ColorGlyph::record(
            &font,
            LocationRef::default(),
            glyph,
            Color::black(),
            &budget,
            &warnings,
          )
          .is_some(),
          "U+{character:04X}"
        );
      }
    }
    assert!(warnings.take().is_empty());
  }

  #[test]
  fn a_document_draws_color_glyphs_until_its_budget_is_spent() {
    let font = FontRef::new(FONT).unwrap();
    let glyph = (0..font.maxp().unwrap().num_glyphs())
      .map(|id| GlyphId::new(u32::from(id)))
      .find(|&glyph| font.color_glyphs().get(glyph).is_some())
      .unwrap();
    let budget = ColorBudget::default();
    let warnings = Warnings::empty();
    let record = || {
      ColorGlyph::record(
        &font,
        LocationRef::default(),
        glyph,
        Color::black(),
        &budget,
        &warnings,
      )
    };

    assert!(record().is_some());
    assert!(budget.spend(u64::MAX, &warnings).is_none());
    assert!(record().is_none());
    let warnings = warnings.take();
    assert_eq!(warnings.len(), 1);
    assert!(
      warnings[0]
        .kind()
        .to_string()
        .contains("used the text color")
    );
  }

  #[test]
  fn records_sweep_gradient_nested_clips_and_alpha_mask() {
    let font = FontRef::new(FONT).unwrap();
    let mut recorder = Recorder::new(&font, LocationRef::default(), Color([10, 20, 30, 255]));
    let stops = [
      ColorStop {
        offset: 0.0,
        palette_index: u16::MAX,
        alpha: 1.0,
      },
      ColorStop {
        offset: 1.0,
        palette_index: 0,
        alpha: 0.5,
      },
    ];

    recorder.push_layer(CompositeMode::SrcOver);
    recorder.push_clip_box(CLIP);
    recorder.push_clip_box(CLIP);
    recorder.fill(Brush::SweepGradient {
      c0: skrifa::raw::types::Point::new(5.0, 4.0),
      start_angle: 30.0,
      end_angle: 210.0,
      color_stops: &stops,
      extend: Extend::Repeat,
    });
    recorder.pop_clip();
    recorder.pop_clip();
    recorder.push_layer(CompositeMode::SrcIn);
    recorder.push_clip_box(CLIP);
    recorder.fill(Brush::Solid {
      palette_index: u16::MAX,
      alpha: 0.5,
    });
    recorder.pop_clip();
    recorder.pop_layer();
    recorder.pop_layer();

    let recorded = recorder.finish().unwrap();
    let mask_ops = recorded
      .ops
      .iter()
      .find_map(|op| match op {
        SvgOp::PushMask {
          ops,
          luminance: false,
        } => Some(ops.as_slice()),
        _ => None,
      })
      .unwrap();
    assert!(
      mask_ops
        .iter()
        .any(|op| matches!(op, SvgOp::PushClip { .. }))
    );
    assert!(mask_ops.iter().any(|op| matches!(
      op,
      SvgOp::Draw {
        fill: Some(fill),
        ..
      } if matches!(
        fill.paint,
        SvgOpPaint::Sweep {
          center,
          start_angle,
          end_angle,
          ..
        } if center.x == 5.0 && center.y == -4.0 && start_angle == 30.0 && end_angle == 210.0
      )
    )));
  }

  #[test]
  fn unclipped_fill_inside_masked_composite_uses_glyph_bounds() {
    let font = FontRef::new(FONT).unwrap();
    let mut recorder = Recorder::new(&font, LocationRef::default(), Color::black());

    recorder.push_layer(CompositeMode::SrcOver);
    recorder.push_clip_box(CLIP);
    recorder.fill(Brush::Solid {
      palette_index: 0,
      alpha: 1.0,
    });
    recorder.pop_clip();
    recorder.push_layer(CompositeMode::SrcIn);
    recorder.fill(Brush::Solid {
      palette_index: u16::MAX,
      alpha: 1.0,
    });
    recorder.pop_layer();
    recorder.pop_layer();

    let recorded = recorder.finish().unwrap();
    assert!(recorded.ops.iter().any(|op| matches!(
      op,
      SvgOp::Draw { path, .. } if !path.is_empty()
    )));
  }

  #[test]
  fn cyclic_colr_glyph_is_rejected_by_depth_limit() {
    let base = include_bytes!("../../../assets/fonts/pair-state-test/PairState.ttf");
    // Minimal COLR v1 table where gid 1 references itself via PaintColrGlyph (format 11).
    let mut base_list = Vec::new();
    base_list.extend_from_slice(&1u32.to_be_bytes());
    base_list.extend_from_slice(&1u16.to_be_bytes());
    base_list.extend_from_slice(&10u32.to_be_bytes());
    base_list.push(11);
    base_list.extend_from_slice(&1u16.to_be_bytes());

    let mut colr = Vec::new();
    colr.extend_from_slice(&1u16.to_be_bytes());
    colr.extend_from_slice(&0u16.to_be_bytes());
    colr.extend_from_slice(&0u32.to_be_bytes());
    colr.extend_from_slice(&0u32.to_be_bytes());
    colr.extend_from_slice(&0u16.to_be_bytes());
    colr.extend_from_slice(&34u32.to_be_bytes());
    colr.extend_from_slice(&0u32.to_be_bytes());
    colr.extend_from_slice(&0u32.to_be_bytes());
    colr.extend_from_slice(&0u32.to_be_bytes());
    colr.extend_from_slice(&0u32.to_be_bytes());
    colr.extend_from_slice(&base_list);

    let num_tables = u16::from_be_bytes([base[4], base[5]]) as usize;
    let mut tables: Vec<([u8; 4], Vec<u8>)> = (0..num_tables)
      .map(|i| {
        let r = 12 + i * 16;
        let tag: [u8; 4] = base[r..r + 4].try_into().unwrap();
        let off = u32::from_be_bytes(base[r + 8..r + 12].try_into().unwrap()) as usize;
        let len = u32::from_be_bytes(base[r + 12..r + 16].try_into().unwrap()) as usize;
        (tag, base[off..off + len].to_vec())
      })
      .collect();
    tables.push((*b"COLR", colr));
    tables.sort_by_key(|(tag, _)| *tag);

    let n = tables.len() as u16;
    let mut font_bytes = Vec::new();
    font_bytes.extend_from_slice(&base[0..4]);
    font_bytes.extend_from_slice(&n.to_be_bytes());
    font_bytes.extend_from_slice(&0u16.to_be_bytes());
    font_bytes.extend_from_slice(&0u16.to_be_bytes());
    font_bytes.extend_from_slice(&0u16.to_be_bytes());
    let mut offset = 12 + tables.len() * 16;
    for (tag, data) in &tables {
      font_bytes.extend_from_slice(tag);
      font_bytes.extend_from_slice(&0u32.to_be_bytes());
      font_bytes.extend_from_slice(&(offset as u32).to_be_bytes());
      font_bytes.extend_from_slice(&(data.len() as u32).to_be_bytes());
      offset += (data.len() + 3) & !3;
    }
    for (_, data) in &tables {
      font_bytes.extend_from_slice(data);
      while !font_bytes.len().is_multiple_of(4) {
        font_bytes.push(0);
      }
    }

    let font = FontRef::new(&font_bytes).unwrap();
    let warnings = Warnings::empty();
    assert!(
      ColorGlyph::record(
        &font,
        LocationRef::default(),
        GlyphId::new(1),
        Color::black(),
        &ColorBudget::default(),
        &warnings,
      )
      .is_none()
    );
  }

  #[test]
  fn a_single_color_glyph_fails_when_its_command_budget_runs_out() {
    let font = FontRef::new(FONT).unwrap();
    let mut recorder = Recorder::new(&font, LocationRef::default(), Color::black());
    recorder.push_clip_box(CLIP);
    let _ = recorder
      .outlines
      .budget
      .spend(crate::budget::GLYPH_COMMANDS);
    recorder.fill(Brush::Solid {
      palette_index: 0,
      alpha: 1.0,
    });

    assert!(recorder.outlines.budget.exhausted());
    assert!(recorder.finish().is_none());
  }
}
