use std::{array::from_fn, fmt};

use color::{AlphaColor, ColorSpaceTag, HueDirection, Srgb};
use cssparser::{Parser, Token};
use smallvec::{SmallVec, smallvec};

use crate::{
  math::{NEARLY_ZERO, clamp_to_finite, nearly_zero},
  resources::image_buffer::demultiplied,
  sort_key::sort_by_key,
  style::{
    Color, ColorInput, ColorInterpolationMethod, FromCss, GradientStop, Length, ParseResult,
    PositionValue, ResolvedGradientItem, ResolvedGradientStop, SizingContext, StopPosition, ToCss,
    parse_nested_block, unexpected_token,
  },
};

const MIN_GRADIENT_LUT_SIZE: usize = 2;
const MAX_GRADIENT_LUT_SIZE: usize = 8193;

#[cfg(test)]
pub(crate) fn red_blue_stops(
  red_hint: Option<StopPosition>,
  blue_hint: Option<StopPosition>,
) -> [GradientStop; 2] {
  [
    GradientStop::ColorHint {
      color: Color([255, 0, 0, 255]).into(),
      hint: red_hint,
    },
    GradientStop::ColorHint {
      color: Color([0, 0, 255, 255]).into(),
      hint: blue_hint,
    },
  ]
}

/// Color functions whose presence flips an unspecified gradient interpolation space from sRGB to
/// Oklab; every other stop syntax is a legacy sRGB form.
const MODERN_COLOR_FUNCTIONS: [&str; 6] = ["lab", "lch", "oklab", "oklch", "color", "color-mix"];

fn peeks_modern_color_function(input: &mut Parser<'_>) -> bool {
  let state = input.state();
  let modern = match input.next() {
    Ok(Token::Function(name)) => {
      MODERN_COLOR_FUNCTIONS
        .iter()
        .any(|function| name.eq_ignore_ascii_case(function))
        // Relative syntax (`rgb(from ...)`) is modern whatever the function name.
        || parse_nested_block(input, |arguments| {
            let relative =
              matches!(arguments.next(), Ok(Token::Ident(ident)) if ident.eq_ignore_ascii_case("from"));
            while arguments.next().is_ok() {}
            ParseResult::Ok(relative)
          })
          .unwrap_or(false)
    }
    _ => false,
  };

  input.reset(&state);
  modern
}

/// Parses the `names[0](` or `names[1](` (repeating) function token, returning whether it repeats.
pub(crate) fn parse_gradient_function<'i, T: FromCss<'i>>(
  input: &mut Parser<'i>,
  [name, repeating_name]: [&str; 2],
) -> ParseResult<'i, bool> {
  let function = input.expect_function()?;

  if function.eq_ignore_ascii_case(name) {
    return Ok(false);
  }

  if function.eq_ignore_ascii_case(repeating_name) {
    return Ok(true);
  }

  Err(unexpected_token!(T, &Token::Function(function.clone())))
}

/// Appends `at <center>` to a gradient prelude unless the center is the default.
pub(crate) fn push_center_clause(params: &mut String, center: &PositionValue) -> fmt::Result {
  let mut center_css = String::new();

  center.to_css(&mut center_css)?;

  if center_css == "center center" || center_css == "50% 50%" {
    return Ok(());
  }

  if !params.is_empty() {
    params.push(' ');
  }

  params.push_str("at ");
  params.push_str(&center_css);
  Ok(())
}

/// Parses a comma-separated gradient stop list; `color a b` expands to two stops.
pub(crate) fn parse_gradient_stops<'i>(
  input: &mut Parser<'i>,
  parse_position: impl Fn(&mut Parser<'i>) -> ParseResult<'i, StopPosition>,
) -> ParseResult<'i, (Vec<GradientStop>, bool)> {
  let mut stops = Vec::new();
  let mut modern = false;
  loop {
    if let Ok(hint) = input.try_parse(&parse_position) {
      stops.push(GradientStop::Hint(hint));
    } else {
      modern |= peeks_modern_color_function(input);
      let color = ColorInput::from_css(input)?;
      let first_position = input.try_parse(&parse_position).ok();
      let second_position = if first_position.is_some() {
        input.try_parse(&parse_position).ok()
      } else {
        None
      };

      match (first_position, second_position) {
        (Some(first_position), Some(second_position)) => {
          stops.push(GradientStop::ColorHint {
            color: color.clone(),
            hint: Some(first_position),
          });
          stops.push(GradientStop::ColorHint {
            color,
            hint: Some(second_position),
          });
        }
        (first_position, _) => {
          stops.push(GradientStop::ColorHint {
            color,
            hint: first_position,
          });
        }
      }
    }

    if input.try_parse(Parser::expect_comma).is_err() {
      break;
    }
  }

  Ok((stops, modern))
}

