//! The linear, two-point conical and sweep gradients of Skia's `SkGradientBaseShader`, as its raster
//! pipeline runs them, and the CSS gradients Blink builds on them. A gradient whose stages all have
//! a `lowp` form rounds each color to 8 bits, and the rest, dithered ones included, carry floats to
//! the blend.

mod color_space;
mod css;
mod interpolation;

pub(crate) use interpolation::Interpolation;

use std::array::from_fn;

use crate::{
  blend::unorm_to_byte,
  pipeline::{F, LANES, Rgba, lanes, seed_and_map},
  shader::ShadedPixel,
};
use color_space::XformSteps;
use takumi_core::{
  geometry::Point,
  math::{NEARLY_ZERO, nearly_zero, xy_to_unit_angle},
  paint::SpreadMethod,
  style::Affine,
};

/// Skia's `SkGradientBaseShader::kDegenerateThreshold`.
const DEGENERATE_THRESHOLD: f32 = 1.0 / (1 << 15) as f32;

/// The period of the `dither` stage's pattern along each axis.
const DITHER_PERIOD: usize = 8;

/// A gradient color stop: a position along the gradient and an unpremultiplied RGBA color.
#[derive(Clone, Copy, Debug)]
pub(crate) struct GradientStop {
  pub(crate) position: f32,
  pub(crate) color: [f32; 4],
}

/// The shape a gradient's `t` follows.
#[derive(Clone, Copy, Debug)]
pub(crate) enum GradientShape {
  /// From `start` (t = 0) to `end` (t = 1), Skia's `SkLinearGradient`.
  Linear { start: Point<f32>, end: Point<f32> },
  /// From the circle at `start` of `start_radius` to the one at `end` of `end_radius`, Skia's
  /// two-point conical gradient.
  Conical {
    start: Point<f32>,
    start_radius: f32,
    end: Point<f32>,
    end_radius: f32,
  },
  /// Around `center` from `start_angle` (t = 0) to `end_angle` (t = 1), in degrees clockwise from
  /// the x axis, Skia's `SkSweepGradient`.
  Sweep {
    center: Point<f32>,
    start_angle: f32,
    end_angle: f32,
  },
}

/// The axis along which a shader's colors stay constant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConstantAxis {
  /// Down each column: the rows repeat.
  Vertical,
  /// Along each row: a row repeats its pixels.
  Horizontal,
}

/// A gradient shader, built as `SkShaders::LinearGradient`, `SkShaders::TwoPointConicalGradient` and
/// `SkShaders::SweepGradient` build theirs.
pub(crate) struct Gradient {
  /// Maps a device pixel center into the space `kind` reads `t` from.
  device_to_unit: Affine,
  kind: Kind,
  spread: SpreadMethod,
  /// Whether `clamp_x_1` pins `t` to the gradient under `Pad`, which Skia does for evenly spaced
  /// stops alone, since a clamp would cut a hard stop at either end.
  clamps: bool,
  intervals: Intervals,
  interpolation: Interpolation,
  /// The color steps out of `interpolation`'s intermediate space.
  steps_to_srgb: Box<XformSteps>,
  /// Whether every stop is opaque, Skia's `fColorsAreOpaque`.
  colors_are_opaque: bool,
  /// Skia's `isOpaque`: whether every stop is, except that a two-point conical gradient, which
  /// leaves the pixels outside its cone untouched, never is.
  opaque: bool,
  /// Whether the `dither` stage follows the shader, as Blink's `Gradient::ApplyToFlags` asks.
  dither: bool,
}

/// The equations between a gradient's stops, which Skia's `gradient`, `evenly_spaced_gradient` and
/// `evenly_spaced_2_stop_gradient` stages look up.
struct Intervals {
  /// Where each equation after the first starts, rising.
  starts: Vec<f32>,
  equations: Vec<Equation>,
}

/// One of the [`Intervals`], which a row keeps while its `t` stays inside.
struct Interval {
  start: f32,
  end: f32,
  equation: Equation,
}

impl Interval {
  /// Holds no `t`.
  const EMPTY: Self = Self {
    start: 0.0,
    end: 0.0,
    equation: Equation {
      factor: [0.0; 4],
      bias: [0.0; 4],
    },
  };

  #[inline(always)]
  fn holds(&self, t: &F) -> bool {
    !t.iter().fold(false, |outside, &t| {
      outside | !((t >= self.start) & (t < self.end))
    })
  }
}

/// The four channel coefficients for a gradient interval.
#[derive(Clone, Copy)]
struct Equation {
  factor: [f32; 4],
  bias: [f32; 4],
}

impl Equation {
  fn constant(color: [f32; 4]) -> Self {
    Self {
      factor: [0.0; 4],
      bias: color,
    }
  }

  fn between(left: [f32; 4], right: [f32; 4], start: f32, scale: f32) -> Self {
    let factor = from_fn(|channel| (right[channel] - left[channel]) * scale);
    let bias = from_fn(|channel| left[channel] - factor[channel] * start);

    Self { factor, bias }
  }

  #[inline(always)]
  fn colors(&self, t: &F) -> Rgba {
    Rgba::from_channels(|channel| lanes(|lane| t[lane] * self.factor[channel] + self.bias[channel]))
  }
}

/// How a gradient turns a point into `t`.
#[derive(Clone, Copy, Debug)]
enum Kind {
  /// `t` is `x`.
  Linear,
  /// `xy_to_radius`, then `matrix_scale_translate`'s `t * scale + bias`.
  Radial { scale: f32, bias: f32 },
  /// `xy_to_2pt_conical_strip` with `r0` squared.
  Strip { r0_squared: f32 },
  /// The focal stages of `SkConicalGradient::appendGradientStages`.
  Focal(Focal),
  /// `xy_to_unit_angle`, then `matrix_scale_translate`'s `t * scale + bias`.
  Sweep { scale: f32, bias: f32 },
}

/// Skia's `SkConicalGradient::FocalData`.
#[derive(Clone, Copy, Debug)]
struct Focal {
  r1: f32,
  focal_x: f32,
  swapped: bool,
}

