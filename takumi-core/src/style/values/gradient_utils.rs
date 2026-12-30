use std::{array::from_fn, fmt};

use cssparser::{Parser, Token};
use smallvec::SmallVec;

use crate::{
  math::{NEARLY_ZERO, clamp_to_finite, nearly_zero},
  style::{
    AbsoluteColor, ColorInput, ColorInterpolationMethod, FromCss, GradientStop, Length,
    ParseResult, PositionValue, ResolvedGradientItem, SizingContext, StopPosition, ToCss,
    parse_nested_block, unexpected_token,
  },
};

/// [`red_blue_stops`] written as the keywords `red` and `blue`.
#[cfg(test)]
pub(crate) fn named_red_blue_stops(
  red_hint: Option<StopPosition>,
  blue_hint: Option<StopPosition>,
) -> [GradientStop; 2] {
  [
    GradientStop::ColorHint {
      color: ColorInput::named("red"),
      hint: red_hint,
    },
    GradientStop::ColorHint {
      color: ColorInput::named("blue"),
      hint: blue_hint,
    },
  ]
}

#[cfg(test)]
pub(crate) fn red_blue_stops(
  red_hint: Option<StopPosition>,
  blue_hint: Option<StopPosition>,
) -> [GradientStop; 2] {
  [
    GradientStop::ColorHint {
      color: crate::style::Color([255, 0, 0, 255]).into(),
      hint: red_hint,
    },
    GradientStop::ColorHint {
      color: crate::style::Color([0, 0, 255, 255]).into(),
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
  input: &mut crate::style::ValueParser<'_, 'i>,
  parse_position: impl Fn(&mut crate::style::ValueParser<'_, 'i>) -> ParseResult<'i, StopPosition>,
) -> ParseResult<'i, (Vec<GradientStop>, bool)> {
  let mut stops = Vec::new();
  let mut modern = false;
  loop {
    if let Ok(hint) = input.try_value(&parse_position) {
      stops.push(GradientStop::Hint(hint));
    } else {
      modern |= peeks_modern_color_function(input);
      let color = ColorInput::from_css(input)?;
      let first_position = input.try_value(&parse_position).ok();
      let second_position = if first_position.is_some() {
        input.try_value(&parse_position).ok()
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
    current_color: AbsoluteColor,
  ) -> SmallVec<[Self; 4]> {
    let mut resolved: SmallVec<[(Self, bool); 4]> = SmallVec::with_capacity(stops.len());
    let mut largest: Option<f32> = None;

    for (index, stop) in stops.iter().enumerate() {
      let (mut item, position) = match stop {
        GradientStop::ColorHint { color, hint } => (
          Self::Stop {
            offset: 0.0,
            color: color.resolve(current_color).to_rgba8(),
          },
          hint.clone(),
        ),
        GradientStop::Hint(hint) => {
          let follows_a_stop = matches!(resolved.last(), Some((Self::Stop { .. }, _)));
          let precedes_a_stop =
            matches!(stops.get(index + 1), Some(GradientStop::ColorHint { .. }));

          if !follows_a_stop || !precedes_a_stop {
            continue;
          }

          (Self::Hint(0.0), Some(hint.clone()))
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
    stops: &mut [(f32, [f32; 4])],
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
  ) -> SmallVec<[(f32, [f32; 4]); 4]> {
    let interpolation = interpolation.stop_mixing();
    // `WebCoreFloatNearlyEqual`.
    let nearly_equal = |a: f32, b: f32| nearly_zero(a - b, NEARLY_ZERO);
    let stop_at = |index: Option<usize>| match index.and_then(|index| items.get(index)) {
      Some(Self::Stop { offset, color }) => Some((*offset, color.to_color4f())),
      _ => None,
    };
    let mut stops = SmallVec::with_capacity(items.len());

    for (index, item) in items.iter().enumerate() {
      let offset = match item {
        Self::Stop { offset, color } => {
          stops.push((*offset, color.to_color4f()));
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
          [0.0; 4]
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

  #[derive(Debug, Clone, PartialEq)]
  struct ResolvedStop {
    color: Color,
    position: f32,
  }

  fn resolve(
    stops: &[GradientStop],
    length: f32,
    sizing: &SizingContext,
    interpolation: ColorInterpolationMethod,
  ) -> Vec<ResolvedStop> {
    let items = ResolvedGradientItem::resolve(stops, length, sizing, Color::black().into());

    ResolvedGradientItem::replace_hints(&items, interpolation)
      .into_iter()
      .map(|(offset, color)| ResolvedStop {
        color: Color::from_color4f(color),
        position: offset * length,
      })
      .collect()
  }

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

    let resolved = resolve(
      &stops,
      width.unwrap_or_default() as f32,
      &sizing,
      ColorInterpolationMethod::LEGACY,
    );

    assert_eq!(
      resolved[0],
      ResolvedStop {
        color: Color([255, 0, 0, 255]),
        position: 10.0,
      },
    );

    assert_eq!(
      resolved[1],
      ResolvedStop {
        color: Color([0, 255, 0, 255]),
        position: 20.0,
      },
    );

    assert_eq!(
      resolved[2],
      ResolvedStop {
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

    let resolved = resolve(
      &stops,
      sizing.viewport.size.width.unwrap_or_default() as f32,
      &sizing,
      ColorInterpolationMethod::LEGACY,
    );

    assert_eq!(
      resolved.as_slice(),
      &[
        ResolvedStop {
          color: Color([255, 0, 0, 255]),
          position: 0.0,
        },
        ResolvedStop {
          color: Color([0, 255, 0, 255]),
          position: sizing.viewport.size.width.unwrap_or_default() as f32 / 2.0,
        },
        ResolvedStop {
          color: Color([0, 0, 255, 255]),
          position: sizing.viewport.size.width.unwrap_or_default() as f32,
        },
      ]
    );
  }

  fn resolve_on_100px(css: &str) -> Vec<ResolvedStop> {
    let gradient = LinearGradient::from_css_str(css).unwrap_or_else(|_| panic!("{css}"));
    let sizing = SizingContext::builder()
      .viewport(Viewport::new((100, 100)))
      .build();

    resolve(&gradient.stops, 100.0, &sizing, gradient.interpolation)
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

  fn grays(stops: &[ResolvedStop]) -> Vec<(f32, u8)> {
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
  }
}
