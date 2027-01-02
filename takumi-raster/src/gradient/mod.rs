//! The linear, two-point conical and sweep gradients of Skia's `SkGradientBaseShader`, as its raster
//! pipeline runs them, and the CSS gradients Blink builds on them. A gradient whose stages all have
//! a `lowp` form rounds each color to 8 bits, and the rest, dithered ones included, carry floats to
//! the blend.

mod color_space;
mod css;
mod interpolation;
mod runs;

pub(crate) use interpolation::Interpolation;

use std::{
  array::from_fn,
  sync::{
    OnceLock,
    atomic::{AtomicUsize, Ordering},
  },
};

use crate::{
  blend::unorm_to_byte,
  mul_div_255,
  pipeline::{F, LANES, Rgba, lanes, round_byte, seed_and_map, store_pixels},
};
use color_space::XformSteps;
use runs::{ColorRuns, lowp_byte};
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
  fill: Fill,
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
  /// How many pixels were shaded before the `runs`.
  shaded: AtomicUsize,
  runs: OnceLock<Option<ColorRuns>>,
}

/// The output of the high-precision pipeline before it reaches the blend or the canvas.
enum HighpRow<'a> {
  Bytes(&'a mut [[u8; 4]]),
  Floats(&'a mut [[f32; 4]]),
}

/// The stage `AppendGradientFillStages` appends for a gradient's stops.
enum Fill {
  /// `evenly_spaced_2_stop_gradient`: the colors `factor * t + bias`.
  TwoStops { factor: [f32; 4], bias: [f32; 4] },
  /// `evenly_spaced_gradient`: interval `i` of the evenly spaced ones holds the colors
  /// `factors[i] * t + biases[i]`, and the last entry the color at 1.
  EvenlySpaced {
    factors: Vec<[f32; 4]>,
    biases: Vec<[f32; 4]>,
  },
  /// `gradient`.
  Stops(Intervals),
}

/// `AppendGradientFillStages`' arbitrary-stop equations: `starts[i]` starts interval `i`, whose
/// colors are `factors[i] * t + biases[i]`, for `i >= 1`. Interval 0 holds the color before the
/// first stop.
struct Intervals {
  starts: Vec<f32>,
  factors: Vec<[f32; 4]>,
  biases: Vec<[f32; 4]>,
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
      fill: Fill::new(positions.as_deref(), &colors),
      interpolation,
      steps_to_srgb: Box::new(interpolation.steps_to_srgb()),
      colors_are_opaque,
      opaque: colors_are_opaque,
      dither,
      shaded: AtomicUsize::new(0),
      runs: OnceLock::new(),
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
  #[cfg_attr(target_arch = "wasm32", inline(never))]
  #[cfg_attr(not(target_arch = "wasm32"), optimize(speed))]
  pub(crate) fn shade_row(&self, x: i32, y: i32, out: &mut [[u8; 4]]) {
    if self.needs_highp() {
      self.shade_highp(x, y, HighpRow::Bytes(out));
      return;
    }

    let Some(runs) = self.runs(out.len()) else {
      self.shade_lowp_row(x, y, out);
      return;
    };

    if (runs.len() <= usize::from(self.most_runs_to_fill())
      || (cfg!(target_arch = "wasm32")
        && matches!(self.kind, Kind::Linear)
        && self.spread == SpreadMethod::Pad
        && runs.len() <= out.len()))
      && self.fill_row(runs, x, y, out)
    {
      return;
    }

    self.shade_runs_row(runs, x, y, out);
  }

  #[cfg_attr(target_arch = "wasm32", inline(never))]
  #[optimize(speed)]
  fn shade_lowp_row(&self, x: i32, y: i32, out: &mut [[u8; 4]]) {
    for (chunk, pixels) in out.chunks_mut(LANES).enumerate() {
      let t = self.t_at(x + (chunk * LANES) as i32, y, &mut [true; LANES]);
      self.shade_lowp(&t, pixels);
    }
  }

  #[cfg_attr(target_arch = "wasm32", inline(never))]
  fn shade_runs_row(&self, runs: &ColorRuns, x: i32, y: i32, out: &mut [[u8; 4]]) {
    for (chunk, pixels) in out.chunks_mut(LANES).enumerate() {
      let t = self.t_at(x + (chunk * LANES) as i32, y, &mut [true; LANES]);

      if t.iter().all(|t| t.is_finite()) {
        pixels.copy_from_slice(&runs.colors(&t)[..pixels.len()]);
      } else {
        self.shade_lowp(&t, pixels);
      }
    }
  }

  /// The most runs of one color that filling them is worth it for: none unless `t` changes evenly
  /// along a row and `Pad` alone tiles it.
  fn most_runs_to_fill(&self) -> u16 {
    match (&self.kind, self.spread) {
      (Kind::Linear, SpreadMethod::Pad) => ColorRuns::most_to_fill(self.device_to_unit.a),
      _ => 0,
    }
  }

  /// Fills a row from `runs`, or reports that its `t` overflows, which only the stages color.
  #[cfg_attr(target_arch = "wasm32", inline(never))]
  #[optimize(speed)]
  fn fill_row(&self, runs: &ColorRuns, x: i32, y: i32, out: &mut [[u8; 4]]) -> bool {
    let matrix = &self.device_to_unit;
    // As `seed_and_map` has it.
    let row_x = (y as f32 + 0.5) * matrix.c + matrix.x;
    let t = |pixel: usize| (x as f32 + pixel as i32 as f32 + 0.5) * matrix.a + row_x;
    let finite = t(0).is_finite() && t(out.len()).is_finite();

    if finite {
      runs.fill(t, matrix.a, out);
    }
    finite
  }

  /// The runs of one color, once the gradient has shaded about as many pixels as finding them
  /// costs. A lookup beats the stages only in WebAssembly, where they run one lane at a time.
  fn runs(&self, pixels: usize) -> Option<&ColorRuns> {
    const WORTH: usize = 1 << 14;

    if self.shaded.load(Ordering::Relaxed) < WORTH {
      self.shaded.fetch_add(pixels, Ordering::Relaxed);
      return None;
    }

    self
      .runs
      .get_or_init(|| {
        let most = if cfg!(target_arch = "wasm32") {
          u16::MAX
        } else {
          self.most_runs_to_fill()
        };

        if most == 0 {
          return None;
        }
        ColorRuns::new(self, most)
      })
      .as_ref()
  }

  /// The `lowp` stages from the `gradient` stage on: the pixels of the first `pixels.len()` lanes'
  /// `t`.
  #[inline(always)]
  fn shade_lowp(&self, t: &F, pixels: &mut [[u8; 4]]) {
    let premul = !self.interpolation.premultiplied && !self.colors_are_opaque;
    let color = self.fill.colors(t);
    let [mut red, mut green, mut blue, alpha] = [&color.r, &color.g, &color.b, &color.a]
      .map(|channel| lanes(|lane| lowp_byte(channel[lane])));

    if premul {
      // `lowp`'s `premul`.
      for channel in [&mut red, &mut green, &mut blue] {
        *channel = lanes(|lane| u32::from(mul_div_255(channel[lane] as u8, alpha[lane] as u8)));
      }
    }

    store_pixels([red, green, blue, alpha], pixels);
  }

  /// The high-precision colors the blend receives after clamping.
  pub(crate) fn shade_row_highp(&self, x: i32, y: i32, out: &mut [[f32; 4]]) {
    self.shade_highp(x, y, HighpRow::Floats(out));
  }

  #[inline(never)]
  #[optimize(speed)]
  fn shade_highp(&self, x: i32, y: i32, mut row: HighpRow<'_>) {
    let len = match &row {
      HighpRow::Bytes(out) => out.len(),
      HighpRow::Floats(out) => out.len(),
    };

    for start in (0..len).step_by(LANES) {
      let end = (start + LANES).min(len);
      let first = x + start as i32;
      let (mut color, defined) = self.colors_at(first, y);

      self.highp_stages(&mut color, &defined, first, y);
      match &mut row {
        HighpRow::Bytes(out) => {
          let bytes = [&color.r, &color.g, &color.b, &color.a]
            .map(|channel| lanes(|lane| round_byte(channel[lane] * 255.0)));
          store_pixels(bytes, &mut out[start..end]);
        }
        HighpRow::Floats(out) => {
          color.clamp_01();
          for (lane, pixel) in out[start..end].iter_mut().enumerate() {
            *pixel = color.lane(lane);
          }
        }
      }
    }
  }

  /// The `highp` stages after the `gradient` stage on `color`, the lanes from device pixel `(x, y)`,
  /// with the lanes `defined` leaves out cleared as `apply_vector_mask` clears them.
  #[inline(always)]
  fn highp_stages(&self, color: &mut Rgba, defined: &[bool; LANES], x: i32, y: i32) {
    self
      .interpolation
      .to_premultiplied_srgb(color, self.colors_are_opaque, &self.steps_to_srgb);

    if matches!(self.kind, Kind::Strip { .. } | Kind::Focal(_)) {
      color.apply_mask(defined);
    }
    if self.dither {
      dither(color, x, y);
      clamp_to_alpha(color);
    }
  }

  /// The colors the stages interpolate over the [`LANES`] pixels from device pixel `(x, y)` on,
  /// and the lanes where a conical gradient is defined.
  #[inline(always)]
  fn colors_at(&self, x: i32, y: i32) -> (Rgba, [bool; LANES]) {
    let mut defined = [true; LANES];
    let t = self.t_at(x, y, &mut defined);

    (self.fill.colors(&t), defined)
  }

  /// The tiled `t` of the [`LANES`] pixels from device pixel `(x, y)` on, clearing `defined` where
  /// a conical gradient is not.
  #[inline(always)]
  fn t_at(&self, x: i32, y: i32, defined: &mut [bool; LANES]) -> F {
    let (ux, uy) = seed_and_map(&self.device_to_unit, x, y);
    let mut t = self.t(ux, uy, defined);

    self.tile(&mut t);
    t
  }

  /// The gradient's `t` at each lane's `(x, y)` of its unit space, clearing `defined` where a
  /// conical gradient is undefined.
  #[inline(always)]
  fn t(&self, x: F, y: F, defined: &mut [bool; LANES]) -> F {
    match self.kind {
      Kind::Linear => x,
      _ => self.t_non_linear(x, y, defined),
    }
  }

  #[cfg_attr(target_arch = "wasm32", inline(never))]
  fn t_non_linear(&self, x: F, y: F, defined: &mut [bool; LANES]) -> F {
    match self.kind {
      Kind::Linear => x,
      Kind::Radial { scale, bias } => {
        let radius: F = lanes(|lane| (x[lane] * x[lane] + y[lane] * y[lane]).sqrt());

        lanes(|lane| radius[lane] * scale + bias)
      }
      Kind::Strip { r0_squared } => lanes(|lane| {
        let t = x[lane] + (r0_squared - y[lane] * y[lane]).sqrt();

        defined[lane] = !t.is_nan();
        t
      }),
      Kind::Focal(focal) => lanes(|lane| {
        focal.t(x[lane], y[lane]).unwrap_or_else(|| {
          defined[lane] = false;
          0.0
        })
      }),
      Kind::Sweep { scale, bias } => {
        let angle: F = lanes(|lane| xy_to_unit_angle(x[lane], y[lane]));

        lanes(|lane| angle[lane] * scale + bias)
      }
    }
  }

  /// `clamp_x_1`, `repeat_x_1` or `mirror_x_1`. `Pad` leaves `t` as it is unless the gradient
  /// [`clamps`](Self::clamps), since the outer intervals hold the end colors.
  #[inline(always)]
  fn tile(&self, t: &mut F) {
    match self.spread {
      SpreadMethod::Pad if !self.clamps => {}
      SpreadMethod::Pad => {
        for t in t {
          *t = t.clamp(0.0, 1.0);
        }
      }
      _ => self.tile_non_pad(t),
    }
  }

  #[cfg_attr(target_arch = "wasm32", inline(never))]
  fn tile_non_pad(&self, t: &mut F) {
    match self.spread {
      SpreadMethod::Pad => {}
      SpreadMethod::Repeat => {
        for t in t {
          *t = (*t - t.floor()).clamp(0.0, 1.0);
        }
      }
      SpreadMethod::Reflect => {
        for t in t {
          *t = (((*t - 1.0) - 2.0 * ((*t - 1.0) * 0.5).floor()) - 1.0)
            .abs()
            .clamp(0.0, 1.0);
        }
      }
    }
  }
}

/// The `dither` stage at an 8-bit destination's rate: device pixel `(x + lane, y)`'s entry of an
/// 8x8 ordered pattern, within half a step either way, added to each color channel. The stage's
/// clamp is [`clamp_to_alpha`].
#[inline(always)]
fn dither(color: &mut Rgba, x: i32, y: i32) {
  const RATE: f32 = 1.0 / 255.0;

  let offsets: F = lanes(|lane| {
    // A lane past the row's end can pass `i32::MAX`, and its pixel is never stored.
    let x = (x as u32).wrapping_add(lane as u32);
    let y = y as u32 ^ x;
    let entry =
      (y & 1) << 5 | (x & 1) << 4 | (y & 2) << 2 | (x & 2) << 1 | (y & 4) >> 1 | (x & 4) >> 2;

    (entry as f32 * (2.0 / 128.0) - 63.0 / 128.0) * RATE
  });

  for channel in [&mut color.r, &mut color.g, &mut color.b] {
    for (value, offset) in channel.iter_mut().zip(offsets) {
      *value += offset;
    }
  }
}

/// Each color channel clamped to 0 to the alpha, as the `dither` stage ends.
#[inline(always)]
fn clamp_to_alpha(color: &mut Rgba) {
  color.map_rgb(|channel, alpha| channel.min(alpha).max(0.0));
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

impl Fill {
  /// The stage for `colors` at `positions`, or evenly spaced at `None`.
  fn new(positions: Option<&[f32]>, colors: &[[f32; 4]]) -> Self {
    let Some(positions) = positions else {
      return Self::evenly_spaced(colors);
    };

    Self::Stops(Intervals::new(positions, colors))
  }

  /// `init_stop_evenly` between each pair of `colors`, or the two-stop stage for two.
  fn evenly_spaced(colors: &[[f32; 4]]) -> Self {
    if let [left, right] = colors {
      return Self::TwoStops {
        factor: from_fn(|channel| right[channel] - left[channel]),
        bias: *left,
      };
    }

    let gaps = (colors.len() - 1) as f32;
    let mut factors = Vec::with_capacity(colors.len());
    let mut biases = Vec::with_capacity(colors.len());

    for (stop, pair) in colors.windows(2).enumerate() {
      let factor: [f32; 4] = from_fn(|channel| (pair[1][channel] - pair[0][channel]) * gaps);

      factors.push(factor);
      biases.push(from_fn(|channel| {
        pair[0][channel] - factor[channel] * (stop as f32 / gaps)
      }));
    }
    // `add_const_color`.
    factors.push([0.0; 4]);
    biases.push(colors[colors.len() - 1]);

    Self::EvenlySpaced { factors, biases }
  }

  /// The interval each lane's `t` falls in.
  #[inline(always)]
  fn intervals(&self, t: &F) -> [u32; LANES] {
    match self {
      Self::TwoStops { .. } => [0; LANES],
      Self::EvenlySpaced { factors, .. } => {
        let last = (factors.len() - 1) as u32;
        // `t` lies in [0, 1], which `clamp_x_1` or a tiling stage pins it to.
        lanes(|lane| ((t[lane] * last as f32) as u32).min(last))
      }
      Self::Stops(intervals) => {
        let starts = &intervals.starts[1..];
        const LINEAR_STOPS: usize = 16;
        if starts.len() > LINEAR_STOPS {
          return lanes(|lane| starts.partition_point(|&start| t[lane] >= start) as u32);
        }

        let mut indices = [0; LANES];
        for &start in starts {
          for (index, &sample) in indices.iter_mut().zip(t) {
            *index += u32::from(sample >= start);
          }
        }
        indices
      }
    }
  }

  /// The stage's colors at each lane's `t`.
  #[inline(always)]
  fn colors(&self, t: &F) -> Rgba {
    match self {
      Self::TwoStops { factor, bias } => equation(t, factor, bias),
      Self::EvenlySpaced { factors, biases }
      | Self::Stops(Intervals {
        factors, biases, ..
      }) => lookup(t, &self.intervals(t), factors, biases),
    }
  }
}

impl Intervals {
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
    let mut starts = vec![0.0];
    let mut factors = vec![[0.0; 4]];
    let mut biases = vec![colors[first]];
    let mut t_left = positions[first];
    let mut color_left = colors[first];

    for index in first..last {
      let t_right = positions[index + 1];
      let color_right = colors[index + 1];

      if t_left < t_right {
        let scale = 1.0 / (t_right - t_left);

        if scale.is_finite() {
          let factor: [f32; 4] =
            from_fn(|channel| (color_right[channel] - color_left[channel]) * scale);

          starts.push(t_left);
          factors.push(factor);
          biases.push(from_fn(|channel| {
            color_left[channel] - factor[channel] * t_left
          }));
        }
      }

      t_left = t_right;
      color_left = color_right;
    }

    starts.push(t_left);
    factors.push([0.0; 4]);
    biases.push(color_left);

    Self {
      starts,
      factors,
      biases,
    }
  }
}

/// Each lane's color on the one equation `factor * t + bias`.
#[inline(always)]
fn equation(t: &F, factor: &[f32; 4], bias: &[f32; 4]) -> Rgba {
  Rgba::from_channels(|channel| lanes(|lane| t[lane] * factor[channel] + bias[channel]))
}

/// `gradient_lookup`: each lane's color on the equation `factors[index] * t + biases[index]`.
#[inline(always)]
fn lookup(t: &F, index: &[u32; LANES], factors: &[[f32; 4]], biases: &[[f32; 4]]) -> Rgba {
  let first = index[0];

  // Neighboring pixels mostly share an interval, whose equation then loads once for all lanes.
  if index
    .iter()
    .fold(0, |differing, &index| differing | (index ^ first))
    == 0
  {
    return equation(t, &factors[first as usize], &biases[first as usize]);
  }

  Rgba::from_channels(|channel| {
    let factor: F = lanes(|lane| factors[index[lane] as usize][channel]);
    let bias: F = lanes(|lane| biases[index[lane] as usize][channel]);

    lanes(|lane| t[lane] * factor[lane] + bias[lane])
  })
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

  #[test]
  fn arbitrary_stop_lookup_matches_the_lane_counts() {
    let fill = Fill::new(Some(&[0.2, 0.5, 0.5, 0.8]), &[RED, BLUE, RED, LIME]);
    let Fill::Stops(ref intervals) = fill else {
      panic!("expected uneven stops");
    };
    let samples = [f32::NAN, -1.0, 0.2, 0.5f32.next_down(), 0.5, 0.8, 2.0];

    for chunk in samples.chunks(LANES) {
      let t = lanes(|lane| chunk[lane % chunk.len()]);
      let expected = lanes(|lane| {
        intervals.starts[1..]
          .iter()
          .filter(|&&start| t[lane] >= start)
          .count() as u32
      });
      assert_eq!(fill.intervals(&t), expected);
    }

    let positions: Vec<_> = (0..40).map(|i| (i / 2) as f32 / 20.0).collect();
    let colors: Vec<_> = [RED, BLUE]
      .into_iter()
      .cycle()
      .take(positions.len())
      .collect();
    let fill = Fill::new(Some(&positions), &colors);
    let Fill::Stops(ref intervals) = fill else {
      panic!("expected uneven stops");
    };
    assert!(intervals.starts.len() > 17);

    for chunk in samples.chunks(LANES) {
      let t = lanes(|lane| chunk[lane % chunk.len()]);
      let expected = lanes(|lane| {
        intervals.starts[1..]
          .iter()
          .filter(|&&start| t[lane] >= start)
          .count() as u32
      });
      assert_eq!(fill.intervals(&t), expected);
    }
  }

  const SVG: Interpolation = Interpolation {
    color_space: takumi_core::style::ColorSpace::Srgb,
    hue_direction: takumi_core::style::HueDirection::Shorter,
    premultiplied: false,
  };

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

      dither(&mut color, x, y);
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

    dither(&mut color, 0, 0);
    clamp_to_alpha(&mut color);
    assert_eq!(color.lane(0).map(unorm_to_byte), [128, 0, 0, 128]);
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
        .then_some(c / (2.0 * b))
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

  /// `t` squares past the largest float in the first gradient and has no value in the second.
  #[test]
  fn a_row_whose_t_overflows_keeps_to_the_stages() -> Result<(), Option<[u8; 4]>> {
    let stops = [
      stop(0.0, [1.0, 0.0, 0.0, 1.0]),
      stop(0.3, [0.0, 1.0, 0.0, 1.0]),
      stop(1.0, [0.0, 0.0, 1.0, 1.0]),
    ];
    let center = Point::new(-1e20, 0.0);
    let radial = GradientShape::Conical {
      start: center,
      start_radius: 0.0,
      end: center,
      end_radius: 1.0,
    };
    let linear = GradientShape::Linear {
      start: Point::new(0.0, 0.0),
      end: Point::new(0.0, 0.0001),
    };
    let squash = Affine {
      d: 1e-38,
      y: 1.0,
      ..Affine::IDENTITY
    };

    for (shape, matrix) in [(radial, Affine::IDENTITY), (linear, squash)] {
      let gradient = Gradient::new(shape, &stops, SpreadMethod::Pad, SVG, matrix, false)?;
      let row = || {
        let mut row = [[0; 4]; 40];

        gradient.shade_row(0, 0, &mut row);
        row
      };
      let stages = row();

      assert!(
        gradient
          .runs
          .set(ColorRuns::new(&gradient, u16::MAX))
          .is_ok()
      );
      gradient.shaded.store(usize::MAX, Ordering::Relaxed);
      assert_eq!(row(), stages, "{shape:?}");
    }

    Ok(())
  }

  /// A row the stages shade and one filled or looked up from the runs hold the same pixels,
  /// whichever way the gradient runs.
  #[test]
  fn color_runs_match_the_stages() -> Result<(), Option<[u8; 4]>> {
    let near = [
      stop(0.0, [0.06, 0.09, 0.16, 1.0]),
      stop(1.0, [0.19, 0.18, 0.5, 1.0]),
    ];
    let even = [
      stop(0.0, [1.0, 0.0, 0.0, 1.0]),
      stop(0.5, [0.0, 1.0, 0.0, 1.0]),
      stop(1.0, [0.0, 0.0, 1.0, 1.0]),
    ];
    let hard = [
      stop(0.0, [0.0, 1.0, 1.0, 1.0]),
      stop(0.0, [1.0, 0.0, 0.0, 1.0]),
      stop(0.5, [0.0, 1.0, 0.0, 0.2]),
      stop(0.5, [0.0, 0.0, 1.0, 1.0]),
      stop(0.75, [1.0, 1.0, 1.0, 0.0]),
    ];
    let shapes = [
      ((0.0, 0.0), (1200.0, 630.0)),
      ((900.0, 20.0), (-300.0, 400.0)),
      ((100.0, 0.0), (100.5, 3.0)),
      ((400.0, -50.0), (401.0, 90_000.0)),
    ]
    .map(
      |(start, end): ((f32, f32), (f32, f32))| GradientShape::Linear {
        start: Point::new(start.0, start.1),
        end: Point::new(end.0, end.1),
      },
    );
    let radial = GradientShape::Conical {
      start: Point::new(600.0, 300.0),
      start_radius: 0.0,
      end: Point::new(600.0, 300.0),
      end_radius: 500.0,
    };

    for stops in [&near[..], &even, &hard] {
      for spread in [
        SpreadMethod::Pad,
        SpreadMethod::Repeat,
        SpreadMethod::Reflect,
      ] {
        for shape in shapes.into_iter().chain([radial]) {
          let gradient = Gradient::new(shape, stops, spread, SVG, Affine::IDENTITY, false)?;
          let row = |y| {
            let mut row = vec![[0; 4]; 1203];

            gradient.shade_row(-1, y, &mut row);
            row
          };
          let rows = || (0..630).step_by(63).map(row).collect::<Vec<_>>();
          let stages = rows();

          assert!(
            gradient
              .runs
              .set(ColorRuns::new(&gradient, u16::MAX))
              .is_ok()
          );
          gradient.shaded.store(usize::MAX, Ordering::Relaxed);
          assert!(gradient.runs(0).is_some());
          assert!(rows() == stages, "{shape:?} {spread:?}");
        }
      }
    }

    Ok(())
  }
}