impl Focal {
  /// `FocalData::set`: the focal data of radii `r0` and `r1` in units of the centers' distance,
  /// appending to `matrix` the map into the space its stages read.
  fn new(mut r0: f32, mut r1: f32, matrix: &mut Affine) -> Option<Self> {
    let mut swapped = false;
    let mut focal_x = r0 / (r0 - r1);

    if nearly_zero(focal_x - 1.0, NEARLY_ZERO) {
      *matrix = Affine::scale(-1.0, 1.0) * Affine::translation(-1.0, 0.0) * *matrix;
      std::mem::swap(&mut r0, &mut r1);
      focal_x = 0.0;
      swapped = true;
    }

    // Maps {focal point, (1, 0)} to {(0, 0), (1, 0)}.
    let span = 1.0 - focal_x;

    if !span.is_finite() || span == 0.0 {
      return None;
    }

    *matrix = Affine::scale(1.0 / span, 1.0 / span) * Affine::translation(-focal_x, 0.0) * *matrix;

    let r1 = r1 / span.abs();
    let focal = Self {
      r1,
      focal_x,
      swapped,
    };

    *matrix = if focal.is_focal_on_circle() {
      Affine::scale(0.5, 0.5) * *matrix
    } else {
      Affine::scale(r1 / (r1 * r1 - 1.0), 1.0 / (r1 * r1 - 1.0).abs().sqrt()) * *matrix
    };
    *matrix = Affine::scale(span.abs(), span.abs()) * *matrix;

    Some(focal)
  }

  fn is_focal_on_circle(self) -> bool {
    nearly_zero(1.0 - self.r1, NEARLY_ZERO)
  }

  fn is_well_behaved(self) -> bool {
    !self.is_focal_on_circle() && self.r1 > 1.0
  }

  fn is_natively_focal(self) -> bool {
    nearly_zero(self.focal_x, NEARLY_ZERO)
  }

  /// The stages from `xy_to_2pt_conical_*` to `alter_2pt_conical_unswap`: `t` at `(x, y)`, or
  /// `None` where the gradient is undefined.
  fn t(self, x: f32, y: f32) -> Option<f32> {
    let inverse_r1 = 1.0 / self.r1;
    let mut t = if self.is_focal_on_circle() {
      x + y * y / x
    } else if self.is_well_behaved() {
      (x * x + y * y).sqrt() - x * inverse_r1
    } else if self.swapped || 1.0 - self.focal_x < 0.0 {
      -(x * x - y * y).sqrt() - x * inverse_r1
    } else {
      (x * x - y * y).sqrt() - x * inverse_r1
    };

    // `mask_2pt_conical_degenerates`.
    if !self.is_well_behaved() && (t <= 0.0 || t.is_nan()) {
      return None;
    }
    if 1.0 - self.focal_x < 0.0 {
      t = -t;
    }
    if !self.is_natively_focal() {
      t += self.focal_x;
    }
    if self.swapped {
      t = 1.0 - t;
    }

    Some(t)
  }
}

impl Gradient {
  /// A gradient of `shape` through `stops` spreading as `spread` and interpolating as
  /// `interpolation`, drawn under `transform` from its own space to device pixels and dithered when
  /// `dither` is set. `Err` carries the solid color a degenerate gradient paints, and `Err(None)`
  /// paints nothing.
  pub(crate) fn new(
    shape: GradientShape,
    stops: &[GradientStop],
    spread: SpreadMethod,
    interpolation: Interpolation,
    transform: Affine,
    dither: bool,
  ) -> Result<Self, Option<[u8; 4]>> {
    let Some(&last) = stops.last() else {
      return Err(None);
    };

    if stops.len() == 1 {
      return Err(Some(premultiplied(last.color)));
    }

    let Some(device_to_local) = transform.skia_invert() else {
      return Err(None);
    };
    let degenerate = || Err(Some(degenerate_color(stops, spread)));
    let build = |local_to_unit: Affine, kind, spread| {
      Ok(Self::from_parts(
        local_to_unit * device_to_local,
        kind,
        stops,
        spread,
        interpolation,
        dither,
      ))
    };

    match shape {
      GradientShape::Linear { start, end } => {
        let delta = end - start;
        let length = delta.x.hypot(delta.y);

        if !length.is_finite() {
          return Err(None);
        }
        // Follows Skia and Blink, which average the stops where SVG 2 paints the last one.
        if nearly_zero(length, DEGENERATE_THRESHOLD) {
          return degenerate();
        }

        build(points_to_unit(start, end)?, Kind::Linear, spread)
      }
      GradientShape::Conical {
        start,
        start_radius,
        end,
        end_radius,
      } => {
        if start_radius < 0.0 || end_radius < 0.0 {
          return Err(None);
        }

        let concentric = nearly_zero(
          (start.x - end.x).hypot(start.y - end.y),
          DEGENERATE_THRESHOLD,
        );

        if concentric && nearly_zero(start_radius - end_radius, DEGENERATE_THRESHOLD) {
          // The interpolation region shrinks to a ring at the radius: the first color inside it and
          // the last outside, under `Pad`.
          if spread != SpreadMethod::Pad || end_radius <= DEGENERATE_THRESHOLD {
            return degenerate();
          }

          return Self::new(
            GradientShape::Conical {
              start,
              start_radius: 0.0,
              end: start,
              end_radius,
            },
            &hard_stop_at_end(stops),
            spread,
            interpolation,
            transform,
            dither,
          );
        }
        if concentric && nearly_zero(start_radius, DEGENERATE_THRESHOLD) {
          // `SkShaders::RadialGradient` around `start` of `end_radius`.
          if nearly_zero(end_radius, DEGENERATE_THRESHOLD) {
            return degenerate();
          }

          return build(
            Affine::scale(1.0 / end_radius, 1.0 / end_radius)
              * Affine::translation(-start.x, -start.y),
            Kind::Radial {
              scale: 1.0,
              bias: 0.0,
            },
            spread,
          );
        }

        let (local_to_unit, kind) = Self::conical(start, start_radius, end, end_radius)?;

        build(local_to_unit, kind, spread).map(|gradient| Self {
          opaque: false,
          ..gradient
        })
      }
      GradientShape::Sweep {
        center,
        start_angle,
        end_angle,
      } => {
        if !start_angle.is_finite() || !end_angle.is_finite() || start_angle > end_angle {
          return Err(None);
        }
        if nearly_zero(end_angle - start_angle, DEGENERATE_THRESHOLD) {
          // The first color from 0 to the angle and the last after it, under `Pad`.
          if spread != SpreadMethod::Pad || end_angle <= DEGENERATE_THRESHOLD {
            return degenerate();
          }

          return Self::new(
            GradientShape::Sweep {
              center,
              start_angle: 0.0,
              end_angle,
            },
            &hard_stop_at_end(stops),
            spread,
            interpolation,
            transform,
            dither,
          );
        }

        // A range of `t` that covers the whole turn needs no tiling.
        let spread = if start_angle <= 0.0 && end_angle >= 360.0 {
          SpreadMethod::Pad
        } else {
          spread
        };
        let (t0, t1) = (start_angle / 360.0, end_angle / 360.0);
        let scale = 1.0 / (t1 - t0);

        // `SkMatrix::Scale(fTScale, 1) * SkMatrix::Translate(fTBias, 0)`.
        build(
          Affine::translation(-center.x, -center.y),
          Kind::Sweep {
            scale,
            bias: scale * -t0,
          },
          spread,
        )
      }
    }
  }

