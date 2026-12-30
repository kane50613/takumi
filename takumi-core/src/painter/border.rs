//! A box's border, painted after Blink's
//! [`BoxBorderPainter`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/paint/box_border_painter.cc).

use std::array;

use smallvec::SmallVec;

use super::{
  FillShape, LayerBounds, PaintDevice, StrokeStyle, box_side::BoxSide, outline::path_length,
};
use crate::{
  geometry::{Point, Rect, Size},
  layout::{
    border::{BorderProperties, BorderSide, PaintedSide},
    contoured_rect::{
      Corner, CornerInfo, ROUND, aligned_inset_corners, has_round_curvature,
      side_clips_from_corners,
    },
    decoration::ClipBox,
  },
  sort_key::sort_by,
  style::{AbsoluteColor, Affine, BorderStyle, Color, FillRule, Sides, SpacePair},
};

// `BorderShape`, `Miter` and the side order follow Blink, under the notice in LICENSE-CHROMIUM.

/// How far a curved dashed side overstrokes its centerline, so the clips rather than the stroke
/// decide where each dash ends: Blink's `kThicknessMultiplier`.
const CURVED_DASH_OVERSTROKE: f32 = 2.2;

/// A border on a border box of `size`, ready to paint.
pub struct BoxBorderPainter<'b> {
  border: &'b BorderProperties,
  size: Size<f32>,
}

/// How one end of a side meets its neighbour, after Blink's `MiterType`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Miter {
  /// The side runs through the corner and one of the two overdraws the other.
  None,
  /// An antialiased diagonal.
  Soft,
  /// An aliased diagonal, so sides of one colour seam without a visible line.
  Hard,
}

impl<'b> BoxBorderPainter<'b> {
  /// Prepares `border` for a border box of `size`.
  pub fn new(border: &'b BorderProperties, size: Size<f32>) -> Self {
    Self { border, size }
  }

  /// Paints the border with the border box's top-left at `origin`.
  pub fn paint(&self, origin: Point<f32>, device: &mut dyn PaintDevice) {
    let Self { border, size } = *self;

    if !border.has_visible_sides() || size.width <= 0.0 || size.height <= 0.0 {
      return;
    }

    let border = BorderProperties {
      width: border.visible_side_widths(),
      ..*border
    };

    BorderShape {
      outer_radii: border.scaled_corner_radii(size),
      inner_radii: border.inset_corners(size, border.width).radius,
      border,
      size,
      at: Affine::translation(origin.x, origin.y),
      device,
    }
    .paint();
  }
}

/// A border with its sides' used widths, on its way to `device`.
struct BorderShape<'d> {
  border: BorderProperties,
  size: Size<f32>,
  /// The outer corner radii, scaled to fit the box.
  outer_radii: Sides<SpacePair<f32>>,
  /// The outer radii shrunk by the border widths, not scaled again.
  inner_radii: Sides<SpacePair<f32>>,
  at: Affine,
  device: &'d mut dyn PaintDevice,
}

