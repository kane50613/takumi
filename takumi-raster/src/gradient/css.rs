//! CSS gradient images as the shaders Blink's `CSSGradientValue::CreateGradient` builds for them.
//!
//! Approximate: a stop before the start of the gradient line moves onto it keeping its color, where
//! Blink keeps its offset and extends the line, shifts a repeating radial gradient's radii, or
//! interpolates the color at the start in `ClampNegativeOffsets`. A percentage stop of a radial
//! gradient with no area resolves to 0, where Blink keeps its fraction. Stop colors are 8-bit sRGB,
//! which clamps colors outside its gamut first and resolves a missing (`none`) component to 0 as it
//! parses, where Blink's `Gradient::FillSkiaStops` takes the component from the neighbouring stops.

use std::array::from_fn;

use color::HueDirection;
use takumi_core::{
  geometry::{Point, Size},
  math::{NEARLY_ZERO, nearly_zero},
  paint::SpreadMethod,
  style::{
    Affine, Angle, ConicGradient, GradientStop as CssGradientStop, LinearGradient, RadialGradient,
    ResolvedGradientItem,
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
      interpolation,
      context,
    );
    let (start, end) = match css.normalized {
      Some(range) if range.spread => (start.lerp(end, range.first), start.lerp(end, range.last)),
      _ => (start, end),
    };

    Self::new(
      GradientShape::Linear { start, end },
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
    let css = CssStops::new(&gradient.stops, radius, spread, interpolation, context);
    // `AdjustGradientRadiiForOffsetRange`.
    let (start_radius, end_radius) = match css.normalized {
      Some(range) if range.spread || !gradient.repeating => {
        let (mut start_radius, mut end_radius) = (radius * range.first, radius * range.last);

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

    Self::new(
      GradientShape::Conical {
        start: center,
        start_radius: start_radius.max(0.0),
        end: center,
        end_radius: end_radius.max(0.0),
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
    let css = CssStops::new(&gradient.stops, FULL_TURN, spread, interpolation, context);
    let (start_angle, end_angle) = match css.normalized {
      Some(range) if range.spread => (FULL_TURN * range.first, FULL_TURN * range.last),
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

fn spread_method(repeating: bool) -> SpreadMethod {
  if repeating {
    SpreadMethod::Repeat
  } else {
    SpreadMethod::Pad
  }
}

impl CssStops {
  /// `stops` along a gradient line of `length`, as Blink's `AddStops` and then
  /// `Gradient::FillSkiaStops` pass them to Skia.
  fn new(
    stops: &[CssGradientStop],
    length: f32,
    spread: SpreadMethod,
    interpolation: Interpolation,
    context: &RenderContext,
  ) -> Self {
    let fraction = |position: f32| {
      if length > 0.0 { position / length } else { 0.0 }
    };
    let items: Vec<(f32, Option<[f32; 4]>)> =
      ResolvedGradientItem::resolve(stops, length, &context.sizing, context.current_color)
        .iter()
        .map(|item| match item {
          ResolvedGradientItem::Stop(stop) => (
            fraction(stop.position),
            Some(stop.color.0.map(|channel| f32::from(channel) / 255.0)),
          ),
          &ResolvedGradientItem::Hint(position) => (fraction(position), None),
        })
        .collect();
    let mut offsets = replace_color_hints(&items, interpolation);
    let normalized = Self::normalize(&mut offsets, spread);
    // A longer hue would turn a whole revolution across a padded stop.
    let pads = interpolation.hue_direction != HueDirection::Longer;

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

/// Blink's `ReplaceColorHintsWithColorStops`: `items`, stops with their colors and hints without,
/// at offsets along the gradient line, as stops alone. A hint midway between its stops goes, one on
/// either stop takes the other's color, and any other becomes nine stops along the curve
/// `p^(ln 0.5 / ln h)` from its left stop's color to its right's, mixed in `interpolation`.
fn replace_color_hints(
  items: &[(f32, Option<[f32; 4]>)],
  interpolation: Interpolation,
) -> Vec<(f32, [f32; 4])> {
  // `WebCoreFloatNearlyEqual`.
  let nearly_equal = |a: f32, b: f32| {
    let finite = |value: f32| if value.is_finite() { value } else { 0.0 };

    nearly_zero(finite(a) - finite(b), NEARLY_ZERO)
  };
  let mut stops = Vec::with_capacity(items.len());

  for (index, &(offset, color)) in items.iter().enumerate() {
    if let Some(color) = color {
      stops.push((offset, color));
      continue;
    }

    let neighbors = (
      index.checked_sub(1).and_then(|index| items.get(index)),
      items.get(index + 1),
    );
    let (Some(&(offset_left, Some(left))), Some(&(offset_right, Some(right)))) = neighbors else {
      continue;
    };
    let left_dist = offset - offset_left;
    let right_dist = offset_right - offset;
    let total_dist = offset_right - offset_left;

    if nearly_equal(left_dist, right_dist) {
      continue;
    }
    if nearly_equal(left_dist, 0.0) {
      stops.push((offset, right));
      continue;
    }
    if nearly_equal(right_dist, 0.0) {
      stops.push((offset, left));
      continue;
    }

    // Two stops on the shorter side and seven from the middle of the longer one.
    let offsets: [f32; 9] = if left_dist > right_dist {
      from_fn(|y| match y {
        0..7 => offset_left + left_dist * ((7.0 + y as f32) / 13.0),
        _ => offset + right_dist * ((y - 6) as f32 / 3.0),
      })
    } else {
      from_fn(|y| match y {
        0..2 => offset_left + left_dist * ((y + 1) as f32 / 3.0),
        _ => offset + right_dist * ((y - 2) as f32 / 13.0),
      })
    };
    let hint_relative_offset = left_dist / total_dist;

    for new_offset in offsets {
      let point_relative_offset = (new_offset - offset_left) / total_dist;
      let weighting = point_relative_offset.powf(0.5_f32.ln() / hint_relative_offset.ln());
      // Blink leaves such a stop its default color, transparent black.
      let color = if weighting.is_finite() {
        interpolation.mix(left, right, weighting)
      } else {
        [0.0; 4]
      };

      stops.push((new_offset, color));
    }
  }

  stops
}