  /// `SkConicalGradient::Create` for centers that differ or radii that are not degenerate.
  fn conical(
    start: Point<f32>,
    start_radius: f32,
    end: Point<f32>,
    end_radius: f32,
  ) -> Result<(Affine, Kind), Option<[u8; 4]>> {
    let distance = (start.x - end.x).hypot(start.y - end.y);

    if nearly_zero(distance, NEARLY_ZERO) {
      if nearly_zero(start_radius.max(end_radius), NEARLY_ZERO)
        || nearly_equal(start_radius, end_radius)
      {
        return Err(None);
      }

      // Concentric: radial, with `t` mapped from [0, r1] onto [r0, r1].
      let scale = 1.0 / start_radius.max(end_radius);
      let radius_span = end_radius - start_radius;

      return Ok((
        Affine::scale(scale, scale) * Affine::translation(-end.x, -end.y),
        Kind::Radial {
          scale: start_radius.max(end_radius) / radius_span,
          bias: -start_radius / radius_span,
        },
      ));
    }

    let mut matrix = map_to_unit_x(start, end)?;

    if nearly_zero(end_radius - start_radius, NEARLY_ZERO) {
      let scaled = start_radius / distance;

      return Ok((
        matrix,
        Kind::Strip {
          r0_squared: scaled * scaled,
        },
      ));
    }

    let focal =
      Focal::new(start_radius / distance, end_radius / distance, &mut matrix).ok_or(None)?;

    Ok((matrix, Kind::Focal(focal)))
  }

  fn from_parts(
    device_to_unit: Affine,
    kind: Kind,
    stops: &[GradientStop],
    spread: SpreadMethod,
    interpolation: Interpolation,
    dither: bool,
  ) -> Self {
    let NormalizedStops {
      mut positions,
      mut colors,
      implicit,
    } = NormalizedStops::new(stops, spread);
    let clamps = spread == SpreadMethod::Pad && positions.is_none();

    interpolation.convert_stops(&mut positions, &mut colors, implicit);

    let colors_are_opaque = stops.iter().all(|stop| stop.color[3] == 1.0);

    Self {
      device_to_unit,
      kind,
      spread,
      clamps,
      intervals: match positions {
        Some(positions) => Intervals::new(&positions, &colors),
        None => Intervals::evenly_spaced(&colors),
      },
      interpolation,
      steps_to_srgb: Box::new(interpolation.steps_to_srgb()),
      colors_are_opaque,
      opaque: colors_are_opaque,
      dither,
    }
  }

  /// The axis along which the gradient's colors stay constant, if any, with the period they repeat
  /// at there: 1, or the dither pattern's.
  pub(crate) fn constant_axis(&self) -> Option<(ConstantAxis, usize)> {
    let Kind::Linear = self.kind else {
      return None;
    };
    let period = if self.dither { DITHER_PERIOD } else { 1 };

    // `t` is the unit space's `x`, which `c` steps per device row and `a` per device column.
    if self.device_to_unit.c == 0.0 {
      Some((ConstantAxis::Vertical, period))
    } else if self.device_to_unit.a == 0.0 {
      Some((ConstantAxis::Horizontal, period))
    } else {
      None
    }
  }

  /// Whether a stage has no `lowp` form: `dither`, the two-point conical stages other than the
  /// radial one, or the steps out of an interpolation space other than sRGB's.
  pub(crate) fn needs_highp(&self) -> bool {
    self.dither
      || matches!(self.kind, Kind::Strip { .. } | Kind::Focal(_))
      || !self.interpolation.converts_in_lowp()
  }

  pub(crate) fn dithers(&self) -> bool {
    self.dither
  }

  pub(crate) fn is_opaque(&self) -> bool {
    self.opaque
  }

  /// The premultiplied colors of the `out.len()` pixels that start at device pixel `(x, y)` along
  /// a row, as a draw onto transparent pixels stores them: rounded by the `lowp` stages, or by
  /// `store_8888` after the `highp` ones.
  pub(crate) fn shade_row(&self, x: i32, y: i32, out: &mut [[u8; 4]]) {
    if self.needs_highp() {
      self.shade_row_highp(x, y, out);
      return;
    }

    let premul = !self.interpolation.premultiplied && !self.colors_are_opaque;
    let mut interval = Interval::EMPTY;

    for (chunk, pixels) in out.chunks_mut(LANES).enumerate() {
      // Only the `highp` conical stages leave a lane undefined.
      let (color, _) = self.colors_at(x + (chunk * LANES) as i32, y, &mut interval);

      color.store(pixels, unorm_to_byte, premul);
    }
  }

