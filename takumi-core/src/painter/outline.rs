//! A box's `outline`, painted after Blink's
//! [`OutlinePainter`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/paint/outline_painter.cc).

use super::{
  BoxBorderPainter, BoxPainter, FillShape, LayerBounds, LineItem, PaintDevice, PaintRole,
  StrokeStyle, border::StyledLine,
};
use crate::{
  geometry::{PathBuilder, PathCommand, Point, Rect, Size},
  layout::{
    border::BorderProperties,
    contoured_rect::append_inset_contour,
    decoration::{BoxOutline, FocusRing, OutlineGeometry},
    inline::{
      ElementOutlineRects, InlineOutlineRect, RightAngleContour, RightAnglePath, right_angle_region,
    },
    outline::OutlineRects,
  },
  style::{Affine, BorderStyle, Color, FillRule, Sides, SpacePair, Superellipse},
};

/// A box's outline, held until the box's content has painted, as CSS 2 Appendix E orders them.
#[derive(Debug, Clone)]
pub struct PendingOutline {
  outline: BoxOutline,
  origin: Point<f32>,
  /// The pixel-snapped rects a focus ring encloses (left, top, right, bottom), relative to the
  /// snapped border box at `origin`, the empty ones left out.
  rects: Vec<[f32; 4]>,
}

impl PendingOutline {
  /// Paints the outline around the border box: a ring grown by `outline-offset + outline-width`,
  /// or a focus ring around its rects.
  pub fn paint(&self, device: &mut dyn PaintDevice) {
    match self.outline {
      BoxOutline::Lines(geometry) => geometry.paint(self.origin, device),
      BoxOutline::FocusRing { ring, radius } if !self.rects.is_empty() => ring.paint(
        &self.rects,
        radius,
        Affine::translation(self.origin.x, self.origin.y),
        device,
      ),
      BoxOutline::FocusRing { .. } => {}
    }
  }
}

impl OutlineGeometry {
  /// Paints the ring around the border box at `origin`.
  fn paint(self, origin: Point<f32>, device: &mut dyn PaintDevice) {
    let OutlineGeometry { border, size, grow } = self;

    device.set_role(PaintRole::Outline);
    BoxBorderPainter::new(&border, size).paint(
      Point {
        x: origin.x - grow,
        y: origin.y - grow,
      },
      device,
    );
  }
}

impl FocusRing {
  /// Blink's `PaintFocusRing`: the outer ring, then the inner ring over it, around the
  /// pixel-snapped `rects` (left, top, right, bottom) that are not empty, as
  /// `OutlinePainter::PaintOutlineRects` keeps them, the first being the border box whose corners
  /// are `radius`.
  pub fn paint(
    &self,
    rects: &[[f32; 4]],
    radius: Sides<SpacePair<f32>>,
    at: Affine,
    device: &mut dyn PaintDevice,
  ) {
    let rects: Vec<[f32; 4]> = rects
      .iter()
      .copied()
      .filter(|[left, top, right, bottom]| left < right && top < bottom)
      .collect();

    if rects.is_empty() {
      return;
    }

    let inner_width = self.stroke_width / 3.0;
    // The outer ring sits past the inner one by the inner ring's width, both drawn at the outer
    // ring's width so the inner one covers the seam.
    let gap = inner_width.ceil();
    let width = inner_width * 2.0;
    let corner_radii = self.corner_radii(radius, self.offset);
    let origin_radii = self.corner_radii(radius, 0.0);

    device.set_role(PaintRole::Outline);
    for (offset, radii, color) in [
      (
        self.offset + gap,
        self.outer_corner_radii(corner_radii, gap),
        self.outer_color,
      ),
      (self.offset, corner_radii, self.inner_color),
    ] {
      self.paint_single(
        &rects,
        offset,
        (radii, origin_radii),
        &StrokeStyle::border(color, width, None),
        at,
        device,
      );
    }
  }