/// Serializes a gradient as `name(<params>, <interpolation>, <stops>)`.
pub(crate) fn write_gradient_css<W: fmt::Write>(
  dest: &mut W,
  name: &str,
  params: &str,
  interpolation: &ColorInterpolationMethod,
  stops: &[GradientStop],
) -> fmt::Result {
  dest.write_str(name)?;
  dest.write_char('(')?;

  // Direction and color-interpolation-method share the leading clause,
  // space-separated (e.g. `to right in srgb`); a comma only precedes the stops.
  let mut has_prelude = false;
  if !params.is_empty() {
    dest.write_str(params)?;
    has_prelude = true;
  }

  // Stops always serialize in legacy forms, so a reparse infers sRGB; only a
  // space that differs from that inference needs writing.
  if *interpolation != ColorInterpolationMethod::LEGACY {
    if has_prelude {
      dest.write_char(' ')?;
    }
    interpolation.to_css(dest)?;
    has_prelude = true;
  }

  for (index, stop) in stops.iter().enumerate() {
    if has_prelude || index > 0 {
      dest.write_str(", ")?;
    }
    stop.to_css(dest)?;
  }

  dest.write_char(')')
}

/// Interpolates two premultiplied colors directly in premultiplied RGBA space.
pub(crate) fn interpolate_rgba_premultiplied(c1: [u8; 4], c2: [u8; 4], t: f32) -> [u8; 4] {
  if t <= f32::EPSILON {
    return c1;
  }

  if t >= 1.0 - f32::EPSILON {
    return c2;
  }

  let mut result = [0u8; 4];

  for i in 0..4 {
    result[i] = (c1[i] as f32 * (1.0 - t) + c2[i] as f32 * t)
      .round()
      .clamp(0.0, 255.0) as u8;
  }

  [
    result[0].min(result[3]),
    result[1].min(result[3]),
    result[2].min(result[3]),
    result[3],
  ]
}

#[inline(always)]
fn position_to_sample_index(position: f32, axis_length: f32, lut_size: usize) -> usize {
  if lut_size <= 1 || axis_length.abs() <= f32::EPSILON {
    return 0;
  }

  let max_index = lut_size - 1;
  ((position.clamp(0.0, axis_length) * max_index as f32 / axis_length).round() as usize)
    .min(max_index)
}

fn assign_stop_sample_indices(
  resolved_stops: &[ResolvedGradientStop],
  axis_length: f32,
  lut_size: usize,
) -> Vec<usize> {
  if resolved_stops.is_empty() || lut_size == 0 {
    return Vec::new();
  }

  let stop_count = resolved_stops.len();
  let max_index = lut_size - 1;
  let mut indices = vec![0usize; stop_count];
  let mut i = 0usize;

  while i < stop_count {
    let position = resolved_stops[i].position;
    let preferred = position_to_sample_index(position, axis_length, lut_size);
    let mut run_end = i + 1;
    while run_end < stop_count
      && (resolved_stops[run_end].position - position).abs() <= f32::EPSILON
    {
      run_end += 1;
    }

    let run_len = run_end - i;
    let run_start_index = preferred.saturating_sub(run_len.saturating_sub(1));
    for (offset, slot) in indices[i..run_end].iter_mut().enumerate() {
      let logical_index = run_start_index.saturating_add(offset).min(max_index);
      let stop_index = i + offset;
      let lower_bound = stop_index.min(max_index);
      let upper_bound = max_index.saturating_sub(stop_count - 1 - stop_index);
      *slot = if lower_bound <= upper_bound {
        logical_index.clamp(lower_bound, upper_bound)
      } else {
        // More stops than LUT slots: uniqueness is impossible; stay in range.
        logical_index.min(max_index)
      };
    }

    i = run_end;
  }

  for i in 1..stop_count {
    indices[i] = indices[i]
      .max(indices[i - 1].saturating_add(1))
      .min(max_index);
  }

  for i in (0..stop_count.saturating_sub(1)).rev() {
    indices[i] = indices[i].min(indices[i + 1].saturating_sub(1));
  }

  indices
}

#[inline(always)]
fn interpolation_position(left_position: f32, right_position: f32, sample_position: f32) -> f32 {
  let denominator = right_position - left_position;
  if denominator.abs() < f32::EPSILON {
    return 0.0;
  }

  ((sample_position - left_position) / denominator).clamp(0.0, 1.0)
}

