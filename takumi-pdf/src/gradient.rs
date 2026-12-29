//! CSS gradients as writer shadings.

use takumi_core::{
  context::BoxStyle,
  geometry::{Point, Size},
  paint::{ConicGradientTile, SpreadMethod},
  path::{Path, PathBuilder},
  resources::image_buffer::demultiplied,
  style::{
    Affine, BackgroundImage, Color, ConicGradient, LinearGradient, RadialGradient,
    ResolvedGradientStop,
  },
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
    match image {
      BackgroundImage::Linear(gradient) => self.linear(gradient),
      BackgroundImage::Radial(gradient) => self.radial(gradient),
      BackgroundImage::Conic(gradient) => self.conic(gradient),
      BackgroundImage::Url(_) | BackgroundImage::None => None,
    }
  }

  fn linear(&self, gradient: &LinearGradient) -> Option<(Paint, Option<Path>)> {
    let context = self.context;
    let Point { x, y } = self.at;
    let (w, h) = (self.size.width, self.size.height);
    let mut geometry = gradient.resolve_geometry(w, h, &context.sizing, context.current_color);
    let axis_length = geometry.axis_length;
    let mut clip = None;
    let (dir_x, dir_y) = (geometry.dir_x, geometry.dir_y);
    self.filter_stops(geometry.stops_mut());
    let resolved = geometry.stops();
    if resolved.is_empty() {
      return None;
    }
    let max_extent = axis_length / 2.0;
    let (cx, cy) = (x + w / 2.0, y + h / 2.0);
    let point_at = |t: f32| (cx + (t - max_extent) * dir_x, cy + (t - max_extent) * dir_y);
    let (t0, t1, base, span) = if gradient.repeating {
      let first = resolved.first().map_or(0.0, |s| s.position);
      let last = resolved.last().map_or(axis_length, |s| s.position);
      (first, last, first, (last - first).max(1e-6))
    } else {
      (0.0, axis_length, 0.0, axis_length.max(1e-6))
    };
    let (x1, y1) = point_at(t0);
    let (x2, y2) = point_at(t1);
    let positioned = positioned(resolved);
    let mut stops = pdf_stops(&positioned, base, span);

    if let Some(runs) = opaque_runs(&positioned, gradient.repeating, axis_length) {
      if runs.is_empty() {
        return None;
      }

      // Across the gradient line, far enough to cover the box either side.
      let (across_x, across_y) = (-dir_y * (w + h), dir_x * (w + h));
      let mut builder = PathBuilder::new();

      // The clip, not a soft mask, carries the alpha.
      for stop in &mut stops {
        stop.opacity = NormalizedF32::ONE;
      }
      for [start, end] in runs {
        let ((sx, sy), (ex, ey)) = (point_at(start), point_at(end));

        builder.move_to(sx + across_x, sy + across_y);
        builder.line_to(ex + across_x, ey + across_y);
        builder.line_to(ex - across_x, ey - across_y);
        builder.line_to(sx - across_x, sy - across_y);
        builder.close();
      }
      clip = builder.finish();
    }

    let gradient = PdfLinearGradient {
      x1,
      y1,
      x2,
      y2,
      transform: self.space,
      spread_method: spread(gradient.repeating),
      stops,
      anti_alias: false,
    };

    Some((gradient.into(), clip))
  }

  fn radial(&self, gradient: &RadialGradient) -> Option<(Paint, Option<Path>)> {
    let context = self.context;
    let Point { x, y } = self.at;
    let (w, h) = (self.size.width, self.size.height);
    let mut geometry = gradient.resolve_geometry(w, h, &context.sizing, context.current_color);
    let (cx, cy) = (geometry.cx, geometry.cy);
    let radius_x = geometry.inv_radius_x.max(1e-6).recip();
    let radius_y = geometry.inv_radius_y.max(1e-6).recip();
    let extent = geometry.radius_scale.max(1e-6);
    self.filter_stops(geometry.stops_mut());
    let resolved = geometry.stops();
    if resolved.is_empty() {
      return None;
    }
    // PDF radial shadings cannot repeat, so a repeating gradient expands
    // its period across the full radius instead of relying on the spread.
    let positioned = positioned(resolved);
    let stops = if gradient.repeating {
      expanded_radial_stops(&positioned, extent)
    } else {
      pdf_stops(&positioned, 0.0, extent)
    };
    let scale_x = (radius_x / extent).max(1e-6);
    let scale_y = (radius_y / extent).max(1e-6);

    let gradient = PdfRadialGradient {
      fx: 0.0,
      fy: 0.0,
      fr: 0.0,
      cx: 0.0,
      cy: 0.0,
      cr: extent,
      transform: self.space
        * Affine {
          a: scale_x,
          b: 0.0,
          c: 0.0,
          d: scale_y,
          x: x + cx,
          y: y + cy,
        },
      spread_method: SpreadMethod::Pad,
      stops,
      anti_alias: false,
    };

    Some((gradient.into(), None))
  }

  fn conic(&self, gradient: &ConicGradient) -> Option<(Paint, Option<Path>)> {
    let context = self.context;
    let Point { x, y } = self.at;
    let (w, h) = (self.size.width, self.size.height);
    let tile = ConicGradientTile::new(
      gradient,
      w as u32,
      h as u32,
      &context.sizing,
      context.current_color,
    );
    let lut_len = tile.lut.len();
    if lut_len == 0 {
      return None;
    }
    const SWEEP_STOPS: usize = 64;
    let samples: Vec<(f32, [u8; 4])> = (0..=SWEEP_STOPS)
      .map(|i| {
        let t = i as f32 / SWEEP_STOPS as f32;
        let index = tile.lut_index_for_adjusted_angle_with_len(t * core::f32::consts::TAU, lut_len);
        let rgba = Color(demultiplied(tile.lut.sample(index)));

        (t, filtered(self.filter, rgba))
      })
      .collect();
    let stops = pdf_stops(&samples, 0.0, 1.0);
    let (ccx, ccy) = (x + tile.cx, y + tile.cy);

    let gradient = SweepGradient {
      cx: ccx,
      cy: ccy,
      start_angle: 0.0,
      end_angle: 360.0,
      transform: self.space * rotation_at(tile.start_rad.to_degrees() - 90.0, ccx, ccy),
      spread_method: SpreadMethod::Pad,
      stops,
      anti_alias: false,
    };

    Some((gradient.into(), None))
  }

  /// Gradient stops as the filter leaves them.
  fn filter_stops(&self, stops: &mut [ResolvedGradientStop]) {
    if let Some(filter) = self.filter {
      for stop in stops {
        stop.color = filter.apply_color(stop.color);
      }
    }
  }
}

