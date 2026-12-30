//! CSS gradients as writer shadings.

use takumi_core::{
  context::BoxStyle,
  geometry::{Point, Size},
  paint::{ColorStop, GradientLine, ResolvedGradient, SpreadMethod},
  path::{Path, PathBuilder},
  style::{Affine, BackgroundImage, Color},
};

use crate::{
  filter::{ColorFilter, filtered},
  paint::normalized,
  writer::{
    color::rgb,
    geom::rotation_at,
    num::NormalizedF32,
    paint::{
      LinearGradient as PdfLinearGradient, Paint, RadialGradient as PdfRadialGradient, Stop,
      SweepGradient,
    },
  },
};

/// Where a gradient layer draws one tile, and what its colours go through.
pub(crate) struct GradientTile<'a> {
  pub(crate) context: &'a BoxStyle,
  pub(crate) filter: Option<&'a ColorFilter>,
  pub(crate) size: Size<f32>,
  pub(crate) at: Point<f32>,
  /// The default space of the stream it draws in, per PDF 32000-1 8.7.3.1.
  pub(crate) space: Affine,
}

impl GradientTile<'_> {
  /// The paint of `image`, with the clip it paints opaque through when it needs one instead of a
  /// soft mask.
  pub(crate) fn paint(&self, image: &BackgroundImage) -> Option<(Paint, Option<Path>)> {
    let context = self.context;
    let gradient =
      ResolvedGradient::new(image, self.size, context.zoom(), context.current_color())?;

    match gradient.line {
      GradientLine::Linear { start, end } => self.linear(&gradient, self.at + start, self.at + end),
      GradientLine::Radial { center, radii } => {
        let center = self.at + center;
        let extent = radii.width.max(1e-6);
        let paint = PdfRadialGradient {
          fx: 0.0,
          fy: 0.0,
          fr: 0.0,
          cx: 0.0,
          cy: 0.0,
          cr: extent,
          transform: self.space
            * Affine::translation(center.x, center.y)
            * Affine::scale(1.0, radii.height.max(1e-6) / extent),
          // PDF radial shadings cannot repeat.
          stops: self.stops(&gradient.stops_between(0.0, 1.0)),
        };

        Some((paint.into(), None))
      }
      GradientLine::Conic { center, from } => {
        let Point { x: cx, y: cy } = self.at + center;
        let paint = SweepGradient {
          cx,
          cy,
          start_angle: 0.0,
          end_angle: 360.0,
          transform: self.space * rotation_at(from - 90.0, cx, cy),
          spread_method: SpreadMethod::Pad,
          stops: self.stops(&gradient.stops_between(0.0, 1.0)),
        };

        Some((paint.into(), None))
      }
    }
  }

  fn linear(
    &self,
    gradient: &ResolvedGradient,
    start: Point<f32>,
    end: Point<f32>,
  ) -> Option<(Paint, Option<Path>)> {
    let even = gradient.even_stops();
    let length = gradient.line.length();
    let positioned: Vec<(f32, [u8; 4])> = gradient
      .stops
      .iter()
      .map(|&(offset, color)| {
        let color = Color(color.map(|channel| (channel * 255.0).round() as u8));

        (offset * length, filtered(self.filter, color))
      })
      .collect();
    let repeating = even.spread == SpreadMethod::Repeat;
    let mut stops = self.stops(&even.stops);
    let mut clip = None;

    if let Some(runs) = opaque_runs(&positioned, repeating, length) {
      if runs.is_empty() {
        return None;
      }

      // Across the gradient line, far enough to cover the box either side.
      let far = (self.size.width + self.size.height) / length.max(1e-6);
      let across = Point::new((start.y - end.y) * far, (end.x - start.x) * far);
      let mut builder = PathBuilder::new();

      // The clip, not a soft mask, carries the alpha.
      make_opaque(&mut stops);
      for run in runs {
        let [from, to] = run.map(|at| start.lerp(end, at / length.max(1e-6)));

        builder.move_to(from.x + across.x, from.y + across.y);
        builder.line_to(to.x + across.x, to.y + across.y);
        builder.line_to(to.x - across.x, to.y - across.y);
        builder.line_to(from.x - across.x, from.y - across.y);
        builder.close();
      }
      clip = builder.finish();
    }

    let [from, to] = [even.start, even.end].map(|at| start.lerp(end, at));
    let paint = PdfLinearGradient {
      x1: from.x,
      y1: from.y,
      x2: to.x,
      y2: to.y,
      transform: self.space,
      spread_method: even.spread,
      stops,
    };

    Some((paint.into(), clip))
  }

  /// Writer stops as the filter leaves them.
  fn stops(&self, stops: &[ColorStop]) -> Vec<Stop> {
    stops
      .iter()
      .map(|stop| {
        let [red, green, blue, alpha] = filtered(self.filter, stop.color);

        Stop {
          offset: NormalizedF32::new(stop.offset.clamp(0.0, 1.0)).unwrap_or(NormalizedF32::ZERO),
          color: rgb::Color::new(red, green, blue).into(),
          opacity: normalized(f32::from(alpha) / 255.0),
        }
      })
      .collect()
  }
}

/// Makes `stops` opaque, transparent ones in the colors beside them, which the edge of a clip can
/// touch.
fn make_opaque(stops: &mut [Stop]) {
  let clear = |stop: &Stop| stop.opacity == NormalizedF32::ZERO;

  for index in 1..stops.len() {
    if clear(&stops[index]) {
      stops[index].color = stops[index - 1].color;
    }
  }
  for index in (1..stops.len()).rev() {
    if clear(&stops[index - 1]) && (!clear(&stops[index]) || stops[..index].iter().all(clear)) {
      stops[index - 1].color = stops[index].color;
    }
  }
  for stop in stops {
    stop.opacity = NormalizedF32::ONE;
  }
}

