//! Box decoration geometry the raster and SVG backends share.

use crate::{
  context::RenderContext,
  geometry::{ComputedLayout as Layout, PathCommand, Point, Rect, Size},
  layout::{
    border::BorderProperties,
    contoured_rect::{Corner, append_inset_contour, has_round_curvature, inset_radii},
  },
  style::{Color, OutlineStyle, Sides, SpacePair, Superellipse},
  viewport::ColorScheme,
};

/// A rounded-rect clip region: its corner geometry (radii after any inset or
/// expand), box size, and offset from the border-box top-left.
#[derive(Debug, Clone, Copy)]
pub struct ClipBox {
  /// Corner geometry for the region's rounded rectangle.
  pub border: BorderProperties,
  /// The region's size.
  pub size: Size<f32>,
  /// The region's top-left, relative to the border box.
  pub offset: Point<f32>,
  /// The border box the region was inset from, whose corners its own follow when they are not
  /// round.
  pub origin: Option<ContourOrigin>,
}

/// A border box whose corners an inset region follows, as Blink's `ContouredRect` keeps its
/// origin rectangle.
#[derive(Debug, Clone, Copy)]
pub struct ContourOrigin {
  /// The border box's corner geometry.
  pub border: BorderProperties,
  /// The border box's size.
  pub size: Size<f32>,
  /// The border box's top-left, in the region's space.
  pub offset: Point<f32>,
}

impl ClipBox {
  /// The border box of `size` inset by `insets`, its used radii shrunk by them.
  pub fn inset_border_box(border: BorderProperties, size: Size<f32>, insets: Rect<f32>) -> Self {
    let mut inner = border;
    inner.radius = border.scaled_corner_radii(size);
    inner.expand_by(insets.map(|inset| -inset));

    Self {
      border: inner,
      size: Size {
        width: (size.width - insets.left - insets.right).max(0.0),
        height: (size.height - insets.top - insets.bottom).max(0.0),
      },
      offset: Point {
        x: insets.left,
        y: insets.top,
      },
      origin: Some(ContourOrigin {
        border,
        size,
        offset: Point::ZERO,
      }),
    }
  }

  /// The padding box: the border box inset by the border widths, with inner
  /// radii.
  pub fn padding_box(border: BorderProperties, layout: Layout) -> Self {
    let mut inner = border;
    inner.inset_by_border_width();

    Self {
      border: inner,
      size: Size {
        width: layout.padding_box_width().max(0.0),
        height: layout.padding_box_height().max(0.0),
      },
      offset: layout.border.top_left(),
      origin: Some(ContourOrigin {
        border,
        size: layout.size,
        offset: Point::ZERO,
      }),
    }
  }

  /// The content box: the padding box further inset by padding, with inner
  /// radii.
  pub fn content_box(border: BorderProperties, layout: Layout) -> Self {
    let mut inner = border;
    inner.inset_by_border_width();
    inner.expand_by(layout.padding.map(|size| -size));

    Self {
      border: inner,
      size: layout.content_box_size(),
      offset: layout.content_box_offset(),
      origin: Some(ContourOrigin {
        border,
        size: layout.size,
        offset: Point::ZERO,
      }),
    }
  }

  /// Whether the region follows its origin's corners rather than being a rounded rectangle of its
  /// own: it is inset from a border box with a corner that is not round.
  pub(crate) fn follows_origin(&self) -> bool {
    let Some(origin) = self.origin.filter(|origin| !origin.border.is_zero()) else {
      return false;
    };
    let radii = origin.border.scaled_corner_radii(origin.size);

    self.edges()
      != (Rect {
        left: origin.offset.x,
        top: origin.offset.y,
        right: origin.offset.x + origin.size.width,
        bottom: origin.offset.y + origin.size.height,
      })
      && !has_round_curvature(&radii, Corner::curvatures(&radii, &origin.border.shape))
  }

  /// Appends the region's contour, its corners aligned to its origin's, as Blink's
  /// `AddContouredRect` draws an inset contoured rectangle.
  pub(crate) fn append_contour(&self, path: &mut Vec<PathCommand>) {
    let Some(origin) = self.origin else {
      return self
        .border
        .append_mask_commands(path, self.size, self.offset);
    };
    let radii = origin.border.scaled_corner_radii(origin.size);
    let target = self.edges();

    append_inset_contour(
      origin.offset,
      origin.size,
      &radii,
      Corner::curvatures(&radii, &origin.border.shape),
      (
        target,
        &inset_radii(origin.offset, origin.size, &radii, target),
      ),
      path,
    );
  }

