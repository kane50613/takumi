//! CSS gradient images as the shaders Blink's `CSSGradientValue::CreateGradient` builds for them.
//!
//! Approximate: stop colors are 8-bit sRGB, which clamps colors outside its gamut first and resolves
//! a missing (`none`) component to 0 as it parses, where Blink's `Gradient::FillSkiaStops` takes the
//! component from the neighbouring stops.

use color::HueDirection;
use takumi_core::{
  geometry::{Point, Size},
  math::clamp_to_finite,
  paint::SpreadMethod,
  style::{
    Affine, Angle, ColorInterpolationMethod, ConicGradient, GradientStop as CssGradientStop,
    LinearGradient, RadialGradient, ResolvedGradientItem,
  },
};

use super::{Gradient, GradientShape, GradientStop, Interpolation};
use crate::RenderContext;

/// A gradient's shader, or the solid color a degenerate one paints.
type Built = Result<Gradient, Option<[u8; 4]>>;

/// The range of the gradient line Blink's `NormalizeAndAddStops` spread the stops from.
#[derive(Clone, Copy)]
struct OffsetRange {
  first: f32,
  last: f32,
  /// Whether the stops spanned the range and moved onto 0 to 1, rather than coinciding.
  spread: bool,
}

/// Stops as offsets along the gradient line, with how Blink's `AddStops` normalized them.
struct CssStops {
  stops: Vec<GradientStop>,
  normalized: Option<OffsetRange>,
}

impl Gradient {
  /// `gradient` over a box of `size`, drawn under `transform` from the box to device pixels.
  pub(crate) fn css_linear(
    gradient: &LinearGradient,
    size: Size<f32>,
    transform: Affine,
    context: &RenderContext,
  ) -> Built {
    let (start, end) = gradient.end_points(size.width, size.height);
    let spread = spread_method(gradient.repeating);
    let interpolation = Interpolation::css(gradient.interpolation);
    let css = CssStops::new(
      &gradient.stops,
      start.distance(end),
      spread,
      gradient.interpolation,
      false,
      context,
    );
    let (start, end) = match css.normalized {
      Some(range) if range.spread => (start.lerp(end, range.first), start.lerp(end, range.last)),
      _ => (start, end),
    };

    Self::new(
      GradientShape::Linear {
        start: clamp_point_geometry(start),
        end: clamp_point_geometry(end),
      },
      &css.stops,
      spread,
      interpolation,
      transform,
      context.dither_gradients(),
    )
  }

  /// `gradient` over a box of `size`, drawn under `transform` from the box to device pixels.
  pub(crate) fn css_radial(
    gradient: &RadialGradient,
    size: Size<f32>,
    transform: Affine,
    context: &RenderContext,
  ) -> Built {
    let geometry = gradient.resolve_geometry(
      size.width,
      size.height,
      &context.sizing,
      context.current_color,
    );
    let center = Point::new(geometry.cx, geometry.cy);
    let degenerate = geometry.radius_x == 0.0 || geometry.radius_y == 0.0;
    let radius = if degenerate { 0.0 } else { geometry.radius_x };
    let spread = spread_method(gradient.repeating);
    let interpolation = Interpolation::css(gradient.interpolation);
    let css = CssStops::new(
      &gradient.stops,
      radius,
      spread,
      gradient.interpolation,
      !gradient.repeating,
      context,
    );
    // `AdjustGradientRadiiForOffsetRange`.
    let (start_radius, end_radius) = match css.normalized {
      Some(range) if range.spread || !gradient.repeating => {
        let (mut start_radius, mut end_radius) = (
          clamp_to_finite(radius * range.first),
          clamp_to_finite(radius * range.last),
        );

        // Repeating stops before the center shift out by whole periods, as the radii cannot be
        // negative.
        if start_radius < 0.0 {
          let period = end_radius - start_radius;
          let shift = period * (-start_radius / period).ceil();

          start_radius += shift;
          end_radius += shift;
        }

        (start_radius, end_radius)
      }
      _ => (0.0, radius),
    };
    // Blink's `RadialGradient::CreateShader` squashes the circle into the ellipse at the center.
    let transform = if degenerate || geometry.radius_x == geometry.radius_y {
      transform
    } else {
      transform
        * Affine::translation(center.x, center.y)
        * Affine::scale(1.0, geometry.radius_y / geometry.radius_x)
        * Affine::translation(-center.x, -center.y)
    };

    let center = clamp_point_geometry(center);

    Self::new(
      GradientShape::Conical {
        start: center,
        start_radius: clamp_float_geometry(start_radius).max(0.0),
        end: center,
        end_radius: clamp_float_geometry(end_radius).max(0.0),
      },
      &css.stops,
      spread,
      interpolation,
      transform,
      context.dither_gradients(),
    )
  }