/// The stretches of a gradient's axis, from `0` to `axis_length`, that `stops` paint opaque,
/// when each stop is opaque or transparent and the alpha changes only at hard stops. Drawing the
/// gradient opaque clipped to them then needs no soft mask, which Apple's PDF renderer can draw
/// wrong, as macOS does under a background clipped to text. `None` when the alpha blends or never
/// drops to zero.
fn opaque_runs(
  stops: &[(f32, [u8; 4])],
  repeating: bool,
  axis_length: f32,
) -> Option<Vec<[f32; 2]>> {
  // How many periods a repeating gradient tiles before it keeps its soft mask instead.
  const MAX_RUNS: usize = 512;

  let opaque = |stop: &(f32, [u8; 4])| stop.1[3] == u8::MAX;
  let binary = stops.iter().all(|stop| matches!(stop.1[3], 0 | u8::MAX));
  let hard = stops
    .windows(2)
    .all(|pair| opaque(&pair[0]) == opaque(&pair[1]) || pair[0].0 >= pair[1].0);
  let (first, last) = (stops.first()?, stops.last()?);

  if !binary || !hard || stops.iter().all(opaque) {
    return None;
  }

  // The runs of one pass along the stops, the padded ends reaching past the axis.
  let (before, after) = if repeating {
    (first.0, last.0)
  } else {
    (f32::NEG_INFINITY, f32::INFINITY)
  };
  let mut runs: Vec<[f32; 2]> = Vec::new();
  let mut start = opaque(first).then_some(before);

  for pair in stops.windows(2) {
    match (opaque(&pair[0]), opaque(&pair[1])) {
      (false, true) => start = Some(pair[1].0),
      (true, false) => runs.extend(start.take().map(|start| [start, pair[0].0])),
      _ => {}
    }
  }
  runs.extend(start.map(|start| [start, after]));

  if !repeating || runs.is_empty() {
    return Some(clamp_runs(runs, axis_length));
  }

  let period = last.0 - first.0;

  if period <= 0.0 {
    return None;
  }

  // From the first period whose end reaches the axis to the last whose start is still on it.
  let shifts = (-last.0 / period).floor() as i64..=((axis_length - first.0) / period).ceil() as i64;
  let mut tiled = Vec::new();

  for shift in shifts {
    for [start, end] in &runs {
      tiled.push([start + shift as f32 * period, end + shift as f32 * period]);
    }
    if tiled.len() > MAX_RUNS {
      return None;
    }
  }

  Some(clamp_runs(tiled, axis_length))
}

/// `runs` kept to the axis, a pixel past each end, with touching runs joined.
fn clamp_runs(runs: Vec<[f32; 2]>, axis_length: f32) -> Vec<[f32; 2]> {
  let mut clamped: Vec<[f32; 2]> = Vec::new();

  for [start, end] in runs {
    let [start, end] = [start.max(-1.0), end.min(axis_length + 1.0)];

    if start >= end {
      continue;
    }
    match clamped.last_mut() {
      Some(previous) if previous[1] >= start => previous[1] = previous[1].max(end),
      _ => clamped.push([start, end]),
    }
  }
  clamped
}

#[cfg(test)]
mod tests {
  use super::opaque_runs;

  const CLEAR: [u8; 4] = [0, 0, 0, 0];
  const YELLOW: [u8; 4] = [244, 239, 58, 255];

  #[test]
  fn a_highlighter_paints_only_past_its_hard_stops() {
    assert_eq!(
      opaque_runs(&[(34.0, CLEAR), (34.0, YELLOW)], false, 62.0),
      Some(vec![[34.0, 63.0]])
    );
    assert_eq!(
      opaque_runs(
        &[(58.0, CLEAR), (58.0, YELLOW), (92.0, YELLOW), (92.0, CLEAR)],
        false,
        100.0
      ),
      Some(vec![[58.0, 92.0]])
    );
  }

  #[test]
  fn an_alpha_that_blends_keeps_the_soft_mask() {
    let half = [244, 239, 58, 128];

    assert_eq!(
      opaque_runs(&[(0.0, YELLOW), (100.0, CLEAR)], false, 100.0),
      None
    );
    assert_eq!(
      opaque_runs(&[(0.0, half), (100.0, half)], false, 100.0),
      None
    );
    assert_eq!(
      opaque_runs(&[(0.0, YELLOW), (100.0, YELLOW)], false, 100.0),
      None
    );
  }

  #[test]
  fn repeating_stripes_tile_their_runs_across_the_axis() {
    let stripes = [(0.0, YELLOW), (10.0, YELLOW), (10.0, CLEAR), (20.0, CLEAR)];

    assert_eq!(
      opaque_runs(&stripes, true, 45.0),
      Some(vec![[0.0, 10.0], [20.0, 30.0], [40.0, 46.0]])
    );

    let late = [(20.0, YELLOW), (30.0, YELLOW), (30.0, CLEAR), (40.0, CLEAR)];

    assert_eq!(
      opaque_runs(&late, true, 45.0),
      Some(vec![[0.0, 10.0], [20.0, 30.0], [40.0, 46.0]])
    );
  }

  #[test]
  fn a_clear_repeating_gradient_has_no_runs_to_tile() {
    assert_eq!(
      opaque_runs(&[(0.0, CLEAR), (0.000_001, CLEAR)], true, 1000.0),
      Some(Vec::new())
    );
  }
}