  /// The `out.len()` pixels from device pixel `(x, y)` along a row as the `highp` stages hand them
  /// to `P`.
  pub(crate) fn shade_row_highp<P: ShadedPixel>(&self, x: i32, y: i32, out: &mut [P]) {
    const { assert!(LANES.is_multiple_of(DITHER_PERIOD)) }

    let offsets = self.dither.then(|| dither_offsets(x, y));
    let mut interval = Interval::EMPTY;

    for (chunk, pixels) in out.chunks_mut(LANES).enumerate() {
      let first = x + (chunk * LANES) as i32;
      let (mut color, defined) = self.colors_at(first, y, &mut interval);

      self.highp_stages(&mut color, &defined, offsets.as_ref());
      P::store_highp(color, pixels);
    }
  }

  /// Clears undefined lanes before adding the dither offsets for the row.
  #[cfg_attr(not(target_arch = "wasm32"), inline(always))]
  fn highp_stages(&self, color: &mut Rgba, defined: &[bool; LANES], offsets: Option<&F>) {
    self
      .interpolation
      .to_premultiplied_srgb(color, self.colors_are_opaque, &self.steps_to_srgb);

    if matches!(self.kind, Kind::Strip { .. } | Kind::Focal(_)) {
      color.apply_mask(defined);
    }
    if let Some(offsets) = offsets {
      color.dither(offsets);
    }
  }

  /// The colors the stages interpolate over the [`LANES`] pixels from device pixel `(x, y)` on,
  /// and the lanes where a conical gradient is defined. `interval` is the one the row last read.
  ///
  /// What few rows need is out of line and takes copies, so a loop over the rest stays in registers.
  #[inline(always)]
  fn colors_at(&self, x: i32, y: i32, interval: &mut Interval) -> (Rgba, [bool; LANES]) {
    let (x, y) = seed_and_map(&self.device_to_unit, x, y);
    let mut defined = [true; LANES];
    let t = match self.kind {
      Kind::Linear => lanes(|lane| x[lane]),
      Kind::Radial { scale, bias } => {
        lanes(|lane| (x[lane] * x[lane] + y[lane] * y[lane]).sqrt() * scale + bias)
      }
      Kind::Strip { .. } | Kind::Focal(_) | Kind::Sweep { .. } => {
        let (t, inside) = self.far_t(x, y);

        defined = lanes(|lane| inside[lane]);
        lanes(|lane| t[lane])
      }
    };
    // `Pad` leaves `t` as it is unless the gradient [`clamps`](Self::clamps), since the outer
    // intervals hold the end colors.
    let t = match self.spread {
      SpreadMethod::Pad if !self.clamps => t,
      SpreadMethod::Pad => lanes(|lane| clamp_unit(t[lane])),
      SpreadMethod::Repeat | SpreadMethod::Reflect => {
        let t = self.wrap(t);

        lanes(|lane| t[lane])
      }
    };

    if interval.holds(&t) {
      return (interval.equation.colors(&t), defined);
    }

    let (color, last) = self.intervals.colors(t);

    *interval = last;
    (color, defined)
  }

  /// The gradient's `t` at each lane's `(x, y)` of its unit space, and the lanes where a conical
  /// gradient is defined.
  #[inline(never)]
  fn far_t(&self, x: F, y: F) -> (F, [bool; LANES]) {
    if let Kind::Sweep { scale, bias } = self.kind {
      let angle: F = lanes(|lane| xy_to_unit_angle(x[lane], y[lane]));

      return (lanes(|lane| angle[lane] * scale + bias), [true; LANES]);
    }

    let mut defined = [true; LANES];
    let t = lanes(|lane| {
      let t = match self.kind {
        Kind::Strip { r0_squared } => {
          let t = x[lane] + (r0_squared - y[lane] * y[lane]).sqrt();

          (!t.is_nan()).then_some(t)
        }
        Kind::Focal(focal) => focal.t(x[lane], y[lane]),
        Kind::Linear | Kind::Radial { .. } | Kind::Sweep { .. } => None,
      };

      defined[lane] = t.is_some();
      t.unwrap_or(0.0)
    });

    (t, defined)
  }

  /// `repeat_x_1` or `mirror_x_1`.
  #[inline(never)]
  fn wrap(&self, t: F) -> F {
    if self.spread == SpreadMethod::Repeat {
      return lanes(|lane| clamp_unit(t[lane] - t[lane].floor()));
    }

    lanes(|lane| {
      let t = t[lane] - 1.0;

      clamp_unit(((t - 2.0 * (t * 0.5).floor()) - 1.0).abs())
    })
  }
}

/// `clamp_x_1`, with the comparisons LLVM vectorizes as min and max. NaN, which no finite gradient
/// reaches, is 0.
#[inline(always)]
fn clamp_unit(t: f32) -> f32 {
  let t = if t > 0.0 { t } else { 0.0 };

  if t < 1.0 { t } else { 1.0 }
}

/// Skia's 8×8 ordered pattern starting at device pixel `(x, y)` for an 8-bit destination.
fn dither_offsets(x: i32, y: i32) -> F {
  const RATE: f32 = 1.0 / 255.0;

  lanes(|lane| {
    // A lane past the row's end can pass `i32::MAX`, and its pixel is never stored.
    let x = (x as u32).wrapping_add(lane as u32);
    let y = y as u32 ^ x;
    let entry =
      (y & 1) << 5 | (x & 1) << 4 | (y & 2) << 2 | (x & 2) << 1 | (y & 4) >> 1 | (x & 4) >> 2;

    (entry as f32 * (2.0 / 128.0) - 63.0 / 128.0) * RATE
  })
}

/// The stops Skia's degenerate cases paint with: the first color up to the end and the last after
/// it.
fn hard_stop_at_end(stops: &[GradientStop]) -> [GradientStop; 3] {
  let first = stops[0].color;
  let last = stops[stops.len() - 1].color;

  [
    GradientStop {
      position: 0.0,
      color: first,
    },
    GradientStop {
      position: 1.0,
      color: first,
    },
    GradientStop {
      position: 1.0,
      color: last,
    },
  ]
}