  /// Blink's `PaintSingleFocusRing`: strokes the outline of `rects` grown by `offset`, a rect with
  /// its corners `radii` and the rest of `origin_radii` at the border box, any other shape with
  /// its corners rounded.
  fn paint_single(
    &self,
    rects: &[[f32; 4]],
    offset: f32,
    (radii, origin_radii): (Sides<SpacePair<f32>>, Sides<SpacePair<f32>>),
    stroke: &StrokeStyle,
    at: Affine,
    device: &mut dyn PaintDevice,
  ) {
    let contours = right_angle_region(rects, offset, 0.0);

    if let [contour] = &contours[..]
      && let [top_left, _, bottom_right, _] = contour[..]
    {
      let size = Size {
        width: bottom_right.x - top_left.x,
        height: bottom_right.y - top_left.y,
      };
      let shape = if self.shape.0.iter().all(|shape| shape.is_round()) {
        FillShape::RoundedRect {
          border: BorderProperties {
            radius: radii,
            ..BorderProperties::default()
          },
          size,
          offset: top_left,
        }
      } else {
        FillShape::Path {
          commands: self.contoured_rect(top_left, size, offset, (radii, origin_radii)),
          rule: FillRule::NonZero,
        }
      };

      return device.stroke_shape(&shape, stroke, at);
    }

    let mut path = Vec::new();

    for contour in &contours {
      path.move_to((contour[0].x, contour[0].y));
      for point in &contour[1..] {
        path.line_to((point.x, point.y));
      }
      path.close();
    }

    let [first, ..] = radii.0;
    let commands = if radii.0.iter().all(|&corner| corner == first) && first.x == first.y {
      PathCommand::build_path(&path)
        .and_then(|path| path.round_corners(first.x))
        .map_or(path, |rounded| rounded.segments().collect())
    } else {
      let Some(path) = RightAnglePath::of(contours) else {
        return;
      };

      path.rounded(radii, radii)
    };

    device.stroke_shape(
      &FillShape::Path {
        commands,
        rule: FillRule::NonZero,
      },
      stroke,
      at,
    );
  }

  /// Blink's `ContouredRect` with its corners `radii` following the element's `corner-shape`, the
  /// rect at `top_left` inset by `offset` being its origin with corners `origin_radii`.
  fn contoured_rect(
    &self,
    top_left: Point<f32>,
    size: Size<f32>,
    offset: f32,
    (radii, origin_radii): (Sides<SpacePair<f32>>, Sides<SpacePair<f32>>),
  ) -> Vec<PathCommand> {
    let curvatures = self.shape.0.map(Superellipse::exponent);
    let mut path = Vec::new();

    append_inset_contour(
      Point {
        x: top_left.x + offset,
        y: top_left.y + offset,
      },
      Size {
        width: size.width - 2.0 * offset,
        height: size.height - 2.0 * offset,
      },
      &origin_radii,
      curvatures,
      (
        Rect {
          left: top_left.x,
          top: top_left.y,
          right: top_left.x + size.width,
          bottom: top_left.y + size.height,
        },
        &radii,
      ),
      &mut path,
    );
    path
  }
}

impl BoxPainter<'_> {
  /// The outline of the box with its border box at `origin`, enclosing `rects` in border-box
  /// space, or `None` when it paints none. Blink's `PaintOutlineRects` pixel-snaps the rects where
  /// they sit and drops the empty ones before it draws a focus ring.
  pub fn pending_outline(
    &self,
    origin: Point<f32>,
    rects: &OutlineRects,
  ) -> Option<PendingOutline> {
    let outline = self.outline()?;
    let rects = match outline {
      BoxOutline::Lines(_) => Vec::new(),
      BoxOutline::FocusRing { .. } => rects
        .rects()
        .iter()
        .map(|&rect| self.snapped.snap_rect(rect))
        .filter(|(_, size)| size.width > 0.0 && size.height > 0.0)
        .map(|(offset, size)| {
          [
            offset.x,
            offset.y,
            offset.x + size.width,
            offset.y + size.height,
          ]
        })
        .collect(),
    };

    Some(PendingOutline {
      outline,
      origin: origin + self.snapped.offset(),
      rects,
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
        keep(LineItem::spanning(
          rect.y + rect.height / 2.0,
          rect.y,
          rect.y + rect.height,
        ))
      })
      .collect();

    for element in ElementOutlineRects::of(&rects) {
      element.paint(self.block_origin(origin), device);
    }
  }
}

