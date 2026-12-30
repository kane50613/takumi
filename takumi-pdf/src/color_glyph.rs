//! Draws the COLR glyphs takumi-core records onto a writer surface.

use std::sync::Arc;

use skrifa::{
  FontRef, GlyphId, MetadataProvider,
  color::{ColorPalette, CompositeMode, Extend},
  instance::LocationRef,
};
use takumi_core::{
  geometry::Point,
  paint::SpreadMethod,
  path::Path,
  resources::color_glyph::{ColorGlyph, ColorInstruction, ColorPaint, ColorRef, ColorStop},
  style::{Affine, BlendMode, FillRule, MaskType},
};

use crate::writer::{
  color::Color,
  mask::Mask,
  num::NormalizedF32,
  paint::{Fill, Gradient, GradientLine, Paint, Stop},
  surface::Surface,
};

/// Draws the COLR drawing of `glyph` in the text color `foreground`, or returns `None` when the
/// font has none for it. Nothing is drawn unless the whole drawing converts.
pub(crate) fn draw(
  font: &FontRef<'_>,
  location: LocationRef<'_>,
  glyph: GlyphId,
  foreground: Color,
  surface: &mut Surface,
) -> Option<()> {
  let color_glyph = ColorGlyph::record(
    font,
    location,
    glyph,
    &surface.sc.color_budget,
    &surface.sc.serialize_settings().warnings,
  )?;
  let palettes = font.color_palettes();
  let colors = Colors {
    palette: palettes.get(0),
    foreground,
  };
  let instructions = colors.instructions(color_glyph.instructions)?;
  let Some(bounds) = color_glyph.bounds.filter(|rect| !rect.is_empty()) else {
    return Some(());
  };
  let bounds = Path::from_rect(bounds);

  surface.push_transform(&Affine::scale(1.0, -1.0));
  interpret(instructions, &bounds, surface);
  surface.pop();

  Some(())
}

/// A [`ColorInstruction`] with its colors resolved into writer fills.
enum Instruction {
  Layer(CompositeMode, Vec<Instruction>),
  Composite {
    source: Vec<Instruction>,
    mode: CompositeMode,
    backdrop: Vec<Instruction>,
  },
  Filled(Box<Fill>, Vec<Arc<Path>>),
}

/// What a glyph's palette indices resolve to.
struct Colors<'a> {
  palette: Option<ColorPalette<'a>>,
  foreground: Color,
}

impl Colors<'_> {
  fn instructions(&self, instructions: Vec<ColorInstruction>) -> Option<Vec<Instruction>> {
    instructions
      .into_iter()
      .map(|instruction| {
        Some(match instruction {
          ColorInstruction::Layer(mode, instructions) => {
            Instruction::Layer(mode, self.instructions(instructions)?)
          }
          ColorInstruction::Composite {
            source,
            mode,
            backdrop,
          } => Instruction::Composite {
            source: self.instructions(source)?,
            mode,
            backdrop: self.instructions(backdrop)?,
          },
          ColorInstruction::Filled(paint, clips) => {
            Instruction::Filled(Box::new(self.fill(paint)?), clips)
          }
        })
      })
      .collect()
  }

  fn color(&self, color: ColorRef) -> Option<(Color, NormalizedF32)> {
    if color.is_foreground() {
      return Some((self.foreground, NormalizedF32::new(color.alpha)?));
    }

    let record = self
      .palette
      .as_ref()?
      .colors()
      .get(usize::from(color.palette_index))?;

    Some((
      Color([record.red, record.green, record.blue]),
      NormalizedF32::new(color.alpha * f32::from(record.alpha) / 255.0)?,
    ))
  }

  fn stops(&self, stops: Vec<ColorStop>) -> Option<Vec<Stop>> {
    stops
      .into_iter()
      .map(|stop| {
        let (color, opacity) = self.color(stop.color)?;

        Some(Stop {
          offset: NormalizedF32::new(stop.offset)?,
          color,
          opacity,
        })
      })
      .collect()
  }

  fn fill(&self, paint: ColorPaint) -> Option<Fill> {
    let (line, stops, spread, transform) = match paint {
      ColorPaint::Solid(color) => {
        let (color, opacity) = self.color(color)?;

        return Some(Fill {
          paint: Paint::Color(color),
          opacity,
          rule: FillRule::default(),
        });
      }
      ColorPaint::Linear {
        p0: start,
        p1: end,
        stops,
        extend,
        transform,
      } => (
        GradientLine::Linear { start, end },
        stops,
        spread_method(extend),
        transform,
      ),
      // PDF radial shadings cannot repeat.
      ColorPaint::Radial {
        c0,
        r0,
        c1,
        r1,
        stops,
        extend: _,
        transform,
      } => (
        GradientLine::Radial {
          focal: c0,
          focal_radius: r0,
          center: c1,
          radius: r1,
        },
        stops,
        SpreadMethod::Pad,
        transform,
      ),
      ColorPaint::Sweep {
        center,
        start_angle,
        end_angle,
        stops,
        extend,
        transform,
      } => (
        GradientLine::Sweep {
          center: Point::new(center.x, -center.y),
          angles: [start_angle, end_angle],
        },
        stops,
        spread_method(extend),
        // The writer's sweep gradients turn the other way than COLR's, so the y-axis flips.
        transform * Affine::scale(1.0, -1.0),
      ),
    };

    Some(Fill {
      paint: Paint::Gradient(Gradient {
        line,
        spread,
        transform,
        stops: self.stops(stops)?,
      }),
      opacity: NormalizedF32::ONE,
      rule: FillRule::default(),
    })
  }
}

