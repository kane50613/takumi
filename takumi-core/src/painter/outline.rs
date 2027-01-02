//! A box's `outline`, painted after Blink's
//! [`OutlinePainter`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/paint/outline_painter.cc).

use super::{
  BoxBorderPainter, BoxPainter, FillShape, LayerBounds, LineItem, PaintDevice, PaintRole,
  StrokeStyle, box_side::StyledLine,
};
use crate::{
  geometry::{PathCommand, Point, Rect, Size},
  layout::{
    border::BorderProperties,
    decoration::OutlineGeometry,
    inline::{ElementOutlineRects, InlineOutlineRect, RightAngleContour, RightAnglePath},
  },
  style::{
    AbsoluteColor, Affine, BorderStyle, Color, ColorSpace, FillRule, HueDirection, Sides, SpacePair,
  },
};

/// A box's outline, held until the box's content has painted, as CSS 2 Appendix E orders them.
#[derive(Debug, Clone, Copy)]
pub struct PendingOutline {
  outline: OutlineGeometry,
  origin: Point<f32>,
}

impl PendingOutline {
  /// Paints the outline as a ring around the border box, grown by
  /// `outline-offset + outline-width`.
  pub fn paint(&self, device: &mut dyn PaintDevice) {
    let OutlineGeometry { border, size, grow } = self.outline;

    device.set_role(PaintRole::Outline);
    BoxBorderPainter::new(&border, size).paint(
      Point {
        x: self.origin.x - grow,
        y: self.origin.y - grow,
      },
      device,
    );
  }
}

impl BoxPainter<'_> {
  /// The outline of the box with its border box at `origin`, or `None` when it paints none.
  pub fn pending_outline(&self, origin: Point<f32>) -> Option<PendingOutline> {
    Some(PendingOutline {
      outline: self.outline()?,
      origin: origin + self.snapped.offset(),
    })
  }
}

/// The outlines of the elements in a box's inline content, which Blink paints in the box's outline
/// phase, after every atomic inline among them.
pub struct InlineOutlines {
  rects: Vec<InlineOutlineRect>,
  /// Where the block's border box sits in the box that paints them.
  origin: Point<f32>,
}

impl InlineOutlines {
  /// The outlines of `rects`, grouped by element in paint order, or `None` for no rect.
  pub(crate) fn new(rects: Vec<InlineOutlineRect>, origin: Point<f32>) -> Option<Self> {
    (!rects.is_empty()).then_some(Self { rects, origin })
  }

  /// Where the block's border box sits when the box painting the outlines is at `origin`.
  pub fn block_origin(&self, origin: Point<f32>) -> Point<f32> {
    origin + self.origin
  }

  /// The transform placing the block's border box, given the painting box's `transform`.
  pub fn block_transform(&self, transform: Affine) -> Affine {
    transform * Affine::translation(self.origin.x, self.origin.y)
  }

  /// Paints the outline of each element on the lines `keep` accepts, each rect an item of the
  /// block's border box, the painting box at `origin`.
  pub fn paint(
    &self,
    origin: Point<f32>,
    keep: impl Fn(LineItem) -> bool,
    device: &mut dyn PaintDevice,
  ) {
    let rects: Vec<_> = self
      .rects
      .iter()
      .copied()
      .filter(|rect| {
        let Rect { top, bottom, .. } = rect.rect;

        keep(LineItem::spanning((top + bottom) / 2.0, top, bottom))
      })
      .collect();

    for element in ElementOutlineRects::of(&rects) {
      element.paint(self.block_origin(origin), device);
    }
  }
}

