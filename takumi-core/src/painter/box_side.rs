//! One straight border side, drawn after Blink's
//! [`DrawLineForBoxSide`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/paint/box_border_painter.cc).

// Ported from Blink, under the notice in LICENSE-CHROMIUM.

use smallvec::SmallVec;

use super::{FillShape, PaintDevice, StrokeStyle};
use crate::{
  geometry::{PathCommand, Point, Rect, Size},
  layout::border::BorderSide,
  style::{AbsoluteColor, Affine, BorderStyle, Color, FillRule},
};

/// A rectangle seen from one of its sides, which runs clockwise from `(0, 0)` with the depth
/// growing inward, so that one description of a top side serves all four.
#[derive(Clone, Copy)]
pub(super) struct BoxSide {
  pub(super) side: BorderSide,
  pub(super) rect: Rect<f32>,
}

impl BoxSide {
  /// The side's length and the rectangle's depth.
  pub(super) fn extent(self) -> [f32; 2] {
    let (width, height) = (self.rect.width(), self.rect.height());

    if self.side.is_vertical() {
      [height, width]
    } else {
      [width, height]
    }
  }

  /// The point `along` the side and `depth` inward.
  pub(super) fn point(self, along: f32, depth: f32) -> Point<f32> {
    let Rect {
      left,
      top,
      right,
      bottom,
    } = self.rect;

    match self.side {
      BorderSide::Top => Point::new(left + along, top + depth),
      BorderSide::Right => Point::new(right - depth, top + along),
      BorderSide::Bottom => Point::new(right - along, bottom - depth),
      BorderSide::Left => Point::new(left + depth, bottom - along),
    }
  }

  /// The part from `start` to `end` along the side and from `near` to `far` inward.
  pub(super) fn part(self, [start, end]: [f32; 2], [near, far]: [f32; 2]) -> Self {
    let (a, b) = (self.point(start, near), self.point(end, far));

    Self {
      side: self.side,
      rect: Rect {
        left: a.x.min(b.x),
        top: a.y.min(b.y),
        right: a.x.max(b.x),
        bottom: a.y.max(b.y),
      },
    }
  }

  /// Paints the side in `style`, mitred into neighbours `miters` wide at its start and end.
  pub(super) fn paint(
    self,
    color: AbsoluteColor,
    style: BorderStyle,
    miters: [i32; 2],
    at: Affine,
    device: &mut dyn PaintDevice,
  ) {
    let [length, depth] = self.extent();

    if length <= 0.0 || depth <= 0.0 {
      return;
    }

    let thickness = depth.round() as i32;
    let style = style.effective(thickness as f32);
    let [outer, inner] = self.side.shades(color, style);
    let mut fill = |color: AbsoluteColor, depths: [f32; 2], cut: &dyn Fn(i32) -> [i32; 2]| {
      self.fill(color, depths, miters.map(cut), at, device);
    };

    match style {
      BorderStyle::Dotted | BorderStyle::Dashed => {
        let middle = thickness as f32 / 2.0;
        let (start, end) = (self.point(0.0, middle), self.point(length, middle));

        StyledLine::box_side(start, end, thickness as f32, style, color.to_rgba8())
          .paint(at, device);
      }
      BorderStyle::Double => {
        let third = ((thickness + 1) / 3) as f32;

        fill(color, [0.0, third], &|width| [0, (width + 1) / 3]);
        fill(color, [depth - third, depth], &|width| {
          [(width * 2 + 1) / 3, width]
        });
      }
      BorderStyle::Ridge | BorderStyle::Groove => {
        // The top and left halves take the odd pixel.
        let odd = i32::from(self.side.is_top_or_left());
        let half = ((thickness + odd) / 2) as f32;

        fill(outer, [0.0, half], &|width| [0, (width + odd) / 2]);
        fill(inner, [half, depth], &|width| [(width + odd) / 2, width]);
      }
      BorderStyle::Solid | BorderStyle::Inset | BorderStyle::Outset => {
        fill(outer, [0.0, depth], &|width| [0, width]);
      }
      BorderStyle::None | BorderStyle::Hidden => {}
    }
  }

  /// Fills the side between two `depths`, cut off at its start and end by each pair of `cuts`, the
  /// first at the nearer depth.
  fn fill(
    self,
    color: AbsoluteColor,
    [near, far]: [f32; 2],
    cuts: [[i32; 2]; 2],
    at: Affine,
    device: &mut dyn PaintDevice,
  ) {
    let [length, _] = self.extent();
    let [start, end] = cuts.map(|cut| cut.map(|width| width as f32));

    if far <= near || length <= start[0] + end[0] {
      return;
    }

    let color = color.to_rgba8();

    if cuts == [[0; 2]; 2] {
      let rect = self.part([0.0, length], [near, far]).rect;

      device.fill_shape(
        &FillShape::Rect(Size::new(rect.width(), rect.height())),
        color,
        at * Affine::translation(rect.left, rect.top),
      );
      return;
    }

    let quad = [
      self.point(start[0], near),
      self.point(start[1], far),
      self.point(length - end[1], far),
      self.point(length - end[0], near),
    ];

    device.fill_shape(&FillShape::polygons([quad]), color, at);
  }
}