impl ElementOutlineRects {
  /// Paints the element's outline, as Blink's `PaintFocusRing`, `PaintSingleRectOutline` or
  /// `ComplexOutlinePainter`.
  pub fn paint(&self, origin: Point<f32>, device: &mut dyn PaintDevice) {
    let outline = self.outline();

    if let Some(ring) = outline.focus_ring {
      let rects = self.snapped_rects();
      let [left, top, right, bottom] = rects[0];
      let radius = ring.fitted_radius(
        self.radius(),
        Size {
          width: right - left,
          height: bottom - top,
        },
      );

      return ring.paint(
        &rects,
        radius,
        Affine::translation(origin.x, origin.y),
        device,
      );
    }

    let (width, offset) = outline.painted();

    if width <= 0.0 {
      return;
    }

    if let Some(rect) = self.lone_rect() {
      let [left, top, right, bottom] = rect.pixel_snapped();
      let geometry = OutlineGeometry::ring(
        Size {
          width: right - left,
          height: bottom - top,
        },
        offset,
        BorderProperties {
          width: Sides([width; 4]).into(),
          color: Sides([outline.color; 4]).into(),
          style: Sides([outline.style; 4]).into(),
          radius: rect.radius,
          ..BorderProperties::default()
        },
      );
      let origin = Point {
        x: origin.x + left,
        y: origin.y + top,
      };

      return geometry.paint(origin, device);
    }

    let Some(outer) = self.right_angle_path(offset, width) else {
      return;
    };
    let painter = ComplexOutline::new(
      outer,
      width,
      offset,
      outline.style,
      outline.color,
      self.rounded_radius(),
    );

    device.set_role(PaintRole::Outline);
    painter.paint(Affine::translation(origin.x, origin.y), device);
  }
}

/// Blink's `ComplexOutlinePainter`, for an outline around several rects. Follows Blink under the
/// notice in LICENSE-CHROMIUM.
struct ComplexOutline {
  /// The contours of the outline's outer edge.
  outer: RightAnglePath,
  width: f32,
  offset: f32,
  style: BorderStyle,
  color: Color,
  /// The element's corner radii, when it has any.
  radius: Option<Sides<SpacePair<f32>>>,
}

impl ComplexOutline {
  fn new(
    outer: RightAnglePath,
    width: f32,
    offset: f32,
    style: BorderStyle,
    color: Color,
    radius: Option<Sides<SpacePair<f32>>>,
  ) -> Self {
    let (style, color) = match style {
      BorderStyle::Double if width <= 2.0 => (BorderStyle::Solid, color),
      BorderStyle::Groove | BorderStyle::Ridge if width == 1.0 => (
        BorderStyle::Solid,
        color.lerp_premultiplied(color.dark(), 0.5),
      ),
      style => (style, color),
    };
    Self {
      outer,
      width,
      offset,
      style,
      color,
      radius,
    }
  }

  /// Blink's `ComputeRadii`: the element's radii grown to `outset` past the outline's offset.
  fn radii(&self, radius: Sides<SpacePair<f32>>, outset: f32) -> Sides<SpacePair<f32>> {
    let mut border = BorderProperties {
      radius,
      ..BorderProperties::default()
    };

    border.expand_by(Sides::from(self.offset + outset).into());
    border.radius
  }

  /// `path` as a path, its corners rounded, when the element has radii, by the radii grown to
  /// `convex` on its convex corners and to `concave` on its concave ones. A path shrunk to nothing
  /// draws nothing.
  fn path(&self, path: Option<&RightAnglePath>, convex: f32, concave: f32) -> Vec<PathCommand> {
    match (path, self.radius) {
      (None, _) => Vec::new(),
      (Some(path), Some(radius)) => {
        path.rounded(self.radii(radius, convex), self.radii(radius, concave))
      }
      (Some(path), None) => path.path(),
    }
  }

  /// Blink's `MakeClipOutPath`: everything around `path` inside the outline's bounds, keeping the
  /// areas its crossing edges wind the other way.
  fn clip_out(&self, mut path: Vec<PathCommand>) -> FillShape {
    let (low, high) = self.outer.bounds();

    path.move_to((low.x, low.y));
    path.line_to((low.x, high.y));
    path.line_to((high.x, high.y));
    path.line_to((high.x, low.y));
    path.close();
    FillShape::Path {
      commands: path,
      rule: FillRule::NonZero,
    }
  }

