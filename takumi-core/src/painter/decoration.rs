//! Text decoration lines, painted after Blink's
//! [`decoration_line_painter.cc`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/paint/decoration_line_painter.cc)
//! and `TextPainter::ClipDecorationLine`. Follows Blink under the notice in LICENSE-CHROMIUM.
//!
//! Lines snap to whole pixels of the border box, which is Blink's transform-node space since
//! layout places every box on whole pixels.

use super::{FillShape, PaintDevice, StrokeStyle, box_side::StyledLine};
use crate::{
  geometry::{PathCommand, Point, Rect, Size},
  layout::{
    inline::DecorationLine,
    intercept::{Spans, remaining_spans},
  },
  style::{Affine, BorderStyle, Color, FillRule, TextDecorationLines, TextDecorationStyle},
};

/// A wave's shape: one cubic Bezier per wavelength.
struct Wave {
  wavelength: f32,
  control_point_distance: f32,
}

impl Wave {
  /// Blink's `MakeWave`.
  fn of(thickness: f32) -> Self {
    let thickness = thickness.max(1.0);

    Self {
      wavelength: 1.0 + 2.0 * (2.0 * thickness + 0.5).round(),
      control_point_distance: 0.5 + (3.0 * thickness + 0.5).round(),
    }
  }

  /// How far the centerline swings from its midline, at the cubic's extreme.
  fn amplitude(&self) -> f32 {
    self.control_point_distance / (2.0 * 3.0_f32.sqrt())
  }

  /// The centerline of a wave from `start` over `width`, a wavelength longer at each end, or of the
  /// whole waves of it that `visible` holds: Blink fills the line with a tile of one wave, so its
  /// length costs nothing. Waves too short to swing on an output `scale` times as large are left
  /// straight.
  fn centerline(
    &self,
    start: Point<f32>,
    width: f32,
    visible: &Rect<f32>,
    scale: f32,
  ) -> Vec<PathCommand> {
    let hidden = visible.left - start.x;
    let first = if hidden > 0.0 {
      visible.left - hidden % self.wavelength
    } else {
      start.x
    };
    let last = (start.x + width).min(visible.right);

    if first >= last {
      return Vec::new();
    }

    let half = self.wavelength / 2.0;
    let left = first - self.wavelength;
    let right = last + self.wavelength;
    let mut commands = vec![PathCommand::MoveTo(Point::new(left, start.y))];

    if self.wavelength * scale < SHORTEST_WAVE {
      commands.push(PathCommand::LineTo(Point::new(right, start.y)));
      return commands;
    }

    let waves = ((right - left) / self.wavelength).ceil() as usize;

    commands.extend((0..waves).map(|wave| {
      let x = left + wave as f32 * self.wavelength;

      PathCommand::CubicTo(
        Point::new(x + half, start.y + self.control_point_distance),
        Point::new(x + half, start.y - self.control_point_distance),
        Point::new(x + self.wavelength, start.y),
      )
    }));
    commands
  }
}

/// The wavelength in output pixels below which a wave swings less than a fiftieth of one.
const SHORTEST_WAVE: f32 = 1.0 / 16.0;

/// Where Blink's `DrawLineAsStroke` draws a dashed or dotted line.
struct DashedLine {
  start: f32,
  end: f32,
  row: f32,
  thickness: f32,
}

impl DecorationLine {
  /// Paints the line, cut where `text-decoration-skip-ink` gives way to the glyphs.
  pub fn paint(&self, device: &mut dyn PaintDevice) {
    if self.color.0[3] != 0 {
      self.paint_in(self.color, device);
    }
  }

  /// Paints the line in opaque black, whatever its colour, into a `background-clip: text` mask, as
  /// Blink's `TextDecorationPainter::LineColorForPhase` does in the `kTextClip` phase.
  pub(crate) fn paint_mask(&self, device: &mut dyn PaintDevice) {
    self.paint_in(Color::black(), device);
  }