const fn spread(repeating: bool) -> SpreadMethod {
  if repeating {
    SpreadMethod::Repeat
  } else {
    SpreadMethod::Pad
  }
}

fn pdf_stop(offset: f32, rgba: [u8; 4]) -> Stop {
  Stop {
    offset: NormalizedF32::new(offset.clamp(0.0, 1.0)).unwrap_or(NormalizedF32::ZERO),
    color: rgb::Color::new(rgba[0], rgba[1], rgba[2]).into(),
    opacity: normalized(f32::from(rgba[3]) / 255.0),
  }
}

/// Writer stops of `(position, rgba)` stops, placed from `base` over `span` and premultiplied.
fn pdf_stops(stops: &[(f32, [u8; 4])], base: f32, span: f32) -> Vec<Stop> {
  premultiplied_stops(stops)
    .into_iter()
    .map(|(position, rgba)| pdf_stop((position - base) / span, rgba))
    .collect()
}

fn positioned(resolved: &[ResolvedGradientStop]) -> Vec<(f32, [u8; 4])> {
  resolved
    .iter()
    .map(|stop| (stop.position, stop.color.0))
    .collect()
}

/// `stops` for a PDF shading, which interpolates colour apart from alpha where CSS interpolates
/// premultiplied, as Skia's `SkPDFGradientShader` does with a PostScript function. Takumi keeps
/// to stitched linear functions, which PDF/A exports allow, so a segment whose alpha changes
/// gains stops along the premultiplied curve, as [`premultiplied_curve`] approximates it, and a
/// transparent stop takes its neighbours' colours, the curve's limit there.
fn premultiplied_stops(stops: &[(f32, [u8; 4])]) -> Vec<(f32, [u8; 4])> {
  let colour = |[r, g, b, a]: [u8; 4]| (a != 0).then_some([r, g, b, 0]);
  let mut premultiplied = Vec::with_capacity(stops.len());
  let mut previous = None;
  let mut ahead = stops
    .iter()
    .enumerate()
    .filter_map(|(index, stop)| Some((index, colour(stop.1)?)))
    .peekable();

  for (index, &(position, rgba)) in stops.iter().enumerate() {
    if index > 0 {
      premultiplied_curve(stops[index - 1], stops[index], &mut premultiplied);
    }
    if let Some((_, visible)) = ahead.next_if(|&(visible, _)| visible == index) {
      previous = Some(visible);
      premultiplied.push((position, rgba));
      continue;
    }

    match (previous, ahead.peek().map(|&(_, colour)| colour)) {
      (Some(previous), Some(next)) if previous != next => {
        premultiplied.push((position, previous));
        premultiplied.push((position, next));
      }
      (previous, next) => premultiplied.push((position, previous.or(next).unwrap_or(rgba))),
    }
  }
  premultiplied
}