impl ElementOutlineRects {
  /// Paints the element's outline, as Blink's `PaintSingleRectOutline` or `ComplexOutlinePainter`.
  pub fn paint(&self, origin: Point<f32>, device: &mut dyn PaintDevice) {
    let outline = self.outline();
    let (width, offset) = outline.painted();

    if width <= 0.0 {
      return;
    }

    if let Some(rect) = self.lone_rect() {
      let snapped = rect.pixel_snapped();
      let geometry = OutlineGeometry::ring(
        snapped.size(),
        offset,
        BorderProperties {
          width: Sides([width; 4]).into(),
          color: Sides([outline.color; 4]).into(),
          style: Sides([outline.style; 4]).into(),
          radius: rect.radius,
          ..BorderProperties::default()
        },
      );

      return PendingOutline {
        outline: geometry,
        origin: origin + snapped.top_left(),
      }
      .paint(device);
    }

    let Some(outer) = self.right_angle_path(offset, width) else {
      return;
    };
    let (style, color) = match outline.style {
      BorderStyle::Double if width <= 2.0 => (BorderStyle::Solid, outline.color),
      BorderStyle::Groove | BorderStyle::Ridge if width == 1.0 => (
        BorderStyle::Solid,
        AbsoluteColor::interpolate(
          ColorSpace::Srgb,
          HueDirection::Shorter,
          outline.color,
          outline.color.dark(),
          0.5,
        ),
      ),
      style => (style, outline.color),
    };
    let (low, high) = outer.bounds();

    device.set_role(PaintRole::Outline);
    ComplexOutline {
      outer,
      bounds: Rect {
        left: low.x,
        top: low.y,
        right: high.x,
        bottom: high.y,
      },
      width,
      half: ((width as i32 + 1) / 2) as f32,
      offset,
      style,
      radius: self.rounded_radius(),
      at: Affine::translation(origin.x, origin.y),
      device,
    }
    .paint(color);
  }
}

/// Blink's `ComplexOutlinePainter`, for an outline around several rects. Follows Blink under the
/// notice in LICENSE-CHROMIUM.
struct ComplexOutline<'d> {
  /// The contours of the outline's outer edge.
  outer: RightAnglePath,
  bounds: Rect<f32>,
  width: f32,
  /// How far the contour down the outline's middle lies from its inner edge.
  half: f32,
  offset: f32,
  style: BorderStyle,
  /// The element's corner radii, when it has any.
  radius: Option<Sides<SpacePair<f32>>>,
  at: Affine,
  device: &'d mut dyn PaintDevice,
}