  fn paint_in(&self, color: Color, device: &mut dyn PaintDevice) {
    if self.width <= 0.0 {
      return;
    }

    let bounds = self.bounds();
    let pieces = self.pieces(bounds);

    match self.style {
      TextDecorationStyle::Solid => self.fill(&pieces, 0.0, color, device),
      TextDecorationStyle::Double => {
        self.fill(&pieces, 0.0, color, device);
        self.fill(&pieces, self.double_offset(), color, device);
      }
      TextDecorationStyle::Dotted | TextDecorationStyle::Dashed => {
        let style = if self.style == TextDecorationStyle::Dotted {
          BorderStyle::Dotted
        } else {
          BorderStyle::Dashed
        };
        let dashed = self.dashed();
        let y = if dashed.thickness % 2.0 == 1.0 {
          dashed.row + 0.5
        } else {
          dashed.row
        };
        let line = StyledLine::new(
          Point { x: dashed.start, y },
          Point { x: dashed.end, y },
          dashed.thickness,
          style,
          color,
        );

        if self.skips.is_empty() {
          line.paint(self.transform, device);
        } else {
          self.clip(
            &pieces,
            bounds.top - 1.0,
            bounds.bottom + 1.0,
            device,
            |device| line.paint(self.transform, device),
          );
        }
      }
      TextDecorationStyle::Wavy => {
        let Some(visible) = device.visible_area(self.transform) else {
          return;
        };
        let commands = Wave::of(self.thickness).centerline(
          Point {
            x: self.origin.x,
            y: self.origin.y + self.wavy_offset() + 0.5,
          },
          self.width,
          &visible,
          Point::new(self.output.a, self.output.b).length(),
        );

        if commands.is_empty() {
          return;
        }

        self.clip(&pieces, bounds.top, bounds.bottom, device, |device| {
          device.stroke_shape(
            &FillShape::Path {
              commands,
              rule: FillRule::NonZero,
            },
            &StrokeStyle {
              color,
              width: self.thickness,
              dash: None,
              round_cap: false,
            },
            self.transform,
          );
        });
      }
    }
  }

  /// Blink's `DecorationLinePainter::Bounds`, where `skip-ink` looks for glyphs.
  pub(crate) fn bounds(&self) -> Rect<f32> {
    let Point { x, y } = self.origin;
    let right = x + self.width;

    match self.style {
      TextDecorationStyle::Solid => Rect {
        left: x,
        top: y,
        right,
        bottom: y + self.thickness,
      },
      TextDecorationStyle::Double => {
        let offset = self.double_offset();

        Rect {
          left: x,
          top: y + offset.min(0.0),
          right,
          bottom: y + self.thickness + offset.max(0.0),
        }
      }
      TextDecorationStyle::Dotted | TextDecorationStyle::Dashed => {
        let dashed = self.dashed();

        Rect {
          left: dashed.start,
          top: dashed.row - dashed.thickness / 2.0,
          right: dashed.end,
          bottom: dashed.row + dashed.thickness / 2.0,
        }
      }
      TextDecorationStyle::Wavy => {
        let wave = Wave::of(self.thickness);
        let reach = wave.amplitude() + self.thickness / 2.0;
        let midline = y + self.wavy_offset();

        Rect {
          left: x,
          top: midline + (0.5 - reach).floor(),
          right,
          bottom: midline + (0.5 + reach).ceil(),
        }
      }
    }
  }

  /// What `skip-ink` leaves of `bounds`, cut on whole device pixels as Blink's `ClipOut` cuts.
  fn pieces(&self, bounds: Rect<f32>) -> Spans {
    let cuts: Spans = self
      .skips
      .iter()
      .map(|&(start, end)| (self.device_pixel_x(start), self.device_pixel_x(end)))
      .collect();

    remaining_spans(bounds.left, bounds.right, &cuts)
  }

  /// `x` rounded as Skia rounds an unantialiased clip, which a rotation or skew leaves unrounded.
  fn device_pixel_x(&self, x: f32) -> f32 {
    let Affine { a, b, c, x: dx, .. } = self.output;

    if b != 0.0 || c != 0.0 || a == 0.0 {
      return x;
    }
    ((a * x + dx + 0.5).floor() - dx) / a
  }