fn spread_method(extend: Extend) -> SpreadMethod {
  match extend {
    Extend::Repeat => SpreadMethod::Repeat,
    Extend::Reflect => SpreadMethod::Reflect,
    Extend::Pad | Extend::Unknown => SpreadMethod::Pad,
  }
}

fn blend_mode(mode: CompositeMode) -> Option<BlendMode> {
  Some(match mode {
    CompositeMode::SrcOver => BlendMode::Normal,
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

fn interpret(instructions: Vec<Instruction>, bounds: &Path, surface: &mut Surface) {
  for instruction in instructions {
    match instruction {
      Instruction::Layer(mode, instructions) => {
        surface.push_blend_mode(blend_mode(mode).unwrap_or(BlendMode::Normal));
        surface.push_isolated();
        interpret(instructions, bounds, surface);
        surface.pop();
        surface.pop();
      }
      Instruction::Composite {
        source,
        mode,
        backdrop,
      } => interpret_composite(source, mode, backdrop, bounds, surface),
      Instruction::Filled(fill, mut clips) => {
        // Every clip but the last applies, and the last is the filled path, since filling the
        // clipped area whole leaves artifacts in Chrome's PDF viewer when zooming.
        let filled = clips.pop();

        let clip_count = clips.len();

        for path in &clips {
          surface.push_clip_path(path, &FillRule::NonZero);
        }

        surface.fill_path(filled.as_deref().unwrap_or(bounds), &fill);

        for _ in 0..clip_count {
          surface.pop();
        }
      }
    }
  }
}

fn interpret_composite(
  source: Vec<Instruction>,
  mode: CompositeMode,
  backdrop: Vec<Instruction>,
  bounds: &Path,
  surface: &mut Surface,
) {
  match mode {
    CompositeMode::Clear => {}
    CompositeMode::Src => {
      surface.push_isolated();
      interpret(source, bounds, surface);
      surface.pop();
    }
    CompositeMode::Dest => {
      surface.push_isolated();
      interpret(backdrop, bounds, surface);
      surface.pop();
    }
    CompositeMode::SrcOver => {
      surface.push_isolated();
      interpret(backdrop, bounds, surface);
      interpret(source, bounds, surface);
      surface.pop();
    }
    CompositeMode::DestOver => {
      surface.push_isolated();
      interpret(source, bounds, surface);
      interpret(backdrop, bounds, surface);
      surface.pop();
    }
    CompositeMode::SrcIn => interpret_masked(source, backdrop, bounds, surface),
    CompositeMode::DestIn => interpret_masked(backdrop, source, bounds, surface),
    _ => {
      // Approximate: `SrcOut`, `DestOut`, `SrcAtop`, `DestAtop`, `Xor`, `Plus`, and unknown modes
      // have no PDF blend mode, so they draw as `SrcOver`, where Skia composites them exactly.
      let Some(blend) = blend_mode(mode) else {
        surface.push_isolated();
        interpret(backdrop, bounds, surface);
        interpret(source, bounds, surface);
        surface.pop();
        return;
      };

      surface.push_isolated();
      interpret(backdrop, bounds, surface);
      surface.push_blend_mode(blend);
      surface.push_isolated();
      interpret(source, bounds, surface);
      surface.pop();
      surface.pop();
      surface.pop();
    }
  }
}

fn interpret_masked(
  visible: Vec<Instruction>,
  mask: Vec<Instruction>,
  bounds: &Path,
  surface: &mut Surface,
) {
  let mask_stream = crate::paint::draw_stream(surface, |s| interpret(mask, bounds, s));

  surface.push_mask(Mask::new(mask_stream, MaskType::Alpha));
  interpret(visible, bounds, surface);
  surface.pop();
}