/// Builds a premultiplied gradient LUT, sampling stops along the axis and snapping the stop
/// positions onto exact entries.
fn build_lut(
  resolved_stops: &[ResolvedGradientStop],
  axis_length: f32,
  lut_size: usize,
  interpolation: ColorInterpolationMethod,
) -> Vec<[u8; 4]> {
  if lut_size == 0 {
    return Vec::new();
  }

  if resolved_stops.len() <= 1 {
    let color = resolved_stops
      .first()
      .map(|s| s.color)
      .unwrap_or(Color::transparent());

    return vec![color.premultiplied()];
  }

  let mut left_index = 0usize;
  let mut right_index = 1usize;
  let sample_step = if lut_size <= 1 {
    0.0
  } else {
    axis_length / (lut_size - 1) as f32
  };

  let mut write_sample = |sample_index: usize| -> [u8; 4] {
    let position_px = sample_index as f32 * sample_step;

    while right_index < resolved_stops.len() && resolved_stops[right_index].position <= position_px
    {
      left_index = right_index;
      right_index += 1;
    }

    if right_index >= resolved_stops.len() {
      return resolved_stops[left_index].color.premultiplied();
    }

    let left_stop = &resolved_stops[left_index];
    let right_stop = &resolved_stops[right_index];
    if left_stop.color == right_stop.color {
      return left_stop.color.premultiplied();
    }

    let t = interpolation_position(left_stop.position, right_stop.position, position_px);
    if interpolation.color_space == ColorSpaceTag::Srgb
      && interpolation.hue_direction == HueDirection::Shorter
    {
      return interpolate_rgba_premultiplied(
        left_stop.color.premultiplied(),
        right_stop.color.premultiplied(),
        t,
      );
    }

    left_stop
      .color
      .interpolate(
        right_stop.color,
        t,
        interpolation.color_space,
        interpolation.hue_direction,
      )
      .premultiplied()
  };

  let mut lut: Vec<[u8; 4]> = (0..lut_size).map(&mut write_sample).collect();
  // A stop past either end of the axis shapes the samples but has no entry of its own.
  let on_axis: Vec<ResolvedGradientStop> = resolved_stops
    .iter()
    .filter(|stop| (0.0..=axis_length).contains(&stop.position))
    .cloned()
    .collect();
  let stop_indices = assign_stop_sample_indices(&on_axis, axis_length, lut.len());

  for (stop, &sample_index) in on_axis.iter().zip(&stop_indices) {
    lut[sample_index] = stop.color.premultiplied();
  }

  lut
}

/// Stops sampled from a gradient's colour LUT, enough that a consumer interpolating in sRGB
/// matches another interpolation colour space such as Oklab.
const SRGB_SAMPLED_STOPS: usize = 64;

/// Gradient spread method.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SpreadMethod {
  /// Clamp to the edge stops.
  Pad,
  /// Mirror-repeat.
  Reflect,
  /// Repeat.
  Repeat,
}

/// A gradient stop in straight sRGB, placed along the gradient from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SrgbStop {
  /// Where the stop sits, from 0 to 1.
  pub offset: f32,
  /// The stop's colour.
  pub color: Color,
}

impl SrgbStop {
  /// `stops` placed by their position within `span` from `base`, clamped to 0..1.
  pub fn spanned(stops: &[ResolvedGradientStop], base: f32, span: f32) -> Vec<Self> {
    let span = span.max(1e-6);

    stops
      .iter()
      .map(|stop| Self {
        offset: ((stop.position - base) / span).clamp(0.0, 1.0),
        color: stop.color,
      })
      .collect()
  }

  /// Evenly spaced samples of the gradient's colours along `axis_length`, baking
  /// `interpolation` into stops a consumer can interpolate in sRGB. Hard stops stay exact.
  pub fn sampled(
    resolved: &[ResolvedGradientStop],
    axis_length: f32,
    interpolation: ColorInterpolationMethod,
  ) -> Vec<Self> {
    let lut = ColorLut::new(
      resolved,
      axis_length.max(1e-6),
      SRGB_SAMPLED_STOPS,
      interpolation,
    );
    let lut = lut.colors();

    if lut.len() <= 1 {
      return Self::spanned(resolved, 0.0, axis_length);
    }

    let span = axis_length.max(1e-6);
    let cell = 1.0 / (lut.len() - 1) as f32;
    // Hard stops: adjacent resolved stops with (near-)equal positions.
    let hard_stops: Vec<(f32, Color, Color)> = resolved
      .windows(2)
      .filter(|pair| {
        (pair[1].position - pair[0].position).abs() <= 1e-3
          && (0.0..=span).contains(&pair[0].position)
      })
      .map(|pair| (pair[0].position / span, pair[0].color, pair[1].color))
      .collect();
    let mut stops: Vec<Self> = lut
      .iter()
      .enumerate()
      .filter_map(|(index, &premultiplied)| {
        let offset = index as f32 / (lut.len() - 1) as f32;
        // Drop samples that straddle a hard stop; the injected pair covers it.
        let straddles = hard_stops
          .iter()
          .any(|(boundary, ..)| (offset - boundary).abs() < cell);
        (!straddles).then(|| Self {
          offset,
          color: Color(demultiplied(premultiplied)),
        })
      })
      .collect();

    for (boundary, before, after) in hard_stops {
      stops.push(Self {
        offset: boundary,
        color: before,
      });
      stops.push(Self {
        offset: boundary,
        color: after,
      });
    }
    sort_by_key(&mut stops, |stop| stop.offset);
    stops
  }
}