  /// The region grown by `spread` on every side, its corner radii with it, or shrunk when
  /// `spread` is negative.
  pub fn outset(self, spread: f32) -> Self {
    let mut border = self.border;

    if spread > 0.0 {
      border.outset_radii(self.size, spread);
    } else {
      border.expand_by(Sides::from(spread).into());
    }

    Self {
      border,
      size: Size {
        width: (self.size.width + 2.0 * spread).max(0.0),
        height: (self.size.height + 2.0 * spread).max(0.0),
      },
      offset: Point {
        x: self.offset.x - spread,
        y: self.offset.y - spread,
      },
      origin: self.origin.filter(|_| spread <= 0.0),
    }
  }

  /// The region moved by `delta`.
  pub fn shifted(self, delta: Point<f32>) -> Self {
    Self {
      offset: self.offset + delta,
      ..self
    }
  }

  /// Whether the region covers no area.
  pub fn is_empty(&self) -> bool {
    self.size.width <= 0.0 || self.size.height <= 0.0
  }

  /// The region's edges, relative to the border box.
  pub fn edges(&self) -> Rect<f32> {
    Rect {
      left: self.offset.x,
      top: self.offset.y,
      right: self.offset.x + self.size.width,
      bottom: self.offset.y + self.size.height,
    }
  }
}

/// The CSS `outline`: a uniform border ring expanded outward from the border box
/// by `outline-offset + outline-width`, following the element's border radius.
#[derive(Debug, Clone, Copy)]
pub struct OutlineGeometry {
  /// The outline drawn as a uniform border on all four sides.
  pub border: BorderProperties,
  /// The expanded box size.
  pub size: Size<f32>,
  /// Outward growth on each side; the box is positioned translated by `-grow`.
  pub grow: f32,
}

/// The outline a box paints: a ring of `outline-style` lines, or the focus ring `auto` draws.
#[derive(Debug, Clone, Copy)]
pub enum BoxOutline {
  /// A ring of lines.
  Lines(OutlineGeometry),
  /// A focus ring around the border box.
  FocusRing {
    /// How the ring draws.
    ring: FocusRing,
    /// The border box's size.
    size: Size<f32>,
    /// The element's corner radii, fitted to the border box.
    radius: Sides<SpacePair<f32>>,
  },
}

impl BoxOutline {
  /// The outline a box of `size` paints, decided as Blink's `ComputedStyle::HasOutline`.
  pub(crate) fn painted(context: &RenderContext, size: Size<f32>) -> Option<Self> {
    if let Some(ring) = FocusRing::of(context) {
      return Some(Self::FocusRing {
        ring,
        size,
        radius: ring.fitted_radius(context, size),
      });
    }

    let style = &context.style;
    let width = style
      .misc3_data
      .outline_width
      .to_used_px(&context.sizing)
      .max(0.0);

    if width <= 0.0 || !style.misc_data.outline_style.line_style().is_rendered() {
      return None;
    }
    Some(Self::Lines(OutlineGeometry::of(context, size)))
  }

  /// How far the outline reaches past the border box, as Blink's `OutlineOutsetExtent`.
  pub(crate) fn reach(&self) -> f32 {
    match self {
      Self::Lines(geometry) => geometry.grow,
      Self::FocusRing { ring, .. } => ring.reach(),
    }
  }

  /// Whether it draws in a colour that shows: a focus ring always does.
  pub(crate) fn is_visible(&self) -> bool {
    match self {
      Self::Lines(geometry) => geometry.border.color.top.0[3] != 0,
      Self::FocusRing { .. } => true,
    }
  }
}

/// How `outline-style: auto` draws its focus ring, decided from the element's style as Blink's
/// `PaintFocusRing` decides it.
#[derive(Debug, Clone, Copy)]
pub struct FocusRing {
  /// Blink's `FocusRingOffset`: `outline-offset`, less up to a pixel of border.
  pub(crate) offset: f32,
  /// Blink's `FocusRingStrokeWidth`: the inner and outer rings together.
  pub(crate) stroke_width: f32,
  /// Blink's `DefaultFocusRingCornerRadius`.
  pub(crate) default_radius: f32,
  /// The outline colour, which the inner ring draws in.
  pub(crate) inner_color: Color,
  /// White, or near black in a dark colour scheme, which the outer ring draws in.
  pub(crate) outer_color: Color,
  /// The element's `corner-shape`.
  pub(crate) shape: Sides<Superellipse>,
}