/// Pushes the stops strictly between `from` and `to` that bring a linear shading near their
/// premultiplied interpolation, none when the alpha holds or either end is transparent, where the
/// curve is the other end's colour. Approximate: each stretch is tested at its midpoint only,
/// against half an 8-bit level, the subdivision stops after `MAX_DEPTH` halvings, and the stops
/// round to bytes, so a steep alpha change near a nearly transparent end can stay further off.
fn premultiplied_curve(from: (f32, [u8; 4]), to: (f32, [u8; 4]), out: &mut Vec<(f32, [u8; 4])>) {
  // Halvings of a segment before its last stretch stays linear.
  const MAX_DEPTH: u32 = 8;

  let (alpha_from, alpha_to) = (f32::from(from.1[3]), f32::from(to.1[3]));

  if alpha_from == alpha_to || alpha_from == 0.0 || alpha_to == 0.0 {
    return;
  }

  // The unpremultiplied colour and the alpha at `u` along the segment.
  let at = |u: f32| {
    let alpha = alpha_from + (alpha_to - alpha_from) * u;
    let channel = |c: usize| {
      let premultiplied =
        f32::from(from.1[c]) * alpha_from * (1.0 - u) + f32::from(to.1[c]) * alpha_to * u;

      premultiplied / alpha
    };

    ([channel(0), channel(1), channel(2)], alpha)
  };
  let mut split = vec![(0.0f32, 1.0f32, 0u32)];

  while let Some((start, end, depth)) = split.pop() {
    let middle = (start + end) / 2.0;
    let (low, high, exact) = (at(start).0, at(end).0, at(middle).0);
    let straight = |c: usize| (low[c] + high[c]) / 2.0;

    if depth < MAX_DEPTH && (0..3).any(|c| (straight(c) - exact[c]).abs() > 0.5) {
      // The later half first, so the earlier one pops and lands first.
      split.push((middle, end, depth + 1));
      split.push((start, middle, depth + 1));
      continue;
    }
    if end < 1.0 {
      let (colour, alpha) = at(end);
      let byte = |value: f32| value.round().clamp(0.0, 255.0) as u8;

      out.push((
        from.0 + (to.0 - from.0) * end,
        [
          byte(colour[0]),
          byte(colour[1]),
          byte(colour[2]),
          byte(alpha),
        ],
      ));
    }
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

/// Tiles one period of repeating stops across `extent` (the full gradient
/// radius), for shadings that cannot express a repeat natively.
fn expanded_radial_stops(stops: &[(f32, [u8; 4])], extent: f32) -> Vec<Stop> {
  let first = stops.first().map_or(0.0, |stop| stop.0);
  let last = stops.last().map_or(extent, |stop| stop.0);
  let period = (last - first).max(1e-6);
  // ponytail: a degenerate period (every stop at one position) would tile
  // millions of times, and a long period tiles many stops each time. Past either
  // cap the period stretches instead, so the stops still reach the full radius
  // rather than leaving the outer ring flat.
  const MAX_CYCLES: usize = 512;
  const MAX_STOPS: usize = 1 << 16;
  let period_stops = premultiplied_stops(stops);
  let most = (MAX_STOPS / period_stops.len().max(1)).clamp(1, MAX_CYCLES) as f32;
  let span = extent - first;
  let requested = (span / period).ceil().max(1.0);
  let cycles = requested.min(most);
  // Past the cap the period stretches, and the stops inside one period stretch
  // with it, so the last stop still reaches the full radius.
  let scale = if cycles < requested {
    (span / cycles) / period
  } else {
    1.0
  };
  let period = period * scale;
  let cycles = cycles as usize;
  let mut stops = Vec::with_capacity(cycles * period_stops.len());

  for cycle in 0..cycles {
    let offset = first + cycle as f32 * period;

    for &(position, rgba) in &period_stops {
      stops.push(pdf_stop(
        (offset + (position - first) * scale) / extent,
        rgba,
      ));
    }
  }
  stops
}

#[cfg(test)]
mod tests {
  use super::{expanded_radial_stops, opaque_runs, premultiplied_stops};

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
  fn a_run_of_transparent_stops_takes_the_colors_on_both_sides() {
    let red = [255, 0, 0, 255];
    let blue = [0, 0, 255, 255];
    let clear = |[r, g, b, _]: [u8; 4]| [r, g, b, 0];
    let stops = premultiplied_stops(&[(0.0, red), (0.0, CLEAR), (1.0, CLEAR), (1.0, blue)]);

    assert_eq!(
      stops,
      [
        (0.0, red),
        (0.0, clear(red)),
        (0.0, clear(blue)),
        (1.0, clear(red)),
        (1.0, clear(blue)),
        (1.0, blue),
      ]
    );
  }

  #[test]
  fn a_long_period_repeats_within_the_stop_limit() {
    let period = |count: usize| -> Vec<(f32, [u8; 4])> {
      (0..count)
        .map(|index| (index as f32 / count as f32, [index as u8, 0, 0, 255]))
        .collect()
    };

    assert_eq!(expanded_radial_stops(&period(100), 400.0).len(), 100 * 405);

    let stops = expanded_radial_stops(&period(1_000), 400.0);

    assert_eq!(stops.len(), 65_000);
    assert!(stops.last().is_some_and(|stop| stop.offset.get() > 0.999));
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

  #[test]
  fn a_transparent_stop_keeps_the_colours_beside_it() {
    let red = [255, 0, 0, 255];
    let blue = [0, 0, 255, 255];

    assert_eq!(
      premultiplied_stops(&[(0.0, red), (100.0, CLEAR)]),
      [(0.0, red), (100.0, [255, 0, 0, 0])]
    );
    assert_eq!(
      premultiplied_stops(&[(0.0, red), (50.0, CLEAR), (100.0, blue)]),
      [
        (0.0, red),
        (50.0, [255, 0, 0, 0]),
        (50.0, [0, 0, 255, 0]),
        (100.0, blue)
      ]
    );
  }

  /// Half-transparent red to blue leans blue at the middle, premultiplied: `(85, 0, 170)`, where
  /// interpolating the colour alone gives `(128, 0, 128)`.
  #[test]
  fn a_fading_segment_follows_the_premultiplied_curve() {
    let stops = premultiplied_stops(&[(0.0, [255, 0, 0, 128]), (100.0, [0, 0, 255, 255])]);
    let colour_at = |position: f32| {
      let after = stops.iter().position(|stop| stop.0 >= position).unwrap();
      let ([before_at, after_at], [low, high]) = (
        [stops[after - 1].0, stops[after].0],
        [stops[after - 1].1, stops[after].1],
      );
      let u = (position - before_at) / (after_at - before_at);

      [0, 2].map(|c| f32::from(low[c]) + (f32::from(high[c]) - f32::from(low[c])) * u)
    };

    assert!(stops.len() > 2);
    assert!(stops.windows(2).all(|pair| pair[0].0 < pair[1].0));
    for (position, expected) in [(50.0, [85.0, 170.0]), (25.0, [153.0, 102.0])] {
      let [red, blue] = colour_at(position);

      assert!((red - expected[0]).abs() <= 1.0, "red {red} at {position}");
      assert!(
        (blue - expected[1]).abs() <= 1.0,
        "blue {blue} at {position}"
      );
    }
  }

  #[test]
  fn a_steady_alpha_needs_no_stops_between() {
    let half_red = [255, 0, 0, 128];
    let half_blue = [0, 0, 255, 128];

    assert_eq!(
      premultiplied_stops(&[(0.0, half_red), (100.0, half_blue)]),
      [(0.0, half_red), (100.0, half_blue)]
    );
  }
}