/// A gradient's stops as the `SkGradientBaseShader` constructor keeps them.
struct NormalizedStops {
  /// From 0 to 1, rising, or `None` for evenly spaced stops.
  positions: Option<Vec<f32>>,
  colors: Vec<[f32; 4]>,
  /// Whether the first and the last stops were padded on.
  implicit: (bool, bool),
}

impl NormalizedStops {
  /// The constructor's normalization of `stops`: the first and the last padded on where they fall
  /// short of 0 and 1. Positions that step evenly, within `SkScalarNearlyEqual`'s tolerance, drop
  /// out, and otherwise a run of stops at one position keeps only its outer two, as `spread` has
  /// them.
  fn new(stops: &[GradientStop], spread: SpreadMethod) -> Self {
    let first_implicit = stops[0].position > 0.0;
    let mut last_implicit = stops[stops.len() - 1].position != 1.0;
    let mut colors = Vec::with_capacity(stops.len() + 2);
    let mut positions = Vec::with_capacity(stops.len() + 2);

    if first_implicit {
      colors.push(stops[0].color);
    }
    colors.extend(stops.iter().map(|stop| stop.color));
    if last_implicit {
      colors.push(stops[stops.len() - 1].color);
    }

    let mut previous = 0.0;
    let start = usize::from(!first_implicit);
    let uniform_step = stops[start].position - previous;
    let mut uniform = true;

    positions.push(previous);
    for index in start..stops.len() + usize::from(last_implicit) {
      let current = match stops.get(index) {
        Some(stop) => {
          let current = stop.position.clamp(previous, 1.0);

          // A stop pinned to 1 before the last makes the padded last one explicit.
          if current == 1.0 {
            last_implicit = false;
          }
          current
        }
        None => 1.0,
      };

      uniform &= nearly_equal(uniform_step, current - previous);
      positions.push(current);
      previous = current;
    }

    let mut normalized = Self {
      positions: None,
      colors,
      implicit: (first_implicit, last_implicit),
    };

    if !uniform {
      normalized.keep_outer_duplicates(positions, spread);
    }
    normalized
  }

  /// The constructor's removal of duplicate stops at `positions`: of each run at one position, the
  /// leftmost and the rightmost, except that a spread other than `Pad` drops a run's leftmost at 0
  /// and rightmost at 1.
  fn keep_outer_duplicates(&mut self, positions: Vec<f32>, spread: SpreadMethod) {
    let clamp = spread == SpreadMethod::Pad;
    let mut kept_positions = Vec::with_capacity(positions.len());
    let mut kept_colors = Vec::with_capacity(positions.len());
    let mut start = 0;

    for end in 1..=positions.len() {
      if end < positions.len() && positions[start] == positions[end] {
        continue;
      }

      let duplicated = end - start > 1;

      if !(duplicated && !clamp && positions[start] == 0.0) {
        kept_positions.push(positions[start]);
        kept_colors.push(self.colors[start]);
      }
      if duplicated && !(!clamp && positions[end - 1] == 1.0) {
        kept_positions.push(positions[end - 1]);
        kept_colors.push(self.colors[end - 1]);
      }
      start = end;
    }

    self.positions = Some(kept_positions);
    self.colors = kept_colors;
  }
}

/// `SkLinearGradient`'s `pts_to_unit_matrix`: `start` to the origin and `end` to `(1, 0)`.
fn points_to_unit(start: Point<f32>, end: Point<f32>) -> Result<Affine, Option<[u8; 4]>> {
  let length = Point::new(end.x - start.x, end.y - start.y).length();

  if length == 0.0 || !length.is_finite() {
    return Err(None);
  }

  let inverse = 1.0 / length;
  let cos = (end.x - start.x) * inverse;
  let sin = (end.y - start.y) * inverse;
  let Point { x, y } = start;
  let one_minus_cos = 1.0 - cos;

  // `setSinCos(-sin, cos, x, y)`, then `postTranslate(-x, -y)` and `postScale(inverse, inverse)`.
  Ok(Affine {
    a: cos * inverse,
    b: -sin * inverse,
    c: sin * inverse,
    d: cos * inverse,
    x: (-sin * y + one_minus_cos * x - x) * inverse,
    y: (sin * x + one_minus_cos * y - y) * inverse,
  })
}

/// `SkConicalGradient::MapToUnitX`: `start` to the origin and `end` to `(1, 0)`, through
/// `SkMatrix::PolyToPoly`'s `Poly2Proc` maps of both pairs of points.
fn map_to_unit_x(start: Point<f32>, end: Point<f32>) -> Result<Affine, Option<[u8; 4]>> {
  let delta = end - start;
  let centers = Affine {
    a: delta.y,
    b: -delta.x,
    c: delta.x,
    d: delta.y,
    x: start.x,
    y: start.y,
  };
  let unit = Affine {
    a: 0.0,
    b: -1.0,
    c: 1.0,
    d: 0.0,
    x: 0.0,
    y: 0.0,
  };

  centers
    .skia_invert()
    .map(|inverse| unit * inverse)
    .ok_or(None)
}

impl Intervals {
  /// `init_stop_evenly` between each pair of `colors`, or the one equation between two.
  fn evenly_spaced(colors: &[[f32; 4]]) -> Self {
    if let [left, right] = colors {
      return Self {
        starts: Vec::new(),
        equations: vec![Equation::between(*left, *right, 0.0, 1.0)],
      };
    }

    let last = colors.len() - 1;
    let gaps = last as f32;
    let mut equations = Vec::with_capacity(colors.len());

    for (stop, pair) in colors.windows(2).enumerate() {
      equations.push(Equation::between(
        pair[0],
        pair[1],
        stop as f32 / gaps,
        gaps,
      ));
    }
    equations.push(Equation::constant(colors[last]));

    Self {
      starts: (1..=last)
        .map(|stop| first_reaching(stop as f32, gaps))
        .collect(),
      equations,
    }
  }