/// Precomputed premultiplied gradient samples.
#[derive(Debug, Clone, Default)]
pub struct ColorLut {
  colors: Vec<[u8; 4]>,
}

impl ColorLut {
  /// Samples `stops` along the axis into `size` entries, snapping stop positions onto exact
  /// entries.
  pub fn new(
    stops: &[ResolvedGradientStop],
    axis_length: f32,
    size: usize,
    interpolation: ColorInterpolationMethod,
  ) -> Self {
    Self {
      colors: build_lut(stops, axis_length, size, interpolation),
    }
  }

  /// The entries.
  pub fn colors(&self) -> &[[u8; 4]] {
    &self.colors
  }

  /// Number of entries.
  pub fn len(&self) -> usize {
    self.colors.len()
  }

  /// Whether the table has no entries.
  pub fn is_empty(&self) -> bool {
    self.colors.is_empty()
  }

  /// The entry at `index`.
  #[inline(always)]
  pub fn sample(&self, index: usize) -> [u8; 4] {
    self.colors[index]
  }
}

/// The stop run a LUT samples.
pub(crate) struct LutAxis {
  pub(crate) repeating: bool,
  /// First resolved stop position, the repeating origin.
  pub(crate) repeat_start: f32,
  pub(crate) repeat_period: f32,
  /// The length the LUT covers.
  pub(crate) length: f32,
  pub(crate) stops: SmallVec<[ResolvedGradientStop; 4]>,
}

impl LutAxis {
  pub(crate) fn new(
    repeating: bool,
    stops: SmallVec<[ResolvedGradientStop; 4]>,
    axis_length: f32,
  ) -> Self {
    if repeating && let (Some(first), Some(last)) = (stops.first(), stops.last()) {
      let repeat_start = first.position;
      let repeat_period = (last.position - first.position).max(0.0);
      if repeat_period > 1e-6 {
        let shifted = stops
          .iter()
          .map(|stop| ResolvedGradientStop {
            color: stop.color,
            position: stop.position - repeat_start,
          })
          .collect();
        return Self {
          repeating: true,
          repeat_start,
          repeat_period,
          length: repeat_period,
          stops: shifted,
        };
      }

      // Coincident repeating stops make a solid image of the last stop's colour, as Blink's
      // `NormalizeAndAddStops` has them.
      return Self {
        repeating: false,
        repeat_start: 0.0,
        repeat_period: 0.0,
        length: axis_length,
        stops: smallvec![ResolvedGradientStop {
          color: last.color,
          position: 0.0,
        }],
      };
    }

    Self {
      repeating: false,
      repeat_start: 0.0,
      repeat_period: 0.0,
      length: axis_length,
      stops,
    }
  }

  /// A LUT size that covers `visible_samples` and the tightest stop interval.
  pub(crate) fn lut_size_covering(&self, visible_samples: usize) -> usize {
    let visible_samples = visible_samples.max(MIN_GRADIENT_LUT_SIZE);

    let min_interval = self
      .stops
      .windows(2)
      .map(|stops| stops[1].position - stops[0].position)
      .filter(|interval| *interval > f32::EPSILON)
      .fold(f32::INFINITY, f32::min);

    let segment_aware_size = if min_interval.is_finite() {
      ((self.length / min_interval).ceil() as usize)
        .saturating_add(self.stops.len())
        .saturating_add(1)
        .max(MIN_GRADIENT_LUT_SIZE)
    } else {
      self
        .stops
        .len()
        .saturating_add(1)
        .max(MIN_GRADIENT_LUT_SIZE)
    };

    let size = visible_samples
      .max(segment_aware_size)
      .max(self.stops.len().saturating_mul(2))
      .max(MIN_GRADIENT_LUT_SIZE);
    size.min(MAX_GRADIENT_LUT_SIZE)
  }

  pub(crate) fn lut(&self, size: usize, interpolation: ColorInterpolationMethod) -> ColorLut {
    ColorLut::new(&self.stops, self.length, size, interpolation)
  }
}

impl ResolvedGradientStop {
  /// Resolves stop positions to pixels along the axis, filling unspecified ones, with each color
  /// hint replaced as [`ResolvedGradientItem::replace_hints`] replaces it.
  pub fn resolve(
    stops: &[GradientStop],
    axis_size_px: f32,
    sizing: &SizingContext,
    current_color: Color,
    interpolation: ColorInterpolationMethod,
  ) -> SmallVec<[Self; 4]> {
    let items = ResolvedGradientItem::resolve(stops, axis_size_px, sizing, current_color);

    ResolvedGradientItem::replace_hints(&items, interpolation)
      .into_iter()
      .map(|(offset, color)| ResolvedGradientStop {
        color: Color::from_alpha_color(color),
        position: offset * axis_size_px,
      })
      .collect()
  }
}