impl FocusRing {
  /// The focus ring an element in `context` draws, `None` unless its `outline-style` is `auto`.
  pub(crate) fn of(context: &RenderContext) -> Option<Self> {
    let style = &context.style;

    if style.misc_data.outline_style != OutlineStyle::Auto {
      return None;
    }

    // `ui::NativeTheme::AdjustBorderWidthByZoom`, the zoom being the device pixel ratio.
    let zoom = context.sizing.viewport.effective_dpr();
    let by_zoom = |width: f32| (width * zoom).floor().max(1.0);
    let widths = context.border_px();
    let min_border_width = widths
      .top
      .min(widths.right)
      .min(widths.bottom)
      .min(widths.left);
    // `LayoutObject::OutlineInfo` holds the offset in whole pixels.
    let offset = style
      .misc3_data
      .outline_offset
      .to_border_px(&context.sizing, 0.0)
      .trunc();
    Some(Self {
      offset: (offset - min_border_width.min(by_zoom(1.0))).trunc(),
      stroke_width: if zoom >= 1.0 { by_zoom(3.0) } else { 3.0 },
      default_radius: by_zoom(3.0),
      inner_color: style
        .misc3_data
        .outline_color
        .resolve(context.current_color),
      outer_color: match context.sizing.color_scheme {
        ColorScheme::Dark => Color([0x10, 0x10, 0x10, 0xff]),
        ColorScheme::Light => Color::white(),
      },
      shape: BorderProperties::resolve_shape_part(context),
    })
  }

  /// The element's corner radii fitted to its border box of `size`, as Blink's
  /// `PixelSnappedContouredBorder` constrains them: a `square` corner keeps its radius.
  pub(crate) fn fitted_radius(
    &self,
    context: &RenderContext,
    size: Size<f32>,
  ) -> Sides<SpacePair<f32>> {
    BorderProperties {
      radius: BorderProperties::resolve_radius_part(context, size),
      shape: Sides(self.shape.0.map(|shape| {
        if shape.is_degenerate() {
          Superellipse::ROUND
        } else {
          shape
        }
      })),
      ..BorderProperties::default()
    }
    .scaled_corner_radii(size)
  }

  /// Blink's `GetFocusRingCornerRadii`: the element's `radius` grown by `offset`, each no smaller
  /// than the default radius.
  pub(crate) fn corner_radii(
    &self,
    radius: Sides<SpacePair<f32>>,
    offset: f32,
  ) -> Sides<SpacePair<f32>> {
    let mut border = BorderProperties {
      radius,
      ..BorderProperties::default()
    };

    border.expand_by(Sides::from(offset).into());
    Sides(border.radius.0.map(|corner| SpacePair {
      x: corner.x.max(self.default_radius),
      y: corner.y.max(self.default_radius),
    }))
  }

  /// Blink's `FocusRingOuterCornerRadii`: `inner` grown by up to `outset`, by no more than a
  /// corner's smaller radius exceeds the default radius.
  pub(crate) fn outer_corner_radii(
    &self,
    inner: Sides<SpacePair<f32>>,
    outset: f32,
  ) -> Sides<SpacePair<f32>> {
    Sides(inner.0.map(|corner| {
      let grow = (corner.x.min(corner.y) - self.default_radius).clamp(0.0, outset);

      SpacePair {
        x: corner.x + grow,
        y: corner.y + grow,
      }
    }))
  }

  /// How far the rings reach past the outline rects, Blink's `OutlineOutsetExtent` for a focus
  /// ring.
  pub(crate) fn reach(&self) -> f32 {
    self.offset + (self.stroke_width / 3.0).ceil() * 2.0
  }
}

impl OutlineGeometry {
  /// The outline ring's border geometry and how far it grows past the border box, whether or not
  /// it paints.
  fn of(context: &RenderContext, size: Size<f32>) -> Self {
    let style = &context.style;
    let width = style
      .misc3_data
      .outline_width
      .to_used_px(&context.sizing)
      .max(0.0);
    let offset = style
      .misc3_data
      .outline_offset
      .to_border_px(&context.sizing, size.width);

    Self::ring(
      size,
      offset,
      BorderProperties {
        width: Sides([width; 4]).into(),
        color: Sides(
          [style
            .misc3_data
            .outline_color
            .resolve(context.current_color); 4],
        )
        .into(),
        style: Sides([style.misc_data.outline_style.line_style(); 4]).into(),
        image_rendering: style.misc_inherited_data.image_rendering,
        radius: BorderProperties::resolve_radius_part(context, size),
        shape: BorderProperties::resolve_shape_part(context),
        collapsed: false,
      },
    )
  }

  /// The ring `border` draws `offset` past a box of `size`, `border` holding the outline's width,
  /// colour and style on every side.
  pub(crate) fn ring(size: Size<f32>, offset: f32, mut border: BorderProperties) -> Self {
    let width = border.width.top;
    // CSS: the outline shape must not shrink below `2 * outline-width` in either
    // dimension, so a large negative `outline-offset` can't invert the ring.
    let min_grow = (2.0 * width - size.width)
      .max(2.0 * width - size.height)
      .min(0.0)
      / 2.0;
    let grow = (offset + width).max(min_grow);

    border.expand_by(Sides::from(grow).into());

    Self {
      border,
      size: Size {
        width: size.width + 2.0 * grow,
        height: size.height + 2.0 * grow,
      },
      grow,
    }
  }
}