  /// The equations between the stops at `positions` of `colors`.
  fn new(positions: &[f32], colors: &[[f32; 4]]) -> Self {
    let count = colors.len();
    let first = if count > 2 && colors[0] == colors[1] {
      1
    } else {
      0
    };
    let last = if count > 2 && colors[count - 2] == colors[count - 1] {
      count - 2
    } else {
      count - 1
    };
    let mut starts = Vec::with_capacity(count);
    let mut equations = Vec::with_capacity(count + 1);

    equations.push(Equation::constant(colors[first]));

    let mut t_left = positions[first];
    let mut color_left = colors[first];

    for index in first..last {
      let t_right = positions[index + 1];
      let color_right = colors[index + 1];

      if t_left < t_right {
        let scale = 1.0 / (t_right - t_left);

        if scale.is_finite() {
          starts.push(t_left);
          equations.push(Equation::between(color_left, color_right, t_left, scale));
        }
      }

      t_left = t_right;
      color_left = color_right;
    }

    starts.push(t_left);
    equations.push(Equation::constant(color_left));

    Self { starts, equations }
  }

  /// The colors at `t` and the interval of the last lane, which a row needs where one ends.
  #[inline(never)]
  fn colors(&self, t: F) -> (Rgba, Interval) {
    // NaN counts as before the first start.
    let index = t.map(|t| self.starts.iter().filter(|&&start| t >= start).count());
    let last = index[LANES - 1];

    let interval = Interval {
      start: last
        .checked_sub(1)
        .map_or(f32::NEG_INFINITY, |before| self.starts[before]),
      end: self.starts.get(last).copied().unwrap_or(f32::INFINITY),
      equation: self.equations[last],
    };

    let color = Rgba::from_channels(|channel| {
      lanes(|lane| {
        let equation = &self.equations[index[lane]];

        t[lane] * equation.factor[channel] + equation.bias[channel]
      })
    });

    (color, interval)
  }
}

/// The least `t` whose product with `gaps` rounds to `stop` or more, where `evenly_spaced_gradient`
/// starts to index it.
fn first_reaching(stop: f32, gaps: f32) -> f32 {
  let mut t = stop / gaps;

  while t * gaps < stop {
    t = t.next_up();
  }
  while t.next_down() * gaps >= stop {
    t = t.next_down();
  }
  t
}

/// The color `MakeDegenerateGradient` paints for `stops`, the last stop under `Pad` and their
/// average under the other spreads.
fn degenerate_color(stops: &[GradientStop], spread: SpreadMethod) -> [u8; 4] {
  match spread {
    SpreadMethod::Pad => premultiplied(stops[stops.len() - 1].color),
    SpreadMethod::Reflect | SpreadMethod::Repeat => premultiplied(average_color(stops)),
  }
}

/// `average_gradient_color`: the color a gradient averages to across `t` in [0, 1].
fn average_color(stops: &[GradientStop]) -> [f32; 4] {
  let mut blend = [0.0; 4];

  for (index, pair) in stops.windows(2).enumerate() {
    let p0 = pair[0].position.clamp(0.0, 1.0);
    let p1 = pair[1].position.clamp(p0, 1.0);

    if index == 0 && p0 > 0.0 {
      for channel in 0..4 {
        blend[channel] += p0 * pair[0].color[channel];
      }
    }
    if index == stops.len() - 2 && p1 < 1.0 {
      for channel in 0..4 {
        blend[channel] += (1.0 - p1) * pair[1].color[channel];
      }
    }
    for channel in 0..4 {
      blend[channel] += 0.5 * (p1 - p0) * (pair[0].color[channel] + pair[1].color[channel]);
    }
  }

  blend
}

/// `premul` then `store_8888`: an unpremultiplied float color as premultiplied bytes, each
/// `to_unorm`'s `trunc(clamp(v, 0, 1) * 255 + 0.5)`.
fn premultiplied([red, green, blue, alpha]: [f32; 4]) -> [u8; 4] {
  [red * alpha, green * alpha, blue * alpha, alpha].map(unorm_to_byte)
}

/// `SkScalarNearlyEqual` at its default tolerance.
fn nearly_equal(a: f32, b: f32) -> bool {
  nearly_zero(a - b, NEARLY_ZERO)
}

#[cfg(test)]
pub(crate) mod tests {
  use super::*;

  const SVG: Interpolation = Interpolation::UNPREMULTIPLIED_SRGB;

  pub(crate) fn stop(position: f32, color: [f32; 4]) -> GradientStop {
    GradientStop { position, color }
  }

  pub(crate) const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
  pub(crate) const LIME: [f32; 4] = [0.0, 1.0, 0.0, 1.0];
  pub(crate) const BLUE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

  /// A gradient as SVG draws one, in unpremultiplied sRGB and undithered.
  pub(crate) fn svg_gradient(
    shape: GradientShape,
    stops: &[GradientStop],
    spread: SpreadMethod,
    transform: Affine,
  ) -> Result<Gradient, Option<[u8; 4]>> {
    Gradient::new(shape, stops, spread, SVG, transform, false)
  }

  pub(crate) fn row(gradient: &Gradient, y: i32, width: usize) -> Vec<[u8; 4]> {
    let mut out = vec![[0; 4]; width];

    gradient.shade_row(0, y, &mut out);
    out
  }

  #[test]
  fn a_linear_gradient_interpolates_between_its_stops() {
    let gradient = svg_gradient(
      GradientShape::Linear {
        start: Point::new(0.0, 0.0),
        end: Point::new(10.0, 0.0),
      },
      &[stop(0.0, RED), stop(1.0, BLUE)],
      SpreadMethod::Pad,
      Affine::IDENTITY,
    )
    .unwrap();
    let pixels = row(&gradient, 0, 10);

    // Pixel 0's center is at t = 0.05.
    assert_eq!(pixels[0], [242, 0, 13, 255]);
    assert_eq!(pixels[9], [13, 0, 242, 255]);
  }

  #[test]
  fn pad_paints_the_first_stop_before_a_hard_stop_at_the_start() {
    let gradient = svg_gradient(
      GradientShape::Linear {
        start: Point::new(5.0, 0.0),
        end: Point::new(10.0, 0.0),
      },
      &[stop(0.0, RED), stop(0.0, BLUE), stop(1.0, BLUE)],
      SpreadMethod::Pad,
      Affine::IDENTITY,
    )
    .unwrap();
    let pixels = row(&gradient, 0, 10);

    assert_eq!(pixels[0], [255, 0, 0, 255]);
    assert_eq!(pixels[9], [0, 0, 255, 255]);
  }