impl StopPosition {
  /// The offset along a gradient line of `length`, as a fraction of it, as Blink's `AddStops`
  /// resolves it: a percentage as it is, and any other length divided by `length`, or 0 for a line
  /// of no length. Each first clamps to finite floats, as `ComputePercentage<float>` and
  /// `ComputeLength<float>` do.
  fn offset(self, sizing: &SizingContext, length: f32) -> f32 {
    match self.0 {
      Length::Percentage(percentage) => clamp_to_finite(percentage) / 100.0,
      position => {
        if length > 0.0 {
          clamp_to_finite(position.to_px_unclamped(sizing, length)) / length
        } else {
          0.0
        }
      }
    }
  }
}

impl ResolvedGradientItem {
  /// The offset along the gradient line, as a fraction of its length.
  pub fn offset(&self) -> f32 {
    match self {
      Self::Stop { offset, .. } | Self::Hint(offset) => *offset,
    }
  }

  fn offset_mut(&mut self) -> &mut f32 {
    match self {
      Self::Stop { offset, .. } | Self::Hint(offset) => offset,
    }
  }

  /// Blink's `AddStops`: the offsets of `stops` along a gradient line of `length`. The first and
  /// the last stop default to the ends, a position before the largest one ahead of it moves up to
  /// it, and each run of stops without a position spreads evenly between its neighbors.
  pub fn resolve(
    stops: &[GradientStop],
    length: f32,
    sizing: &SizingContext,
    current_color: Color,
  ) -> SmallVec<[Self; 4]> {
    let mut resolved: SmallVec<[(Self, bool); 4]> = SmallVec::with_capacity(stops.len());
    let mut largest: Option<f32> = None;

    for (index, stop) in stops.iter().enumerate() {
      let (mut item, position) = match stop {
        GradientStop::ColorHint { color, hint } => (
          Self::Stop {
            offset: 0.0,
            color: color.resolve(current_color),
          },
          *hint,
        ),
        GradientStop::Hint(hint) => {
          let follows_a_stop = matches!(resolved.last(), Some((Self::Stop { .. }, _)));
          let precedes_a_stop =
            matches!(stops.get(index + 1), Some(GradientStop::ColorHint { .. }));

          if !follows_a_stop || !precedes_a_stop {
            continue;
          }

          (Self::Hint(0.0), Some(*hint))
        }
      };
      let offset = match position {
        Some(position) => Some(position.offset(sizing, length)),
        None if resolved.is_empty() => Some(0.0),
        None if index == stops.len() - 1 => Some(1.0),
        None => None,
      };

      if let Some(mut offset) = offset {
        if let Some(largest) = largest {
          offset = offset.max(largest);
        }
        largest = Some(offset);
        *item.offset_mut() = offset;
      }
      resolved.push((item, offset.is_some()));
    }

    // A run of stops without positions spreads evenly between the stops on either side.
    let mut index = 0;

    while index < resolved.len() {
      if resolved[index].1 {
        index += 1;
        continue;
      }

      let run_start = index;
      let run_end = (run_start..resolved.len())
        .find(|&end| resolved[end].1)
        .unwrap_or(resolved.len());

      if run_end == resolved.len() {
        break;
      }

      let before = resolved[run_start - 1].0.offset();
      let after = resolved[run_end].0.offset();
      let delta = (after - before) / (run_end - run_start + 1) as f32;

      for (step, (item, _)) in resolved[run_start..run_end].iter_mut().enumerate() {
        *item.offset_mut() = before + (step + 1) as f32 * delta;
      }
      index = run_end;
    }

    resolved.into_iter().map(|(item, _)| item).collect()
  }

  /// Blink's `ClampNegativeOffsets`: the stops before 0 moved onto it, the last of them taking the
  /// color the gradient passes through at 0. The color mixes in `interpolation` if the author wrote
  /// it, and in sRGB otherwise.
  pub fn clamp_negative_offsets(
    stops: &mut [(f32, AlphaColor<Srgb>)],
    interpolation: ColorInterpolationMethod,
  ) {
    let interpolation = interpolation.stop_mixing();
    let mut last_negative = 0.0;

    for index in 0..stops.len() {
      let (offset, color) = stops[index];

      if offset >= 0.0 {
        if index > 0 {
          let ratio = -last_negative / (offset - last_negative);

          stops[index - 1].1 = interpolation.mix(stops[index - 1].1, color, ratio);
        }
        break;
      }

      stops[index].0 = 0.0;
      last_negative = offset;
    }
  }