impl ComplexOutline<'_> {
  /// Blink's `ComputeRadii`: the element's radii grown to `outset` past the outline's offset.
  fn radii(&self, radius: Sides<SpacePair<f32>>, outset: f32) -> Sides<SpacePair<f32>> {
    let mut border = BorderProperties {
      radius,
      ..BorderProperties::default()
    };

    border.expand_by(Sides::from(self.offset + outset).into());
    border.radius
  }

  /// The contour `from_inner` out from the outline's inner edge, its corners rounded, when the
  /// element has radii, by the radii grown to `from_inner` on its convex corners and to `concave`
  /// on its concave ones. A contour shrunk to nothing draws nothing.
  fn contour(&self, from_inner: f32, concave: f32) -> Vec<PathCommand> {
    let Some(path) = self.outer.shrunk(self.width - from_inner) else {
      return Vec::new();
    };

    match self.radius {
      Some(radius) => path.rounded(self.radii(radius, from_inner), self.radii(radius, concave)),
      None => path.path(),
    }
  }

  /// The area inside the contour `from_inner` out from the inner edge.
  fn inside(&self, from_inner: f32) -> FillShape {
    nonzero(self.contour(from_inner, self.width - from_inner))
  }

  /// Blink's `MakeClipOutPath`: everything around that contour inside the outline's bounds,
  /// keeping the areas its crossing edges wind the other way.
  fn outside(&self, from_inner: f32) -> FillShape {
    let Rect {
      left,
      top,
      right,
      bottom,
    } = self.bounds;
    let mut commands = self.contour(from_inner, self.width - from_inner);

    commands.extend(
      FillShape::polygons([[
        Point::new(left, top),
        Point::new(left, bottom),
        Point::new(right, bottom),
        Point::new(right, top),
      ]])
      .to_commands(),
    );
    nonzero(commands)
  }

  /// The outline's bounds, as a size and where they sit.
  fn placed_bounds(&self) -> (Size<f32>, Affine) {
    let Rect { left, top, .. } = self.bounds;

    (
      Size::new(self.bounds.width(), self.bounds.height()),
      self.at * Affine::translation(left, top),
    )
  }

  /// Fills the rect around the outline, which the open clips cut to shape.
  fn fill_bounds(&mut self, color: AbsoluteColor) {
    let (size, at) = self.placed_bounds();

    self
      .device
      .fill_shape(&FillShape::Rect(size), color.to_rgba8(), at);
  }

  fn has_odd_width(&self) -> bool {
    self.width as i32 % 2 == 1
  }

  fn paint(&mut self, mut color: AbsoluteColor) {
    let layered =
      !color.is_opaque() && !matches!(self.style, BorderStyle::Solid | BorderStyle::Double);

    if layered {
      let (size, transform) = self.placed_bounds();

      self
        .device
        .begin_layer(color.alpha(), Some(LayerBounds { size, transform }));
      color = color.opaque();
    }
    self.device.push_clip(&self.inside(self.width), self.at);
    self.device.push_clip(&self.outside(0.0), self.at);

    match self.style {
      BorderStyle::Double => {
        let third = (self.width / 3.0).round();

        self
          .device
          .fill_shape(&self.inside(third), color.to_rgba8(), self.at);
        self
          .device
          .push_clip(&self.outside(self.width - third), self.at);
        self.fill_bounds(color);
        self.device.pop_clip();
      }
      BorderStyle::Dotted | BorderStyle::Dashed => self.paint_dotted_or_dashed(color.to_rgba8()),
      BorderStyle::Groove | BorderStyle::Ridge => {
        let groove = self.style == BorderStyle::Groove;

        self.paint_inset_or_outset(groove, color);
        self
          .device
          .push_clip(&nonzero(self.contour(self.half, self.half)), self.at);
        self.paint_top_left_or_bottom_right(!groove, color.dark());
        // Blink's `CenterPath`: the lit half of an odd width gives its middle pixel away.
        if self.has_odd_width() {
          let nearer = self.half - 1.0;

          self
            .device
            .push_clip(&nonzero(self.contour(nearer, nearer)), self.at);
        }
        self.paint_top_left_or_bottom_right(groove, color);
        if self.has_odd_width() {
          self.device.pop_clip();
        }
        self.device.pop_clip();
      }
      BorderStyle::Inset | BorderStyle::Outset => {
        self.paint_inset_or_outset(self.style == BorderStyle::Inset, color);
      }
      _ => self.fill_bounds(color),
    }

    self.device.pop_clip();
    self.device.pop_clip();
    if layered {
      self.device.end_layer();
    }
  }

  /// Blink's `PaintDottedOrDashedOutline`: a rounded outline strokes its whole centre path, and a
  /// square one each edge on its own so its corners take whole dots or dashes.
  fn paint_dotted_or_dashed(&mut self, color: Color) {
    let thickness =
      if self.has_odd_width() && (self.style == BorderStyle::Dashed || self.width <= 3.0) {
        self.width + 2.0
      } else {
        self.width
      };

    if self.radius.is_some() {
      let path = self.contour(self.half, self.half);
      let length = path_length(&path).trunc();
      let dash = self.style.dash_pattern(self.width, length, true);

      return self.device.stroke_shape(
        &nonzero(path),
        &StrokeStyle::border(color, thickness, dash),
        self.at,
      );
    }

    let center = self.outer.shrunk(self.width - self.half);

    for (start, end) in center
      .iter()
      .flat_map(RightAnglePath::contours)
      .flat_map(RightAngleContour::lines)
    {
      self.paint_straight_edge(start, end, thickness, self.style, color);
    }
  }

  /// Blink's `PaintInsetOrOutsetOutline`: the lit edges in the colour, the shaded ones darker.
  fn paint_inset_or_outset(&mut self, inset: bool, color: AbsoluteColor) {
    self.paint_top_left_or_bottom_right(!inset, color);
    self.paint_top_left_or_bottom_right(inset, color.dark());
  }

  /// Blink's `PaintTopLeftOrBottomRight`: strokes the top and left edges, or the bottom and right
  /// ones, each clipped to its mitres.
  fn paint_top_left_or_bottom_right(&mut self, top_left: bool, color: AbsoluteColor) {
    let color = color.to_rgba8();
    // An odd width grows by two to fill the clip.
    let thickness = if self.has_odd_width() {
      self.width + 2.0
    } else {
      self.width
    };
    let center = self.outer.shrunk(self.width - self.half);
    let half = self.half;
    // Blink's `RoundedEdgePathIterator` hands out the centre's edges one after another, across
    // its contours, as the outer path's lines ask for them.
    let mut rounded_edges = self.radius.map(|radius| {
      let radii = self.radii(radius, half);

      center
        .iter()
        .flat_map(RightAnglePath::contours)
        .flat_map(move |contour| contour.rounded_edges(radii, radii, half))
    });
    let edges: Vec<Vec<_>> = if rounded_edges.is_some() {
      Some(&self.outer)
    } else {
      center.as_ref()
    }
    .into_iter()
    .flat_map(RightAnglePath::contours)
    .map(|contour| contour.lines().collect())
    .collect();

    for lines in edges {
      let count = lines.len();

      for (index, &(start, end)) in lines.iter().enumerate() {
        let rounded_edge = rounded_edges.as_mut().map(Iterator::next);

        if (start.x < end.x || start.y > end.y) != top_left {
          continue;
        }

        let (previous, _) = lines[(index + count - 1) % count];
        let (_, next) = lines[(index + 1) % count];

        self
          .device
          .push_aliased_clip(&self.miter_clip(previous, start, end, next), self.at);
        match rounded_edge {
          Some(edge) => self.device.stroke_shape(
            &nonzero(edge.unwrap_or_default()),
            &StrokeStyle::border(color, thickness, None),
            self.at,
          ),
          None => self.paint_straight_edge(start, end, thickness, BorderStyle::Solid, color),
        }
        self.device.pop_clip();
      }
    }
  }

  /// Blink's `MiterClipPath`: the area between the 45° mitres at an edge's ends, across the
  /// outline's bounds.
  fn miter_clip(
    &self,
    previous: Point<f32>,
    start: Point<f32>,
    end: Point<f32>,
    next: Point<f32>,
  ) -> FillShape {
    let Rect {
      left,
      top,
      right,
      bottom,
    } = self.bounds;
    let slope = |first: Point<f32>, corner: Point<f32>, third: Point<f32>| {
      let same = if first.x == corner.x {
        (third.x > corner.x) == (corner.y > first.y)
      } else {
        (third.y > corner.y) == (corner.x > first.x)
      };

      if same { 1.0 } else { -1.0 }
    };
    let (start_slope, end_slope) = (slope(previous, start, end), slope(start, end, next));
    let quad = [
      Point::new(start.x + start_slope * (start.y - top), top),
      Point::new(end.x + end_slope * (end.y - top), top),
      Point::new(end.x - end_slope * (bottom - end.y), bottom),
      Point::new(start.x - start_slope * (bottom - start.y), bottom),
    ];

    if start_slope == end_slope || start.x != end.x {
      return FillShape::polygons([quad]);
    }

    // The quadrilateral crosses itself and the vertical edge lies outside it, so the clip is
    // everything else, as Skia's inverse winding makes it.
    let reach = self.bounds.width() + self.bounds.height();
    let around = [
      Point::new(left - reach, top - reach),
      Point::new(right + reach, top - reach),
      Point::new(right + reach, bottom + reach),
      Point::new(left - reach, bottom + reach),
    ];

    FillShape::Path {
      commands: FillShape::polygons([quad, around]).to_commands(),
      rule: FillRule::EvenOdd,
    }
  }

  /// Blink's `PaintStraightEdge`: the edge, run on at both ends to cover its corners, on whole
  /// pixels, as `DrawLineWithStyle` draws a box side.
  fn paint_straight_edge(
    &mut self,
    start: Point<f32>,
    end: Point<f32>,
    thickness: f32,
    style: BorderStyle,
    color: Color,
  ) {
    let along = (end - start).scale(1.0 / start.distance(end));
    let run_on = along.scale(self.half);
    let half_pixel = if thickness.round() as i32 % 2 == 1 {
      0.5
    } else {
      0.0
    };
    let across = Point::new(along.y.abs(), along.x.abs()).scale(half_pixel);
    let [start, end] = [start - run_on, end + run_on].map(|point| point.map(f32::round) + across);

    StyledLine::box_side(start, end, thickness, style, color).paint(self.at, self.device);
  }
}

fn nonzero(commands: Vec<PathCommand>) -> FillShape {
  FillShape::Path {
    commands,
    rule: FillRule::NonZero,
  }
}

/// The length of a path's contours together.
pub(super) fn path_length(path: &[PathCommand]) -> f32 {
  PathCommand::build_path(path).map_or(0.0, |path| path.length())
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn a_quadratic_measures_as_its_degree_elevated_cubic() {
    let path = [
      PathCommand::MoveTo(Point::ZERO),
      PathCommand::QuadTo(Point { x: 10.0, y: 10.0 }, Point { x: 20.0, y: 0.0 }),
    ];

    assert!((path_length(&path) - 22.956).abs() < 0.05);
  }
}