/// A dashed or dotted line along one axis, after Blink's `DrawLineWithStyle`.
pub(super) struct StyledLine {
  line: FillShape,
  stroke: StrokeStyle,
  /// End dots filled on their own.
  dots: SmallVec<[Rect<f32>; 2]>,
}

impl StyledLine {
  /// The line from `start` to `end` in `style`, `width` thick.
  pub(super) fn new(
    start: Point<f32>,
    end: Point<f32>,
    width: f32,
    style: BorderStyle,
    color: Color,
  ) -> Self {
    let length = start.distance(end);
    let dash = style.dash_pattern(width, length, false);
    let cap = if dash.is_some_and(|dash| dash.round_cap) {
      (end - start).scale(width / 2.0 / length)
    } else {
      Point::ZERO
    };

    Self {
      line: line(start + cap, end - cap),
      stroke: StrokeStyle::border(color, width, dash),
      dots: SmallVec::new(),
    }
  }

  /// A box side between two points in either order, as Blink's `DrawLineWithStyle` draws it.
  pub(super) fn box_side(
    a: Point<f32>,
    b: Point<f32>,
    width: f32,
    style: BorderStyle,
    color: Color,
  ) -> Self {
    let (mut start, mut end) = if a.x > b.x || a.y > b.y {
      (b, a)
    } else {
      (a, b)
    };
    let mut styled = Self::new(start, end, width, style, color);

    if style != BorderStyle::Dotted {
      return styled;
    }

    let dot = width.round();
    let length = start.distance(end);
    let (first, last) = end_dots(dot as i32, length.round() as i32);

    if first.is_none() && last.is_none() {
      return styled;
    }

    let along = if start.x == end.x {
      Point::new(0.0, 1.0)
    } else {
      Point::new(1.0, 0.0)
    };
    let half = Point::new(along.y, along.x).scale(dot / 2.0);
    let dot_between = |from: Point<f32>, to: Point<f32>| {
      let (low, high) = (from - half, to + half);

      Rect {
        left: low.x,
        top: low.y,
        right: high.x,
        bottom: high.y,
      }
    };

    if let Some((growth, offset)) = first {
      styled
        .dots
        .push(dot_between(start, start + along.scale(dot + growth)));
      start = start + along.scale(2.0 * dot + offset);
    }
    if let Some(growth) = last {
      styled
        .dots
        .push(dot_between(end - along.scale(dot + growth), end));
      end = end - along.scale(dot + growth + 1.0);
    }
    styled.line = line(start, end);
    styled
  }

  /// Fills the end dots and strokes the line under `at`.
  pub(super) fn paint(&self, at: Affine, device: &mut dyn PaintDevice) {
    for dot in &self.dots {
      device.fill_shape(
        &FillShape::Rect(Size::new(dot.width(), dot.height())),
        self.stroke.color,
        at * Affine::translation(dot.left, dot.top),
      );
    }
    device.stroke_shape(&self.line, &self.stroke, at);
  }
}

fn line(start: Point<f32>, end: Point<f32>) -> FillShape {
  FillShape::Path {
    commands: vec![PathCommand::MoveTo(start), PathCommand::LineTo(end)],
    rule: FillRule::NonZero,
  }
}

/// Blink's `EnforceDotsAtEndpoints` for a line `length` long of dots up to 3px wide: how far the
/// start dot and the gap after it grow, and how far the end dot does, each where there is one.
fn end_dots(dot: i32, length: i32) -> (Option<(f32, f32)>, Option<f32>) {
  if !(1..=3).contains(&dot) {
    return (None, None);
  }

  match (dot, length.rem_euclid(dot * 2)) {
    (1, 0) => (Some((1.0, 1.0)), None),
    (3, 0) => (Some((1.0, 1.0)), Some(1.0)),
    (2, 0) | (3, 1) => (Some((0.0, -1.0)), Some(0.0)),
    (2, 1) | (3, 2) => (Some((0.0, -1.0)), None),
    (2, 3) | (3, 4) => (Some((0.0, 1.0)), None),
    (3, 5) => (Some((0.0, 1.0)), Some(0.0)),
    _ => (None, None),
  }
}