  /// Blink's `ReplaceColorHintsWithColorStops`: `items` as color stops alone, at the same offsets.
  /// A hint midway between its stops goes, one on either stop takes the other's color, and any
  /// other becomes nine stops along the curve `p^(ln 0.5 / ln h)` from its left stop's color to its
  /// right's. The colors mix in `interpolation` if the author wrote it, and in sRGB otherwise.
  pub fn replace_hints(
    items: &[Self],
    interpolation: ColorInterpolationMethod,
  ) -> SmallVec<[(f32, AlphaColor<Srgb>); 4]> {
    let interpolation = interpolation.stop_mixing();
    // `WebCoreFloatNearlyEqual`.
    let nearly_equal = |a: f32, b: f32| nearly_zero(a - b, NEARLY_ZERO);
    let stop_at = |index: Option<usize>| match index.and_then(|index| items.get(index)) {
      Some(Self::Stop { offset, color }) => Some((*offset, color.to_alpha_color())),
      _ => None,
    };
    let mut stops = SmallVec::with_capacity(items.len());

    for (index, item) in items.iter().enumerate() {
      let offset = match item {
        Self::Stop { offset, color } => {
          stops.push((*offset, color.to_alpha_color()));
          continue;
        }
        &Self::Hint(offset) => offset,
      };
      let (Some((offset_left, left)), Some((offset_right, right))) =
        (stop_at(index.checked_sub(1)), stop_at(Some(index + 1)))
      else {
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
          AlphaColor::TRANSPARENT
        };

        stops.push((new_offset, color));
      }
    }

    stops
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::{
    style::{Color, FromCssStr, Length, LinearGradient, StopPosition},
    viewport::Viewport,
  };

  #[test]
  fn test_resolve_stops_along_axis() {
    let stops = vec![
      GradientStop::ColorHint {
        color: Color([255, 0, 0, 255]).into(),
        hint: Some(StopPosition(Length::Px(10.0))),
      },
      GradientStop::ColorHint {
        color: Color([0, 255, 0, 255]).into(),
        hint: Some(StopPosition(Length::Px(20.0))),
      },
      GradientStop::ColorHint {
        color: Color([0, 0, 255, 255]).into(),
        hint: Some(StopPosition(Length::Percentage(30.0))),
      },
    ];

    let sizing = SizingContext::builder()
      .viewport(Viewport::new((40, 40)))
      .build();

    let width = sizing.viewport.size.width;

    assert!(width.is_some());

    let resolved = ResolvedGradientStop::resolve(
      &stops,
      width.unwrap_or_default() as f32,
      &sizing,
      Color::black(),
      ColorInterpolationMethod::LEGACY,
    );

    assert_eq!(
      resolved[0],
      ResolvedGradientStop {
        color: Color([255, 0, 0, 255]),
        position: 10.0,
      },
    );

    assert_eq!(
      resolved[1],
      ResolvedGradientStop {
        color: Color([0, 255, 0, 255]),
        position: 20.0,
      },
    );

    assert_eq!(
      resolved[2],
      ResolvedGradientStop {
        color: Color([0, 0, 255, 255]),
        position: 20.0,
      },
    );
  }

  #[test]
  fn test_distribute_evenly_between_positions() {
    let stops = vec![
      GradientStop::ColorHint {
        color: Color([255, 0, 0, 255]).into(),
        hint: None,
      },
      GradientStop::ColorHint {
        color: Color([0, 255, 0, 255]).into(),
        hint: None,
      },
      GradientStop::ColorHint {
        color: Color([0, 0, 255, 255]).into(),
        hint: None,
      },
    ];

    let sizing = SizingContext::builder()
      .viewport(Viewport::new((40, 40)))
      .build();

    let resolved = ResolvedGradientStop::resolve(
      &stops,
      sizing.viewport.size.width.unwrap_or_default() as f32,
      &sizing,
      Color::black(),
      ColorInterpolationMethod::LEGACY,
    );

    assert_eq!(
      resolved.as_slice(),
      &[
        ResolvedGradientStop {
          color: Color([255, 0, 0, 255]),
          position: 0.0,
        },
        ResolvedGradientStop {
          color: Color([0, 255, 0, 255]),
          position: sizing.viewport.size.width.unwrap_or_default() as f32 / 2.0,
        },
        ResolvedGradientStop {
          color: Color([0, 0, 255, 255]),
          position: sizing.viewport.size.width.unwrap_or_default() as f32,
        },
      ]
    );
  }

  fn resolve_on_100px(css: &str) -> SmallVec<[ResolvedGradientStop; 4]> {
    let gradient = LinearGradient::from_css_str(css).unwrap_or_else(|_| panic!("{css}"));
    let sizing = SizingContext::builder()
      .viewport(Viewport::new((100, 100)))
      .build();

    ResolvedGradientStop::resolve(
      &gradient.stops,
      100.0,
      &sizing,
      Color::black(),
      gradient.interpolation,
    )
  }

  /// Blink mixes a hint's stops in sRGB unless the author wrote a method, even where modern colors
  /// make the gradient itself interpolate in Oklab.
  #[test]
  fn a_hint_mixes_in_srgb_unless_a_method_is_written() {
    let stops = "oklch(0.6 0.1 30), 20%, oklch(0.6 0.1 250)";
    let unspecified = resolve_on_100px(&format!("linear-gradient({stops})"));

    assert_eq!(
      unspecified,
      resolve_on_100px(&format!("linear-gradient(in srgb, {stops})"))
    );
    assert_ne!(
      unspecified,
      resolve_on_100px(&format!("linear-gradient(in oklab, {stops})"))
    );
  }