  #[test]
  fn an_even_interval_starts_where_the_multiplied_index_does() {
    for gaps in 1..=300 {
      for stop in 1..=gaps {
        let start = first_reaching(stop as f32, gaps as f32);

        assert!(start <= 1.0);
        assert_eq!((start * gaps as f32) as u32, stop);
        assert_eq!((start.next_down() * gaps as f32) as u32, stop - 1);
      }
    }
  }

  #[test]
  fn spreads_repeat_and_reflect_past_the_ends() {
    let shape = GradientShape::Linear {
      start: Point::new(0.0, 0.0),
      end: Point::new(4.0, 0.0),
    };
    let stops = [stop(0.0, RED), stop(1.0, BLUE)];
    let repeat = svg_gradient(shape, &stops, SpreadMethod::Repeat, Affine::IDENTITY).unwrap();
    let reflect = svg_gradient(shape, &stops, SpreadMethod::Reflect, Affine::IDENTITY).unwrap();

    assert_eq!(row(&repeat, 0, 8)[4], row(&repeat, 0, 8)[0]);
    assert_eq!(row(&reflect, 0, 8)[4], row(&reflect, 0, 8)[3]);
  }

  #[test]
  fn a_degenerate_gradient_paints_one_color() {
    let shape = GradientShape::Linear {
      start: Point::new(3.0, 3.0),
      end: Point::new(3.0, 3.0),
    };
    let stops = [stop(0.0, RED), stop(1.0, BLUE)];

    assert_eq!(
      svg_gradient(shape, &stops, SpreadMethod::Pad, Affine::IDENTITY).err(),
      Some(Some([0, 0, 255, 255]))
    );
    assert_eq!(
      svg_gradient(shape, &stops, SpreadMethod::Repeat, Affine::IDENTITY).err(),
      Some(Some([128, 0, 128, 255]))
    );
  }

  #[test]
  fn a_radial_gradient_follows_the_distance_from_its_center() {
    let gradient = svg_gradient(
      GradientShape::Conical {
        start: Point::new(5.0, 5.0),
        start_radius: 0.0,
        end: Point::new(5.0, 5.0),
        end_radius: 5.0,
      },
      &[stop(0.0, RED), stop(1.0, BLUE)],
      SpreadMethod::Pad,
      Affine::IDENTITY,
    )
    .unwrap();
    let pixels = row(&gradient, 4, 10);

    assert_eq!(pixels[4], pixels[5]);
    assert_eq!(pixels[0][3], 255);
    assert!(pixels[4][0] > pixels[0][0]);
  }

  /// Skia's 8x8 ordered pattern, `1/64 x [0 48 12 60 3 51 15 63]` along the first row, rounds a
  /// value halfway between two bytes up at half the pixels.
  #[test]
  fn dithering_follows_skias_pattern() {
    let dithered = |x: i32, y: i32, value: f32| {
      let mut color = Rgba::splat([value, value, value, 1.0]);

      color.dither(&dither_offsets(x, y));
      unorm_to_byte(color.r[0])
    };
    let first_row: Vec<u8> = (0..8).map(|x| dithered(x, 0, 0.5 / 255.0)).collect();
    let halfway = (0..8)
      .flat_map(|y| (0..8).map(move |x| (x, y)))
      .filter(|&(x, y)| dithered(x, y, 100.5 / 255.0) == 101)
      .count();

    // Entries 0, 12, 3 and 15 sit below the middle of the pattern and round down.
    assert_eq!(first_row, [0, 1, 0, 1, 0, 1, 0, 1]);
    assert_eq!(halfway, 32);
    assert_eq!(dithered(3, 5, 1.0), 255);
    assert_eq!(dithered(3, 5, 0.0), 0);
  }

  /// A channel past its alpha takes the dither before it clamps, so pixel `(0, 0)`'s negative
  /// offset leaves it at the alpha.
  #[test]
  fn dithering_comes_before_the_clamp_to_alpha() {
    let mut color = Rgba::splat([0.6, 0.0, 0.0, 0.5]);

    color.dither(&dither_offsets(0, 0));
    assert_eq!(color.lane(0).map(unorm_to_byte), [128, 0, 0, 128]);
  }

  #[test]
  fn dither_matches_the_scalar_clamp_at_channel_and_alpha_boundaries() {
    let values = [
      f32::NEG_INFINITY,
      -1.0,
      -0.0,
      0.0,
      0.5,
      1.0,
      2.0,
      f32::INFINITY,
      f32::NAN,
    ];
    let offsets = dither_offsets(-1, 3);

    for channel in values {
      for alpha in values {
        let mut color = Rgba::splat([channel, channel, channel, alpha]);

        color.dither(&offsets);
        for (lane, &offset) in offsets.iter().enumerate() {
          let expected = (channel + offset).min(alpha).max(0.0);

          assert_eq!(color.lane(lane)[..3], [expected; 3]);
          assert_eq!(color.a[lane].to_bits(), alpha.to_bits());
        }
      }
    }
  }

  #[test]
  fn stops_a_step_apart_within_the_tolerance_count_as_evenly_spaced() {
    let colors = [RED, BLUE, RED, BLUE];
    let at = |positions: [f32; 4]| {
      let stops: Vec<_> = positions
        .into_iter()
        .zip(colors)
        .map(|(position, color)| stop(position, color))
        .collect();

      NormalizedStops::new(&stops, SpreadMethod::Pad).positions
    };

    assert_eq!(at([0.0, 0.3334, 0.6667, 1.0]), None);
    assert_eq!(
      at([0.0, 0.335, 0.6667, 1.0]),
      Some(vec![0.0, 0.335, 0.6667, 1.0])
    );
  }