impl BorderShape<'_> {
  /// Paints every side, as Blink's `BoxBorderPainter::Paint` does.
  fn paint(&mut self) {
    let mut sides: SmallVec<[PaintedSide; 4]> = self.border.painted_sides().collect();

    if sides.is_empty() || self.paint_fast_path(&sides) {
      return;
    }

    let mut clips = 0;

    if self.is_rounded() {
      self.device.push_clip(&self.inset(Rect::ZERO), self.at);
      clips += 1;
      if self.inner_renderable() && self.size.inset(self.border.width).has_area() {
        self
          .device
          .push_clip_out(&self.inset(self.border.width), self.at);
        clips += 1;
      }
    }

    // Blink's `kStylePriority` and `kSidePriority`, the later side on top.
    let priority = |side: &PaintedSide| {
      let style = match side.style {
        BorderStyle::Solid => 2,
        style if style.is_shaded() => 1,
        _ => 0,
      };

      (style, side.side.is_vertical(), side.side as usize)
    };

    sort_by(&mut sides, |a, b| {
      a.color
        .alpha()
        .total_cmp(&b.color.alpha())
        .then_with(|| priority(a).cmp(&priority(b)))
    });

    let mut completed = [true; 4];

    for side in &sides {
      completed[side.side as usize] = false;
    }
    self.paint_opacity_groups(&sides, 1.0, &mut completed);
    self.pop_clips(clips);
  }

  /// Blink's `PaintBorderFastPath`: a solid or double border of one colour on all four sides
  /// fills its rings, and a translucent square solid border of one colour fills its sides at once.
  fn paint_fast_path(&mut self, sides: &[PaintedSide]) -> bool {
    let Some(color) = self.border.has_uniform_visible_color() else {
      return false;
    };
    let style = sides[0].style;

    if sides.iter().any(|side| side.style != style)
      || !self.inner_renderable()
      || !has_round_curvature(&self.inner_radii, self.curvatures())
    {
      return false;
    }

    let painted = color.to_rgba8();

    match style {
      BorderStyle::Solid if sides.len() == 4 => {
        self.fill_ring(Rect::ZERO, self.border.width, painted);
      }
      BorderStyle::Double if sides.len() == 4 => {
        self.fill_ring(Rect::ZERO, self.stripe(1.0), painted);
        self.fill_ring(self.stripe(2.0), self.border.width, painted);
      }
      BorderStyle::Solid if !self.is_rounded() && !color.is_opaque() => {
        let quads = sides.iter().map(|side| {
          let whole = self.whole(side.side);
          let [length, _] = whole.extent();

          [
            whole.point(0.0, 0.0),
            whole.point(length, 0.0),
            whole.point(length, side.width),
            whole.point(0.0, side.width),
          ]
        });

        self
          .device
          .fill_shape(&FillShape::polygons(quads), painted, self.at);
      }
      _ => return false,
    }

    true
  }

  /// Fills the area between the edges `outer` and `inner` in from the border box.
  fn fill_ring(&mut self, outer: Rect<f32>, inner: Rect<f32>, color: Color) {
    let mut commands = self.inset(outer).to_commands();

    commands.extend(self.inset(inner).to_commands());
    self.device.fill_shape(
      &FillShape::Path {
        commands,
        rule: FillRule::EvenOdd,
      },
      color,
      self.at,
    );
  }

  /// Paints the most opaque of `sides`, sorted by alpha, over the rest inside ancestor layers
  /// `opacity` opaque, and marks each one `completed`.
  fn paint_opacity_groups(
    &mut self,
    sides: &[PaintedSide],
    opacity: f32,
    completed: &mut [bool; 4],
  ) {
    let Some(last) = sides.last() else {
      return;
    };
    let alpha = last.color.alpha();
    let (rest, group) = sides.split_at(sides.partition_point(|side| side.color.alpha() < alpha));
    let meet = group
      .iter()
      .any(|side| side.side.is_vertical() != last.side.is_vertical());
    let layered = alpha != 1.0 && (meet || !rest.is_empty());

    if layered {
      self.device.begin_layer(
        alpha / opacity,
        Some(LayerBounds {
          size: self.size,
          transform: self.at,
        }),
      );
    }

    let opacity = if layered { alpha } else { opacity };

    self.paint_opacity_groups(rest, opacity, completed);
    for &side in group {
      self.paint_side(side, side.color.with_alpha(alpha / opacity), completed);
      completed[side.side as usize] = true;
    }

    if layered {
      self.device.end_layer();
    }
  }

  /// Paints one side in `color`, as Blink's `PaintOneBorderSide` does, with the `completed` sides
  /// already painted.
  fn paint_side(&mut self, side: PaintedSide, color: AbsoluteColor, completed: &[bool; 4]) {
    let neighbours = side.side.neighbours();
    let widths = neighbours.map(|neighbour| neighbour.of(self.border.width));
    let inner_curves = !has_round_curvature(&self.inner_radii, self.curvatures())
      || side
        .side
        .radii(&self.inner_radii)
        .into_iter()
        .any(is_curved);
    let has_stripes = matches!(
      side.style,
      BorderStyle::Groove | BorderStyle::Ridge | BorderStyle::Double
    );

    if self.is_rounded() && (has_stripes || inner_curves) {
      let miters = neighbours.map(|neighbour| {
        if self.colors_match(side, neighbour) {
          Miter::Hard
        } else {
          Miter::Soft
        }
      });
      let mut clips = self.clip_to_side(side.side, miters);

      if !self.inner_renderable()
        && let Some(inner) = self.adjusted_inner(side.side)
      {
        self.device.push_clip_out(&inner, self.at);
        clips += 1;
      }
      self.paint_curved_side(side, color, widths.into_iter().fold(side.width, f32::max));
      return self.pop_clips(clips);
    }

    let miters = neighbours.map(|neighbour| self.miter(side, neighbour, completed));
    let dashed = matches!(side.style, BorderStyle::Dashed | BorderStyle::Dotted);
    let clipped = miters.contains(&Miter::Hard) || (dashed && miters != [Miter::None; 2]);
    let clips = if clipped {
      self.clip_to_side(side.side, miters)
    } else {
      0
    };
    let cuts = array::from_fn(|end| {
      if clipped || miters[end] == Miter::None {
        0
      } else {
        widths[end].round() as i32
      }
    });
    let whole = self.whole(side.side);
    let [length, _] = whole.extent();

    whole.part([0.0, length], [0.0, side.width]).paint(
      color,
      side.style,
      cuts,
      self.at,
      self.device,
    );
    self.pop_clips(clips);
  }

  /// Blink's `ComputeMiter` for where `side` meets `neighbour`, with the `completed` sides painted.
  fn miter(&self, side: PaintedSide, neighbour: BorderSide, completed: &[bool; 4]) -> Miter {
    let other = self.border.sides()[neighbour as usize];
    let has_gaps = matches!(
      other.style,
      BorderStyle::Dotted | BorderStyle::Dashed | BorderStyle::Double
    );

    if other.width == 0.0 || (!completed[neighbour as usize] && !has_gaps) {
      Miter::None
    } else if !self.colors_match(side, neighbour) {
      Miter::Soft
    } else if side.style != other.style
      || matches!(
        other.style,
        BorderStyle::Double | BorderStyle::Groove | BorderStyle::Ridge
      )
    {
      Miter::Hard
    } else {
      Miter::None
    }
  }

  /// Blink's `ColorsMatchAtCorner`: whether `side` and `neighbour` paint one colour where they
  /// meet.
  fn colors_match(&self, side: PaintedSide, neighbour: BorderSide) -> bool {
    let other = self.border.sides()[neighbour as usize];

    other.is_visible()
      && !other.color.is_fully_transparent()
      && other.color == side.color
      && (!side.style.is_shaded() || side.side.is_top_or_left() == neighbour.is_top_or_left())
  }

  /// Blink's `DrawCurvedBoxSide`: fills the whole box, or strokes the whole centerline, for the
  /// clips to cut down to one side. A dashed side strokes `stroke` wide past its own width.
  fn paint_curved_side(&mut self, side: PaintedSide, color: AbsoluteColor, stroke: f32) {
    let whole = FillShape::Rect(self.size);
    let center = self.border.width.map(|width| (width * 0.5).trunc());
    let [outer, inner] = side
      .side
      .shades(color, side.style)
      .map(AbsoluteColor::to_rgba8);

    match side.style {
      BorderStyle::Dotted | BorderStyle::Dashed => {
        let commands = self.inset(center).to_commands();
        let dash = side
          .style
          .dash_pattern(side.width, path_length(&commands).trunc(), true);
        let width = if side.style == BorderStyle::Dashed || side.width <= 3.0 {
          stroke * CURVED_DASH_OVERSTROKE
        } else {
          side.width
        };

        self.device.stroke_shape(
          &FillShape::Path {
            commands,
            rule: FillRule::NonZero,
          },
          &StrokeStyle::border(outer, width, dash),
          self.at,
        );
      }
      BorderStyle::Double => {
        self
          .device
          .push_clip(&self.inset(self.stripe(2.0)), self.at);
        self.device.fill_shape(&whole, outer, self.at);
        self.device.pop_clip();
        self
          .device
          .push_clip_out(&self.inset(self.stripe(1.0)), self.at);
        self.device.fill_shape(&whole, outer, self.at);
        self.device.pop_clip();
      }
      BorderStyle::Groove | BorderStyle::Ridge => {
        self.device.fill_shape(&whole, outer, self.at);
        self.device.push_clip(&self.inset(center), self.at);
        self.device.fill_shape(&whole, inner, self.at);
        self.device.pop_clip();
      }
      BorderStyle::Inset | BorderStyle::Outset | BorderStyle::Solid => {
        self.device.fill_shape(&whole, outer, self.at);
      }
      BorderStyle::None | BorderStyle::Hidden => {}
    }
  }

  /// Clips to the part of `side` between its `miters`, as Blink's `ClipBorderSidePolygon` does,
  /// and returns how many clips it pushed.
  fn clip_to_side(&mut self, side: BorderSide, miters: [Miter; 2]) -> usize {
    const EXTENSION: f32 = 0.1;

    if self.is_rounded() && !self.is_hyperellipse() {
      return self.clip_to_corners(side, miters);
    }

    let whole = self.whole(side);
    let [length, depth] = whole.extent();
    let width = side.of(self.border.width);
    let ends = side
      .neighbours()
      .map(|neighbour| neighbour.of(self.border.width));
    let radii = side.radii(&self.inner_radii);
    let far = depth - side.opposite().of(self.border.width);
    // How many times its corner's own length each miter runs, to the chord across the inner curve.
    let reach: [f32; 2] = array::from_fn(|end| {
      let SpacePair { x, y } = radii[end];
      let span = ends[end] * y + width * x;

      if span > 0.0 { 1.0 + x * y / span } else { 1.0 }
    });

    if miters[0] == miters[1] {
      // Neither miter runs past the opposite edges of the padding box.
      let [first, second] = array::from_fn(|end| {
        let reach = reach[end]
          .min(far / width)
          .min((length - ends[1 - end]) / ends[end]);

        Point::new(ends[end] * reach, width * reach)
      });
      let last = length - second.x;
      let mut corners = SmallVec::<[Point<f32>; 5]>::new();

      corners.extend([Point::ZERO, first]);
      if !self.inner_renderable() && last > first.x && first.y != second.y {
        corners.push(if first.y > second.y {
          Point::new(last, first.y)
        } else {
          Point::new(first.x, second.y)
        });
      }
      corners.extend([Point::new(last, second.y), Point::new(length, 0.0)]);
      self.push_miter(
        corners
          .into_iter()
          .map(|corner| whole.point(corner.x, corner.y)),
        miters[0],
      );
      return 1;
    }

    let bound = width * reach[0].max(reach[1]);
    let mut clips = 0;

    for end in [0, 1] {
      if miters[end] == Miter::None {
        continue;
      }

      let cut = ends[end] * bound / width;
      let quad = [
        (-EXTENSION, 0.0),
        (cut - EXTENSION, bound),
        (length, bound),
        (length, 0.0),
      ]
      .map(|(along, depth)| whole.point(if end == 0 { along } else { length - along }, depth));

      self.push_miter(quad, miters[end]);
      clips += 1;
    }
    clips
  }

  /// Clips to the polygon with `corners`, aliased where `miter` is hard.
  fn push_miter(&mut self, corners: impl IntoIterator<Item = Point<f32>>, miter: Miter) {
    let shape = FillShape::polygons([corners]);

    if miter == Miter::Hard {
      self.device.push_aliased_clip(&shape, self.at);
    } else {
      self.device.push_clip(&shape, self.at);
    }
  }

  /// Blink's `ClipBorderSidePolygonCloseToEdges`, for corner shapes flatter than `round`: clips to
  /// the side with its two whole corners, then cuts each corner's other half away at the miter.
  fn clip_to_corners(&mut self, side: BorderSide, miters: [Miter; 2]) -> usize {
    let curvatures = self.curvatures();
    let Size { width, height } = self.size;
    let widths = self.border.width;
    let inner_rect = Rect {
      left: widths.left,
      top: widths.top,
      right: width - widths.right,
      bottom: height - widths.bottom,
    };
    let outer = Corner::of_box(Point::ZERO, self.size, &self.outer_radii, curvatures);
    let inner = aligned_inset_corners(self.size, &self.outer_radii, curvatures, inner_rect);
    let whole = self.whole(side);
    // `Corner` counts from the top-right, and a side starts at the corner before that.
    let corners = array::from_fn(|index| {
      let corner = (side as usize + index + 3) % 4;

      CornerInfo {
        outer: outer[corner],
        inner: inner[corner],
        unadjusted_inner_edge: Point::new(
          if corner < 2 {
            inner_rect.right
          } else {
            inner_rect.left
          },
          if corner % 3 == 0 {
            inner_rect.top
          } else {
            inner_rect.bottom
          },
        ),
      }
    });
    let style = self.border.style.top;
    let needs_miters = self.border.has_uniform_visible_color().is_none()
      || self
        .border
        .painted_sides()
        .any(|painted| painted.style != style)
      || matches!(style, BorderStyle::Groove | BorderStyle::Ridge);
    let clips = side_clips_from_corners(
      corners,
      miters[0] == Miter::Soft,
      miters[1] == Miter::Soft,
      whole.point(0.0, side.of(widths)) - whole.point(0.0, 0.0),
      needs_miters,
    );
    let count = clips.len();

    for clip in clips {
      let shape = FillShape::Path {
        commands: clip.path,
        rule: FillRule::NonZero,
      };

      match (clip.out, clip.antialias) {
        (false, true) => self.device.push_clip(&shape, self.at),
        (false, false) => self.device.push_aliased_clip(&shape, self.at),
        (true, true) => self.device.push_clip_out(&shape, self.at),
        (true, false) => self.device.push_aliased_clip_out(&shape, self.at),
      }
    }
    count
  }

  /// Closes the last `count` clips.
  fn pop_clips(&mut self, count: usize) {
    for _ in 0..count {
      self.device.pop_clip();
    }
  }

  /// Blink's `CalculateAdjustedInnerBorder`: the padding box grown so its radii along `side` fit,
  /// with the other corners square, or `None` when it is empty.
  fn adjusted_inner(&self, side: BorderSide) -> Option<FillShape> {
    let widths = self.border.width;

    if !self.is_hyperellipse() {
      return self
        .size
        .inset(widths)
        .has_area()
        .then(|| self.inset(widths));
    }

    let whole = self.whole(side);
    let [length, depth] = whole.extent();
    let [before, after] = side.neighbours().map(|neighbour| neighbour.of(widths));
    let (mut start, mut end, near) = (before, length - after, side.of(widths));
    let [first, second] = side.radii(&self.inner_radii);
    let overshoot = first.x + second.x - (end - start);

    // The radii fit until the width of the other end takes one of them away, so the box grows
    // towards the end without one.
    if overshoot > 0.1 {
      if first.x == 0.0 {
        start -= overshoot;
      } else {
        end += overshoot;
      }
    }

    let far = (depth - side.opposite().of(widths)).max(near + first.y.max(second.y));

    if end <= start || far <= near {
      return None;
    }

    let rect = whole.part([start, end], [near, far]).rect;
    let mut radii = self.inner_radii;

    radii.0[(side as usize + 2) % 4] = SpacePair::from_single(0.0);
    radii.0[(side as usize + 3) % 4] = SpacePair::from_single(0.0);

    Some(FillShape::RoundedRect {
      border: self.with_radii(radii),
      size: Size::new(rect.width(), rect.height()),
      offset: Point::new(rect.left, rect.top),
    })
  }

  /// The border box seen from `side`.
  fn whole(&self, side: BorderSide) -> BoxSide {
    BoxSide {
      side,
      rect: Rect {
        left: 0.0,
        top: 0.0,
        right: self.size.width,
        bottom: self.size.height,
      },
    }
  }

  /// How far in the edge after `thirds` of each side lies.
  fn stripe(&self, thirds: f32) -> Rect<f32> {
    self
      .border
      .width
      .map(|width| (width * thirds / 3.0).round())
  }

  /// The border box inset by `insets`, as Blink's `PixelSnappedContouredBorderWithOutsets`.
  fn inset(&self, insets: Rect<f32>) -> FillShape {
    let clip = ClipBox::inset_border_box(self.border, self.size, insets);
    let border = self.with_radii(clip.border.radius);

    if insets == Rect::ZERO {
      return FillShape::RoundedRect {
        border,
        size: self.size,
        offset: Point::ZERO,
      };
    }
    ClipBox { border, ..clip }.into()
  }

  /// The border's corner shapes with `radii`. A corner with a radius at or below zero is square,
  /// as Skia's `SkRRect` draws it.
  fn with_radii(&self, radii: Sides<SpacePair<f32>>) -> BorderProperties {
    BorderProperties {
      radius: Sides(radii.0.map(|radius| {
        if radius.x <= 0.0 || radius.y <= 0.0 {
          SpacePair::from_single(0.0)
        } else {
          radius
        }
      })),
      ..self.border
    }
  }

  /// Whether any outer corner is rounded.
  fn is_rounded(&self) -> bool {
    self.outer_radii.0.into_iter().any(is_curved)
  }

  /// Whether the inner radii fit the padding box, as Blink's `FloatRoundedRect::IsRenderable`.
  fn inner_renderable(&self) -> bool {
    const TOLERANCE: f32 = 1.0001;

    let Size { width, height } = self.size.inset(self.border.width);

    BorderSide::ALL.into_iter().all(|side| {
      let [first, second] = side.radii(&self.inner_radii);
      let length = if side.is_vertical() { height } else { width };

      first.x + second.x <= length * TOLERANCE
    })
  }

  /// Whether every corner curves at least as far out as `round`, as Blink's `IsHyperellipse`.
  fn is_hyperellipse(&self) -> bool {
    self
      .curvatures()
      .iter()
      .all(|&curvature| curvature >= ROUND)
  }

  fn curvatures(&self) -> [f32; 4] {
    Corner::curvatures(&self.outer_radii, &self.border.shape)
  }
}

fn is_curved(radius: SpacePair<f32>) -> bool {
  radius.x != 0.0 || radius.y != 0.0
}