  /// `gradient` over a box of `size`, drawn under `transform` from the box to device pixels.
  pub(crate) fn css_conic(
    gradient: &ConicGradient,
    size: Size<f32>,
    transform: Affine,
    context: &RenderContext,
  ) -> Built {
    const FULL_TURN: f32 = 360.0;

    let (cx, cy) = gradient.resolve_center(size.width, size.height, &context.sizing);
    let spread = spread_method(gradient.repeating);
    let interpolation = Interpolation::css(gradient.interpolation);
    let css = CssStops::new(
      &gradient.stops,
      FULL_TURN,
      spread,
      gradient.interpolation,
      false,
      context,
    );
    let (start_angle, end_angle) = match css.normalized {
      Some(range) if range.spread => (
        clamp_to_finite(FULL_TURN * range.first),
        clamp_to_finite(FULL_TURN * range.last),
      ),
      _ => (0.0, FULL_TURN),
    };
    // Blink's `ConicGradient::CreateShader` turns Skia's angles, which start on the x axis, to start
    // on the y axis as CSS's do.
    let rotation = *gradient.from_angle - 90.0;
    let transform = if rotation == 0.0 {
      transform
    } else {
      transform
        * Affine::translation(cx, cy)
        * Affine::rotation(Angle::new(rotation))
        * Affine::translation(-cx, -cy)
    };

    Self::new(
      GradientShape::Sweep {
        center: Point::new(cx, cy),
        start_angle,
        end_angle,
      },
      &css.stops,
      spread,
      interpolation,
      transform,
      context.dither_gradients(),
    )
  }
}

/// `gfx::ClampFloatGeometry`, which Blink's `Gradient` subclasses put the points and radii through
/// before Skia sees them: NaN as 0, and anything past a millionth of the largest float clamped to
/// it.
fn clamp_float_geometry(value: f32) -> f32 {
  const LIMIT: f32 = (f32::MAX as f64 / 1e6) as f32;

  if value.is_nan() {
    0.0
  } else {
    value.clamp(-LIMIT, LIMIT)
  }
}

/// Blink's `ClampNonFiniteToSafeFloat`.
fn clamp_point_geometry(point: Point<f32>) -> Point<f32> {
  Point::new(clamp_float_geometry(point.x), clamp_float_geometry(point.y))
}

fn spread_method(repeating: bool) -> SpreadMethod {
  if repeating {
    SpreadMethod::Repeat
  } else {
    SpreadMethod::Pad
  }
}

impl CssStops {
  /// `stops` along a gradient line of `length`, as Blink's `AddStops` and then
  /// `Gradient::FillSkiaStops` pass them to Skia. A non-repeating radial gradient's stops before
  /// its center first move onto it, as `clamp_negative` moves them.
  fn new(
    stops: &[CssGradientStop],
    length: f32,
    spread: SpreadMethod,
    interpolation: ColorInterpolationMethod,
    clamp_negative: bool,
    context: &RenderContext,
  ) -> Self {
    let items =
      ResolvedGradientItem::resolve(stops, length, &context.sizing, context.current_color);
    let mut stops = ResolvedGradientItem::replace_hints(&items, interpolation);

    if clamp_negative {
      ResolvedGradientItem::clamp_negative_offsets(&mut stops, interpolation);
    }

    let mut offsets: Vec<(f32, [f32; 4])> = stops
      .into_iter()
      .map(|(offset, color)| (offset, color.components))
      .collect();
    let normalized = Self::normalize(&mut offsets, spread);

    // `Gradient::AddColorStop`.
    for (offset, _) in &mut offsets {
      *offset = clamp_float_geometry(*offset);
    }

    // A longer hue would turn a whole revolution across a padded stop.
    let pads = interpolation.hue_direction() != HueDirection::Longer;

    if let (true, Some(&(first, color))) = (pads, offsets.first())
      && first > 0.0
    {
      offsets.insert(0, (0.0, color));
    }
    if let (true, Some(&(last, color))) = (pads, offsets.last())
      && last < 1.0
    {
      offsets.push((1.0, color));
    }

    Self {
      stops: offsets
        .into_iter()
        .map(|(position, color)| GradientStop { position, color })
        .collect(),
      normalized,
    }
  }

  /// `RequiresStopsNormalization` and `NormalizeAndAddStops`: a repeating gradient's stops, or ones
  /// past either end, moved onto 0 to 1, and the range they came from.
  fn normalize(offsets: &mut Vec<(f32, [f32; 4])>, spread: SpreadMethod) -> Option<OffsetRange> {
    let (&(first, first_color), &(last, last_color)) = (offsets.first()?, offsets.last()?);

    if spread != SpreadMethod::Repeat && first >= 0.0 && last <= 1.0 {
      return None;
    }

    let span = (last - first).clamp(0.0, f32::MAX);

    if span.abs() < f32::EPSILON {
      // Coincident stops: a repeating gradient paints the last color, and any other the first
      // before the offset and the last after it.
      let offset = first.clamp(0.0, 1.0);

      offsets.clear();
      if spread != SpreadMethod::Repeat {
        offsets.push((offset, first_color));
      }
      offsets.push((offset, last_color));

      return Some(OffsetRange {
        first,
        last,
        spread: false,
      });
    }

    for (offset, _) in offsets.iter_mut() {
      *offset = (*offset - first).min(f32::MAX) / span;
    }

    Some(OffsetRange {
      first,
      last,
      spread: true,
    })
  }
}