  /// Fills the rect around the outline, which the open clips cut to shape.
  fn fill_bounds(&self, color: Color, at: Affine, device: &mut dyn PaintDevice) {
    let (low, high) = self.outer.bounds();

    device.fill_shape(
      &FillShape::Rect(Size {
        width: high.x - low.x,
        height: high.y - low.y,
      }),
      color,
      at * Affine::translation(low.x, low.y),
    );
  }

  /// Blink's `CenterPath`: the contour down the outline's middle, a pixel nearer the outer edge
  /// when `prefer_outer` and the width is odd.
  fn center(&self, prefer_outer: bool) -> (Option<RightAnglePath>, f32) {
    let width = self.width as i32;
    let from_inner = if prefer_outer {
      width / 2
    } else {
      (width + 1) / 2
    } as f32;

    (self.outer.shrunk(self.width - from_inner), from_inner)
  }

  /// The width a 3D or dashed edge strokes at: an odd width grows by two to fill the clip.
  fn stroke_width(&self, dashed: bool) -> f32 {
    if self.width as i32 % 2 == 1 && dashed {
      self.width + 2.0
    } else {
      self.width
    }
  }

  fn paint(&self, at: Affine, device: &mut dyn PaintDevice) {
    let mut color = self.color;
    let alpha_layer =
      color.0[3] < u8::MAX && !matches!(self.style, BorderStyle::Solid | BorderStyle::Double);

    if alpha_layer {
      let (low, high) = self.outer.bounds();

      device.begin_layer(
        f32::from(color.0[3]) / f32::from(u8::MAX),
        Some(LayerBounds {
          size: Size {
            width: high.x - low.x,
            height: high.y - low.y,
          },
          transform: at * Affine::translation(low.x, low.y),
        }),
      );
      color.0[3] = u8::MAX;
    }

    let inner = self.outer.shrunk(self.width);

    device.push_clip(
      &FillShape::Path {
        commands: self.path(Some(&self.outer), self.width, 0.0),
        rule: FillRule::NonZero,
      },
      at,
    );
    device.push_clip(
      &self.clip_out(self.path(inner.as_ref(), 0.0, self.width)),
      at,
    );

    match self.style {
      BorderStyle::Double => {
        let third = (self.width / 3.0).round();
        let inner_third = self.outer.shrunk(self.width - third);
        let outer_third = self.outer.shrunk(third);

        device.fill_shape(
          &FillShape::Path {
            commands: self.path(inner_third.as_ref(), third, self.width - third),
            rule: FillRule::NonZero,
          },
          color,
          at,
        );
        device.push_clip(
          &self.clip_out(self.path(outer_third.as_ref(), self.width - third, third)),
          at,
        );
        self.fill_bounds(color, at, device);
        device.pop_clip();
      }
      BorderStyle::Dotted | BorderStyle::Dashed => self.paint_dotted_or_dashed(color, at, device),
      BorderStyle::Groove | BorderStyle::Ridge => {
        let groove = self.style == BorderStyle::Groove;
        let (center, from_inner) = self.center(false);

        self.paint_inset_or_outset(groove, color, at, device);
        device.push_clip(
          &FillShape::Path {
            commands: self.path(center.as_ref(), from_inner, from_inner),
            rule: FillRule::NonZero,
          },
          at,
        );
        self.paint_top_left_or_bottom_right(!groove, color.dark(), at, device);

        let odd = self.width as i32 % 2 == 1;

        if odd {
          let (center, from_inner) = self.center(true);

          device.push_clip(
            &FillShape::Path {
              commands: self.path(center.as_ref(), from_inner, from_inner),
              rule: FillRule::NonZero,
            },
            at,
          );
        }
        self.paint_top_left_or_bottom_right(groove, color, at, device);
        if odd {
          device.pop_clip();
        }
        device.pop_clip();
      }
      BorderStyle::Inset | BorderStyle::Outset => {
        self.paint_inset_or_outset(self.style == BorderStyle::Inset, color, at, device);
      }
      _ => self.fill_bounds(color, at, device),
    }

    device.pop_clip();
    device.pop_clip();
    if alpha_layer {
      device.end_layer();
    }
  }

