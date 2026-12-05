//! The linear and two-point conical gradients of Skia's `SkGradientBaseShader`, as its
//! high-precision raster pipeline runs them. Approximate: a shaded pixel rounds to 8 bits before it
//! blends, where Skia blends a gradient's pixels in floats.
//! Gradients are not dithered, where Blink requests dithering (`gradient.cc`), so a shallow ramp can
//! band.

use crate::blend::unorm_to_byte;
use takumi_core::{
  geometry::Point,
  math::{NEARLY_ZERO, nearly_zero},
  paint::SpreadMethod,
  style::Affine,
};

/// How many pixels [`Gradient::shade_row`] carries through each stage at once.
const SHADE_CHUNK: usize = 64;

/// Skia's `SkGradientBaseShader::kDegenerateThreshold`.
const DEGENERATE_THRESHOLD: f32 = 1.0 / (1 << 15) as f32;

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
}

/// A gradient shader, built as `SkShaders::LinearGradient` and `SkShaders::TwoPointConicalGradient`
/// build theirs.
pub(crate) struct Gradient {
  /// Maps a device pixel center into the space `kind` reads `t` from.
  device_to_unit: Affine,
  kind: Kind,
  spread: SpreadMethod,
  intervals: Intervals,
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
  /// `xy_to_radius`, then `t * scale + bias`.
  Radial { scale: f32, bias: f32 },
  /// `xy_to_2pt_conical_strip` with `r0` squared.
  Strip { r0_squared: f32 },
  /// The focal stages of `SkConicalGradient::appendGradientStages`.
  Focal(Focal),
}

/// Skia's `SkConicalGradient::FocalData`.
#[derive(Clone, Copy, Debug)]
struct Focal {
  inverse_r1: f32,
  focal_x: f32,
  swapped: bool,
  focal_on_circle: bool,
  well_behaved: bool,
  natively_focal: bool,
  negate_t: bool,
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
    let focal_on_circle = nearly_zero(1.0 - r1, NEARLY_ZERO);
    let well_behaved = !focal_on_circle && r1 > 1.0;
    let natively_focal = nearly_zero(focal_x, NEARLY_ZERO);
    let focal = Self {
      inverse_r1: 1.0 / r1,
      focal_x,
      swapped,
      focal_on_circle,
      well_behaved,
      natively_focal,
      negate_t: span < 0.0,
    };

    *matrix = if focal.focal_on_circle {
      Affine::scale(0.5, 0.5) * *matrix
    } else {
      Affine::scale(r1 / (r1 * r1 - 1.0), 1.0 / (r1 * r1 - 1.0).abs().sqrt()) * *matrix
    };
    *matrix = Affine::scale(span.abs(), span.abs()) * *matrix;

    Some(focal)
  }

  /// The stages from `xy_to_2pt_conical_*` to `alter_2pt_conical_unswap`: `t` at `(x, y)`, or
  /// `None` where the gradient is undefined.
  #[inline(always)]
  fn t(self, x: f32, y: f32) -> Option<f32> {
    let mut t = if self.focal_on_circle {
      x + y * y / x
    } else if self.well_behaved {
      (x * x + y * y).sqrt() - x * self.inverse_r1
    } else if self.swapped || self.negate_t {
      -(x * x - y * y).sqrt() - x * self.inverse_r1
    } else {
      (x * x - y * y).sqrt() - x * self.inverse_r1
    };

    // `mask_2pt_conical_degenerates`.
    if !self.well_behaved && (t <= 0.0 || t.is_nan()) {
      return None;
    }
    if self.negate_t {
      t = -t;
    }
    if !self.natively_focal {
      t += self.focal_x;
    }
    if self.swapped {
      t = 1.0 - t;
    }

    Some(t)
  }
}