  /// Blink's `AddStops` keeps a stop before the start where it is, and only moves a later one up to
  /// the largest position ahead of it.
  #[test]
  fn a_stop_keeps_its_place_before_the_start() {
    let positions = |css: &str| {
      resolve_on_100px(css)
        .iter()
        .map(|stop| stop.position)
        .collect::<Vec<_>>()
    };

    assert_eq!(
      positions("linear-gradient(red -20px, lime, blue -40px, white)"),
      [-20.0, -20.0, -20.0, 100.0]
    );
  }

  fn grays(stops: &[ResolvedGradientStop]) -> Vec<(f32, u8)> {
    stops
      .iter()
      .map(|stop| ((stop.position * 1000.0).round() / 1000.0, stop.color.0[0]))
      .collect()
  }

  /// Blink's `ReplaceColorHintsWithColorStops` puts nine stops along `p^(ln 0.5 / ln h)` in place
  /// of a hint, two on its shorter side and seven from the middle of the longer one.
  #[test]
  fn an_off_center_hint_becomes_nine_stops_along_its_curve() {
    assert_eq!(
      grays(&resolve_on_100px("linear-gradient(black, 25%, white)")),
      [
        (0.0, 0),
        (8.333, 74),
        (16.667, 104),
        (25.0, 128),
        (30.769, 141),
        (36.538, 154),
        (42.308, 166),
        (48.077, 177),
        (53.846, 187),
        (59.615, 197),
        (100.0, 255),
      ]
    );
    assert_eq!(
      grays(&resolve_on_100px("linear-gradient(black, 75%, white)")),
      [
        (0.0, 0),
        (40.385, 29),
        (46.154, 40),
        (51.923, 53),
        (57.692, 68),
        (63.462, 85),
        (69.231, 105),
        (75.0, 128),
        (83.333, 164),
        (91.667, 207),
        (100.0, 255),
      ]
    );
  }

  #[test]
  fn a_centered_hint_goes_and_one_on_a_stop_makes_a_hard_edge() {
    assert_eq!(
      grays(&resolve_on_100px(
        "linear-gradient(in srgb-linear, black, 50%, white)"
      )),
      [(0.0, 0), (100.0, 255)]
    );
    assert_eq!(
      grays(&resolve_on_100px(
        "linear-gradient(black, white 40%, 40%, black)"
      )),
      [(0.0, 0), (40.0, 255), (40.0, 0), (100.0, 0)]
    );
  }

  /// The nine stops mix in the gradient's interpolation space, not in sRGB.
  #[test]
  fn hint_stops_mix_in_the_interpolation_space() {
    let srgb = resolve_on_100px("linear-gradient(red, 25%, blue)");
    let oklch = resolve_on_100px("linear-gradient(in oklch, red, 25%, blue)");

    assert_eq!(srgb.len(), 11);
    assert_eq!(oklch.len(), 11);
    assert_eq!(srgb[3].color, Color([128, 0, 128, 255]));
    assert_ne!(oklch[3].color, srgb[3].color);
    assert_eq!(
      oklch[3].color,
      Color([255, 0, 0, 255]).interpolate(
        Color([0, 0, 255, 255]),
        0.5,
        ColorSpaceTag::Oklch,
        HueDirection::Shorter
      )
    );
  }

  #[test]
  fn test_adaptive_lut_size_grows_for_tight_stop_clusters() {
    let resolved = [
      ResolvedGradientStop {
        color: Color([255, 0, 0, 255]),
        position: 0.0,
      },
      ResolvedGradientStop {
        color: Color([0, 255, 0, 255]),
        position: 0.25,
      },
      ResolvedGradientStop {
        color: Color([0, 0, 255, 255]),
        position: 256.0,
      },
    ];

    let size =
      LutAxis::new(false, resolved.iter().cloned().collect(), 256.0).lut_size_covering(513);

    assert!(size > 1025);
    assert!(size <= MAX_GRADIENT_LUT_SIZE);
  }

  #[test]
  fn test_build_color_lut_preserves_hard_stop_transition() {
    let resolved = [
      ResolvedGradientStop {
        color: Color([255, 0, 0, 255]),
        position: 0.0,
      },
      ResolvedGradientStop {
        color: Color([255, 0, 0, 255]),
        position: 8.0,
      },
      ResolvedGradientStop {
        color: Color([0, 0, 255, 255]),
        position: 8.0,
      },
      ResolvedGradientStop {
        color: Color([0, 0, 255, 255]),
        position: 16.0,
      },
    ];

    let lut = ColorLut::new(
      &resolved,
      16.0,
      17,
      ColorInterpolationMethod {
        color_space: ColorSpaceTag::Srgb,
        hue_direction: HueDirection::Shorter,
        specified: true,
      },
    )
    .colors()
    .to_vec();

    assert_eq!(lut[7], Color([255, 0, 0, 255]).premultiplied());
    assert_eq!(lut[8], Color([0, 0, 255, 255]).premultiplied());
  }