  /// Fills the pieces `offset` below the top, snapped as Blink's `DrawLineAsRect` snaps them.
  fn fill(&self, pieces: &[(f32, f32)], offset: f32, color: Color, device: &mut dyn PaintDevice) {
    let top = self.paint_floor_y(self.origin.y + offset + 0.5);
    let height = self.thickness.floor().max(1.0);

    for &(start, end) in pieces {
      device.fill_shape(
        &FillShape::Rect(Size {
          width: end - start,
          height,
        }),
        color,
        self.transform * Affine::translation(start, top),
      );
    }
  }

  /// Runs `paint` clipped to the pieces of the line, from `top` to `bottom`.
  fn clip(
    &self,
    pieces: &[(f32, f32)],
    top: f32,
    bottom: f32,
    device: &mut dyn PaintDevice,
    paint: impl FnOnce(&mut dyn PaintDevice),
  ) {
    if pieces.is_empty() {
      return;
    }

    let commands = pieces
      .iter()
      .flat_map(|&(start, end)| {
        [
          PathCommand::MoveTo(Point { x: start, y: top }),
          PathCommand::LineTo(Point { x: end, y: top }),
          PathCommand::LineTo(Point { x: end, y: bottom }),
          PathCommand::LineTo(Point {
            x: start,
            y: bottom,
          }),
          PathCommand::Close,
        ]
      })
      .collect();

    device.push_clip(
      &FillShape::Path {
        commands,
        rule: FillRule::NonZero,
      },
      self.transform,
    );
    paint(device);
    device.pop_clip();
  }

  /// `x` floored to a whole pixel where the border box sits in paint space.
  fn paint_floor_x(&self, x: f32) -> f32 {
    (self.paint_offset.x + x).floor() - self.paint_offset.x
  }

  /// `y` floored to a whole pixel where the border box sits in paint space.
  fn paint_floor_y(&self, y: f32) -> f32 {
    (self.paint_offset.y + y).floor() - self.paint_offset.y
  }

  /// Blink's `GetSnappedPointsForTextLine`, with the thickness `DrawLineAsStroke` rounds.
  fn dashed(&self) -> DashedLine {
    DashedLine {
      start: self.paint_floor_x(self.origin.x),
      end: self.paint_floor_x(self.origin.x + self.width),
      row: self.paint_floor_y(self.origin.y + (self.thickness / 2.0).max(0.5)),
      thickness: self.thickness.round().max(1.0),
    }
  }

  /// How far a double line's second line sits from the first.
  fn double_offset(&self) -> f32 {
    let offset = self.thickness + 1.0;

    match self.line {
      TextDecorationLines::OVERLINE => -offset,
      TextDecorationLines::LINE_THROUGH => offset.floor(),
      _ => offset,
    }
  }

  /// How far a wavy line sits from the straight one.
  fn wavy_offset(&self) -> f32 {
    let offset = self.thickness + 1.0;

    match self.line {
      TextDecorationLines::OVERLINE => -offset,
      TextDecorationLines::LINE_THROUGH => 0.0,
      _ => offset,
    }
  }
}

#[cfg(test)]
mod tests {
  use super::Wave;
  use crate::geometry::{PathCommand, Point, Rect};

  const PAGE: Rect<f32> = Rect {
    left: 0.0,
    top: 0.0,
    right: 100.0,
    bottom: 100.0,
  };

  fn centerline(x: f32, width: f32, scale: f32) -> Vec<PathCommand> {
    Wave::of(1.0).centerline(Point::new(x, 5.0), width, &PAGE, scale)
  }

  /// Wherever a line starts, its waves lie on the page as if all of them were drawn.
  #[test]
  fn a_line_draws_the_waves_that_show() {
    let wavelength = Wave::of(1.0).wavelength;
    let on_page = centerline(0.0, 200.0, 1.0);

    assert!(on_page.len() < 30);
    assert_eq!(centerline(-1000.0 * wavelength, 1e9, 1.0), on_page);
    assert!(centerline(-1e30, 2e30, 1.0).len() <= on_page.len() + 1);
    assert!(centerline(200.0, 1e30, 1.0).is_empty());
    assert!(centerline(-200.0, 100.0, 1.0).is_empty());
  }

  #[test]
  fn waves_too_short_to_see_draw_as_a_line() {
    assert!(matches!(
      centerline(0.0, 200.0, 1e-6)[..],
      [PathCommand::MoveTo(_), PathCommand::LineTo(_)]
    ));
  }
}