  /// Blink's `PaintDottedOrDashedOutline`: a rounded outline strokes its whole centre path, and a
  /// square one each edge on its own so its corners take whole dots or dashes.
  fn paint_dotted_or_dashed(&self, color: Color, at: Affine, device: &mut dyn PaintDevice) {
    let dashed = self.style == BorderStyle::Dashed || self.width <= 3.0;
    let thickness = self.stroke_width(dashed);
    let (center, from_inner) = self.center(false);

    if self.radius.is_some() {
      let path = self.path(center.as_ref(), from_inner, from_inner);
      let length = path_length(&path).trunc();

      device.stroke_shape(
        &FillShape::Path {
          commands: path,
          rule: FillRule::NonZero,
        },
        &StrokeStyle::border(
          color,
          thickness,
          self.style.dash_pattern(self.width, length, true),
        ),
        at,
      );
      return;
    }

    for (start, end) in center
      .iter()
      .flat_map(RightAnglePath::contours)
      .flat_map(RightAngleContour::lines)
    {
      self
        .straight_edge(start, end, thickness, self.style, color)
        .paint(at, device);
    }
  }

  /// Blink's `PaintInsetOrOutsetOutline`: the lit edges in the colour, the shaded ones darker.
  fn paint_inset_or_outset(
    &self,
    inset: bool,
    color: Color,
    at: Affine,
    device: &mut dyn PaintDevice,
  ) {
    self.paint_top_left_or_bottom_right(!inset, color, at, device);
    self.paint_top_left_or_bottom_right(inset, color.dark(), at, device);
  }