impl Gradient {
  /// A gradient of `shape` through `stops` spreading as `spread`, drawn under `transform` from its
  /// own space to device pixels. `Err` carries the solid color a degenerate gradient paints, and
  /// `Err(None)` paints nothing.
  pub(crate) fn new(
    shape: GradientShape,
    stops: &[GradientStop],
    spread: SpreadMethod,
    transform: Affine,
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
    let (local_to_unit, kind) = match shape {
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

        (points_to_unit(start, end)?, Kind::Linear)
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

          let first = stops[0].color;
          let ring = [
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
              color: last.color,
            },
          ];

          return Self::radial(start, end_radius, &ring, spread, device_to_local);
        }
        if concentric && nearly_zero(start_radius, DEGENERATE_THRESHOLD) {
          return Self::radial(start, end_radius, stops, spread, device_to_local);
        }

        Self::conical(start, start_radius, end, end_radius)?
      }
    };

    Ok(Self::from_parts(
      local_to_unit * device_to_local,
      kind,
      stops,
      spread,
    ))
  }

  /// `SkShaders::RadialGradient` around `center` of `radius`.
  fn radial(
    center: Point<f32>,
    radius: f32,
    stops: &[GradientStop],
    spread: SpreadMethod,
    device_to_local: Affine,
  ) -> Result<Self, Option<[u8; 4]>> {
    if nearly_zero(radius, DEGENERATE_THRESHOLD) {
      return Err(Some(degenerate_color(stops, spread)));
    }

    let local_to_unit =
      Affine::scale(1.0 / radius, 1.0 / radius) * Affine::translation(-center.x, -center.y);

    Ok(Self::from_parts(
      local_to_unit * device_to_local,
      Kind::Radial {
        scale: 1.0,
        bias: 0.0,
      },
      stops,
      spread,
    ))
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
  ) -> Self {
    Self {
      device_to_unit,
      kind,
      spread,
      intervals: Intervals::new(stops),
    }
  }

  pub(crate) fn shade_row(&self, x: i32, y: i32, out: &mut [[u8; 4]]) {
    let m = self.device_to_unit;
    let py = y as f32 + 0.5;
    let c_py = m.c * py;
    let d_py = m.d * py;

    for (chunk, pixels) in out.chunks_mut(SHADE_CHUNK).enumerate() {
      let first = chunk * SHADE_CHUNK;
      let mut ts = [0.0f32; SHADE_CHUNK];
      let mut defined = [true; SHADE_CHUNK];
      let ts = &mut ts[..pixels.len()];
      let mut all_defined = true;

      match self.kind {
        Kind::Linear => {
          for (offset, t) in ts.iter_mut().enumerate() {
            let px = x as f32 + (first + offset) as f32 + 0.5;
            *t = (m.a * px + c_py) + m.x;
          }
        }
        Kind::Radial { scale, bias } => {
          for (offset, t) in ts.iter_mut().enumerate() {
            let px = x as f32 + (first + offset) as f32 + 0.5;
            let ux = (m.a * px + c_py) + m.x;
            let uy = (m.b * px + d_py) + m.y;
            *t = (ux * ux + uy * uy).sqrt() * scale + bias;
          }
        }
        Kind::Strip { r0_squared } => {
          all_defined = false;
          for (offset, (t, def)) in ts.iter_mut().zip(&mut defined).enumerate() {
            let px = x as f32 + (first + offset) as f32 + 0.5;
            let ux = (m.a * px + c_py) + m.x;
            let uy = (m.b * px + d_py) + m.y;
            let v = ux + (r0_squared - uy * uy).sqrt();
            if v.is_nan() {
              *def = false;
            } else {
              *t = v;
            }
          }
        }
        Kind::Focal(focal) => {
          if focal.well_behaved {
            for (offset, t) in ts.iter_mut().enumerate() {
              let px = x as f32 + (first + offset) as f32 + 0.5;
              let ux = (m.a * px + c_py) + m.x;
              let uy = (m.b * px + d_py) + m.y;
              let mut v = (ux * ux + uy * uy).sqrt() - ux * focal.inverse_r1;
              if focal.negate_t {
                v = -v;
              }
              if !focal.natively_focal {
                v += focal.focal_x;
              }
              if focal.swapped {
                v = 1.0 - v;
              }
              *t = v;
            }
          } else {
            all_defined = false;
            for (offset, (t, def)) in ts.iter_mut().zip(&mut defined).enumerate() {
              let px = x as f32 + (first + offset) as f32 + 0.5;
              let ux = (m.a * px + c_py) + m.x;
              let uy = (m.b * px + d_py) + m.y;
              match focal.t(ux, uy) {
                Some(value) => *t = value,
                None => *def = false,
              }
            }
          }
        }
      }

      self.tile_all(ts);

      if all_defined {
        self.intervals.shade_defined(ts, pixels);
      } else {
        for ((pixel, &t), &def) in pixels.iter_mut().zip(&*ts).zip(&defined) {
          *pixel = if def {
            premultiplied(self.intervals.color_at(t))
          } else {
            [0; 4]
          };
        }
      }
    }
  }

  /// [`Self::tile`] of every `t`, with the spread matched once.
  fn tile_all(&self, ts: &mut [f32]) {
    match self.spread {
      SpreadMethod::Pad => {}
      SpreadMethod::Repeat => {
        for t in ts {
          *t = (*t - t.floor()).clamp(0.0, 1.0);
        }
      }
      SpreadMethod::Reflect => {
        for t in ts {
          let shifted = *t - 1.0;
          *t = ((shifted - 2.0 * (shifted * 0.5).floor()) - 1.0)
            .abs()
            .clamp(0.0, 1.0);
        }
      }
    }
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
  /// The gradient constructor's stop normalization, then the equations between the stops.
  fn new(stops: &[GradientStop]) -> Self {
    let mut positions = Vec::with_capacity(stops.len() + 2);
    let mut colors = Vec::with_capacity(stops.len() + 2);

    if stops[0].position > 0.0 {
      positions.push(0.0);
      colors.push(stops[0].color);
    }

    let mut previous = 0.0;

    for stop in stops {
      let position = stop.position.clamp(previous, 1.0);

      positions.push(position);
      colors.push(stop.color);
      previous = position;
    }

    if *positions.last().unwrap_or(&1.0) != 1.0 {
      positions.push(1.0);
      colors.push(stops[stops.len() - 1].color);
    }

    positions[0] = 0.0;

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
            std::array::from_fn(|channel| (color_right[channel] - color_left[channel]) * scale);

          starts.push(t_left);
          factors.push(factor);
          biases.push(std::array::from_fn(|channel| {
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

  /// The `gradient` stage: the unpremultiplied color of the interval `t` falls in.
  #[inline(always)]
  fn color_at(&self, t: f32) -> [f32; 4] {
    let mut index = 0usize;
    for &start in &self.starts[1..] {
      index += usize::from(t >= start);
    }
    let factor = self.factors[index];
    let bias = self.biases[index];

    [
      t * factor[0] + bias[0],
      t * factor[1] + bias[1],
      t * factor[2] + bias[2],
      t * factor[3] + bias[3],
    ]
  }

  /// Shades a chunk of defined `t` values, specializing common 2- and 3-stop gradients.
  fn shade_defined(&self, ts: &[f32], out: &mut [[u8; 4]]) {
    match self.starts.as_slice() {
      [_, s1, s2] => {
        let f1 = self.factors[1];
        let [b0, b1, b2] = [self.biases[0], self.biases[1], self.biases[2]];
        let c0 = premultiplied(b0);
        let c2 = premultiplied(b2);
        let (s1, s2) = (*s1, *s2);
        for (pixel, &t) in out.iter_mut().zip(ts) {
          *pixel = if t >= s1 && t < s2 {
            premultiplied([
              t * f1[0] + b1[0],
              t * f1[1] + b1[1],
              t * f1[2] + b1[2],
              t * f1[3] + b1[3],
            ])
          } else if t < s1 && t > f32::NEG_INFINITY {
            c0
          } else if t >= s2 && t < f32::INFINITY {
            c2
          } else {
            premultiplied(self.color_at(t))
          };
        }
      }
      [_, s1, s2, s3] => {
        let [f1, f2] = [self.factors[1], self.factors[2]];
        let [b0, b1, b2, b3] = [
          self.biases[0],
          self.biases[1],
          self.biases[2],
          self.biases[3],
        ];
        let c0 = premultiplied(b0);
        let c3 = premultiplied(b3);
        let (s1, s2, s3) = (*s1, *s2, *s3);
        for (pixel, &t) in out.iter_mut().zip(ts) {
          *pixel = if t >= s1 && t < s2 {
            premultiplied([
              t * f1[0] + b1[0],
              t * f1[1] + b1[1],
              t * f1[2] + b1[2],
              t * f1[3] + b1[3],
            ])
          } else if t >= s2 && t < s3 {
            premultiplied([
              t * f2[0] + b2[0],
              t * f2[1] + b2[1],
              t * f2[2] + b2[2],
              t * f2[3] + b2[3],
            ])
          } else if t < s1 && t > f32::NEG_INFINITY {
            c0
          } else if t >= s3 && t < f32::INFINITY {
            c3
          } else {
            premultiplied(self.color_at(t))
          };
        }
      }
      _ => {
        for (pixel, &t) in out.iter_mut().zip(ts) {
          *pixel = premultiplied(self.color_at(t));
        }
      }
    }
  }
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
mod tests {
  use super::*;

  fn stop(position: f32, color: [f32; 4]) -> GradientStop {
    GradientStop { position, color }
  }

  const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
  const BLUE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

  fn row(gradient: &Gradient, y: i32, width: usize) -> Vec<[u8; 4]> {
    let mut out = vec![[0; 4]; width];

    gradient.shade_row(0, y, &mut out);
    out
  }

  #[test]
  fn a_linear_gradient_interpolates_between_its_stops() {
    let gradient = Gradient::new(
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
    let gradient = Gradient::new(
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
    let repeat = Gradient::new(shape, &stops, SpreadMethod::Repeat, Affine::IDENTITY).unwrap();
    let reflect = Gradient::new(shape, &stops, SpreadMethod::Reflect, Affine::IDENTITY).unwrap();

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
      Gradient::new(shape, &stops, SpreadMethod::Pad, Affine::IDENTITY).err(),
      Some(Some([0, 0, 255, 255]))
    );
    assert_eq!(
      Gradient::new(shape, &stops, SpreadMethod::Repeat, Affine::IDENTITY).err(),
      Some(Some([128, 0, 128, 255]))
    );
  }

  #[test]
  fn a_radial_gradient_follows_the_distance_from_its_center() {
    let gradient = Gradient::new(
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
      let gradient = Gradient::new(shape, &stops, SpreadMethod::Pad, Affine::IDENTITY).unwrap();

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

  #[test]
  fn shade_defined_matches_generic_color_at_including_non_finite_t() {
    let ts = [
      f32::NAN,
      f32::INFINITY,
      f32::NEG_INFINITY,
      -0.25,
      0.0,
      0.25,
      0.5,
      0.75,
      1.0,
      1.5,
    ];
    let stop_sets: [&[GradientStop]; 2] = [
      &[stop(0.0, RED), stop(1.0, BLUE)],
      &[
        stop(0.0, RED),
        stop(0.4, [0.0, 1.0, 0.0, 0.5]),
        stop(1.0, BLUE),
      ],
    ];

    for stops in stop_sets {
      let intervals = Intervals::new(stops);
      let mut shaded = [[0u8; 4]; 10];
      intervals.shade_defined(&ts, &mut shaded);
      for (i, &t) in ts.iter().enumerate() {
        assert_eq!(
          shaded[i],
          premultiplied(intervals.color_at(t)),
          "mismatch for {} stops at t={t}",
          stops.len()
        );
      }
    }
  }
}