  #[test]
  fn test_build_color_lut_gives_distinct_samples_to_narrow_interval() {
    let resolved = [
      ResolvedGradientStop {
        color: Color([255, 0, 0, 255]),
        position: 0.0,
      },
      ResolvedGradientStop {
        color: Color([0, 255, 0, 255]),
        position: 0.05,
      },
      ResolvedGradientStop {
        color: Color([0, 0, 255, 255]),
        position: 32.0,
      },
    ];

    let lut_size =
      LutAxis::new(false, resolved.iter().cloned().collect(), 32.0).lut_size_covering(65);
    let lut = ColorLut::new(
      &resolved,
      32.0,
      lut_size,
      ColorInterpolationMethod {
        color_space: ColorSpaceTag::Srgb,
        hue_direction: HueDirection::Shorter,
        specified: true,
      },
    )
    .colors()
    .to_vec();
    let stop_indices = assign_stop_sample_indices(&resolved, 32.0, lut.len());

    assert!(stop_indices[0] < stop_indices[1]);
    assert_eq!(lut[stop_indices[0]], resolved[0].color.premultiplied());
    assert_eq!(lut[stop_indices[1]], resolved[1].color.premultiplied());
  }

  #[test]
  fn test_build_color_lut_remains_monotonic_for_even_spacing() {
    let resolved = [
      ResolvedGradientStop {
        color: Color([0, 0, 0, 255]),
        position: 0.0,
      },
      ResolvedGradientStop {
        color: Color([255, 255, 255, 255]),
        position: 10.0,
      },
    ];

    let lut = ColorLut::new(
      &resolved,
      10.0,
      33,
      ColorInterpolationMethod {
        color_space: ColorSpaceTag::Srgb,
        hue_direction: HueDirection::Shorter,
        specified: true,
      },
    )
    .colors()
    .to_vec();

    for pair in lut.windows(2) {
      assert!(pair[0][0] <= pair[1][0]);
      assert!(pair[0][1] <= pair[1][1]);
      assert!(pair[0][2] <= pair[1][2]);
      assert_eq!(pair[0][3], 255);
      assert_eq!(pair[1][3], 255);
    }
  }

  #[test]
  fn test_interpolate_rgba_uses_premultiplied_alpha() {
    let mixed = Color([255, 255, 255, 255]).lerp_premultiplied(Color([0, 0, 0, 0]), 0.5);
    assert_eq!(mixed, Color([255, 255, 255, 128]));
  }

  #[test]
  fn a_stop_before_the_line_takes_no_sample() {
    let stop = |color: u32, position: f32| ResolvedGradientStop {
      color: Color::from_rgb(color),
      position,
    };
    let resolved = [
      stop(0xff0000, -100.0),
      stop(0x0000ff, 0.0),
      stop(0xffffff, 100.0),
    ];
    let sampled = SrgbStop::sampled(&resolved, 100.0, ColorInterpolationMethod::LEGACY);

    assert_eq!(sampled[0].offset, 0.0);
    assert_eq!(sampled[0].color, Color::from_rgb(0x0000ff));
  }

  fn evenly_spaced_stops(count: usize, axis_length: f32) -> Vec<ResolvedGradientStop> {
    (0..count)
      .map(|i| ResolvedGradientStop {
        color: Color([255, 0, 0, 255]),
        position: axis_length * i as f32 / (count - 1) as f32,
      })
      .collect()
  }

  #[test]
  fn assign_stop_sample_indices_survives_more_stops_than_lut() {
    let stops = evenly_spaced_stops(9000, 256.0);
    let indices = assign_stop_sample_indices(&stops, 256.0, 8193);

    assert_eq!(indices.len(), 9000);
    assert!(indices.iter().all(|&idx| idx < 8193));
  }

  #[test]
  fn stop_snapping_survives_more_stops_than_lut() {
    let stops = evenly_spaced_stops(9000, 256.0);
    let lut = ColorLut::new(&stops, 256.0, 8193, ColorInterpolationMethod::default())
      .colors()
      .to_vec();

    assert_eq!(lut.len(), 8193);
  }

  #[test]
  fn assign_stop_sample_indices_in_range_is_strictly_increasing() {
    let stops = evenly_spaced_stops(5, 512.0);
    let indices = assign_stop_sample_indices(&stops, 512.0, 512);

    assert!(indices.iter().all(|&idx| idx < 512));
    for pair in indices.windows(2) {
      assert!(pair[0] < pair[1]);
    }
  }
}