  /// Blink's `PaintTopLeftOrBottomRight`: strokes the top and left edges, or the bottom and right
  /// ones, each clipped to its mitres.
  fn paint_top_left_or_bottom_right(
    &self,
    top_left: bool,
    color: Color,
    at: Affine,
    device: &mut dyn PaintDevice,
  ) {
    let thickness = self.stroke_width(true);
    let (center, from_inner) = self.center(false);
    // Blink's `RoundedEdgePathIterator` hands out the centre's edges one after another, across
    // its contours, as the outer path's lines ask for them.
    let mut rounded_edges = self.radius.map(|radius| {
      let radii = self.radii(radius, from_inner);

      center
        .iter()
        .flat_map(RightAnglePath::contours)
        .flat_map(move |contour| {
          contour.rounded_edges(radii, radii, ((self.width as i32 + 1) / 2) as f32)
        })
    });
    let contours = if rounded_edges.is_some() {
      Some(&self.outer)
    } else {
      center.as_ref()
    };

    for contour in contours.iter().flat_map(|path| path.contours()) {
      let lines: Vec<_> = contour.lines().collect();
      let count = lines.len();

      for (index, &(start, end)) in lines.iter().enumerate() {
        let rounded_edge = rounded_edges.as_mut().map(Iterator::next);
        let is_top_or_left = start.x < end.x || start.y > end.y;

        if is_top_or_left != top_left {
          continue;
        }

        let previous = lines[(index + count - 1) % count].0;
        let next = lines[(index + 1) % count].1;

        device.push_aliased_clip(&self.miter_clip(previous, start, end, next), at);
        match rounded_edge {
          Some(edge) => device.stroke_shape(
            &FillShape::Path {
              commands: edge.unwrap_or_default(),
              rule: FillRule::NonZero,
            },
            &StrokeStyle::border(color, thickness, None),
            at,
          ),
          None => {
            self
              .straight_edge(start, end, thickness, BorderStyle::Solid, color)
              .paint(at, device);
          }
        }
        device.pop_clip();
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
    let (low, high) = self.outer.bounds();
    let slope = |first: Point<f32>, corner: Point<f32>, third: Point<f32>| {
      let same = if first.x == corner.x {
        (third.x > corner.x) == (corner.y > first.y)
      } else {
        (third.y > corner.y) == (corner.x > first.x)
      };

      if same { 1.0 } else { -1.0 }
    };
    let (start_slope, end_slope) = (slope(previous, start, end), slope(start, end, next));
    let mut commands = Vec::with_capacity(10);

    commands.move_to((start.x + start_slope * (start.y - low.y), low.y));
    commands.line_to((end.x + end_slope * (end.y - low.y), low.y));
    commands.line_to((end.x - end_slope * (high.y - end.y), high.y));
    commands.line_to((start.x - start_slope * (high.y - start.y), high.y));
    commands.close();

    // Otherwise the quadrilateral crosses itself and the vertical edge lies outside it, so the
    // clip is everything else, as Skia's inverse winding makes it.
    if start_slope != end_slope && start.x == end.x {
      let reach = (high.x - low.x) + (high.y - low.y);

      commands.move_to((low.x - reach, low.y - reach));
      commands.line_to((high.x + reach, low.y - reach));
      commands.line_to((high.x + reach, high.y + reach));
      commands.line_to((low.x - reach, high.y + reach));
      commands.close();

      return FillShape::Path {
        commands,
        rule: FillRule::EvenOdd,
      };
    }
    FillShape::Path {
      commands,
      rule: FillRule::NonZero,
    }
  }

  /// Blink's `PaintStraightEdge`: the edge, run on at both ends to cover its corners, on whole
  /// pixels, as `DrawLineWithStyle` draws a box side.
  fn straight_edge(
    &self,
    start: Point<f32>,
    end: Point<f32>,
    thickness: f32,
    style: BorderStyle,
    color: Color,
  ) -> StyledLine {
    let (start, end) = if start.x > end.x || start.y > end.y {
      (end, start)
    } else {
      (start, end)
    };
    let joint = ((self.width as i32 + 1) / 2) as f32;
    let horizontal = start.y == end.y;
    let run_on = |point: Point<f32>, by: f32| Point {
      x: (point.x + if horizontal { by } else { 0.0 }).round(),
      y: (point.y + if horizontal { 0.0 } else { by }).round(),
    };
    let (start, end) = (run_on(start, -joint), run_on(end, joint));
    let half_pixel = if thickness.round() as i32 % 2 == 1 {
      0.5
    } else {
      0.0
    };
    let shift = |point: Point<f32>| Point {
      x: point.x + if horizontal { 0.0 } else { half_pixel },
      y: point.y + if horizontal { half_pixel } else { 0.0 },
    };

    StyledLine::box_side(shift(start), shift(end), thickness, style, color)
  }
}

/// The length of a path of lines and cubics, each cubic measured over sixteen chords.
pub(super) fn path_length(path: &[PathCommand]) -> f32 {
  let (mut length, mut current, mut start) = (0.0, Point::ZERO, Point::ZERO);
  let distance = |a: Point<f32>, b: Point<f32>| ((b.x - a.x).powi(2) + (b.y - a.y).powi(2)).sqrt();

  for command in path {
    match *command {
      PathCommand::MoveTo(point) => {
        current = point;
        start = point;
      }
      PathCommand::LineTo(point) => {
        length += distance(current, point);
        current = point;
      }
      PathCommand::QuadTo(control, point) => {
        let lift = |from: Point<f32>| Point {
          x: from.x + (control.x - from.x) * 2.0 / 3.0,
          y: from.y + (control.y - from.y) * 2.0 / 3.0,
        };

        length += bezier_length(current, lift(current), lift(point), point);
        current = point;
      }
      PathCommand::CubicTo(first, second, point) => {
        length += bezier_length(current, first, second, point);
        current = point;
      }
      PathCommand::Close => {
        length += distance(current, start);
        current = start;
      }
    }
  }
  length
}

fn bezier_length(from: Point<f32>, first: Point<f32>, second: Point<f32>, to: Point<f32>) -> f32 {
  const CHORDS: usize = 16;

  let point_at = |t: f32| {
    let inverse = 1.0 - t;
    let (a, b, c, d) = (
      inverse * inverse * inverse,
      3.0 * inverse * inverse * t,
      3.0 * inverse * t * t,
      t * t * t,
    );

    Point {
      x: a * from.x + b * first.x + c * second.x + d * to.x,
      y: a * from.y + b * first.y + c * second.y + d * to.y,
    }
  };
  let mut previous = from;

  (1..=CHORDS)
    .map(|step| {
      let point = point_at(step as f32 / CHORDS as f32);
      let chord = ((point.x - previous.x).powi(2) + (point.y - previous.y).powi(2)).sqrt();

      previous = point;
      chord
    })
    .sum()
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