  /// A run of stops at one position keeps its outer two, and a spread other than `Pad` drops the
  /// leftmost of a run at 0 and the rightmost of one at 1.
  #[test]
  fn duplicate_stops_keep_their_outer_two() {
    let green = [0.0, 1.0, 0.0, 1.0];
    let stops = [
      stop(0.0, RED),
      stop(0.0, green),
      stop(0.5, BLUE),
      stop(0.5, RED),
      stop(0.5, green),
      stop(1.0, BLUE),
      stop(1.0, RED),
    ];
    let pad = NormalizedStops::new(&stops, SpreadMethod::Pad);
    let repeat = NormalizedStops::new(&stops, SpreadMethod::Repeat);

    assert_eq!(pad.positions, Some(vec![0.0, 0.0, 0.5, 0.5, 1.0, 1.0]));
    assert_eq!(pad.colors, [RED, green, BLUE, green, BLUE, RED]);
    assert_eq!(repeat.positions, Some(vec![0.0, 0.5, 0.5, 1.0]));
    assert_eq!(repeat.colors, [green, BLUE, green, BLUE]);
  }

  /// `lowp` rounds a color past its alpha unclamped, where the `dither` stage of a `highp`
  /// pipeline clamps it to the alpha.
  #[test]
  fn only_dithering_clamps_a_color_to_its_alpha() {
    let past_gamut = [1.2, 0.0, 0.0, 0.5];
    let gradient = |dither| {
      Gradient::new(
        GradientShape::Linear {
          start: Point::new(0.0, 0.0),
          end: Point::new(4.0, 0.0),
        },
        &[stop(0.0, past_gamut), stop(1.0, past_gamut)],
        SpreadMethod::Pad,
        Interpolation {
          premultiplied: true,
          ..SVG
        },
        Affine::IDENTITY,
        dither,
      )
      .unwrap()
    };

    assert!(!gradient(false).needs_highp());
    assert_eq!(row(&gradient(false), 0, 4)[0], [153, 0, 0, 128]);
    assert_eq!(row(&gradient(true), 0, 4)[0], [128, 0, 0, 128]);
  }

  /// The two-point conical gradient at the center of pixel `(x, y)`, solved in doubles for the
  /// largest `t` whose circle has a radius, padded, and interpolated between unpremultiplied stops:
  /// an oracle independent of the stage pipeline.
  fn conical_reference(shape: GradientShape, stops: &[GradientStop], x: u32, y: u32) -> [u8; 4] {
    let GradientShape::Conical {
      start,
      start_radius,
      end,
      end_radius,
    } = shape
    else {
      return [0; 4];
    };
    let pixel = Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5);
    let center = start.map(f64::from);
    let delta = end.map(f64::from) - center;
    let r0 = f64::from(start_radius);
    let dr = f64::from(end_radius - start_radius);
    let q = pixel - center;
    let a = delta.x * delta.x + delta.y * delta.y - dr * dr;
    let b = q.x * delta.x + q.y * delta.y + r0 * dr;
    let c = q.x * q.x + q.y * q.y - r0 * r0;
    let radius_at = |t: f64| r0 + t * dr;
    let t = if a.abs() < 1e-9 {
      (b != 0.0)
        .then(|| c / (2.0 * b))
        .filter(|&t| radius_at(t) >= 0.0)
    } else {
      let discriminant = b * b - a * c;

      (discriminant >= 0.0)
        .then(|| {
          let root = discriminant.sqrt();
          let high = (b + root) / a;
          let low = (b - root) / a;
          let (high, low) = if high >= low {
            (high, low)
          } else {
            (low, high)
          };

          [high, low].into_iter().find(|&t| radius_at(t) >= 0.0)
        })
        .flatten()
    };
    let Some(t) = t else {
      return [0; 4];
    };
    let t = t.clamp(0.0, 1.0) as f32;
    let next = stops
      .iter()
      .position(|stop| stop.position >= t)
      .unwrap_or(stops.len() - 1);
    let color = if next == 0 {
      stops[0].color
    } else {
      let from = &stops[next - 1];
      let to = &stops[next];
      let span = to.position - from.position;
      let weight = if span > 0.0 {
        (t - from.position) / span
      } else {
        1.0
      };

      std::array::from_fn(|lane| from.color[lane] + (to.color[lane] - from.color[lane]) * weight)
    };
    let alpha = color[3];
    [color[0] * alpha, color[1] * alpha, color[2] * alpha, alpha].map(unorm_to_byte)
  }

  #[test]
  fn conical_gradients_match_the_analytic_gradient_in_every_focal_case() {
    let stops = [
      stop(0.0, RED),
      stop(0.4, [0.0, 1.0, 0.0, 0.5]),
      stop(1.0, BLUE),
    ];
    let cases = [
      // Well behaved: the focal circle inside the end circle.
      (Point::new(16.0, 16.0), 2.0, Point::new(20.0, 18.0), 14.0),
      // Focal point on the end circle.
      (Point::new(4.0, 16.0), 0.0, Point::new(16.0, 16.0), 12.0),
      // Start circle outside the end circle, where only a cone is defined.
      (Point::new(2.0, 16.0), 3.0, Point::new(26.0, 16.0), 6.0),
      // Swapped radii.
      (Point::new(26.0, 16.0), 6.0, Point::new(2.0, 16.0), 3.0),
      // Equal radii: the strip.
      (Point::new(4.0, 10.0), 5.0, Point::new(24.0, 20.0), 5.0),
      // Concentric with an inner radius.
      (Point::new(16.0, 16.0), 4.0, Point::new(16.0, 16.0), 12.0),
    ];

    for (start, start_radius, end, end_radius) in cases {
      let shape = GradientShape::Conical {
        start,
        start_radius,
        end,
        end_radius,
      };
      let gradient = svg_gradient(shape, &stops, SpreadMethod::Pad, Affine::IDENTITY).unwrap();

      for y in 0..32 {
        let ours = row(&gradient, y, 32);

        for (x, a) in ours.iter().enumerate() {
          let b = &conical_reference(shape, &stops, x as u32, y as u32);

          assert!(
            a.iter().zip(b).all(|(p, q)| p.abs_diff(*q) <= 1),
            "{shape:?} at ({x}, {y}): {a:?} against {b:?}"
          );
        }
      }
    }
  }
}
